//! Where the work of a run happens (§6), and what a candidate changes (§7, §10).
//!
//! The engine owns a bare clone per project. Nothing that a run executes gets to see the user's repository.

use crate::config::{self, Config, Snapshot};
use crate::git::{self, Change, Failure, Git};
use crate::model::{Candidate, Digest, PathReason};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Commits that the engine or an agent makes carry this name, not the user's. An agent can still name another author, for
/// example when it applies somebody's patch.
const NAME: &str = "Processfile";
const EMAIL: &str = "processfile@localhost";

/// How a worktree differs from what it should be.
#[derive(Debug)]
pub struct Disturbance {
    pub reason: String,
    /// The commit in the clone that keeps what was found.
    pub commit: String,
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
    /// Creates what does not exist yet, and leaves alone what does.
    pub fn prepare(
        user: &Git,
        clone: &Path,
        directory: &Path,
        run: &str,
        base: &str,
    ) -> Result<Self, Failure> {
        if !clone.exists() {
            create_clone(user, clone)?;
        }
        let clone = user.beside(clone);
        let kept = format!("refs/processfile/{run}/base");
        if clone.commit(&kept)?.is_none() {
            clone.fetch(user.directory(), base, &kept)?;
        }
        let name = format!("processfile/{run}");
        let (work, check) = (directory.join("work"), directory.join("check"));
        let add = |path: &Path, options: &[&str]| -> Result<(), Failure> {
            if path.exists() {
                return Ok(());
            }
            let path = path.to_str().ok_or("the state directory is not UTF-8")?;
            let arguments = [
                &["worktree", "add", "--quiet"],
                options,
                &["--", path, base],
            ];
            clone.run(&arguments.concat()).map(|_| ())
        };
        add(&work, &["-b", &name])?;
        add(&check, &["--detach"])?;
        Ok(Workspace {
            work: clone.beside(work),
            check: clone.beside(check),
            clone,
            run: run.into(),
            branch: git::branch(&name),
            base: base.into(),
        })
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

    /// Replaces files in `check` by their version in the base, or removes them if the base has none, and returns the tree
    /// that is there now. Git does it, so that nothing is written through a link that the candidate contains.
    pub fn overlay<'a>(
        &self,
        commit: &str,
        files: impl IntoIterator<Item = &'a String>,
    ) -> Result<String, Failure> {
        let directory = tempfile::tempdir()?;
        let scratch = self.check.with_index(directory.path().join("index"));
        scratch.run(&["read-tree", commit])?;
        for path in files {
            let entry = self.clone.entry(&self.base, path)?;
            let entry = entry.ok_or_else(|| format!("the base has no file {path}"))?;
            let info = format!("{},{},{path}", entry.mode, entry.object);
            scratch.run(&["update-index", "--add", "--replace", "--cacheinfo", &info])?;
        }
        let tree = scratch.run(&["write-tree"])?;
        self.check.run(&["read-tree", "--reset", "-u", &tree])?;
        Ok(tree)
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
        Ok(Some(Disturbance {
            commit: self.keep(&found, &head, name)?,
            reason,
            only_files,
        }))
    }

    /// Keeps files that no candidate contains, so that a person can look at them later.
    fn keep(&self, tree: &str, parent: &str, name: &str) -> Result<String, Failure> {
        let message = format!("Left behind by {name}");
        let commit = self
            .clone
            .run(&["commit-tree", tree, "-p", parent, "-m", &message])?;
        let reference = format!("refs/processfile/{}/kept/{name}", self.run);
        self.clone.run(&["update-ref", &reference, &commit])?;
        Ok(commit)
    }

    /// Makes sure that an implementer can continue in `work`, whatever an earlier one left there: on the branch of the run,
    /// with the base in it. Otherwise everything is kept under a name, and the work continues from the last good commit.
    pub fn repair_work(&self, last: &str, name: &str) -> Result<Option<String>, Failure> {
        let head = ["rev-parse", "--symbolic-full-name", "HEAD"];
        let tip = self.clone.commit(&self.branch)?;
        if let Some(tip) = &tip
            && self.work.run(&head)? == self.branch
            && self
                .clone
                .ask(&["merge-base", "--is-ancestor", &self.base, tip])?
        {
            return Ok(None);
        }
        let commit = self.work.run(&["rev-parse", "--verify", "HEAD^{commit}"]);
        let commit = commit.unwrap_or_else(|_| last.into());
        let found = files(&self.work, &self.clone.tree(&commit)?, &["add", "--all"])?;
        let kept = self.keep(&found, &commit, name)?;
        let branch = self.branch.trim_start_matches("refs/heads/");
        self.work
            .run(&["checkout", "--quiet", "--force", "-B", branch, last])?;
        self.work.run(&["clean", "-ffdq"])?;
        Ok(Some(kept))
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
        let workspace = Workspace::prepare(&user, &clone, &runs, "run", &base).unwrap();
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
        fs::write(work.directory().join("open"), "open").unwrap();
        // The next implementer is back on the branch, and nothing is lost.
        let kept = workspace.repair_work(&base, "1-work").unwrap().unwrap();
        let clone = &workspace.clone;
        assert_eq!(
            clone.run(&["show", &format!("{kept}:open")]).unwrap(),
            "open"
        );
        assert_eq!(
            clone.run(&["rev-parse", &format!("{kept}^")]).unwrap(),
            elsewhere
        );
        assert!(!work.directory().join("open").exists());
        assert!(refused().contains("nothing was changed"));
        assert!(workspace.repair_work(&base, "2-work").unwrap().is_none());
        // Nor does one that would undo what happened on the target.
        let branch = "processfile/run";
        work.run(&["checkout", "--quiet", "-B", branch, &older])
            .unwrap();
        fs::write(work.directory().join("new"), "new").unwrap();
        commit(work, "From an older base");
        assert!(refused().contains("does not contain the base"));
        assert!(workspace.repair_work(&base, "3-work").unwrap().is_some());
        fs::write(work.directory().join("new"), "new").unwrap();
        let good = commit(work, "Good");
        let candidate = workspace.candidate(&found.snapshot, &found.config);
        assert_eq!(candidate.unwrap().unwrap().commit, good);
        // None of this is seen in the user's repository.
        assert_eq!(user.commit("refs/heads/main").unwrap(), Some(base));
        assert!(user.run(&["cat-file", "-e", &good]).is_err());
    }
}
