//! Process definitions: what is accepted, what is explained, and what a snapshot keeps.

mod common;
use common::*;
use processfile::config::{self, Snapshot, WorkingCopy};
use processfile::git::{self, Git};
use processfile::model::*;
use std::fs;
use std::process::{Command, Output};

fn valid() -> Files {
    let files = files(&Limits::default(), false, "Review.");
    let text = definition(&files)
        .replace("type: mock, script: a.yaml", "type: codex")
        .replace("type: mock, script: b.yaml", "type: claude-code");
    files.with("Processfile.yaml", &text)
}

fn definition(files: &Files) -> String {
    String::from_utf8(files.0["Processfile.yaml"].clone()).unwrap()
}

/// The problems after replacing one part of a valid definition.
fn problems(old: &str, new: &str) -> String {
    let text = definition(&valid());
    assert!(text.contains(old), "{old}");
    let changed = valid().with("Processfile.yaml", &text.replacen(old, new, 1));
    match Snapshot::resolve(&changed) {
        Ok(_) => String::new(),
        Err(problems) => problems.iter().map(|p| format!("{p}\n")).collect(),
    }
}

#[test]
fn valid_definition_becomes_a_process() {
    let snapshot = Snapshot::resolve(&valid()).unwrap();
    let process = snapshot.process("base", environment()).unwrap();
    assert_eq!(process.limits, Limits::default());
    assert_eq!(process.blocking_severity, Severity::High);
    assert_eq!(process.checks.len(), 3);
    assert_eq!(process.snapshot, snapshot.id());
    // One real agent is enough, in whatever role, for a person to be asked.
    let text = definition(&valid());
    for (a, b, real) in [
        ("codex", "claude-code", true),
        ("codex, model: m-6.3", "mock, script: plan.md", true),
        ("mock, script: plan.md", "claude-code", true),
        ("mock, script: plan.md", "mock, script: plan.md", false),
    ] {
        let text = text.replace("codex", a).replace("claude-code", b);
        let snapshot = Snapshot::resolve(&valid().with("Processfile.yaml", &text)).unwrap();
        let process = snapshot.process("base", environment()).unwrap();
        assert_eq!(process.real_runtime, real, "{a} {b}");
    }
    // Prompts and trusted files are kept. A shared file belongs to the candidate.
    let files: Vec<_> = snapshot.files().keys().collect();
    assert_eq!(
        files,
        ["Processfile.yaml", "lint.sh", "plan.md", "review.md"]
    );
}

/// The example is a complete definition of a project that has the files it names, with the prompts to copy.
#[test]
fn example_with_real_agents_is_valid() {
    let example = fs::read_to_string("examples/rust-project/Processfile.yaml").unwrap();
    let kept = [
        ".processfile/arbitrate.md",
        ".processfile/challenge.md",
        ".processfile/check-plan.md",
        ".processfile/implement.md",
        ".processfile/plan.md",
        ".processfile/review.md",
        "Processfile.yaml",
        "lint.sh",
    ];
    let mut files = Files(Default::default()).with("Cargo.toml", "[package]");
    for path in kept {
        let prompt = path.strip_prefix(".processfile/");
        let prompt =
            prompt.map(|name| fs::read_to_string(format!("examples/prompts/{name}")).unwrap());
        files = files.with(path, prompt.as_deref().unwrap_or("Some content."));
    }
    let files = files.with("Processfile.yaml", &example);

    // As a person would check it: committed to the target, with the program itself.
    let directory = write(&files);
    let user = Git::at(directory.path());
    let author = [
        "-c",
        "user.name=Owner",
        "-c",
        "user.email=owner@localhost",
        "-c",
        "commit.gpgSign=false",
    ];
    for arguments in [
        &["init", "--quiet", "--initial-branch=main"][..],
        &["add", "--all"],
        &[&author[..], &["commit", "--quiet", "-m", "Initial"]].concat(),
    ] {
        user.run(arguments).unwrap();
    }
    let output = processfile(&directory, &["validate"]);
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(0), "{error}");

    let definition = git::definition(&user, Some("main")).unwrap();
    let files_kept: Vec<_> = definition.snapshot.files().keys().collect();
    assert_eq!(files_kept, kept);
    // It says that these are the defaults.
    assert_eq!(definition.config.limits, config::Limits::default());
    let process = definition.snapshot.process("base", environment()).unwrap();
    assert!(process.checks.values().all(|check| check.required));

    // Every file that it names is needed.
    for path in files.0.keys() {
        let mut without = files.clone();
        without.0.remove(path);
        let problems = Snapshot::resolve(&without).unwrap_err();
        assert_eq!(problems.len(), 1, "{problems:?}");
        let expected = format!("`{path}` does not exist");
        assert_eq!(problems[0].message, expected);
    }
}

/// The files that the README puts together for the small example with real agents.
#[test]
fn greeting_example_with_real_agents_is_valid() {
    let mut files = Files(Default::default());
    for name in [
        "plan",
        "check-plan",
        "implement",
        "review",
        "challenge",
        "arbitrate",
    ] {
        let prompt = fs::read_to_string(format!("examples/prompts/{name}.md")).unwrap();
        files = files.with(&format!(".processfile/{name}.md"), &prompt);
    }
    let test = fs::read_to_string("examples/greeting/project/test.sh").unwrap();
    let example = fs::read_to_string("examples/greeting/real.yaml").unwrap();
    let files = files.with("test.sh", &test);
    let files = files.with("Processfile.yaml", &example);
    let snapshot = Snapshot::resolve(&files).unwrap();
    let process = snapshot.process("base", environment()).unwrap();
    assert!(process.real_runtime);
    assert_eq!(process.limits.stage_attempts, 12);
}

#[test]
fn mistakes_are_refused_and_explained() {
    let cases = [
        ("version: 1", "version: 2", "version 2 is not supported"),
        ("version: 1\n", "", "missing field `version`"),
        (
            "target: main",
            "target: main\ntarget: other",
            "duplicate mapping key: target",
        ),
        (
            "  replans: 2",
            "  replans: 2\n  replans: 9",
            "duplicate mapping key: replans",
        ),
        (
            "required: true",
            "required: true, required: false",
            "duplicate mapping key: required",
        ),
        (
            "target: main",
            "target: main\nresaerch: true",
            "unknown field `resaerch`",
        ),
        // Only the machine settings can enable focused rechecks (#53), never a repository.
        (
            "target: main",
            "target: main\nfocused_rechecks: true",
            "unknown field `focused_rechecks`",
        ),
        ("  replans: 2", "  replan: 2", "unknown field `replan`"),
        ("required: true", "requird: true", "unknown field `requird`"),
        (
            "type: codex",
            "type: codex, script: plan.md",
            "runtimes.a.script: is needed for the type `mock`, and only there",
        ),
        ("type: codex", "type: mock", "runtimes.a.script: is needed"),
        ("type: codex", "type: other", "unknown variant `other`"),
        (
            "type: codex",
            "type: codex, model: --oss",
            "runtimes.a.model: is not the name",
        ),
        (
            "type: codex",
            "type: codex, model: ''",
            "runtimes.a.model: is not the name",
        ),
        (
            "type: codex",
            "type: codex, model: a b",
            "runtimes.a.model: is not the name",
        ),
        (
            "type: codex",
            "type: mock, script: plan.md, model: m",
            "runtimes.a.model: the type `mock` has none",
        ),
        (
            "runtime: a",
            "runtime: c",
            "roles.planner.runtime: there is no runtime `c`",
        ),
        (
            "prompt: plan.md",
            "prompt: none.md",
            "roles.planner.prompt: `none.md` does not exist",
        ),
        ("prompt: plan.md", "prompt: ../plan.md", "must not contain"),
        ("prompt: plan.md", "prompt: /plan.md", "is not relative"),
        ("prompt: plan.md", "prompt: .git/config", "belongs to Git"),
        (
            "[product.toml]",
            "[prodct.toml]",
            "checks.unit.shared_files: `prodct.toml` does not exist",
        ),
        (
            "[lint.sh]",
            "[lnt.sh]",
            "checks.lint.trusted_files: `lnt.sh` does not exist",
        ),
        (
            "trusted_files: [lint.sh]",
            "trusted_files: [lint.sh], shared_files: [lint.sh]",
            "cannot be both",
        ),
        (
            "command: ./unit",
            "command: ' '",
            "checks.unit.command: is empty",
        ),
        (
            "run_on: [pre_merge]",
            "run_on: []",
            "checks.lint.run_on: is empty",
        ),
        (
            "run_on: [pre_merge]",
            "run_on: [post_merge]",
            "unknown variant `post_merge`",
        ),
        ("  advice:", "  a b:", "checks.a b: a name consists of"),
        (
            "timeout: 2h",
            "timeout: 2 hours",
            "is not a timeout from 1s to 24h",
        ),
        (
            "timeout: 2h",
            "timeout: 25h",
            "is not a timeout from 1s to 24h",
        ),
        (
            "timeout: 2h",
            "timeout: 0s",
            "is not a timeout from 1s to 24h",
        ),
        (
            "stage_attempts: 40",
            "stage_attempts: 1001",
            "limits.stage_attempts: 1001 is not between 0 and 1000",
        ),
        (
            "replans: 2",
            "replans: 101",
            "limits.replans: 101 is not between 0 and 100",
        ),
        ("replans: 2", "replans: -1", "invalid u32"),
        (
            "docs/**",
            "docs/{a",
            "approval.automatic_paths: error parsing glob",
        ),
        ("'#\\[test'", "'#[test'", "tests.content: regex parse error"),
    ];
    for (old, new, expected) in cases {
        let problems = problems(old, new);
        assert!(problems.contains(expected), "{new}: {problems}");
    }
    // The position is part of the message.
    assert!(problems("target: main", "target: main\ntarget: x").contains("Processfile.yaml:3:1"));
}

#[test]
fn limits_at_their_bounds_are_accepted() {
    for (old, new) in [
        ("stage_attempts: 40", "stage_attempts: 1000"),
        ("stage_attempts: 40", "stage_attempts: 0"),
        ("replans: 2", "replans: 100"),
        ("timeout: 2h", "timeout: 24h"),
        ("timeout: 2h", "timeout: 1s"),
    ] {
        assert_eq!(problems(old, new), "", "{new}");
    }
}

#[test]
fn all_problems_are_reported_at_once() {
    let text = definition(&valid()).replace("runtime: a", "runtime: c");
    let mut files = valid().with("Processfile.yaml", &text).with("lint.sh", " ");
    files.0.remove("review.md");
    files.0.insert("plan.md".into(), vec![0xff]);
    let problems = Snapshot::resolve(&files).unwrap_err();
    let text: Vec<_> = problems.iter().map(ToString::to_string).collect();
    for expected in [
        "no runtime `c`",
        "`review.md` does not exist",
        "`lint.sh` is empty",
        "`plan.md` is not UTF-8",
    ] {
        assert!(
            text.iter().any(|p| p.contains(expected)),
            "{expected}: {text:?}"
        );
    }
    let missing = Snapshot::resolve(&Files(Default::default())).unwrap_err();
    assert_eq!(missing[0].message, "`Processfile.yaml` does not exist");
}

#[test]
fn only_what_a_change_affects_gets_another_digest() {
    let process = |files: Files| {
        let snapshot = Snapshot::resolve(&files).unwrap();
        snapshot.process("base", environment()).unwrap()
    };
    let before = process(valid());
    let after = process(valid().with("lint.sh", "exit 1"));
    assert_ne!(after.snapshot, before.snapshot);
    assert_ne!(after.checks["lint"], before.checks["lint"]);
    assert_eq!(after.checks["unit"], before.checks["unit"]);
    assert_eq!(after.reviewer, before.reviewer);

    let after = process(valid().with("review.md", "Review better."));
    assert_ne!(after.reviewer, before.reviewer);
    assert_eq!(after.plan_checker, before.plan_checker);
    assert_eq!(after.checks, before.checks);
    // Another comment is another snapshot, but the same process.
    let text = format!("{}# why\n", definition(&valid()));
    let mut after = process(valid().with("Processfile.yaml", &text));
    assert_ne!(after.snapshot, before.snapshot);
    after.snapshot = before.snapshot.clone();
    assert_eq!(after, before);
}

fn write(files: &Files) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    for (path, content) in &files.0 {
        let path = directory.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    directory
}

fn processfile(directory: &tempfile::TempDir, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_processfile"))
        .args(arguments)
        .current_dir(directory.path())
        .env("PROCESSFILE_HOME", directory.path().join("state"))
        .output()
        .unwrap()
}

#[test]
fn validate_checks_the_working_copy() {
    let directory = write(&valid());
    let id = Snapshot::resolve(&valid()).unwrap().id();
    let output = processfile(&directory, &["validate", "--worktree"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains(id.as_str())
    );
    // The resolved definition shows defaults that the file does not mention.
    let output = processfile(&directory, &["validate", "--worktree", "--json"]);
    let shown: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(shown["process"]["limits"]["feedback"], 3);
    assert_eq!(shown["process"]["roles"]["planner"]["timeout"], "1800s");
    assert_eq!(shown["snapshot"], id.as_str());

    fs::remove_file(directory.path().join("review.md")).unwrap();
    let output = processfile(&directory, &["validate", "--worktree"]);
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("roles.reviewer.prompt: `review.md` does not exist"),
        "{error}"
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn validate_does_not_pass_off_the_working_copy_as_the_target() {
    // There is no target outside of a repository, however good the files are.
    let output = processfile(&write(&valid()), &["validate"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("not a git repository"), "{error}");
}

#[cfg(unix)]
#[test]
fn working_copy_does_not_follow_links() {
    let directory = write(&valid());
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "Plan something else.").unwrap();
    let prompt = directory.path().join("plan.md");
    fs::remove_file(&prompt).unwrap();
    std::os::unix::fs::symlink(outside.path(), prompt).unwrap();
    let problems = Snapshot::resolve(&WorkingCopy(directory.path().into())).unwrap_err();
    assert!(problems[0].message.contains("symbolic link"));
}

#[test]
fn prerequisites_do_not_change_what_a_pass_means() {
    let original = "command: ./unit";
    let with = |fields: &str| format!("{original}, requires: {{ {fields} }}");
    for fields in [
        "command: ' '",
        "cpus: 0",
        "memory: 0GiB",
        "disk: 1GB",
        "disk: 1.5MiB",
        "memory: 18446744073709551615GiB",
        "cpu: 1",
    ] {
        assert!(!problems(original, &with(fields)).is_empty(), "{fields}");
    }
    let text = definition(&valid()).replace(
        original,
        &with("command: test -w ., cpus: 2, memory: 1GiB, disk: 5MiB"),
    );
    let process = |files: Files| {
        Snapshot::resolve(&files)
            .unwrap()
            .process("base", environment())
            .unwrap()
    };
    let changed = process(valid().with("Processfile.yaml", &text));
    assert_eq!(process(valid()).checks, changed.checks);
}
