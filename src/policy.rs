//! Policy decisions that need no knowledge of the run: what an answer means, and who may approve.

use crate::model::*;
use crate::settings::AllowedReason;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Where a finding stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Disposition {
    /// Raised or reopened, and not yet challenged.
    Open,
    /// Challenged without a supported conclusion; needs arbitration.
    Disputed,
    Blocking {
        replan: bool,
    },
    Rejected,
    PreExisting,
    Nonblocking,
    /// Provisionally allowed although uncertainty remains.
    Allowed,
    /// Below the blocking severity; never challenged.
    Minor,
    Fixed,
}

impl Disposition {
    /// Settled without a fix, so later reviews must confirm that the reasons still apply.
    pub fn settled(self) -> bool {
        matches!(
            self,
            Self::Rejected | Self::PreExisting | Self::Nonblocking | Self::Allowed
        )
    }

    /// Later reviews must say something about it.
    pub fn needs_recheck(self) -> bool {
        self.settled() || matches!(self, Self::Open | Self::Disputed | Self::Blocking { .. })
    }
}

/// §7: a supported conclusion settles the finding. Everything else, including an unsupported dismissal, is disputed.
pub fn after_challenge(kind: FindingKind, answer: &Answer) -> Disposition {
    conclude(kind, answer, Choice::Fix).unwrap_or(Disposition::Disputed)
}

/// §8: the arbiter has the last word. The second value says whether the decision is provisional.
pub fn after_arbitration(kind: FindingKind, ruling: &Ruling) -> (Disposition, bool) {
    if let Some(disposition) = conclude(kind, &ruling.answer, ruling.choice) {
        return (disposition, false);
    }
    let disposition = match (ruling.choice, kind) {
        (Choice::Replan, _) => Disposition::Blocking { replan: true },
        (Choice::Proceed, FindingKind::Ordinary) => Disposition::Allowed,
        _ => Disposition::Blocking { replan: false },
    };
    (disposition, true)
}

fn conclude(kind: FindingKind, answer: &Answer, choice: Choice) -> Option<Disposition> {
    if !supported(&answer.evidence) {
        return None;
    }
    match (answer.conclusion, kind) {
        (Conclusion::Confirmed, _) => Some(Disposition::Blocking {
            replan: choice == Choice::Replan,
        }),
        (Conclusion::Refuted, _) => Some(Disposition::Rejected),
        // Lost validation is not excused by being harmless or old: it is refuted, replaced or fixed.
        (_, FindingKind::Validation) | (Conclusion::Uncertain, _) => None,
        (Conclusion::PreExisting, _) => Some(Disposition::PreExisting),
        (Conclusion::Nonblocking, _) => Some(Disposition::Nonblocking),
    }
}

/// Whether arbitration settles a plan objection in the plan's favor. A preference may be overruled; wrong facts, missing
/// requirements and invalid assumptions must be refuted.
pub fn overrules(objection: &Objection, ruling: &PlanRuling) -> bool {
    match ruling {
        PlanRuling::Refuted { evidence } => supported(evidence),
        PlanRuling::Proceed(_) => objection.kind == ObjectionKind::Preference,
        PlanRuling::Reconcile { .. } => false,
    }
}

/// Why a person must approve, or a delegate if they may (§10). No reason means that approval is automatic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ApprovalReason {
    Path(PathReason),
    Flag(Flag),
    /// Lost validation was reported and settled without a fix.
    ValidationDisputed(FindingId),
    ReviewerDisagrees(FindingId),
    /// A blocking finding was allowed provisionally, however reversible the arbiter considers it.
    ProvisionallyAllowed(FindingId),
    /// A provisional decision about the plan whose consequences outlast reverting the code.
    LastingConsequences,
    /// The process explicitly allows candidates that no required check has validated.
    NoRequiredChecks,
    /// A real agent took part, or could have. No configuration changes that.
    RealRuntime,
}

impl ApprovalReason {
    /// Whether this grant covers the reason, independently of the requested action.
    pub fn delegable(&self, allowed: &BTreeSet<AllowedReason>) -> bool {
        match self {
            Self::Path(PathReason::Unclassified) | Self::RealRuntime => true,
            Self::Flag(Flag::BrokenCompatibility) => {
                allowed.contains(&AllowedReason::BrokenCompatibility)
            }
            Self::LastingConsequences => allowed.contains(&AllowedReason::LastingConsequences),
            Self::Path(
                PathReason::HumanPath | PathReason::TrustedFile | PathReason::SharedFile,
            )
            | Self::Flag(Flag::Security | Flag::DataLoss)
            | Self::ReviewerDisagrees(_)
            | Self::ValidationDisputed(_)
            | Self::ProvisionallyAllowed(_)
            | Self::NoRequiredChecks => false,
        }
    }
}

pub fn finding_reason(
    id: FindingId,
    kind: FindingKind,
    disposition: Disposition,
) -> Option<ApprovalReason> {
    match (kind, disposition) {
        (_, Disposition::Allowed) => Some(ApprovalReason::ProvisionallyAllowed(id)),
        (FindingKind::Validation, d) if d.settled() => Some(ApprovalReason::ValidationDisputed(id)),
        _ => None,
    }
}
