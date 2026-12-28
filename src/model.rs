//! The values the engine reasons about. They are plain data: everything here can be stored, compared and digested.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};

/// A digest of content. Run, attempt, time and identifiers are never part of the content (§1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Digest(String);

impl Digest {
    pub fn of<T: Serialize + ?Sized>(content: &T) -> Self {
        Self::of_bytes(&serde_json::to_vec(content).expect("engine values are plain data"))
    }

    pub fn of_bytes(bytes: &[u8]) -> Self {
        Self::finish(Sha256::new_with_prefix(bytes))
    }

    /// The digest of something that may be large, and its length.
    pub fn of_reader(mut reader: impl Read) -> io::Result<(u64, Self)> {
        let (mut hash, mut length) = (Sha256::new(), 0);
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok((length, Self::finish(hash))),
                Ok(count) => {
                    hash.update(&buffer[..count]);
                    length += count as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn finish(hash: Sha256) -> Self {
        Digest(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Reads back what `as_str` returned.
    pub fn parse(text: &str) -> Self {
        Digest(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The obligations of §1. `ORDER` is the only place that defines the workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Stage {
    Plan,
    CheckPlan,
    ArbitratePlan,
    Implement,
    Test,
    Review,
    Challenge,
    Arbitrate,
    Verdict,
    PreMerge,
    Approve,
    Merge,
}

impl Stage {
    pub const ORDER: [Stage; 12] = [
        Stage::Plan,
        Stage::CheckPlan,
        Stage::ArbitratePlan,
        Stage::Implement,
        Stage::Test,
        Stage::Review,
        Stage::Challenge,
        Stage::Arbitrate,
        Stage::Verdict,
        Stage::PreMerge,
        Stage::Approve,
        Stage::Merge,
    ];

    /// The name in the documentation, in scripts and on the command line, such as `check_plan`.
    pub fn name(self) -> String {
        let mut name = String::new();
        for letter in format!("{self:?}").chars() {
            if letter.is_ascii_uppercase() && !name.is_empty() {
                name.push('_');
            }
            name.push(letter.to_ascii_lowercase());
        }
        name
    }
}

/// The trusted snapshot, as far as decisions depend on it. It always comes from the base commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    /// Identifies the whole snapshot. No decision depends on it, only on the parts below.
    pub snapshot: Digest,
    pub base: String,
    pub plan_checker: Digest,
    pub reviewer: Digest,
    pub challenger: Digest,
    pub arbiter: Digest,
    pub checks: BTreeMap<String, Check>,
    pub environment: Digest,
    pub blocking_severity: Severity,
    pub approval_policy: Digest,
    /// Some role is played by a real agent, not only by the mock.
    pub real_runtime: bool,
    pub limits: Limits,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub definition: Digest,
    pub run_on: BTreeSet<Trigger>,
    pub required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Trigger {
    PostImplementation,
    PreMerge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub plan_corrections: u32,
    pub reconciliations: u32,
    pub validation_repairs: u32,
    pub review_rejections: u32,
    pub replans: u32,
    pub refreshes: u32,
    pub stage_attempts: u32,
    pub retries: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            plan_corrections: 2,
            reconciliations: 2,
            validation_repairs: 3,
            review_rejections: 2,
            replans: 2,
            refreshes: 2,
            stage_attempts: 40,
            retries: 2,
        }
    }
}

/// The limits that wait for a person when they are exhausted. The others lead to a replan or to arbitration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Limit {
    Reconciliations,
    Replans,
    Refreshes,
    StageAttempts,
}

impl Limit {
    /// How much a retry adds. A larger grant is a separate, explicit decision.
    pub fn default_grant(self) -> u32 {
        match self {
            Limit::StageAttempts => 5,
            _ => 1,
        }
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    clap::ValueEnum,
    JsonSchema,
)]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

/// A decision under uncertainty (§8). No rule depends on the parts that are optional.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Judgment {
    pub question: String,
    pub selected: String,
    pub confidence: Confidence,
    /// Whether consequences would remain after the code change itself is reverted.
    pub lasting_consequences: bool,
    #[serde(default)]
    pub alternatives: Vec<String>,
    #[serde(default)]
    pub consequences: Option<String>,
    /// How the decision could be reversed later, and at what cost.
    #[serde(default)]
    pub correction: Option<String>,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum Confidence {
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Plan {
    pub content: String,
    /// Set when no reasonable plan is possible without this information.
    pub missing_information: Option<String>,
    pub assumptions: Vec<Judgment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Objection {
    pub kind: ObjectionKind,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ObjectionKind {
    WrongFact,
    MissingRequirement,
    InvalidAssumption,
    /// The only kind that arbitration may overrule without refuting it.
    Preference,
}

/// The arbiter's answer to the plan checker's objections, one ruling per objection and in the same order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanArbitration {
    pub rulings: Vec<PlanRuling>,
    /// Set when the arbiter finds that no viable approach exists without this information.
    pub missing_information: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum PlanRuling {
    Refuted { evidence: Vec<Reference> },
    Reconcile { instruction: String },
    Proceed(Judgment),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub commit: String,
    /// Changed tests and shared files, with a digest of each change. The reviewer must assess every one (§7, §9).
    pub inventory: BTreeMap<String, Digest>,
    /// Why the changed paths need a person. Empty only if every path is eligible for automatic approval (§10).
    pub path_reasons: BTreeSet<PathReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PathReason {
    Unclassified,
    HumanPath,
    TrustedFile,
    SharedFile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckStatus {
    Passed,
    Failed,
    /// Neither: a missing command, a timeout, a skipped check. The reason says which.
    NoResult(String),
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub struct FindingId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    pub summary: String,
    /// What goes wrong because of it, and when.
    #[serde(default)]
    pub behavior: Option<String>,
    /// Where it is, and what shows it.
    #[serde(default)]
    pub evidence: Vec<Reference>,
}

/// When and how to resolve a finding if it does not block this change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FollowUp {
    pub when: String,
    pub action: String,
}

/// A finding as a review reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Raised {
    /// Required even if a challenger decides later that this does not block, but only where the operator enabled focused
    /// rechecks.
    #[serde(default)]
    pub follow_up: Option<FollowUp>,
    /// What is new and what acting on it now gains. Only counts where the operator enabled focused rechecks.
    #[serde(default)]
    pub value: Option<String>,
    pub finding: Finding,
    /// Has to be said as soon as there are earlier findings. Whether two texts mean the same defect is a judgment, which
    /// is not made by comparing them.
    #[serde(default)]
    pub relation: Option<Relation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Relation {
    New,
    /// The same defect as this earlier finding, whatever words describe it now.
    Continues(FindingId),
    /// Another defect, which came with an attempt to fix this earlier one.
    CausedByFixOf(FindingId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum FindingKind {
    Ordinary,
    /// Lost or weakened validation. It always blocks and cannot be allowed provisionally (§8).
    Validation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub findings: Vec<Raised>,
    pub assessments: BTreeMap<String, Assessment>,
    /// One answer for every earlier finding that is open or was settled without a fix, unless it is raised again.
    pub rechecks: BTreeMap<FindingId, Recheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Assessment {
    Sound,
    /// What it validated is now validated elsewhere, by at least one check that passed on this candidate.
    Equivalent(Vec<Reference>),
    ValidationLost(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Recheck {
    Fixed {
        evidence: Vec<Reference>,
    },
    /// An open finding is still there, or the assumptions behind a settled one still apply.
    Holds {
        evidence: Vec<Reference>,
    },
    /// Something relevant to a settled finding changed.
    Reopened {
        /// What is new and what acting on it now gains. Only counts where the operator enabled focused rechecks.
        #[serde(default)]
        value: Option<String>,
        evidence: Vec<Reference>,
    },
}

/// What the challenger, and then the arbiter, concludes about a finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Answer {
    pub conclusion: Conclusion,
    pub evidence: Vec<Reference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Conclusion {
    Confirmed,
    Refuted,
    PreExisting,
    Nonblocking,
    /// The evidence conflicts or is insufficient. Failing to confirm a finding does not refute it.
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Ruling {
    pub answer: Answer,
    /// Used when the answer leaves room for it: a remedy, or how to continue under uncertainty.
    pub choice: Choice,
    pub judgment: Judgment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Choice {
    Fix,
    Proceed,
    Replan,
}

/// A risk that a person has to authorize. Ordinary risks belong in plans and reviews, not here (§10).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum Flag {
    Security,
    DataLoss,
    BrokenCompatibility,
}

/// Points to what supports a conclusion. The engine only gets to see references whose target was found. The others arrive
/// as `Unresolved`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Reference {
    File {
        /// As Git writes it, in the examined commit or in the base.
        path: String,
        /// First and last line.
        #[schemars(with = "Option<[u32; 2]>")]
        lines: Option<(u32, u32)>,
    },
    /// Contained in the examined commit.
    Commit(String),
    /// The result of a check of the process in this attempt. What a participant runs is no check.
    Check { name: String, attempt: u32 },
    /// A completed attempt of this run.
    Attempt(u32),
    #[schemars(skip)]
    Artifact(Digest),
    /// An explanation. It supports nothing by itself, because nobody can look it up.
    Text(String),
    /// A reference that does not lead anywhere, and why.
    #[schemars(skip)]
    Unresolved {
        claimed: Box<Reference>,
        reason: String,
    },
}

/// Evidence needs at least one reference that can be followed. Whether it proves the point is for the next participant.
pub fn supported(evidence: &[Reference]) -> bool {
    let followed = |r: &Reference| !matches!(r, Reference::Text(_) | Reference::Unresolved { .. });
    evidence.iter().any(followed)
}
