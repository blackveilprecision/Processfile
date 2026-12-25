//! What became of both sides when an implementer resolved a conflict with a new base (§11).
//!
//! Everything follows from three commits that are kept: the earlier candidate, the new base, and the candidate that
//! contains both. Git merges the first two again, and whatever is different from that was decided by the implementer. Lines
//! are only counted. Whether a loss matters is a judgment, which the reviewer makes.

use crate::artifact::{Loss, Resolution, Side};
use crate::git::{Entry, Failure, Git};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A merge that Git could not do alone.
pub struct Conflict<'a> {
    clone: &'a Git,
    /// The earlier candidate and the new base.
    sides: [&'a str; 2],
    /// The commit that both come from.
    origin: String,
    /// The new name of every file that a side has renamed, by the old one.
    renames: [BTreeMap<String, String>; 2],
    /// The tree that Git made, with markers where the sides conflict.
    merged: String,
    paths: BTreeSet<String>,
}

/// A file with its place in some tree.
struct File {
    path: String,
    entry: Entry,
}

/// What one side did to one file.
struct Changed {
    old: Option<File>,
    new: Option<File>,
}

type Counts = HashMap<Vec<u8>, i64>;

impl<'a> Conflict<'a> {
    /// `merged` is what `Git::merge_trees` says about the two.
    pub fn of(
        clone: &'a Git,
        (merged, paths): (String, Option<BTreeSet<String>>),
        candidate: &'a str,
        base: &'a str,
    ) -> Result<Self, Failure> {
        let origin = clone.run(&["merge-base", candidate, base])?;
        Ok(Conflict {
            clone,
            sides: [candidate, base],
            renames: [
                clone.renames(&origin, candidate)?,
                clone.renames(&origin, base)?,
            ],
            origin,
            merged,
            paths: paths.unwrap_or_default(),
        })
    }

    fn file(&self, tree: &str, path: &str) -> Result<Option<File>, Failure> {
        let entry = self.clone.entry(tree, path)?;
        // Not a directory.
        let entry = entry.filter(|entry| entry.mode.starts_with('1'));
        let path = path.to_string();
        Ok(entry.map(|entry| File { path, entry }))
    }

    fn content(&self, file: Option<&File>) -> Result<Vec<u8>, Failure> {
        file.map_or(Ok(Vec::new()), |file| self.clone.blob(&file.entry.object))
    }

    // Conflict markers

    /// Where a commit or a tree that resolves the conflict still has the markers of Git in the files that conflicted. Git
    /// does not mind if they are committed.
    pub fn markers(&self, commit: &str) -> Result<Vec<String>, Failure> {
        // In a small file, the markers alone can hide that it is the same one, but not from both sides.
        let mut moved = Vec::new();
        for tree in [&self.merged, self.sides[0], self.sides[1]] {
            moved.push(self.clone.renames(tree, commit)?);
        }
        let mut left = Vec::new();
        for path in &self.paths {
            let merged = self.content(self.file(&self.merged, path)?.as_ref())?;
            let ends = lines(&merged).filter_map(|line| {
                let size = repeated(line, b'>');
                let label = line[size..].strip_prefix(b" ")?;
                (size > 0 && label.starts_with(self.sides[1].as_bytes())).then_some(size)
            });
            // They are longer in some files.
            let sizes: BTreeSet<_> = ends.collect();
            if sizes.is_empty() {
                continue;
            }
            let before = path;
            let path = moved
                .iter()
                .find_map(|moved| moved.get(path))
                .unwrap_or(path);
            let content = self.content(self.file(commit, path)?.as_ref())?;
            let content: Vec<_> = lines(&content).collect();
            let found = content.iter().enumerate();
            let found = found.filter_map(|(at, line)| {
                let (kind, size) = marker(line)?;
                sizes.contains(&size).then_some((at, kind))
            });
            let found = self.unknown([before, path], &content, found.collect())?;
            // By itself, `=======` may well underline a heading.
            if found.iter().any(|(_, kind)| *kind != b'=') {
                left.extend(found.iter().map(|(at, _)| format!("{path}:{}", at + 1)));
            }
        }
        Ok(left)
    }

    /// Leaves out the lines that the file has from either side, such as an example, as often as they were there.
    fn unknown(
        &self,
        paths: [&str; 2],
        content: &[&[u8]],
        mut found: Vec<(usize, u8)>,
    ) -> Result<Vec<(usize, u8)>, Failure> {
        // The file may have had another name on either side, or be made of two, and the implementer may have renamed it.
        let mut names = BTreeSet::from(paths);
        for renames in &self.renames {
            let old = renames
                .iter()
                .filter(|(_, new)| paths.contains(&new.as_str()));
            names.extend(old.map(|(old, _)| old.as_str()));
        }
        let mut versions = Vec::new();
        for (tree, renames) in [
            (self.origin.as_str(), None),
            (self.sides[0], Some(&self.renames[0])),
            (self.sides[1], Some(&self.renames[1])),
        ] {
            let names = names.iter().map(|old| {
                let new = renames.and_then(|renames| renames.get(*old));
                new.map_or(*old, String::as_str)
            });
            let names: BTreeSet<&str> = names.collect();
            let mut version = Vec::new();
            for name in names {
                version.push(self.content(self.file(tree, name)?.as_ref())?);
            }
            versions.push(version);
        }
        let counts = versions.iter().map(|files| {
            let mut counts = Counts::new();
            for line in files.iter().flat_map(|file| lines(file)) {
                *counts.entry(line.to_vec()).or_default() += 1;
            }
            counts
        });
        let counts: Vec<_> = counts.collect();
        let known = versions.iter().skip(1).flatten();
        let known: Vec<Vec<&[u8]>> = known.map(|file| lines(file).collect()).collect();
        let known: HashSet<_> = known.iter().flat_map(|file| surroundings(file)).collect();
        // Which one is the example shows in the lines around it.
        let around: Vec<_> = surroundings(content).collect();
        found.sort_by_key(|(at, _)| !known.contains(&around[*at]));
        let mut seen = Counts::new();
        found.retain(|(at, _)| {
            let line = content[*at].to_vec();
            let [origin, ours, theirs] = [0, 1, 2].map(|n| *counts[n].get(&line).unwrap_or(&0));
            let seen = seen.entry(line).or_default();
            *seen += 1;
            *seen > ours.max(theirs).max(ours + theirs - origin)
        });
        found.sort();
        Ok(found)
    }

    // Losses

    /// What a commit that resolves the conflict lacks of the changes of either side.
    pub fn resolution(&self, commit: &str) -> Result<Resolution, Failure> {
        let mut touched = self.paths.clone();
        let decided = self.clone.changes(&self.merged, commit)?;
        touched.extend(decided.into_iter().map(|change| change.path));
        let mut moved = [
            self.clone.renames(self.sides[0], commit)?,
            self.clone.renames(self.sides[1], commit)?,
        ];
        // A file that was there before the implementer began did not take the place of another one, however similar it is.
        for renames in &mut moved {
            let mut new = BTreeMap::new();
            for (from, to) in std::mem::take(renames) {
                if self.clone.entry(&self.merged, &to)?.is_none() {
                    new.insert(from, to);
                }
            }
            *renames = new;
        }
        let mut lost = Vec::new();
        for (n, side) in [Side::Candidate, Side::Target].into_iter().enumerate() {
            let (tree, other) = (self.sides[n], self.sides[1 - n]);
            // Git moves a new file along with the directory that the other side has renamed.
            let placed = self.clone.renames(tree, &self.merged)?;
            for change in self.changed(tree, &self.renames[n])? {
                let (old, new) = (change.old.as_ref(), change.new.as_ref());
                let Some(path) = new.or(old).map(|file| file.path.as_str()) else {
                    continue;
                };
                // What the file is called after the merge depends on both sides, and then on the implementer.
                let old = old.map_or(path, |file| file.path.as_str());
                let elsewhere = self.renames[1 - n].get(old).map_or(old, String::as_str);
                let mut places = vec![path, elsewhere];
                places.extend(placed.get(path).map(String::as_str));
                places.extend(moved[n].get(path).map(String::as_str));
                places.extend(moved[1 - n].get(elsewhere).map(String::as_str));
                // Git has merged this alone, and nobody has changed the result.
                if !places.iter().any(|path| touched.contains(*path)) {
                    continue;
                }
                let mut now = None;
                for place in places {
                    if now.is_none() {
                        now = self.file(commit, place)?;
                    }
                }
                let other = self.file(other, elsewhere)?;
                if let Some((whole, added, removed)) =
                    self.loss(&change, other.as_ref(), now.as_ref())?
                {
                    lost.push(Loss {
                        side,
                        path: path.into(),
                        whole,
                        added,
                        removed,
                    });
                }
            }
        }
        Ok(Resolution {
            candidate: self.sides[0].into(),
            base: self.sides[1].into(),
            merged: self.merged.clone(),
            lost,
        })
    }

    /// What a side has changed. A renamed file is one change.
    fn changed(
        &self,
        tree: &str,
        renames: &BTreeMap<String, String>,
    ) -> Result<Vec<Changed>, Failure> {
        let changes = self.clone.changes(&self.origin, tree)?;
        let mut sources = BTreeMap::new();
        for change in &changes {
            if let Some(new) = renames.get(&change.path) {
                sources.insert(new.as_str(), change);
            }
        }
        let file = |path: &str, entry: &Entry| {
            entry.exists().then(|| File {
                path: path.into(),
                entry: entry.clone(),
            })
        };
        let changed = changes
            .iter()
            .filter(|change| !renames.contains_key(&change.path))
            .map(|change| {
                let source = sources.get(change.path.as_str()).unwrap_or(&change);
                Changed {
                    old: file(&source.path, &source.old),
                    new: file(&change.path, &change.new),
                }
            });
        Ok(changed.collect())
    }

    /// Compares a change with what the file is now: whether nothing is left of the change, how many lines are missing that it
    /// had added, and how many are back that it had removed. `None` if nothing is lost.
    fn loss(
        &self,
        Changed { old, new }: &Changed,
        other: Option<&File>,
        now: Option<&File>,
    ) -> Result<Option<(bool, u32, u32)>, Failure> {
        let entry = |file: Option<&File>| file.map(|file| file.entry.clone());
        let (old, new) = (old.as_ref(), new.as_ref());
        let is = |file: Option<&File>| entry(now) == entry(file);
        let name = |file: Option<&File>| file.map(|file| file.path.clone());
        let renamed = old.is_some() && new.is_some() && name(old) != name(new);
        let name_lost = renamed && now.is_some() && name(now) != name(new);
        if is(new) && !name_lost {
            return Ok(None);
        }
        let mut counts = Vec::new();
        for file in [old, new, other, now] {
            let mut lines = Counts::new();
            let mut content = self.content(file)?;
            // The last line is the same whether it ends or not. Other line ends are a change like any other here.
            if content.last().is_some_and(|byte| *byte != b'\n') {
                content.push(b'\n');
            }
            for line in content.split_inclusive(|byte| *byte == b'\n') {
                *lines.entry(line.to_vec()).or_default() += 1;
            }
            counts.push(lines);
        }
        let all: HashSet<_> = counts.iter().flat_map(HashMap::keys).collect();
        let (mut added, mut removed, mut left, mut rearranged) = (0, 0, false, true);
        for line in all {
            let count = |n: usize| *counts[n].get(line).unwrap_or(&0);
            let (before, change, others) = (count(0), count(1) - count(0), count(2) - count(0));
            // Both sides may have made the same change, which is there only once then.
            let expected = before
                + match change.signum() == others.signum() {
                    true => change.signum() * change.abs().max(others.abs()),
                    false => change + others,
                };
            let missing = (expected - count(3)) * change.signum();
            let missing = missing.clamp(0, change.abs());
            match change > 0 {
                true => added += missing,
                false => removed += missing,
            }
            // A line that both sides have replaced is gone in any case, and shows nothing.
            let alone = if change < 0 {
                (change - others.min(0)).min(0)
            } else {
                change
            };
            left |= missing < alone.abs();
            rearranged &= change == 0;
        }
        let mode = |file: Option<&File>| file.map(|file| file.entry.mode.clone());
        let other_mode = old.is_some() && mode(old) != mode(new);
        let mode_lost = other_mode && mode(now) != mode(new);
        let gone = now.is_none() || new.is_none();
        let lost = gone
            || is(old)
            || name_lost
            || mode_lost
            || added + removed > 0
            // Lines that were only moved are not counted.
            || rearranged && is(other);
        left |= renamed && !name_lost || other_mode && !mode_lost;
        let whole = gone || !left;
        Ok(lost.then_some((whole, added as u32, removed as u32)))
    }
}

fn lines(content: &[u8]) -> impl Iterator<Item = &[u8]> {
    let lines = content.split(|byte| *byte == b'\n');
    lines.map(|line| line.strip_suffix(b"\r").unwrap_or(line))
}

/// Every line with the one before it and the one after it.
fn surroundings<'l>(lines: &[&'l [u8]]) -> impl Iterator<Item = [Option<&'l [u8]>; 3]> {
    (0..lines.len()).map(|at| {
        let before = at.checked_sub(1);
        [before, Some(at), Some(at + 1)].map(|at| at.and_then(|at| lines.get(at)).copied())
    })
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
