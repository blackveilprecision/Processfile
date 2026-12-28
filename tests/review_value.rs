//! Measurements of focused rechecks (#53) in matched, disposable mock fixtures, with the opt-in off and on. Nothing here is
//! launched for real. The counts are explained in docs/review-value.md.
mod common;

use Stage::*;
use common::*;
use processfile::engine::*;
use processfile::model::*;
use processfile::policy::{ApprovalReason, Disposition};
use processfile::settings::{Grant, Permission};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Defect = &'static str;
type Results = BTreeMap<String, CheckStatus>;

/// A matched setup. Everything the responder does depends on it and on the run, never on the opt-in.
struct Fixture {
    limits: fn() -> Limits,
    keep_limits: fn(&mut Process),
    /// Answers for successive target reads; `false` when used up.
    moves: Vec<bool>,
    refreshes: Vec<Refreshing>,
    expected_pauses: Vec<(Stage, PauseReason)>,
    /// Present in the first candidate.
    seeded: Vec<Defect>,
    /// What the refresh brings.
    brought: Vec<Defect>,
    /// Fixing the first introduces the second.
    ties: Vec<(Defect, Defect)>,
    /// The finding summaries that name each defect.
    names: Vec<(Defect, &'static str)>,
    /// Minor objections that a challenger accepts as worth a fix once they are raised to blocking severity.
    narrow: Vec<&'static str>,
    /// Findings whose refutation cites a check that passed.
    check_cited: Vec<(&'static str, &'static str)>,
    review: fn(&Seen) -> Vec<Raised>,
    test: fn(&Seen) -> Results,
}

impl Fixture {
    fn process(&self) -> Process {
        let mut process = process("base");
        process.limits = (self.limits)();
        process
    }

    fn named(&self, summary: &str) -> Option<Defect> {
        self.names
            .iter()
            .find(|(_, s)| *s == summary)
            .map(|(d, _)| *d)
    }
}

/// What the responder knows of the world besides the run.
struct Seen<'a> {
    run: &'a Run,
    present: BTreeSet<Defect>,
    /// The defects that the Implement which made this candidate removed.
    removed: BTreeSet<Defect>,
    /// Tests run on this candidate before this one.
    tests_here: u32,
    refreshed: bool,
    first_after_refresh: bool,
}

#[derive(Default)]
struct World {
    defects: BTreeMap<String, BTreeSet<Defect>>,
    removed: BTreeMap<String, BTreeSet<Defect>>,
    implemented: u32,
    refreshes: u32,
    reviews_since_refresh: u32,
    tests: BTreeMap<String, u32>,
}

impl World {
    fn commit(run: &Run) -> Option<String> {
        run.candidate().map(|c| c.commit.clone())
    }

    fn present(&self, f: &Fixture, run: &Run) -> BTreeSet<Defect> {
        match Self::commit(run) {
            Some(commit) => self.defects[&commit].clone(),
            None => f.seeded.iter().copied().collect(),
        }
    }

    fn seen<'a>(&self, f: &Fixture, run: &'a Run) -> Seen<'a> {
        let commit = Self::commit(run).unwrap_or_default();
        Seen {
            run,
            present: self.present(f, run),
            removed: self.removed.get(&commit).cloned().unwrap_or_default(),
            tests_here: self.tests.get(&commit).copied().unwrap_or(0),
            refreshed: self.refreshes > 0,
            first_after_refresh: self.refreshes > 0 && self.reviews_since_refresh == 0,
        }
    }
}

/// What a drive came to.
#[derive(Default, Debug)]
struct Tally {
    trace: Vec<Stage>,
    /// Launches before the first refresh.
    before_refresh: Option<usize>,
    /// For each review: the scope, whether it came after the refresh, and the findings it had to recheck.
    reviews: Vec<(Option<String>, bool, BTreeSet<FindingId>)>,
    /// Repetitions raised, held and acted on: before and after the refresh.
    raised: [u32; 2],
    held: [u32; 2],
    acted: [u32; 2],
    found: BTreeSet<Defect>,
    missed: BTreeSet<Defect>,
    resumed: u32,
    personal: u32,
    refused: u32,
    reasons: Vec<BTreeSet<ApprovalReason>>,
    /// The findings right after each challenge.
    challenged: Vec<BTreeMap<FindingId, TrackedFinding>>,
    /// The failures of the run after each review.
    failures_after_review: Vec<usize>,
    final_checks: Results,
    end: String,
    run: Option<Run>,
}

impl Tally {
    fn count(&self, stage: Stage) -> usize {
        self.trace.iter().filter(|s| **s == stage).count()
    }

    fn after_refresh(&self) -> &[Stage] {
        &self.trace[self.before_refresh.unwrap_or(self.trace.len())..]
    }

    fn total(&self) -> usize {
        self.trace.len()
    }

    /// The stage launched 25th, which passes #43's budget of 24, if there is one.
    fn over_budget(&self) -> Option<Stage> {
        self.trace.get(24).copied()
    }

    fn rounds(&self) -> usize {
        self.count(Implement).saturating_sub(1)
    }

    fn run(&self) -> &Run {
        self.run.as_ref().unwrap()
    }

    fn deferred(&self) -> usize {
        let findings = self.run().findings().values();
        findings
            .filter(|t| t.disposition == Disposition::Minor)
            .count()
    }

    /// The pinned summary.
    fn line(&self) -> String {
        let stages = [
            Plan, CheckPlan, Implement, Test, Review, Challenge, Arbitrate, PreMerge, Merge,
        ];
        let per: Vec<_> = stages
            .iter()
            .map(|s| format!("{s:?}={}", self.count(*s)))
            .collect();
        let after = self.after_refresh();
        format!(
            "launches={} [{}] after_refresh={} plan_after_refresh={} launch_25={:?} rounds={} raised={:?} held={:?} \
             acted={:?} found={:?} missed={:?} deferred={} resumed={} personal={} refused={} end={}",
            self.total(),
            per.join(" "),
            after.len(),
            after.iter().filter(|s| **s == Plan).count(),
            self.over_budget(),
            self.rounds(),
            self.raised,
            self.held,
            self.acted,
            self.found,
            self.missed,
            self.deferred(),
            self.resumed,
            self.personal,
            self.refused,
            self.end
        )
    }
}

fn raised(
    finding: Finding,
    relation: Relation,
    follow: (&str, &str),
    value: Option<&str>,
) -> Raised {
    Raised {
        finding,
        relation: Some(relation),
        follow_up: Some(FollowUp {
            when: follow.0.into(),
            action: follow.1.into(),
        }),
        value: value.map(Into::into),
    }
}

fn at(path: &str, line: u32) -> Vec<Reference> {
    vec![Reference::File {
        path: path.into(),
        lines: Some((line, line)),
    }]
}

fn found(summary: &str, severity: Severity, refs: Vec<Reference>) -> Finding {
    Finding {
        severity,
        evidence: refs,
        ..finding(summary)
    }
}

fn id_of(run: &Run, summary: &str) -> Option<FindingId> {
    let mut findings = run.findings().iter();
    findings
        .find(|(_, t)| t.finding.summary == summary)
        .map(|(id, _)| *id)
}

/// The same finding raised again with its own earlier evidence and no value: a bare repetition.
fn bare(run: &Run, summary: &str, severity: Severity) -> Option<Raised> {
    bare_with(run, summary, severity, ("before merge", "decide"))
}

/// The same, with the follow-up that the reviewer gave first.
fn bare_with(run: &Run, summary: &str, severity: Severity, follow: (&str, &str)) -> Option<Raised> {
    let id = id_of(run, summary)?;
    let t = &run.findings()[&id];
    let finding = Finding {
        severity,
        ..t.finding.clone()
    };
    Some(raised(finding, Relation::Continues(id), follow, None))
}

/// How often a finding was continued at blocking severity without value on this base before.
fn bare_repeats(run: &Run, id: FindingId) -> usize {
    let base = Digest::of(&run.process().base);
    let reviews = run
        .evidence()
        .iter()
        .filter(|e| e.stage == Review && e.inputs.get(&Input::Base) == Some(&base));
    reviews
        .flat_map(|e| match &e.result {
            StageResult::Review(review) => review.findings.clone(),
            _ => Vec::new(),
        })
        .filter(|r| {
            r.relation == Some(Relation::Continues(id))
                && r.finding.severity >= Severity::High
                && r.value.is_none()
        })
        .count()
}

fn passing(names: &[&str]) -> Results {
    names
        .iter()
        .map(|n| (n.to_string(), CheckStatus::Passed))
        .collect()
}

fn all_pass(_: &Seen) -> Results {
    passing(&["unit", "advice"])
}

fn limits_default() -> Limits {
    Limits::default()
}

fn keep_default(process: &mut Process) {
    process.limits = limits_default();
}

/// The answers to rechecks: open findings were fixed, settled ones are still settled, except those raised again.
fn rechecks(run: &Run, raised: &[Raised]) -> BTreeMap<FindingId, Recheck> {
    let commit = &run.candidate().unwrap().commit;
    let again: BTreeSet<_> = raised
        .iter()
        .filter_map(|r| match r.relation {
            Some(Relation::Continues(id)) => Some(id),
            _ => id_of(run, &r.finding.summary),
        })
        .collect();
    run.findings()
        .iter()
        .filter(|(id, t)| t.disposition.needs_recheck() && !again.contains(id))
        .map(|(id, t)| {
            let evidence = evidence();
            let answer = if t.disposition.settled() || t.seen_in == *commit {
                Recheck::Holds { evidence }
            } else {
                Recheck::Fixed { evidence }
            };
            (*id, answer)
        })
        .collect()
}

fn respond(f: &Fixture, world: &mut World, run: &Run, work: &Work) -> StageResult {
    let seen = world.seen(f, run);
    match work.stage {
        Plan => plan(&format!("plan {}", work.attempt)),
        CheckPlan => StageResult::CheckPlan(vec![]),
        Implement => {
            let mut present = seen.present.clone();
            let mut removed = BTreeSet::new();
            for t in run.findings().values() {
                if matches!(t.disposition, Disposition::Blocking { .. })
                    && let Some(defect) = f.named(&t.finding.summary)
                    && present.remove(defect)
                {
                    removed.insert(defect);
                }
            }
            for (fixed, introduced) in &f.ties {
                if removed.contains(fixed) {
                    present.insert(introduced);
                }
            }
            world.implemented += 1;
            let commit = format!("c{}", world.implemented);
            world.defects.insert(commit.clone(), present);
            world.removed.insert(commit.clone(), removed);
            StageResult::Implement(candidate(&commit))
        }
        Test => {
            let results = (f.test)(&seen);
            *world.tests.entry(World::commit(run).unwrap()).or_default() += 1;
            StageResult::Test(results)
        }
        Review => {
            let findings = (f.review)(&seen);
            world.reviews_since_refresh += 1;
            StageResult::Review(processfile::model::Review {
                rechecks: rechecks(run, &findings),
                findings,
                assessments: BTreeMap::new(),
            })
        }
        Challenge | Arbitrate => {
            let blocking = run.process().blocking_severity;
            let wanted = match work.stage {
                Challenge => Disposition::Open,
                _ => Disposition::Disputed,
            };
            let answers = run
                .findings()
                .iter()
                .filter(|(_, t)| t.disposition == wanted)
                .map(|(id, t)| {
                    let summary = t.finding.summary.as_str();
                    let real = f.named(summary).is_some_and(|d| seen.present.contains(d));
                    let narrow = f.narrow.contains(&summary) && t.severity() >= blocking;
                    let conclusion = match real || narrow {
                        true => Conclusion::Confirmed,
                        false => Conclusion::Refuted,
                    };
                    let cited = f.check_cited.iter().find(|(s, _)| *s == summary);
                    let evidence = match cited.filter(|_| conclusion == Conclusion::Refuted) {
                        Some((_, check)) => vec![passed_check(run, check)],
                        None => evidence(),
                    };
                    (
                        *id,
                        Answer {
                            conclusion,
                            evidence,
                        },
                    )
                });
            match work.stage {
                Challenge => StageResult::Challenge(answers.collect()),
                _ => StageResult::Arbitrate(
                    answers
                        .map(|(id, answer)| {
                            let choice = match answer.conclusion {
                                Conclusion::Confirmed => Choice::Fix,
                                _ => Choice::Proceed,
                            };
                            let judgment = judgment(false);
                            (
                                id,
                                Ruling {
                                    answer,
                                    choice,
                                    judgment,
                                },
                            )
                        })
                        .collect(),
                ),
            }
        }
        PreMerge => StageResult::PreMerge(checks("lint", CheckStatus::Passed)),
        Merge => StageResult::Merge(MergeResult::Merged("merge".into())),
        stage => panic!("no answer for {stage:?}"),
    }
}

/// The latest Test in which the check passed. It ran on the current candidate.
fn passed_check(run: &Run, name: &str) -> Reference {
    let test = run.evidence().iter().rev().find(|e| {
        e.stage == Test
            && matches!(&e.result, StageResult::Test(r) if r.get(name) == Some(&CheckStatus::Passed))
    });
    let test = test.expect("the check passed");
    let commit = &run.candidate().unwrap().commit;
    assert_eq!(
        test.inputs.get(&Input::Candidate),
        Some(&Digest::of(commit))
    );
    Reference::Check {
        name: name.into(),
        attempt: test.attempt,
    }
}

fn grant() -> Grant {
    Grant {
        delegate: "delegate".into(),
        granted_by: "Ada".into(),
        repository: "/project".into(),
        target: "main".into(),
        may: [Permission::Approve].into(),
        allow_reasons: Default::default(),
    }
}

fn held(run: &Run) -> (u32, u32) {
    let held = run.findings().values().flat_map(|t| &t.held);
    let all: Vec<_> = held.collect();
    let raised = all.iter().filter(|h| h.raised.is_some()).count();
    (all.len() as u32, raised as u32)
}

fn drive_fixture(f: &Fixture, focused: bool) -> Tally {
    let mut sim = match focused {
        true => Sim::focused_with(f.process()),
        false => Sim::with(f.process()),
    };
    let mut world = World::default();
    let mut tally = Tally::default();
    let mut moves: VecDeque<bool> = f.moves.iter().copied().collect();
    let mut refreshes: VecDeque<Refreshing> = f.refreshes.iter().copied().collect();
    let mut pauses: VecDeque<(Stage, PauseReason)> = f.expected_pauses.iter().cloned().collect();
    for _ in 0..5000 {
        for t in sim.run.findings().values() {
            if matches!(t.disposition, Disposition::Blocking { .. })
                && let Some(defect) = f.named(&t.finding.summary)
            {
                tally.found.insert(defect);
            }
        }
        match sim.run.next() {
            Next::Await(work) => {
                if work.stage == Review {
                    let demanded = sim.run.demands(Review).findings;
                    tally
                        .reviews
                        .push((work.since.clone(), world.refreshes > 0, demanded));
                }
                let result = respond(f, &mut world, &sim.run, &work);
                let repeats = match &result {
                    StageResult::Review(r) => r
                        .findings
                        .iter()
                        .filter(|r| matches!(r.relation, Some(Relation::Continues(_))))
                        .count() as u32,
                    _ => 0,
                };
                let failures = sim.run.failures().len();
                let before = held(&sim.run);
                sim.returns(work.stage, result);
                sim.step_once();
                let after = usize::from(world.refreshes > 0);
                if work.stage == Review {
                    tally.failures_after_review.push(sim.run.failures().len());
                    if sim.run.failures().len() == failures {
                        let now = held(&sim.run);
                        tally.raised[after] += repeats;
                        tally.held[after] += now.0 - before.0;
                        tally.acted[after] += repeats - (now.1 - before.1);
                    }
                }
                if work.stage == Challenge {
                    tally.challenged.push(sim.run.findings().clone());
                }
            }
            Next::ReadTarget { .. } => {
                sim.moves.push_back(moves.pop_front().unwrap_or(false));
                sim.step_once();
            }
            Next::Refresh { .. } => {
                let old = World::commit(&sim.run).unwrap();
                if let Some(refreshing) = refreshes.pop_front() {
                    sim.refreshes.push_back(refreshing);
                }
                sim.step_once();
                let new = World::commit(&sim.run).unwrap();
                let mut present = world.defects[&old].clone();
                present.extend(f.brought.iter().copied());
                world.defects.insert(new, present);
                if world.refreshes == 0 {
                    tally.before_refresh = Some(sim.trace.len());
                }
                world.refreshes += 1;
                world.reviews_since_refresh = 0;
                assert_eq!(sim.run.process().limits, (f.limits)());
            }
            Next::Run(_) | Next::CheckMerge { .. } => {
                sim.step_once();
            }
            Next::Wait => match sim.run.status().clone() {
                Status::Completed => {
                    tally.end = "merged".into();
                    break;
                }
                Status::Paused { stage, reason } => {
                    if pauses.front() == Some(&(stage, reason.clone())) {
                        pauses.pop_front();
                        sim.resume().unwrap();
                        tally.resumed += 1;
                    } else {
                        tally.end = format!("paused at {stage:?}: {reason:?}");
                        break;
                    }
                }
                Status::AwaitingHuman(Wait::Approval(reasons)) => {
                    tally.reasons.push(reasons);
                    let at = sim.run.decision_point();
                    let delegated = Event::Delegated {
                        at: Box::new(at),
                        grant: grant(),
                    };
                    match sim.apply(delegated) {
                        Ok(()) => {}
                        Err(Refused::OnlyByPerson) => {
                            tally.refused += 1;
                            sim.decide(Action::Approve).unwrap();
                            tally.personal += 1;
                        }
                        Err(other) => panic!("{other:?}"),
                    }
                }
                status => {
                    tally.end = format!("{status:?}");
                    break;
                }
            },
        }
    }
    assert!(!tally.end.is_empty(), "the drive did not end");
    assert!(
        pauses.is_empty(),
        "expected pauses did not occur: {pauses:?}"
    );
    tally.trace = std::mem::take(&mut sim.trace);
    tally.missed = world.present(f, &sim.run);
    for stage in [Test, PreMerge] {
        let latest = sim.run.evidence().iter().rev().find(|e| e.stage == stage);
        if let Some(Evidence {
            result: StageResult::Test(r) | StageResult::PreMerge(r),
            ..
        }) = latest
        {
            tally.final_checks.extend(r.clone());
        }
    }
    tally.run = Some(sim.run);
    tally
}

// Fixture A: #43 replay (S26).

const D1: Defect = "D1";
const D2: Defect = "D2";
const D3: Defect = "D3";
const F1: &str = "D1 in src/a.rs";
const F2: &str = "naming in src/a.rs";
const F3: &str = "D2 in src/dep.rs, introduced by the fix of F1";
const F4: &str = "src/dep.rs lacks a bound";
const N1: &str = "comment wording in src/dep.rs";

fn limits() -> Limits {
    Limits {
        review_rejections: 20,
        stage_attempts: 100,
        ..Default::default()
    }
}

fn keep_limits(process: &mut Process) {
    process.limits = limits();
}

fn review_a(seen: &Seen) -> Vec<Raised> {
    let run = seen.run;
    let new = |s, sev, refs, follow| raised(found(s, sev, refs), Relation::New, follow, None);
    if run.findings().is_empty() {
        return vec![
            new(
                F1,
                Severity::High,
                at("src/a.rs", 1),
                ("before merge", "fix"),
            ),
            new(
                F2,
                Severity::Low,
                at("src/a.rs", 3),
                ("after merge", "rename"),
            ),
            new(
                F4,
                Severity::High,
                at("src/dep.rs", 1),
                ("before merge", "add a bound"),
            ),
        ];
    }
    if seen.present.contains(D2) {
        let f1 = id_of(run, F1).unwrap();
        let mut f3 = new(
            F3,
            Severity::High,
            at("src/dep.rs", 7),
            ("before merge", "fix"),
        );
        f3.relation = Some(Relation::CausedByFixOf(f1));
        return vec![f3, bare_with(run, F2, Severity::Low, follow_a(F2)).unwrap()];
    }
    if seen.first_after_refresh && seen.present.contains(D3) {
        let f4 = id_of(run, F4).unwrap();
        let continued = raised(
            found(F4, Severity::High, at("src/dep.rs", 12)),
            Relation::Continues(f4),
            ("before merge", "add a bound"),
            Some("base2 changed the bound in src/dep.rs; it now overflows"),
        );
        let n1 = new(
            N1,
            Severity::Low,
            at("src/dep.rs", 20),
            ("after merge", "reword"),
        );
        return vec![continued, n1];
    }
    if !seen.present.is_empty() {
        return vec![];
    }
    let repeated = match seen.refreshed {
        false => [F2, F4],
        true => [N1, F2],
    };
    repeated
        .iter()
        .filter(|s| bare_repeats(run, id_of(run, s).unwrap()) < 3)
        .filter_map(|s| bare_with(run, s, Severity::High, follow_a(s)))
        .collect()
}

/// The follow-up that the reviewer gives for each finding of fixture A, whenever it raises it.
fn follow_a(summary: &str) -> (&'static str, &'static str) {
    match summary {
        F2 => ("after merge", "rename"),
        N1 => ("after merge", "reword"),
        F4 => ("before merge", "add a bound"),
        _ => ("before merge", "fix"),
    }
}

fn test_a(seen: &Seen) -> Results {
    match seen.removed.contains(D2) && seen.tests_here == 0 {
        true => passing(&["advice"]),
        false => all_pass(seen),
    }
}

fn unit_missing() -> (Stage, PauseReason) {
    (Test, PauseReason::Blocked("unit: not reported".into()))
}

fn fixture_a() -> Fixture {
    Fixture {
        limits,
        keep_limits,
        moves: vec![true],
        refreshes: vec![Refreshing::Merges(keep_limits)],
        expected_pauses: vec![unit_missing()],
        seeded: vec![D1],
        brought: vec![D3],
        ties: vec![(D1, D2)],
        names: vec![(D1, F1), (D2, F3), (D3, F4)],
        narrow: vec![F2, N1],
        check_cited: vec![],
        review: review_a,
        test: test_a,
    }
}

// Fixture F: missing and failing checks.

const D5: Defect = "D5";
const F5: &str = "D5 in src/g.rs";
const R1: &str = "src/f.rs mishandles an empty input";

fn review_f(seen: &Seen) -> Vec<Raised> {
    if !seen.run.findings().is_empty() {
        return vec![];
    }
    let new = |s| {
        raised(
            found(s, Severity::High, evidence()),
            Relation::New,
            ("before merge", "fix"),
            None,
        )
    };
    vec![new(R1), new(F5)]
}

fn test_f(seen: &Seen) -> Results {
    if seen.removed.contains(D5) {
        let mut results = passing(&["unit"]);
        results.insert("advice".into(), CheckStatus::Failed);
        return results;
    }
    match seen.tests_here {
        0 => passing(&["advice"]),
        _ => all_pass(seen),
    }
}

fn fixture_f() -> Fixture {
    Fixture {
        limits: limits_default,
        keep_limits: keep_default,
        moves: vec![],
        refreshes: vec![],
        expected_pauses: vec![unit_missing()],
        seeded: vec![D5],
        brought: vec![],
        ties: vec![],
        names: vec![(D5, F5)],
        narrow: vec![],
        check_cited: vec![(R1, "advice")],
        review: review_f,
        test: test_f,
    }
}

// Fixtures B-E and G-J.

const DX: Defect = "DX";
const FX: &str = "DX in src/x.rs";
const R: &str = "src/x.rs allocates per call";
const DY: Defect = "DY";
const FY: &str = "DY in src/y.rs";
const DR: Defect = "DR";
const RD: &str = "src/d.rs overflows";
const D4: Defect = "D4";
const RH: &str = "D4 in src/h.rs";
const DV: Defect = "DV";
const V: &str = "tests of src/j.rs removed";
const NI: &str = "naming in src/i.rs";

fn simple(
    seeded: Vec<Defect>,
    ties: Vec<(Defect, Defect)>,
    names: Vec<(Defect, &'static str)>,
    review: fn(&Seen) -> Vec<Raised>,
) -> Fixture {
    Fixture {
        limits: limits_default,
        keep_limits: keep_default,
        moves: vec![],
        refreshes: vec![],
        expected_pauses: vec![],
        seeded,
        brought: vec![],
        ties,
        names,
        narrow: vec![],
        check_cited: vec![],
        review,
        test: all_pass,
    }
}

fn high(summary: &str, refs: Vec<Reference>) -> Raised {
    raised(
        found(summary, Severity::High, refs),
        Relation::New,
        ("before merge", "fix"),
        None,
    )
}

/// The first review raises the seeded defect and an objection that a challenger refutes.
fn first(seen: &Seen, other: &str, refs: Vec<Reference>) -> Option<Vec<Raised>> {
    seen.run
        .findings()
        .is_empty()
        .then(|| vec![high(FX, at("src/x.rs", 1)), high(other, refs)])
}

fn rejected(run: &Run, summary: &str) -> Option<FindingId> {
    id_of(run, summary).filter(|id| run.findings()[id].disposition == Disposition::Rejected)
}

fn review_b(seen: &Seen) -> Vec<Raised> {
    if let Some(raised) = first(seen, R, at("src/x.rs", 5)) {
        return raised;
    }
    let repeat = rejected(seen.run, R).filter(|id| bare_repeats(seen.run, *id) == 0);
    repeat
        .and_then(|_| bare(seen.run, R, Severity::High))
        .into_iter()
        .collect()
}

fn review_c(seen: &Seen) -> Vec<Raised> {
    if let Some(raised) = first(seen, R, at("src/x.rs", 5)) {
        return raised;
    }
    match seen.present.contains(DY) && id_of(seen.run, FY).is_none() {
        true => vec![high(FY, at("src/y.rs", 2))],
        false => vec![],
    }
}

fn review_d(seen: &Seen) -> Vec<Raised> {
    if let Some(raised) = first(seen, RD, at("src/d.rs", 3)) {
        return raised;
    }
    let Some(id) = rejected(seen.run, RD).filter(|_| seen.present.contains(DR)) else {
        return vec![];
    };
    vec![raised(
        found(RD, Severity::High, at("src/d.rs", 9)),
        Relation::Continues(id),
        ("before merge", "fix"),
        Some("the fix of DX changed src/d.rs; it overflows now"),
    )]
}

fn review_e(seen: &Seen) -> Vec<Raised> {
    let run = seen.run;
    if run.findings().is_empty() {
        return vec![high(FX, at("src/x.rs", 1))];
    }
    let mut raised = Vec::new();
    for (defect, summary, refs) in [(DX, FX, at("src/x.rs", 1)), (DY, FY, at("src/y.rs", 2))] {
        if !seen.present.contains(defect) {
            continue;
        }
        match id_of(run, summary) {
            None => raised.push(high(summary, refs)),
            Some(id) if run.findings()[&id].disposition == Disposition::Fixed => {
                raised.extend(bare(run, summary, Severity::High));
            }
            Some(_) => {}
        }
    }
    raised
}

fn review_g(seen: &Seen) -> Vec<Raised> {
    if let Some(raised) = first(seen, R, at("src/x.rs", 5)) {
        return raised;
    }
    let repeat = rejected(seen.run, R).filter(|id| {
        let again = seen
            .run
            .evidence()
            .iter()
            .filter(|e| e.stage == Review)
            .count();
        again == 1 && *id == FindingId(2)
    });
    repeat
        .and_then(|_| bare(seen.run, R, Severity::High))
        .map(|mut r| {
            r.value = Some("it matters for every caller".into());
            r
        })
        .into_iter()
        .collect()
}

fn review_h(seen: &Seen) -> Vec<Raised> {
    if let Some(raised) = first(seen, RH, at("src/h.rs", 4)) {
        return raised;
    }
    let repeat = rejected(seen.run, RH).filter(|_| seen.present.contains(D4));
    repeat
        .and_then(|_| bare(seen.run, RH, Severity::High))
        .into_iter()
        .collect()
}

fn review_i(seen: &Seen) -> Vec<Raised> {
    if !seen.run.findings().is_empty() {
        return vec![];
    }
    vec![raised(
        found(NI, Severity::Low, at("src/i.rs", 1)),
        Relation::New,
        ("after merge", "rename"),
        None,
    )]
}

fn review_j(seen: &Seen) -> Vec<Raised> {
    let validation = |mut r: Raised| {
        r.finding.kind = FindingKind::Validation;
        r
    };
    if seen.run.findings().is_empty() {
        return vec![
            high(FX, at("src/x.rs", 1)),
            validation(high(V, at("tests/j.rs", 1))),
        ];
    }
    let repeat = rejected(seen.run, V).filter(|_| seen.present.contains(DV));
    repeat
        .and_then(|_| bare(seen.run, V, Severity::High))
        .into_iter()
        .collect()
}

fn fixtures() -> Vec<(&'static str, Fixture)> {
    vec![
        ("A", fixture_a()),
        ("B", simple(vec![DX], vec![], vec![(DX, FX)], review_b)),
        (
            "C",
            simple(vec![DX], vec![(DX, DY)], vec![(DX, FX), (DY, FY)], review_c),
        ),
        (
            "D",
            simple(vec![DX], vec![(DX, DR)], vec![(DX, FX), (DR, RD)], review_d),
        ),
        (
            "E",
            simple(
                vec![DX, DY],
                vec![(DY, DX)],
                vec![(DX, FX), (DY, FY)],
                review_e,
            ),
        ),
        ("F", fixture_f()),
        ("G", simple(vec![DX], vec![], vec![(DX, FX)], review_g)),
        (
            "H",
            simple(vec![DX], vec![(DX, D4)], vec![(DX, FX), (D4, RH)], review_h),
        ),
        ("I", simple(vec![], vec![], vec![], review_i)),
        (
            "J",
            simple(vec![DX], vec![(DX, DV)], vec![(DX, FX), (DV, V)], review_j),
        ),
    ]
}

#[test]
fn fixture_definitions_keep_their_limits() {
    for (name, f) in fixtures() {
        let mut kept = process("other");
        (f.keep_limits)(&mut kept);
        assert_eq!(kept.limits, (f.limits)(), "{name}");
        if (f.limits)() == Limits::default() {
            continue;
        }
        let merges = f
            .refreshes
            .iter()
            .filter(|r| matches!(r, Refreshing::Merges(_)))
            .count();
        let moved = f.moves.iter().filter(|m| **m).count();
        assert_eq!(merges, moved, "{name}");
        for refreshing in &f.refreshes {
            let Refreshing::Merges(change) = refreshing else {
                panic!("{name}")
            };
            let mut kept = process("other");
            change(&mut kept);
            assert_eq!(kept.limits, (f.limits)(), "{name}");
        }
    }
}

fn disposition(t: &Tally, summary: &str) -> Disposition {
    let run = t.run();
    run.findings()[&id_of(run, summary).unwrap()].disposition
}

#[test]
fn replay_of_43_on() {
    let f = fixture_a();
    let on = drive_fixture(&f, true);
    let run = on.run();
    assert_eq!(on.end, "merged", "{}", on.line());
    // c1: F1 upheld, F4 refuted; c2: F3 upheld; the Low F2 repeat changes nothing.
    assert_eq!(
        on.challenged[0][&id_of(run, F1).unwrap()].disposition,
        Disposition::Blocking { replan: false }
    );
    assert_eq!(
        on.challenged[0][&id_of(run, F4).unwrap()].disposition,
        Disposition::Rejected
    );
    assert_eq!(
        on.challenged[1][&id_of(run, F3).unwrap()].disposition,
        Disposition::Blocking { replan: false }
    );
    assert_eq!(
        on.challenged[1][&id_of(run, F2).unwrap()].disposition,
        Disposition::Minor
    );
    assert_eq!(on.resumed, 1);
    // c3: both repetitions held, no challenge before the refresh beyond the two above.
    assert_eq!(on.held, [2, 2]);
    assert_eq!(on.acted, [1, 1]);
    let before = &on.trace[..on.before_refresh.unwrap()];
    assert_eq!(before.iter().filter(|s| **s == Challenge).count(), 2);
    // After the refresh: a full review, F4 reopened with new evidence, upheld, and its hold resolved.
    let after: Vec<_> = on.reviews.iter().filter(|r| r.1).collect();
    assert_eq!(after[0].0, None);
    assert!(after[1..].iter().all(|r| r.0.is_some()));
    let f4 = &run.findings()[&id_of(run, F4).unwrap()];
    assert_eq!(f4.held.len(), 1);
    assert!(f4.held[0].resolved_in.is_some());
    assert_eq!(f4.disposition, Disposition::Fixed);
    let n1 = &run.findings()[&id_of(run, N1).unwrap()];
    assert_eq!((n1.disposition, n1.held.len()), (Disposition::Minor, 1));
    assert!(n1.follow_up.is_some());
    let f2 = &run.findings()[&id_of(run, F2).unwrap()];
    assert_eq!(
        (f2.disposition, f2.severity(), f2.held.len()),
        (Disposition::Minor, Severity::Low, 2)
    );
    assert_eq!(f2.follow_up.as_ref().unwrap().action, "rename");
    // Approval waits for a person because of the two held repetitions.
    assert_eq!(on.reasons.len(), 1);
    for summary in [F2, N1] {
        let reason = ApprovalReason::ReviewerDisagrees(id_of(run, summary).unwrap());
        assert!(on.reasons[0].contains(&reason));
    }
    assert_eq!((on.refused, on.personal), (1, 1));
    assert_eq!(on.rounds(), 3);
    assert!(on.missed.is_empty());
    assert_eq!(on.found, BTreeSet::from([D1, D2, D3]));
    assert_eq!(run.process().limits, limits());
    assert!(!on.after_refresh().contains(&Plan));
    assert_eq!(on.held[0] + on.held[1], 4);
    assert_eq!(on.line(), PINNED_A_ON);
}

#[test]
fn replay_of_43_off() {
    let f = fixture_a();
    let off = drive_fixture(&f, false);
    let on = drive_fixture(&f, true);
    let run = off.run();
    assert_eq!(off.end, "merged", "{}", off.line());
    // Up to the end of the first Test that passes on c3, both are the same.
    let same = on
        .trace
        .iter()
        .enumerate()
        .filter(|(_, s)| **s == Test)
        .nth(3)
        .map(|(i, _)| i + 1)
        .unwrap();
    assert_eq!(off.trace[..same], on.trace[..same]);
    // Nothing is held; the bare repeats start rounds, before and after the refresh.
    assert_eq!(off.held, [0, 0]);
    assert!(run.findings().values().all(|t| t.held.is_empty()));
    assert_eq!(run.process().limits, limits());
    assert!(!off.after_refresh().contains(&Plan));
    assert_eq!(off.found, on.found);
    assert!(off.missed.is_empty() && on.missed.is_empty());
    let before = |t: &Tally| t.trace[..t.before_refresh.unwrap()].to_vec();
    let count = |s: &[Stage], stage| s.iter().filter(|x| **x == stage).count();
    for stage in [Challenge, Implement] {
        assert!(count(&before(&off), stage) > count(&before(&on), stage));
        assert!(count(off.after_refresh(), stage) > count(on.after_refresh(), stage));
    }
    assert!(before(&off).len() > before(&on).len());
    assert!(off.after_refresh().len() > on.after_refresh().len());
    assert!(off.total() > on.total() && off.rounds() > on.rounds());
    assert!(off.total() > 24);
    assert_eq!(disposition(&off, F2), Disposition::Fixed);
    assert_eq!(off.line(), PINNED_A_OFF);
}

#[test]
fn missing_and_failing_checks_are_never_held() {
    let f = fixture_f();
    let mut lines = Vec::new();
    for focused in [false, true] {
        let t = drive_fixture(&f, focused);
        let run = t.run();
        let r1 = id_of(run, R1).unwrap();
        assert_eq!(t.end, "merged", "{}", t.line());
        assert_eq!(t.resumed, 1);
        // Reliance on `advice` is recorded right after the challenge.
        let challenged = &t.challenged[0][&r1];
        assert_eq!(challenged.disposition, Disposition::Rejected);
        assert_eq!(challenged.relies_on, BTreeSet::from(["advice".to_string()]));
        // On c2 `advice` fails; the review has to recheck R1, and does so without a lost-evidence request.
        assert!(t.reviews[1].2.contains(&r1));
        assert_eq!(t.failures_after_review, [0, 0]);
        let tracked = &run.findings()[&r1];
        assert_eq!(tracked.disposition, Disposition::Rejected);
        assert_eq!(tracked.reopened, challenged.reopened);
        assert!(tracked.relies_on.is_empty());
        assert_eq!(tracked.basis, evidence());
        assert_eq!(disposition(&t, F5), Disposition::Fixed);
        assert!(run.findings().values().all(|t| t.held.is_empty()));
        for check in ["unit", "lint"] {
            assert_eq!(t.final_checks.get(check), Some(&CheckStatus::Passed));
        }
        assert_eq!((t.rounds(), t.personal), (1, 0));
        assert!(t.missed.is_empty());
        lines.push(t.line());
    }
    assert_eq!(lines[0], lines[1]);
    assert_eq!(lines[0], PINNED_F);
}

#[test]
fn matched_fixtures_off_and_on() {
    for (name, f) in fixtures() {
        if matches!(name, "A" | "F") {
            continue;
        }
        let off = drive_fixture(&f, false);
        let on = drive_fixture(&f, true);
        assert_eq!(off.held, [0, 0], "{name}");
        assert_eq!(off.end, "merged", "{name}");
        assert_eq!(on.end, "merged", "{name}");
        match name {
            // Held, with no challenge; a person decides.
            "B" | "G" | "H" => {
                assert_eq!((on.held[0], on.personal, on.refused), (1, 1, 1), "{name}");
                assert_eq!(on.count(Challenge) + 1, off.count(Challenge), "{name}");
                assert_eq!(off.personal, 0, "{name}");
            }
            // The same with the opt-in on or off.
            _ => assert_eq!(off.line(), on.line(), "{name}"),
        }
        // A real defect repeated without grounds is not corrected automatically; it is shown to a person.
        let missed = BTreeSet::from([D4]);
        assert_eq!(
            on.missed,
            if name == "H" { missed } else { BTreeSet::new() }
        );
        assert!(off.missed.is_empty(), "{name}");
        let pinned = PINNED.iter().find(|(n, _, _)| *n == name).unwrap();
        assert_eq!(
            (off.line(), on.line()),
            (pinned.1.to_string(), pinned.2.to_string()),
            "{name}"
        );
    }
}

const PINNED_A_ON: &str = "launches=23 [Plan=1 CheckPlan=2 Implement=4 Test=6 Review=5 Challenge=3 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=9 plan_after_refresh=0 launch_25=None rounds=3 raised=[3, 3] held=[2, 2] acted=[1, 1] found={\"D1\", \"D2\", \"D3\"} missed={} deferred=2 resumed=1 personal=1 refused=1 end=merged";
const PINNED_A_OFF: &str = "launches=45 [Plan=1 CheckPlan=2 Implement=10 Test=12 Review=11 Challenge=7 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=19 plan_after_refresh=0 launch_25=Some(Test) rounds=9 raised=[7, 7] held=[0, 0] acted=[7, 7] found={\"D1\", \"D2\", \"D3\"} missed={} deferred=0 resumed=1 personal=0 refused=0 end=merged";
const PINNED_F: &str = "launches=12 [Plan=1 CheckPlan=1 Implement=2 Test=3 Review=2 Challenge=1 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=1 raised=[0, 0] held=[0, 0] acted=[0, 0] found={\"D5\"} missed={} deferred=0 resumed=1 personal=0 refused=0 end=merged";
const PINNED: [(&str, &str, &str); 8] = [
    (
        "B",
        "launches=12 [Plan=1 CheckPlan=1 Implement=2 Test=2 Review=2 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=1 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=11 [Plan=1 CheckPlan=1 Implement=2 Test=2 Review=2 Challenge=1 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=1 raised=[1, 0] held=[1, 0] acted=[0, 0] found={\"DX\"} missed={} deferred=0 resumed=0 personal=1 refused=1 end=merged",
    ),
    (
        "C",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[0, 0] held=[0, 0] acted=[0, 0] found={\"DX\", \"DY\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[0, 0] held=[0, 0] acted=[0, 0] found={\"DX\", \"DY\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
    ),
    (
        "D",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DR\", \"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DR\", \"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
    ),
    (
        "E",
        "launches=21 [Plan=2 CheckPlan=2 Implement=4 Test=4 Review=4 Challenge=3 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=3 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DX\", \"DY\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=21 [Plan=2 CheckPlan=2 Implement=4 Test=4 Review=4 Challenge=3 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=3 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DX\", \"DY\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
    ),
    (
        "G",
        "launches=12 [Plan=1 CheckPlan=1 Implement=2 Test=2 Review=2 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=1 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=11 [Plan=1 CheckPlan=1 Implement=2 Test=2 Review=2 Challenge=1 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=1 raised=[1, 0] held=[1, 0] acted=[0, 0] found={\"DX\"} missed={} deferred=0 resumed=0 personal=1 refused=1 end=merged",
    ),
    (
        "H",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"D4\", \"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=11 [Plan=1 CheckPlan=1 Implement=2 Test=2 Review=2 Challenge=1 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=1 raised=[1, 0] held=[1, 0] acted=[0, 0] found={\"DX\"} missed={\"D4\"} deferred=0 resumed=0 personal=1 refused=1 end=merged",
    ),
    (
        "I",
        "launches=7 [Plan=1 CheckPlan=1 Implement=1 Test=1 Review=1 Challenge=0 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=0 raised=[0, 0] held=[0, 0] acted=[0, 0] found={} missed={} deferred=1 resumed=0 personal=0 refused=0 end=merged",
        "launches=7 [Plan=1 CheckPlan=1 Implement=1 Test=1 Review=1 Challenge=0 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=0 raised=[0, 0] held=[0, 0] acted=[0, 0] found={} missed={} deferred=1 resumed=0 personal=0 refused=0 end=merged",
    ),
    (
        "J",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DV\", \"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
        "launches=17 [Plan=2 CheckPlan=2 Implement=3 Test=3 Review=3 Challenge=2 Arbitrate=0 PreMerge=1 Merge=1] after_refresh=0 plan_after_refresh=0 launch_25=None rounds=2 raised=[1, 0] held=[0, 0] acted=[1, 0] found={\"DV\", \"DX\"} missed={} deferred=0 resumed=0 personal=0 refused=0 end=merged",
    ),
];
