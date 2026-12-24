//! Where the work of a run happens (§6), and what a candidate changes (§7, §10).
//!
//! The engine owns a bare clone per project. Nothing that a run executes gets to see the user's repository.

use crate::config::{self, Config, Snapshot};
use crate::fault;
use crate::git::{self, Change, Failure, Git};
use crate::model::{Candidate, Digest, PathReason};
use crate::supervisor::write_whole;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Commits that the engine or an agent makes carry this name, not the user's. An agent can still name another author, for
/// example when it applies somebody's patch.
const NAME: &str = "Processfile";
const EMAIL: &str = "processfile@localhost";

/// How a worktree differs from what it should be.
#[derive(Debug)]
pub struct Disturbance {
    pub reason: String,
    /// Only files changed. The same commit is still checked out.
    pub only_files: bool,
}

/// Why there is no candidate.
#[derive(Debug)]
pub enum Refusal {
    /// A follow-up can still commit these changes.
    Uncommitted(String),
    Other(String),
}

#[derive(Debug)]
pub struct Workspace {
    pub clone: Git,
    /// Where the implementer works, on the branch of the run.
    pub work: Git,
    /// Where everything is examined, detached at one commit.
    pub check: Git,
    run: String,
    /// The full reference of the branch in the clone.
    branch: String,
    base: String,
}

/// Projects that need more than Git itself to be checked out are refused.
pub fn check_supported(git: &Git, commit: &str) -> Result<(), Failure> {
    let files = git.run(&["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let mut attributes = Vec::new();
    for file in files.split_terminator('\0') {
        let (head, path) = file.split_once('\t').ok_or("unexpected git ls-tree")?;
        if head.starts_with("160000") {
            return Err(format!("submodules are not supported: {path}").into());
        }
        if path.rsplit('/').next() == Some(".gitattributes") {
            attributes.extend(head.rsplit(' ').next());
        }
    }
    let lfs = |content: &Vec<u8>| String::from_utf8_lossy(content).contains("filter=lfs");
    if git.blobs(&attributes)?.iter().any(lfs) {
        return Err("Git LFS is not supported".into());
    }
    Ok(())
}

impl Workspace {
    /// Where everything is, or will be once it is prepared.
    pub fn of(user: &Git, clone: &Path, directory: &Path, run: &str, base: &str) -> Self {
        let clone = user.beside(clone);
        Workspace {
            work: clone.beside(directory.join("work")),
            check: clone.beside(directory.join("check")),
            clone,
            run: run.into(),
            branch: git::branch(&format!("processfile/{run}")),
            base: base.into(),
        }
    }

    /// Creates what is not complete yet, and leaves alone what is.
    pub fn prepare(&self, user: &Git) -> Result<(), Failure> {
        let clone = &self.clone;
        if !clone.directory().exists() {
            create_clone(user, clone.directory())?;
        }
        fault::point("clone-created");
        let kept = format!("refs/processfile/{}/base", self.run);
        if clone.commit(&kept)?.is_none() {
            clone.fetch(user.directory(), &self.base, &kept)?;
        }
        let ready = self.work.directory().with_file_name("ready");
        if ready.exists() {
            return Ok(());
        }
        // Nothing has worked here before, so whatever is there was only half created.
        let branch = self.branch.trim_start_matches("refs/heads/");
        for (worktree, options) in [
            (&self.work, &["-B", branch][..]),
            (&self.check, &["--detach"]),
        ] {
            let path = worktree.directory();
            if path.exists() {
                fs::remove_dir_all(path)?;
            }
            clone.run(&["worktree", "prune"])?;
            let path = path.to_str().ok_or("the state directory is not UTF-8")?;
            let add = [
                &["worktree", "add", "--quiet", "--force"],
                options,
                &["--", path, &self.base],
            ];
            clone.run(&add.concat())?;
            fault::point("worktree-added");
        }
        fs::File::create(ready)?;
        Ok(())
    }

    /// Puts exactly this commit into `check`, without anything that an earlier stage or check left there. Fails if that
    /// cannot be shown to be the case.
    pub fn show(&self, commit: &str) -> Result<(), Failure> {
        let clean = || -> Result<(), Failure> {
            self.check
                .run(&["checkout", "--quiet", "--force", "--detach", commit])?;
            self.check.run(&["clean", "-ffdxq"])?;
            self.require_clean(commit)
        };
        if clean().is_ok() {
            return Ok(());
        }
        // Something may have damaged the worktree itself, or left a lock of Git behind.
        let path = self.check.directory();
        if path.exists() {
            fs::remove_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        self.clone.run(&["worktree", "prune"])?;
        let path = path.to_str().ok_or("the state directory is not UTF-8")?;
        self.clone.run(&[
            "worktree", "add", "--quiet", "--force", "--detach", "--", path, commit,
        ])?;
        self.require_clean(commit)
    }

    /// Here ignored files count as well.
    fn require_clean(&self, commit: &str) -> Result<(), Failure> {
        let tree = self.clone.tree(commit)?;
        let found = files(&self.check, &tree, &["add", "--all", "--force"])?;
        match differences(&self.check, &tree, &found)? {
            None => Ok(()),
            Some(reason) => {
                Err(format!("a fresh checkout is not what was committed: {reason}").into())
            }
        }
    }

    /// The tree of a commit with some files as they are in the base, or without them if the base has none.
    pub fn overlaid<'a>(
        &self,
        commit: &str,
        files: impl IntoIterator<Item = &'a String>,
    ) -> Result<String, Failure> {
        let directory = tempfile::tempdir()?;
        let scratch = self.clone.with_index(directory.path().join("index"));
        scratch.run(&["read-tree", commit])?;
        for path in files {
            let entry = self.clone.entry(&self.base, path)?;
            let entry = entry.ok_or_else(|| format!("the base has no file {path}"))?;
            let info = format!("{},{},{path}", entry.mode, entry.object);
            scratch.run(&["update-index", "--add", "--replace", "--cacheinfo", &info])?;
        }
        scratch.run(&["write-tree"])
    }

    /// Puts such a tree into `check`. Git does it, so that nothing is written through a link that the candidate contains.
    pub fn fill(&self, tree: &str) -> Result<(), Failure> {
        self.check
            .run(&["read-tree", "--reset", "-u", tree])
            .map(|_| ())
    }

    /// Whether `check` is no longer what it was, apart from ignored files. What is there instead is kept under a name.
    pub fn disturbed(
        &self,
        commit: &str,
        tree: &str,
        name: &str,
    ) -> Result<Option<Disturbance>, Failure> {
        let head = self.check.run(&["rev-parse", "HEAD"])?;
        let found = files(&self.check, tree, &["add", "--all"])?;
        let only_files = head == commit;
        let reason = if !only_files {
            "checked out another commit".into()
        } else if let Some(reason) = differences(&self.check, tree, &found)? {
            reason
        } else {
            return Ok(None);
        };
        self.keep(&found, &head, name)?;
        Ok(Some(Disturbance { reason, only_files }))
    }

    /// Keeps files that no candidate contains, so that a person can look at them later.
    fn keep(&self, tree: &str, parent: &str, name: &str) -> Result<(), Failure> {
        let message = format!("Left behind by {name}");
        let commit = self
            .clone
            .run(&["commit-tree", tree, "-p", parent, "-m", &message])?;
        let reference = format!("refs/processfile/{}/kept/{name}", self.run);
        self.clone.run(&["update-ref", &reference, &commit])?;
        fault::point("files-kept");
        Ok(())
    }

    /// The commits that keep what an attempt left behind, by name.
    pub fn kept(&self, attempt: impl fmt::Display) -> Result<BTreeMap<String, String>, Failure> {
        if !self.clone.directory().exists() {
            return Ok(BTreeMap::new());
        }
        let place = format!("refs/processfile/{}/kept/", self.run);
        let format = "--format=%(objectname) %(refname)";
        let kept = ["for-each-ref", format, &format!("{place}{attempt}-*")];
        let kept = self.clone.run(&kept)?;
        let kept = kept.lines().filter_map(|line| line.split_once(' '));
        let name = |reference: &str| reference.trim_start_matches(&place).to_string();
        Ok(kept
            .map(|(commit, reference)| (name(reference), commit.into()))
            .collect())
    }

    /// What Git itself keeps about `work`. Without it, commands given there would reach some other repository.
    fn own_directory(&self) -> Result<PathBuf, Failure> {
        let own = self.work.run(&["rev-parse", "--absolute-git-dir"])?;
        let clone = fs::canonicalize(self.clone.directory())?;
        if !Path::new(&own).starts_with(clone.join("worktrees")) {
            return Err("the worktree of the implementer is none any more".into());
        }
        Ok(own.into())
    }

    /// Removes the worktrees of a finished run. Before that, everything that only `work` has is kept in the clone: files that
    /// are not committed, unless Git ignores them, whatever is staged, and commits that no reference leads to. Fails with
    /// nothing removed if that is impossible, or if something cannot be examined. Returns what was kept since the last
    /// attempt of the run, or `None` if there is nothing to remove.
    pub fn clean_up(&self) -> Result<Option<BTreeMap<String, String>>, Failure> {
        let worktrees = [self.work.directory(), self.check.directory()];
        if !worktrees.iter().any(|path| path.exists()) {
            return Ok(None);
        }
        // Once this is there, the worktrees may be half removed and are not looked at any more.
        let record = self.work.directory().with_file_name("cleaned.json");
        if !record.exists() {
            if self.work.directory().with_file_name("ready").exists() {
                self.keep_work()?;
            }
            write_whole(&record, &self.kept("final")?)?;
        }
        fault::point("cleanup-recorded");
        for path in worktrees {
            if path.exists() {
                fs::remove_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            fault::point("cleanup-removed");
        }
        self.clone.run(&["worktree", "prune"])?;
        Ok(Some(serde_json::from_slice(&fs::read(record)?)?))
    }

    fn keep_work(&self) -> Result<(), Failure> {
        let own = self.own_directory()?;
        let head = self.work.commit("HEAD")?;
        // A branch without a commit has none yet.
        let found = head.as_ref().unwrap_or(&self.base);
        self.keep_files(found, ["final-files", "final-staged"], false)?;
        // Where `HEAD` and the branch ever were, the latest first, so that few of them need a reference.
        let mut commits: Vec<_> = head.into_iter().collect();
        for log in [
            own.join("logs/HEAD"),
            self.clone.directory().join("logs").join(&self.branch),
        ] {
            commits.extend(logged(&log)?);
        }
        // References that only this worktree has.
        let own = ["refs/bisect", "refs/rewritten", "refs/worktree"];
        let own = [&["for-each-ref", "--format=%(objectname)"], &own[..]].concat();
        commits.extend(self.work.run(&own)?.lines().map(String::from));
        let mut seen = BTreeSet::new();
        commits.retain(|commit| seen.insert(commit.clone()));
        for commit in commits {
            let contains = ["for-each-ref", "--count=1", "--contains", &commit];
            if self.clone.run(&contains)?.is_empty() {
                let name = format!("final-{}", &commit[..12]);
                let reference = format!("refs/processfile/{}/kept/{name}", self.run);
                self.clone.run(&["update-ref", &reference, &commit])?;
            }
        }
        Ok(())
    }

    /// Keeps the files in `work` that are not in this commit, or in any case with `always`, and separately what is staged
    /// and neither in the commit nor on disk.
    fn keep_files(
        &self,
        commit: &str,
        [files_name, staged_name]: [&str; 2],
        always: bool,
    ) -> Result<(), Failure> {
        let tree = self.clone.tree(commit)?;
        let found = files(&self.work, &tree, &["add", "--all"])?;
        if always || found != tree {
            self.keep(&found, commit, files_name)?;
        }
        let mut known = self.clone.changes(&tree, &found)?;
        for (side, staged) in self.staged()? {
            let changes = self.clone.changes(&tree, &staged)?;
            if changes.iter().any(|change| !known.contains(change)) {
                self.keep(&staged, commit, &format!("{staged_name}{side}"))?;
                known.extend(changes);
            }
        }
        Ok(())
    }

    /// The tree that is staged in `work`. With conflicts that are not resolved there are up to three, one for each side.
    fn staged(&self) -> Result<Vec<(&'static str, String)>, Failure> {
        let index = self.own_directory()?.join("index");
        if !index.try_exists()? {
            return Ok(Vec::new());
        }
        // Git would lock and refresh the index itself.
        let directory = tempfile::tempdir()?;
        let copy = |from: &Path, name: &str| -> Result<Git, Failure> {
            let to = directory.path().join(name);
            fs::copy(from, &to)?;
            Ok(self.work.with_index(to))
        };
        let scratch = copy(&index, "index")?;
        let entries = scratch.run(&["ls-files", "--stage", "-z"])?;
        let (mut sides, mut resolved) = ([const { String::new() }; 3], String::new());
        for entry in entries.split_terminator('\0') {
            let (head, path) = entry.split_once('\t').ok_or("unexpected git ls-files")?;
            let [mode, object, stage] = head.split(' ').collect::<Vec<_>>()[..] else {
                return Err("unexpected git ls-files".into());
            };
            let stage: usize = stage.parse()?;
            if let Some(side) = stage.checked_sub(1).and_then(|n| sides.get_mut(n)) {
                *side += &format!("{mode} {object} 0\t{path}\0");
                resolved += &format!("0 {}\t{path}\0", "0".repeat(object.len()));
            }
        }
        if resolved.is_empty() {
            return Ok(vec![("", scratch.run(&["write-tree"])?)]);
        }
        let update = ["update-index", "-z", "--index-info"];
        scratch.feed(&update, &resolved)?;
        let mut trees = Vec::new();
        for (name, side) in ["-base", "-ours", "-theirs"].into_iter().zip(sides) {
            if !side.is_empty() {
                let scratch = copy(&directory.path().join("index"), name)?;
                scratch.feed(&update, &side)?;
                trees.push((name, scratch.run(&["write-tree"])?));
            }
        }
        Ok(trees)
    }

    /// Removes the locks of a command of Git that was killed with an earlier implementer. Nobody else uses this worktree and
    /// this branch, and nothing of an earlier implementer runs any more.
    fn unlock(&self, recovered: &mut Vec<String>) -> Result<(), Failure> {
        let own = self.own_directory()?;
        let clone = &fs::canonicalize(self.clone.directory())?;
        for lock in [
            own.join("index.lock"),
            own.join("HEAD.lock"),
            clone.join(format!("{}.lock", self.branch)),
        ] {
            if lock.exists() {
                fs::remove_file(&lock)?;
                let name = lock.strip_prefix(clone).unwrap_or(&lock).display();
                recovered.push(format!(
                    "removed {name}, which an earlier implementer left in the workspace"
                ));
            }
        }
        Ok(())
    }

    /// Makes sure that an implementer can continue in `work`, whatever an earlier one left there: on the branch of the run,
    /// with the base in it. Otherwise everything is kept under a name, and the work continues from the last good commit.
    pub fn repair_work(
        &self,
        last: &str,
        name: &str,
        recovered: &mut Vec<String>,
    ) -> Result<(), Failure> {
        self.unlock(recovered)?;
        let head = ["rev-parse", "--symbolic-full-name", "HEAD"];
        let tip = self.clone.commit(&self.branch)?;
        if let Some(tip) = &tip
            && self.work.run(&head)? == self.branch
            && self
                .clone
                .ask(&["merge-base", "--is-ancestor", &self.base, tip])?
        {
            return Ok(());
        }
        let commit = self.work.commit("HEAD")?;
        let staged = format!("{name}-staged");
        self.keep_files(commit.as_deref().unwrap_or(last), [name, &staged], true)?;
        let branch = self.branch.trim_start_matches("refs/heads/");
        self.work
            .run(&["checkout", "--quiet", "--force", "-B", branch, last])?;
        self.work.run(&["clean", "-ffdq"]).map(|_| ())
    }

    /// The result of the implementer: a commit, never a dirty tree. The inner error says why there is none.
    pub fn candidate(
        &self,
        snapshot: &Snapshot,
        config: &Config,
    ) -> Result<Result<Candidate, Refusal>, Failure> {
        let refuse = |reason: &str| Ok(Err(Refusal::Other(reason.into())));
        let head = self
            .work
            .run(&["rev-parse", "--symbolic-full-name", "HEAD"])?;
        if head != self.branch {
            return refuse("the implementer left the branch of the run");
        }
        let Some(commit) = self.clone.commit(&self.branch)? else {
            return refuse("the branch of the run is gone");
        };
        let tree = self.clone.tree(&commit)?;
        let found = files(&self.work, &tree, &["add", "--all"])?;
        if let Some(reason) = differences(&self.work, &tree, &found)? {
            let reason = format!("not everything was committed: it {reason}");
            return Ok(Err(Refusal::Uncommitted(reason)));
        }
        let ancestor = ["merge-base", "--is-ancestor", &self.base, &commit];
        if !self.clone.ask(&ancestor)? {
            return refuse("the candidate does not contain the base");
        }
        let changes = self.clone.changes(&self.base, &commit)?;
        if changes.is_empty() {
            return refuse("nothing was changed");
        }
        if changes.iter().any(|change| change.new.is_submodule()) {
            return refuse("submodules are not supported");
        }
        Ok(Ok(Candidate {
            inventory: inventory(&self.clone, config, &changes)?,
            path_reasons: path_reasons(snapshot, config, &changes)?,
            commit,
        }))
    }
}

/// The commits that a log of Git names, the latest first. Git itself shows only what it can read, and says nothing about
/// the rest.
fn logged(log: &Path) -> Result<Vec<String>, Failure> {
    let damaged = |why: &dyn fmt::Display| format!("{}: {why}", log.display());
    let content = match fs::read(log) {
        Ok(content) => content,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(damaged(&e).into()),
    };
    let mut commits = Vec::new();
    for line in String::from_utf8_lossy(&content).lines() {
        let mut fields = line.splitn(3, ' ');
        for commit in [fields.next(), fields.next()] {
            let commit = commit.filter(|id| {
                matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
            let commit = commit.ok_or_else(|| damaged(&"a line is damaged"))?;
            // Zeros stand for no commit.
            if commit.bytes().any(|byte| byte != b'0') {
                commits.push(commit.to_string());
            }
        }
    }
    commits.reverse();
    Ok(commits)
}

fn create_clone(user: &Git, clone: &Path) -> Result<(), Failure> {
    let parent = clone.parent().ok_or("no directory")?;
    fs::create_dir_all(parent)?;
    // It gets its name when it is complete.
    let new = tempfile::tempdir_in(parent)?;
    let git = Git::at(new.path());
    let format = user.run(&["rev-parse", "--show-object-format"])?;
    let format = format!("--object-format={format}");
    git.run(&["init", "--quiet", "--bare", &format, "."])?;
    for (name, value) in [
        ("user.name", NAME),
        ("user.email", EMAIL),
        // These would win over the two above if the user has set them for all repositories.
        ("author.name", NAME),
        ("author.email", EMAIL),
        ("committer.name", NAME),
        ("committer.email", EMAIL),
        ("commit.gpgSign", "false"),
        ("core.hooksPath", "/dev/null"),
        // Commits that no branch has any more are only found in the logs.
        ("core.logAllRefUpdates", "true"),
        ("gc.auto", "0"),
        ("maintenance.auto", "false"),
    ] {
        git.run(&["config", name, value])?;
    }
    fs::rename(new.keep(), clone)?;
    Ok(())
}

/// The tree of the files in a worktree that has this tree as its origin. The worktree's own index is not trusted, because
/// it can hide changes.
fn files(worktree: &Git, tree: &str, add: &[&str]) -> Result<String, Failure> {
    let directory = tempfile::tempdir()?;
    let scratch = worktree.with_index(directory.path().join("index"));
    scratch.run(&["read-tree", tree])?;
    scratch.run(add)?;
    scratch.run(&["write-tree"])
}

fn differences(git: &Git, tree: &str, found: &str) -> Result<Option<String>, Failure> {
    let changes = git.changes(tree, found)?;
    if changes.is_empty() {
        return Ok(None);
    }
    let paths: Vec<_> = changes.iter().map(|c| c.path.as_str()).collect();
    let more = if paths.len() > 5 { ", ..." } else { "" };
    Ok(Some(format!(
        "changed files: {}{more}",
        paths[..paths.len().min(5)].join(", ")
    )))
}

/// §7: changed tests, by path or content, before or after the change, and shared files.
fn inventory(
    git: &Git,
    config: &Config,
    changes: &[Change],
) -> Result<BTreeMap<String, Digest>, Failure> {
    let globs = globs(&config.tests.paths)?;
    let content = regex::bytes::RegexSet::new(&config.tests.content)?;
    let shared = shared_files(config);
    let mut inventory = BTreeMap::new();
    let mut unclear = Vec::new();
    for change in changes {
        let digest = Digest::of(&(&change.old, &change.new));
        if shared.contains(&change.path) || matches(&globs, &change.path) {
            inventory.insert(change.path.clone(), digest);
        } else if !content.is_empty() {
            for entry in [&change.old, &change.new] {
                if entry.exists() && !entry.is_submodule() {
                    unclear.push((entry.object.as_str(), change, digest.clone()));
                }
            }
        }
    }
    let objects: Vec<_> = unclear.iter().map(|(object, ..)| *object).collect();
    for (blob, (_, change, digest)) in git.blobs(&objects)?.iter().zip(unclear) {
        if content.is_match(blob) {
            inventory.insert(change.path.clone(), digest);
        }
    }
    Ok(inventory)
}

/// §10: why the changed paths need a person.
fn path_reasons(
    snapshot: &Snapshot,
    config: &Config,
    changes: &[Change],
) -> Result<BTreeSet<PathReason>, Failure> {
    let automatic = globs(&config.approval.automatic_paths)?;
    let human = globs(&config.approval.human_paths)?;
    let shared = shared_files(config);
    let mut reasons = BTreeSet::new();
    for Change { path, .. } in changes {
        for (reason, applies) in [
            (PathReason::Unclassified, !matches(&automatic, path)),
            (PathReason::HumanPath, matches(&human, path)),
            (PathReason::TrustedFile, snapshot.files().contains_key(path)),
            (PathReason::SharedFile, shared.contains(path)),
        ] {
            if applies {
                reasons.insert(reason);
            }
        }
    }
    Ok(reasons)
}

fn shared_files(config: &Config) -> BTreeSet<&String> {
    let checks = config.checks.values();
    checks.flat_map(|check| &check.shared_files).collect()
}

fn globs(patterns: &[String]) -> Result<Vec<globset::GlobMatcher>, Failure> {
    let globs = patterns.iter().map(|pattern| config::glob(pattern));
    Ok(globs.collect::<Result<_, _>>()?)
}

fn matches(globs: &[globset::GlobMatcher], path: &str) -> bool {
    globs.iter().any(|glob| glob.is_match(path))
}

/// The clone that belongs to a repository of the user.
pub fn clone_directory(home: &Path, repository: &str) -> PathBuf {
    let name = Digest::of(repository);
    home.join("repositories")
        .join(format!("{}.git", &name.as_str()[..16]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::definition;

    #[test]
    fn candidate_is_a_commit_on_the_branch_of_the_run_that_contains_the_base() {
        let directory = tempfile::tempdir().unwrap();
        let path = |name: &str| directory.path().join(name);
        fs::create_dir(path("user")).unwrap();
        let user = Git::at(path("user"));
        user.run(&["init", "--quiet", "--initial-branch=main"])
            .unwrap();
        for (name, content) in [
            (
                "Processfile.yaml",
                include_str!("../examples/greeting/project/Processfile.yaml"),
            ),
            (".processfile/prompt.md", "Do it."),
            (".processfile/mock.yaml", "{}"),
            ("test.sh", "true"),
        ] {
            let file = path("user").join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        let commit = |git: &Git, message: &str| {
            git.run(&["add", "--all"]).unwrap();
            let name = ["-c", "user.name=Owner", "-c", "user.email=owner@localhost"];
            let commit = ["commit", "--quiet", "--allow-empty", "-m", message];
            git.run(&[&name[..], &commit].concat()).unwrap();
            git.run(&["rev-parse", "HEAD"]).unwrap()
        };
        let older = commit(&user, "One");
        let base = commit(&user, "Two");
        let found = definition(&user, None).unwrap();
        let (clone, runs) = (path("clone.git"), path("run"));
        let workspace = Workspace::of(&user, &clone, &runs, "run", &base);
        // Git was cut off while it created the worktree.
        fs::create_dir_all(workspace.work.directory()).unwrap();
        fs::write(workspace.work.directory().join("half"), "").unwrap();
        workspace.prepare(&user).unwrap();
        assert!(!workspace.work.directory().join("half").exists());
        // Now that it is complete, it is left alone.
        fs::write(workspace.work.directory().join("mine"), "").unwrap();
        workspace.prepare(&user).unwrap();
        fs::remove_file(workspace.work.directory().join("mine")).unwrap();
        let refused = || {
            let candidate = workspace.candidate(&found.snapshot, &found.config);
            match candidate.unwrap().unwrap_err() {
                Refusal::Uncommitted(reason) | Refusal::Other(reason) => reason,
            }
        };
        let work = &workspace.work;
        fs::write(work.directory().join("new"), "new").unwrap();
        assert!(refused().contains("not everything was committed: it changed files: new"));
        // Hiding a change from the worktree's own index does not help.
        fs::remove_file(work.directory().join("new")).unwrap();
        work.run(&["update-index", "--assume-unchanged", "test.sh"])
            .unwrap();
        fs::write(work.directory().join("test.sh"), "false").unwrap();
        assert!(refused().contains("changed files: test.sh"));
        work.run(&["update-index", "--no-assume-unchanged", "test.sh"])
            .unwrap();
        // A commit elsewhere does not count.
        work.run(&["checkout", "--quiet", "--detach"]).unwrap();
        commit(work, "Elsewhere");
        assert!(refused().contains("left the branch"));
        let elsewhere = work.run(&["rev-parse", "HEAD"]).unwrap();
        fs::write(work.directory().join("open"), "staged").unwrap();
        work.run(&["add", "open"]).unwrap();
        fs::write(work.directory().join("open"), "open").unwrap();
        // The next implementer is back on the branch, and nothing is lost.
        workspace
            .repair_work(&base, "1-work", &mut Vec::new())
            .unwrap();
        let kept = workspace.kept(1).unwrap()["1-work"].clone();
        let clone = &workspace.clone;
        assert_eq!(
            clone.run(&["show", &format!("{kept}:open")]).unwrap(),
            "open"
        );
        assert_eq!(
            clone.run(&["rev-parse", &format!("{kept}^")]).unwrap(),
            elsewhere
        );
        let staged = workspace.kept(1).unwrap()["1-work-staged"].clone();
        assert_eq!(
            clone.run(&["show", &format!("{staged}:open")]).unwrap(),
            "staged"
        );
        assert!(!work.directory().join("open").exists());
        assert!(refused().contains("nothing was changed"));
        workspace
            .repair_work(&base, "2-work", &mut Vec::new())
            .unwrap();
        assert!(workspace.kept(2).unwrap().is_empty());
        // Nor does one that would undo what happened on the target.
        let branch = "processfile/run";
        work.run(&["checkout", "--quiet", "-B", branch, &older])
            .unwrap();
        fs::write(work.directory().join("new"), "new").unwrap();
        commit(work, "From an older base");
        assert!(refused().contains("does not contain the base"));
        workspace
            .repair_work(&base, "3-work", &mut Vec::new())
            .unwrap();
        assert_eq!(workspace.kept(3).unwrap().len(), 1);
        fs::write(work.directory().join("new"), "new").unwrap();
        let good = commit(work, "Good");
        let candidate = workspace.candidate(&found.snapshot, &found.config);
        assert_eq!(candidate.unwrap().unwrap().commit, good);
        // None of this is seen in the user's repository.
        assert_eq!(user.commit("refs/heads/main").unwrap(), Some(base));
        assert!(user.run(&["cat-file", "-e", &good]).is_err());
        // Without its own link to the clone, commands in `work` would reach any repository around it.
        let around = Git::at(directory.path());
        around.run(&["init", "--quiet"]).unwrap();
        let lock = path(".git/index.lock");
        fs::write(&lock, "").unwrap();
        fs::remove_file(work.directory().join(".git")).unwrap();
        let repaired = workspace.repair_work(&good, "4-work", &mut Vec::new());
        for error in [repaired.unwrap_err(), workspace.clean_up().unwrap_err()] {
            assert!(error.to_string().contains("none any more"), "{error}");
        }
        assert!(lock.exists() && work.directory().join("new").exists());
    }
}
