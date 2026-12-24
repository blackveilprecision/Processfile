//! The values the engine reasons about. They are plain data: everything here can be stored, compared and digested.

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// A digest of content. Run, attempt, time and identifiers are never part of the content (§1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Digest(String);

impl Digest {
    pub fn of<T: Serialize + ?Sized>(content: &T) -> Self {
        let bytes = serde_json::to_vec(content).expect("engine values are plain data");
        Digest(
            Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        )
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
}

/// The trusted snapshot, as far as decisions depend on it. It always comes from the base commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub base: String,
    pub plan_checker: Digest,
    pub reviewer: Digest,
    pub challenger: Digest,
    pub arbiter: Digest,
    pub checks: BTreeMap<String, Check>,
    pub environment: Digest,
    pub blocking_severity: Severity,
    pub approval_policy: Digest,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

/// The part of a decision record (§8) that the engine itself needs. The full record belongs to the stored artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judgment {
    pub question: String,
    pub selected: String,
    pub confidence: Confidence,
    /// Whether consequences would remain after the code change itself is reverted.
    pub lasting_consequences: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Confidence {
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub content: String,
    /// Set when no reasonable plan is possible without this information.
    pub missing_information: Option<String>,
    pub assumptions: Vec<Judgment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Objection {
    pub kind: ObjectionKind,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectionKind {
    WrongFact,
    MissingRequirement,
    InvalidAssumption,
    /// The only kind that arbitration may overrule without refuting it.
    Preference,
}

/// The arbiter's answer to the plan checker's objections, one ruling per objection and in the same order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanArbitration {
    pub rulings: Vec<PlanRuling>,
    /// Set when the arbiter finds that no viable approach exists without this information.
    pub missing_information: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanRuling {
    Refuted { evidence: Vec<String> },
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FindingId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FindingKind {
    Ordinary,
    /// Lost or weakened validation. It always blocks and cannot be allowed provisionally (§8).
    Validation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub findings: Vec<Finding>,
    pub assessments: BTreeMap<String, Assessment>,
    /// One answer for every earlier finding that is open or was settled without a fix.
    pub rechecks: BTreeMap<FindingId, Recheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Assessment {
    Sound,
    ValidationLost(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Recheck {
    Fixed {
        evidence: Vec<String>,
    },
    /// An open finding is still there, or the assumptions behind a settled one still apply.
    Holds {
        evidence: Vec<String>,
    },
    /// Something relevant to a settled finding changed.
    Reopened {
        evidence: Vec<String>,
    },
}

/// What the challenger, and then the arbiter, concludes about a finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub conclusion: Conclusion,
    pub evidence: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Conclusion {
    Confirmed,
    Refuted,
    PreExisting,
    Nonblocking,
    /// The evidence conflicts or is insufficient. Failing to confirm a finding does not refute it.
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ruling {
    pub answer: Answer,
    /// Used when the answer leaves room for it: a remedy, or how to continue under uncertainty.
    pub choice: Choice,
    pub judgment: Judgment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Choice {
    Fix,
    Proceed,
    Replan,
}

/// A risk that always needs human approval. Ordinary risks belong in plans and reviews, not here (§10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Flag {
    Security,
    DataLoss,
    BrokenCompatibility,
}

/// Evidence needs at least one reference that says something.
pub fn supported(evidence: &[String]) -> bool {
    evidence.iter().any(|e| !e.trim().is_empty())
}
