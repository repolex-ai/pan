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
//! A caller is one value or two: who the request is for, and, when a
//! service sent it for them, which service (goodlux, 2026-11-17: accept a
//! service's token and say who is acting; what a grant permits is not
//! checked yet).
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
    /// Who the request is for, as the provider names them. For `subtexture`
    /// this is the identity's IRI, exactly as the machine's key list gives
    /// it for the key that signed.
    pub subject: String,
    /// The service acting for them, by its name (`subtexture-ui`), when the
    /// request came through one. Absent when an identity acts for itself.
    /// "goodlux, through subtexture-ui" and "goodlux, from a terminal" are
    /// different facts, so both values are kept.
    pub actor: Option<String>,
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
    /// Subtexture tokens. An identity's own token is a JWT signed with its
    /// Ed25519 key, checked against the machine's list of public keys
    /// (`keys`). A service's token is signed with the service's key and
    /// carries a grant signed by the identity it acts for; the grant must
    /// be on the machine's list of grants, `grants.json` beside `keys`.
    Subtexture { keys: PathBuf },
}

/// Subtexture tokens are made for this audience and no other.
const SUBTEXTURE_AUDIENCE: &str = "subtexture";
/// On a key list written before keys carried their own `sub`, a Subtexture
/// token's subject is this followed by the key's id.
const SUBTEXTURE_SUBJECT: &str = "https://repolex.ai/soul/Soul/";
/// A token dated this far ahead of pand's clock is still accepted.
const SKEW_SECS: u64 = 60;
/// No token may be good for longer than this, whatever it says.
const MAX_LIFETIME_SECS: u64 = 24 * 3600;
/// A grant's header says it is one.
const GRANT_TYP: &str = "grant+jwt";
/// A grant lives at least this long, so it can never pass as a token.
const MIN_GRANT_SECS: u64 = 2 * 24 * 3600;
/// And at most this long.
const MAX_GRANT_SECS: u64 = 366 * 24 * 3600;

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
                verify_subtexture(token, &jwks, &keys.with_file_name("grants.json"), now).map(Some)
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
    /// The address a token or grant signed by this key must carry, written
    /// by git-lex (goodlux, 2026-11-19). pand compares against it and never
    /// builds the address itself, so a change of address shape needs nothing
    /// here. Absent only on a key list older than that.
    #[serde(default)]
    sub: Option<String>,
}

impl Jwk {
    /// The address this key's owner goes by.
    fn subject(&self) -> String {
        self.sub.clone().unwrap_or_else(|| format!("{SUBTEXTURE_SUBJECT}{}", self.kid))
    }
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    aud: String,
    iat: u64,
    exp: u64,
}

/// What a service's token says.
#[derive(Deserialize)]
struct ActingClaims {
    iss: String,
    sub: String,
    aud: String,
    iat: u64,
    exp: u64,
    act: Act,
    grant: String,
}

#[derive(Deserialize)]
struct Act {
    sub: String,
}

/// What a grant says. Its `scope` is not read: see [`verify_service`].
#[derive(Deserialize)]
struct GrantClaims {
    iss: String,
    sub: String,
    aud: String,
    iat: u64,
    exp: u64,
    jti: String,
    service: String,
    cnf: Cnf,
}

#[derive(Deserialize)]
struct Cnf {
    jwk: CnfJwk,
}

#[derive(Deserialize)]
struct CnfJwk {
    kty: String,
    crv: String,
    x: String,
}

/// The machine's list of grants, `grants.json`, as git-lex keeps it.
#[derive(Deserialize)]
struct Grants {
    grants: Vec<GrantRecord>,
}

#[derive(Deserialize)]
struct GrantRecord {
    jti: String,
    grantor: String,
    service: String,
    x: String,
    #[serde(default)]
    ended: Option<u64>,
}

/// A JWT taken apart, nothing in it believed yet.
struct Parts<'a> {
    /// The header and claims as they were signed: `<header>.<claims>`.
    signed: &'a str,
    header: serde_json::Value,
    claims: Vec<u8>,
    signature: &'a str,
}

fn decode(part: &str, what: &str) -> std::result::Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD.decode(part).map_err(|e| format!("the {what} is not base64url: {e}"))
}

/// Split a JWT and hold it to the one signature type accepted. `what` is
/// `token` or `grant`, for the reason given back.
fn parts<'a>(jwt: &'a str, what: &str) -> std::result::Result<Parts<'a>, String> {
    let mut it = jwt.split('.');
    let (Some(h), Some(c), Some(s), None) = (it.next(), it.next(), it.next(), it.next()) else {
        return Err(format!("not a {what}: expected three parts separated by dots"));
    };
    let header: serde_json::Value = serde_json::from_slice(&decode(h, &format!("{what}'s header"))?)
        .map_err(|e| format!("the {what}'s header is not JSON: {e}"))?;
    // Fixed here, never taken from the token.
    if header.get("alg").and_then(|a| a.as_str()) != Some("EdDSA") {
        return Err(format!("the {what} is not signed with EdDSA, the only signature type accepted"));
    }
    Ok(Parts {
        signed: &jwt[..h.len() + 1 + c.len()],
        header,
        claims: decode(c, &format!("{what}'s claims"))?,
        signature: s,
    })
}

/// The listed key a `kid` selects. The `kid` chooses which key to try and
/// nothing more.
fn listed<'a>(jwks: &'a Jwks, kid: &str) -> std::result::Result<(&'a Jwk, [u8; 32]), String> {
    let jwk = jwks
        .keys
        .iter()
        .find(|k| k.kid == kid && k.kty == "OKP" && k.crv == "Ed25519")
        .ok_or_else(|| format!("no agent on this machine's key list has the id {kid}"))?;
    let bytes = decode(&jwk.x, "listed key")?
        .try_into()
        .map_err(|_| "the listed key is the wrong length".to_string())?;
    Ok((jwk, bytes))
}

/// Verify `p`'s signature with `key`; `mismatch` is the reason when it fails.
fn signed_by(key: &[u8; 32], p: &Parts, what: &str, mismatch: &str) -> std::result::Result<(), String> {
    let key = ed25519_dalek::VerifyingKey::from_bytes(key).map_err(|e| format!("the key is not usable: {e}"))?;
    let signature = ed25519_dalek::Signature::from_slice(&decode(p.signature, &format!("{what}'s signature"))?)
        .map_err(|_| format!("the {what}'s signature is the wrong length"))?;
    ed25519_dalek::Verifier::verify(&key, p.signed.as_bytes(), &signature).map_err(|_| mismatch.to_string())
}

/// `iat` not in the future, `exp` in the future, and a lifetime between
/// `min` and `max` seconds; `allowed` says that range in words.
fn dates(iat: u64, exp: u64, now: u64, min: u64, max: u64, what: &str, allowed: &str) -> std::result::Result<(), String> {
    if iat > now + SKEW_SECS {
        return Err(format!("the {what} is dated in the future"));
    }
    if exp <= now {
        return Err(format!("the {what} has expired"));
    }
    if exp < iat || exp - iat > max || exp - iat < min {
        return Err(format!("the {what}'s lifetime is not {allowed}"));
    }
    Ok(())
}

/// Check one Subtexture token, of either kind. Which kind it is comes from
/// its unverified claims (a `grant` or an `act` means a service's token);
/// nothing else is taken from unverified content.
///
/// An identity's own token gets six checks, all of them, in this order; the
/// same six git-lex and Syrinx make, written here because an engine does not
/// link another engine's code.
///
/// 1. The signature type is EdDSA, fixed here, never taken from the token.
/// 2. The header's `kid` only selects which listed key to try.
/// 3. The signature verifies with that key.
/// 4. `sub` is the agent that key belongs to: the key's own `sub` on the
///    machine's list.
/// 5. `iat` is not in the future, `exp` is, and they are at most a day apart.
/// 6. `aud` is `subtexture`.
fn verify_subtexture(token: &str, jwks: &Jwks, grants: &Path, now: u64) -> std::result::Result<Caller, String> {
    let p = parts(token, "token")?;
    let peek: serde_json::Value =
        serde_json::from_slice(&p.claims).map_err(|e| format!("the token's claims are not JSON: {e}"))?;
    if peek.get("grant").is_some() || peek.get("act").is_some() {
        return verify_service(&p, jwks, grants, now);
    }
    if p.header.get("typ").and_then(|t| t.as_str()) == Some(GRANT_TYP) {
        return Err("this is a grant, not a token; a service presents it inside its own token".into());
    }
    let kid = p.header.get("kid").and_then(|k| k.as_str()).ok_or("the token names no key (no kid)")?;
    let (jwk, key) = listed(jwks, kid)?;
    signed_by(&key, &p, "token", "the signature does not match the listed key for this agent")?;
    let claims: Claims =
        serde_json::from_slice(&p.claims).map_err(|e| format!("the token's claims are incomplete: {e}"))?;
    if claims.sub != jwk.subject() {
        return Err("the token says it is a different agent than the one whose key signed it".into());
    }
    dates(claims.iat, claims.exp, now, 0, MAX_LIFETIME_SECS, "token", "within the 24 hours allowed")?;
    if claims.aud != SUBTEXTURE_AUDIENCE {
        return Err(format!("the token is for {:?}, not for {SUBTEXTURE_AUDIENCE:?}", claims.aud));
    }
    Ok(Caller { subject: claims.sub, actor: None })
}

/// Check a service's token: one signed with the service's own key, carrying
/// the grant that lets it act for someone. In this order, nothing inside
/// the token choosing what is trusted:
///
/// 1. The grant, checked as a token is: EdDSA, `typ` is `grant+jwt`, `kid`
///    selects the listed key, the signature verifies, `sub` and `iss` are
///    that identity, the dates hold (2 to 366 days), `aud` is `subtexture`.
/// 2. The grant is in force on this machine: its `jti` is in `grants.json`
///    with no `ended` value, and that record agrees with it on grantor,
///    service and key. The file is read at every token, so ending a grant
///    takes effect at once.
/// 3. The token's signature verifies with the key the grant names.
/// 4. The token is for the grantor (`sub`), by the granted service
///    (`act.sub`, `iss`).
/// 5. The token's own dates: not future, not expired, at most a day long,
///    and not outliving the grant.
/// 6. `aud` is `subtexture`.
///
/// NOT DONE, on purpose (goodlux, 2026-11-17): the grant's `scope` is not
/// read. Which words a grant must carry for pand to serve a request has not
/// been reviewed, and pand refuses nobody for who they are. When it is
/// decided, the check goes in `http::identify` with the rest.
fn verify_service(p: &Parts, jwks: &Jwks, grants: &Path, now: u64) -> std::result::Result<Caller, String> {
    let claims: ActingClaims =
        serde_json::from_slice(&p.claims).map_err(|e| format!("the service token's claims are incomplete: {e}"))?;

    // 1. The grant.
    let g = parts(&claims.grant, "grant")?;
    if g.header.get("typ").and_then(|t| t.as_str()) != Some(GRANT_TYP) {
        return Err("what the token carries as its grant is not a grant".into());
    }
    let kid = g.header.get("kid").and_then(|k| k.as_str()).ok_or("the grant names no key (no kid)")?;
    let (jwk, key) = listed(jwks, kid)?;
    signed_by(&key, &g, "grant", "the grant's signature does not match the listed key of the one it says granted it")?;
    let terms: GrantClaims =
        serde_json::from_slice(&g.claims).map_err(|e| format!("the grant's claims are incomplete: {e}"))?;
    if terms.sub != jwk.subject() || terms.iss != terms.sub {
        return Err("the grant says it is from a different identity than the one whose key signed it".into());
    }
    dates(terms.iat, terms.exp, now, MIN_GRANT_SECS, MAX_GRANT_SECS, "grant", "between the 2 and 366 days allowed")?;
    if terms.aud != SUBTEXTURE_AUDIENCE {
        return Err(format!("the grant is for {:?}, not for {SUBTEXTURE_AUDIENCE:?}", terms.aud));
    }

    // 2. Still in force on this machine.
    let list: Grants = std::fs::read_to_string(grants)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| format!("this machine's list of grants ({}) cannot be read, so no grant is in force", grants.display()))?;
    let record = list
        .grants
        .iter()
        .find(|r| r.jti == terms.jti)
        .ok_or("the grant is not on this machine's list of grants")?;
    if record.ended.is_some() {
        return Err("the grant has been ended".into());
    }
    if record.grantor != jwk.kid || record.service != terms.service || record.x != terms.cnf.jwk.x {
        return Err("the grant does not match what this machine's list says was granted".into());
    }

    // 3. The service's signature, with the key the grant names.
    if terms.cnf.jwk.kty != "OKP" || terms.cnf.jwk.crv != "Ed25519" {
        return Err("the grant names a key that is not Ed25519".into());
    }
    let service_key: [u8; 32] = decode(&terms.cnf.jwk.x, "service's key")?
        .try_into()
        .map_err(|_| "the grant names a key of the wrong length".to_string())?;
    signed_by(&service_key, p, "token", "the token is not signed by the service the grant names")?;

    // 4. For the grantor, by the granted service.
    if claims.sub != terms.sub {
        return Err("the token is for someone other than the one who granted".into());
    }
    if claims.act.sub != terms.service || claims.iss != format!("service:{}", terms.service) {
        return Err("the token names a different service than the grant".into());
    }

    // 5 and 6.
    dates(claims.iat, claims.exp, now, 0, MAX_LIFETIME_SECS, "token", "within the 24 hours allowed")?;
    if claims.exp > terms.exp {
        return Err("the token outlives its grant".into());
    }
    if claims.aud != SUBTEXTURE_AUDIENCE {
        return Err(format!("the token is for {:?}, not for {SUBTEXTURE_AUDIENCE:?}", claims.aud));
    }
    Ok(Caller { subject: claims.sub, actor: Some(terms.service) })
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
        verify_subtexture(token, &serde_json::from_str(&jwks_text()).unwrap(), Path::new("/nowhere/grants.json"), NOW)
    }

    const DAY: u64 = 24 * 3600;
    const SERVICE: &str = "some-ui";

    fn service_key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[3u8; 32])
    }

    fn x_of(k: &ed25519_dalek::SigningKey) -> String {
        URL_SAFE_NO_PAD.encode(k.verifying_key().as_bytes())
    }

    /// A grant from the listed identity to SERVICE, holding `holder`'s key.
    fn grant(jti: &str, iat: u64, exp: u64, holder: &ed25519_dalek::SigningKey, signer: &ed25519_dalek::SigningKey) -> String {
        let h = format!(r#"{{"alg":"EdDSA","typ":"grant+jwt","kid":"{KID}"}}"#);
        let c = format!(
            r#"{{"iss":"{me}","sub":"{me}","aud":"subtexture","iat":{iat},"exp":{exp},"jti":"{jti}","service":"{SERVICE}","scope":"pan:read","cnf":{{"jwk":{{"kty":"OKP","crv":"Ed25519","x":"{x}"}}}}}}"#,
            me = me(),
            x = x_of(holder)
        );
        sign(&h, &c, signer)
    }

    fn good_grant() -> String {
        grant("g1", NOW - 100, NOW + 90 * DAY, &service_key(), &key())
    }

    /// A service's token carrying `grant`, signed with `with`.
    fn acting(grant: &str, sub: &str, actor: &str, iat: u64, exp: u64, with: &ed25519_dalek::SigningKey) -> String {
        let c = format!(
            r#"{{"iss":"service:{actor}","sub":"{sub}","act":{{"sub":"{actor}"}},"aud":"subtexture","iat":{iat},"exp":{exp},"jti":"t","grant":"{grant}"}}"#
        );
        sign(r#"{"alg":"EdDSA","typ":"JWT"}"#, &c, with)
    }

    fn good_acting() -> String {
        acting(&good_grant(), &me(), SERVICE, NOW - 10, NOW + 3600, &service_key())
    }

    /// The machine's list with one grant on it, as git-lex writes it.
    fn grants_file(dir: &Path, jti: &str, x: &str, ended: bool) -> PathBuf {
        let ended = if ended { r#","ended":1"# } else { "" };
        let p = dir.join("grants.json");
        std::fs::write(
            &p,
            format!(r#"{{"grants":[{{"jti":"{jti}","grantor":"{KID}","service":"{SERVICE}","scope":"pan:read","x":"{x}","iat":0,"exp":0{ended}}}]}}"#),
        )
        .unwrap();
        p
    }

    fn check_with(token: &str, grants: &Path) -> std::result::Result<Caller, String> {
        verify_subtexture(token, &serde_json::from_str(&jwks_text()).unwrap(), grants, NOW)
    }

    #[test]
    fn a_service_with_a_grant_in_force_is_the_grantor_through_that_service() {
        let dir = tempfile::tempdir().unwrap();
        let list = grants_file(dir.path(), "g1", &x_of(&service_key()), false);
        let seen = check_with(&good_acting(), &list).unwrap();
        assert_eq!(seen, Caller { subject: me(), actor: Some(SERVICE.into()) });
        // The whole path, header to caller, with grants.json found beside
        // the key list.
        let p = provider(dir.path());
        let seen = p.identify(Some(&format!("Bearer {}", good_acting())), NOW).unwrap().unwrap();
        assert_eq!(seen.actor.as_deref(), Some(SERVICE));
    }

    #[test]
    fn every_way_a_service_token_can_be_wrong_is_refused_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let x = x_of(&service_key());
        let list = grants_file(dir.path(), "g1", &x, false);
        let refused = |t: &str| check_with(t, &list).unwrap_err();
        // Expired.
        let t = acting(&good_grant(), &me(), SERVICE, NOW - 7200, NOW - 1, &service_key());
        assert!(refused(&t).contains("expired"));
        // Good for longer than a day.
        let t = acting(&good_grant(), &me(), SERVICE, NOW - 10, NOW + 25 * 3600, &service_key());
        assert!(refused(&t).contains("lifetime"));
        // Altered after signing.
        let mut parts: Vec<String> = good_acting().split('.').map(String::from).collect();
        parts[1] = URL_SAFE_NO_PAD.encode(
            String::from_utf8(URL_SAFE_NO_PAD.decode(&parts[1]).unwrap()).unwrap().replace(&format!("{}", NOW + 3600), &format!("{}", NOW + 7200)),
        );
        assert!(refused(&parts.join(".")).contains("not signed by the service"));
        // Signed with a key other than the one the grant names.
        let stranger = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let t = acting(&good_grant(), &me(), SERVICE, NOW - 10, NOW + 3600, &stranger);
        assert!(refused(&t).contains("not signed by the service"));
        // The grant presented as if it were a token.
        assert!(refused(&good_grant()).contains("this is a grant"));
        // A grant nobody on the key list signed: a stranger granting in the
        // listed identity's name.
        let forged = grant("g1", NOW - 100, NOW + 90 * DAY, &service_key(), &stranger);
        let t = acting(&forged, &me(), SERVICE, NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("grant's signature"));
        // A real grant, a different service name on the token.
        let t = acting(&good_grant(), &me(), "other-ui", NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("different service"));
        // A real grant, the token speaking for someone else.
        let other = format!("{SUBTEXTURE_SUBJECT}700c5b0000000000000000000000000000000000");
        let t = acting(&good_grant(), &other, SERVICE, NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("someone other"));
        // A grant too short to be one (a day), and one already over.
        let short = grant("g1", NOW - 100, NOW + DAY, &service_key(), &key());
        let t = acting(&short, &me(), SERVICE, NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("grant's lifetime"));
        let over = grant("g1", NOW - 90 * DAY, NOW - 1, &service_key(), &key());
        let t = acting(&over, &me(), SERVICE, NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("grant has expired"));
        // A token that would outlive its grant.
        let ending = grant("g1", NOW - 89 * DAY, NOW + 600, &service_key(), &key());
        let t = acting(&ending, &me(), SERVICE, NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("outlives"));
        // A signed grant that is not on the machine's list (a replaced one).
        let old = grant("g0", NOW - 100, NOW + 90 * DAY, &service_key(), &key());
        let t = acting(&old, &me(), SERVICE, NOW - 10, NOW + 3600, &service_key());
        assert!(refused(&t).contains("not on this machine's list"));
        // On the list, and the list names a different key for it.
        let other_list = tempfile::tempdir().unwrap();
        let l = grants_file(other_list.path(), "g1", &x_of(&stranger), false);
        assert!(check_with(&good_acting(), &l).unwrap_err().contains("does not match what"));
        // Ended.
        let l = grants_file(other_list.path(), "g1", &x, true);
        assert!(check_with(&good_acting(), &l).unwrap_err().contains("ended"));
        // No list of grants on this machine at all.
        assert!(check(&good_acting()).unwrap_err().contains("list of grants"));
    }

    /// The key list as git-lex writes it once a key carries its own address.
    fn jwks_with_sub(sub: &str) -> Jwks {
        let x = URL_SAFE_NO_PAD.encode(key().verifying_key().as_bytes());
        serde_json::from_str(&format!(
            r#"{{"keys":[{{"alg":"EdDSA","crv":"Ed25519","kid":"{KID}","kty":"OKP","use":"sig","x":"{x}","sub":"{sub}","username":"w4r3z"}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn the_address_a_token_must_carry_is_the_one_listed_with_its_key() {
        let named = "https://repolex.ai/soul/Soul/w4r3z";
        let jwks = jwks_with_sub(named);
        let nowhere = Path::new("/nowhere/grants.json");
        // The listed address is accepted and is what the caller is known by.
        let t = sign(&header(), &claims(named, "subtexture", NOW - 10, NOW + 3600), &key());
        assert_eq!(verify_subtexture(&t, &jwks, nowhere, NOW).unwrap().subject, named);
        // The address built from the key's id is no longer this agent's.
        assert!(verify_subtexture(&good(), &jwks, nowhere, NOW).unwrap_err().contains("different agent"));
        // And a key list with no address on the key still means the old one.
        assert!(check(&t).unwrap_err().contains("different agent"));
        assert_eq!(check(&good()).unwrap().subject, me());
    }

    #[test]
    fn a_grant_signed_under_the_old_address_is_refused_once_the_key_lists_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let grants = grants_file(dir.path(), "g1", &x_of(&service_key()), false);
        assert!(check_with(&good_acting(), &grants).is_ok());
        let jwks = jwks_with_sub("https://repolex.ai/soul/Soul/w4r3z");
        assert!(verify_subtexture(&good_acting(), &jwks, &grants, NOW).unwrap_err().contains("different identity"));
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
        assert_eq!(seen.unwrap(), Caller { subject: me(), actor: None });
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
