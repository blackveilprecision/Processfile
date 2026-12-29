//! Uses the program like a person does, on temporary repositories.
#![allow(dead_code)]

use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const AUTOMATIC: &str = include_str!("../../examples/greeting/automatic.yaml");
pub const RUN: [&str; 3] = ["run", "--input", "../task.md"];
pub const APPROVAL: &str = include_str!("../../examples/greeting/approval.yaml");

/// A command for a stage, which waits until what `Project::when_asked` was told is done.
pub const ASK: &str = "asked=\"$PROCESSFILE_HOME/../asked\"; touch \"$asked\"; \
                       for n in $(seq 400); do [ -e \"$asked\" ] || break; sleep 0.05; done; [ ! -e \"$asked\" ]";

/// Fails if it does not happen. A busy machine can need a multiple of the usual time.
pub fn until(what: &str, mut happened: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !happened() {
        assert!(
            begin.elapsed() < Duration::from_secs(120),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub struct Project {
    directory: tempfile::TempDir,
}

pub struct Result {
    pub code: i32,
    pub text: String,
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// The usual `PATH`, but no agent can be started from it.
pub fn path() -> String {
    static WITHOUT: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let place = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-agents");
        for name in ["claude", "codex"] {
            install("none.sh", &place.join(name));
        }
        place
    });
    let usual = std::env::var("PATH").unwrap();
    format!("{}:{usual}", WITHOUT.display())
}

/// Puts one of the fakes there, under the name of a program. Several tests can do that at once.
pub fn install(fake: &str, program: &Path) {
    let place = program.parent().unwrap();
    fs::create_dir_all(place).unwrap();
    let new = tempfile::NamedTempFile::new_in(place).unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fakes");
    fs::copy(from.join(fake), new.path()).unwrap();
    // `cargo mutants` can copy the sources without this. Then the next program of this name on the `PATH` would be started,
    // which is the real one.
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(new.path(), executable).unwrap();
    new.into_temp_path().persist(program).unwrap();
}

/// Runs the program, and checks that whatever a run waits for, it says why, and how to go on.
pub fn outcome(command: &mut Command, environment: &[(&str, &str)]) -> Result {
    let output = command.envs(environment.iter().copied()).output().unwrap();
    let mut text = String::from_utf8(output.stdout).unwrap();
    text.push_str(std::str::from_utf8(&output.stderr).unwrap());
    let code = output.status.code().unwrap();
    if code == 10 || code == 11 {
        let (_, after) = text.split_once("  Reason:    ").expect(&text);
        let (_, commands) = after.split_once("  Possible now:\n").expect(&text);
        assert!(!after.starts_with('\n'), "{text}");
        assert!(commands.starts_with("    processfile "), "{text}");
    }
    Result { code, text }
}

/// Without the settings of whoever runs the tests, or of a run that they are a check of. And without a login: should a
/// real agent be started in spite of `path`, it can ask no model, and uses up nothing.
pub fn command(program: &str) -> Command {
    static NO_LOGIN: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let place = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-login");
        fs::create_dir_all(&place).unwrap();
        place
    });
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        if ["ANTHROPIC", "CLAUDE", "CODEX", "OPENAI"]
            .iter()
            .any(|of| name.contains(of))
        {
            command.env_remove(name);
        }
    }
    command
        .env("CLAUDE_CONFIG_DIR", &*NO_LOGIN)
        .env("CODEX_HOME", &*NO_LOGIN)
        .env("PATH", path())
        .env_remove("PROCESSFILE_RUN")
        .env_remove("PROCESSFILE_ATTEMPT")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

impl Project {
    /// The example, committed on `main`, with this script for the mock.
    pub fn new(script: &str) -> Self {
        let project = Project {
            directory: tempfile::tempdir().unwrap(),
        };
        copy(Path::new("examples/greeting/project"), &project.path(""));
        fs::write(project.directory.path().join("task.md"), "Do it.").unwrap();
        project.write(".processfile/mock.yaml", script);
        project.git(&["init", "--quiet", "--initial-branch=main"]);
        project.git(&["config", "user.name", "Owner"]);
        project.git(&["config", "user.email", "owner@localhost"]);
        project.commit("Initial");
        project
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.directory.path().join("project").join(path)
    }

    /// The state directory. Its path contains a space on purpose.
    pub fn home(&self) -> PathBuf {
        self.directory.path().join("the state")
    }

    pub fn write(&self, path: &str, content: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.path(path)).unwrap()
    }

    pub fn replace(&self, path: &str, old: &str, new: &str) {
        let text = self.read(path);
        assert!(text.contains(old), "{old}");
        self.write(path, &text.replacen(old, new, 1));
    }

    pub fn git(&self, arguments: &[&str]) -> String {
        self.git_in(&self.path(""), arguments)
    }

    pub fn git_in(&self, directory: &Path, arguments: &[&str]) -> String {
        let mut command = command("git");
        command.arg("-C").arg(directory).args(arguments);
        let output = command.output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "git {arguments:?}: {error}");
        String::from_utf8(output.stdout).unwrap().trim_end().into()
    }

    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// The program, in the repository.
    pub fn command(&self, arguments: &[&str]) -> Command {
        let mut command = command(env!("CARGO_BIN_EXE_processfile"));
        command
            .args(arguments)
            .current_dir(self.path(""))
            .env("PROCESSFILE_HOME", self.home());
        command
    }

    pub fn cli(&self, arguments: &[&str]) -> Result {
        self.cli_with(arguments, &[])
    }

    pub fn cli_with(&self, arguments: &[&str], environment: &[(&str, &str)]) -> Result {
        outcome(&mut self.command(arguments), environment)
    }

    /// Has the program killed at this point, like in a crash, and returns what it said until then.
    pub fn crash(&self, arguments: &[&str], point: &str) -> String {
        let mut command = self.command(arguments);
        let output = command.env("PROCESSFILE_FAULT", point).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.signal(), Some(9), "{point}: {text}");
        text
    }

    /// Starts the program and does not wait for it.
    pub fn start(&self, arguments: &[&str]) -> Child {
        let mut command = self.command(arguments);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command.spawn().unwrap()
    }

    /// The latest run.
    pub fn latest(&self) -> Option<String> {
        let result = self.cli(&["status", "--json"]);
        let runs: Value = serde_json::from_str(&result.text).ok()?;
        Some(runs[0]["run"].as_str()?.into())
    }

    /// Starts a run, expects this exit code, and returns the run's identifier.
    pub fn run(&self, code: i32) -> String {
        let result = self.cli(&["run", "--input", "../task.md"]);
        assert_eq!(result.code, code, "{}", result.text);
        result.text.split(' ').nth(1).unwrap().into()
    }

    pub fn status(&self, run: &str) -> Value {
        let result = self.cli(&["status", run, "--json"]);
        assert_eq!(result.code, 0, "{}", result.text);
        serde_json::from_str(&result.text).unwrap()
    }

    pub fn inspect(&self, run: &str) -> Value {
        let result = self.cli(&["inspect", run, "--json"]);
        assert_eq!(result.code, 0, "{}", result.text);
        serde_json::from_str(&result.text).unwrap()
    }

    pub fn decide(&self, run: &str, action: &str, code: i32) -> String {
        self.decide_with(run, &[action], code)
    }

    /// A decision with options such as `--message`, and what the program says then.
    pub fn decide_with(&self, run: &str, options: &[&str], code: i32) -> String {
        let status = self.status(run);
        let point = status["decide_for"].as_str().unwrap();
        let result = self.cli(&[&["decide", run], options, &["--for", point]].concat());
        assert_eq!(result.code, code, "{}", result.text);
        result.text
    }

    /// Lets a stage have this done in the project of the user, by running `ASK`. It cannot do that itself.
    pub fn when_asked(&self, how: &str) {
        let [place, asked] = ["", "../asked"].map(|path| self.path(path));
        let how = how.to_string();
        std::thread::spawn(move || {
            while place.exists() {
                if asked.exists() {
                    let mut shell = command("sh");
                    let done = shell.args(["-ec", &how]).current_dir(&place).status();
                    if done.is_ok_and(|status| status.success()) {
                        let _ = fs::remove_file(&asked);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }

    /// What the engine's clone says.
    pub fn clone(&self, arguments: &[&str]) -> String {
        let clones = fs::read_dir(self.home().join("repositories")).unwrap();
        self.git_in(&clones.last().unwrap().unwrap().path(), arguments)
    }

    /// The tip of the target.
    pub fn main(&self) -> String {
        self.git(&["rev-parse", "refs/heads/main"])
    }

    /// What the user has not committed, and what Git ignores.
    pub fn changes(&self) -> String {
        self.git(&[
            "status",
            "--porcelain",
            "--ignored",
            "--untracked-files=all",
        ])
    }
}

/// A project whose agents and checks note every launch, with its attempt.
pub fn counted(script: &str) -> Project {
    let project = Project::new("{}");
    let note = "echo \"$PROCESSFILE_ATTEMPT $1\" >> \"$PROCESSFILE_HOME/../launches\"";
    project.write("note.sh", note);
    let (mut noted, mut stage) = (String::new(), "");
    for line in script.lines() {
        stage = line.strip_suffix(':').unwrap_or(stage);
        let note = format!("  - - run: sh note.sh {stage}\n    - ");
        noted += &(line.replace("  - - ", &note) + "\n");
    }
    project.write(".processfile/mock.yaml", &noted);
    project.replace(
        "Processfile.yaml",
        "sh test.sh",
        "sh note.sh behavior && sh test.sh",
    );
    project.replace(
        "Processfile.yaml",
        "sh -n greet.sh",
        "sh note.sh syntax && sh -n greet.sh",
    );
    project.commit("Count");
    project
}

/// Nothing is ever launched twice for the same attempt.
pub fn assert_launched_once(project: &Project) {
    let launches = fs::read_to_string(project.path("../launches")).unwrap();
    let mut lines: Vec<_> = launches.lines().collect();
    let count = lines.len();
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(lines.len(), count, "{launches}");
}

/// Runs all cases at the same time, each with a project of its own.
pub fn each<T: Send>(cases: impl IntoIterator<Item = T>, test: impl Fn(T) + Sync) {
    std::thread::scope(|scope| {
        for case in cases {
            scope.spawn(|| test(case));
        }
    });
}

/// The stages that came to a result, in order.
pub fn completed(project: &Project, run: &str) -> Vec<String> {
    let inspected = project.inspect(run);
    let events = inspected["events"].as_array().unwrap().iter();
    let ends = events.map(|event| &event["entry"]["Event"]["Finished"]["end"]["Completed"]);
    ends.filter_map(|result| Some(result.as_object()?.keys().next()?.clone()))
        .collect()
}

/// Goes on until the run ends with this code, whatever the program is killed at in between.
pub fn recover(project: &Project, run: &str, points: &[String], code: i32) {
    for point in points {
        let mut command = project.command(&["resume", run]);
        command.env("PROCESSFILE_FAULT", point).output().unwrap();
    }
    for _ in 0..4 {
        let result = project.cli(&["resume", run]);
        if result.code == code {
            return;
        }
        assert_eq!(result.code, 10, "{}", result.text);
    }
    panic!("{}", project.cli(&["inspect", run]).text);
}

/// A `PATH` with which this happens before a `git` command with these arguments. `$real` is the usual `git`, and
/// `user` is the same as the user calls it, without any repository that the engine has named.
pub fn own_git(project: &Project, arguments: &str, before: &str) -> String {
    let find = Command::new("sh").args(["-c", "command -v git"]).output();
    let git = String::from_utf8(find.unwrap().stdout).unwrap();
    let place = project.path("../bin");
    fs::create_dir(&place).unwrap();
    let own = format!(
        "#!/bin/sh\nreal='{}'\nuser() {{ (unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE; \"$real\" \"$@\"); }}\ncase \"$*\" in *'{arguments}'*)\n{before};;\nesac\nexec \"$real\" \"$@\"\n",
        git.trim()
    );
    fs::write(place.join("git"), own).unwrap();
    fs::set_permissions(place.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    format!("{}:{}", place.display(), path())
}

/// Starts a run with such a `git`.
pub fn with_own_git(project: &Project, arguments: &str, before: &str) -> Child {
    let mut engine = project.command(&RUN);
    engine.env("PATH", own_git(project, arguments, before));
    engine.stdout(Stdio::null()).spawn().unwrap()
}

/// Starts a run with a `git` that waits for `go` before a command with these arguments, and returns when it does.
pub fn with_slow_git(project: &Project, arguments: &str) -> Child {
    let wait = format!(
        "touch '{0}/waits'; while [ -d '{0}' ] && [ ! -e '{0}/go' ]; do sleep 0.05; done",
        project.path("..").display()
    );
    let engine = with_own_git(project, arguments, &wait);
    until("git", || project.path("../waits").exists());
    engine
}

pub fn let_go(project: &Project) {
    fs::write(project.path("../go"), "").unwrap();
}

impl Project {
    pub fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.home().join("processfile.db")).unwrap()
    }

    pub fn published(&self) {
        self.db()
            .execute_batch(
                "DROP TABLE feedback; DROP TABLE corrections; DROP TRIGGER defects_once; PRAGMA user_version=5;",
            )
            .unwrap();
    }

    /// The published reader's version gate and run and defect queries.
    pub fn read_published(&self) {
        self.read_earlier(5);
    }

    pub fn before_feedback(&self) {
        self.db()
            .execute_batch("DROP TABLE feedback; PRAGMA user_version=6;")
            .unwrap();
    }

    pub fn read_earlier(&self, schema: i32) {
        let db = self.db();
        for (name, expected) in [("application_id", 0x50724669), ("user_version", schema)] {
            assert_eq!(
                db.pragma_query_value(None, name, |r| r.get::<_, i32>(0))
                    .unwrap(),
                expected
            );
        }
        let mut runs = db.prepare("SELECT id FROM runs").unwrap();
        for id in runs.query_map([], |r| r.get::<_, String>(0)).unwrap() {
            let id = id.unwrap();
            let (version, state): (u32, String) = db
                .query_row(
                    "SELECT state_version, sequence, state FROM runs WHERE id=?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(version, 8);
            serde_json::from_str::<processfile::engine::Run>(&state).unwrap();
            let mut query=db.prepare("SELECT number, run, merge_commit, message, severity, recorded_at FROM defects WHERE run=?1 ORDER BY number").unwrap();
            let mut rows = query.query([&id]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                row.get::<_, String>(3).unwrap();
            }
            if schema == 6 {
                let mut query = db.prepare("SELECT defect, number, after_defects, recorded_at, message, severity FROM corrections WHERE run = ?1 ORDER BY number").unwrap();
                let mut rows = query.query([id]).unwrap();
                while let Some(row) = rows.next().unwrap() {
                    row.get::<_, u32>(0).unwrap();
                    row.get::<_, String>(3).unwrap();
                }
            }
        }
    }

    pub fn dump(&self) -> std::collections::BTreeMap<String, Vec<Vec<rusqlite::types::Value>>> {
        let db = self.db();
        let mut dump = std::collections::BTreeMap::new();
        let mut tables = db
            .prepare("SELECT name FROM sqlite_schema WHERE type='table'")
            .unwrap();
        for table in tables
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|row| row.unwrap())
            .chain(["sqlite_schema".into(), "user_version".into()])
        {
            let sql = if table == "user_version" {
                "PRAGMA user_version".into()
            } else {
                format!("SELECT * FROM {table}")
            };
            let mut query = db.prepare(&sql).unwrap();
            let n = query.column_count();
            let rows = query
                .query_map([], |r| (0..n).map(|i| r.get(i)).collect())
                .unwrap();
            dump.insert(table, rows.map(|row| row.unwrap()).collect());
        }
        dump
    }
}

pub fn ok(p: &Project, args: &[&str]) -> String {
    let result = p.cli(args);
    assert_eq!(result.code, 0, "{args:?}: {}", result.text);
    result.text
}

pub fn next_run(p: &Project, script: &str) {
    p.write("messages/greeting.txt", "Hello\n");
    p.write(".processfile/mock.yaml", script);
    p.commit("Prepare another change");
}

pub fn files(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut result = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            result.extend(files(&path));
        } else {
            result.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    result
}

pub fn assumption() -> String {
    AUTOMATIC.replace("assumptions: []","assumptions: [{ question: Which greeting?, selected: Warm, confidence: Medium, lasting_consequences: false }]")
}
