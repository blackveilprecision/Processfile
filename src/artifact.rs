//! Artifacts: the complete results that evidence is made from, as they are stored (§12).

use crate::engine::{StageResult, Work};
use crate::model::{Digest, FindingId, Flag, Reference};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The version of the format below. Raise it with every change that older files or programs would not understand.
pub const VERSION: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub version: u32,
    pub run: String,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    /// The task as a person wrote it.
    Task(String),
    Output(Box<Output>),
}

/// What an attempt returned, and what it was based on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    /// The stage, the attempt and the inputs.
    pub work: Work,
    pub snapshot: Digest,
    pub base: String,
    pub candidate: Option<String>,
    /// `None` for work that needs no agent, such as checks.
    pub agent: Option<Agent>,
    pub result: StageResult,
    pub flags: BTreeSet<Flag>,
    pub notes: Notes,
    /// What the implementer says about the candidate.
    pub summary: Option<String>,
    /// The processes that ran: the agent, or one for each check.
    pub executions: Vec<Execution>,
    /// What a merge did.
    pub merge: Option<Merge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Execution {
    /// The role or the check.
    pub name: String,
    pub command: String,
    /// `None` if a signal ended it.
    pub code: Option<i32>,
    pub timed_out: bool,
    pub milliseconds: u64,
    /// The commit in the engine's clone that keeps files it should not have left behind.
    pub kept: Option<String>,
    /// The logs stay outside the engine and the database, and can be large.
    pub stdout: Log,
    pub stderr: Log,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Log {
    pub file: String,
    pub bytes: u64,
    pub digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Merge {
    pub old: String,
    pub new: String,
    pub checkout: Checkout,
}

/// What happened to the files of a checkout of the target branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Checkout {
    /// The branch is not checked out anywhere.
    None,
    Updated,
    /// The branch was moved, but the files were left alone, for this reason.
    Pending(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub runtime: String,
    pub model: Option<String>,
}

/// What an agent may add to its result. All of it is optional, and none of it ever reaches the engine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notes {
    pub feedback: Vec<Feedback>,
    pub judgments: Vec<Classified>,
    pub research: Vec<Research>,
    /// For new findings of a review, by position: the earlier finding that each one continues. Only recorded for now.
    pub continues: BTreeMap<u32, FindingId>,
}

/// An observation about the process itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    pub category: String,
    pub observation: String,
    pub evidence: Vec<Reference>,
    pub suggestion: Option<String>,
}

/// A judgment that the agent had to make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Classified {
    pub question: String,
    pub category: String,
    /// How software could have answered the question, if it could.
    pub deterministic_check: Option<String>,
}

/// §8. An entry without a source is not valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Research {
    pub question: String,
    pub sources: Vec<Source>,
    pub conclusions: String,
    pub conflicting: Option<String>,
    pub local_verification: Option<String>,
    pub uncertainty: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub location: String,
    pub version: Option<String>,
}
