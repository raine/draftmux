//! `models`: the models Claude Code lists at `initialize`.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A `claude` that runs fake-claude with `script`, recording into `dir`.
fn fake_claude(dir: &Path, script: &str) -> PathBuf {
    fs::write(dir.join("script-0"), script).unwrap();
    let program = dir.join("claude");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\nFAKE_CLAUDE_DIR='{}' exec '{}' \"$@\"\n",
            dir.display(),
            env!("CARGO_BIN_EXE_fake-claude")
        ),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    program
}

#[test]
fn lists_the_models_initialize_reports() {
    let tmp = tempfile::tempdir().unwrap();
    let program = fake_claude(
        tmp.path(),
        r#">>> {"type":"control_request","request_id":"x","request":{"subtype":"initialize"}}
{"type":"control_response","response":{"subtype":"success","request_id":"x","response":{"models":[{"value":"opus","resolvedModel":"claude-opus-5-5","displayName":"Opus 5.5","supportedEffortLevels":["low","max"]},{"value":"haiku","displayName":"Haiku"}]}}}
### hang
"#,
    );
    let config = tmp.path().join("config");
    let models = draftmux_claude_rpc::models(
        &program,
        &[],
        Some(&config),
        tmp.path(),
        Duration::from_secs(10),
    )
    .unwrap();
    let values: Vec<_> = models.iter().map(|m| m.value.as_str()).collect();
    assert_eq!(values, ["opus", "haiku"]);
    assert_eq!(models[0].effort_levels, ["low", "max"]);
    assert_eq!(models[0].resolved_model.as_deref(), Some("claude-opus-5-5"));

    let record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join("record-0")).unwrap()).unwrap();
    assert_eq!(record["env"]["CLAUDE_CONFIG_DIR"], config.to_str().unwrap());
    let args = record["args"].as_array().unwrap();
    assert!(
        args.contains(&"--no-session-persistence".into()),
        "{args:?}"
    );
}

#[test]
fn reports_a_claude_that_exits_without_answering() {
    let tmp = tempfile::tempdir().unwrap();
    let program = fake_claude(tmp.path(), "### stderr Not logged in\n### exit 1\n");
    let err = draftmux_claude_rpc::models(&program, &[], None, tmp.path(), Duration::from_secs(10))
        .unwrap_err();
    assert!(err.contains("Not logged in"), "{err}");
}
