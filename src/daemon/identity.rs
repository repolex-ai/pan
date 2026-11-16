//! Who is calling pand.
//!
//! Pan does not own identity and does not need one to work: with no
//! `identity:` block in config.yml this module does nothing and pand answers
//! as it always has. That is Pan installed on its own.
//!
//! When a block names a provider, every request is passed through it once,
//! before any handler runs, and the handler can ask who the caller is
//! (goodlux, 2026-11-16: Pan accepts identity from whatever the install
//! provides, Subtexture's first, and stays usable without any).
//!
//! What a provider is asked for is one thing: given the request's
//! `Authorization` header, either a caller, or "nobody said", or "someone
//! said and it does not check out". pand then follows three rules, the same
//! for every provider:
//!
//! - No header: the request proceeds, the caller is unknown.
//! - A header that checks out: the request proceeds, the caller is known.
//! - A header that fails the check: 401. A broken token is a fault someone
//!   needs to see; treating it as no token would hide it.
//!
//! Nothing is refused for WHO the caller is. Which callers may read or write
//! which store is not decided, and when it is, the check goes in
//! `http::identify`, the one place every request already passes.
//!
//! ADDING A PROVIDER: add a variant to [`Identity`], a name for it in
//! [`Identity::from_config`], and its check in [`Identity::identify`]. Nothing
//! else in pand knows which provider is in use.

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The `identity:` block of config.yml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityYml {
    /// Which system says who a caller is. `subtexture` is the one built.
    pub provider: String,
    /// `subtexture`: the public keys of the agents on this machine, a JWKS
    /// file (RFC 7517). Absent = `~/.lex/identity/jwks.json`, where git-lex
    /// keeps it.
    #[serde(default)]
    pub keys: Option<PathBuf>,
}

/// A caller whose claim was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// Who it is, as the provider names them. For `subtexture` this is the
    /// agent's IRI, `https://repolex.ai/soul/Soul/<first commit hash>`.
    pub subject: String,
}

/// What pand found out about one request's caller. Handlers read it from the
/// request's extensions.
#[derive(Debug, Clone, Default)]
pub struct Seen(pub Option<Caller>);

/// The provider in use on this install.
#[derive(Debug, Clone)]
pub enum Identity {
    /// No `identity:` block. Nothing is read from a request and nothing is
    /// checked: every caller is unknown.
    Off,
    /// Subtexture agent tokens: a JWT signed with the agent's own Ed25519
    /// key, checked against the machine's list of public keys.
    Subtexture { keys: PathBuf },
}

/// Subtexture tokens are made for this audience and no other.
const SUBTEXTURE_AUDIENCE: &str = "subtexture";
/// A Subtexture token's subject is this followed by the key's id.
const SUBTEXTURE_SUBJECT: &str = "https://repolex.ai/soul/Soul/";
/// A token dated this far ahead of pand's clock is still accepted.
const SKEW_SECS: u64 = 60;
/// No token may be good for longer than this, whatever it says.
const MAX_LIFETIME_SECS: u64 = 24 * 3600;

impl Identity {
    /// The provider config.yml asks for. `home` is where `~` leads.
    pub fn from_config(yml: Option<&IdentityYml>, home: Option<&Path>) -> Result<Self> {
        let Some(yml) = yml else {
            return Ok(Identity::Off);
        };
        match yml.provider.trim() {
            "subtexture" => {
                let keys = match &yml.keys {
                    Some(p) => p.clone(),
                    None => home
                        .map(|h| h.join(".lex/identity/jwks.json"))
                        .ok_or_else(|| anyhow!("identity: no home directory to find ~/.lex/identity/jwks.json in; give `keys:` a path"))?,
                };
                Ok(Identity::Subtexture { keys })
            }
            other => Err(anyhow!(
                "identity: provider {other:?} is not built into this pand. The one that is: subtexture. \
                 To run with no identity at all, remove the identity: block. \
                 A new provider is added in src/daemon/identity.rs."
            )),
        }
    }

    /// The provider's name, as config.yml spells it; `off` when there is none.
    pub fn name(&self) -> &'static str {
        match self {
            Identity::Off => "off",
            Identity::Subtexture { .. } => "subtexture",
        }
    }

    /// Who sent a request carrying this `Authorization` header.
    ///
    /// `Ok(None)`: nobody said, or nothing on this machine can check what
    /// was said; the caller is unknown and is never recorded as anyone.
    /// `Err`: a claim was made and it is false or broken; the reason is for
    /// the caller to read.
    pub fn identify(&self, authorization: Option<&str>, now: u64) -> std::result::Result<Option<Caller>, String> {
        match self {
            Identity::Off => Ok(None),
            Identity::Subtexture { keys } => {
                let Some(token) = bearer(authorization) else {
                    return Ok(None);
                };
                // Read at every token, not once at start: an agent bound or
                // retired after pand started is known or gone at once.
                let Ok(text) = std::fs::read_to_string(keys) else {
                    tracing::warn!(keys = %keys.display(), "a token arrived and the key list cannot be read; caller left unknown");
                    return Ok(None);
                };
                let Ok(jwks) = serde_json::from_str::<Jwks>(&text) else {
                    tracing::warn!(keys = %keys.display(), "a token arrived and the key list is not a JWKS file; caller left unknown");
                    return Ok(None);
                };
                verify_subtexture(token, &jwks, now).map(Some)
            }
        }
    }
}

/// The token in `Authorization: Bearer <token>`. Any other scheme is not a
/// claim this module understands and is left alone.
fn bearer(authorization: Option<&str>) -> Option<&str> {
    let value = authorization?.trim();
    let (scheme, token) = value.split_once(char::is_whitespace)?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim()).filter(|t| !t.is_empty())
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    crv: String,
    kid: String,
    x: String,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    aud: String,
    iat: u64,
    exp: u64,
}

/// Check one Subtexture token. Six checks, all of them, in this order; the
/// same six git-lex and Syrinx make, written here because an engine does not
/// link another engine's code.
///
/// 1. The signature type is EdDSA, fixed here, never taken from the token.
/// 2. The header's `kid` only selects which listed key to try.
/// 3. The signature verifies with that key.
/// 4. `sub` is the agent that key belongs to.
/// 5. `iat` is not in the future, `exp` is, and they are at most a day apart.
/// 6. `aud` is `subtexture`.
fn verify_subtexture(token: &str, jwks: &Jwks, now: u64) -> std::result::Result<Caller, String> {
    let mut parts = token.split('.');
    let (Some(h), Some(c), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err("not a token: expected three parts separated by dots".into());
    };
    let decode = |part: &str, what: &str| {
        URL_SAFE_NO_PAD.decode(part).map_err(|e| format!("the token's {what} is not base64url: {e}"))
    };
    let header: serde_json::Value =
        serde_json::from_slice(&decode(h, "header")?).map_err(|e| format!("the token's header is not JSON: {e}"))?;
    if header.get("alg").and_then(|a| a.as_str()) != Some("EdDSA") {
        return Err("the token is not signed with EdDSA, the only signature type accepted".into());
    }
    let kid = header.get("kid").and_then(|k| k.as_str()).ok_or("the token names no key (no kid)")?;
    let jwk = jwks
        .keys
        .iter()
        .find(|k| k.kid == kid && k.kty == "OKP" && k.crv == "Ed25519")
        .ok_or_else(|| format!("no agent on this machine's key list has the id {kid}"))?;
    let key_bytes: [u8; 32] = decode(&jwk.x, "listed key")?
        .try_into()
        .map_err(|_| "the listed key is the wrong length".to_string())?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key_bytes)
        .map_err(|e| format!("the listed key is not usable: {e}"))?;
    let signature = ed25519_dalek::Signature::from_slice(&decode(s, "signature")?)
        .map_err(|_| "the token's signature is the wrong length".to_string())?;
    ed25519_dalek::Verifier::verify(&key, format!("{h}.{c}").as_bytes(), &signature)
        .map_err(|_| "the signature does not match the listed key for this agent".to_string())?;
    let claims: Claims =
        serde_json::from_slice(&decode(c, "claims")?).map_err(|e| format!("the token's claims are incomplete: {e}"))?;
    if claims.sub != format!("{SUBTEXTURE_SUBJECT}{}", jwk.kid) {
        return Err("the token says it is a different agent than the one whose key signed it".into());
    }
    if claims.iat > now + SKEW_SECS {
        return Err("the token is dated in the future".into());
    }
    if claims.exp <= now {
        return Err("the token has expired".into());
    }
    if claims.exp < claims.iat || claims.exp - claims.iat > MAX_LIFETIME_SECS {
        return Err(format!("the token's lifetime is longer than the {} hours allowed", MAX_LIFETIME_SECS / 3600));
    }
    if claims.aud != SUBTEXTURE_AUDIENCE {
        return Err(format!("the token is for {:?}, not for {SUBTEXTURE_AUDIENCE:?}", claims.aud));
    }
    Ok(Caller { subject: claims.sub })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::Signer;

    const KID: &str = "495d8c70114a9918ecba0bc4d49ba3653b5930fb";
    const NOW: u64 = 1_800_000_000;

    fn key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[7u8; 32])
    }

    fn jwks_text() -> String {
        let x = URL_SAFE_NO_PAD.encode(key().verifying_key().as_bytes());
        format!(r#"{{"keys":[{{"alg":"EdDSA","crv":"Ed25519","kid":"{KID}","kty":"OKP","use":"sig","x":"{x}"}}]}}"#)
    }

    fn sign(header: &str, claims: &str, with: &ed25519_dalek::SigningKey) -> String {
        let h = URL_SAFE_NO_PAD.encode(header);
        let c = URL_SAFE_NO_PAD.encode(claims);
        let s = URL_SAFE_NO_PAD.encode(with.sign(format!("{h}.{c}").as_bytes()).to_bytes());
        format!("{h}.{c}.{s}")
    }

    fn header() -> String {
        format!(r#"{{"alg":"EdDSA","typ":"JWT","kid":"{KID}"}}"#)
    }

    fn claims(sub: &str, aud: &str, iat: u64, exp: u64) -> String {
        format!(r#"{{"iss":"{sub}","sub":"{sub}","aud":"{aud}","iat":{iat},"exp":{exp},"jti":"t"}}"#)
    }

    fn me() -> String {
        format!("{SUBTEXTURE_SUBJECT}{KID}")
    }

    fn good() -> String {
        sign(&header(), &claims(&me(), "subtexture", NOW - 10, NOW + 3600), &key())
    }

    fn provider(dir: &Path) -> Identity {
        let keys = dir.join("jwks.json");
        std::fs::write(&keys, jwks_text()).unwrap();
        Identity::Subtexture { keys }
    }

    fn check(token: &str) -> std::result::Result<Caller, String> {
        verify_subtexture(token, &serde_json::from_str(&jwks_text()).unwrap(), NOW)
    }

    #[test]
    fn a_good_token_names_its_agent() {
        assert_eq!(check(&good()).unwrap().subject, me());
    }

    #[test]
    fn every_way_a_token_can_be_wrong_is_refused_with_its_reason() {
        // The payload changed after signing.
        let mut parts: Vec<String> = good().split('.').map(String::from).collect();
        parts[1] = URL_SAFE_NO_PAD.encode(claims(&me(), "subtexture", NOW - 10, NOW + 7200));
        assert!(check(&parts.join(".")).unwrap_err().contains("does not match"));
        // Made for someone else.
        let t = sign(&header(), &claims(&me(), "elsewhere", NOW - 10, NOW + 3600), &key());
        assert!(check(&t).unwrap_err().contains("not for"));
        // Expired.
        let t = sign(&header(), &claims(&me(), "subtexture", NOW - 7200, NOW - 1), &key());
        assert!(check(&t).unwrap_err().contains("expired"));
        // Dated in the future.
        let t = sign(&header(), &claims(&me(), "subtexture", NOW + 600, NOW + 3600), &key());
        assert!(check(&t).unwrap_err().contains("future"));
        // Good for longer than a day.
        let t = sign(&header(), &claims(&me(), "subtexture", NOW - 10, NOW + 25 * 3600), &key());
        assert!(check(&t).unwrap_err().contains("lifetime"));
        // Signed by the listed key, claiming to be another agent.
        let other = format!("{SUBTEXTURE_SUBJECT}700c5b0000000000000000000000000000000000");
        let t = sign(&header(), &claims(&other, "subtexture", NOW - 10, NOW + 3600), &key());
        assert!(check(&t).unwrap_err().contains("different agent"));
        // Unsigned, saying so in its own header.
        let h = URL_SAFE_NO_PAD.encode(format!(r#"{{"alg":"none","kid":"{KID}"}}"#));
        let c = URL_SAFE_NO_PAD.encode(claims(&me(), "subtexture", NOW - 10, NOW + 3600));
        assert!(check(&format!("{h}.{c}.")).unwrap_err().contains("EdDSA"));
        // Signed by a key that is not on the list.
        let stranger = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let t = sign(&header(), &claims(&me(), "subtexture", NOW - 10, NOW + 3600), &stranger);
        assert!(check(&t).unwrap_err().contains("does not match"));
        // A key id nobody has.
        let h = r#"{"alg":"EdDSA","kid":"0000000000000000000000000000000000000000"}"#;
        let t = sign(h, &claims(&me(), "subtexture", NOW - 10, NOW + 3600), &key());
        assert!(check(&t).unwrap_err().contains("no agent"));
        // Not a token at all.
        assert!(check("hello").unwrap_err().contains("three parts"));
    }

    #[test]
    fn no_header_is_an_unknown_caller_and_a_bad_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = provider(dir.path());
        assert_eq!(p.identify(None, NOW).unwrap(), None);
        // Another scheme is not a claim this provider reads.
        assert_eq!(p.identify(Some("Basic dXNlcjpwdw=="), NOW).unwrap(), None);
        let seen = p.identify(Some(&format!("Bearer {}", good())), NOW).unwrap();
        assert_eq!(seen.unwrap().subject, me());
        assert!(p.identify(Some("Bearer nonsense"), NOW).is_err());
    }

    #[test]
    fn a_token_nothing_can_check_leaves_the_caller_unknown() {
        // No key list on this machine: the claim cannot be checked, so it is
        // not believed and not punished. Nobody is ever recorded from it.
        let dir = tempfile::tempdir().unwrap();
        let p = Identity::Subtexture { keys: dir.path().join("absent.json") };
        assert_eq!(p.identify(Some(&format!("Bearer {}", good())), NOW).unwrap(), None);
    }

    #[test]
    fn off_reads_nothing_and_an_unbuilt_provider_stops_the_start() {
        assert_eq!(Identity::Off.identify(Some("Bearer nonsense"), NOW).unwrap(), None);
        assert!(matches!(Identity::from_config(None, None).unwrap(), Identity::Off));
        let yml = IdentityYml { provider: "subtexture".into(), keys: None };
        match Identity::from_config(Some(&yml), Some(Path::new("/home/x"))).unwrap() {
            Identity::Subtexture { keys } => assert_eq!(keys, Path::new("/home/x/.lex/identity/jwks.json")),
            other => panic!("{other:?}"),
        }
        let yml = IdentityYml { provider: "okta".into(), keys: None };
        let err = Identity::from_config(Some(&yml), None).unwrap_err().to_string();
        assert!(err.contains("\"okta\"") && err.contains("subtexture") && err.contains("identity.rs"), "{err}");
    }
}
