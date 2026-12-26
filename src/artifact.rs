//! Artifacts: the complete results that evidence is made from, as they are stored (§12).

use crate::engine::{StageResult, Work};
use crate::model::{Digest, Flag, Reference};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The version of the format below. Raise it with every change that older files or programs would not understand.
pub const VERSION: u32 = 9;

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
    /// `None` for an attempt that did not complete. What it did is kept nevertheless.
    pub result: Option<StageResult>,
    pub flags: BTreeSet<Flag>,
    pub notes: Notes,
    /// What the implementer says about the candidate.
    pub summary: Option<String>,
    /// The processes that ran: the agent, or one for each check.
    pub executions: Vec<Execution>,
    /// Files that were left behind and belong to no candidate, and commits of an implementer, each as a commit in the
    /// engine's clone. The name says which attempt and execution left them.
    pub kept: BTreeMap<String, String>,
    /// How the candidate compares with what its implementer says.
    pub files: Option<Files>,
    pub timings: Timings,
    /// What a reviewer was told about a candidate that resolves a conflict with the base.
    pub resolution: Option<Resolution>,
    /// What had to be done because an earlier process was cut off.
    pub recovered: Vec<String>,
    /// What a merge did.
    pub merge: Option<Merge>,
}

/// Which files an implementer has changed. The engine makes the candidate from all files that Git does not ignore, so that
/// nothing is forgotten, and this shows what may not have been intended.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Files {
    /// What the implementer says it has changed. `None` if it does not say.
    pub listed: Option<BTreeSet<String>>,
    /// In the candidate, but not in that list.
    pub unexpected: BTreeSet<String>,
    /// In that list, but as before, or not there at all.
    pub unchanged: BTreeSet<String>,
    /// Git would ignore these, but the implementer has listed or staged them, so they are in the candidate.
    pub included: BTreeSet<String>,
    /// Not in the candidate, because Git ignores them. A directory stands for everything in it.
    pub ignored: BTreeSet<String>,
    /// How many more of those there are.
    pub omitted: u32,
}

/// How long the engine itself took, in milliseconds. `None` if an earlier process has done it, or if there was nothing to do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timings {
    /// Preparing workspaces, including what was done since the last attempt.
    pub workspace: Option<u64>,
    /// Making the candidate from the files.
    pub candidate: Option<u64>,
}

/// What became of both sides when an implementer resolved a conflict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    /// The earlier candidate.
    pub candidate: String,
    /// The new base.
    pub base: String,
    /// The tree that Git made of the two, with conflict markers. What is different from it was decided by the implementer,
    /// and what is different between it and the earlier candidate came with the base.
    pub merged: String,
    /// The changes that are not there any more. That can be intended.
    pub lost: Vec<Loss>,
}

/// What a file lacks of the changes that one side had made to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Loss {
    pub side: Side,
    /// The name of the file on that side.
    pub path: String,
    /// Nothing is left of the change.
    pub whole: bool,
    /// How many lines are missing that it had added. If no line is counted, it is about the name, the mode or the order.
    pub added: u32,
    /// How many lines are back that it had removed.
    pub removed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Candidate,
    Target,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Execution {
    /// The role or the check.
    pub name: String,
    pub command: String,
    /// `None` if a signal ended it, or if nobody saw its end.
    pub code: Option<i32>,
    pub ending: Ending,
    pub milliseconds: u64,
    /// The logs stay outside the engine and the database, and can be large.
    pub stdout: Log,
    pub stderr: Log,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    /// By itself.
    Exited,
    TimedOut,
    /// Stopped, because a person cancelled the run.
    Cancelled,
    /// Its supervisor was killed. It was stopped, and its logs may lack their end.
    Unseen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Log {
    pub file: String,
    /// The size of the file.
    pub bytes: u64,
    /// How much was left out in the middle, because it was too large. The execution itself may well be complete.
    pub omitted: u64,
    /// Something still wrote when the log was closed, although the command had ended.
    pub open: bool,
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
    /// The files were left alone, because somebody has moved the branch again since, and it does not contain the merge any
    /// more. It happened nevertheless.
    Undone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Its name in the process definition.
    pub runtime: String,
    /// What the CLI says, or else what the definition asks for.
    pub model: Option<String>,
    /// What the CLI says about itself.
    pub version: Option<String>,
    /// Every attempt has a new one, unless it goes on with one that was cut off.
    pub session: Option<String>,
    pub usage: Usage,
}

/// What a CLI reports about the use of an attempt. What it does not report is `None`, never zero. Attempts can be added up: its
/// numbers are totals of a session, so what earlier attempts of the session have reported is taken off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    /// All tokens that went in, including those that were cached.
    pub input: Option<u64>,
    /// How many of them were read from a cache.
    pub cached: Option<u64>,
    pub output: Option<u64>,
    /// What the CLI estimates that this would cost, in millionths of a dollar. With a subscription, nobody pays it.
    pub estimated_cost: Option<u64>,
}

impl Usage {
    /// What is left of these totals without what was `reported` before. If that was more, they are no totals, and nothing is
    /// known.
    pub fn without(self, reported: &Usage) -> Usage {
        let rest = |total: Option<u64>, reported: Option<u64>| {
            total.and_then(|total| total.checked_sub(reported.unwrap_or(0)))
        };
        Usage {
            input: rest(self.input, reported.input),
            cached: rest(self.cached, reported.cached),
            output: rest(self.output, reported.output),
            estimated_cost: rest(self.estimated_cost, reported.estimated_cost),
        }
    }
}

/// What an agent may add to its result, or leave behind without one. All of it is optional, and none of it ever reaches the
/// engine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Notes {
    pub feedback: Vec<Feedback>,
    pub judgments: Vec<Classified>,
    pub research: Vec<Research>,
    /// How many items were left out, because they were malformed or more than allowed.
    #[schemars(skip)]
    pub dropped: u32,
}

impl Notes {
    /// Adds what one turn of the attempt says. The limit is for all of them together.
    pub fn add(&mut self, other: Notes, limit: u32) {
        let more = self.feedback.len() + other.feedback.len();
        self.dropped += other.dropped + more.saturating_sub(limit as usize) as u32;
        self.feedback.extend(other.feedback);
        self.feedback.truncate(limit as usize);
        self.judgments.extend(other.judgments);
        self.research.extend(other.research);
    }
}

/// An observation about the process itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    pub category: String,
    pub observation: String,
    pub evidence: Vec<Reference>,
    pub suggestion: Option<String>,
}

/// A judgment that the agent had to make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Classified {
    pub question: String,
    pub category: String,
    /// How software could have answered the question, if it could.
    pub deterministic_check: Option<String>,
}

/// §8. An entry without a source is not valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Research {
    pub question: String,
    pub sources: Vec<Source>,
    pub conclusions: String,
    pub conflicting: Option<String>,
    pub local_verification: Option<String>,
    pub uncertainty: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub location: String,
    pub version: Option<String>,
}
