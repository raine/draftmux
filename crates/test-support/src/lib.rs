//! Helpers for tests in several crates.

#![cfg(unix)]

use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Makes `link` an executable running `script`: a hard link to one copy that
/// every test with the same script shares, kept in the target directory.
///
/// macOS assesses each new executable file the first time it runs, about a
/// fifth of a second, one file at a time for the whole system, so a script
/// written afresh in each test makes tests running together wait for each
/// other. A hard link to an assessed file isn't assessed again. A script
/// that would differ between tests reads what differs from files next to
/// itself or from its environment instead.
///
/// Where the two are on different filesystems, `link` is a copy.
pub fn link_script(link: &Path, script: &str) {
    let shared = shared_script(script);
    match fs::hard_link(&shared, link) {
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {
            fs::copy(&shared, link).unwrap();
        }
        linked => linked.unwrap(),
    }
}

/// The shared copy of `script`, written if it isn't there yet.
fn shared_script(script: &str) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    script.hash(&mut hasher);
    // The test binary is in `target/<profile>/deps`.
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().parent().unwrap().join("test-scripts");
    let name = format!("{:016x}", hasher.finish());
    let shared = dir.join(&name);
    if shared.exists() {
        return shared;
    }
    fs::create_dir_all(&dir).unwrap();
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{name}.{}.{write}.tmp", std::process::id()));
    write_executable(&tmp, script);
    // The first copy stays: replacing it would change the file links made
    // meanwhile point to, and have it assessed again.
    match fs::hard_link(&tmp, &shared) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        linked => linked.unwrap(),
    }
    fs::remove_file(&tmp).unwrap();
    shared
}

/// Writes through a child process so this process never has the script
/// open for writing: a process another test forks meanwhile would inherit
/// that descriptor until it execs, and executing the script would then fail
/// with "Text file busy".
fn write_executable(path: &Path, contents: &str) {
    let mut writer = Command::new("/bin/sh")
        .args(["-c", "cat >\"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writer
        .stdin
        .take()
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
    assert!(writer.wait().unwrap().success());
}
