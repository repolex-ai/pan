//! Store registry — turns each configured directory into a named store.
//!
//! Two kinds of entry, told apart by what is on disk, never by a flag:
//!
//! - A **soul repo** (a git repository): the store lives at `<repo>/.pan`
//!   (gitignored — media is never git history) and it is named by the
//!   `username:` its `.lex/repo.yml` declares: `s3lk13`. A soul repo with no
//!   username is a configuration error, reported at start.
//! - A **bare store directory**: the store IS the directory and its name is
//!   the `storage_id` in its own `pan.yml`, whole, `default` when the file
//!   does not say. A Pan set up on its own, with no souls, has one such store.
//!
//! THE NAME, EVERYWHERE (goodlux, 2026-11-20). The routes, `<pan/Store/…>`,
//! the Instance's endpoint, `/health`, `/stores`, the log lines and the
//! store's folder on a media volume all carry the name. No hash and no cut of
//! one names a store anywhere, so a person reading a URL or a folder listing
//! can tell whose store it is.
//!
//! Names must be unique across the machine — two entries resolving to one
//! name is a configuration error, reported at start.

use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreEntry {
    /// The store's name: what the routes, the graph and the logs call it.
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
                "two configured stores share the name {}: check the stores list in the pand config",
                e.id
            ));
        }
        out.push(e);
    }
    Ok(out)
}

/// A bare store's name, from its `storage_id`: letters, digits, `-` and
/// `_`, since it goes in a URL as written.
pub fn bare_name(storage_id: &str, file: &Path) -> Result<String> {
    let name = storage_id.trim();
    let fits = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !fits {
        return Err(anyhow!(
            "{} has storage_id: {name:?}, which cannot name a store. \
             Use letters, digits, - and _, for example storage_id: default",
            file.display()
        ));
    }
    Ok(name.to_string())
}

pub fn resolve_one(declared: &Path) -> Result<StoreEntry> {
    if declared.join(".git").exists() {
        return Ok(StoreEntry {
            id: username(declared)?,
            root: declared.join(".pan"),
            declared: declared.to_path_buf(),
            is_repo: true,
        });
    }
    let cfg = crate::config::PanConfig::load(declared)?;
    Ok(StoreEntry {
        id: bare_name(&cfg.storage_id, &declared.join("pan.yml"))?,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_store_is_named_by_its_storage_id_whole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pan.yml"), "storage_id: scratchpad\n").unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "scratchpad");
        assert_eq!(e.root, dir.path());
        assert!(!e.is_repo);
    }

    /// A Pan set up on its own: no pan.yml line needed, the store is `default`.
    #[test]
    fn a_bare_store_that_names_nothing_is_called_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(resolve_one(dir.path()).unwrap().id, "default");
    }

    #[test]
    fn a_bare_store_name_that_cannot_go_in_a_url_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pan.yml"), "storage_id: \"my store\"\n").unwrap();
        assert!(resolve_one(dir.path()).is_err());
    }

    /// A soul's store is named by its user name and nothing in the entry is
    /// derived from the genesis SHA (goodlux, 2026-11-20).
    #[test]
    fn a_soul_store_is_named_by_its_username() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join(".lex")).unwrap();
        std::fs::write(
            dir.path().join(".lex/repo.yml"),
            "kit: soul\nusername: \"s3lk13\"\ngenesis_sha: 700c5bd4a969723107c1b92b83c0f1ec1497d9d4\n",
        )
        .unwrap();
        let e = resolve_one(dir.path()).unwrap();
        assert_eq!(e.id, "s3lk13");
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
