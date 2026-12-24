//! Progress, evidence, remediation, limits and human decisions.

mod common;
use Stage::*;
use common::*;
use processfile::engine::*;
use processfile::model::*;
use processfile::policy::ApprovalReason;
use std::collections::{BTreeMap, BTreeSet};

fn needing_approval(commit: &str) -> StageResult {
    StageResult::Implement(Candidate {
        path_reasons: BTreeSet::from([PathReason::Unclassified]),
        ..candidate(commit)
    })
}

fn objection(kind: ObjectionKind) -> StageResult {
    StageResult::CheckPlan(vec![Objection {
        kind,
        summary: "no".into(),
    }])
}

#[test]
fn successful_run_merges_automatically() {
    let mut sim = Sim::new();
    assert_eq!(
        sim.drive(),
        [Plan, CheckPlan, Implement, Test, Review, PreMerge, Merge]
    );
    assert_eq!(sim.run.status(), &Status::Completed);
    // Skipped because there was nothing to challenge or arbitrate.
    for stage in [ArbitratePlan, Challenge, Arbitrate] {
        assert_eq!(sim.run.validity(stage), Validity::Missing);
    }
    assert_eq!(sim.run.apply(Event::Resumed), Err(Refused::NotApplicable));
}

#[test]
fn unclassified_path_needs_approval() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let reasons = BTreeSet::from([ApprovalReason::Path(PathReason::Unclassified)]);
    assert_eq!(sim.wait(), &Wait::Approval(reasons));
    sim.decide(Action::Approve).unwrap();
    assert_eq!(sim.drive(), [Merge]);
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn flag_needs_approval_even_on_automatic_paths_and_cannot_be_withdrawn() {
    let mut sim = Sim::new();
    let end = End::Completed {
        result: StageResult::Test(checks("unit", CheckStatus::Failed)),
        flags: BTreeSet::from([Flag::DataLoss]),
    };
    sim.then(Test, end);
    sim.drive();
    let reasons = BTreeSet::from([ApprovalReason::Flag(Flag::DataLoss)]);
    assert_eq!(sim.wait(), &Wait::Approval(reasons));
}

#[test]
fn same_plan_from_another_attempt_keeps_the_implementation() {
    let mut sim = Sim::new();
    sim.returns(Plan, plan("same"))
        .returns(Implement, needing_approval("c"));
    sim.drive();
    sim.returns(Plan, plan("same"));
    sim.decide(Action::Replan("think again".into())).unwrap();
    assert_eq!(sim.run.validity(Plan), Validity::Superseded(1));
    // Neither the plan check nor anything after it repeats.
    assert_eq!(sim.drive(), [Plan]);
    assert!(matches!(sim.wait(), Wait::Approval(_)));
}

#[test]
fn changed_plan_invalidates_what_depends_on_it_and_nothing_else() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    sim.decide(Action::Replan("differently".into())).unwrap();
    sim.step();
    for stage in [CheckPlan, Implement, Review] {
        assert_eq!(sim.run.validity(stage), Validity::Stale(vec![Input::Plan]));
    }
    sim.trace.clear();
    // The implementer finds nothing to change. The checks stay valid; the review does not.
    sim.returns(Implement, needing_approval("c"));
    assert_eq!(sim.drive(), [CheckPlan, Implement, Review]);
}

#[test]
fn repeated_review_is_a_full_review_and_keeps_independent_evidence() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let approval_for = sim.run.evidence_id();
    sim.decide(Action::Repeat(Review, "look again".into()))
        .unwrap();
    // A second person, who decided on the same evidence at the same time, is refused.
    let second = Event::Decided {
        evidence: approval_for.clone(),
        action: Action::Fix("me too".into()),
    };
    assert_eq!(sim.run.apply(second), Err(Refused::Stale));
    let work = sim.until(Review);
    assert_eq!(work.since, None);
    sim.returns(Review, review(vec![finding("missed before")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    assert_eq!(sim.drive(), [Review, Challenge]);
    assert_eq!(sim.run.validity(PreMerge), Validity::Valid);
    // Approving what was shown before the repetition is refused, although the candidate is the same.
    let old = Event::Decided {
        evidence: approval_for,
        action: Action::Approve,
    };
    assert_eq!(sim.run.apply(old), Err(Refused::Stale));
    assert!(matches!(sim.wait(), Wait::Approval(_)));
}

#[test]
fn repeated_challenge_replaces_the_earlier_answers() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"))
        .returns(Review, review(vec![finding("f")], vec![]))
        .returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.drive();
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.decide(Action::Repeat(Challenge, "check again".into()))
        .unwrap();
    assert_eq!(sim.drive()[..2], [Challenge, Implement]);
}

#[test]
fn outcome_of_outdated_work_is_kept_but_decides_nothing() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    let work = sim.until(Review);
    // Asked once more while that review is still running.
    sim.decide(Action::Repeat(Review, "with this in mind".into()))
        .unwrap();
    let end = done(review(vec![finding("late")], vec![]));
    sim.run
        .apply(Event::Finished {
            work: work.clone(),
            end: end.clone(),
        })
        .unwrap();
    assert_eq!(sim.run.validity(Review), Validity::Superseded(2));
    assert!(sim.run.findings().is_empty());
    assert_eq!(sim.run.evidence().last().unwrap().attempt, work.attempt);
    // The same outcome cannot be recorded twice.
    assert_eq!(
        sim.run.apply(Event::Finished { work, end }),
        Err(Refused::Stale)
    );
}

#[test]
fn new_plan_or_base_needs_a_full_review_and_a_fix_a_focused_one() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    sim.decide(Action::Fix("rename it".into())).unwrap();
    assert_eq!(sim.until(Review).since.as_deref(), Some("c"));
    sim.returns(Implement, needing_approval("d"));
    sim.decide(Action::Replan("differently".into())).unwrap();
    assert_eq!(sim.until(Review).since, None);
    sim.moves.push_back(true);
    sim.step();
    assert_eq!(sim.until(Review).since, None);
    assert_eq!(sim.run.counters().refreshes, 1);
}

#[test]
fn failed_check_is_repaired_and_advice_does_not_block() {
    let mut sim = Sim::new();
    let mut results = checks("unit", CheckStatus::Failed);
    results.insert("advice".into(), CheckStatus::Failed);
    sim.returns(Test, StageResult::Test(results));
    let mut results = checks("unit", CheckStatus::Passed);
    results.insert("advice".into(), CheckStatus::Failed);
    sim.returns(Test, StageResult::Test(results));
    assert_eq!(
        sim.drive()[2..],
        [Implement, Test, Implement, Test, Review, PreMerge, Merge]
    );
    // The request names its reason and the evidence behind it.
    let request = &sim.run.requests()[0];
    assert_eq!(request.cause, Cause::ChecksFailed(Test));
    let source = &sim.run.evidence()[request.evidence.unwrap()];
    assert_eq!((source.stage, source.attempt), (Test, 4));
}

#[test]
fn check_without_result_pauses_and_missing_result_is_retried() {
    let mut sim = Sim::new();
    let timeout = CheckStatus::NoResult("timed out".into());
    sim.returns(Test, StageResult::Test(checks("unit", timeout)));
    sim.drive();
    let reason = PauseReason::Blocked("unit: timed out".into());
    assert_eq!(
        sim.run.status(),
        &Status::Paused {
            stage: Test,
            reason
        }
    );
    assert_eq!(sim.run.validity(Test), Validity::Missing);
    sim.run.apply(Event::Resumed).unwrap();
    sim.returns(Test, StageResult::Test(BTreeMap::new()));
    assert_eq!(sim.drive(), [Test, Test, Review, PreMerge, Merge]);
}

#[test]
fn exhausted_repairs_lead_to_a_replan_and_exhausted_replans_to_a_person() {
    let mut sim = Sim::new();
    for _ in 0..12 {
        sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)));
    }
    let trace = sim.drive();
    // Three plans, each with one implementation and three repairs.
    assert_eq!(trace.iter().filter(|s| **s == Plan).count(), 3);
    assert_eq!(trace.iter().filter(|s| **s == Implement).count(), 12);
    assert_eq!(sim.wait(), &Wait::Limit(Limit::Replans));
    assert_eq!(sim.run.validity(Merge), Validity::Missing);
    // Renewing the limit lets the run continue with another plan.
    sim.decide(Action::Retry).unwrap();
    assert_eq!(sim.drive()[0], Plan);
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn passing_renews_the_allowance_for_repairs_and_rejections() {
    // Three separate problems, each fixed at once, are not a reason to replan.
    let mut limited = process("base");
    limited.limits.validation_repairs = 1;
    let mut sim = Sim::with(limited);
    let unit = |status| StageResult::Test(checks("unit", status));
    let lint = |status| StageResult::PreMerge(checks("lint", status));
    sim.returns(Implement, needing_approval("one"));
    for commit in ["two", "three", "four", "five", "six", "seven"] {
        sim.returns(Implement, needing_approval(commit));
    }
    for n in 1..=2 {
        sim.returns(Test, unit(CheckStatus::Failed));
        for _ in 0..2 {
            sim.returns(Test, unit(CheckStatus::Passed));
        }
        sim.returns(Review, review(vec![finding(&format!("f{n}"))], vec![]));
        sim.returns(Challenge, challenge(vec![(n, Conclusion::Confirmed)]));
        sim.returns(
            Review,
            review(
                vec![],
                vec![(
                    n,
                    Recheck::Fixed {
                        evidence: evidence(),
                    },
                )],
            ),
        );
        sim.returns(PreMerge, lint(CheckStatus::Passed));
        sim.drive();
        assert!(matches!(sim.wait(), Wait::Approval(_)));
        assert_eq!(sim.run.counters().replans, 0);
        assert_eq!(sim.run.counters().test_repairs, 0);
        assert_eq!(sim.run.counters().review_rejections, 0);
        sim.decide(Action::Fix("next problem".into())).unwrap();
    }
}

#[test]
fn replan_with_the_same_plan_becomes_a_fix() {
    for review_rejections in [1, 2] {
        let mut limited = process("base");
        limited.limits.review_rejections = review_rejections;
        let mut sim = Sim::with(limited);
        sim.returns(Plan, plan("same")).returns(Plan, plan("same"));
        sim.returns(Review, review(vec![finding("f")], vec![]));
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        if review_rejections == 2 {
            let still_there = Recheck::Holds {
                evidence: evidence(),
            };
            sim.returns(Review, review(vec![], vec![(1, still_there)]));
        }
        let trace = sim.drive();
        let replan = trace.iter().rposition(|s| *s == Plan).unwrap();
        assert_eq!(
            trace[replan..],
            [Plan, Implement, Test, Review, PreMerge, Merge]
        );
        assert_eq!(sim.run.counters().replans, 1);
    }
}

#[test]
fn plan_corrections_then_acceptance() {
    let mut sim = Sim::new();
    sim.returns(CheckPlan, objection(ObjectionKind::WrongFact));
    assert_eq!(
        sim.drive()[..5],
        [Plan, CheckPlan, Plan, CheckPlan, Implement]
    );
}

/// Two corrections did not settle the disagreement, so the third rejection goes to the arbiter.
fn deadlocked(kind: ObjectionKind, rulings: Vec<PlanRuling>) -> Sim {
    let mut sim = Sim::new();
    for _ in 0..3 {
        sim.returns(CheckPlan, objection(kind));
    }
    sim.returns(ArbitratePlan, plan_arbitration(rulings));
    sim
}

fn plan_arbitration(rulings: Vec<PlanRuling>) -> StageResult {
    StageResult::ArbitratePlan(PlanArbitration {
        rulings,
        missing_information: None,
    })
}

const PLANNING: [Stage; 7] = [
    Plan,
    CheckPlan,
    Plan,
    CheckPlan,
    Plan,
    CheckPlan,
    ArbitratePlan,
];

#[test]
fn arbiter_refutes_a_plan_objection() {
    let refuted = PlanRuling::Refuted {
        evidence: evidence(),
    };
    let mut sim = deadlocked(ObjectionKind::WrongFact, vec![refuted]);
    let trace = sim.drive();
    assert_eq!(trace[..7], PLANNING);
    assert_eq!(trace[7], Implement);
    assert!(sim.run.decisions().is_empty());
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn arbiter_overrules_a_preference_provisionally() {
    for lasting in [false, true] {
        let proceed = PlanRuling::Proceed(judgment(lasting));
        let mut sim = deadlocked(ObjectionKind::Preference, vec![proceed]);
        assert_eq!(sim.drive()[7], Implement);
        assert_eq!(sim.run.decisions().len(), 1);
        if lasting {
            let reasons = BTreeSet::from([ApprovalReason::LastingConsequences]);
            assert_eq!(sim.wait(), &Wait::Approval(reasons));
        } else {
            assert_eq!(sim.run.status(), &Status::Completed);
        }
    }
}

#[test]
fn arbiter_cannot_waive_facts_requirements_or_assumptions() {
    use ObjectionKind::*;
    for kind in [WrongFact, MissingRequirement, InvalidAssumption] {
        let unsupported = PlanRuling::Refuted {
            evidence: vec![" ".into()],
        };
        for ruling in [PlanRuling::Proceed(judgment(false)), unsupported] {
            let mut sim = deadlocked(kind, vec![ruling]);
            let trace = sim.drive();
            assert_eq!(trace[..7], PLANNING);
            // The plan is reconciled and checked again before anything is implemented.
            assert_eq!(trace[7..10], [Stage::Plan, CheckPlan, Implement]);
            assert!(sim.run.decisions().is_empty());
        }
    }
}

#[test]
fn reconciliation_is_bounded() {
    let mut sim = Sim::new();
    let reconcile = PlanRuling::Reconcile {
        instruction: "use the existing table".into(),
    };
    for _ in 0..5 {
        sim.returns(CheckPlan, objection(ObjectionKind::Preference));
        sim.returns(ArbitratePlan, plan_arbitration(vec![reconcile.clone()]));
    }
    sim.drive();
    assert_eq!(sim.wait(), &Wait::Limit(Limit::Reconciliations));
    assert_eq!(sim.run.candidate(), None);
}

#[test]
fn missing_information_waits_only_if_the_checker_or_arbiter_agrees() {
    let blocked = |content: &str| {
        StageResult::Plan(processfile::model::Plan {
            content: content.into(),
            missing_information: Some("the file format".into()),
            assumptions: vec![],
        })
    };
    let mut sim = Sim::new();
    sim.returns(Plan, blocked("cannot plan"));
    assert_eq!(sim.drive(), [Plan, CheckPlan]);
    assert_eq!(
        sim.wait(),
        &Wait::MissingInformation("the file format".into())
    );
    sim.decide(Action::Replan("it is CSV".into())).unwrap();
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);

    // The checker sees a reasonable approach, so the planner has to try.
    let mut sim = Sim::new();
    sim.returns(Plan, blocked("cannot plan"));
    sim.returns(CheckPlan, objection(ObjectionKind::InvalidAssumption));
    assert_eq!(sim.drive()[..4], [Plan, CheckPlan, Plan, CheckPlan]);
    assert_eq!(sim.run.status(), &Status::Completed);

    // Arbitration cannot accept a plan that is not a plan.
    let refuted = PlanRuling::Refuted {
        evidence: evidence(),
    };
    let mut sim = deadlocked(ObjectionKind::Preference, vec![refuted]);
    for content in ["one", "two", "three"] {
        sim.returns(Plan, blocked(content));
    }
    assert_eq!(sim.drive()[7..9], [Plan, CheckPlan]);
}

#[test]
fn interruptions_are_retried_and_counted_apart() {
    let mut sim = Sim::new();
    sim.then(Implement, End::Interrupted)
        .then(Implement, End::Incomplete("no commit".into()));
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
    assert_eq!(sim.run.counters().interruptions, 1);
    assert_eq!(sim.run.counters().attempts, 8);

    let mut sim = Sim::new();
    for _ in 0..3 {
        sim.then(Implement, End::FailedToStart("no such program".into()));
    }
    sim.drive();
    let reason = PauseReason::RetriesExhausted("no such program".into());
    assert_eq!(
        sim.run.status(),
        &Status::Paused {
            stage: Implement,
            reason
        }
    );
}

#[test]
fn usage_limit_pauses_at_once_and_uses_up_nothing() {
    let mut sim = Sim::new();
    for _ in 0..50 {
        sim.then(
            Implement,
            End::UsageLimited {
                resets_at: Some("18:00".into()),
            },
        );
    }
    for _ in 0..50 {
        sim.drive();
        let reason = PauseReason::UsageLimited {
            resets_at: Some("18:00".into()),
        };
        assert_eq!(
            sim.run.status(),
            &Status::Paused {
                stage: Implement,
                reason
            }
        );
        sim.run.apply(Event::Resumed).unwrap();
    }
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn lifetime_limit_waits_for_a_person() {
    let mut limited = process("base");
    limited.limits.stage_attempts = 5;
    let mut sim = Sim::with(limited);
    assert_eq!(sim.drive().len(), 5);
    assert_eq!(sim.wait(), &Wait::Limit(Limit::StageAttempts));
    sim.decide(Action::Retry).unwrap();
    assert_eq!(sim.drive(), [PreMerge, Merge]);
}

#[test]
fn base_movement_repeats_checks_and_review_but_not_the_implementation() {
    let mut sim = Sim::new();
    sim.moves.push_back(true);
    let trace = sim.drive();
    assert_eq!(trace[..5], [Plan, CheckPlan, Implement, Test, Review]);
    assert_eq!(trace[5..], [CheckPlan, Test, Review, PreMerge, Merge]);
    assert_eq!(sim.run.counters().refreshes, 1);
}

#[test]
fn base_movement_while_a_person_decides_uses_up_no_allowance() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    for _ in 0..5 {
        sim.drive();
        // However often the target moved meanwhile, the merge finds out once and one refresh follows.
        sim.returns(Merge, StageResult::Merge(MergeResult::TargetMoved));
        sim.decide(Action::Approve).unwrap();
        assert_eq!(sim.drive(), [Merge, CheckPlan, Test, Review, PreMerge]);
        // The new evidence needs a new approval.
        assert!(matches!(sim.wait(), Wait::Approval(_)));
    }
    assert_eq!(sim.run.counters().refreshes, 5);
}

#[test]
fn base_that_never_stands_still_stops_at_the_refresh_limit() {
    let mut sim = Sim::new();
    for _ in 0..10 {
        sim.returns(Merge, StageResult::Merge(MergeResult::TargetMoved));
    }
    sim.drive();
    assert_eq!(sim.wait(), &Wait::Limit(Limit::Refreshes));
    assert_eq!(sim.run.counters().refreshes, 2);
}

#[test]
fn completed_merge_is_never_lost() {
    let mut sim = Sim::new();
    let work = sim.until(Merge);
    sim.decide(Action::Fix("too late".into())).unwrap();
    let end = done(StageResult::Merge(MergeResult::Merged("m".into())));
    sim.run.apply(Event::Finished { work, end }).unwrap();
    assert_eq!(sim.run.status(), &Status::Completed);

    let mut sim = Sim::new();
    sim.returns(Merge, StageResult::Merge(MergeResult::Unknown));
    sim.drive();
    assert_eq!(sim.wait(), &Wait::UnknownMergeOutcome);
}

#[test]
fn decisions_apply_only_where_they_make_sense() {
    let mut sim = Sim::new();
    let refused = Err(Refused::NotApplicable);
    assert_eq!(sim.decide(Action::Approve), refused);
    assert_eq!(sim.decide(Action::Retry), refused);
    assert_eq!(
        sim.decide(Action::Fix("nothing to fix yet".into())),
        refused
    );
    assert_eq!(sim.decide(Action::Repeat(Review, String::new())), refused);
    assert_eq!(sim.decide(Action::Repeat(Approve, String::new())), refused);
    assert_eq!(sim.run, Run::new("task", process("base")));
    sim.decide(Action::Cancel).unwrap();
    assert_eq!(sim.run.status(), &Status::Stopped);
    assert_eq!(sim.run.next(), Next::Wait);
}

#[test]
fn waiting_run_does_not_affect_another() {
    let mut waiting = Sim::new();
    waiting.returns(Implement, needing_approval("c"));
    waiting.drive();
    let before = waiting.run.clone();
    let mut other = Sim::new();
    other.drive();
    assert_eq!(other.run.status(), &Status::Completed);
    assert_eq!(waiting.run, before);
}
