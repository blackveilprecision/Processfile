//! Follows the references that participants name as evidence (§7).
//!
//! Only whether something is there can be checked here. Whether it proves the point stays a judgment, which the next
//! participant makes.

use crate::engine::{AttemptState, Run, StageResult, Validity};
use crate::git::{Failure, Git};
use crate::model::{CheckStatus, Digest, Reference};

pub struct Sources<'a> {
    pub run: &'a Run,
    pub clone: &'a Git,
    /// The commit that was examined.
    pub commit: &'a str,
    /// Whether an artifact is recorded for the run and intact.
    pub artifact: &'a dyn Fn(&Digest) -> bool,
}

impl Sources<'_> {
    /// Replaces every reference that leads nowhere.
    pub fn resolve(&self, evidence: &mut [Reference]) {
        for reference in evidence {
            let flaw = self.flaw(reference);
            if let Some(reason) = flaw.unwrap_or_else(|e| Some(e.to_string())) {
                *reference = Reference::Unresolved {
                    claimed: Box::new(reference.clone()),
                    reason,
                };
            }
        }
    }

    fn flaw(&self, reference: &Reference) -> Result<Option<String>, Failure> {
        let found = match reference {
            Reference::Text(_) | Reference::Unresolved { .. } => return Ok(None),
            Reference::File { path, lines } => return self.file(path, *lines),
            Reference::Commit(id) => return self.commit(id),
            Reference::Check { name, attempt } => {
                let valid = self.run.attempt(*attempt) == AttemptState::Completed(Validity::Valid);
                let status = self.results(*attempt, name);
                if valid && matches!(status, Some(CheckStatus::Passed | CheckStatus::Failed)) {
                    return Ok(None);
                }
                "this check has no result there for the current candidate"
            }
            Reference::Attempt(attempt) => match self.run.attempt(*attempt) {
                AttemptState::Completed(_) => return Ok(None),
                _ => "this is no completed attempt of the run",
            },
            Reference::Artifact(digest) => {
                if (self.artifact)(digest) {
                    return Ok(None);
                }
                "the run has no such artifact"
            }
        };
        Ok(Some(found.into()))
    }

    /// The file may be one that the candidate deleted.
    fn file(&self, path: &str, lines: Option<(u32, u32)>) -> Result<Option<String>, Failure> {
        let mut flaw = "there is no such file";
        for tree in [self.commit, &self.run.process().base] {
            let entry = self.clone.entry(tree, path)?;
            let Some(entry) = entry.filter(|entry| entry.mode.starts_with('1')) else {
                continue;
            };
            let Some((first, last)) = lines else {
                return Ok(None);
            };
            let length = self.clone.blob(&entry.object)?;
            let length = length.split_inclusive(|byte| *byte == b'\n').count();
            if first >= 1 && first <= last && last as usize <= length {
                return Ok(None);
            }
            flaw = "the file has no such lines";
        }
        Ok(Some(flaw.into()))
    }

    fn commit(&self, id: &str) -> Result<Option<String>, Failure> {
        let is_id = id.len() >= 7 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        let known = is_id && {
            let commit = format!("{id}^{{commit}}");
            let ask = [
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &commit,
            ];
            self.clone.ask(&ask)?
                && self
                    .clone
                    .ask(&["merge-base", "--is-ancestor", id, self.commit])?
        };
        Ok((!known).then(|| "the examined commit does not contain it".into()))
    }

    fn results(&self, attempt: u32, name: &str) -> Option<&CheckStatus> {
        let evidence = self.run.evidence().iter().rev();
        let mut evidence = evidence.filter(|evidence| evidence.attempt == attempt);
        match &evidence.next()?.result {
            StageResult::Test(results) | StageResult::PreMerge(results) => results.get(name),
            _ => None,
        }
    }
}
