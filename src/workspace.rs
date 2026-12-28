//! Where the work of a run happens (§6), and what a candidate changes (§7, §10).
//!
//! The engine owns a bare clone per project. Agents and checks work in repositories of their own, made from it, and use Git
//! there as they like. Only their files count: the engine never runs Git with the configuration, the index or the
//! references of a workspace, and makes every commit that matters itself. Nothing that a run executes gets to see the
//! user's repository or the clone.

use crate::artifact::{Files, Resolution};
use crate::config::{self, Config, Snapshot};
use crate::fault;
use crate::git::{self, Change, Failure, Git};
use crate::model::{Candidate, Digest, PathReason};
use crate::resolution::Conflict;
use crate::supervisor::write_whole;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use tempfile::TempDir;

/// Commits that the engine or an agent makes carry this name, not the user's. An agent can still name another author, for
/// example when it applies somebody's patch.
const NAME: &str = "Processfile";
const EMAIL: &str = "processfile@localhost";

/// The branch of a workspace on which an implementer finds itself. The clone has one with the same name for the candidates.
fn branch(run: &str) -> String {
    git::branch(&format!("processfile/{run}"))
}

/// How a workspace differs from what it should be.
#[derive(Debug)]
pub struct Disturbance {
    pub reason: String,
    /// Only files changed. The same commit is still checked out.
    pub only_files: bool,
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
    /// Where the implementer works.
    pub work: PathBuf,
    /// Where everything is examined, at one commit.
    pub check: PathBuf,
    run: String,
    base: String,
}

/// What `work` was made from. It is written when `work` is complete, and before anything can work there.
#[derive(Debug, Serialize, Deserialize)]
struct Made {
    base: String,
    /// The candidate that the implementer continues from, or the base.
    last: String,
    /// The commit whose files the implementer found: `last`, or its merge with the base, with the conflicts in the files.
    origin: String,
    /// The latest commit in `work` that is not by this implementer.
    head: String,
}

/// What an implementer hands in, besides the files themselves.
#[derive(Clone, Copy, Debug)]
pub struct Claim<'a> {
    pub attempt: u32,
    pub summary: &'a str,
    /// The files that it says it has changed.
    pub files: Option<&'a [String]>,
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
        // Some file systems do not distinguish the case, and Git asks for the file by its name.
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.eq_ignore_ascii_case(".gitattributes") {
            attributes.push((head.rsplit(' ').next().unwrap_or_default(), path));
        }
    }
    let objects: Vec<_> = attributes.iter().map(|(object, _)| *object).collect();
    for (content, (_, path)) in git.blobs(&objects)?.iter().zip(attributes) {
        let content = String::from_utf8_lossy(content);
        let lines = content.lines().filter(|line| !line.starts_with('#'));
        let mut words = lines.flat_map(str::split_whitespace);
        if let Some(filter) = words.find_map(|word| word.strip_prefix("filter=")) {
            let message =
                format!("filters of Git, such as LFS, are not supported: {path} names `{filter}`");
            return Err(message.into());
        }
    }
    Ok(())
}

impl Workspace {
    /// Where everything is, or will be once it is prepared.
    pub fn of(user: &Git, clone: &Path, directory: &Path, run: &str, base: &str) -> Self {
        Workspace {
            clone: user.engine(clone),
            work: directory.join("work"),
            check: directory.join("check"),
            run: run.into(),
            base: base.into(),
        }
    }

    /// Creates what is not complete yet, and leaves alone what is.
    pub fn prepare(&self, user: &Git) -> Result<(), Failure> {
        if !self.clone.directory().exists() {
            create_bare(user, self.clone.directory())?;
        }
        fault::point("clone-created");
        self.fetch_base(user)
    }

    fn fetch_base(&self, user: &Git) -> Result<(), Failure> {
        let kept = self.own(&format!("base-{}", self.base));
        if self.clone.commit(&kept)?.is_some() {
            return Ok(());
        }
        self.clone.fetch(user.directory(), &self.base, &kept)
    }

    /// A reference in the clone that only this run uses.
    fn own(&self, name: &str) -> String {
        format!("refs/processfile/{}/{name}", self.run)
    }

    /// Makes a new repository with the files of this commit. It has no remote, and shares no file with any other one. What
    /// it contains is the history of the target, and what the commit adds to it.
    fn make(&self, place: &Path, commit: &str, checkout: &[&str]) -> Result<(), Failure> {
        remove(place)?;
        fs::create_dir_all(place)?;
        let git = self.clone.engine(place.join(".git")).on(place);
        create(&git, &place.join(".git"), self.object_format(), false)?;
        // Git transfers what these commits contain and nothing else, whatever other runs have left in the clone.
        // shortcut: a history of several 100,000 commits takes minutes; try `git clone --no-hardlinks` if a project has one.
        let commits = [
            (self.base.as_str(), "refs/processfile/base"),
            (commit, "refs/processfile/commit"),
        ];
        git.fetch_all(self.clone.directory(), &commits)?;
        let checkout = [&["checkout", "--quiet"], checkout, &[commit]].concat();
        git.run(&checkout).map(|_| ())
    }

    fn object_format(&self) -> &str {
        match self.base.len() {
            64 => "sha256",
            _ => "sha1",
        }
    }

    /// Whether a commit contains another one.
    fn contains(&self, commit: &str, older: &str) -> Result<bool, Failure> {
        self.clone
            .ask(&["merge-base", "--is-ancestor", older, commit])
    }

    /// Merges the base of this workspace, which is new, into a candidate that was made for an earlier one. `work` stays as
    /// it is until an implementer needs it, so there is nothing to undo if this is cut off. Returns the files that conflict
    /// instead if Git cannot do it alone. The inner error says why the run cannot continue on this base.
    pub fn refresh(
        &self,
        user: &Git,
        candidate: &str,
        earlier_base: &str,
    ) -> Result<Result<Combined, String>, Failure> {
        self.fetch_base(user)?;
        fault::point("refresh-fetched");
        if !self.contains(&self.base, earlier_base)? {
            let reason = "it was rewritten, and does not contain the commit any more that the run is based on";
            return Ok(Err(reason.into()));
        }
        let (tree, conflicts) = self.merge(candidate)?;
        if let Some(conflicts) = conflicts {
            return Ok(Ok(Combined::Conflicts(conflicts)));
        }
        let kept = self.own(&format!("refreshed-{}", self.base));
        let parents = [candidate, &self.base];
        // An earlier process may have been cut off after this.
        if let Some(done) = self.clone.commit(&kept)?
            && self.is(&done, &parents, &tree)?
        {
            return Ok(Ok(Combined::Merged(done)));
        }
        let message = format!(
            "Merge the new base into the candidate\n\nProcessfile run {}",
            self.run
        );
        let commit = self.record(&tree, &parents, &message, None)?;
        fault::point("refresh-committed");
        self.clone.run(&["update-ref", &kept, &commit])?;
        fault::point("refresh-kept");
        Ok(Ok(Combined::Merged(commit)))
    }

    /// What Git makes of a candidate and the base. This uses `check`: the attributes that say how files are merged are those
    /// of the candidate.
    fn merge(&self, candidate: &str) -> Result<(String, Option<BTreeSet<String>>), Failure> {
        self.show(candidate)?;
        self.clone
            .on(&self.check)
            .merge_trees(candidate, &self.base)
    }

    /// Whether a commit has exactly these parents and this tree.
    fn is(&self, commit: &str, parents: &[&str], tree: &str) -> Result<bool, Failure> {
        let [its, tree_of] = ["^@", "^{tree}"].map(|what| format!("{commit}{what}"));
        let is = self.clone.run(&["rev-parse", &its, &tree_of])?;
        Ok(is.lines().eq(parents.iter().copied().chain([tree])))
    }

    /// Creates a commit of the engine in the clone, which nothing refers to yet.
    fn record(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
        author: Option<&(String, String)>,
    ) -> Result<String, Failure> {
        let settings = author.map(|(name, email)| {
            [
                format!("author.name={name}"),
                format!("author.email={email}"),
            ]
        });
        let mut arguments = Vec::new();
        for setting in settings.iter().flatten() {
            arguments.extend(["-c", setting]);
        }
        arguments.extend(["commit-tree", tree, "-m", message]);
        for parent in parents {
            arguments.extend(["-p", parent]);
        }
        self.clone.run(&arguments)
    }

    /// Puts exactly this commit into `check`, which is made anew for that, so nothing is left that an earlier stage or check
    /// did there. Fails if that cannot be shown to be the case.
    pub fn show(&self, commit: &str) -> Result<(), Failure> {
        self.make(&self.check, commit, &["--detach"])?;
        // Here ignored files count as well.
        let tree = self.clone.tree(commit)?;
        let found = self.files(&self.check, &tree, &["--force"])?;
        match differences(&self.clone, &tree, &found.tree()?)? {
            None => Ok(()),
            Some(reason) => {
                Err(format!("a fresh checkout is not what was committed: {reason}").into())
            }
        }
    }

    /// The files that are in a workspace now, if these were there at first. Those that Git ignores are only there if they
    /// were from the beginning. No index of the workspace is asked, because it can hide changes.
    fn files(&self, place: &Path, origin: &str, add: &[&str]) -> Result<Found, Failure> {
        let directory = tempfile::tempdir()?;
        let git = self
            .clone
            .on(place)
            .with_index(directory.path().join("index"));
        git.run(&["read-tree", origin])?;
        git.run(&[&["add", "--all"], add].concat())?;
        Ok(Found { directory, git })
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

    /// Puts such a tree into `check`, in place of the one that is there, and leaves alone what Git ignores and every file that
    /// is right already. Git does it, so that nothing is written through a link that the candidate contains.
    pub fn fill(&self, present: &str, tree: &str) -> Result<(), Failure> {
        let found = self.files(&self.check, present, &[])?;
        found.git.run(&["read-tree", "--reset", "-u", tree])?;
        // The check finds the same in its own index. An earlier one may have put a link there.
        let own = own_directory(&self.check)?;
        let next = own.join("index.processfile");
        remove(&next)?;
        fs::copy(found.directory.path().join("index"), &next)?;
        fs::rename(next, own.join("index"))?;
        Ok(())
    }

    /// Whether `check` is no longer what it was, apart from ignored files. What is there instead is kept under a name.
    pub fn disturbed(
        &self,
        commit: &str,
        tree: &str,
        name: &str,
    ) -> Result<Option<Disturbance>, Failure> {
        let found = self.files(&self.check, tree, &[])?.tree()?;
        let metadata = Metadata::of(self, &self.check);
        let metadata = metadata.and_then(|metadata| Ok((metadata.head()?, metadata)));
        let (mut parent, mut only_files) = (commit, false);
        let reason = match &metadata {
            Ok((Some(head), _)) if head == commit => {
                only_files = true;
                match differences(&self.clone, tree, &found)? {
                    Some(reason) => reason,
                    None => return Ok(None),
                }
            }
            Ok((Some(head), metadata)) => {
                metadata.fetch(&self.clone, head, &self.own(&format!("kept/{name}")))?;
                parent = head;
                "checked out another commit".into()
            }
            _ => "damaged what Git keeps there".into(),
        };
        self.keep(&found, parent, name)?;
        Ok(Some(Disturbance { reason, only_files }))
    }

    /// Keeps files that no candidate contains, so that a person can look at them later.
    fn keep(&self, tree: &str, parent: &str, name: &str) -> Result<(), Failure> {
        let message = format!("Left behind by {name}");
        let commit = self.record(tree, &[parent], &message, None)?;
        let reference = self.own(&format!("kept/{name}"));
        self.clone.run(&["update-ref", &reference, &commit])?;
        fault::point("files-kept");
        Ok(())
    }

    /// The commits that keep what an attempt left behind, by name.
    pub fn kept(&self, attempt: impl fmt::Display) -> Result<BTreeMap<String, String>, Failure> {
        if !self.clone.directory().exists() {
            return Ok(BTreeMap::new());
        }
        let place = self.own("kept/");
        let format = "--format=%(objectname) %(refname)";
        let kept = ["for-each-ref", format, &format!("{place}{attempt}-*")];
        let kept = self.clone.run(&kept)?;
        let kept = kept.lines().filter_map(|line| line.split_once(' '));
        let name = |reference: &str| reference.trim_start_matches(&place).to_string();
        Ok(kept
            .map(|(commit, reference)| (name(reference), commit.into()))
            .collect())
    }

    // The implementer

    fn record_of_work(&self) -> PathBuf {
        self.work.with_file_name("work.json")
    }

    /// Without a record, nothing has worked in `work` yet, and whatever is there was only half created.
    fn made(&self) -> Result<Option<Made>, Failure> {
        match fs::read(self.record_of_work()) {
            Ok(record) => Ok(Some(serde_json::from_slice(&record)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Removes the workspaces of a finished run. Before that, everything that only `work` has is kept in the clone: files
    /// that are in no commit, unless Git ignores them, whatever is staged, and all commits, stashes included. Fails with
    /// nothing removed if that is impossible, or if something cannot be examined. Returns what was kept since the last
    /// attempt of the run, or `None` if there is nothing to remove.
    pub fn clean_up(&self) -> Result<Option<BTreeMap<String, String>>, Failure> {
        let workspaces = [&self.work, &self.check];
        if !workspaces.iter().any(|path| path.exists()) {
            return Ok(None);
        }
        // Once this is there, the workspaces may be half removed and are not looked at any more.
        let record = self.work.with_file_name("cleaned.json");
        if !record.exists() {
            if let Some(made) = self.made()? {
                self.retain(&made, ["final-files", "final-staged", "final"])?;
            }
            write_whole(&record, &self.kept("final")?)?;
        }
        fault::point("cleanup-recorded");
        for path in workspaces {
            remove(path)?;
            fault::point("cleanup-removed");
        }
        Ok(Some(serde_json::from_slice(&fs::read(record)?)?))
    }

    /// Keeps what `work` has and the clone does not, under these names: the files, what is staged and neither on disk nor in
    /// the commit, and commits, whose name is continued with their identifier.
    fn retain(&self, made: &Made, [files, staged, commits]: [&str; 3]) -> Result<(), Failure> {
        let metadata = Metadata::of(self, &self.work)?;
        let head = metadata.head()?;
        for (object, kind) in metadata.objects()? {
            let known = kind == "commit"
                && self.clone.ask(&["cat-file", "-e", &object])?
                && self.is_kept(&object)?;
            if !known {
                let name = format!("kept/{commits}-{}", &object[..12]);
                metadata.fetch(&self.clone, &object, &self.own(&name))?;
            }
        }
        // A branch without a commit has none yet.
        let parent = head.as_deref().unwrap_or(&made.origin);
        let tree = self.clone.tree(parent)?;
        let found = self.files(&self.work, &made.origin, &[])?;
        // A file that Git ignores but that was staged may have been edited since.
        found.include(metadata.paths()?)?;
        let found = found.tree()?;
        let mut kept = vec![tree.clone(), self.clone.tree(&made.origin)?];
        if let Some(candidate) = self.clone.commit(&branch(&self.run))? {
            kept.push(self.clone.tree(&candidate)?);
        }
        if !kept.contains(&found) {
            self.keep(&found, parent, files)?;
        }
        let mut known = self.clone.changes(&tree, &found)?;
        for (side, commit) in metadata.staged(parent)? {
            let changes = metadata.git.changes(&tree, &commit)?;
            if changes.iter().any(|change| !known.contains(change)) {
                let name = format!("kept/{staged}{side}");
                metadata.fetch(&self.clone, &commit, &self.own(&name))?;
                fault::point("files-kept");
                known.extend(changes);
            }
        }
        Ok(())
    }

    /// Whether some reference of the clone leads to a commit.
    fn is_kept(&self, commit: &str) -> Result<bool, Failure> {
        let contains = ["for-each-ref", "--count=1", "--contains", commit];
        Ok(!self.clone.run(&contains)?.is_empty())
    }

    /// Makes sure that an implementer can go on from `last`, the current candidate or the base. An implementer that was cut
    /// off, or that made `last`, has left files in `work` that are useful still, so the next one finds them. If they belong
    /// to anything else, they are kept under a name, and `work` is made anew. If `last` does not contain the base, the two
    /// conflict, and the files are what Git makes of both.
    pub fn repair_work(
        &self,
        last: &str,
        name: &str,
        recovered: &mut Vec<String>,
    ) -> Result<(), Failure> {
        let record = self.record_of_work();
        if let Some(made) = self.made()? {
            let continues = made.base == self.base;
            if continues && made.last == last {
                return unlock(&self.work, recovered);
            }
            if continues && self.contains(last, &made.last)? {
                let head = Metadata::of(self, &self.work)?.head()?;
                let next = Made {
                    base: made.base,
                    last: last.into(),
                    origin: last.into(),
                    head: head.unwrap_or(made.head),
                };
                write_whole(&record, &next)?;
                return unlock(&self.work, recovered);
            }
            self.retain(&made, [name, &format!("{name}-staged"), name])?;
            fault::point("work-kept");
            fs::remove_file(&record)?;
        }
        let origin = if self.contains(last, &self.base)? {
            last.to_string()
        } else {
            let (tree, conflicts) = self.merge(last)?;
            let message = "Both sides of a conflict, to be resolved";
            let merge = self.record(&tree, &[last, &self.base], message, None)?;
            // Save the paths before publishing the merge or letting an implementer work on it.
            write_whole(&self.conflict_paths(&merge), &conflicts)?;
            let kept = self.own(&format!("conflict-{}", self.base));
            self.clone.run(&["update-ref", &kept, &merge])?;
            merge
        };
        let branch = format!("processfile/{}", self.run);
        self.make(&self.work, &origin, &["-B", &branch])?;
        fault::point("work-made");
        let made = Made {
            base: self.base.clone(),
            last: last.into(),
            head: origin.clone(),
            origin,
        };
        write_whole(&record, &made)?;
        fault::point("work-moved");
        Ok(())
    }

    /// Makes a commit of the files in `work`, whatever the implementer did with Git, and says how they compare with what it
    /// claims. The inner error says why there is no candidate. If `last`, the current one, was made for an earlier base, the
    /// new one is a merge of both, and whatever conflicted has to be resolved.
    pub fn candidate(
        &self,
        last: Option<&str>,
        recorded: Option<&BTreeSet<String>>,
        claim: Claim,
        snapshot: &Snapshot,
        config: &Config,
    ) -> Result<Result<(Candidate, Files), String>, Failure> {
        let last = last.unwrap_or(&self.base);
        let made = self.made()?.filter(|made| made.last == last);
        let made = made.ok_or("the workspace of the implementer was made for something else")?;
        let metadata = Metadata::of(self, &self.work)?;
        // Its own commits are only a part of the record.
        let head = metadata.head()?;
        if let Some(head) = head.as_ref().filter(|head| **head != made.head)
            && !(self.clone.ask(&["cat-file", "-e", head])? && self.is_kept(head)?)
        {
            let name = format!("kept/{}-commits", claim.attempt);
            metadata.fetch(&self.clone, head, &self.own(&name))?;
        }
        let found = self.files(&self.work, &made.origin, &[])?;
        let listed = claim.files.map(|files| self.listed(files));
        let listed_too = listed.iter().flatten().cloned();
        let included = found.include(metadata.paths()?.into_iter().chain(listed_too))?;
        let tree = found.tree()?;
        if let Err(reason) = check_supported(&self.clone, &tree) {
            return Ok(Err(reason.to_string()));
        }
        let behind = !self.contains(last, &self.base)?;
        if behind {
            let left = self.conflict(last, recorded)?.markers(&tree)?;
            if !left.is_empty() {
                let more = if left.len() > 9 { ", ..." } else { "" };
                let left = left[..left.len().min(9)].join(", ");
                return Ok(Err(format!("conflict markers are left at {left}{more}")));
            }
        }
        let commit = if !behind && tree == self.clone.tree(last)? {
            last.to_string()
        } else {
            let parents = [last, &self.base];
            let parents = &parents[..if behind { 2 } else { 1 }];
            let candidate = self.commit(&tree, parents, claim, &made.head, head.as_deref())?;
            fault::point("candidate-kept");
            candidate
        };
        let changes = self.clone.changes(&made.origin, &tree)?;
        let changed: BTreeSet<_> = changes.into_iter().map(|change| change.path).collect();
        let (ignored, omitted) = found.ignored()?;
        let files = Files {
            unexpected: match &listed {
                Some(listed) => changed.difference(listed).cloned().collect(),
                None => BTreeSet::new(),
            },
            unchanged: match &listed {
                Some(listed) => listed.difference(&changed).cloned().collect(),
                None => BTreeSet::new(),
            },
            listed,
            included,
            ignored,
            omitted,
        };
        let candidate = self.describe(commit, snapshot, config)?;
        Ok(candidate.map(|candidate| (candidate, files)))
    }

    /// What an implementer may mean with a path: one that begins at the workspace, or a complete one. Others stay as they
    /// are, and turn out to be no file that has changed.
    fn listed(&self, files: &[String]) -> BTreeSet<String> {
        let real = fs::canonicalize(&self.work).unwrap_or_else(|_| self.work.clone());
        let name = |file: &String| {
            let path = Path::new(file);
            let own = [&self.work, &real];
            let own = own.iter().find_map(|own| path.strip_prefix(own).ok());
            let parts = own.unwrap_or(path).components();
            let parts: PathBuf = parts.filter(|part| *part != Component::CurDir).collect();
            parts.to_string_lossy().into_owned()
        };
        files.iter().map(name).collect()
    }

    /// The commit of the candidate, on the branch of the run. An author whom the implementer has named on its own commits is
    /// named here as well.
    fn commit(
        &self,
        tree: &str,
        parents: &[&str],
        claim: Claim,
        before: &str,
        head: Option<&str>,
    ) -> Result<String, Failure> {
        // An earlier process may have been cut off after this.
        let branch = branch(&self.run);
        if let Some(tip) = self.clone.commit(&branch)?
            && self.is(&tip, parents, tree)?
        {
            return Ok(tip);
        }
        let mut authors = BTreeSet::new();
        if let Some(head) = head {
            let log = ["log", "-z", "--format=%an%n%ae", head, "--not", before];
            for author in self.clone.run(&log)?.split_terminator('\0') {
                let (name, email) = author.split_once('\n').unwrap_or((author, ""));
                if email != EMAIL {
                    authors.insert((name.to_string(), email.to_string()));
                }
            }
        }
        let summary = claim.summary.replace('\0', " ");
        let summary = summary.trim();
        let (first, rest) = summary.split_once('\n').unwrap_or((summary, ""));
        let subject: String = first.trim().chars().take(72).collect();
        let mut message = match (subject == first.trim(), rest.trim()) {
            (true, "") => subject,
            (true, rest) => format!("{subject}\n\n{rest}"),
            (false, _) => format!("{subject}...\n\n{summary}"),
        };
        message += &format!("\n\nProcessfile run {}\n", self.run);
        let author = match authors.len() {
            1 => authors.pop_first(),
            _ => None,
        };
        for (n, (name, email)) in authors.iter().enumerate() {
            message += if n == 0 { "\n" } else { "" };
            message += &format!("Co-authored-by: {name} <{email}>\n");
        }
        let commit = self.record(tree, parents, &message, author.as_ref())?;
        fault::point("candidate-committed");
        self.clone.run(&["update-ref", &branch, &commit])?;
        Ok(commit)
    }

    fn conflict_paths(&self, merge: &str) -> PathBuf {
        self.work.with_file_name(format!("conflict-{merge}.json"))
    }

    /// Another merge after an interruption may give a different tree or even be clean.
    /// Read both the tree and the conflicting paths of the merge the implementer found.
    fn conflict<'a>(
        &'a self,
        earlier: &'a str,
        recorded: Option<&BTreeSet<String>>,
    ) -> Result<Conflict<'a>, Failure> {
        let kept = self.own(&format!("conflict-{}", self.base));
        let merge = self.clone.run(&["rev-parse", "--verify", &kept]).map_err(|e| {
            format!("cannot read the conflict reference {kept}: {e}. Restore it from backup and resume")
        })?;
        let file = self.conflict_paths(&merge);
        let merged = match fs::read(&file) {
            Ok(paths) => (self.clone.tree(&merge)?, serde_json::from_slice(&paths)?),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                self.recover_conflict(earlier, &merge, recorded).map_err(|e| {
                    format!("missing conflict paths file {}: {e}. Restore the original Git version and merge settings or recover the run from backup, then resume", file.display())
                })?
            }
            Err(e) => return Err(e.into()),
        };
        Conflict::of(&self.clone, merged, earlier, &self.base)
    }

    /// Older runs kept only the tree. Even a clean merge can reproduce it, so also
    /// check the paths against the BaseConflict request for these two commits.
    fn recover_conflict(
        &self,
        earlier: &str,
        merge: &str,
        recorded: Option<&BTreeSet<String>>,
    ) -> Result<(String, Option<BTreeSet<String>>), Failure> {
        let recorded = recorded.ok_or_else(|| {
            format!(
                "no BaseConflict for candidate {earlier} and base {}",
                self.base
            )
        })?;
        let kept = self
            .clone
            .tree(merge)
            .map_err(|e| format!("cannot read the kept conflict tree: {e}"))?;
        let merged = self
            .merge(earlier)
            .map_err(|e| format!("cannot repeat the merge: {e}"))?;
        if merged.0 != kept {
            return Err("the new merge tree differs from the kept conflict tree".into());
        }
        if merged.1.as_ref() != Some(recorded) {
            return Err("the conflicting paths differ from those recorded in BaseConflict".into());
        }
        Ok(merged)
    }

    /// What became of both sides in a commit that resolves such a conflict.
    pub fn resolution(
        &self,
        earlier: &str,
        commit: &str,
        recorded: Option<&BTreeSet<String>>,
    ) -> Result<Resolution, Failure> {
        self.conflict(earlier, recorded)?.resolution(commit)
    }

    /// What a commit changes, compared with the base. The inner error says why it is no candidate.
    pub fn describe(
        &self,
        commit: String,
        snapshot: &Snapshot,
        config: &Config,
    ) -> Result<Result<Candidate, String>, Failure> {
        let changes = self.clone.changes(&self.base, &commit)?;
        if changes.is_empty() {
            return Ok(Err(
                "the candidate changes nothing compared with the base".into()
            ));
        }
        Ok(Ok(Candidate {
            inventory: inventory(&self.clone, config, &changes)?,
            path_reasons: path_reasons(snapshot, config, &changes)?,
            commit,
        }))
    }
}

/// The files of a workspace, in an index that nobody else uses.
struct Found {
    directory: TempDir,
    git: Git,
}

/// How many ignored files and directories are named.
const IGNORED: usize = 100;

impl Found {
    /// Adds those of these files that are there but ignored by Git. Somebody has staged or listed them, so they matter.
    /// Returns which ones that were.
    fn include(
        &self,
        paths: impl IntoIterator<Item = String>,
    ) -> Result<BTreeSet<String>, Failure> {
        let known = self.paths()?;
        let mut paths: BTreeSet<_> = paths.into_iter().collect();
        paths.retain(|path| !known.contains(path) && is_file(self.git.directory(), path));
        if !paths.is_empty() {
            let list: String = paths.iter().map(|path| format!("{path}\0")).collect();
            let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
            self.git
                .feed(&[&["add", "--force"], &from[..]].concat(), &list)?;
        }
        Ok(paths)
    }

    fn paths(&self) -> Result<BTreeSet<String>, Failure> {
        paths(&self.git)
    }

    /// The tree. Fails if a part of the files belongs to another repository, of which Git would only note a commit or
    /// nothing at all.
    fn tree(&self) -> Result<String, Failure> {
        let tree = self.git.run(&["write-tree"])?;
        let entries = self
            .git
            .run(&["ls-tree", "-r", "-t", "-z", "--full-tree", &tree])?;
        for entry in entries.split_terminator('\0') {
            let (head, path) = entry.split_once('\t').ok_or("unexpected git ls-tree")?;
            let inner = || self.git.directory().join(path).join(".git");
            if head.starts_with("160000")
                || head.starts_with("040000") && inner().symlink_metadata().is_ok()
            {
                return Err(format!("another repository in it is not supported: {path}").into());
            }
        }
        Ok(tree)
    }

    /// What Git ignores and is not in the tree, with one entry for a whole directory, and how many entries there are beyond
    /// those.
    fn ignored(&self) -> Result<(BTreeSet<String>, u32), Failure> {
        let list = ["ls-files", "-z", "--others", "--ignored"];
        let list = self
            .git
            .run(&[&list[..], &["--exclude-standard", "--directory"]].concat())?;
        let all: Vec<_> = list.split_terminator('\0').collect();
        let named = all.iter().take(IGNORED).map(|path| path.to_string());
        Ok((named.collect(), all.len().saturating_sub(IGNORED) as u32))
    }
}

/// What the index of a repository names.
fn paths(git: &Git) -> Result<BTreeSet<String>, Failure> {
    let paths = git.run(&["ls-files", "-z"])?;
    Ok(paths.split_terminator('\0').map(String::from).collect())
}

/// Whether a path names a file, and not something outside, behind a link, or of Git itself.
fn is_file(place: &Path, path: &str) -> bool {
    let mut place = place.to_path_buf();
    let mut parts = Path::new(path).components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return false;
        };
        place.push(name);
        let Ok(kind) = place.symlink_metadata().map(|found| found.file_type()) else {
            return false;
        };
        let right = match parts.peek() {
            Some(_) => kind.is_dir(),
            None => kind.is_file() || kind.is_symlink(),
        };
        if !right || name.eq_ignore_ascii_case(".git") {
            return false;
        }
    }
    true
}

/// What Git keeps about a workspace, copied into a repository of the engine that uses the same objects. An agent may have
/// configured anything in its own.
struct Metadata {
    directory: TempDir,
    git: Git,
}

impl Metadata {
    fn of(workspace: &Workspace, place: &Path) -> Result<Self, Failure> {
        let own = own_directory(place)?;
        if own.join("reftable").exists() {
            return Err(format!("{} has references in an unknown format", own.display()).into());
        }
        let directory = tempfile::tempdir()?;
        let git = workspace.clone.engine(directory.path());
        create(&git, directory.path(), workspace.object_format(), true)?;
        for entry in fs::read_dir(&own)? {
            let entry = entry?;
            let name = entry.file_name();
            // A split index has another file.
            let index = name.to_string_lossy().starts_with("sharedindex.");
            if index
                || ["HEAD", "packed-refs", "refs", "logs", "index", "worktrees"]
                    .map(Some)
                    .contains(&name.to_str())
            {
                copy(&entry.path(), &directory.path().join(name))?;
            }
        }
        let repositories = [&own, workspace.clone.directory()];
        let mut alternates = String::new();
        for repository in repositories {
            let objects = fs::canonicalize(repository.join("objects"))?;
            let objects = objects.to_str().ok_or("the state directory is not UTF-8")?;
            alternates += &format!("{objects}\n");
        }
        fs::write(directory.path().join("objects/info/alternates"), alternates)?;
        Ok(Metadata { directory, git })
    }

    /// The commit that is checked out, if there is one yet.
    fn head(&self) -> Result<Option<String>, Failure> {
        self.git.commit("HEAD")
    }

    /// Copies an object with everything that it needs into the clone.
    fn fetch(&self, clone: &Git, object: &str, reference: &str) -> Result<(), Failure> {
        clone.fetch(self.directory.path(), object, reference)
    }

    /// Whatever a reference or a log names, with its kind: first where `HEAD` was, the latest first, so that few of the rest
    /// need a reference of their own. Git itself shows only what it can read, and says nothing about the rest.
    fn objects(&self) -> Result<Vec<(String, String)>, Failure> {
        let mut found: Vec<_> = self.head()?.into_iter().collect();
        let place = self.directory.path();
        let mut logs = files_in(&place.join("logs"))?;
        let mut references = files_in(&place.join("refs"))?;
        logs.sort_by_key(|log| *log != place.join("logs/HEAD"));
        // An agent can have made more worktrees for itself.
        for worktree in directories(&place.join("worktrees"))? {
            references.extend(files_in(&worktree.join("refs"))?);
            references.push(worktree.join("HEAD"));
            logs.extend(files_in(&worktree.join("logs"))?);
        }
        for log in &logs {
            found.extend(logged(log)?);
        }
        for file in references {
            let content = fs::read_to_string(&file)?;
            let content = content.trim_end();
            if !content.starts_with("ref: ") {
                found.push(identifier(content, &file)?);
            }
        }
        let packed = place.join("packed-refs");
        if packed.exists() {
            let content = fs::read_to_string(&packed)?;
            let lines = content.lines().filter(|line| !line.starts_with(['#', '^']));
            for line in lines {
                found.push(identifier(line.split(' ').next().unwrap_or(line), &packed)?);
            }
        }
        let mut seen = BTreeSet::new();
        found.retain(|object| seen.insert(object.clone()));
        let kind = |object: String| Ok((self.git.run(&["cat-file", "-t", &object])?, object));
        let found: Result<Vec<_>, Failure> = found.into_iter().map(kind).collect();
        Ok(found?
            .into_iter()
            .map(|(kind, object)| (object, kind))
            .collect())
    }

    /// The paths that the index names, whether they are ignored or not.
    fn paths(&self) -> Result<BTreeSet<String>, Failure> {
        paths(&self.git)
    }

    /// What is staged, as commits with this parent. With conflicts that are not resolved there are up to three, one for each
    /// side.
    fn staged(&self, parent: &str) -> Result<Vec<(&'static str, String)>, Failure> {
        let index = self.directory.path().join("index");
        if !index.try_exists()? {
            return Ok(Vec::new());
        }
        let entries = self.git.run(&["ls-files", "--stage", "-z"])?;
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
        let commit = |git: &Git| {
            let tree = git.run(&["write-tree"])?;
            let message = "Staged in the workspace";
            git.run(&["commit-tree", &tree, "-p", parent, "-m", message])
        };
        if resolved.is_empty() {
            return Ok(vec![("", commit(&self.git)?)]);
        }
        let update = ["update-index", "-z", "--index-info"];
        self.git.feed(&update, &resolved)?;
        let mut commits = Vec::new();
        for (name, side) in ["-base", "-ours", "-theirs"].into_iter().zip(sides) {
            if !side.is_empty() {
                let copy = self.directory.path().join(name);
                fs::copy(&index, &copy)?;
                let scratch = self.git.with_index(copy);
                scratch.feed(&update, &side)?;
                commits.push((name, commit(&scratch)?));
            }
        }
        Ok(commits)
    }
}

/// Where Git keeps what belongs to a workspace. If that is not in the workspace itself, it may be somebody else's.
fn own_directory(place: &Path) -> Result<PathBuf, Failure> {
    let own = place.join(".git");
    match own.symlink_metadata() {
        Ok(found) if found.is_dir() => Ok(own),
        _ => Err(format!("{} is no repository of its own any more", place.display()).into()),
    }
}

/// Removes the locks of a command of Git that was killed with an earlier implementer. Nobody else uses this workspace, and
/// nothing of an earlier implementer runs any more.
fn unlock(place: &Path, recovered: &mut Vec<String>) -> Result<(), Failure> {
    let own = own_directory(place)?;
    let mut files = files_in(&own.join("refs"))?;
    for entry in fs::read_dir(&own)? {
        files.push(entry?.path());
    }
    for lock in files {
        if lock.extension().is_some_and(|kind| kind == "lock") && lock.is_file() {
            fs::remove_file(&lock)?;
            let name = lock.strip_prefix(place).unwrap_or(&lock).display();
            recovered.push(format!(
                "removed {name}, which an earlier implementer left in the workspace"
            ));
        }
    }
    Ok(())
}

/// Copies a file or a directory. Locks of Git are left out, and nothing else than files can be there.
fn copy(from: &Path, to: &Path) -> Result<(), Failure> {
    let kind = from.symlink_metadata()?.file_type();
    if from.extension().is_some_and(|kind| kind == "lock") {
        return Ok(());
    }
    if kind.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else if kind.is_file() {
        fs::copy(from, to).map_err(|e| format!("{}: {e}", from.display()))?;
    } else {
        return Err(format!("{} is not a file", from.display()).into());
    }
    Ok(())
}

/// All files below a directory, if there is one.
fn files_in(directory: &Path) -> Result<Vec<PathBuf>, Failure> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(directory) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(files),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        match entry.file_type()?.is_dir() {
            true => files.extend(files_in(&entry.path())?),
            false => files.push(entry.path()),
        }
    }
    Ok(files)
}

fn directories(directory: &Path) -> Result<Vec<PathBuf>, Failure> {
    match fs::read_dir(directory) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?.map(|entry| Ok(entry?.path())).collect(),
    }
}

/// Removes a file or a directory, if it is there.
fn remove(path: &Path) -> Result<(), Failure> {
    let removed = match path.symlink_metadata() {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    };
    removed.map_err(|e| format!("{}: {e}", path.display()).into())
}

/// The commits that a log of Git names, the latest first.
fn logged(log: &Path) -> Result<Vec<String>, Failure> {
    let content = fs::read(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let mut commits = Vec::new();
    for line in String::from_utf8_lossy(&content).lines() {
        let mut fields = line.splitn(3, ' ');
        for commit in [fields.next(), fields.next()] {
            let commit = identifier(commit.unwrap_or_default(), log)?;
            // Zeros stand for no commit.
            if commit.bytes().any(|byte| byte != b'0') {
                commits.push(commit);
            }
        }
    }
    commits.reverse();
    Ok(commits)
}

fn identifier(text: &str, file: &Path) -> Result<String, Failure> {
    let hexadecimal = text.bytes().all(|byte| byte.is_ascii_hexdigit());
    match matches!(text.len(), 40 | 64) && hexadecimal {
        true => Ok(text.into()),
        false => Err(format!("{}: a line is damaged", file.display()).into()),
    }
}

/// Creates a repository of the engine beside the others, unless another run is faster.
fn create_bare(user: &Git, place: &Path) -> Result<(), Failure> {
    let parent = place.parent().ok_or("no directory")?;
    fs::create_dir_all(parent)?;
    // It gets its name when it is complete.
    let new = tempfile::tempdir_in(parent)?;
    let format = user.run(&["rev-parse", "--show-object-format"])?;
    create(&user.engine(new.path()), new.path(), &format, true)?;
    match fs::rename(new.path(), place) {
        Err(_) if place.exists() => Ok(()),
        renamed => Ok(renamed?),
    }
}

/// An empty receiver ensures that Git checks even unchanged subtrees and blobs.
/// Keep the directory alive until all comparisons against the verified objects finish.
pub(crate) fn checked(
    from: &Path,
    commit: &str,
    tree: Option<&str>,
) -> Result<(TempDir, Git), Failure> {
    let format = match commit.len() {
        40 => "sha1",
        64 => "sha256",
        _ => return Err("invalid commit ID".into()),
    };
    let mut objects = vec![(commit, "refs/check/base")];
    if let Some(tree) = tree {
        objects.push((tree, "refs/check/tree"));
    }
    for (id, _) in &objects {
        if id.len() != commit.len()
            || !id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err("invalid object ID".into());
        }
    }
    let dir = tempfile::tempdir()
        .map_err(|error| format!("cannot create temporary directory: {}", error.kind()))?;
    let git = Git::at(from).engine(dir.path());
    create(&git, dir.path(), format, true).map_err(
        |_| "cannot initialize temporary Git repository, check permissions and disk space",
    )?;
    git.fetch_checked(from, &objects).map_err(|error| {
        // Pack processes can report errors in different orders. Use the C-locale
        // diagnostics only to explain a refusal, never to decide acceptance.
        let message = error.to_string();
        if message.contains("No space left on device") || message.contains("Permission denied") {
            "cannot fetch Git objects, check permissions and disk space"
        } else if [
            "not our ref",
            "unable to read ",
            "bad tree object",
            "bad object",
            "fsck error",
            "error in tree",
            "is corrupt",
            "missing blob",
            "missing tree",
        ]
        .iter()
        .any(|reason| message.contains(reason))
        {
            "invalid or missing Git objects, check the source repository with git fsck"
        } else {
            "cannot fetch Git objects for verification, check repository access and disk space"
        }
    })?;
    if git.run(&["cat-file", "-t", commit])? != "commit" {
        return Err("expected a commit".into());
    }
    if let Some(tree) = tree {
        if git.run(&["cat-file", "-t", tree])? != "tree" {
            return Err("expected a tree".into());
        }
        check_supported(&git, tree)?;
    }
    check_supported(&git, commit)?;
    Ok((dir, git))
}

/// Creates a repository, whose own part is in `directory`, with settings that make its commits independent of the user's.
fn create(git: &Git, directory: &Path, format: &str, bare: bool) -> Result<(), Failure> {
    fs::create_dir_all(git.directory())?;
    let format = format!("--object-format={format}");
    let mut init = vec!["init", "--quiet", "--template=", &format];
    init.extend(bare.then_some("--bare"));
    git.run(&init)?;
    fs::create_dir_all(directory.join("objects/info"))?;
    let config = directory.join("config");
    let mut settings = fs::read_to_string(&config)?;
    for who in ["user", "author", "committer"] {
        // The last two would win over the first if the user has set them for all repositories.
        settings += &format!("[{who}]\n\tname = {NAME}\n\temail = {EMAIL}\n");
    }
    // Commits that no branch has any more are only found in the logs. Nothing is put together or thrown away by itself.
    settings += "[commit]\n\tgpgSign = false\n[tag]\n\tgpgSign = false\n\
                 [core]\n\thooksPath = /dev/null\n\tlogAllRefUpdates = true\n\
                 [gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n";
    fs::write(config, settings)?;
    Ok(())
}

fn differences(git: &Git, tree: &str, found: &str) -> Result<Option<String>, Failure> {
    // The same tree has the same name.
    let changes = match tree == found {
        true => Vec::new(),
        false => git.changes(tree, found)?,
    };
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
    use std::os::unix::fs::PermissionsExt;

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
    fn checked_reads_the_whole_tree_and_refuses_noncanonical_entries() {
        let directory = tempfile::tempdir().unwrap();
        let git = project(directory.path());
        let base = commit(&git, "Base");
        let from = git.directory();
        let blob = git.run(&["rev-parse", "HEAD:test.sh"]).unwrap();
        let tree = git.tree(&base).unwrap();
        checked(from, &base, Some(&tree)).unwrap();
        let raw = |entries: &[(&str, &str)]| {
            let mut bytes = Vec::new();
            for (entry, id) in entries {
                bytes.extend(entry.as_bytes());
                bytes.push(0);
                for i in (0..id.len()).step_by(2) {
                    bytes.push(u8::from_str_radix(&id[i..i + 2], 16).unwrap());
                }
            }
            fs::write(from.join("raw"), bytes).unwrap();
            git.run(&["hash-object", "--literally", "-t", "tree", "-w", "raw"])
                .unwrap()
        };
        let missing = "1".repeat(blob.len());
        let nested = raw(&[("100644 file", &missing)]);
        for bad in [
            raw(&[("40000 nested", &nested)]),
            raw(&[("40000 absent", &missing)]),
            raw(&[("100644 same", &blob), ("100644 same", &blob)]),
            raw(&[("100644 z", &blob), ("100644 a", &blob)]),
            raw(&[("100664 bad", &blob)]),
            raw(&[("0100644 padded", &blob)]),
            raw(&[("100644 .git", &blob)]),
            raw(&[("100644 wrong", &tree)]),
            raw(&[("40000 wrong", &blob)]),
        ] {
            assert!(checked(from, &base, Some(&bad)).is_err(), "{bad}");
        }
        let blob_file = from.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        fs::remove_file(&blob_file).unwrap();
        fs::write(blob_file, b"damaged").unwrap();
        assert!(checked(from, &base, None).is_err());
    }

    /// A run on the latest commit of the project, prepared for its implementer.
    struct Place {
        directory: TempDir,
        user: Git,
        base: String,
    }

    impl Place {
        fn new(prepare: impl Fn(&Git)) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let user = project(directory.path());
            prepare(&user);
            let base = commit(&user, "Base");
            let place = Place {
                directory,
                user,
                base,
            };
            let workspace = place.workspace();
            workspace.prepare(&place.user).unwrap();
            let base = &workspace.base;
            workspace
                .repair_work(base, "0-work", &mut Vec::new())
                .unwrap();
            place
        }

        /// On another base.
        fn at(&self, base: &str) -> Workspace {
            let path = |name: &str| self.directory.path().join(name);
            Workspace::of(&self.user, &path("clone.git"), &path("run"), "run", base)
        }

        fn workspace(&self) -> Workspace {
            self.at(&self.base)
        }

        /// The workspace as an agent sees it.
        fn work(&self) -> Git {
            Git::at(self.workspace().work)
        }

        fn write(&self, name: &str, content: &str) {
            write(&self.work(), name, content);
        }

        fn candidate(
            &self,
            workspace: &Workspace,
            last: Option<&str>,
            files: Option<&[&str]>,
        ) -> Result<(Candidate, Files), String> {
            let found = definition(&self.user, None).unwrap();
            let files: Option<Vec<_>> =
                files.map(|files| files.iter().map(|file| file.to_string()).collect());
            let claim = Claim {
                attempt: 1,
                summary: "Done.",
                files: files.as_deref(),
            };
            let candidate = workspace.candidate(last, None, claim, &found.snapshot, &found.config);
            candidate.unwrap_or_else(|e| Err(e.to_string()))
        }

        /// The candidate that everything in `work` makes.
        fn made(&self) -> String {
            let made = self.candidate(&self.workspace(), None, None);
            made.unwrap().0.commit
        }

        fn show(&self, commit: &str, file: &str) -> String {
            let clone = self.workspace().clone;
            clone.run(&["show", &format!("{commit}:{file}")]).unwrap()
        }
    }

    #[test]
    fn candidate_is_what_is_in_the_files_whatever_the_implementer_does_with_git() {
        let place = Place::new(|user| {
            commit(user, "Older");
            write(user, ".gitignore", "build/\n*.log\n");
        });
        let (workspace, work) = (place.workspace(), place.work());
        let clone = &workspace.clone;
        let refused = || place.candidate(&workspace, None, None).unwrap_err();
        assert!(refused().contains("changes nothing compared with the base"));
        // It is not committed, and nobody has to do it.
        place.write("new.txt", "1");
        place.write("build/out", "x");
        let first = place.made();
        assert_eq!(place.show(&first, "new.txt"), "1");
        let parents = |commit: &str| clone.run(&["rev-parse", &format!("{commit}^@")]).unwrap();
        assert_eq!(parents(&first), place.base);
        // Whoever asks again gets the same commit, whatever the time is.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(place.made(), first);
        let log = ["log", "-1", "--format=%an <%ae>, %cn <%ce>%n%B", &first];
        let ours = "Processfile <processfile@localhost>";
        let expected = format!("{ours}, {ours}\nDone.\n\nProcessfile run run\n");
        assert_eq!(clone.run(&log).unwrap(), expected);
        // The index can hide a change, and excludes and attributes of the workspace count for nobody else.
        work.run(&["update-index", "--assume-unchanged", "test.sh"])
            .unwrap();
        place.write("test.sh", "false");
        place.write(".git/info/exclude", "new.txt\nmore.txt\n");
        place.write(".git/info/attributes", "* filter=upper ident\n");
        for (name, value) in [
            ("filter.upper.clean", "tr a-z A-Z"),
            ("filter.upper.required", "true"),
            ("core.excludesFile", ".git/info/exclude"),
            ("core.fsmonitor", "echo x >> ran"),
        ] {
            work.run(&["config", name, value]).unwrap();
        }
        place.write("more.txt", "more $Id$");
        let second = place.made();
        assert_eq!(place.show(&second, "test.sh"), "false");
        assert_eq!(place.show(&second, "more.txt"), "more $Id$");
        assert!(!workspace.work.join("ran").exists());
        // Its own commits, on whatever branch and base, change nothing. They are kept.
        work.run(&["checkout", "--quiet", "--orphan", "other"])
            .unwrap();
        let own = commit(&work, "Elsewhere");
        assert_eq!(place.made(), second);
        assert_eq!(workspace.kept(1).unwrap()["1-commits"], own);
        assert_eq!(parents(&second), place.base);
        // Not even without anything that Git keeps, except that nobody could go on there.
        let around = Git::at(place.directory.path());
        around.run(&["init", "--quiet"]).unwrap();
        let lock = place.directory.path().join(".git/index.lock");
        fs::write(&lock, "").unwrap();
        fs::rename(workspace.work.join(".git"), workspace.work.join("git")).unwrap();
        let repaired = workspace.repair_work(&place.base, "4-work", &mut Vec::new());
        for error in [
            refused(),
            repaired.unwrap_err().to_string(),
            workspace.clean_up().unwrap_err().to_string(),
        ] {
            assert!(error.contains("no repository of its own"), "{error}");
        }
        assert!(lock.exists() && workspace.work.join("new.txt").exists());
        // None of this is seen in the user's repository.
        let base = Some(place.base.clone());
        assert_eq!(place.user.commit("refs/heads/main").unwrap(), base);
        assert!(place.user.run(&["cat-file", "-e", &second]).is_err());
    }

    #[test]
    fn files_are_compared_with_what_the_implementer_says() {
        let place = Place::new(|user| {
            write(user, ".gitignore", "build/\n*.log\n");
            write(user, "old.txt", "1");
            write(user, "kept.log", "1");
            user.run(&["add", "--force", "kept.log"]).unwrap();
        });
        let workspace = place.workspace();
        for (name, content) in [
            ("new.txt", "1"),
            ("dir/other.txt", "1"),
            ("kept.log", "2"),
            ("build/a/out", "1"),
            ("build/b", "1"),
            ("left.log", "1"),
            ("wanted.log", "1"),
            ("staged.log", "1"),
        ] {
            place.write(name, content);
        }
        fs::remove_file(workspace.work.join("old.txt")).unwrap();
        place.work().run(&["add", "--force", "staged.log"]).unwrap();
        let inside = workspace.work.join("new.txt");
        let listed = [
            inside.to_str().unwrap(),
            "./old.txt",
            "wanted.log",
            "greet.sh",
            "../outside",
            ".git/config",
            "build",
        ];
        let (candidate, files) = place.candidate(&workspace, None, Some(&listed)).unwrap();
        let set = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|name| name.to_string()).collect()
        };
        assert_eq!(
            files.unexpected,
            set(&["dir/other.txt", "kept.log", "staged.log"])
        );
        let unchanged = set(&["../outside", ".git/config", "build", "greet.sh"]);
        assert_eq!(files.unchanged, unchanged);
        assert_eq!(files.included, set(&["staged.log", "wanted.log"]));
        assert_eq!(
            (files.ignored, files.omitted),
            (set(&["build/", "left.log"]), 0)
        );
        let clone = &workspace.clone;
        let changes = clone.changes(&place.base, &candidate.commit).unwrap();
        let changes: Vec<_> = changes.iter().map(|change| change.path.as_str()).collect();
        let expected = [
            "dir/other.txt",
            "kept.log",
            "new.txt",
            "old.txt",
            "staged.log",
            "wanted.log",
        ];
        assert_eq!(changes, expected);
        // Whoever goes on from there does not have to list again what is in the candidate although Git ignores it.
        let last = candidate.commit;
        workspace
            .repair_work(&last, "2-work", &mut Vec::new())
            .unwrap();
        assert!(workspace.kept(2).unwrap().is_empty());
        place.work().run(&["reset", "--quiet"]).unwrap();
        place.write("new.txt", "2");
        let (candidate, files) = place.candidate(&workspace, Some(&last), None).unwrap();
        assert_eq!((files.listed, files.unexpected), (None, BTreeSet::new()));
        assert_eq!(place.show(&candidate.commit, "wanted.log"), "1");
        let changes = clone.changes(&last, &candidate.commit).unwrap();
        assert_eq!(changes.len(), 1, "{changes:?}");
        // Too many are counted.
        for n in 0..IGNORED + 5 {
            place.write(&format!("{n}.log"), "");
        }
        let (_, files) = place.candidate(&workspace, Some(&last), None).unwrap();
        assert_eq!((files.ignored.len(), files.omitted), (IGNORED, 7));
    }

    #[test]
    fn what_git_would_not_take_as_files_makes_no_candidate() {
        let inner = |place: &Place, name: &str, with_commit: bool| {
            place.write(&format!("{name}/file"), "1");
            let git = Git::at(place.workspace().work.join(name));
            git.run(&["init", "--quiet"]).unwrap();
            if with_commit {
                commit(&git, "Inner");
            }
        };
        let attributes = |place: &Place, content: &str| place.write("dir/.gitattributes", content);
        type Case<'a> = (&'a (dyn Fn(&Place) + Sync), &'a str);
        let cases: [Case; 8] = [
            (&|place| inner(place, "inner", true), "another repository"),
            (
                &|place| inner(place, "a/b/inner", true),
                "another repository",
            ),
            (&|place| inner(place, "inner", false), "inner"),
            // In a directory that belongs to the project already.
            (&|place| inner(place, "old", false), "another repository"),
            (
                &|place| attributes(place, "*.bin filter=lfs -text"),
                "names `lfs`",
            ),
            (
                &|place| attributes(place, "[attr]big filter=own"),
                "names `own`",
            ),
            (&|place| attributes(place, "# filter=lfs\n* -filter"), ""),
            // Whatever a build makes.
            (&|place| inner(place, "build/inner", true), ""),
        ];
        each(cases, |(prepare, expected)| {
            let place = Place::new(|user| {
                write(user, ".gitignore", "build/\n");
                write(user, "old/file", "0");
            });
            place.write("new.txt", "1");
            prepare(&place);
            let workspace = place.workspace();
            let made = place.candidate(&workspace, None, None);
            if expected.is_empty() {
                made.unwrap();
                return;
            }
            let reason = made.unwrap_err();
            assert!(reason.contains(expected), "{expected}: {reason}");
            if expected != "names `lfs`" && expected != "names `own`" {
                // Nor would it be complete if it was kept, so it stays where it is.
                workspace.clean_up().unwrap_err();
                assert!(workspace.work.join("new.txt").exists());
            }
        });
        // The same is true of the target.
        let directory = tempfile::tempdir().unwrap();
        let user = project(directory.path());
        write(
            &user,
            ".gitattributes",
            "*.png filter=lfs diff=lfs merge=lfs -text\n",
        );
        let base = commit(&user, "Filter");
        let reason = check_supported(&user, &base).unwrap_err().to_string();
        assert!(reason.contains("filters of Git, such as LFS"), "{reason}");
    }

    fn each<T: Send>(cases: impl IntoIterator<Item = T>, test: impl Fn(T) + Sync) {
        std::thread::scope(|scope| {
            for case in cases {
                scope.spawn(|| test(case));
            }
        });
    }

    #[test]
    fn author_of_a_commit_is_named_on_the_candidate() {
        let place = Place::new(|_| {});
        let (workspace, work) = (place.workspace(), place.work());
        let by = |name: &str, file: &str| {
            place.write(file, name);
            work.run(&["add", "--all"]).unwrap();
            let author = format!("--author={name} <{name}@localhost>");
            work.run(&["commit", "--quiet", &author, "-m", file])
                .unwrap();
        };
        let authors = |commit: &str| {
            let format = "--format=%an|%(trailers:key=Co-authored-by,valueonly,separator=%x2C)";
            workspace.clone.run(&["log", "-1", format, commit]).unwrap()
        };
        let next = |last: &str| {
            let made = place.candidate(&workspace, Some(last), None).unwrap();
            let commit = made.0.commit;
            workspace
                .repair_work(&commit, "9-work", &mut Vec::new())
                .unwrap();
            commit
        };
        by("Ada", "a.txt");
        by("processfile", "b.txt");
        let first = next(&place.base);
        assert_eq!(authors(&first), "Ada|");
        // Only who has contributed since then.
        by("Ben", "c.txt");
        by("Cleo", "d.txt");
        let second = next(&first);
        let both = "Processfile|Ben <Ben@localhost>,Cleo <Cleo@localhost>";
        assert_eq!(authors(&second), both);
        place.write("e.txt", "e");
        assert_eq!(authors(&next(&second)), "Processfile|");
    }

    #[test]
    fn workspace_has_the_whole_history_of_the_target_and_nothing_of_another_run() {
        let directory = tempfile::tempdir().unwrap();
        let user = project(directory.path());
        // Three packs and loose objects, and a branch that is not the target.
        for n in 1..=3 {
            write(&user, &format!("{n}.txt"), &n.to_string());
            commit(&user, &n.to_string());
            user.run(&["repack", "--quiet", "-d"]).unwrap();
        }
        user.run(&["checkout", "--quiet", "-b", "secret"]).unwrap();
        write(&user, "secret.txt", "secret");
        let secret = commit(&user, "Secret");
        user.run(&["checkout", "--quiet", "main"]).unwrap();
        write(&user, "4.txt", "4");
        let first = commit(&user, "4");
        let path = |name: &str| directory.path().join(name);
        let clone = path("clone.git");
        let run = |name: &str, base: &str| {
            let workspace = Workspace::of(&user, &clone, &path(name), name, base);
            workspace.prepare(&user).unwrap();
            workspace
                .repair_work(base, "1-work", &mut Vec::new())
                .unwrap();
            workspace
        };
        let found = definition(&user, None).unwrap();
        let candidate = |workspace: &Workspace, base: &str| {
            let claim = Claim {
                attempt: 1,
                summary: "Done.",
                files: None,
            };
            let made = workspace.candidate(Some(base), None, claim, &found.snapshot, &found.config);
            made.unwrap().unwrap().0.commit
        };
        let one = run("one", &first);
        write(&Git::at(&one.work), "one.txt", "of one");
        let of_one = candidate(&one, &first);
        // The target goes on, in a pack of its own.
        write(&user, "5.txt", "5");
        let second = commit(&user, "5");
        let two = run("two", &second);
        write(&Git::at(&two.work), "two.txt", "of two");
        let of_two = candidate(&two, &second);
        two.show(&of_two).unwrap();
        let objects = |git: &Git| {
            let format = "--batch-check=%(objectname)";
            let all = git
                .run(&["cat-file", "--batch-all-objects", format])
                .unwrap();
            all.lines().map(String::from).collect::<BTreeSet<_>>()
        };
        let history = |commit: &str| {
            let list = ["rev-list", "--objects", "--no-object-names", commit];
            let list = two.clone.run(&list).unwrap();
            list.lines().map(String::from).collect::<BTreeSet<_>>()
        };
        // Exactly the history, and in `check` the candidate as well.
        assert_eq!(objects(&Git::at(&one.work)), history(&first));
        assert_eq!(objects(&Git::at(&two.work)), history(&second));
        assert_eq!(objects(&Git::at(&two.check)), history(&of_two));
        // Five commits with a tree each, one more tree, and nine files.
        assert_eq!(history(&second).len(), 20);
        for (git, unknown) in [(&two.work, &of_one), (&two.check, &secret)] {
            let git = Git::at(git);
            assert!(!git.ask(&["cat-file", "-e", unknown]).unwrap());
            git.run(&["fsck", "--strict", "--no-dangling"]).unwrap();
            assert_eq!(git.run(&["remote"]).unwrap(), "");
            assert!(
                !git.directory()
                    .join(".git/objects/info/alternates")
                    .exists()
            );
        }
        // Damage in a workspace reaches nobody else.
        for pack in files_in(&two.work.join(".git/objects/pack")).unwrap() {
            fs::set_permissions(&pack, fs::Permissions::from_mode(0o600)).unwrap();
            fs::write(pack, "broken").unwrap();
        }
        two.clone
            .run(&["fsck", "--strict", "--no-dangling"])
            .unwrap();
        two.show(&of_two).unwrap();
    }

    #[test]
    fn hooks_and_filters_of_nobody_run_in_the_repositories_of_the_engine() {
        let place = Place::new(|_| {});
        let workspace = place.workspace();
        let ran = place.directory.path().join("ran");
        let command = format!("echo x >> '{}'", ran.display());
        let events = [
            "reference-transaction",
            "post-checkout",
            "post-index-change",
            "pre-commit",
        ];
        let configure = |git: &Git| {
            for (n, event) in events.iter().enumerate() {
                let name = format!("hook.a=b {n}");
                git.run(&["config", &format!("{name}.command"), &command])
                    .unwrap();
                git.run(&["config", &format!("{name}.event"), event])
                    .unwrap();
            }
            let filter = format!("{command}; cat");
            for side in ["clean", "smudge"] {
                git.run(&["config", &format!("filter.own.{side}"), &filter])
                    .unwrap();
            }
        };
        workspace.show(&place.base).unwrap();
        for git in [&place.user, &place.work(), &Git::at(&workspace.check)] {
            configure(git);
            let own = git.directory().join(".git/info");
            fs::create_dir_all(&own).unwrap();
            fs::write(own.join("attributes"), "* filter=own\n").unwrap();
        }
        place.write("new.txt", "new");
        let candidate = place.made();
        let tree = workspace.clone.tree(&place.base).unwrap();
        workspace.fill(&tree, &tree).unwrap();
        assert!(
            workspace
                .disturbed(&place.base, &tree, "1-x")
                .unwrap()
                .is_none()
        );
        workspace.show(&candidate).unwrap();
        // The user's own hooks do not run for the engine either.
        let user = &place.user;
        user.fetch(
            workspace.clone.directory(),
            &candidate,
            "refs/processfile/run/new",
        )
        .unwrap();
        user.feed(
            &["update-ref", "--stdin"],
            "delete refs/processfile/run/new\n",
        )
        .unwrap();
        drop(user.hold_head(&place.base).unwrap());
        workspace.clean_up().unwrap();
        assert!(!ran.exists());
        // But they would, if this Git knows them.
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(user.directory())
            .args(["update-ref", "refs/heads/other", &place.base])
            .status();
        assert!(status.unwrap().success());
        let version = user.run(&["version"]).unwrap();
        let minor = version.split('.').nth(1).unwrap().parse::<u32>().unwrap();
        let knows = !version.contains(" 2.") || minor >= 54;
        assert_eq!(ran.exists(), knows, "{version}");
    }

    #[test]
    fn everything_that_only_the_workspace_has_is_kept() {
        let place = Place::new(|user| write(user, "a.txt", "1"));
        let (workspace, work) = (place.workspace(), place.work());
        let subject = |name: &str| {
            place.write("a.txt", name);
            commit(&work, name)
        };
        // Two stashes, commits that only the log or a tag knows, and one in another worktree.
        for name in ["first", "second"] {
            place.write("a.txt", name);
            place.write(&format!("{name}.txt"), "untracked");
            work.run(&[
                "stash",
                "push",
                "--quiet",
                "--include-untracked",
                "-m",
                name,
            ])
            .unwrap();
        }
        let abandoned = subject("abandoned");
        work.run(&["reset", "--quiet", "--hard", "HEAD~1"]).unwrap();
        work.run(&["commit-tree", "-m", "tagged", "HEAD^{tree}"])
            .and_then(|commit| work.run(&["tag", "--annotate", "-m", "words", "v1", &commit]))
            .unwrap();
        let more = place.directory.path().join("more");
        let more = more.to_str().unwrap();
        work.run(&["worktree", "add", "--quiet", "--detach", more])
            .unwrap();
        let elsewhere = commit(&Git::at(more), "elsewhere");
        let branch = subject("branch");
        work.run(&["pack-refs", "--all"]).unwrap();
        work.run(&["checkout", "--quiet", "--detach", &place.base])
            .unwrap();
        place.write("a.txt", "staged");
        work.run(&["add", "a.txt"]).unwrap();
        place.write("a.txt", "open");
        let kept = workspace.clean_up().unwrap().unwrap();
        assert!(!workspace.work.exists() && !workspace.check.exists());
        assert_eq!(place.show(&kept["final-files"], "a.txt"), "open");
        assert_eq!(place.show(&kept["final-staged"], "a.txt"), "staged");
        let log = ["log", "--all", "--format=%H %s"];
        let log = workspace.clone.run(&log).unwrap();
        for commit in [abandoned, elsewhere, branch] {
            assert!(log.contains(&commit), "{commit} {log}");
        }
        for name in [
            "On processfile/run: first",
            "On processfile/run: second",
            "tagged",
        ] {
            assert!(log.contains(name), "{name} {log}");
        }
        // The third parent of a stash has the files that Git did not know.
        let stash = log.lines().find(|line| line.ends_with(": first")).unwrap();
        let stash = stash.split(' ').next().unwrap();
        assert_eq!(place.show(&format!("{stash}^3"), "first.txt"), "untracked");
        let tags = kept.values().filter(|object| {
            let kind = workspace.clone.run(&["cat-file", "-t", object]);
            kind.unwrap() == "tag"
        });
        assert_eq!(tags.count(), 1);
        workspace.clone.run(&["fsck", "--strict"]).unwrap();
        // There is nothing left to do.
        assert!(workspace.clean_up().unwrap().is_none());
    }

    #[test]
    fn nothing_is_removed_if_something_cannot_be_examined() {
        type Damage = fn(&Path);
        let cases: [Damage; 5] = [
            |own| fs::write(own.join("refs/heads/other"), "no commit").unwrap(),
            |own| fs::write(own.join("packed-refs"), "damaged\n").unwrap(),
            |own| fs::create_dir(own.join("reftable")).unwrap(),
            |own| {
                fs::remove_file(own.join("index")).unwrap();
                std::os::unix::fs::symlink("/dev/null", own.join("index")).unwrap();
            },
            |own| {
                let other = own.with_file_name("other");
                fs::rename(own, &other).unwrap();
                std::os::unix::fs::symlink(other, own).unwrap();
            },
        ];
        each(cases, |damage| {
            let place = Place::new(|_| {});
            let workspace = place.workspace();
            place.write("open.txt", "1");
            damage(&workspace.work.join(".git"));
            workspace.clean_up().unwrap_err();
            // Nor for somebody who begins with something else.
            let next = place.at(&commit(&place.user, "Next"));
            next.prepare(&place.user).unwrap();
            next.repair_work(&next.base, "2-work", &mut Vec::new())
                .unwrap_err();
            assert!(workspace.work.join("open.txt").exists());
        });
    }

    // Git treats some characters of a path in a special way, unless told not to.
    const LIST: &str = ":the list.txt";

    /// Two sides change what is in the base, so that they conflict. Then somebody resolves that in the workspace. Returns
    /// what is wrong with the commit, or what became of both sides.
    fn resolution(
        style: &str,
        base: impl Fn(&Git),
        sides: [&dyn Fn(&Git); 2],
        resolve: impl Fn(&Git),
    ) -> Result<Resolution, String> {
        let place = Place::new(base);
        // The engine asks nobody else for it.
        let clone = place.workspace().clone;
        clone
            .run(&["config", "merge.conflictStyle", style])
            .unwrap();
        let [ours, theirs] = sides;
        ours(&place.work());
        let last = place.made();
        theirs(&place.user);
        let next = place.at(&commit(&place.user, "Theirs"));
        let combined = next.refresh(&place.user, &last, &place.base);
        assert!(matches!(combined, Ok(Ok(Combined::Conflicts(_)))));
        next.repair_work(&last, "2-work", &mut Vec::new()).unwrap();
        assert!(!next.kept(2).unwrap().contains_key("2-work"));
        resolve(&place.work());
        // Something else may have been examined in between.
        next.show(&next.base).unwrap();
        let (candidate, _) = place.candidate(&next, Some(&last), None)?;
        let parents = format!("{}^@", candidate.commit);
        let parents = clone.run(&["rev-parse", &parents]).unwrap();
        assert_eq!(parents, format!("{last}\n{}", next.base));
        next.show(&next.base).unwrap();
        let resolution = next.resolution(&last, &candidate.commit, None).unwrap();
        let sides = [&resolution.candidate, &resolution.base];
        assert_eq!(sides, [&last, &next.base]);
        Ok(resolution)
    }

    /// Both sides change the same line of a file, and `around` is what else their versions contain. `resolve` gets what Git
    /// wrote.
    fn resolved(
        style: &str,
        attributes: &str,
        around: [&str; 2],
        resolve: impl Fn(&str) -> String,
    ) -> Result<Resolution, String> {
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
    fn example_hides_no_conflict_marker_that_is_left() {
        const EXAMPLE: &str = "Example:\n<<<<<<< HEAD\n=======\n>>>>>>> branch\n";
        // Somebody has only taken out the last marker, which is the only one that no example can contain.
        let left = |git: &Git, before: &str, after: &str| {
            let conflict = "<<<<<<< HEAD\nours\n=======\ntheirs\n";
            write(git, "a.rs", &format!("{before}{conflict}{after}"));
        };
        // What the file has in the base and on both sides, and what surrounds the conflict that is left in it.
        let cases = [
            // The example is in another file, whichever side has added it.
            (["1\n", "ours\n", "theirs\n"], ["", ""], "a.rs:1, a.rs:3"),
            // It is in the same file, and its lines are there once more.
            (
                [&*format!("{EXAMPLE}1\n"), "ours\n", "theirs\n"],
                [EXAMPLE, ""],
                "a.rs:5, a.rs:7",
            ),
            (
                ["1\n", &*format!("ours\n{EXAMPLE}"), "theirs\n"],
                ["", EXAMPLE],
                "a.rs:1, a.rs:3",
            ),
        ];
        for ([base, ours, theirs], [before, after], lines) in cases {
            for side in [0, 1] {
                let write = |n: usize, text: &str| {
                    let text = text.to_string();
                    move |git: &Git| {
                        write(git, "a.rs", &text);
                        if n == side {
                            write(git, "docs/merging.md", EXAMPLE);
                        }
                    }
                };
                // What is in the base stays there on both sides.
                let common = base.strip_suffix("1\n").unwrap();
                let sides = [ours, theirs].map(|text| format!("{common}{text}"));
                let sides = [write(0, &sides[0]), write(1, &sides[1])];
                let sides: [&dyn Fn(&Git); 2] = [&sides[0], &sides[1]];
                let resolve = |git: &Git| left(git, before, after);
                let found = resolution("merge", write(2, base), sides, resolve);
                let reason = found.unwrap_err();
                assert!(reason.ends_with(&format!("left at {lines}")), "{reason}");
            }
        }
        // Both sides have an example of their own.
        let [ours, theirs] = ["ours\n", "theirs\n"].map(|text| {
            let text = format!("{text}{EXAMPLE}");
            move |git: &Git| write(git, "a.rs", &text)
        });
        let both = |git: &Git| write(git, "a.rs", &format!("both\n{EXAMPLE}{EXAMPLE}"));
        resolution(
            "merge",
            |git| write(git, "a.rs", "1\n"),
            [&ours, &theirs],
            both,
        )
        .unwrap();
    }

    #[test]
    fn example_stays_one_if_the_implementer_renames_the_file() {
        const EXAMPLE: &str = "Example:\n<<<<<<< HEAD\n=======\n>>>>>>> branch\n";
        let text = |line: &str| format!("{EXAMPLE}2\n3\n4\n5\n6\n{line}\n");
        let [base, ours, theirs] = ["7", "ours", "theirs"].map(|line| {
            let text = text(line);
            move |git: &Git| write(git, "a.txt", &text)
        });
        let rename_with = |line: &'static str| {
            move |git: &Git| {
                write(git, "a.txt", &text(line));
                rename(git, "sub.txt");
            }
        };
        let sides: [&dyn Fn(&Git); 2] = [&ours, &theirs];
        resolution("merge", &base, sides, rename_with("both")).unwrap();
        let left = rename_with("<<<<<<< HEAD\nours");
        let reason = resolution("merge", &base, sides, left).unwrap_err();
        assert!(reason.ends_with("left at sub.txt:10"), "{reason}");
    }

    /// What a resolution loses of either side: `candidate` or `target`, the file, `all` or `part`, and how many lines are
    /// missing and back.
    fn losses(sides: [&dyn Fn(&Git); 2], resolve: impl Fn(&Git)) -> Vec<String> {
        let base = |git: &Git| {
            write(git, "a.txt", LINES);
            write(git, "b.txt", &LINES.replace('1', "b"));
            write(git, "image", "1\0");
            write(git, "dir/1.txt", LINES);
            write(git, "dir/2.txt", LINES);
        };
        let resolution = resolution("merge", base, sides, resolve).unwrap();
        let lost = resolution.lost.iter().map(|loss| {
            let side = format!("{:?}", loss.side).to_lowercase();
            let how = if loss.whole { "all" } else { "part" };
            let (path, added, removed) = (&loss.path, loss.added, loss.removed);
            format!("{side} {path} {how} {added} {removed}")
        });
        lost.collect()
    }

    const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

    /// `LINES` with other ones in place of some.
    fn lines_with(changes: &[(char, &str)]) -> String {
        let mut text = LINES.to_string();
        for (line, new) in changes {
            text = text.replace(&format!("{line}\n"), new);
        }
        text
    }

    const NONE: [&str; 0] = [];

    /// Writes `a.txt`.
    fn a(changes: &[(char, &str)]) -> impl Fn(&Git) + use<> {
        let text = lines_with(changes);
        move |git| write(git, "a.txt", &text)
    }

    /// A candidate has to change something.
    fn nothing(git: &Git) {
        write(git, "notes.txt", "Kept.\n");
    }

    fn and_notes(change: &dyn Fn(&Git)) -> impl Fn(&Git) {
        move |git| {
            change(git);
            nothing(git);
        }
    }

    fn remove(git: &Git, path: &str) {
        fs::remove_file(git.directory().join(path)).unwrap();
    }

    fn rename(git: &Git, to: &str) {
        let path = |name: &str| git.directory().join(name);
        fs::rename(path("a.txt"), path(to)).unwrap();
    }

    #[test]
    fn whatever_a_resolution_loses_of_either_side_is_named() {
        // Three changes to one file: the validation, the errors and the faster way. The target changes the same place, and
        // another one, where it removes something as well.
        let ours = a(&[('2', "validate\n"), ('5', "faster\n"), ('8', "errors\n")]);
        let theirs = |git: &Git| {
            a(&[('4', ""), ('5', "logged\n"), ('7', "7\nmore\n")])(git);
            write(git, "new.txt", "new\n");
            write(git, "b.txt", "b\n");
        };
        let sides: [&dyn Fn(&Git); 2] = [&ours, &theirs];
        let all = [
            ('2', "validate\n"),
            ('4', ""),
            ('5', "faster\nlogged\n"),
            ('7', "7\nmore\n"),
            ('8', "errors\n"),
        ];
        assert_eq!(losses(sides, a(&all)), NONE);
        let mut changed = all;
        changed[4].1 = "8\n";
        assert_eq!(losses(sides, a(&changed)), ["candidate a.txt part 1 1"]);
        changed = all;
        (changed[1].1, changed[3].1) = ("4\n", "7\n");
        assert_eq!(losses(sides, a(&changed)), ["target a.txt part 1 1"]);
        changed = all;
        changed[2].1 = "faster and logged\n";
        let expected = ["candidate a.txt part 1 0", "target a.txt part 1 0"];
        assert_eq!(losses(sides, a(&changed)), expected);
        // Everything from one side. The files that did not conflict count as well.
        let expected = ["candidate a.txt all 3 2"];
        let only_theirs = |git: &Git| {
            theirs(git);
            nothing(git);
        };
        assert_eq!(losses(sides, only_theirs), expected);
        let only_ours = |git: &Git| {
            ours(git);
            remove(git, "new.txt");
            write(git, "b.txt", &LINES.replace('1', "b"));
        };
        let expected = [
            "target a.txt all 2 1",
            "target b.txt all 0 8",
            "target new.txt all 1 0",
        ];
        assert_eq!(losses(sides, only_ours), expected);
        // Whatever else the implementer does is no loss.
        let more = |git: &Git| {
            a(&all)(git);
            write(git, "other.txt", "other\n");
        };
        assert_eq!(losses(sides, more), NONE);
        let elsewhere = |git: &Git| {
            a(&all)(git);
            rename(git, "sub.txt");
        };
        assert_eq!(losses(sides, elsewhere), NONE);

        // Both have made the same change besides.
        let ours = a(&[('2', "same\n"), ('5', "ours\n")]);
        let theirs = a(&[('2', "same\n"), ('5', "theirs\n")]);
        let both = a(&[('2', "same\n"), ('5', "ours\ntheirs\n")]);
        assert_eq!(losses([&ours, &theirs], both), NONE);
        let neither = a(&[('5', "ours\ntheirs\n")]);
        let expected = ["candidate a.txt part 1 1", "target a.txt part 1 1"];
        assert_eq!(losses([&ours, &theirs], neither), expected);
        // It is still there if everything is taken from one side.
        let expected = ["candidate a.txt part 1 0"];
        assert_eq!(losses([&ours, &theirs], and_notes(&theirs)), expected);
    }

    #[test]
    fn resolution_loses_no_more_than_what_is_missing() {
        // The last line may not end.
        let [ours, theirs, both] = ["ours", "theirs", "ours\ntheirs"].map(|last| {
            let text = format!("{LINES}{last}");
            move |git: &Git| write(git, "a.txt", &text)
        });
        assert_eq!(losses([&ours, &theirs], both), NONE);

        // Lines that were only moved are not counted, but nothing is left of that if the file is as on the other side.
        let ours = |git: &Git| write(git, "a.txt", "2\n1\n3\n4\n5\n6\n7\n8\n9\n");
        let theirs = a(&[('2', "theirs\n")]);
        let expected = ["candidate a.txt all 0 0"];
        assert_eq!(losses([&ours, &theirs], and_notes(&theirs)), expected);

        // Another file with the same content is no replacement.
        let ours = a(&[('5', "ours\n")]);
        let theirs = |git: &Git| {
            a(&[('5', "theirs\n")])(git);
            write(git, "p.txt", "same\n");
            write(git, "q.txt", "same\n");
        };
        let without = |git: &Git| {
            a(&[('5', "ours\ntheirs\n")])(git);
            remove(git, "q.txt");
        };
        let expected = ["target q.txt all 1 0"];
        assert_eq!(losses([&ours, &theirs], without), expected);

        // Not even if it came from the other side.
        let ours = |git: &Git| {
            a(&[('5', "ours\n")])(git);
            write(git, "p.txt", "same\n");
        };
        let theirs = |git: &Git| {
            a(&[('5', "theirs\n")])(git);
            write(git, "q.txt", "same\n");
        };
        assert_eq!(losses([&ours, &theirs], without), expected);
    }

    #[test]
    fn new_file_in_a_directory_that_the_other_side_renames_is_not_lost_unnoticed() {
        let moves = |git: &Git| {
            let path = |name: &str| git.directory().join(name);
            fs::rename(path("dir"), path("lib")).unwrap();
        };
        let adds = |git: &Git| write(git, "dir/new.txt", "one\ntwo\nthree\n");
        // Git has put it there, and asks whether that is right.
        let kept = |git: &Git| {
            fs::metadata(git.directory().join("lib/new.txt")).unwrap();
            nothing(git);
        };
        let dropped = |git: &Git| {
            remove(git, "lib/new.txt");
            nothing(git);
        };
        let replaced = |git: &Git| write(git, "lib/new.txt", "other\n");
        for side in ["candidate", "target"] {
            let sides: [&dyn Fn(&Git); 2] = match side {
                "candidate" => [&adds, &moves],
                _ => [&moves, &adds],
            };
            let expected = [format!("{side} dir/new.txt all 3 0")];
            assert_eq!(losses(sides, kept), NONE);
            assert_eq!(losses(sides, dropped), expected);
            assert_eq!(losses(sides, replaced), expected);
        }
    }

    #[test]
    fn renamed_file_loses_nothing_by_that() {
        // One side has renamed the file, or both have.
        let ours = |git: &Git| {
            a(&[('2', "validate\n"), ('5', "ours\n")])(git);
            rename(git, "c.txt");
        };
        let theirs = a(&[('5', "theirs\n"), ('8', "errors\n")]);
        let c = |changes: &[(char, &str)]| {
            let text = lines_with(changes);
            move |git: &Git| write(git, "c.txt", &text)
        };
        let both = [
            ('2', "validate\n"),
            ('5', "ours\ntheirs\n"),
            ('8', "errors\n"),
        ];
        assert_eq!(losses([&ours, &theirs], c(&both)), NONE);
        assert_eq!(losses([&theirs, &ours], c(&both)), NONE);
        let less = c(&both[..2]);
        assert_eq!(losses([&ours, &theirs], &less), ["target a.txt part 1 1"]);
        assert_eq!(
            losses([&theirs, &ours], &less),
            ["candidate a.txt part 1 1"]
        );
        let expected = ["candidate a.txt all 2 1"];
        assert_eq!(losses([&theirs, &ours], and_notes(&ours)), expected);
        let old_name = |git: &Git| {
            remove(git, "c.txt");
            a(&both)(git);
        };
        assert_eq!(
            losses([&ours, &theirs], old_name),
            ["candidate c.txt part 0 0"]
        );
        let renamed = |git: &Git| {
            theirs(git);
            rename(git, "d.txt");
        };
        let chosen = |git: &Git| {
            remove(git, "d.txt");
            c(&both)(git);
        };
        assert_eq!(losses([&ours, &renamed], chosen), ["target d.txt part 0 0"]);
    }

    #[test]
    fn whole_file_that_a_resolution_loses_is_named() {
        // One has changed what the other has deleted.
        let ours = a(&[('2', "validate\n")]);
        let theirs = |git: &Git| remove(git, "a.txt");
        assert_eq!(losses([&ours, &theirs], nothing), ["target a.txt all 0 8"]);
        let deleted = |git: &Git| {
            theirs(git);
            nothing(git);
        };
        assert_eq!(
            losses([&ours, &theirs], deleted),
            ["candidate a.txt all 1 0"]
        );

        // Git does not say in the file that it could not merge it.
        let image = |content: &'static str| move |git: &Git| write(git, "image", content);
        let sides: [&dyn Fn(&Git); 2] = [&image("ours\0"), &image("theirs\0")];
        assert_eq!(losses(sides, nothing), ["target image all 1 0"]);

        // The mode, and the order of the lines.
        let ours = |git: &Git| {
            a(&[('5', "ours\n")])(git);
            let path = git.directory().join("b.txt");
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let theirs = |git: &Git| {
            a(&[('5', "theirs\n")])(git);
            write(git, "b.txt", "2\nb\n3\n4\n5\n6\n7\n8\n9\n");
        };
        let undone = |git: &Git| {
            a(&[('5', "ours\ntheirs\n")])(git);
            write(git, "b.txt", &LINES.replace('1', "b"));
            let path = git.directory().join("b.txt");
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        };
        let expected = ["candidate b.txt all 0 0", "target b.txt all 0 0"];
        assert_eq!(losses([&ours, &theirs], undone), expected);
        let without_mode = |git: &Git| {
            undone(git);
            write(git, "b.txt", "2\nb\n3\n4\n5\n6\n7\n8\n9\nmore\n");
        };
        let expected = ["candidate b.txt all 0 0"];
        assert_eq!(losses([&ours, &theirs], without_mode), expected);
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
            ("merge", "", EXAMPLE, same, "5, 7, 9"),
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
        let place = Place::new(|user| write(user, "list.txt", "1\n2\n3\n4\n5\n"));
        let (user, work) = (&place.user, place.workspace().work);
        place.write("list.txt", "one\n2\n3\n4\n5\n");
        let candidate = place.made();
        write(user, "list.txt", "1\n2\n3\n4\nfive\n");
        let next = place.at(&commit(user, "Theirs"));

        // Git can do it alone. If the program does not remember that it was done, it is not done again.
        let refresh = |candidate: &str| {
            let combined = next.refresh(user, candidate, &place.base);
            combined.unwrap().unwrap()
        };
        let merged = |combined| match combined {
            Combined::Merged(commit) => commit,
            Combined::Conflicts(paths) => panic!("{paths:?}"),
        };
        let first = merged(refresh(&candidate));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(merged(refresh(&candidate)), first);
        assert_eq!(place.show(&first, "list.txt"), "one\n2\n3\n4\nfive");
        // What was kept counts only for the same candidate.
        place.write("more.txt", "more");
        let later = place.made();
        let second = merged(refresh(&later));
        let parents = next.clone.run(&["rev-parse", &format!("{second}^@")]);
        assert_eq!(parents.unwrap(), format!("{later}\n{}", next.base));
        let read = |name: &str| fs::read_to_string(work.join(name)).unwrap();
        assert_eq!(read("list.txt"), "one\n2\n3\n4\n5\n");

        // An implementer continues from the merge, and nothing has to be kept for that.
        let repair = |last: &str, attempt: u32| {
            let name = format!("{attempt}-work");
            next.repair_work(last, &name, &mut Vec::new()).unwrap();
            next.kept(attempt).unwrap()
        };
        assert!(repair(&second, 1).is_empty());
        assert_eq!(read("list.txt"), "one\n2\n3\n4\nfive\n");

        // A failure of Git is none of these answers, and says why.
        let unknown = "1".repeat(40);
        let failed = next.clone.merge_trees(&unknown, &next.base).unwrap_err();
        assert!(failed.to_string().contains(&unknown), "{failed}");

        // The next one finds what the last one did, whether it came to a candidate or not.
        place.write("note.txt", "note");
        place.write("list.txt", "two\n");
        assert!(repair(&second, 2).is_empty());
        assert_eq!(read("note.txt"), "note");
        let made = place.candidate(&next, Some(&second), None).unwrap().0;
        place.write("later.txt", "later");
        assert!(repair(&made.commit, 3).is_empty());
        assert_eq!(read("later.txt"), "later");
        // It is not for a candidate that did not come from it, but kept.
        let kept = repair(&later, 4)["4-work"].clone();
        assert_eq!(place.show(&kept, "later.txt"), "later");
        assert!(!work.join("later.txt").exists());
    }

    #[test]
    fn conflict_is_found_in_the_files_as_long_as_it_is_not_resolved() {
        let place = Place::new(|user| {
            write(user, "list.txt", "1\n2\n3\n");
            write(user, "ours.txt", "1");
            write(user, "theirs.txt", "1");
        });
        let (user, work) = (&place.user, place.workspace().work);
        // The candidate says that this file is never merged line by line. That is respected.
        place.write(".gitattributes", "list.txt -merge\n");
        place.write("list.txt", "one\n2\n3\n");
        fs::remove_file(work.join("ours.txt")).unwrap();
        let last = place.made();
        write(user, "list.txt", "1\n2\nthree\n");
        fs::remove_file(user.directory().join("theirs.txt")).unwrap();
        let next = place.at(&commit(user, "Theirs"));
        let conflicts = BTreeSet::from(["list.txt".to_string()]);
        let combined = next.refresh(user, &last, &place.base).unwrap().unwrap();
        assert!(matches!(combined, Combined::Conflicts(paths) if paths == conflicts));
        let repair = |attempt: u32| {
            let name = format!("{attempt}-work");
            next.repair_work(&last, &name, &mut Vec::new()).unwrap();
            assert!(next.kept(attempt).unwrap().is_empty());
        };
        repair(2);
        // What either side has deleted stays so, and both sides can be asked for.
        let there = |name: &str| work.join(name).exists();
        assert!(!there("ours.txt") && !there("theirs.txt"));
        let parents = place.work().run(&["rev-parse", "HEAD^@"]).unwrap();
        assert_eq!(parents, format!("{last}\n{}", next.base));
        // Whoever continues finds what was resolved already.
        place.write("list.txt", "one\n2\nthree\n");
        repair(3);
        let made = place.candidate(&next, Some(&last), None).unwrap().0;
        assert_eq!(place.show(&made.commit, "list.txt"), "one\n2\nthree");
        for name in ["ours.txt", "theirs.txt"] {
            let found = next.clone.entry(&made.commit, name).unwrap();
            assert!(found.is_none(), "{name}");
        }
        // From now on, it is a candidate like any other.
        next.repair_work(&made.commit, "4-work", &mut Vec::new())
            .unwrap();
        place.write("more.txt", "more");
        let more = place.candidate(&next, Some(&made.commit), None).unwrap().0;
        let parents = next
            .clone
            .run(&["rev-parse", &format!("{}^@", more.commit)]);
        assert_eq!(parents.unwrap(), made.commit);
    }

    #[test]
    fn check_begins_with_nothing_but_the_commit_and_its_files() {
        let place = Place::new(|user| {
            write(user, ".gitignore", "build/\ntrusted.log\n");
            write(user, "trusted.log", "right");
            user.run(&["add", "--force", "trusted.log"]).unwrap();
        });
        let workspace = place.workspace();
        let check = Git::at(&workspace.check);
        // The candidate deletes what the check is trusted for, which Git would then ignore.
        fs::remove_file(workspace.work.join("trusted.log")).unwrap();
        place.write("test.sh", "false");
        let commit = place.made();
        let there = |name: &str| fs::read_to_string(workspace.check.join(name)).ok();
        workspace.show(&commit).unwrap();
        write(&check, "build/old", "x");
        check.run(&["config", "alias.x", "y"]).unwrap();
        workspace.show(&commit).unwrap();
        assert_eq!(there("build/old"), None);
        assert!(check.run(&["config", "alias.x"]).is_err());

        let original = workspace.clone.tree(&commit).unwrap();
        let trusted = ["trusted.log".to_string(), "test.sh".into()];
        let overlaid = workspace.overlaid(&commit, &trusted).unwrap();
        write(&check, "build/new", "x");
        let times = || {
            fs::metadata(workspace.check.join("Processfile.yaml"))
                .ok()
                .map(|m| m.modified().unwrap())
        };
        let before = times();
        workspace.fill(&original, &overlaid).unwrap();
        assert_eq!(there("trusted.log").unwrap(), "right");
        assert_eq!(there("test.sh").unwrap(), "true");
        // What an earlier check has built stays, and what has not changed is not written again.
        assert_eq!(there("build/new").unwrap(), "x");
        assert_eq!(times(), before);
        assert!(
            workspace
                .disturbed(&commit, &overlaid, "1-x")
                .unwrap()
                .is_none()
        );
        // The next one is not trusted for it.
        workspace.fill(&overlaid, &original).unwrap();
        assert_eq!(there("trusted.log"), None);
        assert_eq!(there("test.sh").unwrap(), "false");
        // Its Git says the same as ours, and nothing that one does with it leads outside.
        assert_eq!(check.run(&["status", "--porcelain"]).unwrap(), "");
        let outside = place.directory.path().join("outside");
        fs::write(&outside, "mine").unwrap();
        let index = workspace.check.join(".git/index");
        fs::remove_file(&index).unwrap();
        std::os::unix::fs::symlink(&outside, &index).unwrap();
        workspace.fill(&original, &overlaid).unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
        assert!(index.symlink_metadata().unwrap().is_file());
        // A change of the trusted file is one, although Git ignores it.
        write(&check, "trusted.log", "wrong");
        let found = workspace.disturbed(&commit, &overlaid, "1-x").unwrap();
        assert!(found.unwrap().reason.contains("changed files: trusted.log"));
        check
            .run(&["checkout", "--quiet", "--detach", &place.base])
            .ok();
        fs::remove_dir_all(workspace.check.join(".git")).unwrap();
        let found = workspace
            .disturbed(&commit, &overlaid, "1-y")
            .unwrap()
            .unwrap();
        assert!(found.reason.contains("damaged") && !found.only_files);
        assert_eq!(
            place.show(&workspace.kept(1).unwrap()["1-y"], "test.sh"),
            "true"
        );
    }

    fn conflict_before_a_clean_merge(driver: &str) -> (Place, Workspace, String) {
        let place = Place::new(|user| write(user, "list.txt", "1\n"));
        place.write("list.txt", "ours\n");
        let last = place.made();
        write(&place.user, "list.txt", "theirs\n");
        let next = place.at(&commit(&place.user, "Theirs"));
        next.clone
            .run(&["config", "merge.default", driver])
            .unwrap();
        next.refresh(&place.user, &last, &place.base)
            .unwrap()
            .unwrap();
        next.repair_work(&last, "2-work", &mut Vec::new()).unwrap();
        next.clone
            .run(&["config", "merge.default", "union"])
            .unwrap();
        assert!(next.merge(&last).unwrap().1.is_none());
        // Resume the interrupted implementer with the files of the first merge.
        let resumed = place.at(&next.base);
        resumed
            .repair_work(&last, "3-work", &mut Vec::new())
            .unwrap();
        (place, resumed, last)
    }

    #[test]
    fn missing_paths_require_the_original_tree_and_conflicts() {
        let (_place, next, last) = conflict_before_a_clean_merge("binary");
        let merge = next.made().unwrap().unwrap().origin;
        let kept = next.clone.tree(&merge).unwrap();
        fs::remove_file(next.conflict_paths(&merge)).unwrap();
        let paths = BTreeSet::from(["list.txt".to_string()]);
        let refused = |recorded, reason: &str| {
            let error = next.conflict(&last, recorded).err().unwrap().to_string();
            assert!(
                error.contains(reason) && error.contains("resume"),
                "{error}"
            );
        };
        refused(None, "no BaseConflict");

        // Text reports the same paths but writes markers instead of keeping our file.
        next.clone
            .run(&["config", "merge.default", "text"])
            .unwrap();
        let (tree, conflicts) = next.merge(&last).unwrap();
        assert_ne!(tree, kept);
        assert_eq!(conflicts.as_ref(), Some(&paths));
        refused(Some(&paths), "merge tree differs");

        // This driver keeps our file just as binary did, but reports success.
        next.clone
            .run(&["config", "merge.keep.driver", "true"])
            .unwrap();
        next.clone
            .run(&["config", "merge.default", "keep"])
            .unwrap();
        assert_eq!(next.merge(&last).unwrap(), (kept, None));
        refused(Some(&paths), "conflicting paths differ");
    }

    #[test]
    fn loss_is_reported_even_if_a_second_merge_is_clean() {
        let (place, next, last) = conflict_before_a_clean_merge("binary");
        let candidate = place.candidate(&next, Some(&last), None).unwrap().0.commit;
        let resolution = next.resolution(&last, &candidate, None).unwrap();
        assert_eq!(resolution.lost.len(), 1);
        let loss = &resolution.lost[0];
        assert_eq!(loss.side, crate::artifact::Side::Target);
        assert_eq!(loss.path, "list.txt");
        assert!(loss.whole);
    }

    #[test]
    fn markers_are_found_even_if_a_second_merge_is_clean() {
        let (place, next, last) = conflict_before_a_clean_merge("text");
        let reason = place.candidate(&next, Some(&last), None).err().unwrap();
        assert!(
            reason.starts_with("conflict markers are left at list.txt:"),
            "{reason}"
        );
    }

    #[test]
    fn comparison_of_a_resolution_survives_garbage_collection() {
        let place = Place::new(|user| write(user, "list.txt", "1\n"));
        place.write("list.txt", "ours\n");
        let last = place.made();
        write(&place.user, "list.txt", "theirs\n");
        let next = place.at(&commit(&place.user, "Theirs"));
        next.refresh(&place.user, &last, &place.base)
            .unwrap()
            .unwrap();
        next.repair_work(&last, "2-work", &mut Vec::new()).unwrap();
        let kept = next
            .clone
            .tree(&next.own(&format!("conflict-{}", next.base)))
            .unwrap();
        // Simulate a newer Git writing different conflict markers during review.
        next.clone
            .run(&["config", "merge.conflictStyle", "diff3"])
            .unwrap();
        assert_ne!(next.merge(&last).unwrap().0, kept);
        place.write("list.txt", "both\n");
        let candidate = place.candidate(&next, Some(&last), None).unwrap().0.commit;
        let merged = next.resolution(&last, &candidate, None).unwrap().merged;
        next.clone.run(&["gc", "--quiet", "--prune=now"]).unwrap();
        next.clone.run(&["diff", &merged, &candidate]).unwrap();
        assert_eq!(merged, kept);
    }
}
