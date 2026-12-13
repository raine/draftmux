//! Managed pictures are immutable. Undo can leave files unreferenced until
//! the draft is deleted, so redo and earlier revisions can still use them.
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::sha256;

const PREFIX: &str = "images/draftmux-";

fn digest(src: &str) -> Option<&str> {
    let (hash, ext) = src.strip_prefix(PREFIX)?.split_once('.')?;
    (hash.len() == 64
        && hash.bytes().all(|c| c.is_ascii_hexdigit())
        && matches!(ext, "png" | "jpg" | "gif" | "webp"))
    .then_some(hash)
}

fn directory(dir: &Path) -> bool {
    dir.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Resolve only the exact relative names generated for this draft. Never
/// follow a symlink in place of a draft, its images directory or a picture.
pub fn path(dir: &Path, src: &str) -> Option<PathBuf> {
    digest(src)?;
    let path = dir.join(src);
    (directory(dir)
        && directory(&dir.join("images"))
        && path.symlink_metadata().is_ok_and(|m| m.is_file()))
    .then_some(path)
}

fn read(dir: &Path, src: &str) -> Result<Vec<u8>> {
    let path = path(dir, src).with_context(|| format!("Missing or unsafe draft image: {src}"))?;
    let bytes = fs::read(&path)?;
    ensure!(
        Some(sha256(&bytes).as_str()) == digest(src),
        "Draft image changed: {src}"
    );
    Ok(bytes)
}

/// Absolute paths for the handoff, in first-use order. Only intact files
/// in this draft can become upload candidates, never linked-file assets.
pub fn referenced(dir: &Path, sources: &[String]) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for src in sources {
        if digest(src).is_some() && seen.insert(src) && read(dir, src).is_ok() {
            paths.push(std::path::absolute(dir.join(src))?);
        }
    }
    Ok(paths)
}

/// Save one decoded and validated picture, returning its Markdown destination.
pub fn store(dir: &Path, bytes: &[u8], ext: &str) -> Result<String> {
    let src = format!("{PREFIX}{}.{ext}", sha256(bytes));
    ensure!(digest(&src).is_some(), "Unsupported image format");
    ensure!(directory(dir), "Missing or unsafe draft directory");
    install(dir, &src, bytes)?;
    Ok(src)
}

fn install(dir: &Path, src: &str, bytes: &[u8]) -> Result<()> {
    let images = dir.join("images");
    match fs::create_dir(&images) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            ensure!(
                directory(&images),
                "{} is not a regular directory",
                images.display()
            );
        }
        result => result?,
    }
    let dest = dir.join(src);
    let mut file = tempfile::NamedTempFile::new_in(&images)?;
    file.write_all(bytes)?;
    match file.persist_noclobber(&dest) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
            ensure!(
                dest.symlink_metadata()?.is_file() && fs::read(&dest)? == bytes,
                "Refusing to overwrite {}",
                dest.display()
            );
            Ok(())
        }
        Err(e) => Err(e.error.into()),
    }
}

/// Called only after checking for an external edit to the linked file.
pub(crate) fn export(dir: &Path, file: &Path, sources: &[String]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for src in sources {
        if digest(src).is_none() || !seen.insert(src) {
            continue;
        }
        let parent = file.parent().context("Missing linked file directory")?;
        ensure!(
            directory(parent) && !file.is_symlink(),
            "Cannot save pictures beside a symlink"
        );
        // Opening an exported document as a new draft leaves its existing
        // pictures in the repository. They already resolve there.
        if read(parent, src).is_ok() {
            continue;
        }
        let bytes = read(dir, src)?;
        install(parent, src, &bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_requires_an_intact_managed_picture() {
        let draft = tempfile::tempdir().unwrap();
        let dir = draft.path();
        let src = store(dir, b"first", "jpg").unwrap();
        let other = store(dir, b"second", "png").unwrap();
        let sources = vec![
            other.clone(),
            src.clone(),
            other.clone(),
            format!("../{src}"),
            format!("./{src}"),
            format!("images/../{src}"),
            dir.join(&src).display().to_string(),
            "images/logo.png".into(),
            "https://example.org/a.png".into(),
        ];
        fs::write(dir.join("images/logo.png"), "unrelated").unwrap();
        assert_eq!(
            referenced(dir, &sources).unwrap(),
            [dir.join(&other), dir.join(&src)]
        );
        fs::write(dir.join(&src), b"changed").unwrap();
        fs::remove_file(dir.join(&other)).unwrap();
        assert!(referenced(dir, &sources).unwrap().is_empty());
        assert!(store(dir, b"first", "jpg").is_err());
        assert!(store(dir, b"first", "../invalid").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_never_supply_uploads_or_redirect_writes() {
        use std::os::unix::fs::symlink;
        let draft = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = draft.path();
        let src = store(dir, b"private", "png").unwrap();
        let path = dir.join(&src);
        let secret = outside.path().join("secret");
        fs::rename(&path, &secret).unwrap();
        symlink(&secret, &path).unwrap();
        let sources = [src.clone()];
        assert!(referenced(dir, &sources).unwrap().is_empty());
        assert!(store(dir, b"private", "png").is_err());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(dir.join("images")).unwrap();
        symlink(outside.path(), dir.join("images")).unwrap();
        assert!(store(dir, b"another", "png").is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        let original = tempfile::tempdir().unwrap();
        store(original.path(), b"private", "png").unwrap();
        assert!(export(original.path(), &dir.join("file.md"), &sources).is_err());
        assert_eq!(fs::read(secret).unwrap(), b"private");
    }
}
