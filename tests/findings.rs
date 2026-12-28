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
        value: None,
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
        value: None,
    };
    sim.returns(Review, review(vec![], vec![(1, reopened)]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    assert_eq!(sim.drive()[..3], [Review, Challenge, Implement]);
}

#[test]
fn settled_finding_is_either_raised_again_or_confirmed() {
    let mut sim = allowed();
    sim.drive();
    sim.decide(Action::Fix("rename it".into())).unwrap();
    sim.returns(Review, review(vec![finding("f")], vec![(1, holds())]));
    sim.returns(Review, review(vec![], vec![(1, holds())]));
    assert_eq!(sim.drive(), [Implement, Test, Review, Review, PreMerge]);
    assert_eq!(sim.run.findings().len(), 1);
    assert_eq!(sim.disposition(1), Disposition::Allowed);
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
    sim.apply(finished(attempt, end)).unwrap();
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

    // The same loss cannot be refuted and reported at once. As long as it is refuted, nobody is asked again.
    sim.decide(Action::Fix("rename it".into())).unwrap();
    sim.returns(Review, lost("now it only runs one test", holds()));
    sim.returns(Review, review(vec![], vec![(1, holds())]));
    assert_eq!(sim.drive(), [Implement, Test, Review, Review, PreMerge]);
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
    let blocking = Disposition::Blocking { replan: false };
    assert_eq!(sim.disposition(1), blocking);
    let (_, failure) = sim.run.failures().last_key_value().unwrap();
    assert!(failure.contains("raised again"), "{failure}");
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

/// Says that these checks, in their latest attempts, replace what the changed item validated.
fn replaced_by(sim: &Sim, checks: &[&str], rechecks: Vec<(u32, Recheck)>) -> StageResult {
    let attempt = |name: &str| {
        let has = |e: &&Evidence| match &e.result {
            StageResult::Test(results) | StageResult::PreMerge(results) => {
                results.contains_key(name)
            }
            _ => false,
        };
        sim.run.evidence().iter().rev().find(has).unwrap().attempt
    };
    let references = checks.iter().map(|name| Reference::Check {
        name: name.to_string(),
        attempt: attempt(name),
    });
    let StageResult::Review(mut review) = review(vec![], rechecks) else {
        unreachable!()
    };
    let equivalent = Assessment::Equivalent(references.collect());
    review.assessments.insert("Cargo.toml".into(), equivalent);
    StageResult::Review(review)
}

/// Adds advisory checks: two after the implementation, one before the merge, and one at both times.
fn advised() -> Sim {
    advised_as(false)
}

fn advised_as(focused: bool) -> Sim {
    let mut process = process("base");
    for (name, triggers) in [
        ("first", vec![Trigger::PostImplementation]),
        ("second", vec![Trigger::PostImplementation]),
        ("late", vec![Trigger::PreMerge]),
        ("both", vec![Trigger::PostImplementation, Trigger::PreMerge]),
    ] {
        let check = Check {
            definition: Digest::of(name),
            run_on: triggers.into_iter().collect(),
            required: false,
        };
        process.checks.insert(name.into(), check);
    }
    match focused {
        true => Sim::focused_with(process),
        false => Sim::with(process),
    }
}

/// What checks said instead of passing. `None` stands for nothing at all.
type Changes<'a> = Vec<(&'a str, Option<CheckStatus>)>;

/// All these checks passed, except for what is said about some of them.
fn results(
    names: &[&str],
    except: &[(&str, Option<CheckStatus>)],
) -> BTreeMap<String, CheckStatus> {
    let passed = names.iter().map(|n| (n.to_string(), CheckStatus::Passed));
    let mut results: BTreeMap<_, _> = passed.collect();
    for (name, status) in except {
        match status {
            Some(status) => results.insert(name.to_string(), status.clone()),
            None => results.remove(*name),
        };
    }
    results
}

const EARLY: [&str; 4] = ["unit", "first", "second", "both"];
const LATE: [&str; 3] = ["lint", "late", "both"];

#[test]
fn replaced_test_is_assessed_again_once_no_replacement_passes() {
    use CheckStatus::*;
    let none = || Some(NoResult("no device".into()));
    let cases: Vec<(&[&str], Changes, bool)> = vec![
        (&["first"], vec![], true),
        (&["first"], vec![("second", Some(Failed))], true),
        (&["first"], vec![("first", Some(Failed))], false),
        (&["first"], vec![("first", none())], false),
        (&["first"], vec![("first", None)], false),
        (&["unit"], vec![("first", Some(Failed))], true),
        (&["first", "second"], vec![("first", Some(Failed))], true),
        (&["first", "second"], vec![("second", None)], true),
        (
            &["first", "second"],
            vec![("first", Some(Failed)), ("second", none())],
            false,
        ),
    ];
    for (named, changed, carries_over) in cases {
        let mut sim = advised();
        for commit in ["one", "two", "three"] {
            sim.returns(Implement, with_inventory(commit, "v1"));
        }
        sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
        sim.returns(Test, StageResult::Test(results(&EARLY, &changed)));
        sim.returns(Test, StageResult::Test(results(&EARLY, &changed)));
        sim.returns(PreMerge, StageResult::PreMerge(checks("lint", Failed)));
        sim.until(Review);
        let StageResult::Review(mut first) = replaced_by(&sim, named, vec![]) else {
            unreachable!()
        };
        first.findings.push(Raised {
            finding: finding("something else"),
            follow_up: follow_up(),
            value: None,
            relation: None,
        });
        sim.returns(Review, StageResult::Review(first));
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        sim.step();
        // The next candidate leaves the item alone, and so does its review, which stays a focused one.
        let work = sim.until(Review);
        assert_eq!(work.since.as_deref(), Some("one"));
        let fixed = || {
            vec![(
                1,
                Recheck::Fixed {
                    evidence: evidence(),
                },
            )]
        };
        sim.returns(Review, review(vec![], fixed()));
        sim.step();
        let failure = sim.run.failures().get(&work.attempt).cloned();
        assert_eq!(failure.is_none(), carries_over, "{named:?} {changed:?}");
        if carries_over {
            continue;
        }
        assert!(failure.unwrap().contains("was not assessed"));
        // Naming the same check again does not help. Another one that passed does, also for the candidate after that.
        for (named, usable) in [(named, false), (&["unit"], true)] {
            let work = sim.until(Review);
            let answer = replaced_by_any(&sim, named, fixed());
            sim.returns(Review, answer);
            sim.step();
            let failed = sim.run.failures().contains_key(&work.attempt);
            assert_eq!(failed, !usable, "{named:?} {changed:?}");
        }
        sim.trace.clear();
        assert_eq!(
            sim.drive(),
            [PreMerge, Implement, Test, Review, PreMerge, Merge]
        );
        assert_eq!(sim.run.status(), &Status::Completed);
    }
}

/// Like `replaced_by`, for checks that may not have been reported.
fn replaced_by_any(sim: &Sim, checks: &[&str], rechecks: Vec<(u32, Recheck)>) -> StageResult {
    let attempt = sim.run.evidence().iter().rev().find(|e| e.stage == Test);
    let attempt = attempt.unwrap().attempt;
    let StageResult::Review(mut review) = replaced_by(sim, &["unit"], rechecks) else {
        unreachable!()
    };
    let named = checks.iter().map(|name| Reference::Check {
        name: name.to_string(),
        attempt,
    });
    let equivalent = Assessment::Equivalent(named.collect());
    review.assessments.insert("Cargo.toml".into(), equivalent);
    StageResult::Review(review)
}

/// A run that waits for approval, and whose review names this check as a replacement.
fn waiting_with_replacement(named: &str) -> Sim {
    let mut sim = advised();
    let StageResult::Implement(mut candidate) = with_inventory("one", "v1") else {
        unreachable!()
    };
    candidate.path_reasons.insert(PathReason::Unclassified);
    sim.returns(Implement, StageResult::Implement(candidate));
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
    sim.until(Review);
    let sound = replaced_by(&sim, &["unit"], vec![]);
    sim.returns(Review, sound);
    sim.drive();
    // Only now can a check be named that runs last.
    sim.decide(Action::Repeat(Review, "look again".into()))
        .unwrap();
    let named = replaced_by(&sim, &[named], vec![]);
    sim.returns(Review, named);
    assert_eq!(sim.drive(), [Review]);
    assert!(matches!(sim.wait(), Wait::Approval(_)));
    sim
}

#[test]
fn repeated_check_that_no_longer_passes_reopens_the_assessment_it_supported() {
    use CheckStatus::*;
    for (named, stage) in [
        ("first", Test),
        ("late", PreMerge),
        ("both", Test),
        ("both", PreMerge),
    ] {
        let names: &[&str] = if stage == Test { &EARLY } else { &LATE };
        let repeated = |except: &[(&str, Option<CheckStatus>)]| match stage {
            Test => StageResult::Test(results(names, except)),
            _ => StageResult::PreMerge(results(names, except)),
        };
        // As long as it passes, nobody has to look again.
        let mut sim = waiting_with_replacement(named);
        sim.returns(stage, repeated(&[]));
        sim.decide(Action::Repeat(stage, "flaky?".into())).unwrap();
        assert_eq!(sim.drive(), [stage], "{named}");

        for status in [Some(Failed), Some(NoResult("no device".into())), None] {
            let mut sim = waiting_with_replacement(named);
            let seen = sim.run.decision_point();
            sim.returns(stage, repeated(&[(named, status)]));
            sim.decide(Action::Repeat(stage, "flaky?".into())).unwrap();
            // The candidate is the same, so the review is only about that item.
            let work = sim.until(Review);
            assert_eq!(work.since.as_deref(), Some("one"), "{named} {stage:?}");
            let request = sim.run.requests().last().unwrap();
            assert_eq!(request.stage, Review);
            let source = &sim.run.evidence()[request.evidence.unwrap()];
            assert_eq!(source.stage, stage);
            sim.returns(Review, review(vec![], vec![]));
            // That it passed in another stage does not count either.
            let other = replaced_by_any(&sim, &[named], vec![]);
            sim.returns(Review, other);
            let answer = replaced_by(&sim, &["unit"], vec![]);
            sim.returns(Review, answer);
            sim.trace.clear();
            assert_eq!(sim.drive(), [Review; 3], "{named} {stage:?}");
            assert_eq!(sim.run.failures().len(), 2);
            let approve = Event::Decided {
                at: seen,
                action: Action::Approve,
            };
            assert_eq!(sim.apply(approve), Err(Refused::Stale));
        }
    }
}

#[test]
fn replacement_has_to_pass_on_every_later_candidate() {
    use CheckStatus::*;
    // It passes on the second candidate, where nobody mentions it, and fails on the third.
    let mut sim = advised();
    for (commit, status) in [("one", Passed), ("two", Passed), ("three", Failed)] {
        sim.returns(Implement, with_inventory(commit, "v1"));
        let tested = results(&EARLY, &[("first", Some(status))]);
        sim.returns(Test, StageResult::Test(tested));
    }
    for _ in 0..2 {
        sim.returns(PreMerge, StageResult::PreMerge(checks("lint", Failed)));
    }
    sim.until(Review);
    let named = replaced_by(&sim, &["first"], vec![]);
    sim.returns(Review, named);
    sim.step();
    sim.until(Review);
    sim.step();
    assert!(sim.run.failures().is_empty());
    sim.until(Review);
    sim.step();
    assert_eq!(sim.run.failures().len(), 1);

    // A check that only runs before the merge has not passed on a new candidate when that is reviewed.
    let mut sim = waiting_with_replacement("late");
    sim.returns(Implement, with_inventory("two", "v1"));
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.decide(Action::Fix("rename it".into())).unwrap();
    sim.until(Review);
    sim.step();
    assert_eq!(sim.run.failures().len(), 1);
}

/// Continues on a new base, with this candidate.
fn refresh(sim: &mut Sim, candidate: StageResult) {
    let StageResult::Implement(candidate) = candidate else {
        unreachable!()
    };
    sim.until_refresh();
    let process = Process {
        base: format!("new {}", sim.run.process().base),
        ..sim.run.process().clone()
    };
    sim.apply(Event::Refreshed {
        evidence: sim.run.evidence_id(),
        process: Box::new(process),
        outcome: Refresh::Merged(candidate),
    })
    .unwrap();
}

#[test]
fn replacement_has_to_pass_on_the_refreshed_candidate() {
    use CheckStatus::*;
    let mut sim = advised();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.until(Review);
    let named = replaced_by(&sim, &["first"], vec![]);
    sim.returns(Review, named.clone());
    sim.step();
    refresh(&mut sim, with_inventory("two", "v1"));
    let tested = results(&EARLY, &[("first", Some(Failed))]);
    sim.returns(Test, StageResult::Test(tested));
    sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
    sim.until(Review);
    // It passed before the base moved. Now it fails, and saying nothing about it does not help.
    let now = replaced_by(&sim, &["first"], vec![]);
    let answer = replaced_by(&sim, &["unit"], vec![]);
    sim.returns(Review, named)
        .returns(Review, now)
        .returns(Review, answer);
    sim.trace.clear();
    assert_eq!(sim.drive(), [Review, Review, Review, PreMerge, Merge]);
    assert_eq!(sim.run.failures().len(), 2);
}

#[test]
fn changed_test_that_disappears_with_the_base_is_assessed_once_more() {
    for merged in [true, false] {
        let mut sim = Sim::new();
        sim.returns(Implement, with_inventory("one", "v1"));
        sim.until(Review);
        let sound = || {
            let StageResult::Review(mut review) = review(vec![], vec![]) else {
                unreachable!()
            };
            let item = "Cargo.toml".to_string();
            review.assessments.insert(item, Assessment::Sound);
            review
        };
        sim.returns(Review, StageResult::Review(sound()));
        sim.step();
        refresh(&mut sim, candidate_result("two"));
        // Neither a review that says nothing about it nor a fix in between hides it.
        if !merged {
            sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)));
            sim.returns(Implement, candidate_result("three"));
        }
        sim.returns(Review, review(vec![], vec![]));
        let mut lost = sound();
        let loss = Assessment::ValidationLost("nothing covers it now".into());
        lost.assessments.insert("Cargo.toml".into(), loss);
        sim.returns(Review, StageResult::Review(lost));
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        sim.until(Challenge);
        assert_eq!(sim.run.failures().len(), 1);
        assert_eq!(
            sim.run.findings()[&FindingId(1)].item.as_deref(),
            Some("Cargo.toml")
        );
        sim.step();
        assert_eq!(sim.until(Implement).stage, Implement);
    }

    // On the same base, taking such a change back loses nothing.
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("one", "v1"));
    let StageResult::Review(mut sound) = review(vec![], vec![]) else {
        unreachable!()
    };
    sound.assessments = [("Cargo.toml".to_string(), Assessment::Sound)].into();
    sim.returns(Review, StageResult::Review(sound));
    sim.returns(
        PreMerge,
        StageResult::PreMerge(checks("lint", CheckStatus::Failed)),
    );
    sim.returns(Implement, candidate_result("two"));
    sim.drive();
    assert!(sim.run.failures().is_empty());
    assert_eq!(sim.run.status(), &Status::Completed);
}

fn candidate_result(commit: &str) -> StageResult {
    StageResult::Implement(candidate(commit))
}

#[test]
fn loss_that_a_replacement_fixed_depends_on_that_replacement() {
    let mut sim = after_a_fix();
    let fixed = || {
        vec![(
            1,
            Recheck::Fixed {
                evidence: evidence(),
            },
        )]
    };
    // The changed test is still changed, so what makes that harmless now has to be said.
    let work = sim.until(Review);
    sim.returns(Review, review(vec![], fixed()));
    sim.step();
    let failure = &sim.run.failures()[&work.attempt];
    assert!(failure.contains("assessed again"), "{failure}");
    let answer = replaced_by(&sim, &["unit"], fixed());
    sim.returns(Review, answer);
    sim.step();
    assert_eq!(sim.disposition(1), Disposition::Fixed);
}

/// A run with one finding in this state, right before the review of another candidate.
fn standing(disposition: Disposition) -> Sim {
    use Conclusion::*;
    let mut sim = Sim::new();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    let conclusion = match disposition {
        Disposition::Rejected => Refuted,
        Disposition::PreExisting => PreExisting,
        Disposition::Nonblocking => Nonblocking,
        Disposition::Allowed => Uncertain,
        _ => Confirmed,
    };
    sim.returns(Challenge, challenge(vec![(1, conclusion)]));
    let proceed = arbitrate(vec![(1, Uncertain, Choice::Proceed)]);
    sim.returns(Arbitrate, proceed);
    if !matches!(disposition, Disposition::Blocking { .. }) {
        for _ in 0..2 {
            let failed = StageResult::PreMerge(checks("lint", CheckStatus::Failed));
            sim.returns(PreMerge, failed);
        }
    }
    sim.until(Review);
    sim.step();
    sim.until(Review);
    if disposition == Disposition::Fixed {
        sim.step();
        sim.until(Review);
    }
    assert_eq!(sim.disposition(1), disposition);
    sim
}

#[test]
fn review_cannot_raise_a_finding_and_leave_it_closed() {
    let recheck = |name: &str| {
        let evidence = evidence();
        match name {
            "fixed" => vec![(1, Recheck::Fixed { evidence })],
            "holds" => vec![(1, Recheck::Holds { evidence })],
            "reopened" => vec![(
                1,
                Recheck::Reopened {
                    evidence,
                    value: None,
                },
            )],
            _ => vec![],
        }
    };
    let worse = Finding {
        kind: FindingKind::Validation,
        severity: Severity::Critical,
        ..finding("much worse")
    };
    let raised = [
        (finding("other words"), Relation::Continues(FindingId(1))),
        (worse, Relation::Continues(FindingId(1))),
        // The same content is the same finding, whatever the review calls it.
        (finding("f"), Relation::New),
    ];
    use Disposition::*;
    let blocking = Blocking { replan: false };
    for before in [Fixed, Rejected, PreExisting, Nonblocking, Allowed, blocking] {
        for raised in &raised {
            for answer in ["none", "fixed", "holds", "reopened"] {
                let case = format!("{before:?}, {answer}, {raised:?}");
                let mut sim = standing(before);
                let work = sim.until(Review);
                let old = sim.run.findings().clone();
                sim.returns(Review, review_of(vec![raised.clone()], recheck(answer)));
                sim.step();
                let failure = sim.run.failures().get(&work.attempt);
                let tracked = &sim.run.findings()[&FindingId(1)];
                let contradiction = answer == "fixed" || (answer == "holds" && before != blocking);
                assert_eq!(failure.is_some(), contradiction, "{case}");
                if contradiction {
                    assert!(failure.unwrap().contains("raised again"), "{case}");
                    assert_eq!(sim.run.findings(), &old, "{case}");
                } else if before == blocking {
                    // It is still there, and still has to be fixed.
                    assert_eq!(tracked.disposition, blocking, "{case}");
                } else {
                    assert_eq!(tracked.disposition, Open, "{case}");
                    assert_eq!(tracked.reopened.len(), 1, "{case}");
                    assert!(matches!(sim.run.next(), Next::Run(w) if w.stage == Challenge));
                }
            }
        }
        // Answered without being raised, a closed finding stays closed if the reasons hold, and is reopened if not.
        if before != blocking {
            for (answer, after) in [("holds", before), ("reopened", Open)] {
                let mut sim = standing(before);
                sim.returns(Review, review(vec![], recheck(answer)));
                sim.step();
                assert_eq!(sim.disposition(1), after, "{before:?}, {answer}");
            }
        }
    }
}

/// Continues on a new base with this blocking severity.
fn refresh_with(sim: &mut Sim, blocking_severity: Severity, outcome: Refresh) {
    if !matches!(sim.run.next(), Next::Refresh { .. }) {
        sim.until_refresh();
    }
    let base = format!(
        "base with {blocking_severity:?}, {}",
        sim.run.evidence().len()
    );
    let process = Process {
        base,
        blocking_severity,
        ..sim.run.process().clone()
    };
    sim.apply(Event::Refreshed {
        evidence: sim.run.evidence_id(),
        process: Box::new(process),
        outcome,
    })
    .unwrap();
}

fn medium() -> Finding {
    Finding {
        severity: Severity::Medium,
        ..finding("f")
    }
}

fn fixed() -> Vec<(u32, Recheck)> {
    let evidence = evidence();
    vec![(1, Recheck::Fixed { evidence })]
}

#[test]
fn minor_finding_is_weighed_again_when_the_target_becomes_stricter() {
    for (blocking, conflict) in [
        (Severity::Medium, false),
        (Severity::Low, false),
        (Severity::Medium, true),
        (Severity::High, false),
        (Severity::High, true),
    ] {
        let mut sim = Sim::new();
        sim.returns(Review, review(vec![medium()], vec![]));
        sim.until(PreMerge);
        assert_eq!(sim.disposition(1), Disposition::Minor);
        let before = sim.run.findings()[&FindingId(1)].clone();
        let outcome = match conflict {
            true => Refresh::Conflicts(["file".into()].into()),
            false => Refresh::Merged(candidate("two")),
        };
        refresh_with(&mut sim, blocking, outcome);
        let work = sim.until(Review);
        sim.returns(Review, review(vec![], vec![]));
        sim.step();
        let tracked = sim.run.findings()[&FindingId(1)].clone();
        assert_eq!(
            (&tracked.finding, &tracked.raised_in, &tracked.seen_in),
            (&before.finding, &before.raised_in, &before.seen_in)
        );
        if blocking == Severity::High {
            assert!(sim.run.failures().is_empty(), "nothing has changed");
            assert_eq!(tracked, before);
            sim.drive();
            assert_eq!(sim.run.status(), &Status::Completed);
            continue;
        }
        // Saying nothing about it is no longer possible, and it says why.
        let failure = &sim.run.failures()[&work.attempt];
        assert!(failure.contains("was not answered"), "{failure}");
        assert_eq!(tracked.disposition, Disposition::Open);
        assert_eq!(tracked.reopened.len(), 1);
        assert_eq!(tracked.reopened[0].disposition, Disposition::Minor);
        // It is treated like any other finding that serious.
        sim.returns(Review, review(vec![], vec![(1, holds())]));
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        sim.until(Implement);
        assert_eq!(sim.disposition(1), Disposition::Blocking { replan: false });
        sim.drive();
        assert_eq!(sim.disposition(1), Disposition::Fixed);
        assert_eq!(sim.run.status(), &Status::Completed);
    }
}

#[test]
fn more_permissive_target_releases_no_finding_that_counted() {
    // It was confirmed and fixed, or settled, when it was above the threshold.
    for conclusion in [Conclusion::Confirmed, Conclusion::Nonblocking] {
        let mut process = process("base");
        process.limits.refreshes = 3;
        let mut sim = Sim::with(process);
        sim.returns(Review, review(vec![medium()], vec![]));
        sim.until(PreMerge);
        refresh_with(
            &mut sim,
            Severity::Medium,
            Refresh::Merged(candidate("two")),
        );
        sim.returns(Review, review(vec![], vec![(1, holds())]));
        sim.returns(Challenge, challenge(vec![(1, conclusion)]));
        sim.until_refresh();
        assert!(sim.disposition(1) != Disposition::Minor);
        refresh_with(
            &mut sim,
            Severity::High,
            Refresh::Merged(candidate("three")),
        );
        let standing = sim.disposition(1);
        assert!(standing == Disposition::Fixed || standing.settled());
        // It is back, so somebody has to look at it, although a new one like this would be minor now.
        let reopened = vec![(
            1,
            Recheck::Reopened {
                evidence: evidence(),
                value: None,
            },
        )];
        sim.returns(
            Review,
            review_of(vec![(finding_like("g"), Relation::New)], reopened),
        );
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        sim.until(Challenge);
        assert_eq!(sim.disposition(1), Disposition::Open);
        assert_eq!(sim.disposition(2), Disposition::Minor);
        sim.until(Implement);
        sim.returns(Review, review(vec![], fixed()));
        sim.until_refresh();
        assert_eq!(sim.disposition(1), Disposition::Fixed);
        // Then the target is stricter than ever. Only the one that was minor all the time has to be answered.
        refresh_with(&mut sim, Severity::Low, Refresh::Merged(candidate("six")));
        assert_eq!(sim.disposition(1), Disposition::Fixed);
        assert_eq!(sim.disposition(2), Disposition::Open);
    }
}

fn finding_like(summary: &str) -> Finding {
    Finding {
        summary: summary.into(),
        ..medium()
    }
}

/// A run whose changed test has disappeared with a new base, after a review that says that these checks replace it.
fn replaced_and_gone(named: &[&str]) -> Sim {
    let mut sim = advised();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.until(Review);
    let StageResult::Review(mut sound) = review(vec![], vec![]) else {
        unreachable!()
    };
    let item = "Cargo.toml".to_string();
    sound.assessments.insert(item, Assessment::Sound);
    sim.returns(Review, StageResult::Review(sound));
    sim.step();
    refresh(&mut sim, needing_approval("two"));
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
    sim.until(Review);
    let replaced = replaced_by(&sim, named, vec![]);
    sim.returns(Review, replaced);
    sim.drive();
    assert!(sim.run.failures().is_empty());
    assert!(matches!(sim.wait(), Wait::Approval(_)));
    sim
}

fn needing_approval(commit: &str) -> StageResult {
    let mut candidate = candidate(commit);
    candidate.path_reasons.insert(PathReason::Unclassified);
    StageResult::Implement(candidate)
}

#[test]
fn replacement_of_a_test_that_disappeared_has_to_pass_on_the_same_candidate() {
    use CheckStatus::*;
    let none = || Some(NoResult("no device".into()));
    let cases: Vec<(&[&str], Changes, bool)> = vec![
        (&["first"], vec![], true),
        (&["first"], vec![("second", Some(Failed))], true),
        (&["first"], vec![("first", Some(Failed))], false),
        (&["first"], vec![("first", none())], false),
        (&["first"], vec![("first", None)], false),
        (&["first", "second"], vec![("first", Some(Failed))], true),
        (
            &["first", "second"],
            vec![("first", Some(Failed)), ("second", none())],
            false,
        ),
    ];
    for (named, changed, holds) in cases {
        let mut sim = replaced_and_gone(named);
        let seen = sim.run.decision_point();
        let again = StageResult::Test(results(&EARLY, &changed));
        sim.returns(Test, again);
        sim.decide(Action::Repeat(Test, "flaky?".into())).unwrap();
        if holds {
            assert_eq!(sim.drive(), [Test], "{named:?} {changed:?}");
            continue;
        }
        // The review is only about that item, and has to say something else about it.
        let work = sim.until(Review);
        assert_eq!(work.since.as_deref(), Some("two"));
        let request = sim.run.requests().last().unwrap();
        assert_eq!(
            request.cause,
            Cause::EvidenceLost {
                items: vec!["Cargo.toml".into()],
                findings: vec![],
            }
        );
        let same = replaced_by_any(&sim, named, vec![]);
        let other = replaced_by(&sim, &["unit"], vec![]);
        sim.returns(Review, review(vec![], vec![]))
            .returns(Review, same)
            .returns(Review, other);
        sim.trace.clear();
        assert_eq!(sim.drive(), [Review; 3], "{named:?} {changed:?}");
        assert_eq!(sim.run.failures().len(), 2);
        let approve = Event::Decided {
            at: seen,
            action: Action::Approve,
        };
        assert_eq!(sim.apply(approve), Err(Refused::Stale));
    }
}

#[test]
fn replacement_of_a_test_that_disappeared_has_to_pass_on_later_candidates() {
    use CheckStatus::*;
    let fix = |sim: &mut Sim, result: StageResult, status: CheckStatus| {
        sim.returns(Implement, result);
        let tested = results(&EARLY, &[("first", Some(status))]);
        sim.returns(Test, StageResult::Test(tested));
        sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
        sim.decide(Action::Fix("rename it".into())).unwrap();
        sim.until(Review);
    };
    let failures = |sim: &Sim| sim.run.failures().len();

    // It passes on the next candidate, where nobody mentions it, and fails on the one after that.
    let mut sim = replaced_and_gone(&["first"]);
    fix(&mut sim, needing_approval("three"), Passed);
    sim.drive();
    assert_eq!(failures(&sim), 0);
    fix(&mut sim, needing_approval("four"), Failed);
    sim.step();
    assert_eq!(failures(&sim), 1);
    // Whoever says that nothing is missing any more ends it.
    let StageResult::Review(mut unnecessary) = review(vec![], vec![]) else {
        unreachable!()
    };
    let item = "Cargo.toml".to_string();
    unnecessary.assessments.insert(item, Assessment::Sound);
    sim.returns(Review, StageResult::Review(unnecessary));
    sim.drive();
    fix(&mut sim, needing_approval("five"), Failed);
    sim.drive();
    assert_eq!(failures(&sim), 1);

    // So does the test itself, once it is back, whatever becomes of the check.
    let mut sim = replaced_and_gone(&["first"]);
    let StageResult::Implement(mut back) = with_inventory("three", "v1") else {
        unreachable!()
    };
    back.path_reasons.insert(PathReason::Unclassified);
    fix(&mut sim, StageResult::Implement(back.clone()), Failed);
    let StageResult::Review(mut sound) = review(vec![], vec![]) else {
        unreachable!()
    };
    let item = "Cargo.toml".to_string();
    sound.assessments.insert(item, Assessment::Sound);
    sim.returns(Review, StageResult::Review(sound));
    sim.drive();
    assert_eq!(failures(&sim), 0);
    back.commit = "four".into();
    fix(&mut sim, StageResult::Implement(back), Failed);
    sim.drive();
    assert_eq!(failures(&sim), 0);

    // A plan or a base that is new needs a full review, and that includes what is not there any more.
    let mut sim = replaced_and_gone(&["first"]);
    sim.decide(Action::Approve).unwrap();
    sim.returns(Merge, StageResult::Merge(MergeResult::TargetMoved));
    refresh(&mut sim, needing_approval("three"));
    // The merge found it, so nobody else has read it.
    sim.moves.clear();
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
    sim.until(Review);
    sim.step();
    assert_eq!(failures(&sim), 1, "forgotten with the next base");
    let named = replaced_by(&sim, &["first"], vec![]);
    sim.returns(Review, named);
    sim.drive();
    let again = results(&EARLY, &[("first", Some(Failed))]);
    sim.returns(Test, StageResult::Test(again));
    sim.decide(Action::Repeat(Test, "flaky?".into())).unwrap();
    assert_eq!(sim.until(Review).since.as_deref(), Some("three"));
}

/// What a loss was replaced by has to be said for a test that has disappeared too, because it can cease to be true.
#[test]
fn loss_of_a_test_that_disappeared_is_not_fixed_without_saying_how() {
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.until(Review);
    let answer = replaced_by(&sim, &["unit"], vec![]);
    sim.returns(Review, answer);
    sim.step();
    refresh(&mut sim, candidate_result("two"));
    sim.returns(Review, lost_validation(vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.returns(Review, review(vec![], fixed()));
    sim.until(Implement);
    sim.step();
    let work = sim.until(Review);
    sim.step();
    let failure = &sim.run.failures()[&work.attempt];
    assert!(failure.contains("not assessed again"), "{failure}");
    let answer = replaced_by(&sim, &["unit"], fixed());
    sim.returns(Review, answer);
    sim.step();
    assert_eq!(sim.disposition(1), Disposition::Fixed);
}

/// Whoever takes a change back on the same base brings back what was there before.
#[test]
fn change_that_is_taken_back_depends_on_nothing_any_more() {
    use CheckStatus::*;
    let mut sim = advised();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Test, StageResult::Test(results(&EARLY, &[])));
    sim.until(Review);
    let named = replaced_by(&sim, &["first"], vec![]);
    sim.returns(Review, named);
    sim.returns(PreMerge, StageResult::PreMerge(checks("lint", Failed)));
    sim.returns(Implement, candidate_result("two"));
    let failed = results(&EARLY, &[("first", Some(Failed))]);
    sim.returns(Test, StageResult::Test(failed));
    sim.drive();
    assert!(sim.run.failures().is_empty());
    assert_eq!(sim.run.requests().len(), 1);
    assert_eq!(sim.run.status(), &Status::Completed);

    // Nor does anybody have to explain why nothing is lost then.
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Review, lost_validation(vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.returns(Implement, candidate_result("two"));
    sim.drive();
    assert!(sim.run.failures().is_empty());
    assert_eq!(sim.disposition(1), Disposition::Fixed);
}

/// Without the test, the candidate is as the base is now, which has lost it. So this takes nothing back.
#[test]
fn test_that_disappeared_can_come_back_and_disappear_again() {
    use CheckStatus::*;
    let with = |assessment: Assessment| {
        let StageResult::Review(mut review) = review(vec![], vec![]) else {
            unreachable!()
        };
        review.assessments.insert("Cargo.toml".into(), assessment);
        StageResult::Review(review)
    };
    for sound in [true, false] {
        let mut sim = replaced_and_gone(&["first"]);
        let next = |sim: &mut Sim, candidate: Candidate, status: CheckStatus| {
            sim.returns(Implement, StageResult::Implement(candidate));
            let tested = results(&EARLY, &[("first", Some(status))]);
            sim.returns(Test, StageResult::Test(tested));
            sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
            sim.decide(Action::Fix("another way".into())).unwrap();
            sim.until(Review)
        };
        let StageResult::Implement(mut back) = with_inventory("three", "v1") else {
            unreachable!()
        };
        back.path_reasons.insert(PathReason::Unclassified);
        next(&mut sim, back, Passed);
        let answer = match sound {
            true => with(Assessment::Sound),
            false => replaced_by(&sim, &["first"], vec![]),
        };
        sim.returns(Review, answer);
        sim.drive();
        assert!(sim.run.failures().is_empty());
        let StageResult::Implement(gone) = needing_approval("four") else {
            unreachable!()
        };
        let work = next(&mut sim, gone, Failed);
        sim.step();
        let failure = &sim.run.failures()[&work.attempt];
        assert!(failure.contains("was not assessed"), "{failure}");
        // Whoever says that nothing is missing ends it for good.
        sim.returns(Review, with(Assessment::Sound));
        sim.drive();
        assert_eq!(sim.run.failures().len(), 1);
    }
}

/// However late a review finds that a change was taken back, it does not have to explain that.
#[test]
fn loss_that_was_taken_back_earlier_needs_no_explanation() {
    let mut sim = Sim::new();
    sim.returns(Implement, with_inventory("one", "v1"));
    sim.returns(Review, lost_validation(vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.returns(Implement, candidate_result("two"));
    sim.returns(Review, review(vec![], vec![(1, holds())]));
    sim.returns(Implement, candidate_result("three"));
    sim.returns(Review, review(vec![], fixed()));
    sim.drive();
    assert!(sim.run.failures().is_empty());
    assert_eq!(sim.run.status(), &Status::Completed);
}

// Decisions that rely on checks

/// How a finding came to be closed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Closed {
    Fixed,
    Refuted,
    Ruled,
    Allowed,
}

const CLOSED: [Closed; 4] = [
    Closed::Fixed,
    Closed::Refuted,
    Closed::Ruled,
    Closed::Allowed,
];

/// The latest result of a check, whatever it was.
fn result_of(sim: &Sim, name: &str) -> Reference {
    let has = |e: &&Evidence| match &e.result {
        StageResult::Test(results) | StageResult::PreMerge(results) => results.contains_key(name),
        _ => false,
    };
    let attempt = sim.run.evidence().iter().rev().find(has).unwrap().attempt;
    let name = name.into();
    Reference::Check { name, attempt }
}

/// A run that waits for approval, after its only finding was closed because of these checks, and of a file if that is said.
/// All advisory checks passed, except for these.
fn closed_by(way: Closed, named: &[&str], file: bool, except: &[&str]) -> Sim {
    closed_after(advised(), way, named, file, except)
}

/// The same, in a run with focused rechecks (#53).
fn focused_closed_by(way: Closed, named: &[&str], file: bool, except: &[&str]) -> Sim {
    closed_after(advised_as(true), way, named, file, except)
}

fn closed_after(mut sim: Sim, way: Closed, named: &[&str], file: bool, except: &[&str]) -> Sim {
    let failed: Vec<_> = except
        .iter()
        .map(|name| (*name, Some(CheckStatus::Failed)))
        .collect();
    for commit in ["one", "two"] {
        sim.returns(Implement, needing_approval(commit));
        sim.returns(Test, StageResult::Test(results(&EARLY, &failed)));
    }
    sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &[])));
    sim.returns(Review, review(vec![finding("f")], vec![]));
    let because = |sim: &Sim| {
        let mut because: Vec<_> = named.iter().map(|name| result_of(sim, name)).collect();
        because.extend(evidence().into_iter().filter(|_| file));
        because
    };
    let answer = |sim: &Sim, conclusion| Answer {
        conclusion,
        evidence: because(sim),
    };
    sim.until(Challenge);
    let concluded = match way {
        Closed::Fixed => answer(&sim, Conclusion::Confirmed),
        Closed::Refuted => answer(&sim, Conclusion::Refuted),
        Closed::Ruled | Closed::Allowed => answer(&sim, Conclusion::Uncertain),
    };
    let concluded = BTreeMap::from([(FindingId(1), concluded)]);
    sim.returns(Challenge, StageResult::Challenge(concluded));
    match way {
        Closed::Fixed => {
            sim.until(Review);
            let evidence = because(&sim);
            sim.returns(
                Review,
                review(vec![], vec![(1, Recheck::Fixed { evidence })]),
            );
        }
        Closed::Refuted => {}
        Closed::Ruled | Closed::Allowed => {
            sim.until(Arbitrate);
            let conclusion = match way {
                Closed::Ruled => Conclusion::Refuted,
                _ => Conclusion::Uncertain,
            };
            let ruling = Ruling {
                answer: answer(&sim, conclusion),
                choice: Choice::Proceed,
                judgment: judgment(false),
            };
            let rulings = BTreeMap::from([(FindingId(1), ruling)]);
            sim.returns(Arbitrate, StageResult::Arbitrate(rulings));
        }
    }
    sim.drive();
    // Only a fix needed another candidate.
    sim.script.clear();
    assert!(matches!(sim.wait(), Wait::Approval(_)), "{way:?}");
    assert!(sim.run.failures().is_empty());
    let expected = match way {
        Closed::Fixed => Disposition::Fixed,
        Closed::Refuted | Closed::Ruled => Disposition::Rejected,
        Closed::Allowed => Disposition::Allowed,
    };
    assert_eq!(disposition(&sim), expected);
    sim
}

fn disposition(sim: &Sim) -> Disposition {
    sim.run.findings()[&FindingId(1)].disposition
}

/// Repeats the checks after the implementation for the same candidate.
fn repeat_checks(sim: &mut Sim, changed: &[(&str, Option<CheckStatus>)]) {
    sim.returns(Test, StageResult::Test(results(&EARLY, changed)));
    sim.decide(Action::Repeat(Test, "flaky?".into())).unwrap();
}

#[test]
fn closed_finding_is_considered_again_once_a_check_it_relies_on_does_not_pass() {
    use CheckStatus::*;
    let none = || Some(NoResult("no device".into()));
    // What closed the finding, which checks had failed even then, what changes, and whether the decision stands.
    type Case<'a> = (&'a [&'a str], bool, &'a [&'a str], Changes<'a>, bool);
    let cases: Vec<Case> = vec![
        (&["first"], false, &[], vec![], true),
        (&["first"], false, &[], vec![("first", Some(Failed))], false),
        (&["first"], false, &[], vec![("first", none())], false),
        (&["first"], false, &[], vec![("first", None)], false),
        // Other evidence does not make up for it, and neither does another check: each may be what counted.
        (&["first"], true, &[], vec![("first", Some(Failed))], false),
        (
            &["first", "second"],
            false,
            &[],
            vec![("second", Some(Failed))],
            false,
        ),
        // What does not change, was not named, or was no success only supports the decision.
        (&[], true, &[], vec![("first", Some(Failed))], true),
        (&["first"], true, &[], vec![("second", Some(Failed))], true),
        (&["second"], true, &["second"], vec![], true),
        (
            &["second"],
            true,
            &["second"],
            vec![("second", none())],
            true,
        ),
    ];
    for way in CLOSED {
        for (named, file, failed, changed, stands) in &cases {
            let mut sim = closed_by(way, named, *file, failed);
            let (seen, was) = (sim.run.decision_point(), disposition(&sim));
            repeat_checks(&mut sim, changed);
            if *stands {
                assert_eq!(sim.drive(), [Test], "{way:?} {named:?} {changed:?}");
                assert_eq!(disposition(&sim), was);
                continue;
            }
            // The candidate is the same, so the review is only about that finding.
            let work = sim.until(Review);
            assert_eq!(
                work.since,
                Some(sim.run.candidate().unwrap().commit.clone())
            );
            let request = sim.run.requests().last().unwrap();
            let expected = Cause::EvidenceLost {
                items: vec![],
                findings: vec![FindingId(1)],
            };
            assert_eq!(request.cause, expected);
            let source = &sim.run.evidence()[request.evidence.unwrap()];
            assert_eq!(source.stage, Test);
            // It has to be mentioned, and stands for another reason.
            sim.returns(Review, review(vec![], vec![]));
            sim.returns(Review, review(vec![], vec![(1, holds())]));
            sim.trace.clear();
            assert_eq!(sim.drive(), [Review; 2], "{way:?} {named:?} {changed:?}");
            assert_eq!(disposition(&sim), was);
            assert_eq!(sim.run.findings()[&FindingId(1)].basis, evidence());
            let approve = Event::Decided {
                at: seen,
                action: Action::Approve,
            };
            assert_eq!(sim.apply(approve), Err(Refused::Stale));
            // What was lost does not count any more, and what is left of the evidence still does.
            repeat_checks(&mut sim, changed);
            assert_eq!(sim.drive(), [Test]);
            if named.len() > 1 {
                repeat_checks(&mut sim, &[("first", Some(Failed))]);
                sim.until(Review);
            }
        }
    }
}

#[test]
fn closed_finding_that_lost_its_evidence_is_challenged_unless_something_else_supports_it() {
    let failed = [("first", Some(CheckStatus::Failed))];
    for way in CLOSED {
        // What failed is no reason, and neither is an explanation.
        let answers: [fn(&Sim) -> StageResult; 5] = [
            |sim| {
                let evidence = vec![result_of(sim, "first")];
                review(vec![], vec![(1, Recheck::Holds { evidence })])
            },
            |_| {
                let evidence = vec![Reference::Text("it is flaky".into())];
                review(vec![], vec![(1, Recheck::Holds { evidence })])
            },
            |_| {
                let evidence = evidence();
                review(
                    vec![],
                    vec![(
                        1,
                        Recheck::Reopened {
                            evidence,
                            value: None,
                        },
                    )],
                )
            },
            |_| {
                review_of(
                    vec![(finding("f"), Relation::Continues(FindingId(1)))],
                    vec![],
                )
            },
            |_| {
                review_of(
                    vec![(finding("g"), Relation::Continues(FindingId(1)))],
                    vec![],
                )
            },
        ];
        for (n, answer) in answers.into_iter().enumerate() {
            let mut sim = closed_by(way, &["first"], false, &[]);
            let was = disposition(&sim);
            repeat_checks(&mut sim, &failed);
            sim.until(Review);
            let answer = answer(&sim);
            sim.returns(Review, answer);
            sim.until(Challenge);
            assert!(sim.run.failures().is_empty(), "{way:?} {n}");
            let tracked = &sim.run.findings()[&FindingId(1)];
            assert_eq!(tracked.reopened.last().unwrap().disposition, was);
            // The earlier answers do not close it again. This one does, although the check still fails.
            sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
            sim.trace.clear();
            assert_eq!(sim.drive(), [Challenge], "{way:?} {n}");
            assert_eq!(disposition(&sim), Disposition::Rejected);
        }
    }
    // The defect is back. Without another commit it cannot be fixed.
    let mut sim = closed_by(Closed::Fixed, &["first"], false, &[]);
    repeat_checks(&mut sim, &failed);
    sim.until(Review);
    let evidence = evidence();
    let back = review(
        vec![],
        vec![(
            1,
            Recheck::Reopened {
                evidence,
                value: None,
            },
        )],
    );
    sim.returns(Review, back);
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
    sim.trace.clear();
    sim.until(Implement);
    assert_eq!(sim.trace, [Review, Challenge]);
}

#[test]
fn closed_finding_relies_on_its_checks_on_later_candidates_too() {
    use CheckStatus::*;
    let fix = |sim: &mut Sim, commit: &str, early: Changes, late: Changes| {
        sim.returns(Implement, needing_approval(commit));
        sim.returns(Test, StageResult::Test(results(&EARLY, &early)));
        sim.returns(PreMerge, StageResult::PreMerge(results(&LATE, &late)));
        sim.decide(Action::Fix("rename it".into())).unwrap();
    };
    for way in CLOSED {
        let mut sim = closed_by(way, &["first"], false, &[]);
        fix(&mut sim, "three", vec![], vec![]);
        sim.drive();
        assert!(sim.run.failures().is_empty(), "{way:?}");
        // The ordinary review of the next candidate has to say something about it.
        fix(&mut sim, "four", vec![("first", Some(Failed))], vec![]);
        sim.until(Review);
        sim.returns(Review, review(vec![], vec![]));
        sim.returns(Review, review(vec![], vec![(1, holds())]));
        sim.trace.clear();
        assert_eq!(sim.drive(), [Review, Review, PreMerge], "{way:?}");
    }
    // A check before the merge has no result yet when a later candidate is reviewed.
    for (named, fails) in [("late", true), ("both", true), ("lint", false)] {
        let mut sim = closed_by(Closed::Refuted, &["first"], false, &[]);
        repeat_checks(&mut sim, &[("first", Some(Failed))]);
        sim.until(Review);
        let evidence = vec![result_of(&sim, named)];
        let answer = review(vec![], vec![(1, Recheck::Holds { evidence })]);
        sim.returns(Review, answer);
        sim.drive();
        assert_eq!(disposition(&sim), Disposition::Rejected, "{named}");
        fix(&mut sim, "three", vec![], vec![(named, Some(Failed))]);
        sim.until(Review);
        sim.trace.clear();
        sim.step();
        assert!(sim.run.failures().is_empty(), "{named}");
        // A required check stops the run by itself. Nobody has to look at the finding because of it.
        sim.until(if fails { Review } else { Implement });
        assert_eq!(sim.trace, [Review, PreMerge], "{named}");
    }
    // Nobody has asked whether it is still fixed. An answer to that is no new obligation.
    let mut sim = closed_by(Closed::Fixed, &[], true, &[]);
    let evidence = vec![result_of(&sim, "first")];
    let answer = review(vec![], vec![(1, Recheck::Holds { evidence })]);
    sim.returns(Review, answer);
    sim.decide(Action::Repeat(Review, "look again".into()))
        .unwrap();
    sim.drive();
    repeat_checks(&mut sim, &[("first", Some(Failed))]);
    sim.trace.clear();
    assert_eq!(sim.drive(), [Test]);
    assert_eq!(disposition(&sim), Disposition::Fixed);
    // Whoever names the success of a check that has failed since knows that. It would be asked about forever otherwise.
    let mut sim = closed_by(Closed::Refuted, &["first"], false, &[]);
    let passed = result_of(&sim, "first");
    let Reference::Check { attempt, .. } = passed else {
        unreachable!()
    };
    let late = results(&LATE, &[("both", Some(Failed))]);
    sim.returns(PreMerge, StageResult::PreMerge(late));
    sim.decide(Action::Repeat(PreMerge, "again".into()))
        .unwrap();
    sim.drive();
    let name = "both".into();
    let evidence = vec![Reference::Check { name, attempt }];
    let answer = review(vec![], vec![(1, Recheck::Holds { evidence })]);
    sim.returns(Review, answer);
    sim.decide(Action::Repeat(Review, "look again".into()))
        .unwrap();
    sim.trace.clear();
    assert_eq!(sim.drive(), [Review]);
    assert_eq!(disposition(&sim), Disposition::Rejected);
}

#[test]
fn closed_finding_is_considered_again_on_a_new_base_without_its_check() {
    fn without(process: &mut Process) {
        *process = Process {
            base: process.base.clone(),
            ..advised().run.process().clone()
        };
        process.checks.remove("first");
    }
    fn with(process: &mut Process) {
        without(process);
        let advised = advised().run.process().checks.clone();
        process.checks = advised;
    }
    fn required(process: &mut Process) {
        with(process);
        process.checks.get_mut("first").unwrap().required = true;
    }
    type Change = fn(&mut Process);
    for (change, passes, answered) in [
        (without as Change, true, true),
        (with, false, true),
        (with, true, false),
        (required, true, false),
    ] {
        let mut sim = closed_by(Closed::Fixed, &["first"], false, &[]);
        sim.refreshes.push_back(Refreshing::Merges(change));
        let status = match passes {
            true => CheckStatus::Passed,
            false => CheckStatus::Failed,
        };
        let tested = results(&EARLY, &[("first", Some(status))]);
        sim.returns(Test, StageResult::Test(tested));
        sim.moves.push_back(true);
        let late = StageResult::PreMerge(results(&LATE, &[]));
        sim.returns(PreMerge, late.clone()).returns(PreMerge, late);
        sim.decide(Action::Repeat(PreMerge, "again".into()))
            .unwrap();
        sim.until(Review);
        sim.returns(Review, review(vec![], vec![]));
        sim.step();
        assert_eq!(sim.run.failures().len(), usize::from(answered));
    }
}

fn repeat(raised: bool, evidence: Vec<Reference>, value: Option<&str>) -> StageResult {
    let value = value.map(str::to_owned);
    if !raised {
        return review(vec![], vec![(1, Recheck::Reopened { evidence, value })]);
    }
    let f = Finding {
        evidence,
        ..finding("consumer fails")
    };
    let StageResult::Review(mut r) =
        review_of(vec![(f, Relation::Continues(FindingId(1)))], vec![])
    else {
        unreachable!()
    };
    r.findings[0].value = value;
    StageResult::Review(r)
}

fn personal(sim: &Sim) {
    let reason = ApprovalReason::ReviewerDisagrees(FindingId(1));
    let Wait::Approval(reasons) = sim.wait() else {
        panic!("expected approval")
    };
    assert!(reasons.contains(&reason));
    use processfile::settings::AllowedReason::*;
    assert!(!reason.delegable(&BTreeSet::from([BrokenCompatibility, LastingConsequences])));
}

#[test]
fn one_grounded_answer_sends_the_whole_objection_to_challenge() {
    for two_raised in [false, true] {
        for fresh_first in [false, true] {
            let mut sim = focused_closed_by(Closed::Refuted, &[], true, &[]);
            let answer = |raised, fresh: bool| {
                let refs = if fresh {
                    vec![Reference::Commit("caller".into())]
                } else {
                    evidence()
                };
                let StageResult::Review(r) = repeat(raised, refs, Some("The caller fails")) else {
                    unreachable!()
                };
                r
            };
            let mut review = answer(two_raised, fresh_first);
            review.findings.extend(answer(true, !fresh_first).findings);
            sim.decide(Action::Repeat(Review, "again".into())).unwrap();
            sim.returns(Review, StageResult::Review(review));
            sim.until(Challenge);
            let f = &sim.run.findings()[&FindingId(1)];
            assert_eq!(f.disposition, Disposition::Open);
            assert!(f.held.is_empty(), "{two_raised} {fresh_first}");
            assert!(f.cited.contains(&Reference::Commit("caller".into())));
            sim.returns(Challenge, challenge(vec![(1, Conclusion::Nonblocking)]));
            sim.drive();
            assert_eq!(disposition(&sim), Disposition::Nonblocking);
            delegable(&sim);
        }
    }
}

fn delegable(sim: &Sim) {
    let Wait::Approval(reasons) = sim.wait() else {
        panic!("expected approval")
    };
    assert!(!reasons.is_empty());
    assert!(
        reasons.iter().all(|r| r.delegable(&BTreeSet::new())),
        "{reasons:?}"
    );
}

#[test]
fn supported_confirmation_resolves_only_the_held_disagreement() {
    for way in [Closed::Refuted, Closed::Allowed] {
        let mut sim = focused_closed_by(way, &[], true, &[]);
        sim.decide(Action::Repeat(Review, "again".into())).unwrap();
        sim.returns(Review, repeat(true, evidence(), None));
        sim.drive();
        personal(&sim);
        sim.decide(Action::Repeat(Review, "verify".into())).unwrap();
        sim.returns(
            Review,
            review(
                vec![],
                vec![(
                    1,
                    Recheck::Holds {
                        evidence: evidence(),
                    },
                )],
            ),
        );
        sim.drive();
        assert_eq!(sim.run.findings()[&FindingId(1)].held.len(), 1);
        if matches!(way, Closed::Allowed) {
            assert_eq!(
                sim.wait(),
                &Wait::Approval(BTreeSet::from([
                    ApprovalReason::Path(PathReason::Unclassified),
                    ApprovalReason::ProvisionallyAllowed(FindingId(1))
                ]))
            );
        } else {
            delegable(&sim);
        }
    }
}

#[test]
fn held_evidence_is_not_new_on_the_next_review() {
    for raised in [true, false] {
        let mut sim = focused_closed_by(Closed::Refuted, &[], true, &[]);
        let first = vec![Reference::Commit("caller".into())];
        let gain = Some("The changed dependency breaks its caller");
        for (i, answer) in [
            repeat(raised, first.clone(), None),
            repeat(raised, first, gain),
            repeat(raised, evidence(), gain),
            repeat(
                raised,
                vec![
                    Reference::Text("new".into()),
                    Reference::Unresolved {
                        claimed: Box::new(Reference::Attempt(99)),
                        reason: "unknown".into(),
                    },
                ],
                gain,
            ),
            repeat(raised, vec![Reference::Attempt(1)], Some("  ")),
        ]
        .into_iter()
        .enumerate()
        {
            sim.decide(Action::Repeat(Review, "again".into())).unwrap();
            sim.returns(Review, answer);
            assert_eq!(sim.drive(), [Review]);
            let f = &sim.run.findings()[&FindingId(1)];
            assert_eq!(f.disposition, Disposition::Rejected);
            assert_eq!(f.held.len(), i + 1);
            assert_eq!(f.basis, evidence());
            personal(&sim);
        }
        sim.decide(Action::Fix("Change dependency".into())).unwrap();
        sim.returns(
            Review,
            repeat(
                raised,
                vec![Reference::Commit("new dependency".into())],
                gain,
            ),
        );
        sim.until(Challenge);
        assert_eq!(disposition(&sim), Disposition::Open);
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]));
        sim.returns(Implement, needing_approval("fixed"));
        sim.drive();
        assert_eq!(disposition(&sim), Disposition::Fixed);
        assert_eq!(sim.run.findings()[&FindingId(1)].held.len(), 5);
        delegable(&sim);
        sim.decide(Action::Approve).unwrap();
        assert_eq!(sim.drive(), [Merge]);
    }
}

#[test]
fn citations_survive_holds_and_arbitration() {
    let mut sim = Sim::focused();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Uncertain)]));
    let mut ruling = arbitrate(vec![(1, Conclusion::Nonblocking, Choice::Proceed)]);
    if let StageResult::Arbitrate(a) = &mut ruling {
        a.get_mut(&FindingId(1)).unwrap().answer.evidence = vec![Reference::Attempt(1)];
    }
    sim.returns(Arbitrate, ruling);
    sim.until(PreMerge);
    assert_eq!(disposition(&sim), Disposition::Nonblocking);
    let cited = vec![Reference::Attempt(2)];
    sim.decide(Action::Repeat(Review, "check".into())).unwrap();
    sim.returns(
        Review,
        review(
            vec![],
            vec![(
                1,
                Recheck::Holds {
                    evidence: cited.clone(),
                },
            )],
        ),
    );
    sim.until(PreMerge);
    for refs in [cited, evidence()] {
        sim.decide(Action::Repeat(Review, "again".into())).unwrap();
        sim.returns(Review, repeat(true, refs, Some("Look again")));
        sim.until(PreMerge);
    }
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.follow_up, follow_up());
    assert_eq!(f.held.len(), 2);
    sim.drive();
    personal(&sim);
}

#[test]
fn held_wording_matches_without_raising_severity_on_refresh() {
    let low = |s| Finding {
        severity: Severity::Low,
        ..finding(s)
    };
    let mut sim = Sim::focused();
    sim.returns(Review, review(vec![low("original")], vec![]));
    sim.until(PreMerge);
    sim.decide(Action::Repeat(Review, "check".into())).unwrap();
    sim.returns(Review, review(vec![low("original")], vec![]));
    sim.until(PreMerge);
    assert!(sim.run.findings()[&FindingId(1)].held.is_empty());
    assert_eq!(disposition(&sim), Disposition::Minor);
    sim.decide(Action::Repeat(Review, "check severity".into()))
        .unwrap();
    let continues = Relation::Continues(FindingId(1));
    sim.returns(
        Review,
        review_of(
            vec![
                (low("other"), continues),
                (finding("other"), Relation::New),
                (finding("third"), continues),
            ],
            vec![],
        ),
    );
    sim.until(PreMerge);
    refresh_with(
        &mut sim,
        Severity::Medium,
        Refresh::Merged(candidate("next")),
    );
    assert!(sim.until(Review).since.is_none());
    sim.returns(Review, review(vec![finding("third")], vec![]));
    sim.drive();
    personal(&sim);
    assert_eq!(sim.run.findings().len(), 1);
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(
        (f.disposition, f.severity()),
        (Disposition::Minor, Severity::Low)
    );
    // All three answers of the third review are about the finding and held together, the Low one too.
    assert_eq!(f.held.len(), 4);
}

#[test]
fn validation_and_distinct_findings_still_get_a_challenge() {
    for (initial, repeat_kind) in [
        (FindingKind::Ordinary, FindingKind::Validation),
        (FindingKind::Validation, FindingKind::Ordinary),
    ] {
        for severity in [Severity::Low, Severity::High] {
            let mut sim = Sim::focused();
            let first = Finding {
                kind: initial,
                severity,
                ..finding("f")
            };
            sim.returns(Review, review(vec![first], vec![]));
            if initial == FindingKind::Validation || severity == Severity::High {
                sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
            }
            sim.until(PreMerge);
            refresh_with(&mut sim, Severity::High, Refresh::Merged(candidate("next")));
            assert!(sim.until(Review).since.is_none());
            let again = Finding {
                kind: repeat_kind,
                severity,
                ..finding("f")
            };
            sim.returns(
                Review,
                review_of(
                    vec![
                        (again, Relation::Continues(FindingId(1))),
                        (finding("distinct"), Relation::New),
                    ],
                    vec![],
                ),
            );
            sim.until(Challenge);
            for id in [1, 2] {
                assert_eq!(sim.disposition(id), Disposition::Open);
                assert!(sim.run.findings()[&FindingId(id)].held.is_empty());
            }
        }
    }
}

#[test]
fn timing_and_action_are_required_even_before_a_nonblocking_ruling() {
    for follow in [
        None,
        Some(FollowUp {
            when: " ".into(),
            action: "fix".into(),
        }),
        Some(FollowUp {
            when: "later".into(),
            action: "".into(),
        }),
    ] {
        let mut sim = Sim::focused();
        let StageResult::Review(mut r) = review(vec![finding("f")], vec![]) else {
            unreachable!()
        };
        r.findings[0].follow_up = follow;
        sim.returns(Review, StageResult::Review(r));
        sim.returns(Review, review(vec![finding("f")], vec![]));
        sim.returns(Challenge, challenge(vec![(1, Conclusion::Nonblocking)]));
        assert_eq!(
            sim.drive(),
            [
                Plan, CheckPlan, Implement, Test, Review, Review, Challenge, PreMerge, Merge
            ]
        );
        assert_eq!(sim.run.findings()[&FindingId(1)].follow_up, follow_up());
    }
}

#[test]
fn held_defect_requires_a_person_until_review_verifies_the_fix() {
    let mut sim = Sim::focused();
    sim.returns(Review, review(vec![finding("f")], vec![]));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.until(PreMerge);
    refresh_with(&mut sim, Severity::High, Refresh::Merged(candidate("next")));
    sim.returns(Review, repeat(true, evidence(), Some("The caller fails")));
    let mut stages = sim.drive();
    personal(&sim);
    sim.decide(Action::Fix("Repair the caller".into())).unwrap();
    sim.returns(
        Review,
        review(
            vec![],
            vec![(
                1,
                Recheck::Fixed {
                    evidence: evidence(),
                },
            )],
        ),
    );
    stages.extend(sim.drive());
    assert_eq!(disposition(&sim), Disposition::Fixed);
    assert_eq!(stages.last(), Some(&Merge));
}

#[test]
fn renewed_challenge_resolves_history_but_preserves_validation_safeguards() {
    for validation in [false, true] {
        let mut sim = focused_closed_by(Closed::Refuted, &[], true, &[]);
        sim.decide(Action::Repeat(Review, "again".into())).unwrap();
        sim.returns(Review, repeat(true, evidence(), None));
        sim.drive();
        personal(&sim);

        sim.decide(Action::Repeat(Review, "verify".into())).unwrap();
        let answer = if validation {
            let StageResult::Review(mut r) = repeat(true, evidence(), None) else {
                unreachable!()
            };
            r.findings[0].finding.kind = FindingKind::Validation;
            StageResult::Review(r)
        } else {
            repeat(
                true,
                vec![Reference::Commit("caller".into())],
                Some("The caller fails"),
            )
        };
        sim.returns(Review, answer);
        sim.until(Challenge);
        assert_eq!(disposition(&sim), Disposition::Open);
        let conclusion = if validation {
            Conclusion::Refuted
        } else {
            Conclusion::Nonblocking
        };
        sim.returns(Challenge, challenge(vec![(1, conclusion)]));
        sim.drive();
        let f = &sim.run.findings()[&FindingId(1)];
        assert_eq!(f.held.len(), 1);
        assert!(f.held[0].resolved_in.is_some());
        if validation {
            let Wait::Approval(reasons) = sim.wait() else {
                panic!("expected approval")
            };
            let reason = ApprovalReason::ValidationDisputed(FindingId(1));
            assert!(reasons.contains(&reason));
            assert!(!reason.delegable(&BTreeSet::new()));
        } else {
            assert_eq!(f.disposition, Disposition::Nonblocking);
            delegable(&sim);
        }
    }
}

/// Without focused rechecks (#53), which is the default, the rules before them apply: a review needs no follow-up, a bare
/// repetition reopens a settled finding, nothing is held, and the new fields change nothing.
#[test]
fn without_focused_rechecks_the_earlier_rules_apply() {
    assert!(!processfile::settings::Settings::default().focused_rechecks);
    assert!(!Sim::new().run.focused_rechecks());
    assert!(Sim::focused().run.focused_rechecks());

    let mut sim = Sim::new();
    let StageResult::Review(mut r) = review(vec![finding("f")], vec![]) else {
        unreachable!()
    };
    r.findings[0].follow_up = None;
    sim.returns(Review, StageResult::Review(r));
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Nonblocking)]));
    assert_eq!(
        sim.drive(),
        [
            Plan, CheckPlan, Implement, Test, Review, Challenge, PreMerge, Merge
        ]
    );
    assert_eq!(sim.run.findings()[&FindingId(1)].follow_up, None);

    // The same answers, without and with what only focused rechecks look at.
    let answered = |raised: bool, filled: bool| {
        let mut sim = closed_by(Closed::Refuted, &[], true, &[]);
        let value = filled.then_some("A new caller fails");
        let StageResult::Review(mut r) = repeat(raised, evidence(), value) else {
            unreachable!()
        };
        for raised in &mut r.findings {
            raised.follow_up = follow_up().filter(|_| filled);
        }
        sim.decide(Action::Repeat(Review, "again".into())).unwrap();
        sim.returns(Review, StageResult::Review(r));
        sim.until(Challenge);
        sim.run.findings()[&FindingId(1)].clone()
    };
    for raised in [true, false] {
        let bare = answered(raised, false);
        assert_eq!(bare.disposition, Disposition::Open, "{raised}");
        assert_eq!(bare.reopened.len(), 1);
        assert!(bare.held.is_empty() && bare.cited.is_empty() && bare.follow_up.is_none());
        assert_eq!(answered(raised, true), bare);
    }
    // A minor finding continued as blocking: other_words_can_make_a_finding_more_severe_but_never_less.
}

/// A raised entry with what focused rechecks (#53) look at.
fn entry(f: Finding, relation: Relation, refs: Vec<Reference>, value: Option<&str>) -> Raised {
    let StageResult::Review(mut r) = review_of(
        vec![(
            Finding {
                evidence: refs,
                ..f
            },
            relation,
        )],
        vec![],
    ) else {
        unreachable!()
    };
    let mut raised = r.findings.remove(0);
    raised.value = value.map(str::to_owned);
    raised
}

fn low(summary: &str) -> Finding {
    Finding {
        severity: Severity::Low,
        ..finding(summary)
    }
}

/// Gives the next review these answers in both orders, and returns what became of the findings in both, with the inputs of
/// the challenge if there is one.
fn in_both_orders(
    setup: &dyn Fn() -> Sim,
    raised: Vec<Raised>,
    rechecks: Vec<(u32, Recheck)>,
) -> (Sim, Option<Inputs>) {
    let mut judged = Vec::new();
    for reversed in [false, true] {
        let mut sim = setup();
        let mut raised = raised.clone();
        if reversed {
            raised.reverse();
        }
        sim.until(Review);
        sim.returns(
            Review,
            StageResult::Review(processfile::model::Review {
                findings: raised,
                assessments: BTreeMap::new(),
                rechecks: rechecks
                    .iter()
                    .cloned()
                    .map(|(id, r)| (FindingId(id), r))
                    .collect(),
            }),
        );
        sim.step();
        assert!(sim.run.failures().is_empty(), "{:?}", sim.run.failures());
        let inputs = match sim.run.next() {
            Next::Run(work) if work.stage == Challenge => Some(work.inputs),
            _ => None,
        };
        judged.push((sim, inputs));
    }
    let (second, second_inputs) = judged.pop().unwrap();
    let (first, first_inputs) = judged.pop().unwrap();
    assert_eq!(first.run.findings(), second.run.findings());
    assert_eq!(first_inputs, second_inputs);
    (first, first_inputs)
}

/// A finding refuted on an earlier review, and another review of the same candidate asked for.
fn refuted() -> Sim {
    let mut sim = focused_closed_by(Closed::Refuted, &[], true, &[]);
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    sim
}

/// A Low finding that stays minor, and another review of the same candidate asked for.
fn minor() -> Sim {
    let mut sim = Sim::focused();
    sim.returns(Review, review(vec![low("minor")], vec![]));
    sim.until(PreMerge);
    assert_eq!(disposition(&sim), Disposition::Minor);
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    sim
}

fn commit(name: &str) -> Vec<Reference> {
    vec![Reference::Commit(name.into())]
}

/// Ruling 2: all answers about one finding are judged together, in content order, whatever order they came in.
#[test]
fn answers_about_one_finding_give_the_same_state_in_both_orders() {
    let one = Relation::Continues(FindingId(1));
    let gain = Some("A new caller fails");
    // Two grounded continuations of a settled finding: one reopening, with both reasons in content order.
    let a = entry(finding("caller a"), one, commit("a"), gain);
    let b = entry(finding("caller b"), one, commit("b"), gain);
    let (sim, inputs) = in_both_orders(&refuted, vec![b.clone(), a.clone()], vec![]);
    assert!(inputs.is_some());
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.disposition, Disposition::Open);
    assert_eq!(f.reopened.len(), 1);
    let reason: Vec<_> = [&a, &b]
        .iter()
        .flat_map(|r| {
            let said = Reference::Text(format!("raised again: {}", r.finding.summary));
            [said].into_iter().chain(r.finding.evidence.clone())
        })
        .collect();
    assert_eq!(f.reopened[0].reason, reason);
    assert_eq!(f.basis, reason);
    assert_eq!(f.follow_up, a.follow_up);
    assert!(f.held.is_empty());
    for r in commit("a").iter().chain(&commit("b")) {
        assert!(f.cited.contains(r));
    }

    // A grounded `Reopened` with a grounded continuation: the reason starts with the `Reopened` evidence.
    let reopened = Recheck::Reopened {
        evidence: commit("reopened"),
        value: gain.map(Into::into),
    };
    let bare = entry(finding("f"), one, evidence(), None);
    let (sim, _) = in_both_orders(&refuted, vec![a.clone(), bare.clone()], vec![(1, reopened)]);
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.disposition, Disposition::Open);
    assert_eq!(f.reopened.len(), 1);
    assert_eq!(f.reopened[0].reason[0], commit("reopened")[0]);
    assert_eq!(f.follow_up, a.follow_up);

    // Grounded `Continues` plus the same finding as `New` without a value, so without grounds: both are about it, one challenge, nothing held.
    let words = finding("the same words");
    let grounded = entry(words.clone(), one, commit("c"), gain);
    let same = entry(words, Relation::New, commit("c"), None);
    let (sim, inputs) = in_both_orders(&refuted, vec![same, grounded], vec![]);
    assert_eq!(sim.run.findings().len(), 1);
    assert!(inputs.is_some());
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!((f.disposition, f.held.len()), (Disposition::Open, 0));

    // Both without grounds: held, two entries in content order.
    let high = entry(finding("bare high"), one, evidence(), None);
    let lower = entry(
        Finding {
            severity: Severity::Medium,
            ..finding("bare medium")
        },
        one,
        evidence(),
        gain,
    );
    let (sim, inputs) = in_both_orders(&refuted, vec![lower.clone(), high.clone()], vec![]);
    assert!(inputs.is_none());
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.disposition, Disposition::Rejected);
    let held: Vec<_> = f.held.iter().map(|h| h.raised.clone()).collect();
    assert_eq!(held, [Some(high.finding), Some(lower.finding)]);
    assert_eq!(f.seen_in, sim.run.candidate().unwrap().commit);

    // New entries: two that differ only in severity are one finding, as the more severe one; distinct ones keep their ids.
    let fresh = || {
        let mut sim = Sim::focused();
        sim.until(Review);
        sim
    };
    let (sim, _) = in_both_orders(
        &fresh,
        vec![
            entry(low("twice"), Relation::New, evidence(), None),
            entry(finding("twice"), Relation::New, evidence(), None),
        ],
        vec![],
    );
    assert_eq!(sim.run.findings().len(), 1);
    let f = &sim.run.findings()[&FindingId(1)];
    let with_evidence = |f: Finding| Finding {
        evidence: evidence(),
        ..f
    };
    assert_eq!(f.finding, with_evidence(finding("twice")));
    assert_eq!(f.restated, [with_evidence(low("twice"))]);
    let (sim, _) = in_both_orders(
        &fresh,
        vec![
            entry(finding("one"), Relation::New, evidence(), None),
            entry(finding("two"), Relation::New, evidence(), None),
        ],
        vec![],
    );
    assert_eq!(sim.run.findings().len(), 2);
}

/// Ruling 3: a `Reopened` answer counts toward the escalation of a minor finding.
#[test]
fn reopened_counts_toward_escalating_a_minor_finding() {
    let one = Relation::Continues(FindingId(1));
    let gain = Some("The bound overflows now");
    let high = entry(finding("minor, but worse"), one, evidence(), None);
    let still = entry(low("minor, as before"), one, evidence(), None);
    // A grounded `Reopened` with an escalation without grounds: challenged, with the `Reopened` evidence as the reason.
    let reopened = Recheck::Reopened {
        evidence: commit("decisive"),
        value: gain.map(Into::into),
    };
    let (sim, inputs) = in_both_orders(
        &minor,
        vec![still.clone(), high.clone()],
        vec![(1, reopened)],
    );
    assert!(inputs.is_some());
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.disposition, Disposition::Open);
    assert!(f.held.is_empty());
    assert_eq!(f.seen_in, sim.run.candidate().unwrap().commit);
    assert_eq!(f.reopened.len(), 1);
    assert_eq!(f.reopened[0].disposition, Disposition::Minor);
    assert_eq!(f.reopened[0].reason[0], commit("decisive")[0]);
    assert_eq!(f.basis, f.reopened[0].reason);
    // The challenger is asked a new question because of it.
    let (other, _) = in_both_orders(
        &minor,
        vec![high.clone()],
        vec![(
            1,
            Recheck::Reopened {
                evidence: commit("other"),
                value: gain.map(Into::into),
            },
        )],
    );
    let question = |sim: &Sim| match sim.run.next() {
        Next::Run(work) => work.inputs,
        next => panic!("{next:?}"),
    };
    assert_ne!(question(&sim), question(&other));

    // Both without grounds: held, the `Reopened` answer first and on its own.
    let bare = Recheck::Reopened {
        evidence: evidence(),
        value: None,
    };
    let (sim, inputs) = in_both_orders(&minor, vec![still.clone(), high.clone()], vec![(1, bare)]);
    assert!(inputs.is_none());
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(
        (f.disposition, f.severity()),
        (Disposition::Minor, Severity::Low)
    );
    assert_eq!(f.held.len(), 3);
    assert_eq!(f.held[0].raised, None);
    assert_eq!(f.held[1].raised, Some(high.finding.clone()));

    // A lone `Reopened`, with or without grounds, is no escalation.
    for value in [None, gain] {
        let lone = Recheck::Reopened {
            evidence: commit("lone"),
            value: value.map(Into::into),
        };
        let (sim, inputs) = in_both_orders(&minor, vec![], vec![(1, lone)]);
        assert!(inputs.is_none());
        let f = &sim.run.findings()[&FindingId(1)];
        assert_eq!((f.disposition, f.held.len()), (Disposition::Minor, 0));
    }
    // Nor is a minor finding repeated below the blocking severity.
    let (sim, _) = in_both_orders(&minor, vec![still], vec![]);
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!((f.disposition, f.held.len()), (Disposition::Minor, 0));
}

/// A grounded escalation is seen on the commit where it happened, so that no review of that commit can call it fixed.
#[test]
fn grounded_escalation_marks_the_commit() {
    let mut sim = Sim::focused();
    sim.returns(Implement, needing_approval("c1"));
    sim.returns(Review, review(vec![low("minor")], vec![]));
    sim.drive();
    assert_eq!(disposition(&sim), Disposition::Minor);
    sim.decide(Action::Fix("another change".into())).unwrap();
    sim.returns(Implement, needing_approval("c2"));
    sim.until(Review);
    let worse = entry(
        finding("minor, but worse"),
        Relation::Continues(FindingId(1)),
        commit("caller"),
        Some("The caller overflows"),
    );
    sim.returns(
        Review,
        StageResult::Review(processfile::model::Review {
            findings: vec![worse],
            assessments: BTreeMap::new(),
            rechecks: BTreeMap::new(),
        }),
    );
    sim.until(Challenge);
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(
        (f.disposition, f.seen_in.as_str()),
        (Disposition::Open, "c2")
    );
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.drive();
    assert_eq!(disposition(&sim), Disposition::Rejected);
    assert!(matches!(sim.wait(), Wait::Approval(_)));
    sim.decide(Action::Repeat(Review, "look again".into()))
        .unwrap();
    let fixed = Recheck::Fixed {
        evidence: evidence(),
    };
    sim.returns(Review, review(vec![], vec![(1, fixed)]));
    let failures = sim.run.failures().len();
    sim.step();
    assert_eq!(disposition(&sim), Disposition::Rejected);
    let (_, failure) = sim.run.failures().last_key_value().unwrap();
    assert_eq!(sim.run.failures().len(), failures + 1);
    assert!(
        failure.contains("called fixed without a supported fix"),
        "{failure}"
    );
}

/// Only an answer that the engine acts on resolves a hold: a challenge, an accepted fix, or a supported confirmation of a
/// settled finding.
#[test]
fn only_a_valid_outcome_resolves_a_hold() {
    let escalate = |sim: &mut Sim| {
        let worse = entry(
            finding("worse"),
            Relation::Continues(FindingId(1)),
            evidence(),
            None,
        );
        sim.until(Review);
        sim.returns(
            Review,
            StageResult::Review(processfile::model::Review {
                findings: vec![worse],
                assessments: BTreeMap::new(),
                rechecks: BTreeMap::new(),
            }),
        );
        sim.drive();
        assert!(sim.run.findings()[&FindingId(1)].disagrees());
        personal(sim);
    };
    // An ignored `Fixed`, or a `Holds` on a minor finding, resolves nothing.
    let mut sim = minor();
    escalate(&mut sim);
    for answer in [
        Recheck::Fixed {
            evidence: vec![Reference::Text("trust me".into())],
        },
        Recheck::Holds {
            evidence: evidence(),
        },
    ] {
        sim.decide(Action::Repeat(Review, "again".into())).unwrap();
        sim.returns(Review, review(vec![], vec![(1, answer)]));
        sim.drive();
        assert!(sim.run.failures().is_empty());
        assert!(sim.run.findings()[&FindingId(1)].disagrees());
        personal(&sim);
    }
    // An accepted `Fixed` on a later candidate resolves it.
    sim.decide(Action::Fix("rename".into())).unwrap();
    sim.returns(Implement, needing_approval("later"));
    let fixed = Recheck::Fixed {
        evidence: evidence(),
    };
    sim.returns(Review, review(vec![], vec![(1, fixed)]));
    sim.drive();
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.disposition, Disposition::Fixed);
    assert_eq!(f.held[0].resolved_in.as_deref(), Some("later"));
    delegable(&sim);

    // An unsupported confirmation of a settled finding resolves it only through the challenge that it leads to.
    let mut sim = refuted();
    sim.returns(Review, repeat(true, evidence(), None));
    sim.drive();
    personal(&sim);
    sim.decide(Action::Repeat(Review, "verify".into())).unwrap();
    let unsupported = Recheck::Holds {
        evidence: vec![Reference::Text("still fine".into())],
    };
    sim.returns(Review, review(vec![], vec![(1, unsupported)]));
    sim.until(Challenge);
    let f = &sim.run.findings()[&FindingId(1)];
    assert_eq!(f.disposition, Disposition::Open);
    assert!(!f.disagrees());
    sim.returns(Challenge, challenge(vec![(1, Conclusion::Refuted)]));
    sim.drive();
    delegable(&sim);
}
