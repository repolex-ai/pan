//! Store registry — turns each configured directory into a named store.
//!
//! Two kinds of entry, told apart by what is on disk, never by a flag:
//!
//! - A **soul repo** (a git repository): the store lives at `<repo>/.pan`
//!   (gitignored — media is never git history) and it is named by the
//!   `username:` its `.lex/repo.yml` declares: `s3lk13`. A soul repo with no
//!   username is a configuration error, reported at start.
//! - A **bare store directory**: the store IS the directory and its name comes
//!   from its own `pan.yml` (`storage_id`, defaulting to "default"), cut to
//!   six characters.
//!
//! THE NAME, EVERYWHERE SOMEBODY ELSE CAN SEE (goodlux, 2026-11-20). The
//! routes, `<pan/Store/…>`, the Instance's endpoint, `/health`, `/stores` and
//! the log lines all carry the user name, never any cut of the genesis hash:
//! a person reading a URL can tell whose store it is. The first six
//! characters of the genesis hash survive in exactly one place, `folder`, the
//! name of the store's folder on the media volume, which nothing outside pand
//! is handed.
//!
//! Names must be unique across the machine — two entries resolving to one
//! name is a configuration error, reported at start.

use anyhow::{anyhow, Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreEntry {
    /// The store's name: what the routes, the graph and the logs call it.
    pub id: String,
    /// The store's folder name on the media volume. Never shown to a caller.
    pub folder: String,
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
                "two configured stores share the name {}: check the stores list in the pand config",
                e.id
            ));
        }
        out.push(e);
    }
    Ok(out)
}

/// How many characters of the declared identity name a store's media folder
/// (and a bare store).
pub const STORE_ID_LEN: usize = 6;

/// The first [`STORE_ID_LEN`] characters of whatever declared a store — the
/// genesis SHA of a soul repo (its media folder), or a bare directory's
/// `storage_id` (its name and its media folder). Characters, not bytes, so a
/// non-ASCII id cannot be cut mid-character.
pub fn store_id(declared_id: &str) -> Result<String> {
    let id: String = declared_id
        .trim()
        .chars()
        .take(STORE_ID_LEN)
        .collect::<String>()
        .to_lowercase();
    if id.is_empty() {
        return Err(anyhow!("a store id cannot be empty"));
    }
    Ok(id)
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
            id: username(declared)?,
            folder: store_id(&sha)?,
            root: declared.join(".pan"),
            declared: declared.to_path_buf(),
            is_repo: true,
        });
    }
    let cfg = crate::config::PanConfig::load(declared)?;
    let id = store_id(&cfg.storage_id)?;
    Ok(StoreEntry {
        folder: id.clone(),
        id,
        root: declared.to_path_buf(),
        declared: declared.to_path_buf(),
        is_repo: false,
    })
}

/// One top-level key of `<repo>/.lex/repo.yml`, as written, without quotes.
fn repo_yml_value(repo: &Path, key: &str) -> Option<String> {
    let raw = std::fs::read_to_string(repo.join(".lex").join("repo.yml")).ok()?;
    let prefix = format!("{key}:");
    raw.lines()
        .filter_map(|line| line.strip_prefix(&prefix))
        .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
        .find(|v| !v.is_empty())
}

/// The soul's user name, which is the store's name: `username:` in
/// `<repo>/.lex/repo.yml`.
pub fn username(repo: &Path) -> Result<String> {
    let file = repo.join(".lex").join("repo.yml");
    let Some(name) = repo_yml_value(repo, "username") else {
        return Err(anyhow!(
            "{} has no username: line, so the store in {} has no name. \
             pand names a soul's store by its user name. Add username: to that file, \
             or take the folder out of the stores list in the pand config.",
            file.display(),
            repo.display()
        ));
    };
    if !crate::address::valid_username(&name) {
        return Err(anyhow!(
            "{} has username: {name}, which cannot be used in a URL. \
             A user name is lower-case letters and digits, with at least one letter after f, \
             so it can never be mistaken for a hash.",
            file.display()
        ));
    }
    Ok(name)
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
    fn bare_dir_uses_its_pan_yml_id_cut_to_six() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pan.yml"), "storage_id: scratchpad\n").unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "scratc");
        assert_eq!(e.root, dir.path());
        assert!(!e.is_repo);
    }

    #[test]
    fn the_all_zeros_bare_store_is_six_zeros() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("pan.yml"),
            "storage_id: \"0000000000000000000000000000000000000000\"\n",
        )
        .unwrap();
        assert_eq!(resolve_one(dir.path()).unwrap().id, "000000");
    }

    /// A soul's store is named by its user name; the genesis SHA only names
    /// the media folder, cut to six (goodlux, 2026-11-20).
    #[test]
    fn a_soul_store_is_named_by_its_username() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join(".lex")).unwrap();
        std::fs::write(
            dir.path().join(".lex/repo.yml"),
            "kit: soul\nusername: s3lk13\ngenesis_sha: 700c5bd4a969723107c1b92b83c0f1ec1497d9d4\n",
        )
        .unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "s3lk13");
        assert_eq!(e.folder, "700c5b");
        assert_eq!(e.folder.chars().count(), STORE_ID_LEN);
    }

    #[test]
    fn an_upper_case_id_is_lowered() {
        assert_eq!(store_id("700C5BD4A9").unwrap(), "700c5b");
    }

    #[test]
    fn an_empty_id_is_refused() {
        assert!(store_id("   ").is_err());
    }

    #[test]
    fn repo_uses_declared_genesis_and_dot_pan() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join(".lex")).unwrap();
        std::fs::write(
            dir.path().join(".lex/repo.yml"),
            "kit: soul\nusername: \"w4r3z\"\ngenesis_sha: abc123\n",
        )
        .unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "w4r3z");
        assert_eq!(e.folder, "abc123");
        assert_eq!(e.root, dir.path().join(".pan"));
        assert!(e.is_repo);
    }

    #[test]
    fn a_soul_repo_with_no_username_is_refused_and_says_what_to_add() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join(".lex")).unwrap();
        std::fs::write(dir.path().join(".lex/repo.yml"), "genesis_sha: abc123\n").unwrap();
        let why = resolve_one(dir.path()).unwrap_err().to_string();
        assert!(why.contains("has no username: line"), "{why}");
    }

    #[test]
    fn a_username_that_reads_as_a_hash_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join(".lex")).unwrap();
        std::fs::write(
            dir.path().join(".lex/repo.yml"),
            "username: 700c5b\ngenesis_sha: 700c5bd4\n",
        )
        .unwrap();
        assert!(resolve_one(dir.path()).is_err());
    }

    #[test]
    fn duplicate_ids_are_refused() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join("pan.yml"), "storage_id: same\n").unwrap();
        std::fs::write(b.path().join("pan.yml"), "storage_id: same\n").unwrap();
        assert!(resolve_all(&[a.path().to_path_buf(), b.path().to_path_buf()]).is_err());
    }
}
