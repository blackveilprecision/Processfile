//! The conditional local merge (§11): the only place that writes to the user's repository.
//!
//! The branch moves in one step that fails if it is no longer where it was. Files of a checkout are only updated if that
//! touches nothing the user has changed or that Git does not know about.

use crate::artifact::{Checkout, Merge};
use crate::git::{Change, Failure, Git, branch};
use crate::supervisor::write_whole;
use std::collections::BTreeSet;
use std::fs;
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
    let checkouts = checkouts(user, reference)?;
    for checkout in &checkouts {
        if let Some(reason) = obstacle(checkout, reference, base, new, &changes)? {
            return Ok(Outcome::Blocked(reason));
        }
    }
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
    for checkout in &checkouts {
        let updated = match obstacle(checkout, reference, base, new, &changes) {
            Ok(None) => update(checkout, base, new).map_err(|e| e.to_string()),
            Ok(Some(reason)) => Err(reason),
            Err(e) => Err(e.to_string()),
        };
        merge.checkout = match (updated, merge.checkout) {
            (_, pending @ Checkout::Pending(_)) => pending,
            (Ok(()), _) => Checkout::Updated,
            (Err(reason), _) => Checkout::Pending(reason),
        };
    }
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

/// The worktrees that have the branch checked out, or are in the middle of rebasing or bisecting it.
fn checkouts(user: &Git, reference: &str) -> Result<Vec<Git>, Failure> {
    let list = user.run(&["worktree", "list", "--porcelain", "-z"])?;
    let mut checkouts = Vec::new();
    for worktree in list.split("\0\0") {
        let mut lines = worktree.split('\0');
        let path = lines.next().and_then(|line| line.strip_prefix("worktree "));
        let Some(path) = path.map(PathBuf::from) else {
            continue;
        };
        let lines: Vec<_> = lines.collect();
        if lines.contains(&"bare") || !path.exists() {
            continue;
        }
        let git = Git::at(path);
        if lines.contains(&format!("branch {reference}").as_str())
            || operation(&git, reference)?.is_some()
        {
            checkouts.push(git);
        }
    }
    Ok(checkouts)
}

/// An operation of Git on this branch that is not finished.
fn operation(checkout: &Git, reference: &str) -> Result<Option<&'static str>, Failure> {
    let directory = PathBuf::from(checkout.run(&["rev-parse", "--absolute-git-dir"])?);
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
    let git_directory = PathBuf::from(checkout.run(&["rev-parse", "--absolute-git-dir"])?);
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
    if git_directory.join("index.lock").exists() {
        return Ok(Some(format!("another Git command is at work in {place}")));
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
    // On a copy of the index, so that nothing of the user's is written.
    let copy = tempfile::tempdir()?;
    let index = copy.path().join("index");
    let original = git_directory.join("index");
    if original.exists() {
        fs::copy(original, &index)?;
    }
    let scratch = checkout.with_index(index);
    // Fails if there are changes, which is not of interest here.
    let _ = scratch.run(&["update-index", "-q", "--refresh"]);
    let test = scratch.run(&["read-tree", "-m", "-u", "--dry-run", old, new]);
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

fn update(checkout: &Git, old: &str, new: &str) -> Result<(), Failure> {
    let _ = checkout.run(&["update-index", "-q", "--refresh"]);
    checkout
        .run(&["read-tree", "-m", "-u", old, new])
        .map(|_| ())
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
        let checkouts = checkouts(&git, &main).unwrap();
        assert_eq!(checkouts.len(), 1);
        let obstacle = obstacle(&checkouts[0], &main, &one, &two, &[]).unwrap();
        assert!(obstacle.unwrap().contains("a rebase is not finished"));
    }
}
