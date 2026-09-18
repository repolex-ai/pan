//! Store registry — turns each configured directory into (id, store root).
//!
//! Two kinds of entry, told apart by what is on disk, never by a flag:
//!
//! - A **soul repo** (a git repository): the store lives at `<repo>/.pan`
//!   (gitignored — media is never git history) and its id is the FIRST SIX
//!   characters of the repo's genesis hash (`700c5b`), the same six that
//!   name the soul's folder on the media volume. Declared once by git; pand
//!   derives, never assigns.
//! - A **bare store directory**: the store IS the directory and its id is
//!   the first six characters of its own `pan.yml` `storage_id`.
//!
//! THE STORE ID IS SIX CHARACTERS (goodlux, 2026-09-18): six lowercase hex
//! digits, everywhere — the health list, every `/stores/<id>/…` route,
//! `<pan/Store/<id>>`, the Instance node's endpoint, log lines, the media
//! folder. The full 40-character hash appears nowhere a person, a path, an
//! IRI or a query sees; a store whose declared id cannot give six hex digits
//! is a configuration error at start.
//!
//! Ids must be unique across the machine — two entries resolving to one id is
//! a configuration error, reported at start.

use anyhow::{anyhow, Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreEntry {
    pub id: String,
    /// The store root (`<repo>/.pan` or the bare directory).
    pub root: PathBuf,
    /// The configured path as written (what `default:` is matched against).
    pub declared: PathBuf,
    pub is_repo: bool,
}

pub fn resolve_all(declared: &[PathBuf]) -> Result<Vec<StoreEntry>> {
    let mut out = Vec::with_capacity(declared.len());
    let mut seen: HashSet<String> = HashSet::new();
    for p in declared {
        let e = resolve_one(p)?;
        if !seen.insert(e.id.clone()) {
            return Err(anyhow!(
                "two configured stores share the id {}: check the stores list in the pand config",
                e.id
            ));
        }
        out.push(e);
    }
    Ok(out)
}

pub fn resolve_one(declared: &Path) -> Result<StoreEntry> {
    if declared.join(".git").exists() {
        let sha = genesis_sha(declared).with_context(|| {
            format!(
                "{} is a git repository but its genesis SHA could not be read",
                declared.display()
            )
        })?;
        return Ok(StoreEntry {
            id: store_id_from(&sha, declared)?,
            root: declared.join(".pan"),
            declared: declared.to_path_buf(),
            is_repo: true,
        });
    }
    let cfg = crate::config::PanConfig::load(declared)?;
    Ok(StoreEntry {
        id: store_id_from(&cfg.storage_id, declared)?,
        root: declared.to_path_buf(),
        declared: declared.to_path_buf(),
        is_repo: false,
    })
}

/// How long a store id is: six characters (goodlux, 2026-09-18).
pub const STORE_ID_LEN: usize = 6;

/// The store id from a declared identity (a genesis hash, or a bare
/// store's `storage_id`): its first six characters, which must be lowercase
/// hex digits. Anything else is a plain error naming the store.
pub fn store_id_from(declared_id: &str, declared: &Path) -> Result<String> {
    let id: String = declared_id.trim().chars().take(STORE_ID_LEN).collect();
    validate_store_id(&id).with_context(|| {
        format!(
            "store {}: its id must begin with {STORE_ID_LEN} lowercase hex digits (0-9, a-f); got {:?}",
            declared.display(),
            declared_id.trim()
        )
    })?;
    Ok(id)
}

/// Exactly six lowercase hex digits.
pub fn validate_store_id(id: &str) -> Result<()> {
    if id.len() == STORE_ID_LEN && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(anyhow!("not a store id: {id:?}"))
    }
}

/// The repo's genesis SHA: `.lex/repo.yml` `genesis_sha:` is the declared
/// authority (git-lex writes it); git itself is the recompute of last resort.
pub fn genesis_sha(repo: &Path) -> Result<String> {
    let repo_yml = repo.join(".lex").join("repo.yml");
    if let Ok(raw) = std::fs::read_to_string(&repo_yml) {
        for line in raw.lines() {
            if let Some(v) = line.trim_start().strip_prefix("genesis_sha:") {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() {
                    return Ok(v.to_string());
                }
            }
        }
    }
    let out = Command::new("git")
        .args(["rev-list", "--max-parents=0", "HEAD"])
        .current_dir(repo)
        .output()
        .context("run git rev-list")?;
    if !out.status.success() {
        return Err(anyhow!("git rev-list failed in {}", repo.display()));
    }
    let sha = String::from_utf8_lossy(&out.stdout)
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .to_string();
    if sha.is_empty() {
        return Err(anyhow!("no commits in {}", repo.display()));
    }
    Ok(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_dir_uses_the_first_six_of_its_pan_yml_id() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("pan.yml"),
            "storage_id: \"0000000000000000000000000000000000000000\"\n",
        )
        .unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "000000");
        assert_eq!(e.root, dir.path());
        assert!(!e.is_repo);
    }

    #[test]
    fn repo_uses_the_first_six_of_its_genesis_and_dot_pan() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join(".lex")).unwrap();
        std::fs::write(
            dir.path().join(".lex/repo.yml"),
            "kit: soul\ngenesis_sha: 700c5bd4a969723107c1b92b83c0f1ec1497d9d4\n",
        )
        .unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "700c5b");
        assert_eq!(e.root, dir.path().join(".pan"));
        assert!(e.is_repo);
    }

    /// The id is exactly six lowercase hex characters, never the whole
    /// hash and never a word (goodlux, 2026-09-18).
    #[test]
    fn a_store_id_is_exactly_six_lowercase_hex_characters() {
        let here = Path::new("/x");
        assert_eq!(
            store_id_from("700c5bd4a969723107c1b92b83c0f1ec1497d9d4", here).unwrap(),
            "700c5b"
        );
        assert_eq!(store_id_from("abc123", here).unwrap(), "abc123");
        for bad in ["scratch", "default", "ABC123", "abc12", "", "700C5B"] {
            let err = store_id_from(bad, here).unwrap_err().to_string();
            assert!(err.contains("six lowercase hex"), "{bad:?}: {err}");
        }
        assert!(validate_store_id("700c5b").is_ok());
        assert!(validate_store_id("700c5bd4").is_err(), "not longer");
    }

    #[test]
    fn duplicate_ids_are_refused() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join("pan.yml"), "storage_id: abc123\n").unwrap();
        std::fs::write(b.path().join("pan.yml"), "storage_id: abc123ff\n").unwrap();
        let err = resolve_all(&[a.path().to_path_buf(), b.path().to_path_buf()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("share the id abc123"), "{err}");
    }
}
