//! Where the work of a run happens (§6), and what a candidate changes (§7, §10).
//!
//! The engine owns a bare clone per project. Nothing that a run executes gets to see the user's repository.

use crate::config::{self, Config, Snapshot};
use crate::fault;
use crate::git::{self, Change, Failure, Git};
use crate::model::{Candidate, Digest, PathReason};
use crate::supervisor::write_whole;
use std::collections::{BTreeMap, BTreeSet, HashSet};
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

/// What came of merging a new base into a candidate.
#[derive(Debug)]
pub enum Combined {
    Merged(String),
    Conflicts(BTreeSet<String>),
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
        self.fetch_base(user)?;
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

    fn fetch_base(&self, user: &Git) -> Result<(), Failure> {
        let kept = format!("refs/processfile/{}/base-{}", self.run, self.base);
        if self.clone.commit(&kept)?.is_none() {
            self.clone.fetch(user.directory(), &self.base, &kept)?;
        }
        Ok(())
    }

    /// Whether a commit contains another one.
    fn contains(&self, commit: &str, older: &str) -> Result<bool, Failure> {
        self.clone
            .ask(&["merge-base", "--is-ancestor", older, commit])
    }

    /// Merges the base of this workspace, which is new, into a candidate that was made for an earlier one. The branch of the
    /// run and `work` stay as they are until an implementer needs them, so there is nothing to undo if this is cut off.
    /// Returns the files that conflict instead if Git cannot do it alone.
    pub fn refresh(
        &self,
        user: &Git,
        candidate: &str,
        earlier_base: &str,
    ) -> Result<Result<Combined, Refusal>, Failure> {
        self.fetch_base(user)?;
        fault::point("refresh-fetched");
        if !self.contains(&self.base, earlier_base)? {
            let reason = "it was rewritten, and does not contain the commit any more that the run is based on";
            return Ok(Err(Refusal::Other(reason.into())));
        }
        // The attributes that say how files are merged are those of the candidate.
        self.show(candidate)?;
        let (tree, conflicts) = self.check.merge_trees(candidate, &self.base)?;
        if let Some(conflicts) = conflicts {
            return Ok(Ok(Combined::Conflicts(conflicts)));
        }
        let kept = format!("refs/processfile/{}/refreshed-{}", self.run, self.base);
        // An earlier process may have been cut off after this.
        if let Some(done) = self.clone.commit(&kept)? {
            let [parents, trees] = ["^@", "^{tree}"].map(|what| format!("{done}{what}"));
            let is = self.clone.run(&["rev-parse", &parents, &trees])?;
            if is == format!("{candidate}\n{}\n{tree}", self.base) {
                return Ok(Ok(Combined::Merged(done)));
            }
        }
        let message = format!(
            "Merge the new base into the candidate\n\nProcessfile run {}",
            self.run
        );
        let parents = ["-p", candidate, "-p", &self.base];
        let commit = [&["commit-tree", &tree], &parents[..], &["-m", &message]].concat();
        let commit = self.clone.run(&commit)?;
        fault::point("refresh-committed");
        self.clone.run(&["update-ref", &kept, &commit])?;
        fault::point("refresh-kept");
        Ok(Ok(Combined::Merged(commit)))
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

    /// Whether `work` is in the middle of merging the base.
    fn is_merging(&self) -> Result<bool, Failure> {
        match fs::read_to_string(self.own_directory()?.join("MERGE_HEAD")) {
            Ok(merging) => Ok(merging.trim_end() == self.base),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Makes sure that an implementer can continue in `work`, whatever an earlier one left there: on the branch of the run,
    /// with the base in it. If `last`, the current candidate, does not have the base, both have to be in it, or the base is
    /// just being merged, with the conflicts in the files. Otherwise whatever is there is kept under a name, and the work
    /// continues from `last`.
    pub fn repair_work(
        &self,
        last: &str,
        name: &str,
        recovered: &mut Vec<String>,
    ) -> Result<(), Failure> {
        self.unlock(recovered)?;
        let head = ["rev-parse", "--symbolic-full-name", "HEAD"];
        let tip = self.clone.commit(&self.branch)?;
        let tip = tip.filter(|_| self.work.run(&head).is_ok_and(|head| head == self.branch));
        let behind = !self.contains(last, &self.base)?;
        if let Some(tip) = &tip
            && (!behind || self.contains(tip, last)?)
            && (self.contains(tip, &self.base)? || behind && self.is_merging()?)
        {
            return Ok(());
        }
        // Only the base has moved if the branch still is where the last candidate came from.
        let expected = match &tip {
            Some(tip) => self.contains(last, tip)?,
            None => false,
        };
        let commit = self.work.commit("HEAD")?;
        let staged = format!("{name}-staged");
        let commit = commit.as_deref().unwrap_or(last);
        self.keep_files(commit, [name, &staged], !expected)?;
        fault::point("work-kept");
        let branch = self.branch.trim_start_matches("refs/heads/");
        self.work
            .run(&["checkout", "--quiet", "--force", "-B", branch, last])?;
        self.work.run(&["clean", "-ffdq"])?;
        fault::point("work-moved");
        if behind {
            // It says no if there are conflicts.
            let merge = ["merge", "--quiet", "--no-ff", "--no-commit", &self.base];
            self.work.ask(&merge)?;
            if !self.is_merging()? {
                return Err("the merge of the new base could not be begun".into());
            }
        }
        Ok(())
    }

    /// The result of the implementer: a commit, never a dirty tree. The inner error says why there is none. `last` is the
    /// current candidate. If it was made for an earlier base, the new one has to contain it, so that nothing is lost, and
    /// whatever conflicted has to be resolved.
    pub fn candidate(
        &self,
        last: Option<&str>,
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
        if !self.contains(&commit, &self.base)? {
            return refuse("the candidate does not contain the base");
        }
        if let Some(last) = last
            && !self.contains(last, &self.base)?
        {
            if !self.contains(&commit, last)? {
                return refuse("the candidate does not contain the earlier one");
            }
            let left = self.conflict_markers(last, &commit)?;
            if !left.is_empty() {
                let more = if left.len() > 9 { ", ..." } else { "" };
                let left = left[..left.len().min(9)].join(", ");
                return refuse(&format!("conflict markers are left at {left}{more}"));
            }
        }
        self.describe(commit, snapshot, config)
    }

    /// Where a commit that merges the base into `last` still has the markers of Git in the files that conflicted. Git does not
    /// mind if they are committed. What they look like depends on the files, so the merge is repeated to see it.
    fn conflict_markers(&self, last: &str, commit: &str) -> Result<Vec<String>, Failure> {
        // Like in `work`, where the names of both sides became part of the markers.
        self.show(last)?;
        let (merged, conflicts) = self.check.merge_trees("HEAD", &self.base)?;
        let read = |tree: &str, path: &str| -> Result<Vec<u8>, Failure> {
            let entry = self.clone.entry(tree, path)?;
            match entry.filter(|entry| entry.mode.starts_with("100")) {
                Some(entry) => self.clone.blob(&entry.object),
                None => Ok(Vec::new()),
            }
        };
        let mut found = Vec::new();
        for path in conflicts.iter().flatten() {
            let merged = read(&merged, path)?;
            let ends = lines(&merged).filter_map(|line| {
                let size = repeated(line, b'>');
                let label = line[size..].strip_prefix(b" ")?;
                (size > 0 && label.starts_with(self.base.as_bytes())).then_some(size)
            });
            let sizes: BTreeSet<_> = ends.collect();
            for (n, line) in lines(&read(commit, path)?).enumerate() {
                if let Some((kind, size)) = marker(line)
                    && sizes.contains(&size)
                {
                    found.push((path, n + 1, kind, line.to_vec()));
                }
            }
        }
        if found.is_empty() {
            return Ok(Vec::new());
        }
        // Lines that either side has are content, such as an example. The file may have had another name there.
        let earlier = self.clone.run(&["merge-base", last, &self.base])?;
        for side in [last, &self.base] {
            let changes = self.clone.changes(&earlier, side)?;
            let changed = changes.iter().map(|change| &change.new);
            let changed = changed.filter(|new| new.exists() && !new.is_submodule());
            let changed: Vec<_> = changed.map(|new| new.object.as_str()).collect();
            for content in self.clone.blobs(&changed)? {
                let known: HashSet<_> = lines(&content).collect();
                found.retain(|(.., line)| !known.contains(line.as_slice()));
            }
        }
        // By itself, `=======` may well underline a heading.
        let real = |path: &String| {
            let mut found = found.iter();
            found.any(|(other, _, kind, _)| *other == path && *kind != b'=')
        };
        let left = found.iter().filter(|(path, ..)| real(path));
        Ok(left.map(|(path, n, ..)| format!("{path}:{n}")).collect())
    }

    /// What a commit changes, compared with the base.
    pub fn describe(
        &self,
        commit: String,
        snapshot: &Snapshot,
        config: &Config,
    ) -> Result<Result<Candidate, Refusal>, Failure> {
        let refuse = |reason: &str| Ok(Err(Refusal::Other(reason.into())));
        let changes = self.clone.changes(&self.base, &commit)?;
        if changes.is_empty() {
            return refuse("the candidate changes nothing compared with the base");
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

    /// What `last` had changed and a later commit, which contains the base, has as in the base. Only of interest if `last`
    /// was made for an earlier base.
    pub fn given_up(&self, last: &str, commit: &str) -> Result<Vec<String>, Failure> {
        if self.contains(last, &self.base)? {
            return Ok(Vec::new());
        }
        let paths = |old: &str, new: &str| -> Result<BTreeSet<String>, Failure> {
            let changes = self.clone.changes(old, new)?;
            Ok(changes.into_iter().map(|change| change.path).collect())
        };
        let earlier = self.clone.run(&["merge-base", last, &self.base])?;
        let (changed, changed_now) = (paths(&earlier, last)?, paths(&self.base, commit)?);
        let different = paths(&self.base, last)?;
        let given_up = changed.intersection(&different);
        Ok(given_up
            .filter(|path| !changed_now.contains(*path))
            .cloned()
            .collect())
    }
}

fn lines(content: &[u8]) -> impl Iterator<Item = &[u8]> {
    let lines = content.split(|byte| *byte == b'\n');
    lines.map(|line| line.strip_suffix(b"\r").unwrap_or(line))
}

/// The character of a line that may be a conflict marker, and how often it is repeated: nothing or a space follows.
fn marker(line: &[u8]) -> Option<(u8, usize)> {
    let kind = *line.first().filter(|kind| b"<|=>".contains(kind))?;
    let size = repeated(line, kind);
    let ends = line.get(size).is_none_or(u8::is_ascii_whitespace);
    ends.then_some((kind, size))
}

fn repeated(line: &[u8], byte: u8) -> usize {
    line.iter().take_while(|other| **other == byte).count()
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

    /// The user's repository, with a definition that is not committed yet.
    fn project(directory: &Path) -> Git {
        let user = Git::at(directory.join("user"));
        fs::create_dir(user.directory()).unwrap();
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
            write(&user, name, content);
        }
        user
    }

    fn write(git: &Git, name: &str, content: &str) {
        let file = git.directory().join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    fn commit(git: &Git, message: &str) -> String {
        git.run(&["add", "--all"]).unwrap();
        let name = ["-c", "user.name=Owner", "-c", "user.email=owner@localhost"];
        let commit = ["commit", "--quiet", "--allow-empty", "-m", message];
        git.run(&[&name[..], &commit].concat()).unwrap();
        git.run(&["rev-parse", "HEAD"]).unwrap()
    }

    #[test]
    fn candidate_is_a_commit_on_the_branch_of_the_run_that_contains_the_base() {
        let directory = tempfile::tempdir().unwrap();
        let path = |name: &str| directory.path().join(name);
        let user = project(directory.path());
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
            let candidate = workspace.candidate(None, &found.snapshot, &found.config);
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
        assert!(refused().contains("changes nothing compared with the base"));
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
        let candidate = workspace.candidate(None, &found.snapshot, &found.config);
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

    // Git treats some characters of a path in a special way, unless told not to.
    const LIST: &str = ":the list.txt";

    /// Two sides change what is in the base, so that they conflict. Then somebody resolves that in the worktree. Returns
    /// what is wrong with the commit.
    fn resolution(
        style: &str,
        base: impl Fn(&Git),
        sides: [&dyn Fn(&Git); 2],
        resolve: impl Fn(&Git),
    ) -> Result<String, String> {
        let directory = tempfile::tempdir().unwrap();
        let user = project(directory.path());
        base(&user);
        let base = commit(&user, "One");
        let (clone, runs) = (directory.path().join("clone.git"), directory.path());
        let at = |base: &str| Workspace::of(&user, &clone, &runs.join("run"), "run", base);
        at(&base).prepare(&user).unwrap();
        let work = at(&base).work;
        // Whoever runs this may have set something else.
        for (setting, value) in [("merge.conflictStyle", style), ("core.autocrlf", "false")] {
            work.run(&["config", setting, value]).unwrap();
        }
        let [ours, theirs] = sides;
        ours(&work);
        let last = commit(&work, "Ours");
        theirs(&user);
        let next = at(&commit(&user, "Theirs"));
        let combined = next.refresh(&user, &last, &base).unwrap().unwrap();
        assert!(matches!(combined, Combined::Conflicts(_)));
        next.repair_work(&last, "1-work", &mut Vec::new()).unwrap();
        resolve(&work);
        commit(&work, "Resolve");
        // Something else may have been checked in between.
        next.show(&next.base).unwrap();
        let found = git::definition(&user, None).unwrap();
        let candidate = next.candidate(Some(&last), &found.snapshot, &found.config);
        match candidate.unwrap() {
            Ok(candidate) => Ok(candidate.commit),
            Err(Refusal::Uncommitted(reason) | Refusal::Other(reason)) => Err(reason),
        }
    }

    /// Both sides change the same line of a file, and `around` is what else their versions contain. `resolve` gets what Git
    /// wrote.
    fn resolved(
        style: &str,
        attributes: &str,
        around: [&str; 2],
        resolve: impl Fn(&str) -> String,
    ) -> Result<String, String> {
        let [ours, theirs] = around;
        let common = if ours == theirs { ours } else { "" };
        let base = |git: &Git| {
            write(git, ".gitattributes", attributes);
            write(git, LIST, &format!("{common}1\n"));
        };
        let ours = |git: &Git| write(git, LIST, &format!("{ours}ours\n"));
        let theirs = |git: &Git| write(git, LIST, &format!("{theirs}theirs\n"));
        resolution(style, base, [&ours, &theirs], |work| {
            let conflict = fs::read_to_string(work.directory().join(LIST)).unwrap();
            write(work, LIST, &resolve(&conflict));
            // What has nothing to do with the conflict is nobody's business here.
            write(work, "notes.txt", "<<<<<<< HEAD\n1 \n=======\n>>>>>>> 2\n");
        })
    }

    #[test]
    fn conflict_markers_are_found_whatever_becomes_of_the_file() {
        const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        const EXAMPLE: &str = "<<<<<<< HEAD\n=======\n>>>>>>> branch\n";
        let base = |git: &Git| write(git, "a.txt", LINES);
        let change = |git: &Git, to: &str, line: &str| {
            git.run(&["mv", "a.txt", to]).unwrap();
            write(git, to, &LINES.replace('5', line));
        };
        let nothing = |_: &Git| {};

        // Both sides give the file another name. Git uses longer markers then.
        let ours = |git: &Git| change(git, "b.txt", "ours");
        let theirs = |git: &Git| change(git, "c.txt", "theirs");
        let reason = resolution("merge", base, [&ours, &theirs], nothing).unwrap_err();
        let left = "at b.txt:5, b.txt:7, b.txt:9, c.txt:5, c.txt:7, c.txt:9";
        assert!(reason.ends_with(left), "{reason}");

        // The target changes how long they are from now on, which does not count for this merge.
        let ours = |git: &Git| write(git, "a.txt", &LINES.replace('5', "ours"));
        let theirs = |git: &Git| {
            write(git, "a.txt", &LINES.replace('5', "theirs"));
            write(git, ".gitattributes", "*.txt conflict-marker-size=12");
        };
        let reason = resolution("merge", base, [&ours, &theirs], nothing).unwrap_err();
        assert!(reason.ends_with("at a.txt:5, a.txt:7, a.txt:9"), "{reason}");

        // The target adds an example to a file that has another name in the candidate.
        let ours = |git: &Git| change(git, "b.txt", "ours");
        let theirs = |git: &Git| {
            let text = LINES.replace('5', "theirs");
            write(git, "a.txt", &format!("{text}{EXAMPLE}"));
        };
        let both = |git: &Git| {
            let text = LINES.replace('5', "both");
            write(git, "b.txt", &format!("{text}{EXAMPLE}"));
        };
        resolution("merge", base, [&ours, &theirs], both).unwrap();
        resolution("merge", base, [&ours, &theirs], nothing).unwrap_err();
    }

    #[test]
    fn conflict_markers_of_a_resolution_are_found_and_nothing_else() {
        const EXAMPLE: &str = "Example:\n<<<<<<< HEAD\n=======\n>>>>>>> branch\n";
        type Resolve = fn(&str) -> String;
        let same: Resolve = |text| text.into();
        let windows: Resolve = |text| text.replace('\n', "\r\n");
        let end: Resolve = |text| text.lines().skip(3).collect::<Vec<_>>().join("\n");
        let wrong = [
            ("merge", "", "", same, "1, 3, 5"),
            ("diff3", "", "", same, "1, 3, 5, 7"),
            ("zdiff3", "", "", same, "1, 3, 5, 7"),
            (
                "merge",
                "*.txt conflict-marker-size=12",
                "",
                same,
                "1, 3, 5",
            ),
            // Only what Git has added counts, although the first line looks the same.
            ("merge", "", EXAMPLE, same, "9"),
            // Neither other line ends nor a file whose changes Git does not show hide it, and one line is enough.
            ("merge", "", "", windows, "1, 3, 5"),
            ("merge", "*.txt -diff merge", "", same, "1, 3, 5"),
            ("merge", "", "", end, "2"),
        ];
        // An example, a heading, longer lines, quotations, and spaces that Git would complain about.
        let right: [Resolve; 5] = [
            |_| format!("{EXAMPLE}both\n"),
            |_| format!("{EXAMPLE}both\n").replace('\n', "\r\n"),
            |_| "Heading\n=======\nboth\n".into(),
            |_| "<<<<<<<<\n=========\n>>>>>>>>\n<<<<<<<a\nboth\n".into(),
            |_| "both \t\n \tboth\n\n\n".into(),
        ];
        std::thread::scope(|scope| {
            for (style, attributes, around, resolve, lines) in wrong {
                scope.spawn(move || {
                    let reason = resolved(style, attributes, [around; 2], resolve).unwrap_err();
                    let left = reason
                        .strip_prefix("conflict markers are left at ")
                        .unwrap();
                    assert_eq!(
                        left.replace(":the list.txt:", ""),
                        lines,
                        "{style} {attributes}"
                    );
                });
            }
            let heading = right[2];
            scope.spawn(move || resolved("merge", "", ["", ""], heading).unwrap());
            // It does not matter which side has the example.
            for around in [[EXAMPLE, EXAMPLE], [EXAMPLE, ""], ["", EXAMPLE]] {
                scope.spawn(move || {
                    for resolve in right {
                        resolved("merge", "", around, resolve).unwrap();
                    }
                });
            }
        });
    }

    #[test]
    fn new_base_reaches_the_work_only_with_an_implementer() {
        let directory = tempfile::tempdir().unwrap();
        let user = project(directory.path());
        write(&user, "list.txt", "1\n2\n3\n4\n5\n");
        let base = commit(&user, "One");
        let (clone, runs) = (directory.path().join("clone.git"), directory.path());
        let at = |base: &str| Workspace::of(&user, &clone, &runs.join("run"), "run", base);
        at(&base).prepare(&user).unwrap();
        let work = at(&base).work;
        write(&work, "list.txt", "one\n2\n3\n4\n5\n");
        let candidate = commit(&work, "Ours");
        write(&user, "list.txt", "1\n2\n3\n4\nfive\n");
        let next = commit(&user, "Theirs");

        // Git can do it alone. If the program does not remember that it was done, it is not done again.
        let refresh = |new: &str, candidate: &str| {
            let combined = at(new).refresh(&user, candidate, &base);
            combined.unwrap().unwrap()
        };
        let merged = |combined| match combined {
            Combined::Merged(commit) => commit,
            Combined::Conflicts(paths) => panic!("{paths:?}"),
        };
        let first = merged(refresh(&next, &candidate));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(merged(refresh(&next, &candidate)), first);
        let list = work.run(&["show", &format!("{first}:list.txt")]).unwrap();
        assert_eq!(list, "one\n2\n3\n4\nfive");
        // What was kept counts only for the same candidate.
        write(&work, "more.txt", "more");
        let later = commit(&work, "More");
        let second = merged(refresh(&next, &later));
        let parents = work.run(&["rev-parse", &format!("{second}^@")]).unwrap();
        assert_eq!(parents, format!("{later}\n{next}"));
        let branch = || work.run(&["rev-parse", "refs/heads/processfile/run"]);
        assert_eq!(branch().unwrap(), later);

        // An implementer continues from the merge, and nothing has to be kept for that.
        let repair = |last: &str, name: &str| {
            at(&next).repair_work(last, name, &mut Vec::new()).unwrap();
            at(&next).kept(name.split('-').next().unwrap()).unwrap()
        };
        assert!(repair(&second, "1-work").is_empty());
        assert_eq!(branch().unwrap(), second);

        // A failure of Git is none of these answers, and says why.
        let unknown = "1".repeat(40);
        let failed = at(&next).check.merge_trees(&unknown, &next).unwrap_err();
        assert!(failed.to_string().contains(&unknown), "{failed}");

        // The candidate says that this file is never merged line by line. That is respected, so a person or an agent does it.
        work.run(&["checkout", "--quiet", "-B", "processfile/run", &later])
            .unwrap();
        write(&work, ".gitattributes", "list.txt -merge\n");
        let last = commit(&work, "Attributes");
        let conflicts = BTreeSet::from(["list.txt".to_string()]);
        assert!(matches!(refresh(&next, &last), Combined::Conflicts(paths) if paths == conflicts));
        assert!(repair(&last, "2-work").is_empty());
        assert!(at(&next).is_merging().unwrap());
        // Whoever continues finds what was resolved already, whether it is committed or not.
        write(&work, "list.txt", "one\n2\n3\n4\nfive\n");
        assert!(repair(&last, "3-work").is_empty());
        assert!(at(&next).is_merging().unwrap());
        let read = |name: &str| fs::read_to_string(work.directory().join(name)).unwrap();
        assert_eq!(read("list.txt"), "one\n2\n3\n4\nfive\n");
        // Somebody has given up the merge but left something. It is kept, and the merge begins again.
        work.run(&["merge", "--abort"]).unwrap();
        write(&work, "note.txt", "note");
        let kept = repair(&last, "4-work")["4-work"].clone();
        let note = work.run(&["show", &format!("{kept}:note.txt")]).unwrap();
        assert_eq!(note, "note");
        assert!(at(&next).is_merging().unwrap() && !work.directory().join("note.txt").exists());
        // Nor is it enough that something else is just being merged.
        work.run(&["merge", "--abort"]).unwrap();
        let _ = work.run(&["merge", "--quiet", "--no-commit", &first]);
        let merging = || work.run(&["rev-parse", "MERGE_HEAD"]).unwrap();
        assert_eq!(merging(), first);
        repair(&last, "7-work");
        assert_eq!(merging(), next);
        write(&work, "list.txt", "one\n2\n3\n4\nfive\n");
        let resolved = commit(&work, "Resolve");
        assert!(repair(&last, "5-work").is_empty());
        assert_eq!(branch().unwrap(), resolved);
        // A commit that only has the base is not enough.
        work.run(&["checkout", "--quiet", "-B", "processfile/run", &next])
            .unwrap();
        let dropped = commit(&work, "Dropped");
        let kept = repair(&last, "6-work")["6-work"].clone();
        let parent = work.run(&["rev-parse", &format!("{kept}^")]).unwrap();
        assert_eq!(parent, dropped);
        assert_eq!(branch().unwrap(), last);
    }
}
