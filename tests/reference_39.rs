//! Keep the reference in step with the parser and the files in this repository.

mod common;
use common::{Files, environment};
use processfile::config::{self, Snapshot};
use processfile::git::Git;
use processfile::model;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

const EXAMPLE: &str = include_str!("../examples/reference/Processfile.yaml");
const KEPT: [&str; 10] = [
    "Processfile.yaml",
    "examples/greeting/automatic.yaml",
    "examples/prompts/arbitrate.md",
    "examples/prompts/challenge.md",
    "examples/prompts/check-plan.md",
    "examples/prompts/implement.md",
    "examples/prompts/plan.md",
    "examples/prompts/review.md",
    "scripts/check.sh",
    "scripts/word-budget.sh",
];

fn files() -> Files {
    let mut files = Files(Default::default()).with("Processfile.yaml", EXAMPLE);
    for path in KEPT[1..]
        .iter()
        .copied()
        .chain(["Cargo.toml", "Cargo.lock"])
    {
        assert!(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(path).is_file(),
            "{path}"
        );
        files = files.with(path, "Example content.");
    }
    files
}

fn resolve(value: &Value) -> config::Config {
    Snapshot::resolve(&files().with("Processfile.yaml", &value.to_string()))
        .unwrap()
        .config()
        .unwrap()
}

#[test]
fn reference_resolves_with_default_limits() {
    let snapshot = Snapshot::resolve(&files()).unwrap();
    assert_eq!(snapshot.files().keys().collect::<Vec<_>>(), KEPT);
    assert_eq!(snapshot.config().unwrap().limits, config::Limits::default());
    let process = snapshot.process("base", environment()).unwrap();
    assert_eq!(process.limits, model::Limits::default());
    assert_eq!(process.blocking_severity, model::Severity::High);
    assert!(process.real_runtime);
}

#[test]
fn every_option_is_written_out() {
    fn check_keys(resolved: &Value, written: &Value, path: &str) {
        if let Value::Object(fields) = resolved {
            for (name, field) in fields {
                let path = format!("{path}.{name}");
                let value = written
                    .get(name)
                    .unwrap_or_else(|| panic!("missing {path}"));
                check_keys(field, value, &path);
            }
        }
    }

    let written = serde_saphyr::from_str(EXAMPLE).unwrap();
    let config = Snapshot::resolve(&files()).unwrap().config().unwrap();
    check_keys(&serde_json::to_value(&config).unwrap(), &written, "process");
    // These two fields are omitted when absent.
    assert!(
        config
            .runtimes
            .values()
            .any(|runtime| runtime.model.is_some())
    );
    assert!(
        config
            .runtimes
            .values()
            .any(|runtime| runtime.script.is_some())
    );
}

#[test]
fn omitting_documented_defaults_preserves_the_definition() {
    let original = Snapshot::resolve(&files()).unwrap().config().unwrap();
    let mut value: Value = serde_saphyr::from_str(EXAMPLE).unwrap();
    for key in ["research", "allow_no_required_checks", "review", "limits"] {
        value.as_object_mut().unwrap().remove(key);
    }
    for role in ["planner", "plan_checker", "challenger", "arbiter"] {
        value["roles"][role]
            .as_object_mut()
            .unwrap()
            .remove("timeout");
    }
    for key in ["trusted_files", "shared_files"] {
        value["checks"]["formatting"]
            .as_object_mut()
            .unwrap()
            .remove(key);
    }
    assert_eq!(resolve(&value), original);

    value["checks"]["suite"]
        .as_object_mut()
        .unwrap()
        .remove("timeout");
    assert_eq!(resolve(&value).checks["suite"].timeout.seconds, 1800);

    for key in ["tests", "approval", "checks"] {
        value.as_object_mut().unwrap().remove(key);
    }
    value["allow_no_required_checks"] = json!(true);
    let config = resolve(&value);
    assert!(config.tests.paths.is_empty() && config.tests.content.is_empty());
    assert!(config.approval.automatic_paths.is_empty() && config.approval.human_paths.is_empty());
    assert!(config.checks.is_empty());
}

#[test]
fn both_triggers_work_with_each_blocking_severity() {
    let mut value: Value = serde_saphyr::from_str(EXAMPLE).unwrap();
    value["checks"]["suite"]["run_on"] = json!(["post_implementation", "pre_merge"]);
    for severity in ["low", "medium", "high", "critical"] {
        value["review"]["blocking_severity"] = json!(severity);
        assert_eq!(resolve(&value).checks["suite"].run_on.len(), 2);
    }
}

#[test]
fn validate_accepts_the_worktree_and_the_commit() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for (path, content) in files().0 {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }
    let validate = |option: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_processfile"))
            .args(["validate", option])
            .current_dir(root)
            .env("PROCESSFILE_HOME", root.join("state"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    validate("--worktree");

    let git = Git::at(root);
    git.run(&["init", "--quiet", "--initial-branch=main"])
        .unwrap();
    git.run(&["add", "--all"]).unwrap();
    git.run(&[
        "-c",
        "user.name=Owner",
        "-c",
        "user.email=owner@localhost",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "--quiet",
        "-m",
        "Initial",
    ])
    .unwrap();
    let output: Value = serde_json::from_slice(&validate("--json")).unwrap();
    assert!(output["commit"].is_string());
    assert_eq!(output["process"]["limits"]["feedback"], 3);
}
