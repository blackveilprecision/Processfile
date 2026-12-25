//! The conditional local merge (§11): the only place that writes to the user's repository.
//!
//! The branch moves in one step that fails if it is no longer where it was. Files of a checkout are only updated if that
//! touches nothing the user has changed or that Git does not know about.
//!
//! A merge can be cut off at any point, and is then carried out again. Before the branch moves, the intended merge is on
//! record. Whether that happened is shown by two references of the run, the witnesses, which Git creates in the same
//! transaction as it moves the branch: `moving` before, and `moved` after. Neither the branch alone nor its log could show
//! it: somebody may have moved the branch back, there may be no log, and Git writes the log before it moves the branch.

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

    /// The same, once it is established that the branch was moved. From then on nobody has to look any more.
    fn settled(&self) -> PathBuf {
        self.directory.join("merged.json")
    }

    /// A reference in the user's repository that only this run uses.
    fn own(&self, name: &str) -> String {
        format!("refs/processfile/{}/{name}", self.run)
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

/// Merges, or finishes what an earlier process had begun. `recovered` gets what had to be done for that. A failure means
/// that nothing was merged.
pub fn merge(request: &Request, recovered: &mut Vec<String>) -> Result<Outcome, Failure> {
    let begun = request.record().try_exists().unwrap_or(true);
    let (mark, found) = match find(request, recovered) {
        Ok(found) => found,
        // That something cannot be examined says nothing about what an earlier process did.
        Err(e) if begun => {
            recovered.push(format!(
                "could not find out whether the merge happened: {e}"
            ));
            return Ok(Outcome::Unknown);
        }
        Err(e) => return Err(e),
    };
    let reference = branch(request.target);
    let outcome = match found {
        Some((intended, Found::Merged)) => {
            Ok(finish(request, &reference, intended, &mark, recovered))
        }
        Some((intended, Found::NotMerged)) => begin(request, &reference, Some(intended.new), &mark),
        Some((_, Found::Moved)) => Ok(Outcome::TargetMoved),
        Some((_, Found::Unknown)) => Ok(Outcome::Unknown),
        None if request.user.commit(&reference)?.as_deref() != Some(request.base) => {
            Ok(Outcome::TargetMoved)
        }
        None => begin(request, &reference, None, &mark),
    };
    conclude(request, outcome.as_ref().ok());
    fault::point("merge-ended");
    outcome
}

/// Finds out what became of a merge that ended without showing it, and completes it if it happened. Never merges. If
/// nothing shows it, `told` counts, which is what a person says.
pub fn inspect(
    request: &Request,
    told: Option<bool>,
    recovered: &mut Vec<String>,
) -> Result<Outcome, Failure> {
    let (mark, Some((intended, found))) = find(request, recovered)? else {
        return Ok(Outcome::Blocked("the merge had not begun".into()));
    };
    let reference = branch(request.target);
    let found = match (found, told) {
        (Found::Unknown, Some(true)) => Found::Merged,
        (Found::Unknown, Some(false)) => match request.user.commit(&reference)? {
            Some(now) if now == intended.old => Found::NotMerged,
            _ => Found::Moved,
        },
        (found, _) => found,
    };
    let outcome = match found {
        Found::Merged => finish(request, &reference, intended, &mark, recovered),
        Found::NotMerged => Outcome::Blocked("the target is still at the base".into()),
        Found::Moved => Outcome::TargetMoved,
        Found::Unknown => return Ok(Outcome::Unknown),
    };
    conclude(request, Some(&outcome));
    Ok(outcome)
}

/// Cleans up what an earlier process left behind, and says what became of the merge that it intended, if it got that far.
/// Also returns the mark of this merge's locks.
fn find(
    request: &Request,
    recovered: &mut Vec<String>,
) -> Result<(String, Option<(Merge, Found)>), Failure> {
    let mark = mark(request)?;
    release(request.user, &mark, recovered)?;
    if let Some(merge) = read(&request.settled())? {
        return Ok((mark, Some((merge, Found::Merged))));
    }
    let Some(intended) = read(&request.record())? else {
        return Ok((mark, None));
    };
    let found = look(request, &intended);
    fault::point("merge-found");
    Ok((mark, Some((intended, found))))
}

/// Removes the references of the run from the user's repository, as soon as the outcome does not depend on them any more.
fn conclude(request: &Request, outcome: Option<&Outcome>) {
    match outcome {
        Some(Outcome::Unknown) => return,
        Some(Outcome::Merged(merge)) if write_whole(&request.settled(), merge).is_err() => return,
        _ => {}
    }
    fault::point("merge-settled");
    let user = request.user;
    let names = ["for-each-ref", "--format=%(refname)", &request.own("")];
    for name in user.run(&names).unwrap_or_default().lines() {
        let _ = user.run(&["update-ref", "-d", name]);
        fault::point("witness-removed");
    }
}

fn begin(
    request: &Request,
    reference: &str,
    new: Option<String>,
    mark: &str,
) -> Result<Outcome, Failure> {
    let new = match new {
        Some(new) => new,
        None => create(request)?,
    };
    // The commit has to be in the user's repository before anything can be tested there.
    let (user, clone) = (request.user, request.clone);
    user.fetch(clone.directory(), &new, &request.own("new"))?;
    fault::point("merge-fetched");
    checked(request, reference, &new, mark)
}

fn read(record: &Path) -> Result<Option<Merge>, Failure> {
    match fs::read(record) {
        Ok(record) => Ok(Some(serde_json::from_slice(&record)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// What became of an intended merge.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// The branch was moved to it, whatever happened to the branch since.
    Merged,
    NotMerged,
    /// Nothing was merged, and somebody else moved the branch.
    Moved,
    /// Git was cut off between the witnesses, or something cannot be examined.
    Unknown,
}

fn look(request: &Request, Merge { old, new, .. }: &Merge) -> Found {
    let user = request.user;
    let witness =
        |name| -> Result<bool, Failure> { Ok(user.commit(&request.own(name))?.is_some()) };
    let look = || -> Result<Found, Failure> {
        if witness("moved")? {
            return Ok(Found::Merged);
        }
        let now = user.commit(&branch(request.target))?;
        let begun = witness("moving")?;
        if let Some(now) = &now
            && user.ask(&["merge-base", "--is-ancestor", new, now])?
        {
            return Ok(Found::Merged);
        }
        Ok(if begun {
            Found::Unknown
        } else if now.as_ref() == Some(old) {
            Found::NotMerged
        } else {
            Found::Moved
        })
    };
    look().unwrap_or(Found::Unknown)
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
    let user = request.user;
    let still = |now: &str| user.ask(&["merge-base", "--is-ancestor", &merge.new, now]);
    let checkout = match user.commit(reference) {
        Ok(Some(now)) if matches!(still(&now), Ok(false)) => Ok(Checkout::Undone),
        Ok(None) => Ok(Checkout::Undone),
        _ => catch_up(request, reference, &merge, mark),
    };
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
    if let Err(e) = move_branch(request, reference, base, new) {
        // It may have failed after the move.
        match look(request, &merge) {
            Found::Merged => {}
            Found::NotMerged => {
                return Ok(Outcome::Blocked(format!("the branch was not moved: {e}")));
            }
            Found::Moved => return Ok(Outcome::TargetMoved),
            Found::Unknown => return Ok(Outcome::Unknown),
        }
    }
    // From here on the merge has happened, and nothing may claim otherwise.
    fault::point("merge-moved");
    merge.checkout = update_checkouts(user, checkouts, reference, base, new, &changes, false);
    Ok(Outcome::Merged(merge))
}

/// Moves the branch from one commit to another. Git checks everything before it changes anything, so this fails if the
/// branch is somewhere else, or if this run has moved it before.
///
/// If Git itself is killed, its transaction is not all or nothing where references are files: it moves one after the other,
/// in this order. So without `moving` the branch was not moved, and with `moved` it was.
fn move_branch(request: &Request, reference: &str, old: &str, new: &str) -> Result<(), Failure> {
    let (moving, moved) = (request.own("moving"), request.own("moved"));
    let reason = format!("processfile: merge run {}", request.run);
    let steps =
        format!("create {moving} {new}\nupdate {reference} {new} {old}\ncreate {moved} {new}\n");
    let update = ["update-ref", "-m", &reason, "--stdin"];
    request.user.feed(&update, &steps)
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
        let _ = give_up(&self.lock, &self.mark);
    }
}

/// Removes a lock if it has this mark, and says whether it did.
///
/// Nothing can take away a file on the condition that it still is the one that was looked at. So it is moved aside first,
/// which nobody else can do with the same file, and looked at again.
fn give_up(lock: &Path, mark: &str) -> Result<bool, Failure> {
    if !fs::read(lock).is_ok_and(|content| content == mark.as_bytes()) {
        return Ok(false);
    }
    let aside = own_file(lock, "old", mark);
    fs::rename(lock, &aside)?;
    fault::point("lock-aside");
    examine(lock, &aside, mark)
}

/// Removes what was moved aside if it is ours. Otherwise somebody had replaced our lock in the very last moment, and gets
/// their own back, unless there already is another one.
fn examine(lock: &Path, aside: &Path, mark: &str) -> Result<bool, Failure> {
    let ours = fs::read(aside)? == mark.as_bytes();
    if !ours
        && let Err(e) = fs::hard_link(aside, lock)
        && e.kind() != ErrorKind::AlreadyExists
    {
        // Some file systems have no links.
        if !lock.try_exists()? {
            fs::rename(aside, lock)?;
            return Ok(false);
        }
    }
    fs::remove_file(aside)?;
    Ok(ours)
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
        let aside = own_file(&lock, "old", mark);
        let halfway = aside.exists() && examine(&lock, &aside, mark)?;
        if give_up(&lock, mark)? || halfway {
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
pub fn worktrees(user: &Git) -> Result<Vec<Git>, Failure> {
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
    use std::os::unix::fs::PermissionsExt;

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

    fn request<'a>(
        git: &'a Git,
        base: &'a str,
        candidate: &'a str,
        directory: &'a Path,
    ) -> Request<'a> {
        Request {
            user: git,
            clone: git,
            run: "run",
            target: "main",
            base,
            candidate,
            directory,
            wanted: &|| Ok(()),
        }
    }

    #[test]
    fn branch_only_moves_from_the_expected_commit() {
        let (directory, git, [one, two, three]) = repository();
        let main = branch("main");
        let request = request(&git, &one, &two, directory.path());
        // Somebody moved it to `three` after everything had been tested with `one`.
        assert!(move_branch(&request, &main, &one, &two).is_err());
        assert_eq!(git.commit(&main).unwrap(), Some(three.clone()));
        assert_eq!(git.commit(&request.own("moving")).unwrap(), None);
        move_branch(&request, &main, &three, &two).unwrap();
        assert_eq!(git.commit(&main).unwrap(), Some(two.clone()));
        // Even if somebody undoes it, a run never does it again.
        git.run(&["update-ref", &main, &three]).unwrap();
        assert!(move_branch(&request, &main, &three, &two).is_err());
        assert_eq!(git.commit(&main).unwrap(), Some(three));
    }

    /// Everything that Git can leave behind if it is cut off. Where references are files, it moves one after the other, and
    /// writes the log of each before that.
    #[test]
    fn witnesses_show_what_became_of_the_branch() {
        for format in ["files", "reftable"] {
            let directory = tempfile::tempdir().unwrap();
            let git = Git::at(directory.path());
            let init = ["init", "--quiet", "--initial-branch=main"];
            let format = format!("--ref-format={format}");
            if git.run(&[&init[..], &[&format]].concat()).is_err() {
                // An older Git, which only has files.
                git.run(&init).unwrap();
            }
            let name = ["-c", "user.name=Owner", "-c", "user.email=owner@localhost"];
            let commit = |message: &str, parents: &[&str]| {
                let tree = git.run(&["mktree"]).unwrap();
                let parents = parents.iter().flat_map(|parent| ["-p", parent]);
                let mut arguments = name.to_vec();
                arguments.extend(["commit-tree", "-m", message, &tree]);
                arguments.extend(parents);
                git.run(&arguments).unwrap()
            };
            let old = commit("Old", &[]);
            let (new, other) = (commit("New", &[&old]), commit("Other", &[&old]));
            let newer = commit("Newer", &[&new]);
            let main = branch("main");
            let request = request(&git, &old, &new, directory.path());
            let intended = Merge {
                old: old.clone(),
                new: new.clone(),
                checkout: Checkout::None,
            };
            use Found::*;
            for (moving, moved, now, expected) in [
                (false, false, Some(&old), NotMerged),
                (false, false, Some(&other), Moved),
                (false, false, None, Moved),
                (true, false, Some(&old), Unknown),
                (true, false, Some(&other), Unknown),
                (true, false, None, Unknown),
                (true, false, Some(&new), Merged),
                (true, false, Some(&newer), Merged),
                (true, true, Some(&new), Merged),
                (true, true, Some(&newer), Merged),
                (true, true, Some(&old), Merged),
                (true, true, Some(&other), Merged),
                (true, true, None, Merged),
            ] {
                // The log always says that the branch was moved, which proves nothing.
                git.run(&["update-ref", &main, &new]).unwrap();
                match now {
                    Some(now) => git.run(&["update-ref", &main, now]).unwrap(),
                    None => git.run(&["update-ref", "-d", &main]).unwrap(),
                };
                for (name, there) in [("moving", moving), ("moved", moved)] {
                    if there {
                        git.run(&["update-ref", &request.own(name), &new]).unwrap();
                    }
                }
                let found = look(&request, &intended);
                assert_eq!(found, expected, "{format} {moving} {moved} {now:?}");
                conclude(&request, None);
                let left = git.run(&["for-each-ref", "refs/processfile"]).unwrap();
                assert_eq!(left, "");
            }
            // If it cannot be examined, nothing is known.
            let gone = directory.path().join("gone");
            let nowhere = Git::at(&gone);
            let request = Request {
                user: &nowhere,
                ..request
            };
            assert_eq!(look(&request, &intended), Unknown);
        }
    }

    #[test]
    fn lock_that_somebody_else_has_taken_meanwhile_is_not_removed() {
        let directory = tempfile::tempdir().unwrap();
        let place = |name: &str| directory.path().join(name);
        let text = |name: &str| fs::read_to_string(place(name)).unwrap();
        let taken = || {
            let taken = IndexLock::take(directory.path(), "mark").unwrap();
            assert_eq!(text(LOCK), "mark");
            taken.unwrap()
        };
        drop(taken());
        assert!(!place(LOCK).exists());
        // Somebody has removed ours by hand, and another command of Git has begun.
        let ours = taken();
        fs::remove_file(place(LOCK)).unwrap();
        fs::write(place(LOCK), "theirs").unwrap();
        drop(ours);
        assert_eq!(text(LOCK), "theirs");
        // It is not even touched, which would fail here.
        let allow = |mode| {
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o555);
        let given_up = give_up(&place(LOCK), "mark");
        allow(0o755);
        assert!(!given_up.unwrap());
        // The same, but between the look at the lock and its removal: theirs was moved aside.
        let aside = own_file(&place(LOCK), "old", "mark");
        fs::rename(place(LOCK), &aside).unwrap();
        assert!(!examine(&place(LOCK), &aside, "mark").unwrap());
        assert_eq!(text(LOCK), "theirs");
        // A third one was faster still. Theirs cannot come back.
        fs::write(&aside, "theirs").unwrap();
        fs::write(place(LOCK), "third").unwrap();
        assert!(!examine(&place(LOCK), &aside, "mark").unwrap());
        assert_eq!(text(LOCK), "third");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn target_that_moves_during_the_merge_is_left_alone() {
        let (_directory, git, [one, two, three]) = repository();
        let records = tempfile::tempdir().unwrap();
        let request = request(&git, &one, &two, records.path());
        // Seen before anything is done, and again in the step that moves the branch.
        assert_eq!(
            merge(&request, &mut Vec::new()).unwrap(),
            Outcome::TargetMoved
        );
        git.run(&["checkout", "--quiet", "--detach"]).unwrap();
        let new = create(&request).unwrap();
        let outcome = checked(&request, &branch("main"), &new, "mark").unwrap();
        assert_eq!(outcome, Outcome::TargetMoved);
        assert_eq!(git.commit(&branch("main")).unwrap(), Some(three));
    }

    #[test]
    fn merge_whose_record_cannot_be_read_is_unknown() {
        let (_directory, git, [_, two, three]) = repository();
        let records = tempfile::tempdir().unwrap();
        let request = request(&git, &three, &two, records.path());
        fs::write(request.record(), "damaged").unwrap();
        let mut recovered = Vec::new();
        assert_eq!(merge(&request, &mut recovered).unwrap(), Outcome::Unknown);
        assert!(recovered[0].contains("could not find out"));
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
        let records = tempfile::tempdir().unwrap();
        move_branch(&request(&git, one, two, records.path()), &main, one, two).unwrap();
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
        let request = request(&git, &old, &new, records.path());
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
