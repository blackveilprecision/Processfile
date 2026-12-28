//! Progress, evidence, remediation, limits and human decisions.

mod common;
use Stage::*;
use common::*;
use processfile::engine::*;
use processfile::model::*;
use processfile::policy::ApprovalReason;
use processfile::settings::{AllowedReason, Grant, Permission};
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
    assert_eq!(sim.resume(), Err(Refused::NotApplicable));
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

/// Nothing else speaks against an automatic merge. The attempt of a real agent may have failed, and a new base may have
/// replaced it by one that plays a script: it took part.
#[test]
fn whatever_real_agents_had_a_part_in_needs_approval() {
    let mock = process("base");
    let mut real = mock.clone();
    real.real_runtime = true;
    let becomes_real = || Refreshing::Merges(|process| process.real_runtime = true);
    let stays = || Refreshing::Merges(|_| {});
    // What the run begins with, what successive bases bring, and whether the last one has a real runtime.
    let cases = [
        (real.clone(), vec![], true),
        (real, vec![stays()], false),
        (mock.clone(), vec![becomes_real()], true),
        (mock, vec![becomes_real(), stays()], false),
    ];
    for (process, refreshes, at_last) in cases {
        let mut sim = Sim::with(process);
        sim.then(Plan, End::Incomplete("exit code 1".into()));
        sim.moves.extend(refreshes.iter().map(|_| true));
        sim.refreshes.extend(refreshes);
        sim.drive();
        assert_eq!(sim.run.process().real_runtime, at_last);
        let reasons = BTreeSet::from([ApprovalReason::RealRuntime]);
        assert_eq!(sim.wait(), &Wait::Approval(reasons));
        assert!(!sim.trace.contains(&Merge));
        sim.decide(Action::Approve).unwrap();
        assert_eq!(sim.drive(), [Merge]);
    }
}

#[test]
fn flag_needs_approval_even_on_automatic_paths_and_cannot_be_withdrawn() {
    let mut sim = Sim::new();
    let end = done(StageResult::Test(checks("unit", CheckStatus::Failed)));
    sim.flags(Test, end, [Flag::DataLoss]);
    sim.drive();
    let reasons = BTreeSet::from([ApprovalReason::Flag(Flag::DataLoss)]);
    assert_eq!(sim.wait(), &Wait::Approval(reasons));
}

#[test]
fn flag_counts_however_the_attempt_ended() {
    let failed = [
        End::Incomplete("exit code 3".into()),
        End::Interrupted,
        End::FailedToStart("no login".into()),
        End::UsageLimited { resets_at: None },
        End::Blocked("no network".into()),
        // Well-formed, and still no complete review.
        done(review(
            vec![],
            vec![(
                7,
                Recheck::Holds {
                    evidence: evidence(),
                },
            )],
        )),
    ];
    for end in failed {
        let mut sim = Sim::stored(Limits::default());
        let case = format!("{end:?}");
        sim.flags(Review, end, [Flag::DataLoss]);
        let attempt = sim.until(Review).attempt;
        sim.step();
        // It supplies no evidence.
        assert_eq!(sim.run.validity(Review), Validity::Missing, "{case}");
        assert_eq!(sim.run.attempt(attempt), AttemptState::Ended, "{case}");
        if matches!(sim.run.status(), Status::Paused { .. }) {
            sim.resume().unwrap();
        }
        // Nor does the next attempt mention the risk again.
        assert_eq!(sim.drive().last(), Some(&PreMerge), "{case}");
        let reasons = BTreeSet::from([ApprovalReason::Flag(Flag::DataLoss)]);
        assert_eq!(sim.wait(), &Wait::Approval(reasons), "{case}");
        let run = sim.run.clone();
        assert_eq!(sim.store().replay("run").unwrap(), run, "{case}");
        sim.decide(Action::Approve).unwrap();
        assert_eq!(sim.drive(), [Merge], "{case}");
    }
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
fn delegated_actions_require_permission_and_coverage_of_every_reason() {
    let grant = Grant {
        delegate: "reviewer".into(),
        granted_by: "Ada".into(),
        repository: "/project".into(),
        target: "main".into(),
        may: [Permission::Approve, Permission::Fix].into(),
        allow_reasons: Default::default(),
    };
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    let early = sim.run.decision_point();
    let delegated = |at: DecisionPoint| Event::Delegated {
        at: Box::new(at),
        grant: grant.clone(),
    };
    assert_eq!(
        sim.apply(delegated(early.clone())),
        Err(Refused::NotApplicable)
    );
    sim.drive();
    assert_eq!(sim.apply(delegated(early)), Err(Refused::Stale));
    let finding = FindingId(1);
    let broken = ApprovalReason::Flag(Flag::BrokenCompatibility);
    let lasting = ApprovalReason::LastingConsequences;
    let protected = [
        ApprovalReason::Path(PathReason::HumanPath),
        ApprovalReason::Path(PathReason::TrustedFile),
        ApprovalReason::Path(PathReason::SharedFile),
        ApprovalReason::Flag(Flag::Security),
        ApprovalReason::Flag(Flag::DataLoss),
        ApprovalReason::ValidationDisputed(finding),
        ApprovalReason::ProvisionallyAllowed(finding),
        ApprovalReason::ReviewerDisagrees(finding),
        ApprovalReason::NoRequiredChecks,
    ];
    use AllowedReason::{BrokenCompatibility, LastingConsequences};
    use Permission::{Approve, Fix};
    for (allowed, compatibility, consequences) in [
        (vec![], false, false),
        (vec![BrokenCompatibility], true, false),
        (vec![LastingConsequences], false, true),
        (vec![BrokenCompatibility, LastingConsequences], true, true),
    ] {
        let mut cases = vec![
            (vec![ApprovalReason::Path(PathReason::Unclassified)], true),
            (vec![ApprovalReason::RealRuntime], true),
            (vec![broken], compatibility),
            (vec![lasting], consequences),
            (vec![broken, lasting], compatibility && consequences),
        ];
        for reason in protected {
            cases.push((vec![reason], false));
            cases.push((vec![reason, broken, lasting], false));
        }
        for may in [vec![Approve], vec![Fix], vec![Approve, Fix]] {
            let grant = Grant {
                may: may.into_iter().collect(),
                allow_reasons: allowed.iter().copied().collect(),
                ..grant.clone()
            };
            for (case, covered) in &cases {
                let mut reasons: BTreeSet<_> = case.iter().copied().collect();
                check_actions(&sim.run, &grant, &reasons, *covered);
                reasons.insert(ApprovalReason::RealRuntime);
                check_actions(&sim.run, &grant, &reasons, *covered);
            }
        }
    }
    // Once cancelled, nothing is approved any more.
    let point = sim.run.decision_point();
    sim.decide(Action::Cancel).unwrap();
    assert!(sim.apply(delegated(point)).is_err());
}

fn check_actions(base: &Run, grant: &Grant, reasons: &BTreeSet<ApprovalReason>, covered: bool) {
    let mut value = serde_json::to_value(base).unwrap();
    let status = Status::AwaitingHuman(Wait::Approval(reasons.clone()));
    value["status"] = serde_json::to_value(status).unwrap();
    let waiting: Run = serde_json::from_value(value).unwrap();
    for action in [Permission::Approve, Permission::Fix] {
        let mut run = waiting.clone();
        let at = run.decision_point();
        let event = match action {
            Permission::Approve => Event::Delegated {
                at: Box::new(at),
                grant: grant.clone(),
            },
            Permission::Fix => Event::DelegatedFix {
                at: Box::new(at),
                grant: grant.clone(),
                message: "change".into(),
            },
        };
        let result = run.apply("run", event);
        if !grant.may.contains(&action) {
            assert_eq!(result, Err(Refused::NotPermitted));
            assert_eq!(run, waiting);
        } else if !covered {
            assert_eq!(result, Err(Refused::OnlyByPerson));
            assert_eq!(run, waiting);
        } else if action == Permission::Fix {
            assert_eq!(result, Ok(()));
            assert_eq!(run.evidence(), waiting.evidence());
            let request = run.requests().last().unwrap();
            assert_eq!(request.stage, Implement);
            assert_eq!(
                request.cause,
                Cause::Delegated {
                    grant: grant.clone(),
                    message: "change".into()
                }
            );
        } else {
            assert_eq!(result, Ok(()));
            let by = ApprovedBy::ByDelegate(Box::new(grant.clone()));
            let approval = StageResult::Approve(Approval {
                by,
                reasons: reasons.clone(),
            });
            assert_eq!(run.evidence().last().unwrap().result, approval);
        }
    }
}

#[test]
fn failed_review_flag_and_lasting_plan_still_count_after_correction() {
    use AllowedReason::{BrokenCompatibility, LastingConsequences};
    let mut sim = Sim::new();
    let StageResult::Plan(mut proposal) = plan("change") else {
        unreachable!()
    };
    proposal.assumptions.push(judgment(true));
    sim.returns(Plan, StageResult::Plan(proposal));
    sim.flags(
        Review,
        End::Incomplete("cut off".into()),
        [Flag::BrokenCompatibility],
    );
    sim.drive();
    let wait = Wait::Approval(
        [
            ApprovalReason::Flag(Flag::BrokenCompatibility),
            ApprovalReason::LastingConsequences,
        ]
        .into(),
    );
    assert_eq!(sim.wait(), &wait);
    let grant = Grant {
        delegate: "reviewer".into(),
        granted_by: "Ada".into(),
        repository: "/project".into(),
        target: "main".into(),
        may: [Permission::Approve, Permission::Fix].into(),
        allow_reasons: [BrokenCompatibility, LastingConsequences].into(),
    };
    let at = sim.run.decision_point();
    sim.apply(Event::DelegatedFix {
        at: Box::new(at.clone()),
        grant: grant.clone(),
        message: "change".into(),
    })
    .unwrap();
    sim.drive();
    assert_eq!(sim.wait(), &wait);
    assert_eq!(
        sim.apply(Event::Delegated {
            at: Box::new(at),
            grant: grant.clone()
        }),
        Err(Refused::Stale)
    );
    let at = sim.run.decision_point();
    for reason in grant.allow_reasons.iter() {
        let partial = Grant {
            allow_reasons: [*reason].into(),
            ..grant.clone()
        };
        assert_eq!(
            sim.apply(Event::Delegated {
                at: Box::new(at.clone()),
                grant: partial
            }),
            Err(Refused::OnlyByPerson)
        );
    }
    sim.apply(Event::Delegated {
        at: Box::new(at),
        grant,
    })
    .unwrap();
}

#[test]
fn repeated_review_is_a_full_review_and_keeps_independent_evidence() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let approval_for = sim.run.decision_point();
    sim.decide(Action::Repeat(Review, "look again".into()))
        .unwrap();
    // A second person, who decided on the same evidence at the same time, is refused.
    let second = Event::Decided {
        at: approval_for.clone(),
        action: Action::Fix("me too".into()),
    };
    assert_eq!(sim.apply(second), Err(Refused::Stale));
    let work = sim.until(Review);
    assert_eq!(work.since, None);
    sim.returns(Review, review(vec![finding("missed before")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    assert_eq!(sim.drive(), [Review, Challenge]);
    assert_eq!(sim.run.validity(PreMerge), Validity::Valid);
    // Approving what was shown before the repetition is refused, although the candidate is the same.
    let old = Event::Decided {
        at: approval_for,
        action: Action::Approve,
    };
    assert_eq!(sim.apply(old), Err(Refused::Stale));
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
    let work = sim.start(Review);
    // Asked once more while that review is still running.
    sim.decide(Action::Repeat(Review, "with this in mind".into()))
        .unwrap();
    let end = done(review(vec![finding("late")], vec![]));
    let finished = finished(work.attempt, end);
    sim.apply(finished.clone()).unwrap();
    assert_eq!(sim.run.validity(Review), Validity::Superseded(2));
    assert!(sim.run.findings().is_empty());
    assert_eq!(sim.run.evidence().last().unwrap().attempt, work.attempt);
    // The same outcome cannot be recorded twice.
    assert_eq!(sim.apply(finished), Err(Refused::Duplicate));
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
    let cause = Cause::ChecksFailed {
        stage: Test,
        checks: vec!["unit".into()],
    };
    assert_eq!(request.cause, cause);
    let source = &sim.run.evidence()[request.evidence.unwrap()];
    assert_eq!((source.stage, source.attempt), (Test, 4));
}

#[test]
fn check_without_result_is_repeated_and_never_counts_as_passed() {
    let timeout = CheckStatus::NoResult("timed out".into());
    let cases = [
        (checks("unit", timeout), "unit: timed out"),
        (BTreeMap::new(), "unit: not reported"),
    ];
    for (results, reason) in cases {
        let mut sim = Sim::new();
        sim.returns(Test, StageResult::Test(results.clone()));
        assert_eq!(sim.drive(), [Plan, CheckPlan, Implement, Test]);
        let paused = Status::Paused {
            stage: Test,
            reason: PauseReason::Blocked(reason.into()),
        };
        assert_eq!(sim.run.status(), &paused);
        // The outcome is kept, and resuming asks for the checks again and not for a change.
        let last = sim.run.evidence().last().unwrap();
        assert_eq!(last.result, StageResult::Test(results));
        sim.resume().unwrap();
        assert_eq!(
            sim.run.requests()[0].cause,
            Cause::ChecksWithoutResult(Test)
        );
        assert_eq!(sim.drive(), [Test, Review, PreMerge, Merge]);
    }
}

#[test]
fn failure_is_repaired_while_another_check_stays_unresolved() {
    let mut process = process("base");
    let unit = process.checks["unit"].clone();
    process.checks.insert("device".into(), unit);
    let results = |unit, device| {
        StageResult::Test(BTreeMap::from([
            ("unit".to_string(), unit),
            ("device".to_string(), device),
        ]))
    };
    let unreachable = CheckStatus::NoResult("no device".into());
    let mut sim = Sim::with(process);
    let mixed = results(CheckStatus::Failed, unreachable.clone());
    sim.returns(Test, mixed.clone());
    sim.returns(Test, results(CheckStatus::Passed, unreachable));
    sim.returns(Test, results(CheckStatus::Passed, CheckStatus::Passed));
    sim.until(Implement);
    sim.step();
    sim.step();
    assert_eq!(sim.run.unresolved_checks(), ["device: no device"]);
    assert_eq!(sim.run.evidence().last().unwrap().result, mixed);
    // The implementer is asked only about the check that failed.
    let only_unit = Cause::ChecksFailed {
        stage: Test,
        checks: vec!["unit".into()],
    };
    assert_eq!(sim.run.requests()[0].cause, only_unit);
    // Once that is fixed, only the infrastructure is left. No further change is asked for, and the run cannot go on.
    sim.drive();
    let paused = Status::Paused {
        stage: Test,
        reason: PauseReason::Blocked("device: no device".into()),
    };
    assert_eq!(sim.run.status(), &paused);
    assert_eq!(sim.run.requests().len(), 1);
    sim.resume().unwrap();
    assert_eq!(sim.drive(), [Test, Review, PreMerge, Merge]);
    assert!(sim.run.unresolved_checks().is_empty());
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
    // A retry lets the run continue with another plan.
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
            evidence: vec![Reference::Text(" ".into())],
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

/// Every plan is rejected for the same reason, and the arbiter always asks to reconcile.
fn endless_dispute(limits: Limits) -> Sim {
    let mut sim = Sim::with(Process {
        limits,
        ..process("base")
    });
    let reconcile = PlanRuling::Reconcile {
        instruction: "use the existing table".into(),
    };
    for _ in 0..20 {
        sim.returns(CheckPlan, objection(ObjectionKind::Preference));
        sim.returns(ArbitratePlan, plan_arbitration(vec![reconcile.clone()]));
    }
    sim
}

fn alternatives(run: &Run) -> usize {
    let requests = run.requests().iter();
    requests.filter(|r| r.cause == Cause::Alternative).count()
}

#[test]
fn failed_reconciliation_leads_to_one_alternative_plan_and_then_to_a_person() {
    let mut sim = endless_dispute(Limits::default());
    let trace = sim.drive();
    // Each approach has its plan, two corrections and two reconciliations.
    assert_eq!(trace.iter().filter(|s| **s == Plan).count(), 10);
    assert_eq!(alternatives(&sim.run), 1);
    assert_eq!(sim.run.counters().replans, 1);
    assert_eq!(sim.wait(), &Wait::PlanDeadlock(vec!["no".into()]));
    assert_eq!(sim.run.candidate(), None);
    // The request points to the ruling that ended the first approach.
    let requests = sim.run.requests();
    let alternative = requests.iter().find(|r| r.cause == Cause::Alternative);
    let source = alternative.unwrap().evidence.unwrap();
    assert_eq!(sim.run.evidence()[source].stage, ArbitratePlan);
    // A retry is one more reconciliation, not another alternative.
    sim.decide(Action::Retry).unwrap();
    assert_eq!(sim.drive(), [Plan, CheckPlan, ArbitratePlan]);
    assert_eq!(alternatives(&sim.run), 1);
    assert!(matches!(sim.wait(), Wait::PlanDeadlock(_)));
}

#[test]
fn alternative_plan_can_succeed_and_uses_the_replan_allowance() {
    let mut sim = endless_dispute(Limits::default());
    while alternatives(&sim.run) == 0 {
        assert!(sim.step(), "no alternative was asked for");
    }
    sim.script.clear();
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);

    let mut sim = endless_dispute(Limits {
        replans: 0,
        ..Limits::default()
    });
    sim.drive();
    assert_eq!(alternatives(&sim.run), 0);
    assert!(matches!(sim.wait(), Wait::PlanDeadlock(_)));
}

#[test]
fn new_base_begins_a_new_plan_dispute() {
    // All corrections of the plan were used up before.
    let mut sim = Sim::new();
    let rejected = objection(ObjectionKind::Preference);
    sim.returns(CheckPlan, rejected.clone());
    sim.returns(CheckPlan, rejected.clone());
    sim.until_refresh();
    sim.returns(CheckPlan, rejected.clone());
    sim.returns(CheckPlan, rejected);
    let corrected = [CheckPlan, Plan, CheckPlan, Plan, CheckPlan, Implement];
    assert_eq!(sim.drive()[..6], corrected);

    // So was the alternative, which has led back to the plan that is implemented already.
    let mut sim = endless_dispute(Limits {
        replans: 5,
        ..Limits::default()
    });
    let dispute = std::mem::take(&mut sim.script);
    sim.returns(Plan, plan("p"));
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    sim.decide(Action::Replan("simpler".into())).unwrap();
    sim.script = dispute.clone();
    while alternatives(&sim.run) == 0 {
        assert!(sim.step(), "no alternative was asked for");
    }
    sim.script.clear();
    sim.returns(Plan, plan("p"));
    sim.until_refresh();
    sim.script = dispute;
    sim.drive();
    assert_eq!(alternatives(&sim.run), 2);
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

    // Neither uses up what the other may, and each has its own bound: two retries here.
    let incomplete = || End::Incomplete("no commit".into());
    let interrupted = || End::Interrupted;
    let pause = |reason: &str| Status::Paused {
        stage: Implement,
        reason: PauseReason::RetriesExhausted(reason.into()),
    };
    for (ends, status, counted) in [
        (
            vec![interrupted(), incomplete(), interrupted(), incomplete()],
            Status::Completed,
            (0, 0),
        ),
        (
            vec![incomplete(), interrupted(), interrupted(), interrupted()],
            pause("interrupted"),
            (1, 3),
        ),
        (
            vec![interrupted(), incomplete(), incomplete(), incomplete()],
            pause("no commit"),
            (3, 1),
        ),
    ] {
        let mut sim = Sim::new();
        for end in ends {
            sim.then(Implement, end);
        }
        sim.drive();
        assert_eq!(sim.run.status(), &status);
        let counters = sim.run.counters();
        let in_a_row = (counters.failures_in_a_row, counters.interruptions_in_a_row);
        assert_eq!(in_a_row, counted);
        if status != Status::Completed {
            // Both have as many retries as before, once a person has looked at it.
            for end in [interrupted(), incomplete(), interrupted(), incomplete()] {
                sim.then(Implement, end);
            }
            sim.resume().unwrap();
            sim.drive();
            assert_eq!(sim.run.status(), &Status::Completed);
        }
    }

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
        sim.resume().unwrap();
    }
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
}

/// Retries until the run no longer waits for this limit, and expects that one retry is enough.
fn retry(sim: &mut Sim, limit: Limit) {
    assert_eq!(sim.wait(), &Wait::Limit(limit));
    let before = sim.run.allowance(limit);
    assert!(before.used >= before.configured + before.granted);
    sim.decide(Action::Retry).unwrap();
    let after = sim.run.allowance(limit);
    assert_eq!(after.configured, before.configured);
    assert_eq!(
        after.configured + after.granted,
        before.used + limit.default_grant()
    );
    assert_ne!(sim.run.next(), Next::Wait);
}

#[test]
fn retry_adds_a_fixed_allowance_every_time() {
    for configured in [0, 1, 4] {
        let mut limited = process("base");
        limited.limits.stage_attempts = configured;
        let mut sim = Sim::with(limited);
        for _ in 0..40 {
            sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)));
        }
        assert_eq!(sim.drive().len(), configured as usize);
        for _ in 0..2 {
            retry(&mut sim, Limit::StageAttempts);
            assert_eq!(sim.drive().len(), 5);
        }
    }
}

#[test]
fn retry_after_exhausted_replans_or_refreshes_allows_exactly_one_more() {
    for configured in [0, 2] {
        let mut limited = process("base");
        limited.limits.replans = configured;
        limited.limits.validation_repairs = 0;
        let mut sim = Sim::with(limited);
        for _ in 0..10 {
            sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)));
        }
        sim.drive();
        for n in 1..=2 {
            retry(&mut sim, Limit::Replans);
            assert_eq!(sim.drive(), [Plan, CheckPlan, Implement, Test]);
            assert_eq!(sim.run.counters().replans, configured + n);
        }
    }

    let mut limited = process("base");
    limited.limits.refreshes = 0;
    let mut sim = Sim::with(limited);
    sim.returns(Merge, StageResult::Merge(MergeResult::TargetMoved));
    sim.drive();
    retry(&mut sim, Limit::Refreshes);
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn grant_ends_with_the_count_it_extends() {
    let mut sim = endless_dispute(Limits {
        replans: 0,
        ..Limits::default()
    });
    sim.drive();
    sim.decide(Action::Retry).unwrap();
    assert_eq!(sim.run.allowance(Limit::Reconciliations).granted, 1);
    sim.decide(Action::Replan("differently".into())).unwrap();
    let allowance = sim.run.allowance(Limit::Reconciliations);
    assert_eq!((allowance.granted, allowance.used), (0, 0));
}

#[test]
fn late_copy_of_a_command_does_nothing() {
    // The granted attempts are used up without any result, so the run waits again in view of the same evidence.
    let mut limited = process("base");
    limited.limits.stage_attempts = 2;
    limited.limits.retries = 9;
    let mut sim = Sim::with(limited);
    for _ in 0..20 {
        sim.then(Implement, End::Incomplete("malformed".into()));
    }
    sim.drive();
    let retry = sim.decision(Action::Retry);
    let evidence = sim.run.evidence_id();
    sim.apply(retry.clone()).unwrap();
    refused(&mut sim, retry.clone(), Refused::Answered);
    sim.drive();
    assert_eq!(sim.wait(), &Wait::Limit(Limit::StageAttempts));
    assert_eq!(sim.run.evidence_id(), evidence);
    refused(&mut sim, retry, Refused::Answered);
    assert_eq!(sim.run.allowance(Limit::StageAttempts).granted, 5);
    // A new retry answers the new wait.
    sim.decide(Action::Retry).unwrap();
    assert_eq!(sim.run.allowance(Limit::StageAttempts).granted, 10);

    // Resuming allows more attempts too.
    let mut sim = Sim::new();
    for _ in 0..20 {
        sim.then(Plan, End::Incomplete("malformed".into()));
    }
    sim.drive();
    let at = sim.run.decision_point();
    sim.apply(Event::Resumed { at: at.clone() }).unwrap();
    sim.drive();
    refused(&mut sim, Event::Resumed { at }, Refused::Answered);
    sim.resume().unwrap();
}

#[test]
fn command_for_an_answered_wait_or_changed_evidence_is_refused() {
    let mut sim = Sim::new();
    sim.returns(Merge, StageResult::Merge(MergeResult::Unknown));
    sim.found.push_back(MergeFound::Unknown);
    sim.drive();
    // Two people answer the same wait. The second one learns that it was answered.
    let second = sim.decision(Action::Fix("another idea".into()));
    sim.decide(Action::Retry).unwrap();
    refused(&mut sim, second, Refused::Answered);
    // A command sent while the run was working does not answer a wait that began later.
    let mut limited = process("base");
    limited.limits.stage_attempts = 1;
    let mut sim = Sim::with(limited);
    sim.then(Plan, End::Incomplete("malformed".into()));
    let early = sim.decision(Action::Retry);
    let evidence = sim.run.evidence_id();
    sim.drive();
    assert_eq!(sim.run.evidence_id(), evidence);
    refused(&mut sim, early, Refused::Answered);
    // Changed evidence is reported as such.
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let approve = sim.decision(Action::Approve);
    sim.decide(Action::Fix("rename it".into())).unwrap();
    refused(&mut sim, approve, Refused::Stale);
}

#[test]
fn retry_is_refused_when_there_is_nothing_to_retry() {
    let mut running = Sim::new();
    let mut approval = Sim::new();
    approval.returns(Implement, needing_approval("c"));
    approval.drive();
    for sim in [&mut running, &mut approval] {
        let before = sim.run.clone();
        assert_eq!(sim.decide(Action::Retry), Err(Refused::NothingToRetry));
        assert_eq!(sim.run, before);
    }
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
fn conflict_with_the_base_is_resolved_by_an_implementer_after_the_plan_was_checked() {
    let mut sim = Sim::new();
    sim.until_refresh();
    let earlier = sim.run.candidate().cloned();
    sim.refreshes.push_back(Refreshing::Conflicts);
    // Until then, the candidate is the earlier one, and nothing about it is valid any more.
    let work = sim.until(Implement);
    assert_eq!(sim.trace, [CheckPlan]);
    assert_eq!(sim.run.candidate().cloned(), earlier);
    assert_eq!(sim.run.validity(Implement), Validity::Superseded(1));
    assert!(matches!(sim.run.validity(Test), Validity::Stale(_)));
    assert_eq!(work.answers, 1);
    let cause = &sim.run.requests()[0].cause;
    let base = sim.run.process().base.clone();
    let paths = ["file".to_string()].into();
    let expected = Cause::BaseConflict {
        base,
        candidate: earlier.unwrap().commit,
        paths,
    };
    assert_eq!(cause, &expected);
    // The whole change is reviewed again.
    assert_eq!(sim.until(Review).since, None);
    assert_eq!(sim.drive()[1..], [Implement, Test, Review, PreMerge, Merge]);

    // If the plan does not fit the new base, nobody resolves conflicts for the old one.
    let mut sim = Sim::new();
    sim.until_refresh();
    sim.refreshes.push_back(Refreshing::Conflicts);
    sim.returns(CheckPlan, objections());
    assert_eq!(
        sim.drive(),
        [
            CheckPlan, Plan, CheckPlan, Implement, Test, Review, PreMerge, Merge
        ]
    );
}

fn objections() -> StageResult {
    StageResult::CheckPlan(vec![Objection {
        kind: ObjectionKind::WrongFact,
        summary: "the base has changed this".into(),
    }])
}

#[test]
fn plan_that_does_not_fit_the_new_base_is_made_again() {
    let mut sim = Sim::new();
    sim.until_refresh();
    sim.returns(CheckPlan, objections());
    assert_eq!(
        sim.drive(),
        [
            CheckPlan, Plan, CheckPlan, Implement, Test, Review, PreMerge, Merge
        ]
    );
}

#[test]
fn run_waits_until_it_can_continue_on_the_target() {
    let mut sim = Sim::new();
    sim.until_refresh();
    for _ in 0..5 {
        sim.refreshes.push_back(Refreshing::Fails);
    }
    let before = sim.run.process().clone();
    sim.drive();
    for _ in 0..4 {
        let reason = PauseReason::Blocked("it is unusable".into());
        let stage = PreMerge;
        assert_eq!(sim.run.status(), &Status::Paused { stage, reason });
        assert_eq!(sim.run.process(), &before);
        sim.resume().unwrap();
        assert!(matches!(sim.run.next(), Next::Refresh { .. }));
        assert_eq!(sim.drive(), []);
    }
    assert_eq!(sim.run.counters().refreshes, 0);
    sim.resume().unwrap();
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
    assert_eq!(sim.run.counters().refreshes, 1);
}

#[test]
fn missing_target_pauses_the_run_and_changes_nothing() {
    // Before the final checks, and before a person is asked.
    for stage in [PreMerge, Approve] {
        let mut sim = Sim::new();
        sim.returns(Implement, needing_approval("one"));
        while !(matches!(sim.run.next(), Next::ReadTarget { .. })
            && (stage == PreMerge || sim.trace.contains(&PreMerge)))
        {
            assert!(sim.step());
        }
        let before = sim.run.clone();
        for _ in 0..5 {
            let evidence = sim.run.evidence_id();
            let gone = |problem: Option<&str>| Event::NotRefreshed {
                evidence: evidence.clone(),
                problem: problem.map(String::from),
            };
            // That it is at the base answers another question.
            refused(&mut sim, gone(None), Refused::NotApplicable);
            sim.apply(gone(Some("it is gone"))).unwrap();
            let reason = PauseReason::Blocked("it is gone".into());
            assert_eq!(sim.run.status(), &Status::Paused { stage, reason });
            refused(&mut sim, gone(Some("late")), Refused::NotApplicable);
            assert_eq!(sim.run.counters(), before.counters());
            assert_eq!(sim.run.evidence(), before.evidence());
            sim.resume().unwrap();
            assert_eq!(sim.run.next(), before.next());
        }
        sim.drive();
        assert!(matches!(sim.wait(), Wait::Approval(_)));
        assert_eq!(sim.run.counters().refreshes, 0);
    }
}

#[test]
fn target_that_is_at_the_base_again_needs_no_refresh_and_no_new_approval() {
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    sim.returns(Merge, StageResult::Merge(MergeResult::TargetMoved));
    sim.refreshes.push_back(Refreshing::Returns);
    sim.decide(Action::Approve).unwrap();
    assert_eq!(sim.drive(), [Merge, Merge]);
    assert_eq!(sim.run.counters().refreshes, 0);
}

/// A run at the moment at which it has to refresh, although a person has approved it.
fn approved_too_late() -> Sim {
    let mut sim = Sim::new();
    sim.flags(Implement, done(needing_approval("c")), [Flag::DataLoss]);
    sim.returns(Review, review(vec![finding("f")], vec![]))
        .returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.drive();
    sim.returns(Merge, StageResult::Merge(MergeResult::TargetMoved));
    sim.decide(Action::Approve).unwrap();
    sim.until(Merge);
    sim.step();
    sim.trace.clear();
    assert!(matches!(sim.run.next(), Next::Refresh { .. }));
    sim
}

#[test]
fn change_of_the_process_makes_stale_what_depends_on_it() {
    type Change = fn(&mut Process);
    let base = vec![Input::Base, Input::Candidate];
    let with = |more: Input| [base.clone(), vec![more]].concat();
    let cases: [(Change, &[&str], Stage, Vec<Input>); 7] = [
        (|_| {}, &[], Test, base.clone()),
        (
            |p| p.reviewer = Digest::of("other"),
            &["reviewer"],
            Review,
            with(Input::Definition),
        ),
        (
            |p| p.approval_policy = Digest::of("other"),
            &["approval_policy"],
            Approve,
            [base.clone(), vec![Input::Policy]].concat(),
        ),
        (
            |p| p.checks.get_mut("unit").unwrap().definition = Digest::of("other"),
            &["checks.unit"],
            Test,
            with(Input::Checks),
        ),
        (
            |p| p.plan_checker = Digest::of("other"),
            &["plan_checker"],
            CheckPlan,
            vec![Input::Base, Input::Definition],
        ),
        (
            |p| p.challenger = Digest::of("other"),
            &["challenger"],
            Challenge,
            vec![Input::Candidate, Input::Definition],
        ),
        (|p| p.limits.replans = 7, &["limits"], Test, base.clone()),
    ];
    for (change, changed, stage, expected) in cases {
        let mut sim = approved_too_late();
        let before = sim.run.clone();
        sim.refreshes.push_back(Refreshing::Merges(change));
        sim.step();
        let Validity::Stale(mut inputs) = sim.run.validity(stage) else {
            panic!("{changed:?}: {stage:?} is {:?}", sim.run.validity(stage));
        };
        inputs.sort();
        let mut expected = expected.clone();
        expected.sort();
        assert_eq!(inputs, expected, "{changed:?}");
        // Neither the plan nor the implementation depends on any of this.
        for stage in [Plan, Implement] {
            assert_eq!(sim.run.validity(stage), Validity::Valid);
        }
        // The record says so too, and names both versions.
        let decisions = processfile::provenance::decisions(Some(&before), &sim.run);
        let refresh = &decisions[0];
        assert_eq!(refresh.kind, processfile::provenance::Kind::Refresh);
        assert_eq!(refresh.outcome["base"], sim.run.process().base.as_str());
        let reason = &refresh.reason;
        assert_eq!(reason["from"]["base"], before.process().base.as_str());
        assert_eq!(reason["process"], serde_json::json!(changed));
        let stale = reason["stale"].as_object().unwrap();
        assert!(stale.contains_key(&stage.name()), "{stale:?}");
        assert!(!stale.contains_key("plan") && !stale.contains_key("implement"));
        // The run goes on with the first obligation that is affected.
        assert_eq!(sim.drive(), [CheckPlan, Test, Review, PreMerge]);
    }
}

#[test]
fn what_was_found_and_decided_outlasts_the_base() {
    for conflicts in [false, true] {
        let mut sim = approved_too_late();
        let old_approval = sim.decision(Action::Approve);
        let before = sim.run.clone();
        if conflicts {
            sim.refreshes.push_back(Refreshing::Conflicts);
        }
        sim.step();
        assert_eq!(sim.run.findings(), before.findings());
        assert_eq!(sim.run.evidence(), before.evidence());
        assert_eq!(sim.run.decisions(), before.decisions());
        // A review that says nothing about the settled finding is no answer.
        sim.returns(Review, review(vec![], vec![]));
        sim.drive();
        assert_eq!(sim.run.failures().len(), 1);
        // The flag still needs a person, and what the person approved was something else.
        let Wait::Approval(reasons) = sim.wait() else {
            panic!("{:?}", sim.run.status());
        };
        assert!(reasons.contains(&ApprovalReason::Flag(Flag::DataLoss)));
        refused(&mut sim, old_approval, Refused::Stale);
        sim.decide(Action::Approve).unwrap();
        assert_eq!(sim.drive(), [Merge]);
    }
}

#[test]
fn refresh_is_refused_if_a_person_has_decided_something_meanwhile() {
    let mut sim = approved_too_late();
    let evidence = sim.run.evidence_id();
    sim.decide(Action::Fix("rename it".into())).unwrap();
    let late = |evidence| Event::Refreshed {
        evidence,
        process: Box::new(process("other")),
        outcome: Refresh::Merged(candidate("other")),
    };
    refused(&mut sim, late(evidence.clone()), Refused::Stale);
    let problem = Some("it is unusable".into());
    let cannot = Event::NotRefreshed { evidence, problem };
    refused(&mut sim, cannot, Refused::Stale);
    // What the person asked for comes first. The base is refreshed once, for its result.
    assert_eq!(
        sim.drive(),
        [Implement, Test, Review, CheckPlan, Test, Review, PreMerge]
    );
    assert_eq!(sim.run.counters().refreshes, 1);
}

fn merged() -> End {
    done(StageResult::Merge(MergeResult::Merged("m".into())))
}

/// Applies an event that must be refused and must change nothing.
fn refused(sim: &mut Sim, event: Event, why: Refused) {
    let before = sim.run.clone();
    assert_eq!(sim.apply(event), Err(why));
    assert_eq!(sim.run, before);
}

#[test]
fn completed_merge_is_never_lost() {
    for action in [
        Action::Fix("too late".into()),
        Action::Replan("too late".into()),
        Action::Repeat(Review, "too late".into()),
        Action::Cancel,
    ] {
        let mut sim = Sim::new();
        let attempt = sim.start(Merge).attempt;
        sim.decide(action).unwrap();
        // Nothing else starts before the outcome is known.
        assert!(matches!(sim.run.next(), Next::Await(_)));
        let end = merged();
        sim.apply(finished(attempt, end)).unwrap();
        assert_eq!(sim.run.status(), &Status::Completed);
        assert_eq!(sim.run.evidence().last().unwrap().stage, Merge);
    }
}

#[test]
fn outcome_of_work_that_was_never_issued_is_refused() {
    let mut sim = Sim::new();
    for attempt in [0, 1, 7] {
        let end = merged();
        refused(&mut sim, finished(attempt, end), Refused::NotIssued);
    }
    // Being next is not the same as being started.
    let attempt = sim.until(Merge).attempt;
    let end = merged();
    refused(&mut sim, finished(attempt, end), Refused::NotIssued);
}

#[test]
fn only_the_next_work_can_be_started_and_only_once() {
    let mut sim = Sim::new();
    let review = sim.until(Review);
    for wrong in [
        Work {
            stage: Merge,
            ..review.clone()
        },
        Work {
            attempt: review.attempt + 1,
            ..review.clone()
        },
        Work {
            inputs: Inputs::new(),
            ..review.clone()
        },
    ] {
        refused(&mut sim, Event::Started(wrong), Refused::Stale);
    }
    sim.apply(Event::Started(review.clone())).unwrap();
    refused(&mut sim, Event::Started(review), Refused::Stale);
}

#[test]
fn outcome_for_another_stage_or_run_is_refused() {
    let mut sim = Sim::new();
    let attempt = sim.start(Test).attempt;
    let end = merged();
    refused(&mut sim, finished(attempt, end), Refused::WrongStage);

    // Two runs at the same point have equal attempt numbers.
    let mut other = Run::new("other", "task", process("base"));
    let Next::Run(work) = other.next() else {
        panic!("a new run has work");
    };
    other.apply("other", Event::Started(work.clone())).unwrap();
    let event = finished(work.attempt, done(plan("p")));
    let before = other.clone();
    assert_eq!(other.apply("run", event.clone()), Err(Refused::WrongRun));
    assert_eq!(other, before);
    other.apply("other", event).unwrap();
}

#[test]
fn outcome_is_recorded_only_once() {
    let mut sim = Sim::new();
    let attempt = sim.start(Implement).attempt;
    let event = finished(attempt, done(StageResult::Implement(candidate("c"))));
    sim.apply(event.clone()).unwrap();
    refused(&mut sim, event.clone(), Refused::Duplicate);
    sim.drive();
    refused(&mut sim, event, Refused::Duplicate);
}

#[test]
fn cancelled_run_keeps_a_late_outcome_as_history() {
    let mut sim = Sim::new();
    let attempt = sim.start(Implement).attempt;
    sim.decide(Action::Cancel).unwrap();
    let end = done(StageResult::Implement(candidate("c")));
    sim.apply(finished(attempt, end)).unwrap();
    assert_eq!(sim.run.status(), &Status::Stopped);
    assert_eq!(sim.run.evidence().last().unwrap().stage, Implement);
    assert_eq!(sim.run.next(), Next::Wait);
}

/// The ends after which the target may or may not have changed.
fn unclear_ends() -> [End; 4] {
    [
        done(StageResult::Merge(MergeResult::Unknown)),
        End::Interrupted,
        End::Incomplete("no output".into()),
        End::UsageLimited { resets_at: None },
    ]
}

#[test]
fn unclear_merge_is_checked_before_anything_else() {
    for end in unclear_ends() {
        let mut sim = Sim::new();
        sim.then(Merge, end);
        let attempt = sim.start(Merge).attempt;
        sim.step();
        let check = Next::CheckMerge { attempt };
        assert_eq!(sim.run.next(), check);
        // A person's request does not get around the check.
        sim.decide(Action::Fix("something else".into())).unwrap();
        assert_eq!(sim.run.next(), check);
        let found = MergeFound::Merged("m".into());
        let other = Event::MergeChecked {
            attempt: attempt - 1,
            found: found.clone(),
        };
        refused(&mut sim, other, Refused::NotApplicable);
        sim.found.push_back(found);
        sim.step();
        assert_eq!(sim.run.status(), &Status::Completed);
    }
}

#[test]
fn exhausted_limit_does_not_hide_an_unclear_merge() {
    let mut limited = process("base");
    limited.limits.stage_attempts = 7;
    let mut sim = Sim::with(limited);
    sim.returns(Merge, StageResult::Merge(MergeResult::Unknown));
    let attempt = sim.start(Merge).attempt;
    sim.step();
    assert_eq!(sim.run.counters().attempts, 7);
    assert_eq!(sim.run.next(), Next::CheckMerge { attempt });
}

#[test]
fn merge_is_repeated_only_after_it_is_known_not_to_have_happened() {
    let mut sim = Sim::new();
    sim.then(Merge, End::Interrupted);
    sim.found.push_back(MergeFound::NotMerged);
    let trace = sim.drive();
    assert_eq!(trace[trace.len() - 2..], [Merge, Merge]);
    assert_eq!(sim.run.status(), &Status::Completed);

    // If the target changed in another way, the candidate is refreshed first.
    let mut sim = Sim::new();
    sim.then(Merge, End::Interrupted);
    sim.found.push_back(MergeFound::TargetMoved);
    let trace = sim.drive();
    let first = trace.iter().position(|s| *s == Merge).unwrap();
    assert_eq!(
        trace[first..],
        [Merge, CheckPlan, Test, Review, PreMerge, Merge]
    );

    // A merge that keeps failing this way is bounded like any other failure.
    let mut sim = Sim::new();
    for _ in 0..3 {
        sim.then(Merge, End::Interrupted);
        sim.found.push_back(MergeFound::NotMerged);
    }
    sim.drive();
    let status = sim.run.status();
    assert!(matches!(status, Status::Paused { stage: Merge, .. }));
}

#[test]
fn retry_of_an_unknown_merge_looks_again_and_does_not_merge() {
    let mut sim = Sim::new();
    sim.returns(Merge, StageResult::Merge(MergeResult::Unknown));
    sim.found.push_back(MergeFound::Unknown);
    sim.drive();
    for _ in 0..3 {
        assert_eq!(sim.wait(), &Wait::UnknownMergeOutcome);
        sim.decide(Action::Retry).unwrap();
        assert!(matches!(sim.run.next(), Next::CheckMerge { .. }));
        sim.found.push_back(MergeFound::Unknown);
        assert!(sim.drive().is_empty());
    }
    sim.decide(Action::Retry).unwrap();
    sim.found.push_back(MergeFound::Merged("m".into()));
    assert!(sim.drive().is_empty());
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn person_who_knows_what_became_of_a_merge_can_say_so() {
    for (merged, cancelled) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut sim = Sim::new();
        let said = Action::Merged(merged);
        // Only if that is the question.
        assert_eq!(sim.decide(said.clone()), Err(Refused::NotApplicable));
        sim.returns(Merge, StageResult::Merge(MergeResult::Unknown));
        sim.found.push_back(MergeFound::Unknown);
        sim.drive();
        if cancelled {
            sim.decide(Action::Cancel).unwrap();
            sim.found.push_back(MergeFound::Unknown);
            sim.drive();
        }
        assert_eq!(sim.wait(), &Wait::UnknownMergeOutcome);
        sim.decide(said).unwrap();
        // It is passed on to whoever looks again, and counts once.
        assert!(matches!(sim.run.next(), Next::CheckMerge { .. }));
        assert_eq!(sim.run.told(), Some(merged));
        sim.found.push_back(match merged {
            true => MergeFound::Merged("m".into()),
            false => MergeFound::NotMerged,
        });
        sim.step();
        assert_eq!(sim.run.told(), None);
        match (merged, cancelled) {
            (true, _) => assert_eq!(sim.run.status(), &Status::Completed),
            (false, true) => assert_eq!(sim.run.status(), &Status::Stopped),
            (false, false) => assert_eq!(sim.drive(), [Merge]),
        }
    }
}

#[test]
fn cancelled_run_stops_only_after_an_unclear_merge_is_settled() {
    let cases = [
        (MergeFound::Merged("m".into()), Status::Completed),
        (MergeFound::NotMerged, Status::Stopped),
        (MergeFound::TargetMoved, Status::Stopped),
    ];
    for (found, status) in cases {
        let mut sim = Sim::new();
        sim.then(Merge, End::Interrupted);
        sim.start(Merge);
        sim.decide(Action::Cancel).unwrap();
        sim.step();
        assert!(matches!(sim.run.next(), Next::CheckMerge { .. }));
        // The run cannot be taken up again meanwhile.
        let fix = sim.decide(Action::Fix("after all".into()));
        assert_eq!(fix, Err(Refused::NotApplicable));
        sim.found.push_back(found);
        sim.step();
        assert_eq!(sim.run.status(), &status);
        assert_eq!(sim.run.next(), Next::Wait);
    }
}

#[test]
fn late_observations_are_refused() {
    let mut sim = Sim::new();
    sim.until(PreMerge);
    // The read that was asked for before a person's request is not the read that is needed after it.
    let evidence = sim.run.evidence_id();
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    let moved = Event::TargetRead {
        evidence,
        moved: true,
    };
    refused(&mut sim, moved, Refused::Stale);
    let unasked = Event::Refreshed {
        evidence: sim.run.evidence_id(),
        process: Box::new(process("other")),
        outcome: Refresh::Merged(candidate("other")),
    };
    refused(&mut sim, unasked, Refused::NotApplicable);
}

#[test]
fn decisions_apply_only_where_they_make_sense() {
    let mut sim = Sim::new();
    let refused = Err(Refused::NotApplicable);
    assert_eq!(sim.decide(Action::Approve), refused);
    assert_eq!(sim.decide(Action::Retry), Err(Refused::NothingToRetry));
    assert_eq!(
        sim.decide(Action::Fix("nothing to fix yet".into())),
        refused
    );
    assert_eq!(sim.decide(Action::Repeat(Review, String::new())), refused);
    assert_eq!(sim.decide(Action::Repeat(Approve, String::new())), refused);
    assert_eq!(sim.run, Run::new("run", "task", process("base")));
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

#[test]
fn delegated_corrections_require_permission_a_message_and_an_approval_wait() {
    let grant = Grant {
        delegate: "reviewer".into(),
        granted_by: "Ada".into(),
        repository: "/project".into(),
        target: "main".into(),
        may: [Permission::Fix].into(),
        allow_reasons: Default::default(),
    };
    let mut sim = Sim::new();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let at = sim.run.decision_point();
    let fix = |at, message: &str| Event::DelegatedFix {
        at: Box::new(at),
        grant: grant.clone(),
        message: message.into(),
    };
    let before = sim.run.clone();
    assert_eq!(
        sim.apply(Event::Delegated {
            at: Box::new(at.clone()),
            grant: grant.clone()
        }),
        Err(Refused::NotPermitted)
    );
    let approver = Grant {
        may: [Permission::Approve].into(),
        ..grant.clone()
    };
    assert_eq!(
        sim.apply(Event::DelegatedFix {
            at: Box::new(at.clone()),
            grant: approver,
            message: "please".into()
        }),
        Err(Refused::NotPermitted)
    );
    assert_eq!(sim.apply(fix(at.clone(), " \n")), Err(Refused::NoMessage));
    assert_eq!(sim.run, before);
    for status in [
        Status::Running,
        Status::Paused {
            stage: Implement,
            reason: PauseReason::Blocked("wait".into()),
        },
        Status::AwaitingHuman(Wait::MissingInformation("why".into())),
        Status::AwaitingHuman(Wait::PlanDeadlock(vec![])),
        Status::AwaitingHuman(Wait::UnknownMergeOutcome),
        Status::AwaitingHuman(Wait::Limit(Limit::StageAttempts)),
        Status::Completed,
        Status::Stopped,
        at.status,
    ] {
        let mut value = serde_json::to_value(&before).unwrap();
        value["cancelled"] = matches!(status, Status::AwaitingHuman(Wait::Approval(_))).into();
        value["status"] = serde_json::to_value(status).unwrap();
        let mut run: Run = serde_json::from_value(value).unwrap();
        let unchanged = run.clone();
        assert_eq!(
            run.apply("run", fix(run.decision_point(), "fix")),
            Err(Refused::NotApplicable)
        );
        assert_eq!(run, unchanged);
    }
    let mut limited = process("base");
    limited.limits.stage_attempts = before.counters().attempts;
    let mut sim = Sim::with(limited);
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let before = sim.run.clone();
    sim.apply(fix(sim.run.decision_point(), "fix")).unwrap();
    assert_eq!(sim.run.evidence(), before.evidence());
    assert_eq!(sim.run.counters(), before.counters());
    for limit in [
        Limit::Reconciliations,
        Limit::Replans,
        Limit::Refreshes,
        Limit::StageAttempts,
    ] {
        assert_eq!(sim.run.allowance(limit), before.allowance(limit));
    }
    assert_eq!(
        sim.run.status(),
        &Status::AwaitingHuman(Wait::Limit(Limit::StageAttempts))
    );
}

#[test]
fn capacity_waits_consume_no_limits() {
    let mut definition = process("base");
    definition.limits.retries = 0;
    let mut sim = Sim::with(definition);
    for _ in 0..10 {
        sim.then(Implement, End::NoCapacity("disk".into()));
    }
    for _ in 0..10 {
        sim.drive();
        assert_eq!(
            sim.run.status(),
            &Status::Paused {
                stage: Implement,
                reason: PauseReason::Capacity("disk".into())
            }
        );
        sim.resume().unwrap();
    }
    assert_eq!(sim.drive(), [Implement, Test, Review, PreMerge, Merge]);
    assert_eq!(sim.run.status(), &Status::Completed);
}
