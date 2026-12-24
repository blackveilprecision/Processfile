//! Uses the program like a person does, on temporary repositories.
#![allow(dead_code)]

use serde_json::Value;
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const AUTOMATIC: &str = include_str!("../../examples/greeting/automatic.yaml");
pub const APPROVAL: &str = include_str!("../../examples/greeting/approval.yaml");

/// Fails if it does not happen soon.
pub fn until(what: &str, mut happened: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !happened() {
        assert!(
            begin.elapsed() < Duration::from_secs(30),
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

/// Without the settings of whoever runs the tests, or of a run that they are a check of.
fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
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
        let mut command = self.command(arguments);
        let output = command.envs(environment.iter().copied()).output().unwrap();
        let mut text = String::from_utf8(output.stdout).unwrap();
        text.push_str(std::str::from_utf8(&output.stderr).unwrap());
        Result {
            code: output.status.code().unwrap(),
            text,
        }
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
