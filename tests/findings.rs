//! Review, challenge, arbitration and provisional decisions.

mod common;
use Stage::*;
use common::*;
use processfile::engine::*;
use processfile::model::*;
use processfile::policy::{ApprovalReason, Disposition, after_arbitration, after_challenge};
use std::collections::{BTreeMap, BTreeSet};

/// A run whose first review raises one finding that the challenger cannot settle.
fn disputed() -> Sim {
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Uncertain)]));
    sim
}

fn allowed() -> Sim {
    let mut sim = disputed();
    sim.returns(
        Arbitrate,
        arbitrate(vec![(1, Conclusion::Uncertain, Choice::Proceed)]),
    );
    sim
}

fn holds() -> Recheck {
    Recheck::Holds {
        evidence: evidence(),
    }
}

fn lost_validation(rechecks: Vec<(u32, Recheck)>) -> StageResult {
    StageResult::Review(processfile::model::Review {
        findings: vec![],
        assessments: BTreeMap::from([(
            "Cargo.toml".to_string(),
            Assessment::ValidationLost("suite no longer runs".into()),
        )]),
        rechecks: rechecks
            .into_iter()
            .map(|(id, r)| (FindingId(id), r))
            .collect(),
    })
}

fn with_inventory(commit: &str, digest: &str) -> StageResult {
    StageResult::Implement(Candidate {
        inventory: BTreeMap::from([("Cargo.toml".to_string(), Digest::of(digest))]),
        ..candidate(commit)
    })
}

#[test]
fn challenge_table() {
    use Conclusion::*;
    let ordinary = |c| after_challenge(FindingKind::Ordinary, &answer(c));
    assert_eq!(ordinary(Confirmed), Disposition::Blocking { replan: false });
    assert_eq!(ordinary(Refuted), Disposition::Rejected);
    assert_eq!(ordinary(PreExisting), Disposition::PreExisting);
    assert_eq!(ordinary(Nonblocking), Disposition::Nonblocking);
    assert_eq!(ordinary(Uncertain), Disposition::Disputed);
    for conclusion in [Confirmed, Refuted, PreExisting, Nonblocking, Uncertain] {
        let unsupported = Answer {
            conclusion,
            evidence: vec![],
        };
        let result = after_challenge(FindingKind::Ordinary, &unsupported);
        assert_eq!(result, Disposition::Disputed, "{conclusion:?}");
    }
    // Lost validation is refuted or fixed, not excused.
    let validation = |c| after_challenge(FindingKind::Validation, &answer(c));
    assert_eq!(validation(Refuted), Disposition::Rejected);
    assert_eq!(validation(PreExisting), Disposition::Disputed);
    assert_eq!(validation(Nonblocking), Disposition::Disputed);
}

#[test]
fn arbitration_table() {
    use Choice::*;
    use Conclusion::*;
    let rule = |kind, conclusion, choice| {
        let ruling = Ruling {
            answer: answer(conclusion),
            choice,
            judgment: judgment(false),
        };
        after_arbitration(kind, &ruling)
    };
    let fix = Disposition::Blocking { replan: false };
    let replan = Disposition::Blocking { replan: true };
    let ordinary = FindingKind::Ordinary;
    // A confirmed defect blocks, whatever the arbiter would like to do.
    assert_eq!(rule(ordinary, Confirmed, Proceed), (fix, false));
    assert_eq!(rule(ordinary, Confirmed, Replan), (replan, false));
    assert_eq!(rule(ordinary, Refuted, Fix), (Disposition::Rejected, false));
    assert_eq!(
        rule(ordinary, Uncertain, Proceed),
        (Disposition::Allowed, true)
    );
    assert_eq!(rule(ordinary, Uncertain, Fix), (fix, true));
    assert_eq!(rule(ordinary, Uncertain, Replan), (replan, true));
    for conclusion in [PreExisting, Nonblocking, Uncertain] {
        assert_eq!(
            rule(FindingKind::Validation, conclusion, Proceed),
            (fix, true)
        );
    }
}

#[test]
fn supported_refutation_settles_without_arbitration() {
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    assert_eq!(sim.drive()[4..], [Review, Challenge, PreMerge, Merge]);
    let tracked = &sim.run.findings()[&FindingId(1)];
    assert_eq!(tracked.disposition, Disposition::Rejected);
    assert_eq!(tracked.basis, evidence());
}

#[test]
fn unsupported_dismissal_goes_to_arbitration() {
    let mut sim = Sim::new();
    let dismissal = Answer {
        conclusion: Conclusion::Refuted,
        evidence: vec![],
    };
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(
        Challenge,
        StageResult::Challenge(BTreeMap::from([(FindingId(1), dismissal)])),
    );
    sim.returns(
        Arbitrate,
        arbitrate(vec![(1, Conclusion::Refuted, Choice::Proceed)]),
    );
    assert_eq!(
        sim.drive()[4..],
        [Review, Challenge, Arbitrate, PreMerge, Merge]
    );
    assert!(sim.run.decisions().is_empty());
}

#[test]
fn confirmed_and_disputed_findings_share_one_arbitration_and_one_fix() {
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f"), finding("g")], vec![]));
    let answers = vec![(1, Conclusion::Confirmed), (2, Conclusion::Uncertain)];
    sim.returns(Challenge, challenge(answers));
    sim.returns(
        Arbitrate,
        arbitrate(vec![(2, Conclusion::Confirmed, Choice::Fix)]),
    );
    let expected = [
        Review, Challenge, Arbitrate, Implement, Test, Review, PreMerge, Merge,
    ];
    assert_eq!(sim.drive()[4..], expected);
    assert_eq!(sim.run.requests().len(), 1);
    assert_eq!(sim.disposition(1), Disposition::Fixed);
    assert_eq!(sim.disposition(2), Disposition::Fixed);
}

#[test]
fn provisional_decision_continues_but_the_merge_needs_a_person() {
    let mut sim = allowed();
    assert_eq!(sim.drive()[4..], [Review, Challenge, Arbitrate, PreMerge]);
    let decision = &sim.run.decisions()[0];
    assert_eq!(decision.subject, Subject::Finding(FindingId(1)));
    assert!(!decision.judgment.lasting_consequences);
    let reasons = BTreeSet::from([ApprovalReason::ProvisionallyAllowed(FindingId(1))]);
    assert_eq!(sim.wait(), &Wait::Approval(reasons));
}

#[test]
fn provisional_decision_does_not_pass_a_failed_check() {
    let mut sim = allowed();
    sim.returns(
        PreMerge,
        StageResult::PreMerge(checks("lint", CheckStatus::Failed)),
    );
    assert_eq!(
        sim.drive()[7..],
        [PreMerge, Implement, Test, Review, PreMerge]
    );
}

#[test]
fn arbiter_can_send_the_run_back_to_planning() {
    let mut sim = disputed();
    sim.returns(
        Arbitrate,
        arbitrate(vec![(1, Conclusion::Uncertain, Choice::Replan)]),
    );
    assert_eq!(sim.drive()[7..10], [Plan, CheckPlan, Implement]);
    assert_eq!(sim.run.counters().replans, 1);
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn lost_validation_must_be_fixed_although_the_check_passes() {
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("c", "broken"));
    sim.returns(Review, lost_validation(vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Nonblocking)]));
    sim.returns(
        Arbitrate,
        arbitrate(vec![(1, Conclusion::Nonblocking, Choice::Proceed)]),
    );
    assert_eq!(sim.drive()[7], Implement);
}

#[test]
fn disproved_loss_of_validation_still_needs_a_person() {
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("c", "changed"));
    sim.returns(Review, lost_validation(vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.drive();
    let reasons = BTreeSet::from([ApprovalReason::ValidationDisputed(FindingId(1))]);
    assert_eq!(sim.wait(), &Wait::Approval(reasons));
}

#[test]
fn incomplete_answers_are_retried_and_never_pass() {
    // The review ignores a changed test, the challenge a finding, and the arbitration a dispute.
    let mut sim = disputed();
    sim.returns(Implement, with_inventory("c", "changed"));
    sim.returns(Arbitrate, arbitrate(vec![]));
    for _ in 0..2 {
        sim.returns(Review, review(vec![finding("f")], vec![]));
    }
    sim.drive();
    let paused = |stage| match sim.run.status() {
        Status::Paused {
            stage: at,
            reason: PauseReason::RetriesExhausted(_),
        } => *at == stage,
        _ => false,
    };
    assert!(paused(Review), "{:?}", sim.run.status());
    assert_eq!(sim.run.validity(Review), Validity::Missing);

    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    for _ in 0..3 {
        sim.returns(Challenge, challenge(vec![]));
    }
    sim.drive();
    assert!(matches!(
        sim.run.status(),
        Status::Paused {
            stage: Challenge,
            ..
        }
    ));
}

#[test]
fn focused_review_cannot_drop_an_open_finding() {
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.returns(Review, review(vec![], vec![]));
    // Called fixed, but without evidence.
    let fixed = Recheck::Fixed { evidence: vec![] };
    sim.returns(Review, review(vec![], vec![(1, fixed)]));
    let work = {
        sim.until(Challenge);
        sim.step();
        sim.until(Review)
    };
    assert_eq!(work.since.as_deref(), Some("commit 1"));
    sim.trace.clear();
    assert_eq!(sim.drive(), [Review, Review, Review, PreMerge, Merge]);
}

#[test]
fn finding_cannot_be_fixed_without_a_new_commit() {
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.returns(Implement, StageResult::Implement(candidate("same")));
    sim.until(Challenge);
    sim.step();
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    sim.returns(Implement, StageResult::Implement(candidate("same")));
    for _ in 0..3 {
        let fixed = Recheck::Fixed {
            evidence: evidence(),
        };
        sim.returns(Review, review(vec![], vec![(1, fixed)]));
    }
    sim.drive();
    assert!(matches!(
        sim.run.status(),
        Status::Paused { stage: Review, .. }
    ));
}

#[test]
fn settled_decision_is_kept_only_if_a_later_review_confirms_it() {
    let next_review = |recheck: Recheck| {
        let mut sim = allowed();
        sim.drive();
        sim.decide(Action::Fix("rename it".into())).unwrap();
        sim.returns(Review, review(vec![], vec![(1, recheck)]));
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        sim
    };
    let mut sim = next_review(holds());
    assert_eq!(sim.drive(), [Implement, Test, Review, PreMerge]);
    assert_eq!(sim.disposition(1), Disposition::Allowed);
    assert_eq!(sim.run.decisions().len(), 1);

    let unconfirmed = Recheck::Holds { evidence: vec![] };
    let changed = Recheck::Reopened {
        evidence: evidence(),
    };
    for recheck in [unconfirmed, changed] {
        let mut sim = next_review(recheck);
        assert_eq!(
            sim.drive()[..5],
            [Implement, Test, Review, Challenge, Implement]
        );
        assert_eq!(sim.disposition(1), Disposition::Fixed);
        // The earlier decision stays in the history.
        assert_eq!(sim.run.decisions().len(), 1);
    }
}

#[test]
fn reopened_finding_is_challenged_again_even_for_the_same_candidate() {
    let mut sim = allowed();
    sim.drive();
    sim.decide(Action::Repeat(Review, "look closer".into()))
        .unwrap();
    let reopened = Recheck::Reopened {
        evidence: evidence(),
    };
    sim.returns(Review, review(vec![], vec![(1, reopened)]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    assert_eq!(sim.drive()[..3], [Review, Challenge, Implement]);
}

#[test]
fn raising_a_settled_finding_again_changes_nothing() {
    let mut sim = allowed();
    sim.drive();
    sim.decide(Action::Fix("rename it".into())).unwrap();
    sim.returns(Review, review(vec![finding("f")], vec![(1, holds())]));
    assert_eq!(sim.drive(), [Implement, Test, Review, PreMerge]);
    assert_eq!(sim.run.findings().len(), 1);
}

#[test]
fn unanswered_dispute_is_asked_again_after_a_repeated_review() {
    let mut sim = disputed();
    sim.until(Arbitrate);
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    sim.returns(Review, review(vec![], vec![(1, holds())]));
    sim.returns(
        Arbitrate,
        arbitrate(vec![(1, Conclusion::Refuted, Choice::Proceed)]),
    );
    sim.trace.clear();
    // The question is the same, so the challenge is still valid and only arbitration is open.
    assert_eq!(sim.drive(), [Review, Arbitrate, PreMerge, Merge]);
}

#[test]
fn arbitration_overtaken_by_a_request_decides_nothing() {
    let mut sim = disputed();
    let attempt = sim.start(Arbitrate).attempt;
    sim.decide(Action::Repeat(Challenge, "ask again".into()))
        .unwrap();
    let end = done(arbitrate(vec![(1, Conclusion::Uncertain, Choice::Proceed)]));
    sim.apply(Event::Finished { attempt, end }).unwrap();
    assert!(sim.run.decisions().is_empty());
    assert_eq!(sim.disposition(1), Disposition::Disputed);
}

#[test]
fn unchanged_assessment_carries_over_until_the_item_changes() {
    let mut sim = Sim::new();
    let sound = |rechecks: Vec<(u32, Recheck)>| {
        let Ok(StageResult::Review(mut r)) = Ok::<_, ()>(review(vec![], rechecks)) else {
            unreachable!()
        };
        r.assessments.insert("Cargo.toml".into(), Assessment::Sound);
        StageResult::Review(r)
    };
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Implement, with_inventory("two", "v1"));
    sim.returns(Implement, with_inventory("three", "v2"));
    sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Passed)));
    sim.returns(Review, sound(vec![]));
    for _ in 0..2 {
        sim.returns(
            PreMerge,
            StageResult::PreMerge(checks("lint", CheckStatus::Failed)),
        );
    }
    // The second review needs no assessment; the third is incomplete until it has one.
    sim.returns(Review, review(vec![], vec![]));
    sim.returns(Review, review(vec![], vec![]));
    sim.returns(Review, sound(vec![]));
    let trace = sim.drive();
    assert_eq!(trace.iter().filter(|s| **s == Review).count(), 4);
    assert_eq!(sim.run.status(), &Status::Completed);
}

#[test]
fn minor_finding_is_recorded_but_not_challenged() {
    let mut sim = Sim::new();
    let minor = Finding {
        severity: Severity::Low,
        ..finding("typo")
    };
    sim.returns(Review, review(vec![minor], vec![]));
    assert_eq!(sim.drive()[4..], [Review, PreMerge, Merge]);
    assert_eq!(sim.disposition(1), Disposition::Minor);
}

/// A loss in the same place, for this reason.
fn lost(reason: &str, recheck: Recheck) -> StageResult {
    let StageResult::Review(mut review) = lost_validation(vec![(1, recheck)]) else {
        unreachable!()
    };
    let lost = Assessment::ValidationLost(reason.into());
    review.assessments.insert("Cargo.toml".into(), lost);
    StageResult::Review(review)
}

/// A run in which a fix of finding 1 is about to be reviewed.
fn after_a_fix() -> Sim {
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Review, lost_validation(vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    for commit in ["two", "three"] {
        sim.returns(Implement, with_inventory(commit, "v1"));
    }
    sim.until(Review);
    sim.step();
    sim.until(Review);
    sim
}

#[test]
fn another_loss_in_the_same_item_is_the_same_finding() {
    let mut sim = after_a_fix();
    let fixed = || Recheck::Fixed {
        evidence: evidence(),
    };
    sim.returns(Review, lost("now it only runs one test", fixed()));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.step();
    let tracked = &sim.run.findings()[&FindingId(1)];
    assert_eq!(tracked.disposition, Disposition::Open);
    assert_eq!((tracked.restated.len(), tracked.reopened.len()), (1, 1));
    assert_eq!(sim.run.findings().len(), 1);
    // It is challenged again, although it was confirmed before.
    sim.trace.clear();
    assert_eq!(sim.drive(), [Challenge, PreMerge]);

    // The same loss, although it was settled and still is, is not asked about again.
    sim.decide(Action::Fix("rename it".into())).unwrap();
    sim.returns(Review, lost("now it only runs one test", holds()));
    assert_eq!(sim.drive(), [Implement, Test, Review, PreMerge]);
    assert_eq!(sim.disposition(1), Disposition::Rejected);

    // What was settled says nothing about yet another loss.
    sim.decide(Action::Fix("again".into())).unwrap();
    sim.returns(Review, lost("now it runs none", holds()));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    assert_eq!(sim.drive(), [Implement, Test, Review, Challenge, PreMerge]);

    // Nor is a loss fixed that is still reported.
    let mut sim = after_a_fix();
    sim.returns(Review, lost("suite no longer runs", fixed()));
    sim.step();
    assert_eq!(sim.disposition(1), Disposition::Open);
}

#[test]
fn other_words_can_make_a_finding_more_severe_but_never_less() {
    let with = |severity| Finding {
        severity,
        ..finding(&format!("{severity:?}"))
    };
    let continues = |severity| {
        let raised = (with(severity), Relation::Continues(FindingId(1)));
        review_of(vec![raised], vec![])
    };
    // Too harmless to be challenged at first.
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![with(Severity::Low)], vec![]));
    sim.returns(Review, continues(Severity::High));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Uncertain)]));
    sim.until(PreMerge);
    assert_eq!(sim.disposition(1), Disposition::Minor);
    sim.decide(Action::Repeat(Review, "look closer".into()))
        .unwrap();
    sim.until(Arbitrate);
    assert_eq!(sim.disposition(1), Disposition::Disputed);
    // Calling it harmless does not end the dispute.
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    sim.returns(Review, continues(Severity::Medium));
    sim.until(Arbitrate);
    let tracked = &sim.run.findings()[&FindingId(1)];
    assert_eq!(tracked.severity(), Severity::High);
    assert_eq!(tracked.finding, with(Severity::Low));
    assert_eq!(sim.run.findings().len(), 1);
}

#[test]
fn same_words_about_another_place_are_another_finding() {
    let at = |path: &str| Finding {
        evidence: vec![Reference::File {
            path: path.into(),
            lines: None,
        }],
        ..finding("may panic")
    };
    let mut sim = Sim::new();
    sim.returns(
        Review,
        review(vec![at("a.rs"), at("b.rs"), at("a.rs")], vec![]),
    );
    sim.until(Challenge);
    assert_eq!(sim.run.findings().len(), 2);
}

#[test]
fn explanation_alone_supports_nothing() {
    let text = Reference::Text("I am sure".into());
    let missing = Reference::Unresolved {
        claimed: Box::new(Reference::Attempt(9)),
        reason: "no such attempt".into(),
    };
    assert!(!supported(&[]));
    assert!(!supported(&[text.clone(), missing.clone()]));
    assert!(supported(&[text, missing, Reference::Attempt(1)]));
}

#[test]
fn answer_about_an_unknown_finding_is_no_answer() {
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![], vec![(7, holds())]));
    assert_eq!(sim.drive()[4..], [Review, Review, PreMerge, Merge]);
    let failure = &sim.run.failures()[&5];
    assert!(failure.contains("does not exist"), "{failure}");
}
