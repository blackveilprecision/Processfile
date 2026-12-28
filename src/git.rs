//! Running Git, and reading the trusted process definition from the target branch (§3).
//!
//! Every command names its repository and its commits. None of them runs a hook, asks a question or follows a Git
//! environment that the caller happens to have. In the user's repository, the user's configuration counts. In those of the
//! engine, nothing counts but what the engine has set there itself.

use crate::config::{self, Config, Problem, Snapshot, Source, WorkingCopy};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;

pub type Failure = Box<dyn std::error::Error + Send + Sync>;

/// These would redirect a command to another repository, index or configuration (`git rev-parse --local-env-vars`), or
/// put another name on its commits than the configuration does.
const REDIRECTIONS: [&str; 23] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_ATTR_SOURCE",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
    "GIT_AUTHOR_DATE",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_COMMITTER_DATE",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_NAME",
];

/// The commands of the engine that only read. They run no hook.
const READING: [&str; 13] = [
    "cat-file",
    "check-ref-format",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "ls-files",
    "ls-tree",
    "merge-base",
    "merge-tree",
    "rev-parse",
    "show",
    "show-ref",
];

pub fn without_redirections(command: &mut Command) -> &mut Command {
    for name in REDIRECTIONS {
        command.env_remove(name);
    }
    command
}

fn reads(command: &OsStr) -> bool {
    READING.iter().any(|name| command == *name)
}

/// A repository or one of its worktrees.
#[derive(Clone, Debug)]
pub struct Git {
    directory: PathBuf,
    owner: Owner,
    index: Option<PathBuf>,
    /// Every command inherits this file, which is locked. The lock is only gone when all of them have ended.
    lock: Option<Arc<File>>,
}

#[derive(Clone, Debug)]
enum Owner {
    /// Git finds the repository like for the user, and follows the user's configuration.
    User,
    /// This is the repository, whatever is in the directory. No other configuration, attributes or excludes are read than
    /// those in it and in the examined files, so no agent, check or setting of the user has a part in the result.
    Engine(PathBuf),
}

/// Gives up what it holds when it is dropped, or when this program ends.
pub struct Hold(Child);

impl Drop for Hold {
    fn drop(&mut self) {
        // Without input the transaction is aborted.
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// One changed file. Renames are a deletion and an addition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub old: Entry,
    pub new: Entry,
}

/// A file as a tree records it. A file that does not exist has the mode `000000`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub mode: String,
    pub object: String,
}

impl Entry {
    pub fn exists(&self) -> bool {
        self.mode != "000000"
    }

    pub fn is_submodule(&self) -> bool {
        self.mode == "160000"
    }
}

impl Git {
    /// The user's.
    pub fn at(directory: impl Into<PathBuf>) -> Self {
        Git {
            directory: directory.into(),
            owner: Owner::User,
            index: None,
            lock: None,
        }
    }

    /// The same repository. Its commands keep the lock of this file, even if they outlive this program.
    pub fn held_by(self, lock: Arc<File>) -> Self {
        Git {
            lock: Some(lock),
            ..self
        }
    }

    /// Another worktree of the user, whose commands keep the same lock.
    pub fn beside(&self, directory: impl Into<PathBuf>) -> Self {
        Git {
            directory: directory.into(),
            index: None,
            ..self.clone()
        }
    }

    /// A repository of the engine without files, whose commands keep the same lock.
    pub fn engine(&self, directory: impl Into<PathBuf>) -> Self {
        let directory = directory.into();
        Git {
            owner: Owner::Engine(directory.clone()),
            ..self.beside(directory)
        }
    }

    /// The same repository of the engine, with the files in this directory. Whatever else is there says nothing about them.
    pub fn on(&self, files: impl Into<PathBuf>) -> Self {
        Git {
            directory: files.into(),
            ..self.clone()
        }
    }

    /// The same repository with another index, which need not exist yet.
    pub fn with_index(&self, index: PathBuf) -> Self {
        Git {
            index: Some(index),
            ..self.clone()
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn command<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Result<Command, Failure> {
        let mut command = self.bare_command();
        match &self.owner {
            Owner::User if arguments.first().is_some_and(|name| reads(name.as_ref())) => {}
            Owner::User => {
                // Since Git 2.54, configured hooks do not need a directory. Each has to be switched off by its name, which
                // may contain anything.
                let mut hooks = self.bare_command();
                hooks.args(["config", "-z", "--name-only", "--get-regexp", r"^hook\."]);
                let hooks = hooks.output()?;
                let hooks = match hooks.status.code() {
                    Some(1) => String::new(),
                    _ => text(successful(hooks)?)?,
                };
                let names = hooks.split_terminator('\0');
                let names = names.filter_map(|key| Some(key.rsplit_once('.')?.0));
                let names: BTreeSet<_> = names.filter(|name| *name != "hook").collect();
                command.env("GIT_CONFIG_COUNT", names.len().to_string());
                for (n, name) in names.iter().enumerate() {
                    command.env(format!("GIT_CONFIG_KEY_{n}"), format!("{name}.enabled"));
                    command.env(format!("GIT_CONFIG_VALUE_{n}"), "false");
                }
            }
            Owner::Engine(repository) => {
                command
                    .env("GIT_DIR", repository)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_ATTR_NOSYSTEM", "1");
                if self.directory != *repository {
                    command.env("GIT_WORK_TREE", &self.directory);
                }
                // A workspace, which can be made again after a power failure.
                if repository.parent() == Some(&self.directory) {
                    command.args(["-c", "core.fsync=none"]);
                }
                // Without a configuration, Git still looks for these two in the user's directory.
                for setting in [
                    "core.attributesFile=/dev/null",
                    "core.excludesFile=/dev/null",
                ] {
                    command.args(["-c", setting]);
                }
            }
        }
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        command.args(arguments);
        Ok(command)
    }

    /// What all commands have in common.
    fn bare_command(&self) -> Command {
        let mut command = Command::new("git");
        // None of these commands reads its input, unless it gets another one. The file is empty.
        let lock = self.lock.as_ref().and_then(|lock| lock.try_clone().ok());
        without_redirections(&mut command)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("LC_ALL", "C")
            // For the clone, whose logs are read directly. Git keeps the references of an existing repository as they are.
            .env("GIT_DEFAULT_REF_FORMAT", "files")
            .stdin(lock.map_or_else(Stdio::null, Stdio::from))
            .arg("-C")
            .arg(&self.directory)
            .arg("--literal-pathspecs");
        for setting in [
            "core.hooksPath=/dev/null",
            "core.fsmonitor=false",
            // An index is copied as one file.
            "core.splitIndex=false",
            "gc.auto=0",
            "maintenance.auto=false",
            // Somebody else may be at work on a reference, or a command of an engine that was killed may be giving it up.
            "core.filesRefLockTimeout=3000",
            // What a reference says is on disk before it gets its name.
            "core.fsync=reference",
        ] {
            command.args(["-c", setting]);
        }
        command
    }

    /// The output, without the line end.
    pub fn run<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Result<String, Failure> {
        text(successful(self.command(arguments)?.output()?)?)
    }

    /// Runs a command that reads this and prints nothing. All of the input is there before it begins, so it never sees only
    /// a part of it.
    pub fn feed(&self, arguments: &[&str], input: &str) -> Result<(), Failure> {
        let mut file = tempfile::tempfile()?;
        file.write_all(input.as_bytes())?;
        file.rewind()?;
        let mut command = self.command(arguments)?;
        // The input takes the place of the lock, which the command must keep nevertheless.
        let lock = self
            .lock
            .as_ref()
            .map(|lock| lock.try_clone())
            .transpose()?;
        command
            .stdin(file)
            .stdout(lock.map_or_else(Stdio::null, Stdio::from))
            .stderr(Stdio::piped());
        successful(command.spawn()?.wait_with_output()?).map(|_| ())
    }

    /// The answer of a command that says no with exit code 1.
    pub fn ask<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Result<bool, Failure> {
        let output = self.command(arguments)?.output()?;
        if output.status.code() == Some(1) {
            return Ok(false);
        }
        successful(output).map(|_| true)
    }

    /// The commit that a full reference points to, or `None` if there is no such reference. One that is damaged or cannot be
    /// read is a failure.
    pub fn commit(&self, reference: &str) -> Result<Option<String>, Failure> {
        if !self.ask(&["show-ref", "--verify", "--quiet", reference])? {
            // That is also what it says if it cannot read the reference. Only this tells the difference, by ending with 2.
            // shortcut: before 2.43, Git does not know it, ends with 129, and the first answer counts; go without that as
            // soon as a newer Git is required.
            let exists = ["show-ref", "--exists", reference];
            let output = self.command(&exists)?.output()?;
            if let Some(0 | 2 | 129) = output.status.code() {
                return Ok(None);
            }
            // Nor can it look for `a/b` if there is an `a`, but then there is no `a/b`.
            let mut shorter = reference;
            while let Some((parent, _)) = shorter.rsplit_once('/') {
                if self.ask(&["show-ref", "--verify", "--quiet", parent])? {
                    return Ok(None);
                }
                shorter = parent;
            }
            return successful(output).map(|_| None);
        }
        let commit = format!("{reference}^{{commit}}");
        self.run(&["rev-parse", "--verify", "--end-of-options", &commit])
            .map(Some)
    }

    /// Fixes `HEAD` and the branch that it names, if they are at this commit. Nobody can change either as long as the
    /// result exists: it is a transaction of Git that is prepared and never committed.
    pub fn hold_head(&self, commit: &str) -> Result<Hold, Failure> {
        let mut child = self
            .command(&["update-ref", "--stdin"])?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let request = format!("start\nverify HEAD {commit}\nprepare\n");
        let input = child.stdin.as_mut().ok_or("no input")?;
        input.write_all(request.as_bytes())?;
        let output = child.stdout.take().ok_or("no output")?;
        let mut answers = BufReader::new(output).lines();
        let mut hold = Hold(child);
        for expected in ["start: ok", "prepare: ok"] {
            if answers.next().transpose()?.as_deref() != Some(expected) {
                let mut message = String::new();
                if let Some(mut errors) = hold.0.stderr.take() {
                    errors.read_to_string(&mut message)?;
                }
                return Err(message.trim().to_string().into());
            }
        }
        Ok(hold)
    }

    pub fn tree(&self, commit: &str) -> Result<String, Failure> {
        let tree = format!("{commit}^{{tree}}");
        self.run(&["rev-parse", "--verify", "--end-of-options", &tree])
    }

    pub fn changes(&self, old: &str, new: &str) -> Result<Vec<Change>, Failure> {
        let output = self.run(&["diff-tree", "-r", "-z", "--raw", "--no-renames", old, new])?;
        let mut parts = output.split_terminator('\0');
        let mut changes = Vec::new();
        while let (Some(head), Some(path)) = (parts.next(), parts.next()) {
            let fields: Vec<_> = head.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old, new, _] = fields[..] else {
                return Err(format!("unexpected output of git diff-tree: {head}").into());
            };
            let entry = |mode: &str, object: &str| Entry {
                mode: mode.into(),
                object: object.into(),
            };
            changes.push(Change {
                path: path.into(),
                old: entry(old_mode, old),
                new: entry(new_mode, new),
            });
        }
        Ok(changes)
    }

    /// The new name of every file that was renamed, by the old one. They are found like in a merge.
    pub fn renames(&self, old: &str, new: &str) -> Result<BTreeMap<String, String>, Failure> {
        let output = self.run(&[
            "diff-tree",
            "-r",
            "-z",
            "--name-status",
            "--diff-filter=R",
            "--find-renames=50%",
            "-l7000",
            old,
            new,
        ])?;
        let mut parts = output.split_terminator('\0').map(String::from);
        let mut renames = BTreeMap::new();
        while let (Some(_), Some(old), Some(new)) = (parts.next(), parts.next(), parts.next()) {
            renames.insert(old, new);
        }
        Ok(renames)
    }

    /// Merges two commits without touching any reference or file, and returns the tree and what conflicts, if anything does.
    /// This needs Git 2.38. The attributes of the files come from this worktree.
    pub fn merge_trees(
        &self,
        ours: &str,
        theirs: &str,
    ) -> Result<(String, Option<BTreeSet<String>>), Failure> {
        let mut arguments = vec!["merge-tree", "--write-tree", "-z", "--name-only"];
        arguments.extend(["--no-messages", ours, theirs]);
        let mut output = self.command(&arguments)?.output()?;
        // It ends the same way if it cannot read a commit, but then names no tree. Not every conflict belongs to a file.
        let conflicts = output.status.code() == Some(1) && !output.stdout.is_empty();
        if !conflicts {
            output = successful(output)?;
        }
        let output = text(output)?;
        let mut parts = output.split_terminator('\0').map(String::from);
        let tree = parts.next().ok_or("unexpected output of git merge-tree")?;
        Ok((tree, conflicts.then(|| parts.collect())))
    }

    /// One path of a tree.
    pub fn entry(&self, tree: &str, path: &str) -> Result<Option<Entry>, Failure> {
        let output = self.run(&["ls-tree", "-z", "--full-tree", tree, "--", path])?;
        let Some((head, _)) = output.split_once('\t') else {
            return Ok(None);
        };
        match head.split(' ').collect::<Vec<_>>()[..] {
            [mode, _, object] => Ok(Some(Entry {
                mode: mode.into(),
                object: object.into(),
            })),
            _ => Err(format!("unexpected output of git ls-tree: {head}").into()),
        }
    }

    pub fn blob(&self, object: &str) -> Result<Vec<u8>, Failure> {
        let output = self.command(&["cat-file", "blob", object])?.output()?;
        Ok(successful(output)?.stdout)
    }

    /// The contents of many files at once, in the same order.
    pub fn blobs(&self, objects: &[&str]) -> Result<Vec<Vec<u8>>, Failure> {
        let mut input = tempfile::tempfile()?;
        for object in objects {
            writeln!(input, "{object}")?;
        }
        input.rewind()?;
        let mut command = self.command(&["cat-file", "--batch"])?;
        let output = successful(command.stdin(input).output()?)?.stdout;
        let mut rest = output.as_slice();
        let mut contents = Vec::new();
        for object in objects {
            let unexpected = || format!("git cat-file did not return {object}");
            let end = rest.iter().position(|b| *b == b'\n');
            let (head, content) = rest.split_at(end.ok_or_else(unexpected)?);
            let size = std::str::from_utf8(head)?.rsplit(' ').next();
            let size: usize = size.and_then(|s| s.parse().ok()).ok_or_else(unexpected)?;
            let content = &content[1..];
            contents.push(content.get(..size).ok_or_else(unexpected)?.to_vec());
            rest = content.get(size + 1..).ok_or_else(unexpected)?;
        }
        Ok(contents)
    }

    /// Copies one commit, or another object, from another repository, and keeps it under this reference.
    pub fn fetch(&self, from: &Path, commit: &str, reference: &str) -> Result<(), Failure> {
        self.fetch_all(from, &[(commit, reference)])
    }

    pub fn fetch_all(&self, from: &Path, commits: &[(&str, &str)]) -> Result<(), Failure> {
        self.fetch_objects(from, commits, false)
    }

    /// Force index-pack to validate the entire transfer even for a tiny pack.
    pub fn fetch_checked(&self, from: &Path, objects: &[(&str, &str)]) -> Result<(), Failure> {
        self.fetch_objects(from, objects, true)
    }

    fn fetch_objects(
        &self,
        from: &Path,
        commits: &[(&str, &str)],
        checked: bool,
    ) -> Result<(), Failure> {
        let mut arguments: Vec<&OsStr> = Vec::new();
        if checked {
            arguments.extend(
                [
                    "-c",
                    "fetch.fsckObjects=true",
                    "-c",
                    "fetch.fsck.badFilemode=error",
                    "-c",
                    "fetch.unpackLimit=1",
                ]
                .map(OsStr::new),
            );
        }
        arguments.push(OsStr::new("fetch"));
        if checked {
            arguments.push(OsStr::new("--depth=1"));
        }
        arguments.extend(
            [
                "--quiet",
                "--no-tags",
                "--no-prune",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                // The user can have allowed Git to use a repository of somebody else, which the engine does not read. Whoever
                // names it here has used it already.
                "--upload-pack=git -c safe.directory=* upload-pack",
                "--end-of-options",
            ]
            .map(OsStr::new),
        );
        arguments.push(from.as_os_str());
        let commits = commits.iter();
        let refspecs = commits.map(|(commit, reference)| format!("+{commit}:{reference}"));
        let refspecs: Vec<_> = refspecs.collect();
        arguments.extend(refspecs.iter().map(OsStr::new));
        self.run(&arguments).map(|_| ())
    }
}

fn successful(output: Output) -> Result<Output, Failure> {
    if output.status.success() {
        return Ok(output);
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(match message.trim() {
        "" => format!("git failed: {}", output.status).into(),
        message => format!("git: {message}").into(),
    })
}

fn text(output: Output) -> Result<String, Failure> {
    let mut text = String::from_utf8(output.stdout)
        .map_err(|_| "Git returned a name that is not UTF-8, which is not supported")?;
    if text.ends_with('\n') {
        text.pop();
    }
    Ok(text)
}

/// The files of one commit.
struct Revision<'a> {
    git: &'a Git,
    commit: String,
}

impl Source for Revision<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let error = |e: Failure| format!("cannot be read: {e}");
        let Some(entry) = self.git.entry(&self.commit, path).map_err(error)? else {
            return Ok(None);
        };
        match entry.mode.as_str() {
            "100644" | "100755" => self.git.blob(&entry.object).map(Some).map_err(error),
            "120000" => Err("is a symbolic link".into()),
            _ => Err("is not a file".into()),
        }
    }
}

/// A process definition, and where it was found.
#[derive(Clone, Debug)]
pub struct Definition {
    pub snapshot: Snapshot,
    pub config: Config,
    /// The commit at the tip of the target. `None` for a working copy.
    pub base: Option<String>,
}

fn problem(at: &str, message: impl Into<String>) -> Vec<Problem> {
    vec![Problem {
        at: at.into(),
        message: message.into(),
    }]
}

/// Reads the trusted definition: the one that is committed at the target.
///
/// A person chooses the target, by naming it or by having it checked out. The definition must agree. Following the name
/// that some other branch gives would let that branch choose which definition is trusted. Nothing is ever read from the
/// working copy instead.
pub fn definition(git: &Git, target: Option<&str>) -> Result<Definition, Vec<Problem>> {
    let git_problem = |e: Failure| problem("target", e.to_string());
    let target = match target {
        Some(name) => name.to_string(),
        None => {
            let head = git.run(&["rev-parse", "--symbolic-full-name", "HEAD"]);
            let head = head.map_err(git_problem)?;
            let Some(name) = head.strip_prefix("refs/heads/") else {
                let message = "no branch is checked out. Name the target with `--target`";
                return Err(problem("target", message));
            };
            name.into()
        }
    };
    check_branch(git, &target)?;
    let base = git.commit(&branch(&target)).map_err(git_problem)?;
    let Some(base) = base else {
        let message = format!("there is no branch `{target}`");
        return Err(problem("target", message));
    };
    let revision = Revision {
        git,
        commit: base.clone(),
    };
    let (snapshot, config) = resolve(&revision)?;
    if config.target != target {
        let message = format!(
            "the definition on `{target}` is for the target `{}`. If that is what you want, use `--target {}`",
            config.target, config.target
        );
        return Err(problem("target", message));
    }
    Ok(Definition {
        snapshot,
        config,
        base: Some(base),
    })
}

/// Reads the files on disk, to check a definition before it is committed. Runs never use it.
pub fn working_definition(directory: &Path) -> Result<Definition, Vec<Problem>> {
    let (snapshot, config) = resolve(&WorkingCopy(directory.into()))?;
    check_branch(&Git::at(directory), &config.target)?;
    Ok(Definition {
        snapshot,
        config,
        base: None,
    })
}

fn resolve(source: &dyn config::Source) -> Result<(Snapshot, Config), Vec<Problem>> {
    let snapshot = Snapshot::resolve(source)?;
    let config = snapshot.config().map_err(|problem| vec![problem])?;
    Ok((snapshot, config))
}

/// Git decides which names are valid. It also accepts `@{-1}` for the branch before this one, which names no target.
fn check_branch(git: &Git, name: &str) -> Result<(), Vec<Problem>> {
    let output = git
        .command(&["check-ref-format", "--branch", name])
        .and_then(|mut command| Ok(command.output()?));
    let output = output.map_err(|e| problem("target", format!("Git cannot be started: {e}")))?;
    if output.status.success() && output.stdout.strip_suffix(b"\n") == Some(name.as_bytes()) {
        Ok(())
    } else {
        Err(problem(
            "target",
            format!("`{name}` is not a branch name for Git"),
        ))
    }
}

/// The full reference of a branch.
pub fn branch(name: &str) -> String {
    format!("refs/heads/{name}")
}
