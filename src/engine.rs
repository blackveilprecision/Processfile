//! The state machine of one run: find the first obligation without valid, acceptable evidence (§1).
//!
//! `Run::next` says what to do and `Run::apply` records what happened. Both depend only on the run itself, so the same
//! events always lead to the same state.

use crate::model::*;
use crate::policy::{self, ApprovalReason, Disposition};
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
    fn stage(&self) -> Stage {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Pass,
    Fix,
    Replan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub by_person: bool,
    pub reasons: BTreeSet<ApprovalReason>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Checks of this stage failed.
    ChecksFailed(Stage),
    Findings,
    Person(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedFinding {
    pub finding: Finding,
    pub disposition: Disposition,
    /// The evidence behind the disposition.
    pub basis: Vec<String>,
    /// Why it was reopened, each time. New evidence makes it a new question for the challenger.
    pub reopened: Vec<Vec<String>>,
    /// The last commit on which a reviewer saw it.
    pub seen_in: String,
}

/// A decision made under remaining uncertainty. Entries are never changed or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionalDecision {
    pub subject: Subject,
    pub candidate: Option<String>,
    pub judgment: Judgment,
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
    UsageLimited { resets_at: Option<String> },
    Blocked(String),
    RetriesExhausted(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wait {
    Approval(BTreeSet<ApprovalReason>),
    MissingInformation(String),
    Limit(Limit),
    UnknownMergeOutcome,
}

/// One attempt to carry out. The caller returns it with the outcome, so that evidence keeps the inputs it was really
/// based on even if the run has moved on meanwhile.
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
    Run(Work),
    /// Read the target branch and report `Event::TargetRead`.
    ReadTarget,
    /// Merge the latest target into the candidate, resolving conflicts, and report `Event::Refreshed`.
    Refresh,
    /// Nothing until the status changes.
    Wait,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Completed {
        result: StageResult,
        flags: BTreeSet<Flag>,
    },
    /// Malformed or unfinished output.
    Incomplete(String),
    Interrupted,
    FailedToStart(String),
    UsageLimited {
        resets_at: Option<String>,
    },
    /// Retrying cannot help until something outside the run changes.
    Blocked(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Finished {
        work: Work,
        end: End,
    },
    TargetRead {
        moved: bool,
    },
    Refreshed {
        process: Process,
        candidate: Candidate,
    },
    Resumed,
    /// A person's decision, made for the evidence with this identifier.
    Decided {
        evidence: Digest,
        action: Action,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Approve,
    Fix(String),
    Replan(String),
    /// Repeat this stage. Plans and candidates are repeated with `Replan` and `Fix`.
    Repeat(Stage, String),
    /// Renew the limit, or repeat the merge, that the run is waiting for.
    Retry,
    Cancel,
}

/// The event does not apply. The run is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Based on evidence, or an attempt, that is no longer current.
    Stale,
    NotApplicable,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    task: Digest,
    process: Process,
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
    renewed: BTreeMap<Limit, u32>,
    reviewed: Option<Reviewed>,
    /// The commit whose rejection led to the last replan.
    replanned_for: Option<String>,
    target_moved: bool,
    /// The evidence for which the target was last found unmoved.
    target_read_for: Option<Digest>,
}

impl Run {
    pub fn new(task: &str, process: Process) -> Self {
        Run {
            task: Digest::of(task),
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
            renewed: BTreeMap::new(),
            reviewed: None,
            replanned_for: None,
            target_moved: false,
            target_read_for: None,
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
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

    pub fn findings(&self) -> &BTreeMap<FindingId, TrackedFinding> {
        &self.findings
    }

    pub fn decisions(&self) -> &[ProvisionalDecision] {
        &self.decisions
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    /// Identifies the evidence a person decides on. It changes whenever any of that evidence does.
    pub fn evidence_id(&self) -> Digest {
        Digest::of(&(self.approval_inputs(), &self.requests))
    }

    /// The validity of a stage's latest evidence, with the reason if it is not valid.
    pub fn validity(&self, stage: Stage) -> Validity {
        let Some(evidence) = self.latest(stage) else {
            return Validity::Missing;
        };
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
        let Some(stage) = self.first_unmet() else {
            return Next::Wait;
        };
        if stage >= Stage::PreMerge && self.target_moved {
            return Next::Refresh;
        }
        if self.target_unread(stage) {
            return Next::ReadTarget;
        }
        Next::Run(Work {
            stage,
            attempt: self.counters.attempts + self.counters.interruptions + 1,
            answers: self.latest_request(stage),
            inputs: self.inputs(stage),
            since: self
                .focused_since(stage)
                .map(|reviewed| reviewed.commit.clone()),
        })
    }

    pub fn apply(&mut self, event: Event) -> Result<(), Refused> {
        if matches!(self.status, Status::Completed | Status::Stopped) {
            return Err(Refused::NotApplicable);
        }
        match event {
            Event::Finished { work, end } => self.finish(work, end)?,
            Event::TargetRead { moved } => {
                if self.next() != Next::ReadTarget {
                    return Err(Refused::NotApplicable);
                }
                self.target_moved = moved;
                self.target_read_for = Some(self.evidence_id());
            }
            Event::Refreshed { process, candidate } => {
                if self.next() != Next::Refresh {
                    return Err(Refused::NotApplicable);
                }
                self.process = process;
                self.candidate = Some(candidate);
                self.target_moved = false;
                self.counters.refreshes += 1;
                self.counters.refreshes_in_a_row += 1;
                self.counters.plan_corrections = 0;
                self.counters.reconciliations = 0;
            }
            Event::Resumed => {
                if !matches!(self.status, Status::Paused { .. }) {
                    return Err(Refused::NotApplicable);
                }
                self.counters.failures_in_a_row = 0;
                self.status = Status::Running;
            }
            Event::Decided { evidence, action } => self.decide(&evidence, action)?,
        }
        self.advance();
        Ok(())
    }

    // Outcomes of attempts

    fn finish(&mut self, work: Work, end: End) -> Result<(), Refused> {
        if work.attempt != self.counters.attempts + self.counters.interruptions + 1 {
            return Err(Refused::Stale);
        }
        if let End::Completed { result, .. } = &end
            && result.stage() != work.stage
        {
            return Err(Refused::NotApplicable);
        }
        let stage = work.stage;
        let failure = match end {
            End::Completed { result, flags } => {
                // Flags count even if the rest of the result does not.
                self.flags.extend(flags);
                match self.record(work, result) {
                    Ok(()) => {
                        self.counters.attempts += 1;
                        self.counters.failures_in_a_row = 0;
                        return Ok(());
                    }
                    Err(Unusable::Incomplete(reason)) => {
                        self.counters.attempts += 1;
                        reason
                    }
                    Err(Unusable::Blocked(reason)) => {
                        self.counters.interruptions += 1;
                        self.pause(stage, PauseReason::Blocked(reason));
                        return Ok(());
                    }
                }
            }
            End::Incomplete(reason) => {
                self.counters.attempts += 1;
                reason
            }
            End::Interrupted => {
                self.counters.interruptions += 1;
                "interrupted".into()
            }
            End::FailedToStart(reason) => {
                self.counters.interruptions += 1;
                reason
            }
            End::UsageLimited { resets_at } => {
                self.counters.interruptions += 1;
                self.pause(stage, PauseReason::UsageLimited { resets_at });
                return Ok(());
            }
            End::Blocked(reason) => {
                self.counters.interruptions += 1;
                self.pause(stage, PauseReason::Blocked(reason));
                return Ok(());
            }
        };
        self.counters.failures_in_a_row += 1;
        if self.counters.failures_in_a_row > self.process.limits.retries {
            self.pause(stage, PauseReason::RetriesExhausted(failure));
        }
        Ok(())
    }

    /// A pause never hides that a person is needed.
    fn pause(&mut self, stage: Stage, reason: PauseReason) {
        if self.status == Status::Running {
            self.status = Status::Paused { stage, reason };
        }
    }

    fn record(&mut self, work: Work, result: StageResult) -> Result<(), Unusable> {
        let evidence = Evidence {
            stage: work.stage,
            attempt: work.attempt,
            answers: work.answers,
            inputs: work.inputs,
            result,
        };
        // What happened to the target is a fact, even if a person asked for something else meanwhile.
        match &evidence.result {
            StageResult::Merge(MergeResult::Merged(_)) => {
                self.evidence.push(evidence);
                self.status = Status::Completed;
                return Ok(());
            }
            StageResult::Merge(MergeResult::TargetMoved) => {
                self.target_moved = true;
                return Ok(());
            }
            StageResult::Merge(MergeResult::Unknown) => {
                self.status = Status::AwaitingHuman(Wait::UnknownMergeOutcome);
                return Ok(());
            }
            _ => {}
        }
        let current = evidence.answers == self.latest_request(evidence.stage)
            && evidence.inputs == self.inputs(evidence.stage);
        if !current {
            // Kept as history. It is already stale or superseded, so it decides nothing.
            self.evidence.push(evidence);
            return Ok(());
        }
        self.require_complete(&evidence.result)?;
        let result = evidence.result.clone();
        self.evidence.push(evidence);
        match result {
            StageResult::Plan(plan) => {
                let subject = Subject::Plan(Digest::of(&plan));
                for judgment in plan.assumptions {
                    self.decided(subject.clone(), judgment);
                }
            }
            StageResult::ArbitratePlan(arbitration) if self.plan_settled(&arbitration) => {
                let subject = Subject::Plan(self.plan_digest());
                for ruling in arbitration.rulings {
                    if let PlanRuling::Proceed(judgment) = ruling {
                        self.decided(subject.clone(), judgment);
                    }
                }
            }
            StageResult::Implement(candidate) => self.candidate = Some(candidate),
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
    fn require_complete(&self, result: &StageResult) -> Result<(), Unusable> {
        let incomplete = |what: &str| Err(Unusable::Incomplete(what.to_string()));
        match result {
            StageResult::ArbitratePlan(arbitration)
                if arbitration.missing_information.is_none()
                    && arbitration.rulings.len() != self.objections().len() =>
            {
                incomplete("the arbiter did not answer every objection")
            }
            StageResult::Test(results) | StageResult::PreMerge(results) => {
                let required: Vec<_> = self
                    .checks(result.stage())
                    .filter(|(_, check)| check.required)
                    .map(|(name, _)| (name, results.get(name)))
                    .collect();
                if required.iter().any(|(_, status)| status.is_none()) {
                    return incomplete("a required check has no result");
                }
                if failed(self.checks(result.stage()), results) {
                    return Ok(());
                }
                for (name, status) in required {
                    if let Some(CheckStatus::NoResult(reason)) = status {
                        return Err(Unusable::Blocked(format!("{name}: {reason}")));
                    }
                }
                Ok(())
            }
            StageResult::Review(review) => {
                if self
                    .items_to_assess()
                    .any(|item| !review.assessments.contains_key(item))
                {
                    return incomplete("a changed test or shared file was not assessed");
                }
                let commit = self.commit();
                for (id, tracked) in &self.findings {
                    if !tracked.disposition.needs_recheck() {
                        continue;
                    }
                    match review.rechecks.get(id) {
                        None => return incomplete("an earlier finding was not answered"),
                        Some(Recheck::Fixed { evidence })
                            if !supported(evidence) || tracked.seen_in == commit =>
                        {
                            return incomplete(
                                "a finding was called fixed without a supported fix",
                            );
                        }
                        Some(_) => {}
                    }
                }
                Ok(())
            }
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

    fn decided(&mut self, subject: Subject, judgment: Judgment) {
        let decision = ProvisionalDecision {
            subject,
            candidate: self.candidate.as_ref().map(|c| c.commit.clone()),
            judgment,
        };
        if !self.decisions.contains(&decision) {
            self.decisions.push(decision);
        }
    }

    // Findings

    fn reviewed(&mut self, review: Review) {
        let commit = self.commit();
        for (id, recheck) in review.rechecks {
            let Some(tracked) = self.findings.get_mut(&id) else {
                continue;
            };
            let reopen = match recheck {
                Recheck::Fixed { evidence } => {
                    tracked.disposition = Disposition::Fixed;
                    tracked.basis = evidence;
                    continue;
                }
                Recheck::Holds { evidence } if supported(&evidence) => None,
                Recheck::Holds { .. } => {
                    Some(vec!["not shown that the decision still applies".into()])
                }
                Recheck::Reopened { evidence } => Some(evidence),
            };
            tracked.seen_in = commit.clone();
            match reopen {
                Some(evidence) if tracked.disposition.settled() => {
                    tracked.disposition = Disposition::Open;
                    tracked.reopened.push(evidence);
                }
                _ if tracked.disposition == Disposition::Disputed => {
                    tracked.disposition = Disposition::Open;
                }
                _ => {}
            }
        }
        for finding in review.findings {
            self.raise(finding, &commit);
        }
        for (item, assessment) in review.assessments {
            if let Assessment::ValidationLost(reason) = assessment {
                let finding = Finding {
                    kind: FindingKind::Validation,
                    severity: self.process.blocking_severity,
                    summary: format!("{item}: {reason}"),
                };
                self.raise(finding, &commit);
            }
        }
        self.challenged = self
            .findings
            .iter()
            .filter(|(_, tracked)| tracked.disposition == Disposition::Open)
            .map(|(id, _)| *id)
            .collect();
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
        });
        self.settle_findings();
    }

    /// A finding is identified by its content, so raising it again does not create another one.
    fn raise(&mut self, finding: Finding, commit: &str) {
        let blocks = finding.kind == FindingKind::Validation
            || finding.severity >= self.process.blocking_severity;
        let disposition = if blocks {
            Disposition::Open
        } else {
            Disposition::Minor
        };
        let known = self.findings.values_mut().find(|t| t.finding == finding);
        if let Some(tracked) = known {
            tracked.seen_in = commit.to_string();
            match tracked.disposition {
                Disposition::Fixed => {
                    tracked.disposition = disposition;
                    tracked.reopened.push(vec!["raised again".into()]);
                }
                Disposition::Minor => tracked.disposition = disposition,
                _ => {}
            }
            return;
        }
        self.findings.insert(
            FindingId(self.findings.len() as u32 + 1),
            TrackedFinding {
                finding,
                disposition,
                basis: Vec::new(),
                reopened: Vec::new(),
                seen_in: commit.to_string(),
            },
        );
    }

    /// Applies the valid challenge, then the valid arbitration, to the findings of the current review. After a repeated
    /// review with the same questions, the earlier answers are still valid and apply again.
    fn settle_findings(&mut self) {
        if let Some(StageResult::Challenge(answers)) = self.valid_result(Stage::Challenge) {
            for (id, answer) in answers {
                if let Some(tracked) = self.findings.get_mut(&id)
                    && self.challenged.contains(&id)
                {
                    tracked.disposition = policy::after_challenge(tracked.finding.kind, &answer);
                    tracked.basis = answer.evidence;
                }
            }
        }
        if let Some(StageResult::Arbitrate(rulings)) = self.valid_result(Stage::Arbitrate) {
            let disputed = self.disputed();
            for (id, ruling) in rulings {
                let Some(tracked) = self
                    .findings
                    .get_mut(&id)
                    .filter(|_| disputed.contains(&id))
                else {
                    continue;
                };
                let (disposition, provisional) =
                    policy::after_arbitration(tracked.finding.kind, &ruling);
                tracked.disposition = disposition;
                tracked.basis = ruling.answer.evidence;
                if provisional {
                    self.decided(Subject::Finding(id), ruling.judgment);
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
                let kind = self.findings[id].finding.kind;
                answers.get(id).is_some_and(|answer| {
                    policy::after_challenge(kind, answer) == Disposition::Disputed
                })
            })
            .copied()
            .collect()
    }

    // Human decisions

    fn decide(&mut self, evidence: &Digest, action: Action) -> Result<(), Refused> {
        if *evidence != self.evidence_id() {
            return Err(Refused::Stale);
        }
        match action {
            Action::Cancel => {
                self.status = Status::Stopped;
                return Ok(());
            }
            Action::Approve => {
                let Status::AwaitingHuman(Wait::Approval(reasons)) = &self.status else {
                    return Err(Refused::NotApplicable);
                };
                let approval = Approval {
                    by_person: true,
                    reasons: reasons.clone(),
                };
                self.compute(StageResult::Approve(approval));
            }
            Action::Fix(message) => {
                if self.candidate.is_none() {
                    return Err(Refused::NotApplicable);
                }
                self.request(Stage::Implement, Cause::Person(message));
            }
            Action::Replan(message) => self.replan(Cause::Person(message)),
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
            Action::Retry => match &self.status {
                Status::AwaitingHuman(Wait::Limit(limit)) => {
                    *self.renewed.entry(*limit).or_default() += 1;
                }
                Status::AwaitingHuman(Wait::UnknownMergeOutcome) => {}
                _ => return Err(Refused::NotApplicable),
            },
        }
        self.counters.failures_in_a_row = 0;
        self.status = Status::Running;
        Ok(())
    }

    // Progress

    /// Computes what needs no work from outside, turns rejections into requests, and stops at the first obligation that
    /// needs an attempt or a person. Each round adds evidence or a request, or stops, so the loop ends.
    fn advance(&mut self) {
        while self.status == Status::Running {
            let Some(stage) = self.first_unmet() else {
                self.status = Status::Completed;
                return;
            };
            if self.validity(stage) == Validity::Valid {
                self.react(stage);
                continue;
            }
            if stage >= Stage::PreMerge && self.target_moved {
                if self.exhausted(Limit::Refreshes, self.counters.refreshes_in_a_row) {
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
                            by_person: false,
                            reasons,
                        }));
                    } else {
                        // A current candidate was established. The base may move freely while a person decides.
                        self.counters.refreshes_in_a_row = 0;
                        self.status = Status::AwaitingHuman(Wait::Approval(reasons));
                    }
                }
                _ => {
                    if self.exhausted(Limit::StageAttempts, self.counters.attempts) {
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
                } else if self.exhausted(Limit::Reconciliations, self.counters.reconciliations) {
                    self.status = Status::AwaitingHuman(Wait::Limit(Limit::Reconciliations));
                } else {
                    self.counters.reconciliations += 1;
                    self.request(Stage::Plan, Cause::Reconcile);
                }
            }
            Some(StageResult::Test(_)) => {
                if self.counters.test_repairs < limits.validation_repairs {
                    self.counters.test_repairs += 1;
                    self.request(Stage::Implement, Cause::ChecksFailed(stage));
                } else {
                    self.replan_within_limit(Cause::ChecksFailed(stage));
                }
            }
            Some(StageResult::PreMerge(_)) => {
                if self.counters.pre_merge_repairs < limits.validation_repairs {
                    self.counters.pre_merge_repairs += 1;
                    self.request(Stage::Implement, Cause::ChecksFailed(stage));
                } else {
                    self.replan_within_limit(Cause::ChecksFailed(stage));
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
            _ => unreachable!("only these results can be valid and unacceptable"),
        }
    }

    fn replan_within_limit(&mut self, cause: Cause) {
        if self.replanned_for.as_ref() == Some(&self.commit()) {
            // The replan returned the same plan, so the same candidate failed again. It needs a fix, not another plan.
            self.replanned_for = None;
            self.request(Stage::Implement, cause);
        } else if self.exhausted(Limit::Replans, self.counters.replans) {
            self.status = Status::AwaitingHuman(Wait::Limit(Limit::Replans));
        } else {
            self.counters.replans += 1;
            self.replanned_for = Some(self.commit());
            self.replan(cause);
        }
    }

    fn replan(&mut self, cause: Cause) {
        self.counters.plan_corrections = 0;
        self.counters.reconciliations = 0;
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

    fn request(&mut self, stage: Stage, cause: Cause) {
        let source = match cause {
            Cause::PlanRejected => Some(Stage::CheckPlan),
            Cause::Reconcile => Some(Stage::ArbitratePlan),
            Cause::ChecksFailed(stage) => Some(stage),
            Cause::Findings => Some(Stage::Verdict),
            Cause::Person(_) => None,
        };
        let evidence =
            source.and_then(|source| self.evidence.iter().rposition(|e| e.stage == source));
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

    fn exhausted(&self, limit: Limit, used: u32) -> bool {
        let limits = &self.process.limits;
        let allowed = match limit {
            Limit::Reconciliations => limits.reconciliations,
            Limit::Replans => limits.replans,
            Limit::Refreshes => limits.refreshes,
            Limit::StageAttempts => limits.stage_attempts,
        };
        used >= allowed * (1 + self.renewed.get(&limit).copied().unwrap_or(0))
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
                !failed(self.checks(stage), &results)
            }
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
        reasons.extend(self.findings.iter().filter_map(|(id, tracked)| {
            policy::finding_reason(*id, tracked.finding.kind, tracked.disposition)
        }));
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

    fn latest(&self, stage: Stage) -> Option<&Evidence> {
        self.evidence.iter().rev().find(|e| e.stage == stage)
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

    fn plan(&self) -> Option<&Plan> {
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
        let trigger = match stage {
            Stage::PreMerge => Trigger::PreMerge,
            _ => Trigger::PostImplementation,
        };
        self.process
            .checks
            .iter()
            .filter(move |(_, check)| check.run_on.contains(&trigger))
    }

    /// The last review, if the next one may be limited to what changed since. A new plan, a new base or a person's
    /// request calls for a full review.
    fn focused_since(&self, stage: Stage) -> Option<&Reviewed> {
        self.reviewed.as_ref().filter(|reviewed| {
            stage == Stage::Review
                && reviewed.answers == self.latest_request(Stage::Review)
                && reviewed.plan == self.plan_digest()
                && reviewed.base == self.process.base
        })
    }

    fn items_to_assess(&self) -> impl Iterator<Item = &String> {
        let known = self.focused_since(Stage::Review).map(|r| &r.inventory);
        self.candidate
            .iter()
            .flat_map(|candidate| &candidate.inventory)
            .filter(move |(item, digest)| known.and_then(|k| k.get(*item)) != Some(*digest))
            .map(|(item, _)| item)
    }

    /// The questions a finding poses: its content, and whatever reopened it.
    fn questions(&self, ids: &[FindingId]) -> Digest {
        let questions: Vec<_> = ids
            .iter()
            .map(|id| (id, &self.findings[id].finding, &self.findings[id].reopened))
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

enum Unusable {
    Incomplete(String),
    Blocked(String),
}

fn failed<'a>(
    mut checks: impl Iterator<Item = (&'a String, &'a Check)>,
    results: &BTreeMap<String, CheckStatus>,
) -> bool {
    checks.any(|(name, check)| check.required && results.get(name) == Some(&CheckStatus::Failed))
}
