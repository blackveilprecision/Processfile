//! The state machine of one run: find the first obligation without valid, acceptable evidence (§1).
//!
//! `Run::next` says what to do and `Run::apply` records what happened. Both depend only on the run itself, so the same
//! events always lead to the same state.
//!
//! An attempt is recorded as started before anything outside happens, and its outcome is judged by that record. The
//! caller must therefore store the run after `Event::Started` and before it launches the work.

use crate::model::*;
use crate::policy::{self, ApprovalReason, Disposition};
use crate::settings::{Authorization, Grant, Permission};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What a piece of evidence was based on (§1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Input {
    Task,
    Plan,
    Base,
    Candidate,
    Definition,
    Checks,
    Environment,
    Inventory,
    BlockingSeverity,
    Findings,
    Answers,
    Policy,
    Evidence,
}

/// The version of the decision rules. Raise it with every change that could make recorded events lead to other decisions,
/// so that a run is only replayed by the rules that it was decided by.
pub const RULES: u32 = 12;

pub type Inputs = BTreeMap<Input, Digest>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageResult {
    Plan(Plan),
    CheckPlan(Vec<Objection>),
    ArbitratePlan(PlanArbitration),
    Implement(Candidate),
    Test(BTreeMap<String, CheckStatus>),
    Review(Review),
    Challenge(BTreeMap<FindingId, Answer>),
    Arbitrate(BTreeMap<FindingId, Ruling>),
    Verdict(Verdict),
    PreMerge(BTreeMap<String, CheckStatus>),
    Approve(Approval),
    Merge(MergeResult),
}

impl StageResult {
    pub fn stage(&self) -> Stage {
        match self {
            Self::Plan(_) => Stage::Plan,
            Self::CheckPlan(_) => Stage::CheckPlan,
            Self::ArbitratePlan(_) => Stage::ArbitratePlan,
            Self::Implement(_) => Stage::Implement,
            Self::Test(_) => Stage::Test,
            Self::Review(_) => Stage::Review,
            Self::Challenge(_) => Stage::Challenge,
            Self::Arbitrate(_) => Stage::Arbitrate,
            Self::Verdict(_) => Stage::Verdict,
            Self::PreMerge(_) => Stage::PreMerge,
            Self::Approve(_) => Stage::Approve,
            Self::Merge(_) => Stage::Merge,
        }
    }

    /// All evidence that a participant named for what it concludes.
    pub fn evidence_mut(&mut self) -> Vec<&mut Vec<Reference>> {
        match self {
            Self::ArbitratePlan(arbitration) => {
                let rulings = arbitration.rulings.iter_mut();
                let evidence = rulings.filter_map(|ruling| match ruling {
                    PlanRuling::Refuted { evidence } => Some(evidence),
                    PlanRuling::Reconcile { .. } | PlanRuling::Proceed(_) => None,
                });
                evidence.collect()
            }
            Self::Review(review) => {
                let raised = review.findings.iter_mut();
                let raised = raised.map(|raised| &mut raised.finding.evidence);
                let assessed = review.assessments.values_mut();
                let assessed = assessed.filter_map(|assessment| match assessment {
                    Assessment::Equivalent(evidence) => Some(evidence),
                    Assessment::Sound | Assessment::ValidationLost(_) => None,
                });
                let rechecks = review.rechecks.values_mut().map(|recheck| match recheck {
                    Recheck::Fixed { evidence }
                    | Recheck::Holds { evidence }
                    | Recheck::Reopened { evidence, .. } => evidence,
                });
                raised.chain(assessed).chain(rechecks).collect()
            }
            Self::Challenge(answers) => answers.values_mut().map(|a| &mut a.evidence).collect(),
            Self::Arbitrate(rulings) => {
                let rulings = rulings.values_mut();
                rulings.map(|r| &mut r.answer.evidence).collect()
            }
            Self::Plan(_)
            | Self::CheckPlan(_)
            | Self::Implement(_)
            | Self::Test(_)
            | Self::Verdict(_)
            | Self::PreMerge(_)
            | Self::Approve(_)
            | Self::Merge(_) => Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Pass,
    Fix,
    Replan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    #[serde(flatten)]
    pub by: ApprovedBy,
    pub reasons: BTreeSet<ApprovalReason>,
}

/// Programs that know no delegates find no `by_person` then, and refuse the run instead of misreading it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovedBy {
    /// If not, policy needed nobody.
    ByPerson(bool),
    ByDelegate(Box<Grant>),
    ByAuthorizedDelegate {
        grant: Box<Grant>,
        authorization: Box<Authorization>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeResult {
    Merged(String),
    /// The target no longer equals the base. Nothing was merged.
    TargetMoved,
    /// It cannot be established whether the target was moved.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub stage: Stage,
    pub attempt: u32,
    /// The latest request for this stage that the attempt knew about.
    pub answers: u32,
    pub inputs: Inputs,
    pub result: StageResult,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Validity {
    Missing,
    Valid,
    /// These inputs changed.
    Stale(Vec<Input>),
    /// A newer request for the stage has this number.
    Superseded(u32),
}

/// An explicit demand to repeat a stage. It supersedes the stage's older evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub number: u32,
    pub stage: Stage,
    pub cause: Cause,
    /// The evidence that led to it, as a position in `Run::evidence`. A person's request has none.
    pub evidence: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cause {
    PlanRejected,
    Reconcile,
    /// These required checks failed. Checks without a result are not the implementer's to fix.
    ChecksFailed {
        stage: Stage,
        checks: Vec<String>,
    },
    /// Required checks of this stage gave no result, and the run was resumed.
    ChecksWithoutResult(Stage),
    Findings,
    /// Checks do not pass any more that earlier answers rely on.
    EvidenceLost {
        /// Changed items for which no check passes any more that was named as a replacement.
        items: Vec<String>,
        /// Closed findings.
        findings: Vec<FindingId>,
    },
    /// Reconciliation failed, so the plan needs a different approach.
    Alternative,
    /// Git could not merge the new base into the candidate by itself, because of these files. The next candidate has to
    /// contain both.
    BaseConflict {
        base: String,
        /// The candidate that conflicts with it.
        candidate: String,
        paths: BTreeSet<String>,
    },
    Person(String),
    /// A separate cause makes older programs refuse the stored state.
    Delegated {
        grant: Grant,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedFinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<Held>,
    /// All citations survive later changes of basis, including arbitration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cited: Vec<Reference>,
    /// As it was first raised.
    pub finding: Finding,
    /// Every other form in which it was raised later.
    pub restated: Vec<Finding>,
    /// The changed test or shared file whose assessment led to it.
    pub item: Option<String>,
    /// The earlier finding whose fix introduced it.
    pub caused_by: Option<FindingId>,
    pub raised_in: String,
    pub disposition: Disposition,
    /// It was at or above the blocking severity at some time, so it is never minor again, even if the target allows more
    /// later. Only an answer with evidence settles it.
    pub serious: bool,
    /// The evidence behind the disposition.
    pub basis: Vec<Reference>,
    /// The checks among the evidence that closed it. If one ceases to pass, a review has to consider the finding again.
    pub relies_on: BTreeSet<String>,
    /// Every time it was reopened. New evidence makes it a new question for the challenger.
    pub reopened: Vec<Reopening>,
    /// The last commit on which a reviewer saw it.
    pub seen_in: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reopening {
    /// The commit on which it was seen again, or last if the target became stricter.
    pub seen_in: String,
    /// Where it stood until then, and why.
    pub disposition: Disposition,
    pub basis: Vec<Reference>,
    pub reason: Vec<Reference>,
}

/// A repetition without new grounds (#53), reserved for a person. It changes neither disposition nor severity, and its
/// severity never enters forms().
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub commit: String,
    /// `None` for a held `Reopened` answer.
    pub raised: Option<Finding>,
    pub evidence: Vec<Reference>,
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUp>,
    /// The commit on which a challenge, an accepted fix or a supported confirmation resolved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_in: Option<String>,
}

impl TrackedFinding {
    fn cite(&mut self, evidence: &[Reference]) {
        for reference in evidence {
            if !self.cited.contains(reference) {
                self.cited.push(reference.clone());
            }
        }
    }

    /// A reviewer repeated it without new grounds, and no person has decided about that yet.
    pub fn disagrees(&self) -> bool {
        self.held.iter().any(|held| held.resolved_in.is_none())
    }

    fn resolve_held(&mut self, commit: &str) {
        for held in self.held.iter_mut().filter(|h| h.resolved_in.is_none()) {
            held.resolved_in = Some(commit.into());
        }
    }

    fn hold(&mut self, held: Held) {
        self.seen_in.clone_from(&held.commit);
        self.cite(&held.evidence);
        if !self.held.contains(&held) {
            self.held.push(held);
        }
    }

    /// Nothing has to be done about it, because it was fixed or settled.
    fn closed(&self) -> bool {
        self.disposition.settled() || self.disposition == Disposition::Fixed
    }

    fn forms(&self) -> impl Iterator<Item = &Finding> {
        [&self.finding].into_iter().chain(&self.restated)
    }

    /// Other words never make a finding less severe.
    pub fn severity(&self) -> Severity {
        self.forms()
            .map(|form| form.severity)
            .max()
            .unwrap_or(self.finding.severity)
    }

    pub fn kind(&self) -> FindingKind {
        if self.forms().any(|f| f.kind == FindingKind::Validation) {
            FindingKind::Validation
        } else {
            FindingKind::Ordinary
        }
    }

    /// Where it stands before anybody has challenged it.
    fn unchallenged(&mut self, blocking: Severity) -> Disposition {
        self.serious |= self.kind() == FindingKind::Validation || self.severity() >= blocking;
        if self.serious {
            Disposition::Open
        } else {
            Disposition::Minor
        }
    }

    /// The blocking severity may have changed. What was minor only because of the earlier one has to be answered now.
    fn weigh_again(&mut self, blocking: Severity) {
        if self.disposition != Disposition::Minor
            || self.unchallenged(blocking) == Disposition::Minor
        {
            return;
        }
        let reason = Reference::Text(format!("the blocking severity is {blocking:?} now"));
        self.reopen(self.seen_in.clone(), vec![reason]);
        self.disposition = Disposition::Open;
    }

    fn reopen(&mut self, seen_in: String, reason: Vec<Reference>) {
        self.reopened.push(Reopening {
            seen_in,
            disposition: self.disposition,
            basis: std::mem::replace(&mut self.basis, reason.clone()),
            reason,
        });
        self.relies_on.clear();
    }

    /// What a challenger or arbiter concluded. Only a decision that closes the finding relies on anything.
    fn settle(&mut self, to: Disposition, basis: Vec<Reference>, relies_on: BTreeSet<String>) {
        self.disposition = to;
        self.basis = basis;
        self.relies_on = match to.settled() {
            true => relies_on,
            false => BTreeSet::new(),
        };
    }

    /// A reviewer saw it again. If it was settled or fixed, only a reason opens it again.
    fn seen(&mut self, commit: &str, reopen: Option<Vec<Reference>>, blocking: Severity) {
        self.seen_in = commit.into();
        if let Some(reason) = reopen.filter(|_| self.closed()) {
            self.reopen(commit.into(), reason);
            self.disposition = self.unchallenged(blocking);
        } else if matches!(self.disposition, Disposition::Disputed | Disposition::Minor) {
            self.disposition = self.unchallenged(blocking);
        }
    }

    fn restate(&mut self, finding: Finding) {
        if !self.forms().any(|form| *form == finding) {
            self.restated.push(finding);
        }
    }
}

/// A decision made under remaining uncertainty. Entries are never changed or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionalDecision {
    pub subject: Subject,
    pub candidate: Option<String>,
    pub judgment: Judgment,
    /// What was known when it was made.
    pub evidence: Vec<Reference>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Subject {
    /// An assumption or an overruled objection of the plan with this digest.
    Plan(Digest),
    Finding(FindingId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Running,
    Paused { stage: Stage, reason: PauseReason },
    AwaitingHuman(Wait),
    Completed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauseReason {
    Capacity(String),
    UsageLimited { resets_at: Option<String> },
    Blocked(String),
    RetriesExhausted(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wait {
    Approval(BTreeSet<ApprovalReason>),
    MissingInformation(String),
    /// Neither reconciliation nor an alternative plan settled these points.
    PlanDeadlock(Vec<String>),
    Limit(Limit),
    /// Looking at the target did not show whether the merge happened.
    UnknownMergeOutcome,
}

/// One attempt to carry out. The run keeps it while it is under way, so that the outcome is judged by the inputs it was
/// really based on, even if a person asks for something else meanwhile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub stage: Stage,
    pub attempt: u32,
    pub answers: u32,
    pub inputs: Inputs,
    /// For a focused review, the commit reviewed last. `None` means that the whole change is in scope.
    pub since: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Report `Event::Started`, store the run, and carry out the attempt.
    Run(Work),
    /// This attempt is under way. Report its end with `Event::Finished`, but not before its processes are gone.
    Await(Work),
    /// Read the target branch and report `Event::TargetRead`, or `Event::NotRefreshed` if there is no such branch.
    ReadTarget { evidence: Digest },
    /// Resolve the process of the latest target, merge that into the candidate, and report `Event::Refreshed` or
    /// `Event::NotRefreshed`.
    Refresh { evidence: Digest },
    /// Find out whether this merge attempt changed the target and report `Event::MergeChecked`.
    CheckMerge { attempt: u32 },
    /// Nothing until the status changes.
    Wait,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum End {
    NoCapacity(String),
    Completed(StageResult),
    /// Malformed or unfinished output.
    Incomplete(String),
    Interrupted,
    /// Nothing was changed.
    FailedToStart(String),
    UsageLimited {
        resets_at: Option<String>,
    },
    /// Nothing that counts was changed, and nobody knows that another attempt would help before a person has looked at it.
    Blocked(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// The attempt that `Next::Run` asked for is about to start.
    Started(Work),
    Finished {
        attempt: u32,
        end: End,
        /// What the attempt says a person has to authorize, whether or not it came to a usable end.
        flags: BTreeSet<Flag>,
    },
    TargetRead {
        evidence: Digest,
        moved: bool,
    },
    Refreshed {
        evidence: Digest,
        process: Box<Process>,
        outcome: Refresh,
    },
    /// The base stays what it was, because of this problem of the target, or because the target is there again.
    NotRefreshed {
        evidence: Digest,
        problem: Option<String>,
    },
    MergeChecked {
        attempt: u32,
        found: MergeFound,
    },
    /// Continues a paused run.
    Resumed {
        at: DecisionPoint,
    },
    /// A person's decision.
    Decided {
        at: DecisionPoint,
        action: Action,
    },
    Authorized(Box<Authorization>),
    DelegatedAuthorized {
        at: Box<DecisionPoint>,
        grant: Grant,
        tree: String,
    },
    /// A delegate approved the merge in a person's place. Whether the grant exists is for the store to check.
    Delegated {
        at: Box<DecisionPoint>,
        grant: Grant,
    },
    /// Older programs must refuse replay, never read this as an approval.
    DelegatedFix {
        at: Box<DecisionPoint>,
        grant: Grant,
        message: String,
    },
}

/// What came of merging a new base into the candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refresh {
    Merged(Candidate),
    /// The candidate is still the earlier one, and these files need an implementer.
    Conflicts(BTreeSet<String>),
}

/// What a person saw when they gave a command. The command is accepted for exactly this and nothing else: not for another
/// run that is in the same situation, and not for a later wait in view of the same evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionPoint {
    pub run: String,
    pub revision: u32,
    pub evidence: Digest,
    /// What the run was waiting for.
    pub status: Status,
}

impl DecisionPoint {
    /// A short form for people to copy.
    pub fn id(&self) -> String {
        Digest::of(self).as_str()[..12].into()
    }

    pub fn id_for_authorized(&self, grant: &Grant, authorization: &Authorization) -> String {
        Digest::of(&(self, grant, authorization)).as_str()[..12].into()
    }

    /// The same for a delegate, who decides by this grant and no other.
    pub fn id_for(&self, grant: &Grant) -> String {
        Digest::of(&(self, grant)).as_str()[..12].into()
    }
}

/// What the target shows about a merge attempt whose outcome was not reported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeFound {
    Merged(String),
    /// Nothing was merged, and the next attempt may. The target equals the base, or is gone, which that attempt reports.
    NotMerged,
    /// The target changed, but not through this merge.
    TargetMoved,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Approve,
    Fix(String),
    Replan(String),
    /// Repeat this stage. Plans and candidates are repeated with `Replan` and `Fix`.
    Repeat(Stage, String),
    /// Grant a little more of the exhausted limit, or look again for the outcome of the merge.
    Retry,
    /// What became of the merge, as the person knows it. It counts if looking again does not show it either.
    Merged(bool),
    /// Stops the run. If a merge may have happened, that is established first.
    Cancel,
}

/// Why an event was not accepted. The run is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    WrongRun,
    /// No attempt with this number was started.
    NotIssued,
    /// The end of this attempt is already recorded.
    Duplicate,
    /// The result belongs to another stage than the attempt.
    WrongStage,
    /// Based on evidence that is no longer current.
    Stale,
    /// The command does not answer the current wait or pause, but was made before it, or for one that was answered.
    Answered,
    /// The run does not wait for anything that a retry could change.
    NothingToRetry,
    /// Something here asks for approval this grant does not let a delegate give.
    OnlyByPerson,
    NotPermitted,
    NoMessage,
    NotApplicable,
}

/// What is known about an attempt, for example after a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum AttemptState {
    NotIssued,
    /// Recorded as started, and possibly launched. Its end was not reported yet.
    UnderWay {
        /// A newer request or decision has overtaken it, so that its result will decide nothing.
        superseded: bool,
    },
    /// A merge that ended without showing whether it changed the target.
    Unclear,
    /// Ended with a result. Only valid evidence counts.
    Completed(Validity),
    /// Ended without a usable result.
    Ended,
}

/// How much of a limit was configured, how much was added by a person, and how much was used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    pub configured: u32,
    pub granted: u32,
    pub used: u32,
}

impl Allowance {
    fn exhausted(self) -> bool {
        self.used >= self.configured.saturating_add(self.granted)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Counters {
    pub plan_corrections: u32,
    pub reconciliations: u32,
    pub test_repairs: u32,
    pub pre_merge_repairs: u32,
    pub review_rejections: u32,
    pub replans: u32,
    /// Refreshes since a current candidate was last presented to a person.
    pub refreshes_in_a_row: u32,
    /// Attempts that ran to an end, against the lifetime limit.
    pub attempts: u32,
    /// Attempts cut short from outside. They use up no limit.
    pub interruptions: u32,
    pub failures_in_a_row: u32,
    /// Attempts cut short without a result in between. Nobody's work has failed then, so they are bounded by themselves, as
    /// strictly as failures.
    #[serde(default)]
    pub interruptions_in_a_row: u32,
    /// All refreshes, for measurement only.
    pub refreshes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Reviewed {
    answers: u32,
    plan: Digest,
    base: String,
    commit: String,
    inventory: BTreeMap<String, Digest>,
    /// The checks that replace what an item validated. Its assessment counts only as long as one of them passes. The item
    /// may have disappeared with an earlier base, and then stays here until it is assessed differently or is back.
    replacements: BTreeMap<String, BTreeSet<String>>,
    /// What had disappeared with a base at some review. Even if it comes back, removing it again does not take a change
    /// back, because the base does not have what was changed.
    gone: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authorization: Option<Authorization>,
    id: String,
    task: Digest,
    process: Process,
    /// This process or an earlier one of the run has a role for a real agent. It stays so, whatever became of the attempts.
    real_runtime: bool,
    /// Focused rechecks (#53), as the machine settings said when the run was created. Off, the rules are those before #53.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    focused_rechecks: bool,
    status: Status,
    candidate: Option<Candidate>,
    evidence: Vec<Evidence>,
    requests: Vec<Request>,
    findings: BTreeMap<FindingId, TrackedFinding>,
    /// The findings that the current review leaves to the challenger.
    challenged: Vec<FindingId>,
    decisions: Vec<ProvisionalDecision>,
    flags: BTreeSet<Flag>,
    counters: Counters,
    /// Why attempts ended without a usable result, by number. Whoever repeats the work can learn from it.
    failures: BTreeMap<u32, String>,
    /// The number of the last attempt that was started.
    issued: u32,
    /// The attempt that is under way. There is never more than one.
    under_way: Option<Work>,
    /// A merge attempt that ended without showing whether it changed the target. Nothing else happens until that is known.
    unclear_merge: Option<Work>,
    /// Whether that merge happened, according to a person.
    told: Option<bool>,
    /// Stop as soon as it is known that the last merge attempt did not succeed.
    cancelled: bool,
    /// Rises whenever the run starts to wait or pause, and with every accepted command.
    revision: u32,
    granted: BTreeMap<Limit, u32>,
    /// The current plan is, or replaces, the alternative that followed a failed reconciliation.
    alternative: bool,
    reviewed: Option<Reviewed>,
    /// The commit whose rejection led to the last replan.
    replanned_for: Option<String>,
    target_moved: bool,
    /// The evidence for which the target was last found unmoved.
    target_read_for: Option<Digest>,
}

impl Run {
    pub fn new(id: &str, task: &str, process: Process) -> Self {
        Self::created(id, task, process, false)
    }

    /// A new run, with focused rechecks (#53) on or off for its whole life.
    pub fn created(id: &str, task: &str, process: Process, focused_rechecks: bool) -> Self {
        let mut run = Run {
            authorization: None,
            id: id.into(),
            task: Digest::of(task),
            real_runtime: process.real_runtime,
            focused_rechecks,
            process,
            status: Status::Running,
            candidate: None,
            evidence: Vec::new(),
            requests: Vec::new(),
            findings: BTreeMap::new(),
            challenged: Vec::new(),
            decisions: Vec::new(),
            flags: BTreeSet::new(),
            counters: Counters::default(),
            failures: BTreeMap::new(),
            issued: 0,
            under_way: None,
            unclear_merge: None,
            told: None,
            cancelled: false,
            revision: 0,
            granted: BTreeMap::new(),
            alternative: false,
            reviewed: None,
            replanned_for: None,
            target_moved: false,
            target_read_for: None,
        };
        run.advance();
        run.revision += u32::from(run.waits());
        run
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn task(&self) -> &Digest {
        &self.task
    }

    pub fn process(&self) -> &Process {
        &self.process
    }

    /// Whether focused rechecks (#53) were enabled when the run was created.
    pub fn focused_rechecks(&self) -> bool {
        self.focused_rechecks
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn authorization(&self) -> Option<&Authorization> {
        self.authorization.as_ref()
    }

    /// Evidence is append-only. Even an approval superseded by a later review consumed the entry.
    pub fn authorization_used(&self) -> bool {
        self.evidence.iter().any(|e| {
            matches!(
                &e.result,
                StageResult::Approve(Approval {
                    by: ApprovedBy::ByAuthorizedDelegate { .. },
                    ..
                })
            )
        })
    }

    pub fn awaits_trusted_approval(&self) -> bool {
        matches!(
            &self.status,
            Status::AwaitingHuman(Wait::Approval(reasons))
                if reasons.contains(&ApprovalReason::Path(PathReason::TrustedFile))
        )
    }

    pub fn candidate(&self) -> Option<&Candidate> {
        self.candidate.as_ref()
    }

    pub fn evidence(&self) -> &[Evidence] {
        &self.evidence
    }

    pub fn requests(&self) -> &[Request] {
        &self.requests
    }

    /// The latest evidence of a stage, whether or not it is still valid.
    pub fn latest(&self, stage: Stage) -> Option<&Evidence> {
        self.evidence.iter().rev().find(|e| e.stage == stage)
    }

    pub fn findings(&self) -> &BTreeMap<FindingId, TrackedFinding> {
        &self.findings
    }

    pub fn decisions(&self) -> &[ProvisionalDecision] {
        &self.decisions
    }

    pub fn failures(&self) -> &BTreeMap<u32, String> {
        &self.failures
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    pub fn allowance(&self, limit: Limit) -> Allowance {
        let limits = &self.process.limits;
        let (configured, used) = match limit {
            Limit::Reconciliations => (limits.reconciliations, self.counters.reconciliations),
            Limit::Replans => (limits.replans, self.counters.replans),
            Limit::Refreshes => (limits.refreshes, self.counters.refreshes_in_a_row),
            Limit::StageAttempts => (limits.stage_attempts, self.counters.attempts),
        };
        Allowance {
            configured,
            granted: self.granted.get(&limit).copied().unwrap_or(0),
            used,
        }
    }

    /// Identifies the wait or pause that a command answers. The same evidence can lead to the same wait more than once, for
    /// example when granted attempts are used up without a result, so `evidence_id` cannot tell one wait from the next.
    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// What a command has to name to be accepted now.
    pub fn decision_point(&self) -> DecisionPoint {
        DecisionPoint {
            run: self.id.clone(),
            revision: self.revision,
            evidence: self.evidence_id(),
            status: self.status.clone(),
        }
    }

    /// The attempt that was started and has not been reported as ended.
    pub fn under_way(&self) -> Option<&Work> {
        self.under_way.as_ref()
    }

    /// The merge attempt that `Next::CheckMerge` asks about.
    pub fn unclear_merge(&self) -> Option<&Work> {
        self.unclear_merge.as_ref()
    }

    /// What a person says about that attempt.
    pub fn told(&self) -> Option<bool> {
        self.told
    }

    /// Whether a person has cancelled the run. It may still have to find out what became of a merge.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn attempt(&self, number: u32) -> AttemptState {
        let is = |work: &Option<Work>| work.as_ref().is_some_and(|w| w.attempt == number);
        if number == 0 || number > self.issued {
            AttemptState::NotIssued
        } else if let Some(work) = self.under_way.as_ref().filter(|w| w.attempt == number) {
            AttemptState::UnderWay {
                superseded: self.status == Status::Stopped || !self.is_current(work),
            }
        } else if is(&self.unclear_merge) {
            AttemptState::Unclear
        } else {
            match self.evidence.iter().rposition(|e| e.attempt == number) {
                Some(position) => AttemptState::Completed(self.validity_of(position)),
                None => AttemptState::Ended,
            }
        }
    }

    /// Identifies the evidence a person decides on. It changes whenever any of that evidence does.
    pub fn evidence_id(&self) -> Digest {
        Digest::of(&(self.approval_inputs(), &self.requests))
    }

    /// The validity of a stage's latest evidence, with the reason if it is not valid.
    pub fn validity(&self, stage: Stage) -> Validity {
        match self.evidence.iter().rposition(|e| e.stage == stage) {
            Some(position) => self.validity_of(position),
            None => Validity::Missing,
        }
    }

    fn validity_of(&self, position: usize) -> Validity {
        let evidence = &self.evidence[position];
        let stage = evidence.stage;
        let request = self.latest_request(stage);
        if evidence.answers < request {
            return Validity::Superseded(request);
        }
        let current = self.inputs(stage);
        let changed: Vec<Input> = current
            .iter()
            .filter(|(input, digest)| evidence.inputs.get(input) != Some(digest))
            .map(|(input, _)| *input)
            .collect();
        if changed.is_empty() {
            Validity::Valid
        } else {
            Validity::Stale(changed)
        }
    }

    pub fn next(&self) -> Next {
        if self.status != Status::Running {
            return Next::Wait;
        }
        if let Some(work) = &self.under_way {
            return Next::Await(work.clone());
        }
        if let Some(work) = &self.unclear_merge {
            return Next::CheckMerge {
                attempt: work.attempt,
            };
        }
        let Some(stage) = self.first_unmet() else {
            return Next::Wait;
        };
        if stage >= Stage::PreMerge && self.target_moved {
            return Next::Refresh {
                evidence: self.evidence_id(),
            };
        }
        if self.target_unread(stage) {
            return Next::ReadTarget {
                evidence: self.evidence_id(),
            };
        }
        Next::Run(Work {
            stage,
            attempt: self.issued + 1,
            answers: self.latest_request(stage),
            inputs: self.inputs(stage),
            since: self
                .focused_since(stage)
                .map(|reviewed| reviewed.commit.clone()),
        })
    }

    /// Records an event that was reported for the run with this identifier.
    pub fn apply(&mut self, run: &str, event: Event) -> Result<(), Refused> {
        if run != self.id {
            return Err(Refused::WrongRun);
        }
        let ended = matches!(self.status, Status::Completed | Status::Stopped);
        if ended && !matches!(event, Event::Finished { .. }) {
            return Err(Refused::NotApplicable);
        }
        let command = matches!(
            event,
            Event::Resumed { .. }
                | Event::Decided { .. }
                | Event::Authorized(_)
                | Event::DelegatedAuthorized { .. }
                | Event::Delegated { .. }
                | Event::DelegatedFix { .. }
        );
        match event {
            Event::Started(work) => {
                if self.next() != Next::Run(work.clone()) {
                    return Err(Refused::Stale);
                }
                self.issued = work.attempt;
                self.under_way = Some(work);
            }
            Event::Finished {
                attempt,
                end,
                flags,
            } => self.finish(attempt, end, flags)?,
            Event::TargetRead { evidence, moved } => {
                self.expect(&evidence, |evidence| Next::ReadTarget { evidence })?;
                self.target_moved = moved;
                self.target_read_for = Some(evidence);
            }
            Event::Refreshed {
                evidence,
                process,
                outcome,
            } => {
                self.expect(&evidence, |evidence| Next::Refresh { evidence })?;
                self.process = *process;
                self.real_runtime |= self.process.real_runtime;
                for tracked in self.findings.values_mut() {
                    tracked.weigh_again(self.process.blocking_severity);
                }
                match outcome {
                    Refresh::Merged(candidate) => self.candidate = Some(candidate),
                    Refresh::Conflicts(paths) => {
                        let conflict = Cause::BaseConflict {
                            base: self.process.base.clone(),
                            candidate: self.commit(),
                            paths,
                        };
                        self.request(Stage::Implement, conflict);
                    }
                }
                self.target_moved = false;
                self.alternative = false;
                self.counters.refreshes += 1;
                self.counters.refreshes_in_a_row += 1;
                self.new_plan_dispute();
            }
            Event::NotRefreshed { evidence, problem } => {
                // Without a target there is nothing to read either.
                let read = problem.is_some() && matches!(self.next(), Next::ReadTarget { .. });
                self.expect(&evidence, |evidence| match read {
                    true => Next::ReadTarget { evidence },
                    false => Next::Refresh { evidence },
                })?;
                match (problem, self.first_unmet()) {
                    (Some(problem), Some(stage)) => {
                        self.pause(stage, PauseReason::Blocked(problem));
                    }
                    _ => self.target_moved = false,
                }
            }
            Event::MergeChecked { attempt, found } => self.merge_checked(attempt, found)?,
            Event::Resumed { at } => {
                self.check_point(&at)?;
                let Status::Paused { stage, .. } = self.status else {
                    return Err(Refused::NotApplicable);
                };
                if self.validity(stage) == Validity::Valid {
                    self.request(stage, Cause::ChecksWithoutResult(stage));
                }
                self.start_counting_anew();
                self.status = Status::Running;
            }
            Event::Decided { at, action } => self.decide(&at, action, None, None)?,
            Event::Authorized(entry) => {
                if self.status != Status::Running
                    || self.cancelled
                    || self.issued != 0
                    || self.authorization.is_some()
                    || entry.run != self.id
                    || entry.base != self.process.base
                {
                    return Err(Refused::NotPermitted);
                }
                self.authorization = Some(*entry);
            }
            Event::DelegatedAuthorized { at, grant, tree } => {
                self.decide(&at, Action::Approve, Some(grant), Some(tree))?
            }
            Event::DelegatedFix { at, grant, message } => {
                self.decide(&at, Action::Fix(message), Some(grant), None)?
            }
            Event::Delegated { at, grant } => {
                self.decide(&at, Action::Approve, Some(grant), None)?
            }
        }
        self.advance();
        // Nothing but a command is accepted while the run waits, so a run that waits now has only just begun to.
        self.revision += u32::from(command || self.waits());
        Ok(())
    }

    fn waits(&self) -> bool {
        matches!(
            self.status,
            Status::Paused { .. } | Status::AwaitingHuman(_)
        )
    }

    /// An observation counts only if the run asked for it, and for the evidence it asked about.
    fn expect(&self, evidence: &Digest, asked: impl Fn(Digest) -> Next) -> Result<(), Refused> {
        if *evidence != self.evidence_id() {
            Err(Refused::Stale)
        } else if self.next() != asked(evidence.clone()) {
            Err(Refused::NotApplicable)
        } else {
            Ok(())
        }
    }

    // Outcomes of attempts

    fn finish(&mut self, attempt: u32, end: End, flags: BTreeSet<Flag>) -> Result<(), Refused> {
        let Some(work) = self.under_way.clone().filter(|w| w.attempt == attempt) else {
            return Err(if attempt == 0 || attempt > self.issued {
                Refused::NotIssued
            } else {
                Refused::Duplicate
            });
        };
        if let End::Completed(result) = &end
            && result.stage() != work.stage
        {
            return Err(Refused::WrongStage);
        }
        self.under_way = None;
        // Even a failed attempt can have found a risk, and the next one may not mention it again.
        self.flags.extend(flags);
        let stage = work.stage;
        let current = self.is_current(&work);
        let interrupted = end == End::Interrupted;
        if matches!(end, End::Completed(_) | End::Incomplete(_)) {
            self.counters.attempts += 1;
        } else {
            self.counters.interruptions += 1;
        }
        let failure = match end {
            End::Completed(result) => {
                if let StageResult::Merge(result) = result {
                    self.merge_ended(work, result);
                    return Ok(());
                }
                match self.record(work, result) {
                    Ok(()) => {
                        self.start_counting_anew();
                        return Ok(());
                    }
                    Err(Incomplete(reason)) => reason,
                }
            }
            // Only these ends promise that nothing was changed. Any other may hide a completed merge.
            End::FailedToStart(reason) => reason,
            End::NoCapacity(reason) => {
                if current {
                    self.pause(stage, PauseReason::Capacity(reason));
                }
                self.stop_if_cancelled();
                return Ok(());
            }
            End::Blocked(reason) => {
                if current {
                    self.pause(stage, PauseReason::Blocked(reason));
                }
                self.stop_if_cancelled();
                return Ok(());
            }
            _ if stage == Stage::Merge => {
                self.merge_ended(work, MergeResult::Unknown);
                return Ok(());
            }
            End::Incomplete(reason) => reason,
            End::Interrupted => "interrupted".into(),
            End::UsageLimited { resets_at } => {
                if current {
                    self.pause(stage, PauseReason::UsageLimited { resets_at });
                }
                return Ok(());
            }
        };
        self.failures.insert(attempt, failure.clone());
        // What went wrong with work that is no longer wanted decides nothing.
        if current {
            let in_a_row = match interrupted {
                true => &mut self.counters.interruptions_in_a_row,
                false => &mut self.counters.failures_in_a_row,
            };
            *in_a_row += 1;
            self.pause_after_failures(stage, failure);
        }
        self.stop_if_cancelled();
        Ok(())
    }

    fn pause_after_failures(&mut self, stage: Stage, failure: String) {
        let Counters {
            failures_in_a_row,
            interruptions_in_a_row,
            ..
        } = self.counters;
        if failures_in_a_row.max(interruptions_in_a_row) > self.process.limits.retries {
            self.pause(stage, PauseReason::RetriesExhausted(failure));
        }
    }

    fn start_counting_anew(&mut self) {
        self.counters.failures_in_a_row = 0;
        self.counters.interruptions_in_a_row = 0;
    }

    // What happened to the target is a fact, even if a person asked for something else meanwhile.

    fn merge_ended(&mut self, work: Work, result: MergeResult) {
        match result {
            MergeResult::Merged(_) => {
                self.evidence.push(Evidence {
                    stage: work.stage,
                    attempt: work.attempt,
                    answers: work.answers,
                    inputs: work.inputs,
                    result: StageResult::Merge(result),
                });
                self.status = Status::Completed;
            }
            MergeResult::TargetMoved => {
                self.start_counting_anew();
                self.target_moved = true;
                self.stop_if_cancelled();
            }
            MergeResult::Unknown => {
                self.counters.failures_in_a_row += 1;
                self.unclear_merge = Some(work);
            }
        }
    }

    fn merge_checked(&mut self, attempt: u32, found: MergeFound) -> Result<(), Refused> {
        if self.next() != (Next::CheckMerge { attempt }) {
            return Err(Refused::NotApplicable);
        }
        self.told = None;
        if found == MergeFound::Unknown {
            self.status = Status::AwaitingHuman(Wait::UnknownMergeOutcome);
            return Ok(());
        }
        let Some(work) = self.unclear_merge.take() else {
            return Err(Refused::NotApplicable);
        };
        match found {
            MergeFound::Merged(commit) => self.merge_ended(work, MergeResult::Merged(commit)),
            MergeFound::TargetMoved => self.merge_ended(work, MergeResult::TargetMoved),
            MergeFound::NotMerged | MergeFound::Unknown => {
                self.stop_if_cancelled();
                self.pause_after_failures(Stage::Merge, "the merge did not happen".into());
            }
        }
        Ok(())
    }

    fn stop_if_cancelled(&mut self) {
        if self.cancelled {
            self.status = Status::Stopped;
        }
    }

    /// A pause never hides that a person is needed.
    fn pause(&mut self, stage: Stage, reason: PauseReason) {
        if self.status == Status::Running {
            self.status = Status::Paused { stage, reason };
        }
    }

    fn is_current(&self, work: &Work) -> bool {
        work.answers == self.latest_request(work.stage) && work.inputs == self.inputs(work.stage)
    }

    fn record(&mut self, work: Work, result: StageResult) -> Result<(), Incomplete> {
        let current = self.is_current(&work);
        if current {
            self.require_complete(&result)?;
        }
        let evidence = Evidence {
            stage: work.stage,
            attempt: work.attempt,
            answers: work.answers,
            inputs: work.inputs,
            result,
        };
        if !current {
            // Kept as history. It is already stale or superseded, so it decides nothing.
            self.evidence.push(evidence);
            return Ok(());
        }
        let result = evidence.result.clone();
        self.evidence.push(evidence);
        match result {
            StageResult::Plan(plan) => {
                let subject = Subject::Plan(Digest::of(&plan));
                for judgment in plan.assumptions {
                    self.decided(subject.clone(), judgment, Vec::new());
                }
            }
            StageResult::ArbitratePlan(arbitration) if self.plan_settled(&arbitration) => {
                let subject = Subject::Plan(self.plan_digest());
                for ruling in arbitration.rulings {
                    if let PlanRuling::Proceed(judgment) = ruling {
                        self.decided(subject.clone(), judgment, Vec::new());
                    }
                }
            }
            StageResult::Implement(candidate) => {
                self.candidate = Some(candidate);
                self.alternative = false;
            }
            StageResult::Review(review) => self.reviewed(review),
            StageResult::Test(_) if self.acceptable(Stage::Test) => self.counters.test_repairs = 0,
            StageResult::PreMerge(_) if self.acceptable(Stage::PreMerge) => {
                self.counters.pre_merge_repairs = 0;
            }
            StageResult::Challenge(_) | StageResult::Arbitrate(_) => self.settle_findings(),
            _ => {}
        }
        Ok(())
    }

    /// Structured output can be well-formed and still leave questions open (§7, §9).
    fn require_complete(&self, result: &StageResult) -> Result<(), Incomplete> {
        let incomplete = |what: &str| Err(Incomplete(what.to_string()));
        match result {
            StageResult::ArbitratePlan(arbitration)
                if arbitration.missing_information.is_none()
                    && arbitration.rulings.len() != self.objections().len() =>
            {
                incomplete("the arbiter did not answer every objection")
            }
            StageResult::Review(review) => match self.gap(review) {
                Some(gap) => incomplete(gap),
                None => Ok(()),
            },
            StageResult::Challenge(answers)
                if self.challenged.iter().any(|id| !answers.contains_key(id)) =>
            {
                incomplete("the challenger did not answer every finding")
            }
            StageResult::Arbitrate(rulings)
                if self.disputed().iter().any(|id| !rulings.contains_key(id)) =>
            {
                incomplete("the arbiter did not rule on every finding")
            }
            _ => Ok(()),
        }
    }

    /// What the next answer for a stage has to say something about.
    pub fn demands(&self, stage: Stage) -> Demands {
        let mut demands = Demands::default();
        match stage {
            Stage::ArbitratePlan => demands.objections = self.objections(),
            Stage::Challenge => demands.findings.extend(&self.challenged),
            Stage::Arbitrate => demands.findings.extend(self.disputed()),
            Stage::Review => {
                let commit = self.commit();
                let items = self.items_to_assess().chain(self.items_gone());
                demands.items.extend(items.cloned());
                for (id, tracked) in &self.findings {
                    if !tracked.disposition.needs_recheck() && !self.basis_lost(tracked) {
                        continue;
                    }
                    demands.findings.insert(*id);
                    if tracked.seen_in == commit {
                        demands.unfixed.insert(*id);
                    }
                    demands.items.extend(self.to_explain(tracked).cloned());
                }
            }
            _ => {}
        }
        demands
    }

    /// The changed file whose assessment has to say why a finding about it is fixed. What makes a change harmless that is
    /// still there can cease to be true. So can what makes up for something that has disappeared. A change that was taken
    /// back needs no explanation.
    fn to_explain<'a>(&self, tracked: &'a TrackedFinding) -> Option<&'a String> {
        let gone = |item: &String| {
            let reviewed = self.reviewed.as_ref();
            reviewed.is_some_and(|reviewed| reviewed.gone.contains(item))
        };
        let item = tracked.item.as_ref();
        item.filter(|item| self.is_changed(item) || gone(item))
    }

    /// What a review leaves open, or contradicts itself in.
    fn gap(&self, review: &Review) -> Option<&'static str> {
        let mut items = self.items_to_assess().chain(self.items_gone());
        if items.any(|item| !review.assessments.contains_key(item)) {
            return Some("a changed test or shared file was not assessed");
        }
        for assessment in review.assessments.values() {
            if let Assessment::Equivalent(evidence) = assessment
                && !evidence.iter().any(|reference| self.passed(reference))
            {
                return Some("no check that passed on this candidate was named as a replacement");
            }
        }
        let commit = self.commit();
        let known = |id: &FindingId| self.findings.get(id);
        let unassessed = |tracked: &TrackedFinding| {
            let item = self.to_explain(tracked);
            item.is_some_and(|item| !review.assessments.contains_key(item))
        };
        // The same loss is the same claim. Another one in the same place may well be new.
        let lost = review.assessments.iter().filter_map(|(item, assessment)| {
            let finding = self.loss(item, assessment)?;
            let mut findings = self.findings.iter();
            let same = |t: &TrackedFinding| {
                t.item.as_ref() == Some(item) && t.forms().any(|form| *form == finding)
            };
            findings.find(|(_, t)| same(t)).map(|(id, _)| *id)
        });
        let mut raised_again: BTreeSet<_> = lost.collect();
        let targets = self.targets(&review.findings);
        for (raised, target) in review.findings.iter().zip(&targets) {
            if self.focused_rechecks
                && raised
                    .follow_up
                    .as_ref()
                    .is_none_or(|f| f.when.trim().is_empty() || f.action.trim().is_empty())
            {
                return Some("a finding lacks follow-up timing or action");
            }
            match raised.relation {
                None if !self.findings.is_empty() => {
                    return Some("a finding does not say how it is related to the earlier ones");
                }
                Some(Relation::Continues(id)) if known(&id).is_none() => {
                    return Some("a finding continues one that does not exist");
                }
                Some(Relation::CausedByFixOf(id))
                    if known(&id).is_none_or(|earlier| earlier.raised_in == commit) =>
                {
                    return Some("a finding was blamed on a fix that does not exist");
                }
                _ if self.focused_rechecks => {
                    if let Target::Earlier(id) = target {
                        raised_again.insert(*id);
                    }
                }
                _ => raised_again.extend(self.earlier(raised)),
            }
        }
        if review.rechecks.keys().any(|id| known(id).is_none()) {
            return Some("a finding was answered that does not exist");
        }
        for (id, tracked) in &self.findings {
            match review.rechecks.get(id) {
                Some(Recheck::Fixed { .. }) if raised_again.contains(id) => {
                    return Some("a finding was called fixed and raised again");
                }
                Some(Recheck::Holds { .. }) if raised_again.contains(id) && tracked.closed() => {
                    return Some("a closed finding was confirmed as closed and raised again");
                }
                Some(Recheck::Fixed { .. })
                    if tracked.disposition != Disposition::Fixed && unassessed(tracked) =>
                {
                    return Some(
                        "lost validation was called fixed, but the change not assessed again",
                    );
                }
                _ if !tracked.disposition.needs_recheck() && !self.basis_lost(tracked) => {}
                None if !raised_again.contains(id) => {
                    return Some("an earlier finding was not answered");
                }
                Some(Recheck::Fixed { evidence })
                    if !supported(evidence) || tracked.seen_in == commit =>
                {
                    return Some("a finding was called fixed without a supported fix");
                }
                _ => {}
            }
        }
        None
    }

    /// The check that this names, and where its result is, if it passed there.
    fn passed_then<'a>(&self, reference: &'a Reference) -> Option<(&'a String, usize)> {
        let Reference::Check { name, attempt } = reference else {
            return None;
        };
        let position = self.evidence.iter().rposition(|e| e.attempt == *attempt)?;
        let results = match &self.evidence[position].result {
            StageResult::Test(results) | StageResult::PreMerge(results) => results,
            _ => return None,
        };
        (results.get(name) == Some(&CheckStatus::Passed)).then_some((name, position))
    }

    /// Whether this is a check that passed, and still counts.
    fn passed(&self, reference: &Reference) -> bool {
        self.passed_then(reference).is_some_and(|(name, position)| {
            self.validity_of(position) == Validity::Valid && self.passes(name) == Some(true)
        })
    }

    /// Whether an advisory check does not pass on the current candidate, or does not exist any more. A required one stops
    /// the run by itself.
    fn fails(&self, name: &str) -> bool {
        let check = self.process.checks.get(name);
        !check.is_some_and(|check| check.required) && self.passes(name) == Some(false)
    }

    /// What has to stay true of the evidence that closes a finding: checks that passed. Everything else is a fact about a
    /// commit or an attempt, which cannot change, or no success. It only supports the decision.
    fn relied_on(&self, evidence: &[Reference]) -> BTreeSet<String> {
        let checks = evidence.iter().filter_map(|r| self.passed_then(r));
        // Whoever names a check that fails already has considered that.
        let checks = checks.filter(|(name, _)| !self.fails(name));
        checks.map(|(name, _)| name.clone()).collect()
    }

    /// Whether a closed finding relies on a check that does not pass any more.
    fn basis_lost(&self, tracked: &TrackedFinding) -> bool {
        tracked.relies_on.iter().any(|name| self.fails(name))
    }

    /// Whether an answer about a closed finding is supported, by something else than the check that it has lost.
    fn stands(&self, tracked: &TrackedFinding, evidence: &[Reference]) -> bool {
        let lost = |reference: &Reference| match reference {
            Reference::Check { name, .. } => tracked.relies_on.contains(name) && self.fails(name),
            _ => false,
        };
        evidence
            .iter()
            .any(|r| !lost(r) && supported(std::slice::from_ref(r)))
    }

    /// Whether a check passes on the current candidate, wherever it was run. `None` as long as it may still be run.
    fn passes(&self, name: &str) -> Option<bool> {
        let mut passes = None;
        let mut outstanding = false;
        for stage in [Stage::Test, Stage::PreMerge] {
            if !self.checks(stage).any(|(check, _)| check == name) {
                continue;
            }
            match self.valid_result(stage) {
                Some(StageResult::Test(results) | StageResult::PreMerge(results)) => {
                    let passed = results.get(name) == Some(&CheckStatus::Passed);
                    passes = Some(passes.unwrap_or(true) && passed);
                }
                _ => outstanding = true,
            }
        }
        passes.or((!outstanding).then_some(false))
    }

    /// Whether the last assessment of an item relied on checks of which none passes any more.
    fn replacement_lost(&self, reviewed: &Reviewed, item: &str) -> bool {
        let Some(checks) = reviewed.replacements.get(item) else {
            return false;
        };
        let checks: Vec<_> = checks.iter().map(|name| self.passes(name)).collect();
        // While a check of the reviewed candidate is repeated, its result decides. On another candidate, it has to be there.
        let pending = reviewed.commit == self.commit() && checks.contains(&None);
        !checks.contains(&Some(true)) && !pending
    }

    /// What has to be reviewed again, because it relies on checks that do not pass any more.
    fn evidence_lost(&self) -> Option<Cause> {
        let reviewed = self.reviewed.iter();
        let items = reviewed.flat_map(|reviewed| {
            let items = reviewed.replacements.keys();
            items.filter(|item| self.replacement_lost(reviewed, item))
        });
        let items: Vec<_> = items.cloned().collect();
        let findings = self.findings.iter();
        let findings = findings.filter(|(_, tracked)| self.basis_lost(tracked));
        let findings: Vec<_> = findings.map(|(id, _)| *id).collect();
        let any = !items.is_empty() || !findings.is_empty();
        any.then_some(Cause::EvidenceLost { items, findings })
    }

    /// The finding that an assessment stands for, if it says that validation was lost.
    fn loss(&self, item: &str, assessment: &Assessment) -> Option<Finding> {
        let Assessment::ValidationLost(reason) = assessment else {
            return None;
        };
        Some(Finding {
            kind: FindingKind::Validation,
            severity: self.process.blocking_severity,
            summary: format!("{item}: {reason}"),
            behavior: None,
            evidence: Vec::new(),
        })
    }

    fn decided(&mut self, subject: Subject, judgment: Judgment, evidence: Vec<Reference>) {
        let decision = ProvisionalDecision {
            subject,
            candidate: self.candidate.as_ref().map(|c| c.commit.clone()),
            judgment,
            evidence,
        };
        if !self.decisions.contains(&decision) {
            self.decisions.push(decision);
        }
    }

    // Findings

    fn reviewed(&mut self, review: Review) {
        let commit = self.commit();
        let blocking = self.process.blocking_severity;
        // Without focused rechecks (#53) nothing is held, and every answer acts as before.
        let focused = self.focused_rechecks;
        let targets = self.targets(&review.findings);
        let held = match focused {
            true => self.to_hold(&review, &targets),
            false => BTreeSet::new(),
        };
        // Whether an answer has grounds is judged against what was cited before this review.
        let before = match focused {
            true => self.findings.clone(),
            false => BTreeMap::new(),
        };
        let answered: BTreeSet<FindingId> = targets
            .iter()
            .filter_map(|target| match target {
                Target::Earlier(id) if focused => Some(*id),
                _ => None,
            })
            .collect();
        let replacements = self.replacements(&review);
        let mut gone: BTreeSet<String> = self.items_gone().cloned().collect();
        gone.extend(self.reviewed.take().into_iter().flat_map(|r| r.gone));
        let Review {
            findings,
            assessments,
            rechecks,
        } = review;
        for (id, recheck) in &rechecks {
            let Some(tracked) = self.findings.get(id) else {
                continue;
            };
            let (Recheck::Fixed { evidence }
            | Recheck::Holds { evidence }
            | Recheck::Reopened { evidence, .. }) = recheck;
            let (lost, stands) = (self.basis_lost(tracked), self.stands(tracked, evidence));
            // Whatever else closed it before still counts.
            let earlier = tracked.relies_on.iter().filter(|name| !self.fails(name));
            let mut relies_on: BTreeSet<_> = earlier.cloned().collect();
            relies_on.extend(self.relied_on(evidence));
            let Some(tracked) = self.findings.get_mut(id) else {
                continue;
            };
            let settled = tracked.disposition.settled();
            if focused {
                tracked.cite(evidence);
            }
            match recheck {
                Recheck::Reopened { value, .. } if held.contains(id) => {
                    tracked.hold(Held {
                        commit: commit.clone(),
                        raised: None,
                        evidence: evidence.clone(),
                        value: value.clone(),
                        follow_up: None,
                        resolved_in: None,
                    });
                }
                // Judged together with what was raised about the same finding.
                Recheck::Reopened { .. } if answered.contains(id) => {}
                Recheck::Fixed { .. } if stands && tracked.seen_in != commit => {
                    tracked.disposition = Disposition::Fixed;
                    tracked.basis = evidence.clone();
                    tracked.relies_on = relies_on;
                    if focused {
                        tracked.resolve_held(&commit);
                    }
                }
                Recheck::Fixed { .. } if !lost => {}
                Recheck::Holds { .. } if !lost && !tracked.disposition.needs_recheck() => {}
                Recheck::Fixed { .. } | Recheck::Holds { .. } => {
                    let reason = "not shown that the decision still applies";
                    let reopen = (!stands).then(|| vec![Reference::Text(reason.into())]);
                    // Nobody sees a defect that is still fixed.
                    if !stands || tracked.disposition != Disposition::Fixed {
                        tracked.seen(&commit, reopen, blocking);
                    }
                    if tracked.closed() {
                        tracked.relies_on = relies_on;
                        if lost {
                            tracked.basis = evidence.clone();
                        }
                    }
                    if focused
                        && matches!(recheck, Recheck::Holds { .. })
                        && stands
                        && settled
                        && tracked.closed()
                    {
                        tracked.resolve_held(&commit);
                    }
                }
                Recheck::Reopened { .. } => {
                    tracked.seen(&commit, Some(evidence.clone()), blocking);
                }
            }
        }
        if focused {
            self.raised_focused(findings, &targets, &rechecks, &held, &before);
        } else {
            for raised in findings {
                let earlier = self.earlier(&raised);
                let Raised {
                    finding, relation, ..
                } = raised;
                let Some(tracked) = earlier.and_then(|id| self.findings.get_mut(&id)) else {
                    let caused_by = match relation {
                        Some(Relation::CausedByFixOf(id)) => Some(id),
                        _ => None,
                    };
                    self.track(finding, None, caused_by, None);
                    continue;
                };
                // An answer that leaves it closed would contradict this, and make the review incomplete.
                let reason = again(&finding);
                tracked.restate(finding);
                tracked.seen(&commit, Some(reason), blocking);
            }
        }
        for (item, assessment) in assessments {
            let Some(finding) = self.loss(&item, &assessment) else {
                continue;
            };
            let mut known = self.findings.values_mut();
            let Some(tracked) = known.find(|tracked| tracked.item.as_ref() == Some(&item)) else {
                self.track(
                    finding,
                    Some(item),
                    None,
                    focused.then(|| FollowUp {
                        when: "Before merge".into(),
                        action: "Restore or replace the validation".into(),
                    }),
                );
                continue;
            };
            // Another loss in the same place was not considered when the finding was settled.
            let reason = again(&finding);
            if focused {
                tracked.cite(&finding.evidence);
            }
            tracked.restate(finding);
            tracked.seen(&commit, Some(reason), blocking);
        }
        self.challenged = self
            .findings
            .iter()
            .filter(|(_, tracked)| tracked.disposition == Disposition::Open)
            .map(|(id, _)| *id)
            .collect();
        if focused {
            // A challenge decides the disagreement that a held repetition stands for.
            for id in &self.challenged {
                if let Some(tracked) = self.findings.get_mut(id) {
                    tracked.resolve_held(&commit);
                }
            }
        }
        self.reviewed = Some(Reviewed {
            answers: self.latest_request(Stage::Review),
            plan: self.plan_digest(),
            base: self.process.base.clone(),
            commit,
            inventory: self
                .candidate
                .as_ref()
                .map(|c| c.inventory.clone())
                .unwrap_or_default(),
            replacements,
            gone,
        });
        self.settle_findings();
    }

    /// What the assessments rely on after this review, including those that carry over.
    fn replacements(&self, review: &Review) -> BTreeMap<String, BTreeSet<String>> {
        let earlier = self.focused_since(Stage::Review);
        let earlier_items = earlier.iter().flat_map(|r| r.replacements.keys());
        let items: BTreeSet<&String> = review.assessments.keys().chain(earlier_items).collect();
        let relied_on = items.into_iter().filter_map(|item| {
            let checks = match review.assessments.get(item) {
                Some(Assessment::Equivalent(evidence)) => {
                    let names = evidence.iter().filter_map(|reference| match reference {
                        Reference::Check { name, .. } => Some(name.clone()),
                        _ => None,
                    });
                    names.collect()
                }
                Some(_) => return None,
                // Whoever takes a change back on the same base brings back what it replaced.
                None if !self.is_changed(item) && earlier?.inventory.contains_key(item) => {
                    return None;
                }
                None => earlier?.replacements.get(item)?.clone(),
            };
            Some((item.clone(), checks))
        });
        relied_on.collect()
    }

    /// The earlier finding that is raised again: the one it names, or one with exactly the same content.
    fn earlier(&self, raised: &Raised) -> Option<FindingId> {
        if let Some(Relation::Continues(id)) = raised.relation {
            return Some(id);
        }
        let mut findings = self.findings.iter();
        findings
            .find(|(_, tracked)| tracked.forms().any(|form| *form == raised.finding))
            .map(|(id, _)| *id)
    }

    /// Which finding each raised entry is about. With focused rechecks (#53): the one it names; otherwise, in content
    /// order, one with the same content, also as held or as raised earlier in this review, then one that differs only in
    /// severity, then a new one. Without them, as `earlier()` says.
    fn targets(&self, raised: &[Raised]) -> Vec<Target> {
        let mut next = self.findings.len() as u32 + 1;
        let mut new = || {
            next += 1;
            Target::New(FindingId(next - 1))
        };
        if !self.focused_rechecks {
            let earlier = raised.iter().map(|r| self.earlier(r).map(Target::Earlier));
            return earlier
                .map(|target| target.unwrap_or_else(&mut new))
                .collect();
        }
        let mut targets: Vec<Option<Target>> = raised
            .iter()
            .map(|r| match r.relation {
                Some(Relation::Continues(id)) => Some(Target::Earlier(id)),
                _ => None,
            })
            .collect();
        let mut pending: Vec<(Target, &Raised)> = raised
            .iter()
            .zip(&targets)
            .filter_map(|(r, target)| target.map(|target| (target, r)))
            .collect();
        pending.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| order(x, y)));
        let mut pending: Vec<(Target, &Finding)> =
            pending.into_iter().map(|(t, r)| (t, &r.finding)).collect();
        let mut rest: Vec<usize> = (0..raised.len())
            .filter(|i| targets[*i].is_none())
            .collect();
        rest.sort_by(|a, b| order(&raised[*a], &raised[*b]));
        for i in rest {
            let finding = &raised[i].finding;
            let known = self.findings.iter().flat_map(|(id, tracked)| {
                let held = tracked.held.iter().filter_map(|h| h.raised.as_ref());
                let forms = tracked.forms().chain(held);
                forms.map(|form| (Target::Earlier(*id), form))
            });
            let candidates: Vec<_> = known.chain(pending.iter().copied()).collect();
            let alike = |form: &Finding, exact: bool| {
                let mut same = finding.clone();
                if !exact {
                    same.severity = form.severity;
                }
                *form == same
            };
            let found = [true, false].into_iter().find_map(|exact| {
                let mut matching = candidates.iter().filter(|(_, form)| alike(form, exact));
                matching.next().map(|(target, _)| *target)
            });
            let target = found.unwrap_or_else(&mut new);
            targets[i] = Some(target);
            pending.push((target, finding));
        }
        targets.into_iter().flatten().collect()
    }

    /// The findings that existed before the review and whose repetitions in it have no grounds (#53). Repetitions are the
    /// raised entries about it, and a `Reopened` answer about it if it is settled, or minor and raised to blocking.
    fn to_hold(&self, review: &Review, targets: &[Target]) -> BTreeSet<FindingId> {
        let blocking = self.process.blocking_severity;
        let mut held = BTreeSet::new();
        for (id, tracked) in &self.findings {
            let entries: Vec<&Raised> = review
                .findings
                .iter()
                .zip(targets)
                .filter(|(_, target)| **target == Target::Earlier(*id))
                .map(|(raised, _)| raised)
                .collect();
            let escalated = tracked.disposition == Disposition::Minor
                && entries.iter().any(|r| r.finding.severity >= blocking);
            let settled = tracked.disposition.settled();
            let reopened = match review.rechecks.get(id) {
                Some(Recheck::Reopened { evidence, value }) if settled || escalated => {
                    Some((evidence, value))
                }
                _ => None,
            };
            let repeated = !entries.is_empty() || reopened.is_some();
            let validation = tracked.kind() == FindingKind::Validation
                || entries
                    .iter()
                    .any(|r| r.finding.kind == FindingKind::Validation);
            let lost = review.assessments.iter().any(|(item, assessment)| {
                self.loss(item, assessment).is_some() && tracked.item.as_ref() == Some(item)
            });
            let grounds = reopened
                .is_some_and(|(evidence, value)| grounded(tracked, evidence, value))
                || entries
                    .iter()
                    .any(|r| grounded(tracked, &r.finding.evidence, &r.value));
            if !validation
                && !lost
                && !self.basis_lost(tracked)
                && ((settled && repeated) || escalated)
                && !grounds
            {
                held.insert(*id);
            }
        }
        held
    }

    /// What a review with focused rechecks (#53) raised: all answers about one finding are judged together, in content
    /// order, whatever order they came in.
    fn raised_focused(
        &mut self,
        findings: Vec<Raised>,
        targets: &[Target],
        rechecks: &BTreeMap<FindingId, Recheck>,
        held: &BTreeSet<FindingId>,
        before: &BTreeMap<FindingId, TrackedFinding>,
    ) {
        let commit = self.commit();
        let blocking = self.process.blocking_severity;
        let mut groups: BTreeMap<Target, Vec<Raised>> = BTreeMap::new();
        for (raised, target) in findings.into_iter().zip(targets) {
            groups.entry(*target).or_default().push(raised);
        }
        for (target, mut entries) in groups {
            entries.sort_by(order);
            let id = match target {
                Target::Earlier(id) => id,
                Target::New(id) => {
                    let mut entries = entries.into_iter();
                    let Some(first) = entries.next() else {
                        continue;
                    };
                    let caused_by = match first.relation {
                        Some(Relation::CausedByFixOf(id)) => Some(id),
                        _ => None,
                    };
                    self.track(first.finding, None, caused_by, first.follow_up);
                    debug_assert_eq!(self.findings.len() as u32, id.0);
                    if let Some(tracked) = self.findings.get_mut(&id) {
                        for raised in entries {
                            tracked.cite(&raised.finding.evidence);
                            tracked.restate(raised.finding);
                        }
                    }
                    continue;
                }
            };
            let (Some(tracked), Some(old)) = (self.findings.get_mut(&id), before.get(&id)) else {
                continue;
            };
            if held.contains(&id) {
                for raised in entries {
                    tracked.hold(Held {
                        commit: commit.clone(),
                        evidence: raised.finding.evidence.clone(),
                        raised: Some(raised.finding),
                        value: raised.value,
                        follow_up: raised.follow_up,
                        resolved_in: None,
                    });
                }
                continue;
            }
            let reopened = match rechecks.get(&id) {
                Some(Recheck::Reopened { evidence, value }) => Some((evidence, value)),
                _ => None,
            };
            let mut reason: Vec<Reference> = Vec::new();
            let again = entries.iter().flat_map(|r| again(&r.finding));
            for reference in reopened
                .iter()
                .flat_map(|(e, _)| e.iter().cloned())
                .chain(again)
            {
                if !reason.contains(&reference) {
                    reason.push(reference);
                }
            }
            let has_grounds = |r: &&Raised| grounded(old, &r.finding.evidence, &r.value);
            let follow_up = entries
                .iter()
                .find(has_grounds)
                .or(entries.first())
                .and_then(|r| r.follow_up.clone());
            let escalated = old.disposition == Disposition::Minor
                && entries.iter().any(|r| r.finding.severity >= blocking);
            let grounds = entries.iter().any(|r| has_grounds(&r))
                || reopened.is_some_and(|(evidence, value)| grounded(old, evidence, value));
            for raised in entries {
                tracked.cite(&raised.finding.evidence);
                tracked.restate(raised.finding);
            }
            if !tracked.closed() && escalated && grounds {
                // Seen here, so that no review of this commit can call it fixed.
                tracked.seen_in.clone_from(&commit);
                tracked.reopen(commit.clone(), reason);
                tracked.disposition = tracked.unchallenged(blocking);
            } else {
                tracked.seen(&commit, Some(reason), blocking);
            }
            tracked.follow_up = follow_up;
        }
    }

    fn track(
        &mut self,
        finding: Finding,
        item: Option<String>,
        caused_by: Option<FindingId>,
        follow_up: Option<FollowUp>,
    ) {
        let commit = self.commit();
        let mut tracked = TrackedFinding {
            follow_up,
            held: Vec::new(),
            cited: Vec::new(),
            finding,
            restated: Vec::new(),
            item,
            caused_by,
            raised_in: commit.clone(),
            disposition: Disposition::Open,
            serious: false,
            basis: Vec::new(),
            relies_on: BTreeSet::new(),
            reopened: Vec::new(),
            seen_in: commit,
        };
        if self.focused_rechecks {
            tracked.cite(&tracked.finding.evidence.clone());
        }
        tracked.disposition = tracked.unchallenged(self.process.blocking_severity);
        let id = FindingId(self.findings.len() as u32 + 1);
        self.findings.insert(id, tracked);
    }

    /// Applies the valid challenge, then the valid arbitration, to the findings of the current review. After a repeated
    /// review with the same questions, the earlier answers are still valid and apply again.
    fn settle_findings(&mut self) {
        if let Some(StageResult::Challenge(answers)) = self.valid_result(Stage::Challenge) {
            for (id, answer) in answers {
                let relies_on = self.relied_on(&answer.evidence);
                if let Some(tracked) = self.findings.get_mut(&id)
                    && self.challenged.contains(&id)
                {
                    let disposition = policy::after_challenge(tracked.kind(), &answer);
                    if self.focused_rechecks {
                        tracked.cite(&answer.evidence);
                    }
                    tracked.settle(disposition, answer.evidence, relies_on);
                }
            }
        }
        if let Some(StageResult::Arbitrate(rulings)) = self.valid_result(Stage::Arbitrate) {
            let disputed = self.disputed();
            for (id, ruling) in rulings {
                let relies_on = self.relied_on(&ruling.answer.evidence);
                let Some(tracked) = self
                    .findings
                    .get_mut(&id)
                    .filter(|_| disputed.contains(&id))
                else {
                    continue;
                };
                let (disposition, provisional) = policy::after_arbitration(tracked.kind(), &ruling);
                if self.focused_rechecks {
                    tracked.cite(&ruling.answer.evidence);
                }
                tracked.settle(disposition, ruling.answer.evidence, relies_on);
                if provisional {
                    let evidence = tracked.basis.clone();
                    self.decided(Subject::Finding(id), ruling.judgment, evidence);
                }
            }
        }
    }

    /// The findings that the current challenge leaves to the arbiter.
    fn disputed(&self) -> Vec<FindingId> {
        let Some(StageResult::Challenge(answers)) = self.valid_result(Stage::Challenge) else {
            return Vec::new();
        };
        self.challenged
            .iter()
            .filter(|id| {
                let kind = self.findings[id].kind();
                answers.get(id).is_some_and(|answer| {
                    policy::after_challenge(kind, answer) == Disposition::Disputed
                })
            })
            .copied()
            .collect()
    }

    // Human decisions

    fn check_point(&self, at: &DecisionPoint) -> Result<(), Refused> {
        if at.run != self.id {
            Err(Refused::WrongRun)
        } else if at.evidence != self.evidence_id() {
            Err(Refused::Stale)
        } else if *at != self.decision_point() {
            Err(Refused::Answered)
        } else {
            Ok(())
        }
    }

    fn decide(
        &mut self,
        at: &DecisionPoint,
        action: Action,
        delegated: Option<Grant>,
        tree: Option<String>,
    ) -> Result<(), Refused> {
        self.check_point(at)?;
        if self.cancelled && !matches!(action, Action::Cancel | Action::Retry | Action::Merged(_)) {
            return Err(Refused::NotApplicable);
        }
        let mut authorized = None;
        if let Some(grant) = &delegated {
            let permission = match action {
                Action::Approve => Permission::Approve,
                Action::Fix(_) => Permission::Fix,
                _ => return Err(Refused::NotPermitted),
            };
            if !grant.may.contains(&permission) {
                return Err(Refused::NotPermitted);
            }
            let Status::AwaitingHuman(Wait::Approval(reasons)) = &self.status else {
                return Err(Refused::NotApplicable);
            };
            if let Some(tree) = tree {
                let entry = self.authorization().ok_or(Refused::NotPermitted)?;
                if permission != Permission::Approve
                    || !self.awaits_trusted_approval()
                    || self.authorization_used()
                    || entry.delegate != grant.delegate
                    || entry.granted_by != grant.granted_by
                    || entry.run != self.id
                    || entry.base != self.process.base
                    || entry.tree != tree
                {
                    return Err(Refused::NotPermitted);
                }
                let none = BTreeSet::new();
                if !reasons.iter().all(|r| {
                    matches!(r, ApprovalReason::Path(PathReason::TrustedFile)) || r.delegable(&none)
                }) {
                    return Err(Refused::OnlyByPerson);
                }
                authorized = Some(Box::new(entry.clone()));
            } else if !reasons.iter().all(|r| r.delegable(&grant.allow_reasons)) {
                return Err(Refused::OnlyByPerson);
            }
            if matches!(&action, Action::Fix(message) if message.trim().is_empty()) {
                return Err(Refused::NoMessage);
            }
        }
        match action {
            Action::Cancel => {
                let merging = self
                    .under_way
                    .as_ref()
                    .is_some_and(|work| work.stage == Stage::Merge);
                self.cancelled = true;
                self.status = if merging || self.unclear_merge.is_some() {
                    Status::Running
                } else {
                    Status::Stopped
                };
                return Ok(());
            }
            Action::Approve => {
                let Status::AwaitingHuman(Wait::Approval(reasons)) = &self.status else {
                    return Err(Refused::NotApplicable);
                };
                let approval = Approval {
                    by: match (delegated.map(Box::new), authorized) {
                        (Some(grant), Some(authorization)) => ApprovedBy::ByAuthorizedDelegate {
                            grant,
                            authorization,
                        },
                        (Some(grant), None) => ApprovedBy::ByDelegate(grant),
                        (None, _) => ApprovedBy::ByPerson(true),
                    },
                    reasons: reasons.clone(),
                };
                self.compute(StageResult::Approve(approval));
            }
            Action::Fix(message) => {
                if self.candidate.is_none() {
                    return Err(Refused::NotApplicable);
                }
                let cause = match delegated {
                    Some(grant) => Cause::Delegated { grant, message },
                    None => Cause::Person(message),
                };
                self.request(Stage::Implement, cause);
            }
            Action::Replan(message) => {
                self.alternative = false;
                self.replan(Cause::Person(message));
            }
            Action::Repeat(stage, message) => {
                let repeatable = !matches!(
                    stage,
                    Stage::Plan | Stage::Implement | Stage::Verdict | Stage::Approve | Stage::Merge
                );
                if !repeatable || !self.applies(stage) || self.latest(stage).is_none() {
                    return Err(Refused::NotApplicable);
                }
                self.request(stage, Cause::Person(message));
            }
            Action::Merged(merged) => {
                if self.status != Status::AwaitingHuman(Wait::UnknownMergeOutcome) {
                    return Err(Refused::NotApplicable);
                }
                self.told = Some(merged);
            }
            Action::Retry => match &self.status {
                Status::AwaitingHuman(Wait::Limit(limit)) => self.grant(*limit),
                Status::AwaitingHuman(Wait::PlanDeadlock(_)) => self.grant(Limit::Reconciliations),
                Status::AwaitingHuman(Wait::UnknownMergeOutcome) => {}
                _ => return Err(Refused::NothingToRetry),
            },
        }
        self.start_counting_anew();
        self.status = Status::Running;
        Ok(())
    }

    /// Adds a small allowance on top of what was used, so that a retry always has room to continue.
    fn grant(&mut self, limit: Limit) {
        let allowance = self.allowance(limit);
        let allowed = allowance.configured.saturating_add(allowance.granted);
        let extra = allowance
            .used
            .saturating_sub(allowed)
            .saturating_add(limit.default_grant());
        self.granted
            .insert(limit, allowance.granted.saturating_add(extra));
    }

    // Progress

    /// Computes what needs no work from outside, turns rejections into requests, and stops at the first obligation that
    /// needs an attempt or a person. Each round adds evidence or a request, or stops, so the loop ends.
    fn advance(&mut self) {
        // Nothing is decided while an outcome is outstanding.
        while self.status == Status::Running
            && self.under_way.is_none()
            && self.unclear_merge.is_none()
        {
            let Some(stage) = self.first_unmet() else {
                self.status = Status::Completed;
                return;
            };
            if self.validity(stage) == Validity::Valid {
                self.react(stage);
                continue;
            }
            if stage >= Stage::PreMerge && self.target_moved {
                if self.allowance(Limit::Refreshes).exhausted() {
                    self.status = Status::AwaitingHuman(Wait::Limit(Limit::Refreshes));
                }
                return;
            }
            if self.target_unread(stage) {
                return;
            }
            match stage {
                Stage::Verdict => {
                    let verdict = self.verdict();
                    if verdict == Verdict::Pass {
                        self.counters.review_rejections = 0;
                    }
                    self.compute(StageResult::Verdict(verdict));
                }
                Stage::Approve => {
                    let reasons = self.approval_reasons();
                    if reasons.is_empty() {
                        self.compute(StageResult::Approve(Approval {
                            by: ApprovedBy::ByPerson(false),
                            reasons,
                        }));
                    } else {
                        // A current candidate was established. The base may move freely while a person decides.
                        self.counters.refreshes_in_a_row = 0;
                        self.granted.remove(&Limit::Refreshes);
                        self.status = Status::AwaitingHuman(Wait::Approval(reasons));
                    }
                }
                _ => {
                    if self.allowance(Limit::StageAttempts).exhausted() {
                        self.status = Status::AwaitingHuman(Wait::Limit(Limit::StageAttempts));
                    }
                    return;
                }
            }
        }
    }

    /// Responds to valid evidence that is not acceptable (§4).
    fn react(&mut self, stage: Stage) {
        let limits = self.process.limits.clone();
        match self.valid_result(stage) {
            Some(StageResult::CheckPlan(objections)) => {
                if objections.is_empty() {
                    let missing = self
                        .plan()
                        .and_then(|plan| plan.missing_information.clone());
                    self.status = Status::AwaitingHuman(Wait::MissingInformation(
                        missing.unwrap_or_default(),
                    ));
                } else {
                    self.counters.plan_corrections += 1;
                    self.request(Stage::Plan, Cause::PlanRejected);
                }
            }
            Some(StageResult::ArbitratePlan(arbitration)) => {
                if let Some(missing) = arbitration.missing_information {
                    self.status = Status::AwaitingHuman(Wait::MissingInformation(missing));
                } else if !self.allowance(Limit::Reconciliations).exhausted() {
                    self.counters.reconciliations += 1;
                    self.request(Stage::Plan, Cause::Reconcile);
                } else if !self.alternative && !self.allowance(Limit::Replans).exhausted() {
                    self.alternative = true;
                    self.counters.replans += 1;
                    self.replan(Cause::Alternative);
                } else {
                    let blockers = self.plan_blockers(&arbitration);
                    self.status = Status::AwaitingHuman(Wait::PlanDeadlock(blockers));
                }
            }
            Some(StageResult::Test(results) | StageResult::PreMerge(results)) => {
                let checks = self.checks_with(stage, &results, |status| {
                    status == Some(&CheckStatus::Failed)
                });
                if checks.is_empty() {
                    // No source change can help, so nobody is asked for one.
                    let reasons = self.without_result(stage, &results);
                    self.pause(stage, PauseReason::Blocked(reasons.join("; ")));
                    return;
                }
                let cause = Cause::ChecksFailed { stage, checks };
                let repairs = match stage {
                    Stage::Test => &mut self.counters.test_repairs,
                    _ => &mut self.counters.pre_merge_repairs,
                };
                if *repairs < limits.validation_repairs {
                    *repairs += 1;
                    self.request(Stage::Implement, cause);
                } else {
                    self.replan_within_limit(cause);
                }
            }
            Some(StageResult::Verdict(verdict)) => {
                if verdict == Verdict::Fix
                    && self.counters.review_rejections + 1 < limits.review_rejections
                {
                    self.counters.review_rejections += 1;
                    self.request(Stage::Implement, Cause::Findings);
                } else {
                    self.replan_within_limit(Cause::Findings);
                }
            }
            Some(StageResult::Review(_)) => {
                if let Some(lost) = self.evidence_lost() {
                    self.request(Stage::Review, lost);
                }
            }
            _ => unreachable!("only these results can be valid and unacceptable"),
        }
    }

    fn replan_within_limit(&mut self, cause: Cause) {
        if self.replanned_for.as_ref() == Some(&self.commit()) {
            // The replan returned the same plan, so the same candidate failed again. It needs a fix, not another plan.
            self.replanned_for = None;
            self.request(Stage::Implement, cause);
        } else if self.allowance(Limit::Replans).exhausted() {
            self.status = Status::AwaitingHuman(Wait::Limit(Limit::Replans));
        } else {
            self.counters.replans += 1;
            self.replanned_for = Some(self.commit());
            self.replan(cause);
        }
    }

    fn replan(&mut self, cause: Cause) {
        self.new_plan_dispute();
        self.counters.test_repairs = 0;
        self.counters.pre_merge_repairs = 0;
        self.counters.review_rejections = 0;
        // This replan answers the arbiter's choice. If the plan comes back unchanged, the findings need a fix.
        for tracked in self.findings.values_mut() {
            if tracked.disposition == (Disposition::Blocking { replan: true }) {
                tracked.disposition = Disposition::Blocking { replan: false };
            }
        }
        self.request(Stage::Plan, cause);
    }

    /// A grant ends with the count that it extends.
    fn new_plan_dispute(&mut self) {
        self.counters.plan_corrections = 0;
        self.counters.reconciliations = 0;
        self.granted.remove(&Limit::Reconciliations);
    }

    fn request(&mut self, stage: Stage, cause: Cause) {
        let sources: &[Stage] = match &cause {
            Cause::PlanRejected => &[Stage::CheckPlan],
            Cause::Reconcile | Cause::Alternative => &[Stage::ArbitratePlan],
            Cause::ChecksFailed { stage, .. } | Cause::ChecksWithoutResult(stage) => &[*stage],
            Cause::Findings => &[Stage::Verdict],
            Cause::EvidenceLost { .. } => &[Stage::Test, Stage::PreMerge],
            Cause::Person(_) | Cause::Delegated { .. } | Cause::BaseConflict { .. } => &[],
        };
        let evidence = self
            .evidence
            .iter()
            .rposition(|e| sources.contains(&e.stage));
        self.requests.push(Request {
            number: self.requests.len() as u32 + 1,
            stage,
            cause,
            evidence,
        });
    }

    fn compute(&mut self, result: StageResult) {
        let stage = result.stage();
        self.evidence.push(Evidence {
            stage,
            attempt: 0,
            answers: self.latest_request(stage),
            inputs: self.inputs(stage),
            result,
        });
    }

    // Questions about the current state

    fn first_unmet(&self) -> Option<Stage> {
        Stage::ORDER
            .into_iter()
            .find(|stage| self.applies(*stage) && !self.acceptable(*stage))
    }

    fn applies(&self, stage: Stage) -> bool {
        match stage {
            Stage::ArbitratePlan => {
                !self.objections().is_empty()
                    && (self.counters.plan_corrections >= self.process.limits.plan_corrections
                        || self.validity(Stage::ArbitratePlan) == Validity::Valid)
            }
            Stage::Challenge => !self.challenged.is_empty(),
            Stage::Arbitrate => !self.disputed().is_empty(),
            _ => true,
        }
    }

    fn acceptable(&self, stage: Stage) -> bool {
        match self.valid_result(stage) {
            None => false,
            Some(StageResult::CheckPlan(objections)) => {
                if objections.is_empty() {
                    self.plan().is_some_and(|p| p.missing_information.is_none())
                } else {
                    self.applies(Stage::ArbitratePlan)
                }
            }
            Some(StageResult::ArbitratePlan(arbitration)) => self.plan_settled(&arbitration),
            Some(StageResult::Test(results) | StageResult::PreMerge(results)) => {
                let passed = Some(&CheckStatus::Passed);
                self.checks_with(stage, &results, |status| status != passed)
                    .is_empty()
            }
            Some(StageResult::Review(_)) => self.evidence_lost().is_none(),
            Some(StageResult::Verdict(verdict)) => verdict == Verdict::Pass,
            Some(_) => true,
        }
    }

    /// Whether the arbiter settled every objection in favor of a plan that is itself complete.
    fn plan_settled(&self, arbitration: &PlanArbitration) -> bool {
        arbitration.missing_information.is_none()
            && self.plan().is_some_and(|p| p.missing_information.is_none())
            && self
                .objections()
                .iter()
                .zip(&arbitration.rulings)
                .all(|(objection, ruling)| policy::overrules(objection, ruling))
    }

    fn plan_blockers(&self, arbitration: &PlanArbitration) -> Vec<String> {
        let mut blockers: Vec<String> = self
            .objections()
            .iter()
            .zip(&arbitration.rulings)
            .filter(|(objection, ruling)| !policy::overrules(objection, ruling))
            .map(|(objection, _)| objection.summary.clone())
            .collect();
        if let Some(missing) = self.plan().and_then(|p| p.missing_information.as_ref()) {
            blockers.push(format!("the plan needs information: {missing}"));
        }
        blockers
    }

    /// The required checks of a stage whose status meets a condition. A check that was not reported has none.
    fn checks_with(
        &self,
        stage: Stage,
        results: &BTreeMap<String, CheckStatus>,
        condition: impl Fn(Option<&CheckStatus>) -> bool,
    ) -> Vec<String> {
        self.checks(stage)
            .filter(|(name, check)| check.required && condition(results.get(*name)))
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn without_result(&self, stage: Stage, results: &BTreeMap<String, CheckStatus>) -> Vec<String> {
        self.checks(stage)
            .filter(|(_, check)| check.required)
            .filter_map(|(name, _)| match results.get(name) {
                Some(CheckStatus::NoResult(reason)) => Some(format!("{name}: {reason}")),
                None => Some(format!("{name}: not reported")),
                _ => None,
            })
            .collect()
    }

    /// Required checks that are neither passed nor failed on the current candidate, with the reason. They stay open even
    /// while failures of other checks are being fixed.
    pub fn unresolved_checks(&self) -> Vec<String> {
        [Stage::Test, Stage::PreMerge]
            .into_iter()
            .flat_map(|stage| match self.valid_result(stage) {
                Some(StageResult::Test(results) | StageResult::PreMerge(results)) => {
                    self.without_result(stage, &results)
                }
                _ => Vec::new(),
            })
            .collect()
    }

    fn verdict(&self) -> Verdict {
        let mut verdict = Verdict::Pass;
        for tracked in self.findings.values() {
            match tracked.disposition {
                Disposition::Blocking { replan: true } => return Verdict::Replan,
                Disposition::Blocking { replan: false } => verdict = Verdict::Fix,
                _ => {}
            }
        }
        verdict
    }

    fn approval_reasons(&self) -> BTreeSet<ApprovalReason> {
        let mut reasons: BTreeSet<ApprovalReason> = self
            .flags
            .iter()
            .copied()
            .map(ApprovalReason::Flag)
            .collect();
        if let Some(candidate) = &self.candidate {
            reasons.extend(
                candidate
                    .path_reasons
                    .iter()
                    .copied()
                    .map(ApprovalReason::Path),
            );
        }
        for (id, tracked) in self.findings.iter().filter(|_| self.focused_rechecks) {
            if tracked.disagrees() {
                reasons.insert(ApprovalReason::ReviewerDisagrees(*id));
            }
        }
        reasons.extend(self.findings.iter().filter_map(|(id, tracked)| {
            policy::finding_reason(*id, tracked.kind(), tracked.disposition)
        }));
        if !self.process.checks.values().any(|check| check.required) {
            reasons.insert(ApprovalReason::NoRequiredChecks);
        }
        if self.real_runtime {
            reasons.insert(ApprovalReason::RealRuntime);
        }
        let plan = Subject::Plan(self.plan_digest());
        if self
            .decisions
            .iter()
            .any(|d| d.subject == plan && d.judgment.lasting_consequences)
        {
            reasons.insert(ApprovalReason::LastingConsequences);
        }
        reasons
    }

    /// The target must be read before the final checks and again before asking for approval. The merge itself fails if
    /// the target moved after that.
    fn target_unread(&self, stage: Stage) -> bool {
        matches!(stage, Stage::PreMerge | Stage::Approve)
            && self.target_read_for.as_ref() != Some(&self.evidence_id())
    }

    fn latest_request(&self, stage: Stage) -> u32 {
        self.requests
            .iter()
            .rev()
            .find(|r| r.stage == stage)
            .map_or(0, |r| r.number)
    }

    fn valid_result(&self, stage: Stage) -> Option<StageResult> {
        (self.validity(stage) == Validity::Valid)
            .then(|| self.latest(stage).map(|e| e.result.clone()))
            .flatten()
    }

    fn content(&self, stage: Stage) -> Digest {
        Digest::of(&self.latest(stage).map(|e| &e.result))
    }

    /// The latest plan, whether or not it was accepted.
    pub fn plan(&self) -> Option<&Plan> {
        match self.latest(Stage::Plan).map(|e| &e.result) {
            Some(StageResult::Plan(plan)) => Some(plan),
            _ => None,
        }
    }

    fn plan_digest(&self) -> Digest {
        Digest::of(&self.plan())
    }

    fn objections(&self) -> Vec<Objection> {
        match self.valid_result(Stage::CheckPlan) {
            Some(StageResult::CheckPlan(objections)) => objections,
            _ => Vec::new(),
        }
    }

    fn commit(&self) -> String {
        self.candidate
            .as_ref()
            .map(|c| c.commit.clone())
            .unwrap_or_default()
    }

    fn checks(&self, stage: Stage) -> impl Iterator<Item = (&String, &Check)> {
        checks_of(&self.process, stage)
    }

    /// The last review, if the next one may be limited to what changed since. A new plan, a new base or a person's
    /// request calls for a full review. A check that ceased to pass only concerns what relied on it.
    fn focused_since(&self, stage: Stage) -> Option<&Reviewed> {
        let full = |request: &Request| {
            request.stage == Stage::Review && !matches!(request.cause, Cause::EvidenceLost { .. })
        };
        self.reviewed.as_ref().filter(|reviewed| {
            stage == Stage::Review
                && !self
                    .requests
                    .iter()
                    .any(|r| r.number > reviewed.answers && full(r))
                && reviewed.plan == self.plan_digest()
                && reviewed.base == self.process.base
        })
    }

    fn items_to_assess(&self) -> impl Iterator<Item = &String> {
        let last = self.focused_since(Stage::Review);
        let carries_over = move |item: &String, digest: &Digest| {
            last.is_some_and(|reviewed| {
                reviewed.inventory.get(item) == Some(digest)
                    && !self.replacement_lost(reviewed, item)
            })
        };
        self.candidate
            .iter()
            .flat_map(|candidate| &candidate.inventory)
            .filter(move |(item, digest)| !carries_over(item, digest))
            .map(|(item, _)| item)
    }

    fn is_changed(&self, item: &str) -> bool {
        let candidate = self.candidate.as_ref();
        candidate.is_some_and(|c| c.inventory.contains_key(item))
    }

    /// What has to be assessed even if it is the same as in the base now. The last review saw it changed, and the base has
    /// moved since: the target may contain the same change now, or it was lost when conflicts were resolved. Or that had
    /// happened before, and it was back in between. Or checks replace it, and this is a full review or none of them passes
    /// any more.
    fn items_gone(&self) -> impl Iterator<Item = &String> {
        let full = self.focused_since(Stage::Review).is_none();
        let gone = self.reviewed.iter().flat_map(move |reviewed| {
            let moved = reviewed.base != self.process.base;
            let changed = reviewed.inventory.keys();
            let changed = changed.filter(move |item| moved || reviewed.gone.contains(*item));
            let replaced = reviewed.replacements.keys().filter(move |item| {
                !reviewed.inventory.contains_key(*item)
                    && (full || self.replacement_lost(reviewed, item))
            });
            changed.chain(replaced)
        });
        gone.filter(|item| !self.is_changed(item))
    }

    /// The questions a finding poses: its content, how serious it is, and whatever reopened it. Other words alone do not
    /// make it a new question.
    fn questions(&self, ids: &[FindingId]) -> Digest {
        let questions: Vec<_> = ids
            .iter()
            .map(|id| {
                let tracked = &self.findings[id];
                let seriousness = (tracked.kind(), tracked.severity());
                (id, &tracked.finding, seriousness, &tracked.reopened)
            })
            .collect();
        Digest::of(&questions)
    }

    fn inputs(&self, stage: Stage) -> Inputs {
        let process = &self.process;
        let plan = || (Input::Plan, self.plan_digest());
        let base = || (Input::Base, Digest::of(&process.base));
        let candidate = || (Input::Candidate, Digest::of(&self.commit()));
        let definition = |digest: &Digest| (Input::Definition, digest.clone());
        match stage {
            Stage::Plan => Inputs::from([(Input::Task, self.task.clone())]),
            Stage::CheckPlan => Inputs::from([plan(), base(), definition(&process.plan_checker)]),
            Stage::ArbitratePlan => Inputs::from([
                plan(),
                base(),
                (Input::Answers, self.content(Stage::CheckPlan)),
                definition(&process.arbiter),
            ]),
            Stage::Implement => Inputs::from([plan()]),
            Stage::Test | Stage::PreMerge => Inputs::from([
                candidate(),
                base(),
                (
                    Input::Checks,
                    Digest::of(&self.checks(stage).collect::<Vec<_>>()),
                ),
                (Input::Environment, process.environment.clone()),
            ]),
            Stage::Review => Inputs::from([
                candidate(),
                base(),
                plan(),
                (
                    Input::Inventory,
                    Digest::of(&self.candidate.as_ref().map(|c| &c.inventory)),
                ),
                definition(&process.reviewer),
            ]),
            Stage::Challenge => Inputs::from([
                candidate(),
                (Input::Findings, self.questions(&self.challenged)),
                (
                    Input::BlockingSeverity,
                    Digest::of(&process.blocking_severity),
                ),
                definition(&process.challenger),
            ]),
            Stage::Arbitrate => Inputs::from([
                candidate(),
                (Input::Findings, self.questions(&self.disputed())),
                (Input::Answers, self.content(Stage::Challenge)),
                definition(&process.arbiter),
            ]),
            Stage::Verdict => {
                let findings: Vec<_> = self
                    .findings
                    .iter()
                    .map(|(id, tracked)| (id, tracked.disposition))
                    .collect();
                Inputs::from([candidate(), (Input::Findings, Digest::of(&findings))])
            }
            Stage::Approve | Stage::Merge => self.approval_inputs(),
        }
    }

    fn approval_inputs(&self) -> Inputs {
        let evidence: Vec<_> = Stage::ORDER
            .into_iter()
            .filter(|stage| *stage < Stage::Approve)
            .map(|stage| self.content(stage))
            .collect();
        Inputs::from([
            (Input::Candidate, Digest::of(&self.commit())),
            (Input::Base, Digest::of(&self.process.base)),
            (Input::Policy, self.process.approval_policy.clone()),
            (
                Input::Evidence,
                Digest::of(&(evidence, self.approval_reasons())),
            ),
        ])
    }
}

/// What an answer must not leave open. Without it, the attempt is incomplete.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Demands {
    /// In this order, one ruling for each.
    pub objections: Vec<Objection>,
    /// Changed files that a review has to assess.
    pub items: BTreeSet<String>,
    pub findings: BTreeSet<FindingId>,
    /// Those of the findings that nothing can have fixed, because the candidate is the one on which they were seen.
    pub unfixed: BTreeSet<FindingId>,
}

struct Incomplete(String);

/// Why a finding that was closed is open again.
fn again(finding: &Finding) -> Vec<Reference> {
    let said = Reference::Text(format!("raised again: {}", finding.summary));
    [said].into_iter().chain(finding.evidence.clone()).collect()
}

/// Which finding a raised entry is about (#53).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Earlier(FindingId),
    New(FindingId),
}

/// The content order in which the answers of one review are judged: validation first, then the more severe, then by
/// content. It does not depend on the order in which they were given.
fn order(a: &Raised, b: &Raised) -> std::cmp::Ordering {
    let validation = |r: &Raised| r.finding.kind != FindingKind::Validation;
    let text = |r: &Raised| serde_json::to_string(r).unwrap_or_default();
    validation(a)
        .cmp(&validation(b))
        .then_with(|| b.finding.severity.cmp(&a.finding.severity))
        .then_with(|| text(a).cmp(&text(b)))
}

/// Whether an answer about a finding states its value and cites something that shows the new part, which was never cited
/// about the finding before.
fn grounded(tracked: &TrackedFinding, evidence: &[Reference], value: &Option<String>) -> bool {
    value.as_ref().is_some_and(|v| !v.trim().is_empty())
        && evidence
            .iter()
            .any(|r| supported(std::slice::from_ref(r)) && !tracked.cited.contains(r))
}

/// The checks triggered by a stage under this process definition.
pub fn checks_of(process: &Process, stage: Stage) -> impl Iterator<Item = (&String, &Check)> {
    let trigger = match stage {
        Stage::PreMerge => Trigger::PreMerge,
        _ => Trigger::PostImplementation,
    };
    process
        .checks
        .iter()
        .filter(move |(_, check)| check.run_on.contains(&trigger))
}
