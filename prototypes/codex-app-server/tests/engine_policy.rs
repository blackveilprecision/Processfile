//! Reports what `classify` gives to the real engine, through its public API only, and changes none of its policy.
mod common;
use common::{Case, classify};
use processfile::{
    engine::{Event, Next, Run, Status},
    model::{Check, Digest, Limits, Process, Severity, Trigger},
};
use std::collections::{BTreeMap, BTreeSet};

// As in the root tests/common/mod.rs.
fn process() -> Process {
    let check = |name: &str, trigger, required| {
        let check = Check {
            definition: Digest::of(name),
            run_on: BTreeSet::from([trigger]),
            required,
        };
        (name.to_string(), check)
    };
    Process {
        snapshot: Digest::of("snapshot"),
        base: "base".into(),
        plan_checker: Digest::of("plan checker"),
        reviewer: Digest::of("reviewer"),
        challenger: Digest::of("challenger"),
        arbiter: Digest::of("arbiter"),
        checks: BTreeMap::from([
            check("unit", Trigger::PostImplementation, true),
            check("lint", Trigger::PreMerge, true),
        ]),
        environment: Digest::of("environment"),
        blocking_severity: Severity::High,
        approval_policy: Digest::of("policy"),
        real_runtime: false,
        limits: Limits::default(),
    }
}

fn first_attempt(fault: &str) -> Run {
    let mut c = Case::new(fault);
    let o = c.run(None);
    let end = classify(o.ending, o.read.answer, false, "").unwrap_err();
    let mut run = Run::new("run", "task", process());
    let Next::Run(work) = run.next() else {
        panic!("no first attempt")
    };
    run.apply("run", Event::Started(work.clone())).unwrap();
    run.apply(
        "run",
        Event::Finished {
            attempt: work.attempt,
            end,
            flags: o.read.flags,
        },
    )
    .unwrap();
    run
}

#[test]
fn a_failed_read_pauses_without_retry() {
    let run = first_attempt("denied");
    assert!(matches!(run.status(), Status::Paused { .. }));
    assert_eq!(run.counters().failures_in_a_row, 0);
    assert!(!matches!(run.next(), Next::Run(_)));
}

#[test]
fn an_omitted_read_is_retried() {
    let first = Run::new("run", "task", process());
    let Next::Run(before) = first.next() else {
        panic!("no first attempt")
    };
    let run = first_attempt("unread");
    assert_eq!(*run.status(), Status::Running);
    assert_eq!(run.counters().failures_in_a_row, 1);
    let Next::Run(work) = run.next() else {
        panic!("no retry")
    };
    assert_eq!((work.stage, work.attempt), (before.stage, 2));
}
