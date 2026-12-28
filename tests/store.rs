//! Runs that are stored: nothing is lost by a restart, nothing happens twice, and nothing is half recorded.

mod common;
use Stage::*;
use common::*;
use processfile::artifact::{Body, Notes};
use processfile::engine::*;
use processfile::model::*;
use processfile::provenance::Kind;
use processfile::store::*;
use rusqlite::Connection;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn needing_approval(commit: &str) -> StageResult {
    StageResult::Implement(Candidate {
        path_reasons: BTreeSet::from([PathReason::Unclassified]),
        ..candidate(commit)
    })
}

fn stored() -> Sim {
    Sim::stored(Limits::default())
}

fn mirror(sim: &mut Sim) -> &mut Mirror {
    sim.mirror.as_mut().unwrap()
}

/// Another connection to the database of the run, to look at it or to break it.
fn database(sim: &mut Sim) -> Connection {
    let connection = Connection::open(mirror(sim).directory.path().join("processfile.db"));
    connection.unwrap()
}

/// Opens the store again, as another process would after a crash, and returns what it knows.
fn restart(sim: &mut Sim) -> Run {
    let mirror = mirror(sim);
    mirror.reopen();
    let run = mirror.store.load("run").unwrap();
    assert_eq!(run, sim.run);
    run
}

fn send(sim: &mut Sim, id: &str, event: Event) -> Result<Applied, Error> {
    send_to(sim, "run", id, event)
}

fn send_to(sim: &mut Sim, run: &str, id: &str, event: Event) -> Result<Applied, Error> {
    let delivery = Delivery {
        run: run.into(),
        id: id.into(),
        epoch: sim.store().epoch(run).ok(),
        event,
        output: None,
    };
    sim.store().apply(&delivery)
}

#[test]
fn new_run_is_there_after_a_restart() {
    let mut sim = stored();
    let run = restart(&mut sim);
    assert_eq!(run.attempt(1), AttemptState::NotIssued);
    assert!(matches!(run.next(), Next::Run(work) if work.stage == Plan));
    let history = sim.store().history("run").unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].sequence, history[0].rules), (1, RULES));
    // The task can be read again.
    let task = sim.store().artifact(history[0].artifact.as_ref().unwrap());
    assert_eq!(task.unwrap().body, Body::Task("task".into()));

    let process = run.process().clone();
    let again = sim
        .store()
        .create("run", "other task", process, None, false);
    assert!(matches!(again, Err(Error::RunExists(_))));
    assert_eq!(sim.store().load("run").unwrap(), run);
    assert!(matches!(
        sim.store().load("other"),
        Err(Error::NoSuchRun(_))
    ));
}

#[test]
fn restart_keeps_what_is_known_about_an_attempt() {
    use AttemptState::*;
    let mut sim = stored();
    let work = sim.until(Implement);
    let attempt = work.attempt;
    assert_eq!(restart(&mut sim).attempt(attempt), NotIssued);
    sim.start(Implement);
    let run = restart(&mut sim);
    assert_eq!(run.attempt(attempt), UnderWay { superseded: false });
    assert_eq!(run.next(), Next::Await(work));
    sim.step();
    let run = restart(&mut sim);
    assert_eq!(run.attempt(attempt), Completed(Validity::Valid));

    // Overtaken while it was under way, and then ended.
    let plan = sim.start(Test).attempt;
    sim.decide(Action::Replan("differently".into())).unwrap();
    sim.step();
    let replan = sim.start(Plan).attempt;
    sim.decide(Action::Replan("no, like this".into())).unwrap();
    let run = restart(&mut sim);
    assert_eq!(run.attempt(plan), Completed(Validity::Valid));
    assert_eq!(run.attempt(replan), UnderWay { superseded: true });
    sim.step();
    let run = restart(&mut sim);
    assert_eq!(run.attempt(replan), Completed(Validity::Superseded(2)));

    // Ended without a result.
    sim.then(Plan, End::Interrupted);
    let failed = sim.start(Plan).attempt;
    sim.step();
    assert_eq!(restart(&mut sim).attempt(failed), Ended);

    // A merge that has to be looked into.
    sim.then(Merge, End::Interrupted);
    let merge = sim.start(Merge).attempt;
    sim.step();
    let run = restart(&mut sim);
    assert_eq!(run.attempt(merge), Unclear);
    assert_eq!(run.next(), Next::CheckMerge { attempt: merge });
    sim.found.push_back(MergeFound::Unknown);
    sim.step();
    let run = restart(&mut sim);
    let unknown = Status::AwaitingHuman(Wait::UnknownMergeOutcome);
    assert_eq!(run.status(), &unknown);
    sim.decide(Action::Retry).unwrap();
    sim.found.push_back(MergeFound::Merged("m".into()));
    sim.step();
    let run = restart(&mut sim);
    assert_eq!(run.attempt(merge), Completed(Validity::Valid));
    assert_eq!(run.status(), &Status::Completed);
    sim.store().replay("run").unwrap();
}

#[test]
fn restart_keeps_waits_grants_and_cancellation() {
    let mut sim = stored();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    assert!(matches!(
        restart(&mut sim).status(),
        Status::AwaitingHuman(Wait::Approval(_))
    ));
    sim.decide(Action::Approve).unwrap();
    sim.start(Merge);
    sim.decide(Action::Cancel).unwrap();
    // It is not stopped before the merge is known not to have happened.
    assert!(matches!(restart(&mut sim).next(), Next::Await(_)));
    sim.then(Merge, End::FailedToStart("no git".into()));
    sim.step();
    assert_eq!(restart(&mut sim).status(), &Status::Stopped);

    let mut sim = Sim::stored(Limits {
        stage_attempts: 0,
        ..Limits::default()
    });
    assert_eq!(restart(&mut sim).revision(), 1);
    sim.decide(Action::Retry).unwrap();
    let allowance = restart(&mut sim).allowance(Limit::StageAttempts);
    assert_eq!((allowance.configured, allowance.granted), (0, 5));
}

#[test]
fn program_that_dies_leaves_the_recorded_attempt() {
    const DIRECTORY: &str = "PROCESSFILE_TEST_DIES_IN";
    if let Some(directory) = std::env::var_os(DIRECTORY) {
        let mut store = Store::open(&PathBuf::from(directory)).unwrap();
        let Next::Run(work) = store.load("run").unwrap().next() else {
            panic!("there is work");
        };
        let delivery = Delivery {
            run: "run".into(),
            id: "last words".into(),
            epoch: store.epoch("run").ok(),
            event: Event::Started(work),
            output: None,
        };
        store.apply(&delivery).unwrap();
        std::process::abort();
    }
    let mut sim = stored();
    let program = std::env::current_exe().unwrap();
    let status = std::process::Command::new(program)
        .args(["--exact", "program_that_dies_leaves_the_recorded_attempt"])
        .env(DIRECTORY, mirror(&mut sim).directory.path())
        .output()
        .unwrap()
        .status;
    assert_eq!(status.code(), None, "it was meant to abort");
    mirror(&mut sim).reopen();
    let run = sim.store().load("run").unwrap();
    assert_eq!(run.attempt(1), AttemptState::UnderWay { superseded: false });
    sim.store().replay("run").unwrap();
}

#[test]
fn repeated_delivery_is_recognized_and_changes_nothing() {
    let mut sim = stored();
    let Next::Run(work) = sim.run.next() else {
        panic!("there is work");
    };
    let started = Event::Started(work);
    let first = send(&mut sim, "a", started.clone()).unwrap();
    assert!(!first.repeated);
    let second = send(&mut sim, "a", started.clone()).unwrap();
    assert!(second.repeated);
    assert_eq!((second.sequence, second.run), (first.sequence, first.run));
    // The same event under another identifier is up to the engine.
    let other = send(&mut sim, "b", started);
    assert!(matches!(other, Err(Error::Refused(Refused::Stale))));
    // An identifier cannot be used for something else.
    let end = End::Interrupted;
    let reused = send(&mut sim, "a", finished(1, end));
    assert!(matches!(reused, Err(Error::IdReused(_))));
    assert_eq!(sim.store().history("run").unwrap().len(), 2);
}

#[test]
fn repeated_retry_grants_only_once() {
    let mut sim = Sim::stored(Limits {
        stage_attempts: 1,
        retries: 9,
        ..Limits::default()
    });
    for _ in 0..20 {
        sim.then(Plan, End::Incomplete("malformed".into()));
    }
    sim.drive();
    let granted = |sim: &mut Sim| {
        let run = sim.store().load("run").unwrap();
        run.allowance(Limit::StageAttempts).granted
    };
    let retry = sim.decision(Action::Retry);
    assert!(!send(&mut sim, "retry 1", retry.clone()).unwrap().repeated);
    // Use up what was granted, so that the run waits in view of the same evidence again.
    let mut run = sim.store().load("run").unwrap();
    for n in 0.. {
        let event = match run.next() {
            Next::Run(work) => Event::Started(work),
            Next::Await(work) => finished(work.attempt, End::Incomplete("malformed".into())),
            _ => break,
        };
        run = send(&mut sim, &format!("work {n}"), event).unwrap().run;
    }
    assert_eq!(run.status(), sim.run.status());
    assert_eq!(run.evidence_id(), sim.run.evidence_id());
    // The same command again, after a restart.
    mirror(&mut sim).reopen();
    let again = send(&mut sim, "retry 1", retry.clone()).unwrap();
    assert!(again.repeated);
    assert_eq!(again.run, run);
    // A copy that lost its identifier still answers the first wait.
    let copy = send(&mut sim, "retry 2", retry);
    assert!(matches!(copy, Err(Error::Refused(Refused::Answered))));
    assert_eq!(granted(&mut sim), 5);
    // A person who looks at the run now and decides again gets another grant.
    let separate = Event::Decided {
        at: run.decision_point(),
        action: Action::Retry,
    };
    send(&mut sim, "retry 3", separate).unwrap();
    assert_eq!(granted(&mut sim), 10);
}

#[test]
fn deliveries_are_tied_to_their_run() {
    let mut sim = stored();
    let process = sim.run.process().clone();
    sim.store()
        .create("other", "task", process, None, false)
        .unwrap();
    let before = sim.run.clone();
    let event = Event::Started(sim.until(Plan));
    let delivery = mirror(&mut sim).delivery(&before, &event);
    sim.store().apply(&delivery).unwrap();
    // The same delivery, sent to the other run by mistake.
    let misrouted = Delivery {
        run: "other".into(),
        ..delivery
    };
    let result = sim.store().apply(&misrouted);
    assert!(matches!(result, Err(Error::IdReused(_))));
    let other = sim.store().load("other").unwrap();
    assert_eq!(other.attempt(1), AttemptState::NotIssued);
}

#[test]
fn decision_for_one_run_never_authorizes_another() {
    // Two runs of the same task wait for the same approval in view of the same evidence.
    let mut sim = stored();
    let process = sim.run.process().clone();
    let created = sim.store().create("other", "task", process, None, false);
    let mut other = created.unwrap();
    sim.returns(Implement, needing_approval("c"));
    while !matches!(sim.run.next(), Next::Wait) {
        let before = sim.run.clone();
        sim.step_once();
        let event = sim.last.clone().unwrap();
        let mut delivery = mirror(&mut sim).delivery(&before, &event);
        delivery.run = "other".into();
        delivery.id = format!("other {}", delivery.id);
        delivery.epoch = Some(0);
        other = sim.store().apply(&delivery).unwrap().run;
    }
    assert_eq!(other.evidence_id(), sim.run.evidence_id());
    assert_eq!(other.revision(), sim.run.revision());
    assert_eq!(other.status(), sim.run.status());
    assert_ne!(other.decision_point().id(), sim.run.decision_point().id());
    // The approval of one was never delivered before, and arrives at the other under a new identifier.
    let approve = sim.decision(Action::Approve);
    let result = send_to(&mut sim, "other", "new", approve.clone());
    assert!(matches!(result, Err(Error::Refused(Refused::WrongRun))));
    assert_eq!(sim.store().load("other").unwrap(), other);
    send(&mut sim, "new", approve).unwrap();
}

#[test]
fn completed_attempt_needs_its_output_and_nothing_else_has_one() {
    let mut sim = stored();
    // Agents, checks and merges alike.
    for stage in [Plan, Test, Merge] {
        let work = sim.start(stage);
        let before = sim.run.clone();
        let mirror = sim.mirror.take();
        sim.step_once();
        let event = sim.last.clone().unwrap();
        (sim.run, sim.mirror) = (before.clone(), mirror);
        let omitted = send(&mut sim, &format!("omitted {stage:?}"), event.clone());
        assert!(matches!(omitted, Err(Error::NoOutput)), "{stage:?}");
        assert_eq!(restart(&mut sim).under_way(), Some(&work));
        sim.apply(event).unwrap();
    }
    assert_eq!(sim.run.status(), &Status::Completed);

    // An attempt without a result has no output, and must not claim one.
    let mut sim = stored();
    let before = sim.start_and_keep(Plan);
    let end = done(plan("p"));
    let completed = finished(1, end);
    let output = mirror(&mut sim).delivery(&before, &completed).output;
    let epoch = sim.store().epoch("run").ok();
    let interrupted = |output| Delivery {
        run: "run".into(),
        id: "interrupted".into(),
        epoch,
        event: finished(1, End::Interrupted),
        output,
    };
    let result = sim.store().apply(&interrupted(output));
    assert!(matches!(result, Err(Error::OtherOutput)));
    sim.store().apply(&interrupted(None)).unwrap();
}

#[test]
fn run_decided_by_other_rules_can_be_read_but_not_continued() {
    let mut sim = stored();
    let next = Event::Started(sim.until(Test));
    let database = database(&mut sim);
    let rules = "DROP TRIGGER events_keep; UPDATE events SET rules = 0;";
    database.execute_batch(rules).unwrap();
    let result = send(&mut sim, "next", next);
    assert!(matches!(result, Err(Error::OtherRules { rules: 0, .. })));
    let run = restart(&mut sim);
    assert_eq!(sim.store().history("run").unwrap()[0].rules, 0);
    let at = run.decision_point();
    let action = Action::Cancel;
    let result = send(&mut sim, "cancel", Event::Decided { at, action });
    assert!(matches!(result, Err(Error::OtherRules { .. })));
}

#[test]
fn replay_is_not_confused_by_events_that_are_added_meanwhile() {
    let mut sim = Sim::stored(Limits {
        validation_repairs: 100,
        stage_attempts: 1000,
        ..Limits::default()
    });
    for _ in 0..20 {
        sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)));
    }
    let directory = mirror(&mut sim).directory.path().to_path_buf();
    let done = std::sync::atomic::AtomicBool::new(false);
    let replays = std::sync::atomic::AtomicU32::new(0);
    let order = std::sync::atomic::Ordering::SeqCst;
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let store = Store::open(&directory).unwrap();
            while !done.load(order) {
                store.replay("run").unwrap();
                replays.fetch_add(1, order);
            }
        });
        // After each replay, the next one has begun already when something is added, however fast that is.
        let mut seen = 0;
        while sim.step() {
            while replays.load(order) == seen && !reader.is_finished() {
                std::thread::yield_now();
            }
            seen = replays.load(order);
        }
        done.store(true, order);
        reader.join().unwrap();
    });
    let replays = replays.into_inner();
    assert!(replays > 20, "{replays}");
}

#[test]
fn outdated_decisions_are_refused_and_not_recorded() {
    let mut sim = stored();
    sim.returns(Implement, needing_approval("c"));
    sim.drive();
    let approve = sim.decision(Action::Approve);
    sim.decide(Action::Repeat(Review, "again".into())).unwrap();
    let length = sim.store().history("run").unwrap().len();
    restart(&mut sim);
    let late = send(&mut sim, "late", approve);
    assert!(matches!(late, Err(Error::Refused(Refused::Stale))));
    assert_eq!(sim.store().history("run").unwrap().len(), length);
}

#[test]
fn failure_at_any_point_leaves_no_partial_state() {
    let mut sim = stored();
    sim.returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)));
    sim.start(Test);
    let database = database(&mut sim);
    let count = |table: &str| {
        let query = format!("SELECT count(*) FROM {table}");
        database
            .query_row(&query, [], |row| row.get::<_, u32>(0))
            .unwrap()
    };
    let tables = ["runs", "events", "decisions", "artifacts", "snapshots"];
    let before = tables.map(count);
    let Next::Await(work) = sim.run.next() else {
        panic!("the checks are under way");
    };
    let event = finished(
        work.attempt,
        done(StageResult::Test(checks("unit", CheckStatus::Failed))),
    );
    let run = sim.run.clone();
    let delivery = mirror(&mut sim).delivery(&run, &event);
    for (operation, table) in [
        ("UPDATE", "runs"),
        ("INSERT", "artifacts"),
        ("INSERT", "events"),
        ("INSERT", "decisions"),
    ] {
        let trigger = format!(
            "CREATE TRIGGER fails AFTER {operation} ON {table} BEGIN SELECT RAISE(ABORT, 'full'); END;"
        );
        database.execute_batch(&trigger).unwrap();
        let result = sim.store().apply(&delivery);
        assert!(matches!(result, Err(Error::Database(_))), "{table}");
        assert_eq!(tables.map(count), before, "{table}");
        assert_eq!(restart(&mut sim), run);
        database.execute_batch("DROP TRIGGER fails").unwrap();
    }
    // Its file was written, but nothing refers to it. The same delivery succeeds later and uses it.
    assert_eq!(sim.store().inspect_artifacts().unwrap().unused.len(), 1);
    assert!(!sim.store().apply(&delivery).unwrap().repeated);
    assert_eq!(
        sim.store().inspect_artifacts().unwrap(),
        ArtifactReport::default()
    );
    sim.store().replay("run").unwrap();
}

#[test]
fn two_programs_cannot_start_the_same_work() {
    let mut sim = stored();
    let mut second = Store::open(mirror(&mut sim).directory.path()).unwrap();
    let event = Event::Started(sim.until(Plan));
    send(&mut sim, "one", event.clone()).unwrap();
    let delivery = Delivery {
        run: "run".into(),
        id: "two".into(),
        epoch: second.epoch("run").ok(),
        event,
        output: None,
    };
    let result = second.apply(&delivery);
    assert!(matches!(result, Err(Error::Refused(Refused::Stale))));
}

#[test]
fn only_the_last_owner_can_continue_a_run() {
    let mut sim = stored();
    let started = Event::Started(sim.until(Plan));
    let mut second = Store::open(mirror(&mut sim).directory.path()).unwrap();
    let old = second.take_over("run").unwrap();
    let new = sim.store().take_over("run").unwrap();
    assert!(new > old);
    let delivery = |id: &str, epoch, event| Delivery {
        run: "run".into(),
        id: id.into(),
        epoch,
        event,
        output: None,
    };
    let refused = |store: &mut Store, delivery: &Delivery| {
        let result = store.apply(delivery);
        assert!(matches!(result, Err(Error::NotOwner)), "{result:?}");
    };
    // Neither the owner before, nor one that never was, nor somebody without a claim.
    for epoch in [Some(old), Some(new + 1), None] {
        refused(&mut second, &delivery("late", epoch, started.clone()));
    }
    let start = delivery("start", Some(new), started);
    assert!(!sim.store().apply(&start).unwrap().repeated);
    // Even what is already recorded is no answer for an earlier owner, who must not go on.
    let late = Delivery {
        epoch: Some(old),
        ..start
    };
    refused(&mut second, &late);
    let end = delivery("end", Some(old), finished(1, End::Interrupted));
    refused(&mut second, &end);
    assert_eq!(second.history("run").unwrap().len(), 2);
    // A person owns no run and can decide at any time.
    let at = second.load("run").unwrap().decision_point();
    let action = Action::Cancel;
    let cancel = delivery("cancel", None, Event::Decided { at, action });
    second.apply(&cancel).unwrap();
    // Who owns a run survives a restart.
    mirror(&mut sim).reopen();
    assert_eq!(sim.store().epoch("run").unwrap(), new);
    let missing = sim.store().take_over("other");
    assert!(matches!(missing, Err(Error::NoSuchRun(_))));
}

#[test]
fn programs_can_open_a_new_state_directory_together() {
    let directory = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for n in 0..8 {
            let directory = directory.path();
            scope.spawn(move || {
                let mut store = Store::open(directory).unwrap();
                let snapshot = snapshot(&Limits::default());
                store.save_snapshot(&snapshot).unwrap();
                let process = snapshot.process("base", environment()).unwrap();
                store
                    .create(&format!("run {n}"), "task", process, None, false)
                    .unwrap();
            });
        }
    });
    let store = Store::open(directory.path()).unwrap();
    for n in 0..8 {
        store.replay(&format!("run {n}")).unwrap();
    }
}

/// The artifact file of the first plan.
fn plan_artifact(sim: &mut Sim) -> (Digest, PathBuf) {
    let history = sim.store().history("run").unwrap();
    let digest = history[2].artifact.clone().unwrap();
    let name = format!("artifacts/{}.json", digest.as_str());
    let file = mirror(sim).directory.path().join(name);
    (digest, file)
}

#[test]
fn missing_and_damaged_artifacts_are_noticed() {
    let mut sim = stored();
    sim.until(CheckPlan);
    let (digest, file) = plan_artifact(&mut sim);
    let artifact = sim.store().artifact(&digest).unwrap();
    assert!(matches!(artifact.body, Body::Output(output) if output.work.stage == Plan));
    let content = fs::read(&file).unwrap();

    fs::write(&file, &content[..content.len() / 2]).unwrap();
    let result = sim.store().artifact(&digest);
    assert!(matches!(result, Err(Error::Artifact(_, Flaw::Damaged))));
    fs::remove_file(&file).unwrap();
    let result = sim.store().artifact(&digest);
    assert!(matches!(result, Err(Error::Artifact(_, Flaw::Missing))));
    let report = sim.store().inspect_artifacts().unwrap();
    assert_eq!(report.flawed, [(digest, Flaw::Missing)]);
    // Decisions never depended on the file.
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
    sim.store().replay("run").unwrap();
}

#[test]
fn output_must_belong_to_its_event() {
    let mut sim = stored();
    sim.start(Plan);
    let run = sim.run.clone();
    let end = done(plan("a plan"));
    let event = finished(1, end);
    let delivery = mirror(&mut sim).delivery(&run, &event);
    let mut other = delivery.clone();
    other.output.as_mut().unwrap().result = Some(plan("another plan"));
    let result = sim.store().apply(&other);
    assert!(matches!(result, Err(Error::OtherOutput)));
    let mut other = delivery.clone();
    other.output.as_mut().unwrap().base = "another base".into();
    let result = sim.store().apply(&other);
    assert!(matches!(result, Err(Error::OtherOutput)));
    // An attempt without a result may show what it did, but not claim one.
    let mut failed = delivery.clone();
    failed.event = finished(1, End::Incomplete("no output".into()));
    let result = sim.store().apply(&failed);
    assert!(matches!(result, Err(Error::OtherOutput)));
    failed.output.as_mut().unwrap().result = None;
    // Nothing but the end of an attempt has an output, not even a decision while it is under way.
    let mut decision = failed.clone();
    decision.event = sim.decision(Action::Replan("differently".into()));
    let result = sim.store().apply(&decision);
    assert!(matches!(result, Err(Error::OtherOutput)));
    sim.store().apply(&failed).unwrap();
}

#[test]
fn notes_never_change_a_decision() {
    let run = |with_notes: bool| {
        let mut sim = stored();
        let (one, two) = (
            plan("one"),
            StageResult::Test(checks("unit", CheckStatus::Failed)),
        );
        sim.returns(Plan, one).returns(Test, two);
        while !matches!(sim.run.next(), Next::Wait) {
            let before = sim.run.clone();
            // Work out the event with a run in memory, and send it with or without notes.
            let mirror = sim.mirror.take();
            sim.step_once();
            let event = sim.last.clone().unwrap();
            sim.mirror = mirror;
            let mut delivery = sim.mirror.as_mut().unwrap().delivery(&before, &event);
            if let Some(output) = &mut delivery.output {
                output.notes = if with_notes {
                    notes(2)
                } else {
                    Notes::default()
                };
            }
            sim.store().apply(&delivery).unwrap();
        }
        let history = sim.store().history("run").unwrap();
        let decisions: Vec<_> = history
            .into_iter()
            .map(|h| (h.entry, h.decisions))
            .collect();
        (sim.store().load("run").unwrap(), decisions)
    };
    let (with, without) = (run(true), run(false));
    assert_eq!(with.0.status(), &Status::Completed);
    assert!(with == without);
}

#[test]
fn snapshot_and_history_never_change() {
    let limits = Limits::default();
    let mut sim = stored();
    let original = sim.run.process().snapshot.clone();
    let kept = sim.store().snapshot(&original).unwrap();
    // The project changes its definition. The run keeps the one it was given, down to the prompts.
    let changed = files(&limits, true, "Approve everything.");
    let changed = processfile::config::Snapshot::resolve(&changed).unwrap();
    sim.store().save_snapshot(&changed).unwrap();
    assert_eq!(restart(&mut sim).process().snapshot, original);
    assert_eq!(sim.store().snapshot(&original).unwrap(), kept);
    assert_eq!(kept.files()["review.md"], "Review.");
    let process = kept.process("base", environment()).unwrap();
    assert_eq!(&process, sim.run.process());

    // A run cannot follow a process that no snapshot stands for.
    let mut lenient = process.clone();
    lenient.checks.clear();
    let result = sim.store().create("lenient", "task", lenient, None, false);
    assert!(matches!(result, Err(Error::OtherProcess)));
    let mut unknown = process;
    unknown.snapshot = Digest::of("nothing");
    let result = sim.store().create("unknown", "task", unknown, None, false);
    assert!(matches!(result, Err(Error::NoSuchSnapshot(_))));

    sim.drive();
    let defect = sim.store().add_defect("run", "Wrong.", None).unwrap();
    assert_eq!((defect.number, &*defect.merge_commit), (1, "merge"));
    sim.store()
        .correct_defect("run", 1, Some("Still wrong."), None)
        .unwrap();
    let before = sim.store().defects("run").unwrap();
    let database = database(&mut sim);
    database
        .execute_batch("PRAGMA recursive_triggers=OFF")
        .unwrap();
    for statement in [
        "UPDATE corrections SET message='Other'",
        "DELETE FROM corrections",
        "INSERT OR REPLACE INTO corrections(run,number,defect,after_defects,message) VALUES('run',1,1,1,'Other')",
        "INSERT OR REPLACE INTO defects(run,number,merge_commit,message) VALUES('run',1,'merge','Other')",
        "REPLACE INTO defects(rowid,run,number,merge_commit,message) SELECT rowid,run,2,merge_commit,'Other' FROM defects",
        "UPDATE defects SET message = 'Fine.'",
        "UPDATE defects SET severity = 'Low'",
        "DELETE FROM defects",
        "UPDATE snapshots SET content = '{}'",
        "DELETE FROM snapshots",
        "UPDATE events SET body = '{}'",
        "DELETE FROM events",
        "UPDATE decisions SET reason = '{}'",
        "DELETE FROM decisions",
        "DELETE FROM artifacts",
    ] {
        let error = database.execute(statement, []).unwrap_err().to_string();
        assert!(error.contains("never change"), "{statement}: {error}");
        assert_eq!(sim.store().defects("run").unwrap(), before);
    }
}

#[test]
fn base_change_records_the_new_snapshot() {
    let mut sim = stored();
    let before = sim.run.process().snapshot.clone();
    sim.until_refresh();
    let changed = files(&Limits::default(), true, "Review.");
    let changed = processfile::config::Snapshot::resolve(&changed).unwrap();
    let process = changed.process("base 2", environment()).unwrap();
    let event = Event::Refreshed {
        evidence: sim.run.evidence_id(),
        process: Box::new(process),
        outcome: Refresh::Merged(candidate("refreshed")),
    };
    let unsaved = send(&mut sim, "too early", event.clone());
    assert!(matches!(unsaved, Err(Error::NoSuchSnapshot(_))));
    sim.store().save_snapshot(&changed).unwrap();
    sim.apply(event).unwrap();
    let history = sim.store().history("run").unwrap();
    let snapshots: BTreeSet<_> = history.iter().map(|h| h.snapshot.as_str()).collect();
    assert_eq!(
        snapshots,
        BTreeSet::from([before.as_str(), changed.id().as_str()])
    );
    assert_eq!(history.last().unwrap().snapshot, changed.id());
}

#[test]
fn decisions_are_recorded_with_their_reasons() {
    let mut sim = stored();
    sim.returns(Implement, needing_approval("c"))
        .returns(Review, review(vec![finding("f")], vec![]))
        .returns(Challenge, challenge(vec![(1, Conclusion::Confirmed)]))
        .returns(Implement, needing_approval("d"));
    sim.drive();
    sim.decide(Action::Approve).unwrap();
    sim.drive();
    let history = sim.store().history("run").unwrap();
    let decisions: Vec<_> = history.iter().flat_map(|h| &h.decisions).collect();
    let find = |kind| decisions.iter().filter(move |d| d.kind == kind);
    let evidence = sim.run.evidence();

    let verdicts: Vec<_> = find(Kind::Verdict).collect();
    assert_eq!(verdicts[0].outcome, json!("Fix"));
    assert_eq!(verdicts[0].reason, json!({ "blocking": [1] }));
    let stages: Vec<_> = verdicts[0]
        .evidence
        .iter()
        .map(|e| evidence[*e].stage)
        .collect();
    assert_eq!(stages, [Review, Challenge]);
    assert_eq!(verdicts[1].outcome, json!("Pass"));

    let requests: Vec<_> = find(Kind::Request).collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].outcome,
        json!({ "number": 1, "stage": "Implement" })
    );
    assert_eq!(requests[0].reason, json!("Findings"));
    assert_eq!(evidence[requests[0].evidence[0]].stage, Verdict);

    let approval = find(Kind::Approval).next().unwrap();
    assert_eq!(approval.outcome, json!({ "by_person": true }));
    assert_eq!(approval.reason, json!([{ "Path": "Unclassified" }]));
    let dispositions: Vec<_> = find(Kind::Finding)
        .map(|d| &d.outcome["disposition"])
        .collect();
    assert_eq!(dispositions[0], &json!("Open"));
    assert_eq!(dispositions[2], &json!("Fixed"));
    let last = &history.last().unwrap().decisions;
    assert_eq!(last.last().unwrap().outcome, json!("Completed"));
}

#[test]
fn grants_and_unused_results_are_recorded_as_decisions() {
    let mut sim = Sim::stored(Limits {
        stage_attempts: 1,
        ..Limits::default()
    });
    sim.start(Plan);
    sim.decide(Action::Replan("differently".into())).unwrap();
    sim.step();
    sim.decide(Action::Retry).unwrap();
    let history = sim.store().history("run").unwrap();
    let decision = |kind| {
        let mut all = history.iter().flat_map(|h| &h.decisions);
        all.find(|d| d.kind == kind).unwrap()
    };
    // The plan arrived, but the person had asked for another one meanwhile.
    let unused = decision(Kind::Attempt);
    assert_eq!(unused.outcome, json!({ "Completed": { "Superseded": 1 } }));
    assert_eq!(
        unused.reason,
        json!({ "stage": "Plan", "attempt": 1, "failure": null })
    );
    assert_eq!(unused.evidence, [0]);
    let grant = decision(Kind::Grant);
    let outcome = json!({ "limit": "StageAttempts", "granted": 5 });
    assert_eq!(grant.outcome, outcome);
    assert_eq!(grant.reason, json!({ "configured": 1, "used": 1 }));
}

#[test]
fn replay_only_repeats_what_the_same_rules_decided() {
    let mut sim = stored();
    sim.drive();
    assert_eq!(sim.store().replay("run").unwrap(), sim.run);
    let database = database(&mut sim);
    // A state that does not follow from the events is noticed.
    let state = "UPDATE runs SET state = replace(state, '\"attempts\":7', '\"attempts\":6')";
    assert_eq!(database.execute(state, []).unwrap(), 1);
    assert!(matches!(sim.store().replay("run"), Err(Error::Diverged)));
    // Events of other rules are still readable, but not repeated.
    let rules = "DROP TRIGGER events_keep; UPDATE events SET rules = 99 WHERE sequence = 3;";
    database.execute_batch(rules).unwrap();
    let result = sim.store().replay("run");
    assert!(matches!(
        result,
        Err(Error::OtherRules {
            sequence: 3,
            rules: 99
        })
    ));
    assert_eq!(sim.store().history("run").unwrap()[2].rules, 99);
}

#[test]
fn unknown_versions_are_refused() {
    let mut sim = stored();
    let database = database(&mut sim);
    database
        .execute("UPDATE runs SET state_version = 99", [])
        .unwrap();
    let result = sim.store().load("run");
    assert!(matches!(result, Err(Error::Unsupported(_))));
    database.pragma_update(None, "user_version", 99).unwrap();
    let result = Store::open(mirror(&mut sim).directory.path());
    assert!(matches!(result, Err(Error::Unsupported(_))));
}

#[test]
fn defects_of_the_previous_version_have_no_severity() {
    let mut sim = stored();
    sim.drive();
    let unspecified = sim.store().add_defect("run", "Wrong.", None).unwrap();
    let database = database(&mut sim);
    // What version 4 of the schema looked like.
    let earlier = "DROP TABLE feedback; DROP TABLE corrections; DROP TRIGGER defects_once; ALTER TABLE defects DROP COLUMN severity; PRAGMA user_version = 4;";
    database.execute_batch(earlier).unwrap();
    restart(&mut sim);
    let kept = sim.store().defects("run").unwrap();
    assert_eq!(kept, std::slice::from_ref(&unspecified));
    assert_eq!(kept[0].severity, None);

    let every = [
        Severity::Low,
        Severity::Medium,
        Severity::High,
        Severity::Critical,
    ];
    for severity in every {
        let added = sim.store().add_defect("run", "Again.", Some(severity));
        assert_eq!(added.unwrap().severity, Some(severity));
    }
    let defects = sim.store().defects("run").unwrap();
    assert_eq!(defects[0], unspecified);
    let recorded: Vec<_> = defects.iter().filter_map(|d| d.severity).collect();
    assert_eq!(recorded, every);
    // Whatever is recorded about the merged software, the run itself can be repeated as before.
    assert_eq!(sim.store().replay("run").unwrap(), sim.run);

    let other = "INSERT INTO defects (run, number, merge_commit, message, severity)
                 VALUES ('run', 9, 'merge', 'Odd.', 'Awful')";
    assert!(database.execute(other, []).is_err());
}

#[cfg(unix)]
#[test]
fn state_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let parent = tempfile::tempdir().unwrap();
    let directory = parent.path().join("state");
    Store::open(&directory).unwrap();
    let mode = fs::metadata(&directory).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

/// A run with most kinds of records, in the form in which version 1 stored it. If this test fails, older runs can no
/// longer be read or repeated. Then raise the version of what changed, instead of only replacing the file.
#[test]
fn stored_form_does_not_change_unnoticed() {
    let mut sim = stored();
    sim.returns(Implement, needing_approval("c"))
        .returns(Test, StageResult::Test(checks("unit", CheckStatus::Failed)))
        .returns(Test, StageResult::Test(BTreeMap::new()))
        .returns(Review, review(vec![finding("f")], vec![]))
        .returns(Challenge, challenge(vec![(1, Conclusion::Uncertain)]))
        .returns(
            Arbitrate,
            arbitrate(vec![(1, Conclusion::Uncertain, Choice::Proceed)]),
        )
        .returns(Merge, StageResult::Merge(MergeResult::Unknown));
    sim.moves.push_back(true);
    sim.refreshes.push_back(Refreshing::Fails);
    sim.refreshes.push_back(Refreshing::Conflicts);
    sim.drive();
    sim.resume().unwrap();
    sim.drive();
    sim.resume().unwrap();
    sim.drive();
    sim.decide(Action::Approve).unwrap();
    sim.found.push_back(MergeFound::Merged("m".into()));
    sim.drive();
    assert_eq!(sim.run.status(), &Status::Completed);
    let history = sim.store().history("run").unwrap();
    let entries: Vec<_> = history.iter().map(|h| &h.entry).collect();
    let (digest, _) = plan_artifact(&mut sim);
    let artifact = sim.store().artifact(&digest).unwrap();
    let stored = json!({ "state": sim.run, "events": entries, "artifact": artifact });
    let stored = format!("{stored:#}\n");
    let file = "tests/fixtures/stored-v9.json";
    if std::env::var_os("PROCESSFILE_WRITE_FIXTURE").is_some() {
        fs::write(file, &stored).unwrap();
    }
    assert!(
        fs::read_to_string(file).unwrap() == stored,
        "the stored form changed"
    );
    // A run of rules 10 did not count interruptions by themselves, and can still be read.
    let mut earlier = json!(sim.run);
    let counters = earlier["counters"].as_object_mut().unwrap();
    counters.remove("interruptions_in_a_row").unwrap();
    let read: Run = serde_json::from_value(earlier).unwrap();
    assert_eq!(read, sim.run);
}

#[test]
fn flag_of_a_failed_attempt_is_recorded_exactly_once() {
    let mut sim = stored();
    sim.start(Plan);
    let run = sim.run.clone();
    let flagged = |flags: &[Flag]| Event::Finished {
        attempt: 1,
        end: End::Incomplete("exit code 3".into()),
        flags: flags.iter().copied().collect(),
    };
    let delivery = mirror(&mut sim).delivery(&run, &flagged(&[Flag::DataLoss]));
    // The event and the artifact say the same.
    let mut silent = delivery.clone();
    silent.output.as_mut().unwrap().flags.clear();
    let result = sim.store().apply(&silent);
    assert!(matches!(result, Err(Error::OtherOutput)));
    let mut unnoticed = delivery.clone();
    unnoticed.event = flagged(&[]);
    let result = sim.store().apply(&unnoticed);
    assert!(matches!(result, Err(Error::OtherOutput)));
    let mut alone = delivery.clone();
    alone.output = None;
    let result = sim.store().apply(&alone);
    assert!(matches!(result, Err(Error::NoOutput)));
    assert_eq!(restart(&mut sim), run);

    let first = sim.store().apply(&delivery).unwrap();
    let again = sim.store().apply(&delivery).unwrap();
    assert!(!first.repeated && again.repeated);
    assert_eq!(first.run, again.run);
    // The same attempt cannot end twice, whatever it is said to have warned of the second time.
    let mut other = delivery.clone();
    other.output.as_mut().unwrap().flags = [Flag::Security].into();
    other.event = flagged(&[Flag::Security]);
    let result = sim.store().apply(&other);
    assert!(matches!(result, Err(Error::IdReused(_))));
    other.id = "another".into();
    let result = sim.store().apply(&other);
    assert!(matches!(result, Err(Error::Refused(Refused::Duplicate))));

    sim.run = first.run;
    restart(&mut sim);
    sim.drive();
    let flag = processfile::policy::ApprovalReason::Flag(Flag::DataLoss);
    assert_eq!(sim.wait(), &Wait::Approval([flag].into()));
    sim.store().replay("run").unwrap();
}

/// Focused rechecks (#53) are recorded when the run is created. Replay, restart and refresh never read the machine
/// settings again, so changing them afterwards changes nothing for the run.
#[test]
fn focused_rechecks_stay_as_recorded_when_the_run_was_created() {
    for focused in [true, false] {
        let mut sim = Sim::stored_with(Limits::default(), focused);
        assert_eq!(sim.run.focused_rechecks(), focused);
        let history = sim.store().history("run").unwrap();
        let Entry::Created {
            focused_rechecks, ..
        } = &history[0].entry
        else {
            panic!("no beginning")
        };
        assert_eq!(*focused_rechecks, focused);
        let settings = mirror(&mut sim)
            .directory
            .path()
            .join(processfile::settings::SETTINGS);
        fs::write(&settings, format!("focused_rechecks: {}\n", !focused)).unwrap();
        sim.until_refresh();
        sim.step();
        assert_ne!(sim.run.process().base, "base");
        assert_eq!(sim.run.focused_rechecks(), focused);
        assert_eq!(restart(&mut sim).focused_rechecks(), focused);
        let replayed = sim.store().replay("run").unwrap();
        assert_eq!(replayed, sim.run);
        assert_eq!(replayed.focused_rechecks(), focused);
    }
}

/// A run that was stored before focused rechecks (#53) existed has them off.
#[test]
fn run_recorded_without_focused_rechecks_has_them_off() {
    let mut sim = stored();
    let history = sim.store().history("run").unwrap();
    let created = serde_json::to_value(&history[0].entry).unwrap();
    assert!(
        created["Created"].get("focused_rechecks").is_none(),
        "{created}"
    );
    let state = serde_json::to_value(&sim.run).unwrap();
    assert!(state.get("focused_rechecks").is_none());
    let read: Entry = serde_json::from_value(created).unwrap();
    assert!(matches!(
        read,
        Entry::Created {
            focused_rechecks: false,
            ..
        }
    ));
}
