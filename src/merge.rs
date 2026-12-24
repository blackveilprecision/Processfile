//! The conditional local merge (§11): the only place that writes to the user's repository.
//!
//! The branch moves in one step that fails if it is no longer where it was. Files of a checkout are only updated if that
//! touches nothing the user has changed or that Git does not know about.

use crate::artifact::{Checkout, Merge};
use crate::git::{Change, Failure, Git, branch};
use crate::supervisor::write_whole;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub struct Request<'a> {
    /// The user's repository.
    pub user: &'a Git,
    pub clone: &'a Git,
    pub run: &'a str,
    pub target: &'a str,
    pub base: &'a str,
    pub candidate: &'a str,
    /// Where the intended merge is recorded before the branch moves.
    pub record: &'a Path,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Merged(Merge),
    /// The branch is not at the base. Nothing was merged.
    TargetMoved,
    /// Nothing was changed, for this reason.
    Blocked(String),
    /// It cannot be established whether the branch was moved.
    Unknown,
}

pub fn merge(request: &Request) -> Result<Outcome, Failure> {
    let Request {
        user, clone, base, ..
    } = *request;
    let reference = branch(request.target);
    if user.commit(&reference)?.as_deref() != Some(base) {
        return Ok(Outcome::TargetMoved);
    }
    let new = create(request)?;
    // The commit has to be in the user's repository before anything can be tested there.
    let private = format!("refs/processfile/{}", request.run);
    user.fetch(clone.directory(), &new, &private)?;
    let outcome = checked(request, &reference, &new);
    // After a merge the branch keeps the commit, and otherwise nothing needs it.
    let _ = user.run(&["update-ref", "-d", &private]);
    outcome
}

/// The merge commit. Its tree is the candidate's, which contains the base, so what is merged is what was validated.
fn create(request: &Request) -> Result<String, Failure> {
    let Request {
        clone,
        base,
        candidate,
        ..
    } = *request;
    if !clone.ask(&["merge-base", "--is-ancestor", base, candidate])? {
        return Err("the candidate does not contain the base".into());
    }
    let tree = clone.tree(candidate)?;
    let subject = clone.run(&["show", "--no-patch", "--format=%s", candidate, "--"])?;
    let message = format!("Merge: {subject}\n\nProcessfile run {}", request.run);
    clone.run(&[
        "commit-tree",
        &tree,
        "-p",
        base,
        "-p",
        candidate,
        "-m",
        &message,
    ])
}

fn checked(request: &Request, reference: &str, new: &str) -> Result<Outcome, Failure> {
    let Request { user, base, .. } = *request;
    let changes = user.changes(base, new)?;
    let checkouts = match hold_checkouts(user, reference, base, new, &changes)? {
        Ok(checkouts) => checkouts,
        Err(reason) => return Ok(Outcome::Blocked(reason)),
    };
    let mut merge = Merge {
        old: base.into(),
        new: new.into(),
        checkout: Checkout::None,
    };
    write_whole(request.record, &merge)?;
    if !move_branch(user, reference, base, new, request.run)? {
        return Ok(match user.commit(reference) {
            Ok(Some(now)) if now == base => {
                Outcome::Blocked("Git could not move the branch".into())
            }
            Ok(_) => Outcome::TargetMoved,
            Err(_) => Outcome::Unknown,
        });
    }
    // From here on the merge has happened, and nothing may claim otherwise.
    merge.checkout = update_checkouts(user, checkouts, reference, base, new, &changes);
    Ok(Outcome::Merged(merge))
}

/// Moves the branch from one commit to another, and says whether it did. Git compares and moves in one step.
fn move_branch(
    user: &Git,
    reference: &str,
    old: &str,
    new: &str,
    run: &str,
) -> Result<bool, Failure> {
    let reason = format!("processfile: merge run {run}");
    let moved = user.run(&["update-ref", "-m", &reason, reference, new, old]);
    match moved {
        Ok(_) => Ok(true),
        // It may have failed after the move.
        Err(_) => Ok(user.commit(reference).ok().flatten().as_deref() == Some(new)),
    }
}

/// A worktree that has the branch checked out.
///
/// Its index is locked the way Git does it. Until the lock is gone, no `git switch`, `add` or `commit` changes the
/// checkout. Commands that only move `HEAD` ignore this lock, and other programs ignore every lock.
struct Held {
    git: Git,
    /// Identifies the worktree. Another one may later be at the same place.
    identity: String,
    lock: IndexLock,
}

struct IndexLock {
    index: PathBuf,
    lock: PathBuf,
}

impl IndexLock {
    /// Returns `None` if another command of Git has the lock.
    fn take(git_directory: &Path) -> Result<Option<Self>, Failure> {
        let lock = git_directory.join("index.lock");
        match File::create_new(&lock) {
            Ok(_) => Ok(Some(IndexLock {
                index: git_directory.join("index"),
                lock,
            })),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Replaces the index and gives up the lock in one step.
    fn install(self, new: &Path) -> Result<(), Failure> {
        fs::copy(new, &self.lock)?;
        if let Ok(old) = fs::metadata(&self.index) {
            fs::set_permissions(&self.lock, old.permissions())?;
        }
        File::open(&self.lock)?.sync_all()?;
        fs::rename(&self.lock, &self.index)?;
        std::mem::forget(self);
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock);
    }
}

/// Which worktree this is: its own Git directory, the repository, and where its files are.
fn identity(checkout: &Git) -> Result<String, Failure> {
    checkout.run(&[
        "rev-parse",
        "--path-format=absolute",
        "--absolute-git-dir",
        "--git-common-dir",
        "--show-toplevel",
    ])
}

fn git_directory(checkout: &Git) -> Result<PathBuf, Failure> {
    let directory = checkout.run(&["rev-parse", "--absolute-git-dir"])?;
    Ok(directory.into())
}

fn is_attached(checkout: &Git, reference: &str) -> Result<bool, Failure> {
    let head = checkout.run(&["rev-parse", "--symbolic-full-name", "HEAD"])?;
    Ok(head == reference)
}

/// Locks every checkout of the branch and tests whether it can be updated. The inner error is why one cannot.
fn hold_checkouts(
    user: &Git,
    reference: &str,
    old: &str,
    new: &str,
    changes: &[Change],
) -> Result<Result<Vec<Held>, String>, Failure> {
    let mut checkouts = Vec::new();
    for git in worktrees(user)? {
        if !is_attached(&git, reference)? && operation(&git, reference)?.is_none() {
            continue;
        }
        let Some(lock) = IndexLock::take(&git_directory(&git)?)? else {
            let place = git.directory().display();
            return Ok(Err(format!("another Git command is at work in {place}")));
        };
        if let Some(reason) = obstacle(&git, reference, old, new, changes)? {
            return Ok(Err(reason));
        }
        checkouts.push(Held {
            identity: identity(&git)?,
            git,
            lock,
        });
    }
    Ok(Ok(checkouts))
}

/// Updates the files of the checkouts after the branch has moved. Whatever keeps one from being updated leaves it alone,
/// and is no failure of the merge.
fn update_checkouts(
    user: &Git,
    checkouts: Vec<Held>,
    reference: &str,
    old: &str,
    new: &str,
    changes: &[Change],
) -> Checkout {
    let mut result = Checkout::None;
    let mut known = BTreeSet::new();
    for checkout in checkouts {
        known.insert(checkout.identity.clone());
        let place = checkout.git.directory().display().to_string();
        match update(checkout, reference, old, new, changes) {
            Ok(()) if result == Checkout::None => result = Checkout::Updated,
            Ok(()) => {}
            Err(e) => result = Checkout::Pending(format!("{place}: {e}")),
        }
    }
    // Somebody may have checked out the branch while it moved.
    let late = || -> Result<Option<String>, Failure> {
        for git in worktrees(user)? {
            if known.contains(&identity(&git)?) || !is_attached(&git, reference)? {
                continue;
            }
            if !git.ask(&["diff-index", "--cached", "--quiet", new, "--"])? {
                let place = git.directory().display();
                return Ok(Some(format!(
                    "{place}: the branch was checked out there during the merge"
                )));
            }
        }
        Ok(None)
    };
    match late() {
        Ok(None) => result,
        Ok(Some(reason)) => Checkout::Pending(reason),
        Err(e) => Checkout::Pending(e.to_string()),
    }
}

fn update(
    checkout: Held,
    reference: &str,
    old: &str,
    new: &str,
    changes: &[Change],
) -> Result<(), Failure> {
    let Held {
        git,
        identity: expected,
        lock,
    } = checkout;
    if identity(&git)? != expected {
        return Err("there is another worktree now".into());
    }
    // From here on neither `HEAD` nor the branch it names can change.
    let _hold = git
        .hold_head(new)
        .map_err(|e| format!("it is no longer at the merge ({e})"))?;
    if !is_attached(&git, reference)? {
        return Err("the target is no longer checked out there".into());
    }
    if let Some(reason) = obstacle(&git, reference, old, new, changes)? {
        return Err(reason.into());
    }
    // shortcut: an editor that saves a file between Git's own last look at it and its replacement loses. No lock
    // prevents that; work on a copy of the checkout if it ever matters.
    let scratch = Scratch::new(&git)?;
    scratch
        .git
        .run(&["read-tree", "-m", "-u", old, new])
        .map(|_| ())?;
    lock.install(&scratch.index)
}

/// The worktrees of a repository that still exist.
fn worktrees(user: &Git) -> Result<Vec<Git>, Failure> {
    let list = user.run(&["worktree", "list", "--porcelain", "-z"])?;
    let mut worktrees = Vec::new();
    for worktree in list.split("\0\0") {
        let mut lines = worktree.split('\0');
        let path = lines.next().and_then(|line| line.strip_prefix("worktree "));
        let Some(path) = path.map(PathBuf::from) else {
            continue;
        };
        if lines.any(|line| line == "bare" || line.starts_with("prunable")) || !path.exists() {
            continue;
        }
        worktrees.push(user.beside(path));
    }
    Ok(worktrees)
}

/// An operation of Git on this branch that is not finished.
fn operation(checkout: &Git, reference: &str) -> Result<Option<&'static str>, Failure> {
    let directory = git_directory(checkout)?;
    let names = |file: &str| {
        let content = fs::read_to_string(directory.join(file)).unwrap_or_default();
        let name = content.trim();
        name == reference || reference.strip_prefix("refs/heads/") == Some(name)
    };
    Ok(
        if names("rebase-merge/head-name") || names("rebase-apply/head-name") {
            Some("rebase")
        } else if names("BISECT_START") {
            Some("bisect")
        } else {
            None
        },
    )
}

/// Why the files of a checkout cannot be updated without touching something of the user's.
fn obstacle(
    checkout: &Git,
    reference: &str,
    old: &str,
    new: &str,
    changes: &[Change],
) -> Result<Option<String>, Failure> {
    let place = checkout.directory().display();
    let git_directory = git_directory(checkout)?;
    let unfinished = operation(checkout, reference)?.or_else(|| {
        [
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
        ]
        .into_iter()
        .find(|(file, _)| git_directory.join(file).exists())
        .map(|(_, name)| name)
    });
    if let Some(name) = unfinished {
        return Ok(Some(format!("a {name} is not finished in {place}")));
    }
    // Git would bring back a file that was deleted without telling it.
    let deleted = checkout.run(&["diff-files", "--name-only", "--diff-filter=D", "-z"])?;
    let changed = |path: &&str| changes.iter().any(|change| change.path == *path);
    if let Some(path) = deleted.split_terminator('\0').find(changed) {
        return Ok(Some(format!(
            "the merge changes {path}, which was deleted in {place}"
        )));
    }
    let unknown = unknown_files(checkout, changes)?;
    if !unknown.is_empty() {
        let files = unknown.into_iter().collect::<Vec<_>>().join(", ");
        return Ok(Some(format!(
            "the merge would replace files in {place} that Git does not track: {files}"
        )));
    }
    let scratch = Scratch::new(checkout)?;
    let test = scratch
        .git
        .run(&["read-tree", "-m", "-u", "--dry-run", old, new]);
    Ok(test.err().map(|e| {
        format!("the merge would overwrite local changes in {place} ({e}). Commit or stash them")
    }))
}

/// Files that are in the way of added ones, and that the index does not know. `git read-tree` overwrites such a file
/// without a word if it is ignored.
///
/// The file system answers whether something is there, because it may not distinguish upper and lower case.
fn unknown_files(checkout: &Git, changes: &[Change]) -> Result<BTreeSet<String>, Failure> {
    let mut unknown = BTreeSet::new();
    let root = checkout.directory();
    let kind = |path: &Path| fs::symlink_metadata(root.join(path)).map(|m| m.file_type());
    for change in changes.iter().filter(|c| !c.old.exists()) {
        for path in Path::new(&change.path).ancestors() {
            let Ok(kind) = kind(path) else { continue };
            let name = path.to_str().ok_or("a path is not UTF-8")?;
            if !kind.is_dir() {
                if checkout.run(&["ls-files", "-z", "--", name])?.is_empty() {
                    unknown.insert(name.into());
                }
            } else if name == change.path {
                // A directory where a file belongs. Everything in it has to be known.
                let others = checkout.run(&["ls-files", "--others", "-z", "--", name])?;
                unknown.extend(others.split_terminator('\0').map(String::from));
            }
        }
    }
    Ok(unknown)
}

/// A copy of a checkout's index. The index itself is locked, and nothing is written there until everything has worked.
struct Scratch {
    git: Git,
    index: PathBuf,
    _directory: tempfile::TempDir,
}

impl Scratch {
    fn new(checkout: &Git) -> Result<Self, Failure> {
        let directory = tempfile::tempdir()?;
        let index = directory.path().join("index");
        let original = git_directory(checkout)?.join("index");
        if original.exists() {
            fs::copy(original, &index)?;
        }
        let git = checkout.with_index(index.clone());
        // Fails if there are changes, which is not of interest here.
        let _ = git.run(&["update-index", "-q", "--refresh"]);
        Ok(Scratch {
            git,
            index,
            _directory: directory,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> (tempfile::TempDir, Git, [String; 3]) {
        let directory = tempfile::tempdir().unwrap();
        let git = Git::at(directory.path());
        git.run(&["init", "--quiet", "--initial-branch=main"])
            .unwrap();
        git.run(&["config", "user.name", "Owner"]).unwrap();
        git.run(&["config", "user.email", "owner@localhost"])
            .unwrap();
        let commits = ["one", "two", "three"].map(|text| {
            fs::write(directory.path().join("file"), text).unwrap();
            git.run(&["add", "file"]).unwrap();
            git.run(&["commit", "--quiet", "-m", text]).unwrap();
            git.run(&["rev-parse", "HEAD"]).unwrap()
        });
        (directory, git, commits)
    }

    #[test]
    fn branch_only_moves_from_the_expected_commit() {
        let (_directory, git, [one, two, three]) = repository();
        let main = branch("main");
        // Somebody moved it to `three` after everything had been tested with `one`.
        assert!(!move_branch(&git, &main, &one, &two, "run").unwrap());
        assert_eq!(git.commit(&main).unwrap(), Some(three.clone()));
        assert!(move_branch(&git, &main, &three, &two, "run").unwrap());
        assert_eq!(git.commit(&main).unwrap(), Some(two));
    }

    #[test]
    fn target_that_moves_during_the_merge_is_left_alone() {
        let (directory, git, [one, two, three]) = repository();
        let request = Request {
            user: &git,
            clone: &git,
            run: "run",
            target: "main",
            base: &one,
            candidate: &two,
            record: &directory.path().join(".git/merge.json"),
        };
        // Seen before anything is done, and again in the step that moves the branch.
        assert_eq!(merge(&request).unwrap(), Outcome::TargetMoved);
        git.run(&["checkout", "--quiet", "--detach"]).unwrap();
        let outcome = checked(&request, &branch("main"), &two).unwrap();
        assert_eq!(outcome, Outcome::TargetMoved);
        assert_eq!(git.commit(&branch("main")).unwrap(), Some(three));
    }

    /// Merges `two` into `main` at `one`, with something happening right after the branch has moved.
    fn interrupted(
        prepare: impl Fn(&Git, &[String; 3]),
        happens: impl Fn(&Git, &[String; 3]),
    ) -> Interrupted {
        let (directory, git, commits) = repository();
        let main = branch("main");
        git.run(&["reset", "--quiet", "--hard", &commits[0]])
            .unwrap();
        prepare(&git, &commits);
        let [one, two, _] = &commits;
        let changes = git.changes(one, two).unwrap();
        let held = hold_checkouts(&git, &main, one, two, &changes).unwrap();
        let held = held.unwrap();
        assert!(move_branch(&git, &main, one, two, "run").unwrap());
        happens(&git, &commits);
        let checkout = update_checkouts(&git, held, &main, one, two, &changes);
        // Whatever happened, no lock is left behind.
        assert!(!directory.path().join(".git/index.lock").exists());
        assert!(!directory.path().join(".git/HEAD.lock").exists());
        Interrupted {
            directory,
            git,
            checkout,
        }
    }

    struct Interrupted {
        directory: tempfile::TempDir,
        git: Git,
        checkout: Checkout,
    }

    impl Interrupted {
        fn assert_untouched(&self, file: &str, expected: &str) {
            let Checkout::Pending(reason) = &self.checkout else {
                panic!("{:?}", self.checkout);
            };
            assert!(reason.contains(expected), "{reason}");
            let content = fs::read_to_string(self.directory.path().join("file")).unwrap();
            assert_eq!(content, file);
        }
    }

    #[test]
    fn checkout_is_updated_if_nothing_interferes() {
        let done = interrupted(|_, _| {}, |_, _| {});
        assert_eq!(done.checkout, Checkout::Updated);
        assert_eq!(done.git.run(&["status", "--porcelain"]).unwrap(), "");
        let content = fs::read_to_string(done.directory.path().join("file")).unwrap();
        assert_eq!(content, "two");
    }

    #[test]
    fn unrelated_branch_that_was_switched_to_during_the_merge_is_left_alone() {
        let other = |git: &Git, [one, ..]: &[String; 3]| {
            git.run(&["branch", "other", one]).unwrap();
        };
        let done = interrupted(other, |git, _| {
            // The usual way is closed as long as the merge works on this checkout.
            assert!(git.run(&["switch", "--quiet", "other"]).is_err());
            // This one ignores the lock.
            git.run(&["symbolic-ref", "HEAD", "refs/heads/other"])
                .unwrap();
        });
        done.assert_untouched("one", "no longer at the merge");
        assert_eq!(done.git.run(&["status", "--porcelain"]).unwrap(), "");
        // A branch that happens to be at the merge as well is still another branch.
        let done = interrupted(
            |_, _| {},
            |git, [_, two, _]| {
                git.run(&["branch", "same", two]).unwrap();
                git.run(&["symbolic-ref", "HEAD", "refs/heads/same"])
                    .unwrap();
            },
        );
        done.assert_untouched("one", "no longer checked out");
    }

    #[test]
    fn head_that_was_detached_during_the_merge_is_left_alone() {
        for (commit, expected) in [(0, "no longer at the merge"), (1, "no longer checked out")] {
            let done = interrupted(
                |_, _| {},
                |git, commits| {
                    let detach = ["update-ref", "--no-deref", "HEAD", &commits[commit]];
                    git.run(&detach).unwrap();
                },
            );
            done.assert_untouched("one", expected);
        }
    }

    #[test]
    fn target_that_moves_on_after_the_merge_is_left_alone() {
        let main = branch("main");
        let done = interrupted(
            |_, _| {},
            |git, [_, _, three]| {
                git.run(&["update-ref", &main, three]).unwrap();
            },
        );
        done.assert_untouched("one", "no longer at the merge");
    }

    #[test]
    fn edits_during_the_merge_are_left_alone() {
        let done = interrupted(
            |_, _| {},
            |git, _| fs::write(git.directory().join("file"), "mine").unwrap(),
        );
        done.assert_untouched("mine", "overwrite local changes");
    }

    #[test]
    fn linked_worktree_that_is_removed_or_replaced_during_the_merge_is_left_alone() {
        let linked = |git: &Git, [one, ..]: &[String; 3]| {
            git.run(&["checkout", "--quiet", "-b", "other"]).unwrap();
            let path = git.directory().join("linked");
            let path = path.to_str().unwrap();
            git.run(&["worktree", "add", "--quiet", path, "main"])
                .unwrap();
            assert_eq!(git.commit(&branch("main")).unwrap().as_ref(), Some(one));
        };
        // Without its directory, a command given there would reach the main worktree.
        let done = interrupted(linked, |git, _| {
            fs::remove_dir_all(git.directory().join("linked")).unwrap();
            fs::create_dir(git.directory().join("linked")).unwrap();
        });
        done.assert_untouched("one", "another worktree");
        // The same place, with another branch.
        let done = interrupted(linked, |git, _| {
            let path = git.directory().join("linked");
            let path = path.to_str().unwrap();
            git.run(&["worktree", "remove", "--force", path]).unwrap();
            git.run(&["worktree", "add", "--quiet", "-b", "new", path, "other"])
                .unwrap();
        });
        done.assert_untouched("one", "no longer at the merge");
        let content = fs::read_to_string(done.directory.path().join("linked/file")).unwrap();
        assert_eq!(content, "one");
    }

    #[test]
    fn checkout_that_appears_during_the_merge_is_reported() {
        let away = |git: &Git, _: &[String; 3]| {
            git.run(&["checkout", "--quiet", "-b", "other"]).unwrap();
        };
        let done = interrupted(away, |git, _| {
            // Its files are still those of the old target.
            git.run(&["symbolic-ref", "HEAD", "refs/heads/main"])
                .unwrap();
        });
        done.assert_untouched("one", "checked out there during the merge");
        // Whoever checks it out properly has the right files.
        let done = interrupted(away, |git, _| {
            git.run(&["switch", "--quiet", "main"]).unwrap();
        });
        assert_eq!(done.checkout, Checkout::None);
    }

    #[test]
    fn branch_that_is_being_rebased_counts_as_checked_out() {
        let (directory, git, [one, two, _]) = repository();
        let main = branch("main");
        git.run(&["checkout", "--quiet", "-b", "side", &one])
            .unwrap();
        fs::write(directory.path().join("file"), "side").unwrap();
        git.run(&["commit", "--quiet", "--all", "-m", "side"])
            .unwrap();
        git.run(&["checkout", "--quiet", "main"]).unwrap();
        assert!(git.run(&["rebase", "side"]).is_err());
        let held = hold_checkouts(&git, &main, &one, &two, &[]).unwrap();
        assert!(held.is_err_and(|reason| reason.contains("a rebase is not finished")));
    }
}
