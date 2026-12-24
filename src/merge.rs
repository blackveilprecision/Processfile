//! The conditional local merge (§11): the only place that writes to the user's repository.
//!
//! The branch moves in one step that fails if it is no longer where it was. Files of a checkout are only updated if that
//! touches nothing the user has changed or that Git does not know about.
//!
//! A merge can be cut off at any point, and is then carried out again. Before the branch moves, the intended merge is on
//! record, so the target shows afterwards whether that happened.

use crate::artifact::{Checkout, Merge};
use crate::fault;
use crate::git::{Change, Failure, Git, branch};
use crate::model::Digest;
use crate::supervisor::write_whole;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct Request<'a> {
    /// The user's repository.
    pub user: &'a Git,
    pub clone: &'a Git,
    pub run: &'a str,
    pub target: &'a str,
    pub base: &'a str,
    pub candidate: &'a str,
    /// Where the merge keeps its own records, for the case that it is cut off.
    pub directory: &'a Path,
    /// Fails if this process is not to merge any more, because another one has taken over or a person cancelled the run.
    pub wanted: &'a dyn Fn() -> Result<(), Failure>,
}

impl Request<'_> {
    /// The intended merge, from before the branch moves.
    fn record(&self) -> PathBuf {
        self.directory.join("merge.json")
    }

    /// What this merge writes into every lock that it takes.
    fn mark(&self) -> PathBuf {
        self.directory.join("lock-mark.json")
    }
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

/// Merges, or finishes what an earlier process had begun. `recovered` gets what had to be done for that.
pub fn merge(request: &Request, recovered: &mut Vec<String>) -> Result<Outcome, Failure> {
    let user = request.user;
    let reference = branch(request.target);
    let mark = mark(request)?;
    release(user, &mark, recovered)?;
    // The commit has to be in the user's repository before anything can be tested there.
    let private = format!("refs/processfile/{}", request.run);
    let outcome = match earlier(request)? {
        Some(intended) => match look(user, &reference, &intended) {
            Found::Merged => Ok(finish(request, &reference, intended, &mark, recovered)),
            Found::NotMerged => begin(request, &reference, &private, Some(intended.new), &mark),
            Found::Moved => Ok(Outcome::TargetMoved),
            Found::Unknown => Ok(Outcome::Unknown),
        },
        None if user.commit(&reference)?.as_deref() != Some(request.base) => {
            Ok(Outcome::TargetMoved)
        }
        None => begin(request, &reference, &private, None, &mark),
    };
    // After a merge the branch keeps the commit, and otherwise nothing needs it.
    if user.commit(&private).is_ok_and(|commit| commit.is_some()) {
        let _ = user.run(&["update-ref", "-d", &private]);
    }
    fault::point("merge-ended");
    outcome
}

/// Finds out what became of a merge that ended without showing it, and completes it if it happened. Never merges.
pub fn inspect(request: &Request, recovered: &mut Vec<String>) -> Result<Outcome, Failure> {
    let user = request.user;
    let reference = branch(request.target);
    let mark = mark(request)?;
    release(user, &mark, recovered)?;
    let Some(intended) = earlier(request)? else {
        return Ok(Outcome::Blocked("the merge had not begun".into()));
    };
    Ok(match look(user, &reference, &intended) {
        Found::Merged => finish(request, &reference, intended, &mark, recovered),
        Found::NotMerged => Outcome::Blocked("the target is still at the base".into()),
        Found::Moved => Outcome::TargetMoved,
        Found::Unknown => Outcome::Unknown,
    })
}

fn begin(
    request: &Request,
    reference: &str,
    private: &str,
    new: Option<String>,
    mark: &str,
) -> Result<Outcome, Failure> {
    let new = match new {
        Some(new) => new,
        None => create(request)?,
    };
    let (user, clone) = (request.user, request.clone);
    user.fetch(clone.directory(), &new, private)?;
    fault::point("merge-fetched");
    checked(request, reference, &new, mark)
}

fn earlier(request: &Request) -> Result<Option<Merge>, Failure> {
    match fs::read(request.record()) {
        Ok(record) => Ok(Some(serde_json::from_slice(&record)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// What the target shows about an intended merge.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// The branch was moved to it, whatever happened to the branch since.
    Merged,
    NotMerged,
    /// Somebody else moved the branch.
    Moved,
    Unknown,
}

fn look(user: &Git, reference: &str, intended: &Merge) -> Found {
    let Merge { old, new, .. } = intended;
    let Ok(Some(now)) = user.commit(reference) else {
        return Found::Unknown;
    };
    // The commit may not be there at all, which is an error for Git.
    let contained = user.ask(&["merge-base", "--is-ancestor", new, &now]);
    if now == *new || contained.is_ok_and(|contained| contained) {
        return Found::Merged;
    }
    // Everything that the branch ever was, the latest first, if Git keeps such a log.
    let log = user.run(&["reflog", "show", "--format=%H", reference, "--"]);
    let log = log.unwrap_or_default();
    if log.lines().any(|commit| commit == new) {
        Found::Merged
    } else if now == *old {
        Found::NotMerged
    } else if log.lines().next() == Some(&now) {
        Found::Moved
    } else {
        Found::Unknown
    }
}

/// Completes a merge after the branch was moved: checkouts of it may still have the old files.
fn finish(
    request: &Request,
    reference: &str,
    merge: Merge,
    mark: &str,
    recovered: &mut Vec<String>,
) -> Outcome {
    recovered.push("the target had been moved already, so the merge was not repeated".into());
    let checkout = catch_up(request, reference, &merge, mark);
    let checkout = checkout.unwrap_or_else(|e| Checkout::Pending(e.to_string()));
    Outcome::Merged(Merge { checkout, ..merge })
}

fn catch_up(
    request: &Request,
    reference: &str,
    Merge { old, new, .. }: &Merge,
    mark: &str,
) -> Result<Checkout, Failure> {
    let user = request.user;
    let changes = user.changes(old, new)?;
    let (mut behind, mut current, mut locked) = (Vec::new(), false, None);
    for git in worktrees(user)? {
        if !is_attached(&git, reference)? {
            continue;
        }
        // The index is replaced as a whole and last, so either all changes are in it or none is.
        let differ = ["diff-index", "--cached", "--name-only", "-z", old, "--"];
        let differ = git.run(&differ)?;
        let differ: BTreeSet<_> = differ.split_terminator('\0').collect();
        if changes
            .iter()
            .all(|change| differ.contains(change.path.as_str()))
        {
            current = true;
            continue;
        }
        match IndexLock::take(&git_directory(&git)?, mark)? {
            Some(lock) => behind.push(Held {
                identity: identity(&git)?,
                git,
                lock,
            }),
            None => locked = Some(busy(&git)?),
        }
    }
    let updated = update_checkouts(user, behind, reference, old, new, &changes, true);
    Ok(match (locked, updated) {
        (Some(reason), _) => Checkout::Pending(reason),
        (None, Checkout::None) if current => Checkout::Updated,
        (None, updated) => updated,
    })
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

fn checked(request: &Request, reference: &str, new: &str, mark: &str) -> Result<Outcome, Failure> {
    let Request { user, base, .. } = *request;
    let changes = user.changes(base, new)?;
    let checkouts = match hold_checkouts(user, reference, base, new, &changes, mark)? {
        Ok(checkouts) => checkouts,
        Err(reason) => return Ok(Outcome::Blocked(reason)),
    };
    let mut merge = Merge {
        old: base.into(),
        new: new.into(),
        checkout: Checkout::None,
    };
    write_whole(&request.record(), &merge)?;
    fault::point("merge-intended");
    (request.wanted)()?;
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
    fault::point("merge-moved");
    merge.checkout = update_checkouts(user, checkouts, reference, base, new, &changes, false);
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
    mark: String,
}

impl IndexLock {
    /// Returns `None` if another command of Git has the lock.
    fn take(git_directory: &Path, mark: &str) -> Result<Option<Self>, Failure> {
        let lock = git_directory.join(LOCK);
        let marked = own_file(&lock, "lock", mark);
        fs::write(&marked, mark)?;
        File::open(&marked)?.sync_all()?;
        fault::point("lock-written");
        // The lock appears in one step and with its mark, so there is no moment in which nobody can tell whose it is.
        let taken = match fs::hard_link(&marked, &lock) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => {
                // Some file systems have no links. If this is cut off in between, a person has to remove the lock.
                let created = File::create_new(&lock);
                created.and_then(|mut file| file.write_all(mark.as_bytes()))
            }
            linked => linked,
        };
        fault::point("lock-linked");
        fs::remove_file(&marked)?;
        match taken {
            Ok(()) => {
                fault::point("lock-taken");
                Ok(Some(IndexLock {
                    index: git_directory.join("index"),
                    lock,
                    mark: mark.into(),
                }))
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Replaces the index, and gives up the lock after that. The lock keeps its mark until it is gone.
    fn install(self, new: &Path) -> Result<(), Failure> {
        let next = own_file(&self.lock, "index", &self.mark);
        fs::copy(new, &next)?;
        if let Ok(old) = fs::metadata(&self.index) {
            fs::set_permissions(&next, old.permissions())?;
        }
        File::open(&next)?.sync_all()?;
        fault::point("index-written");
        fs::rename(&next, &self.index)?;
        fault::point("index-installed");
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock);
    }
}

/// The file by which Git's own commands know that somebody is changing the index. They never look into it.
const LOCK: &str = "index.lock";

/// A file beside the index that only the merge with this mark uses.
fn own_file(lock: &Path, purpose: &str, mark: &str) -> PathBuf {
    let digest = Digest::of(mark);
    lock.with_file_name(format!("processfile-{}-{purpose}", &digest.as_str()[..12]))
}

/// The mark of this merge's locks. It exists nowhere but in our own records and in the locks themselves, so a lock with
/// it was created by this merge, and by nobody else.
fn mark(request: &Request) -> Result<String, Failure> {
    let file = request.mark();
    if let Ok(mark) = fs::read(&file) {
        return Ok(serde_json::from_slice(&mark)?);
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let unique = Digest::of(&(request.run, now.as_nanos(), std::process::id()));
    let mark = format!("processfile run {} {}\n", request.run, unique.as_str());
    write_whole(&file, &mark)?;
    Ok(mark)
}

/// Removes the locks that this merge took before it was cut off. Whoever took them is gone: the caller holds the run, which
/// is only possible after the engine and all commands of Git that it started have ended. A lock with any other content
/// belongs to somebody else, or cannot be shown to be ours, and stays.
fn release(user: &Git, mark: &str, recovered: &mut Vec<String>) -> Result<(), Failure> {
    for git in worktrees(user)? {
        let lock = git_directory(&git)?.join(LOCK);
        for purpose in ["lock", "index"] {
            let _ = fs::remove_file(own_file(&lock, purpose, mark));
        }
        if fs::read(&lock).is_ok_and(|content| content == mark.as_bytes()) {
            fs::remove_file(&lock)?;
            fault::point("lock-released");
            recovered.push(format!(
                "removed {}, which this merge had created before it was cut off",
                lock.display()
            ));
        }
    }
    Ok(())
}

/// What a person has to know about a lock that is not ours.
fn busy(git: &Git) -> Result<String, Failure> {
    let (place, lock) = (git.directory().display(), git_directory(git)?.join(LOCK));
    Ok(format!(
        "another Git command is at work in {place}. If there is none, it was cut off: make sure of that, and then \
         remove {}",
        lock.display()
    ))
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
    mark: &str,
) -> Result<Result<Vec<Held>, String>, Failure> {
    let mut checkouts = Vec::new();
    for git in worktrees(user)? {
        if !is_attached(&git, reference)? && operation(&git, reference)?.is_none() {
            continue;
        }
        let Some(lock) = IndexLock::take(&git_directory(&git)?, mark)? else {
            return Ok(Err(busy(&git)?));
        };
        if let Err(reason) = prepared(&git, reference, old, new, changes, false)? {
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
/// and is no failure of the merge. `again` means that an earlier process may have updated some of the files.
fn update_checkouts(
    user: &Git,
    checkouts: Vec<Held>,
    reference: &str,
    old: &str,
    new: &str,
    changes: &[Change],
    again: bool,
) -> Checkout {
    let mut result = Checkout::None;
    let mut known = BTreeSet::new();
    for checkout in checkouts {
        known.insert(checkout.identity.clone());
        let place = checkout.git.directory().display().to_string();
        match update(checkout, reference, old, new, changes, again) {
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
    again: bool,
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
    let scratch = prepared(&git, reference, old, new, changes, again)??;
    // shortcut: an editor that saves a file between Git's own last look at it and its replacement loses. No lock
    // prevents that; work on a copy of the checkout if it ever matters.
    scratch
        .git
        .run(&["read-tree", "-m", "-u", old, new])
        .map(|_| ())?;
    fault::point("files-updated");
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

/// An index with which the files of a checkout can be updated. The inner error is why they cannot, without touching
/// something of the user's.
fn prepared(
    checkout: &Git,
    reference: &str,
    old: &str,
    new: &str,
    changes: &[Change],
    again: bool,
) -> Result<Result<Scratch, String>, Failure> {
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
        return Ok(Err(format!("a {name} is not finished in {place}")));
    }
    let scratch = Scratch::new(checkout)?;
    if again {
        scratch.accept_new(old, new, changes)?;
    }
    // Git would bring back a file that was deleted without telling it.
    let deleted = scratch
        .git
        .run(&["diff-files", "--name-only", "--diff-filter=D", "-z"])?;
    let changed = |path: &&str| changes.iter().any(|change| change.path == *path);
    if let Some(path) = deleted.split_terminator('\0').find(changed) {
        return Ok(Err(format!(
            "the merge changes {path}, which was deleted in {place}"
        )));
    }
    let unknown = unknown_files(&scratch.git, changes)?;
    if !unknown.is_empty() {
        let files = unknown.into_iter().collect::<Vec<_>>().join(", ");
        return Ok(Err(format!(
            "the merge would replace files in {place} that Git does not track: {files}"
        )));
    }
    let test = scratch
        .git
        .run(&["read-tree", "-m", "-u", "--dry-run", old, new]);
    Ok(match test {
        Ok(_) => Ok(scratch),
        Err(e) => Err(format!(
            "the merge would overwrite local changes in {place} ({e}). Commit or stash them"
        )),
    })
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

    /// Takes the files that already are what the merge makes them, because it was cut off while it updated them. Nothing
    /// is lost if the user has made one of them the same. Whatever has any other content remains a local change.
    fn accept_new(&self, old: &str, new: &str, changes: &[Change]) -> Result<(), Failure> {
        let directory = tempfile::tempdir()?;
        let after = self.git.with_index(directory.path().join("index"));
        after.run(&["read-tree", new])?;
        let _ = after.run(&["update-index", "-q", "--refresh"]);
        let differ = after.run(&["diff-files", "--name-only", "-z"])?;
        let differ: BTreeSet<_> = differ.split_terminator('\0').collect();
        // What the user has staged is not replaced either.
        let staged = ["diff-index", "--cached", "--name-only", "-z", old, "--"];
        let staged = self.git.run(&staged)?;
        let staged: BTreeSet<_> = staged.split_terminator('\0').collect();
        for Change { path, new, .. } in changes {
            let there = if new.exists() {
                !differ.contains(path.as_str())
            } else {
                fs::symlink_metadata(self.git.directory().join(path)).is_err()
            };
            if !there || staged.contains(path.as_str()) {
                continue;
            }
            if new.exists() {
                let info = format!("{},{},{path}", new.mode, new.object);
                let add = ["update-index", "--add", "--replace", "--cacheinfo", &info];
                self.git.run(&add)?;
            } else {
                self.git
                    .run(&["update-index", "--force-remove", "--", path])?;
            }
        }
        let _ = self.git.run(&["update-index", "-q", "--refresh"]);
        Ok(())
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
        let (_directory, git, [one, two, three]) = repository();
        let records = tempfile::tempdir().unwrap();
        let request = Request {
            user: &git,
            clone: &git,
            run: "run",
            target: "main",
            base: &one,
            candidate: &two,
            directory: records.path(),
            wanted: &|| Ok(()),
        };
        // Seen before anything is done, and again in the step that moves the branch.
        assert_eq!(
            merge(&request, &mut Vec::new()).unwrap(),
            Outcome::TargetMoved
        );
        git.run(&["checkout", "--quiet", "--detach"]).unwrap();
        let outcome = checked(&request, &branch("main"), &two, "mark").unwrap();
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
        let held = hold_checkouts(&git, &main, one, two, &changes, "mark").unwrap();
        let held = held.unwrap();
        assert!(move_branch(&git, &main, one, two, "run").unwrap());
        happens(&git, &commits);
        let checkout = update_checkouts(&git, held, &main, one, two, &changes, false);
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
    fn half_updated_checkout_is_completed_without_touching_other_changes() {
        let (directory, git, [one, two, _]) = repository();
        let path = |name: &str| directory.path().join(name);
        git.run(&["reset", "--quiet", "--hard", &one]).unwrap();
        let commit = |files: &[(&str, Option<&str>)]| {
            for (name, content) in files {
                match content {
                    Some(content) => fs::write(path(name), content).unwrap(),
                    None => fs::remove_file(path(name)).unwrap(),
                }
            }
            git.run(&["add", "--all"]).unwrap();
            git.run(&["commit", "--quiet", "-m", "files"]).unwrap();
            git.run(&["rev-parse", "HEAD"]).unwrap()
        };
        let names = ["a", "b", "gone", "going", "other"];
        let old = commit(&names.map(|name| (name, Some("old"))));
        let changes = [
            ("a", "new"),
            ("b", "new"),
            ("added", "new"),
            ("adding", "new"),
        ];
        let mut changes: Vec<_> = changes.map(|(name, text)| (name, Some(text))).into();
        changes.extend([("gone", None), ("going", None)]);
        let new = commit(&changes);
        let records = tempfile::tempdir().unwrap();
        let request = Request {
            user: &git,
            clone: &git,
            run: "run",
            target: "main",
            base: &old,
            candidate: &new,
            directory: records.path(),
            wanted: &|| Ok(()),
        };
        let intended = Merge {
            old: old.clone(),
            new: new.clone(),
            checkout: Checkout::None,
        };
        write_whole(&request.record(), &intended).unwrap();
        // Half of the files were updated, and the index was not. The user goes on meanwhile.
        let half = |mine: &dyn Fn()| {
            git.run(&["reset", "--quiet", "--hard", &old]).unwrap();
            fs::write(path("a"), "new").unwrap();
            fs::write(path("added"), "new").unwrap();
            fs::remove_file(path("gone")).unwrap();
            mine();
            git.run(&["update-ref", "refs/heads/main", &new]).unwrap();
            let outcome = merge(&request, &mut Vec::new()).unwrap();
            let Outcome::Merged(merge) = outcome else {
                panic!("{outcome:?}");
            };
            let status = git.run(&["status", "--porcelain"]).unwrap();
            (merge.checkout, status)
        };
        let (checkout, status) = half(&|| {});
        assert_eq!((checkout, status.as_str()), (Checkout::Updated, ""));
        let (checkout, status) = half(&|| fs::write(path("other"), "mine").unwrap());
        assert_eq!((checkout, status.as_str()), (Checkout::Updated, " M other"));
        // Not even something that the user has staged and then taken back is lost.
        for (name, content) in [("b", "mine"), ("adding", "mine"), ("a", "mine")] {
            let (checkout, _) = half(&|| fs::write(path(name), content).unwrap());
            assert!(
                matches!(checkout, Checkout::Pending(_)),
                "{name}: {checkout:?}"
            );
            assert_eq!(fs::read_to_string(path(name)).unwrap(), content);
            let _ = fs::remove_file(path("adding"));
        }
        let (checkout, _) = half(&|| {
            fs::write(path("a"), "staged").unwrap();
            git.run(&["add", "a"]).unwrap();
            fs::write(path("a"), "new").unwrap();
        });
        assert!(matches!(checkout, Checkout::Pending(_)), "{checkout:?}");
        assert_eq!(git.run(&["show", ":a"]).unwrap(), "staged");
        assert_ne!(old, two);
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
        let held = hold_checkouts(&git, &main, &one, &two, &[], "mark").unwrap();
        assert!(held.is_err_and(|reason| reason.contains("a rebase is not finished")));
    }
}
