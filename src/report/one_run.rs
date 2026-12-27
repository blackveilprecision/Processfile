//! A summary of one run, without replaying it under today's rules.
use super::*;
use processfile::engine::{MergeFound, MergeResult, checks_of};
use processfile::model::{CheckStatus, Digest, Process};
use processfile::store::Timed;

pub fn one_run(store: &Store, home: &Path, id: &str) -> Result<(), Failure> {
    let (run, history) = store.timed_history(id)?;
    let busy = executor::is_held(home, id);
    let (state, reason) = state(&run, home, busy);
    println!("Run {id}: {state}");
    if run.is_cancelled() && !matches!(run.status(), Status::Completed) {
        println!("  Reason: a person cancelled the run");
    }
    if !reason.is_empty() {
        println!("  Reason: {reason}");
    }
    if let Some(commit) = run.evidence().iter().find_map(|e| match &e.result {
        StageResult::Merge(MergeResult::Merged(commit)) => Some(commit),
        _ => None,
    }) {
        println!("  Merged as: {commit}");
    } else if let Some(work) = run
        .unclear_merge()
        .or_else(|| run.under_way().filter(|w| w.stage == Stage::Merge))
    {
        println!(
            "  Merge: unknown; it is not yet established whether attempt {} merged",
            work.attempt
        );
    } else {
        println!("  Merge: not merged");
    }
    let rules = other_rules(history.last().map(|(event, _)| event));
    if let Some(approval) = approval(&run, rules) {
        println!("  Approval: {}", explain_approval(approval));
    }
    let unfinished = !matches!(run.status(), Status::Completed | Status::Stopped);
    if unfinished {
        println!("  This run has not ended.");
        if !busy {
            println!("  No process works on the run.");
        }
    }
    if let Some(rules) = rules {
        println!("  Decided by other rules ({rules}).");
    }
    let (first, start) = &history[0];
    let (last, end) = history.last().unwrap();
    let scope = if unfinished {
        " so far; the run has not ended"
    } else {
        ""
    };
    println!(
        "\nTime from {} to {}: {}{scope}",
        first.recorded_at,
        last.recorded_at,
        duration(end - start)
    );
    let attempts = attempts(&history, run.failures());
    show_stages(&attempts);
    intervals(&history, "AwaitingHuman", "Waiting for a person");
    intervals(&history, "Paused", "Pauses for technical reasons");
    findings(&run);
    decisions(&history, &run);
    usage(store, &attempts);
    Ok(())
}

fn duration(ms: i64) -> String {
    let sign = if ms < 0 { "-" } else { "" };
    let ms = ms.unsigned_abs();
    let minutes = ms / 60000;
    let prefix = match minutes {
        0 => String::new(),
        1..60 => format!("{minutes}m "),
        _ => format!("{}h {}m ", minutes / 60, minutes % 60),
    };
    format!("{sign}{prefix}{}.{:03}s", ms / 1000 % 60, ms % 1000)
}

struct Attempt<'a> {
    number: u32,
    stage: Stage,
    start: &'a Timed,
    elapsed: Option<i64>,
    artifact: Option<&'a Digest>,
    outcome: String,
}

fn attempts<'a>(history: &'a [Timed], failures: &BTreeMap<u32, String>) -> Vec<Attempt<'a>> {
    let mut attempts = Vec::new();
    let mut process = None;
    for timed @ (event, time) in history {
        match &event.entry {
            Entry::Created { process: p, .. }
            | Entry::Event(Event::Refreshed { process: p, .. }) => process = Some(p.as_ref()),
            Entry::Event(Event::Started(work)) => attempts.push(Attempt {
                number: work.attempt,
                stage: work.stage,
                start: timed,
                elapsed: None,
                artifact: None,
                outcome: "under way, incomplete".into(),
            }),
            Entry::Event(Event::Finished { attempt, end, .. }) => {
                if let Some(a) = attempts.last_mut().filter(|a| a.number == *attempt) {
                    a.elapsed = Some(time - a.start.1);
                    a.artifact = event.artifact.as_ref();
                    a.outcome = outcome(a.stage, end, process.unwrap(), failures.get(attempt));
                }
            }
            Entry::Event(Event::MergeChecked { attempt, found }) => {
                if let Some(a) = attempts.last_mut().filter(|a| a.number == *attempt) {
                    let reason = a
                        .outcome
                        .strip_prefix("outcome unknown: ")
                        .unwrap_or(&a.outcome);
                    a.outcome = match found {
                        MergeFound::Unknown => continue,
                        MergeFound::Merged(_) => "succeeded".into(),
                        MergeFound::NotMerged => format!("did not succeed: not merged ({reason})"),
                        MergeFound::TargetMoved => {
                            format!("did not succeed: target moved ({reason})")
                        }
                    };
                }
            }
            _ => {}
        }
    }
    attempts
}

fn outcome(stage: Stage, end: &End, process: &Process, failure: Option<&String>) -> String {
    // A completed result can still have been rejected by the engine.
    if let (End::Completed(_), Some(failure)) = (end, failure) {
        return format!("did not succeed: {failure}");
    }
    let mut reason = executor::summary(end);
    match end {
        End::Completed(StageResult::Merge(MergeResult::Unknown))
        | End::Interrupted
        | End::Incomplete(_)
        | End::UsageLimited { .. }
            if stage == Stage::Merge =>
        {
            return format!("outcome unknown: {reason}");
        }
        End::Completed(StageResult::Test(results) | StageResult::PreMerge(results)) => {
            let mut passed = true;
            for (name, check) in checks_of(process, stage) {
                if check.required && results.get(name) != Some(&CheckStatus::Passed) {
                    passed = false;
                    if !results.contains_key(name) {
                        reason.push_str(&format!(", {name} not reported"));
                    }
                }
            }
            if passed {
                return "succeeded".into();
            }
        }
        End::Completed(StageResult::Merge(MergeResult::TargetMoved)) => {
            reason = "target moved".into()
        }
        End::Completed(StageResult::CheckPlan(objections)) => {
            return match objections.len() {
                0 => "succeeded, accepted the plan".into(),
                1 => "succeeded, rejected the plan with 1 objection".into(),
                n => format!("succeeded, rejected the plan with {n} objections"),
            };
        }
        End::Completed(_) => return "succeeded".into(),
        _ => {}
    }
    format!("did not succeed: {reason}")
}

fn show_stages(attempts: &[Attempt]) {
    println!("\nStages and attempts");
    if attempts.is_empty() {
        println!("  none");
    }
    for stage in Stage::ORDER {
        let group: Vec<_> = attempts.iter().filter(|a| a.stage == stage).collect();
        let count = group.len();
        if count == 0 {
            continue;
        }
        let mut sum = duration(group.iter().filter_map(|a| a.elapsed).sum());
        if group.iter().any(|a| a.elapsed.is_none()) {
            sum = format!("incomplete ({sum} in ended attempts)");
        }
        let plural = if count == 1 { "" } else { "s" };
        println!("  {}: {count} attempt{plural}, {sum}", stage.name());
        for a in group {
            let time = a
                .elapsed
                .map(duration)
                .unwrap_or_else(|| format!("started {}", a.start.0.recorded_at));
            println!("    attempt {}: {time}, {}", a.number, a.outcome);
        }
    }
}

fn intervals(history: &[Timed], key: &str, title: &str) {
    println!("\n{title}");
    let mut open = None;
    let mut any = false;
    let mut total = 0;
    for (event, time) in history {
        for decision in event.decisions.iter().filter(|d| d.kind == Kind::Status) {
            if let Some((from, start, reason)) = open.take() {
                total += time - start;
                println!(
                    "  from {from} to {}, {}: {reason}",
                    event.recorded_at,
                    duration(time - start)
                );
            }
            if decision.outcome.get(key).is_some() {
                let reason = serde_json::from_value(decision.outcome.clone())
                    .map(|status| why(&status))
                    .unwrap_or_else(|_| decision.outcome.to_string());
                open = Some((&event.recorded_at, *time, reason));
                any = true;
            }
        }
    }
    if !any {
        println!("  none");
        return;
    }
    if let Some((from, _, reason)) = &open {
        println!("  from {from}, not ended (incomplete): {reason}");
    }
    if key == "AwaitingHuman" {
        if open.is_some() {
            println!("  Total: incomplete ({} in ended waits)", duration(total));
        } else {
            println!("  Total: {}", duration(total));
        }
    }
}

fn findings(run: &Run) {
    println!("\nFindings");
    if run.findings().is_empty() {
        println!("  none");
    }
    for (id, f) in run.findings() {
        println!(
            "  {} [{:?}] {:?}: {}",
            id.0,
            f.severity(),
            f.disposition,
            f.finding.summary
        );
        for e in run.evidence() {
            if let StageResult::Arbitrate(rulings) = &e.result
                && let Some(r) = rulings.get(id)
            {
                println!("    Ruling in attempt {}: {}", e.attempt, explain_ruling(r));
            }
        }
    }
}

fn decisions(history: &[Timed], run: &Run) {
    println!("\nDecisions by people");
    let mut any = false;
    for (event, _) in history {
        let Entry::Event(Event::Decided { at, action }) = &event.entry else {
            continue;
        };
        any = true;
        let action = match action {
            Action::Approve => "approve".into(),
            Action::Fix(message) => format!("fix: {message}"),
            Action::Replan(message) => format!("replan: {message}"),
            Action::Repeat(stage, message) => format!("repeat {}: {message}", stage.name()),
            Action::Retry => "retry".into(),
            Action::Merged(true) => "merged".into(),
            Action::Merged(false) => "not-merged".into(),
            Action::Cancel => "cancel".into(),
        };
        let mut reason = why(&at.status);
        if reason.is_empty() {
            reason = format!("{:?}", at.status);
        }
        println!("  {} {action}, in answer to: {reason}", event.recorded_at);
    }
    if !any {
        println!("  none");
    }
    let mut delegated = history.iter().filter_map(|(event, _)| match &event.entry {
        Entry::Event(Event::Delegated { at, grant }) => Some((event, at, grant)),
        _ => None,
    });
    if let Some(first) = delegated.next() {
        println!("\nApprovals by delegates");
        for (event, at, grant) in std::iter::once(first).chain(delegated) {
            println!(
                "  {} `{}` for {}, on `{}`, in answer to: {}",
                event.recorded_at,
                grant.delegate,
                grant.granted_by,
                grant.target,
                why(&at.status)
            );
        }
    }
    println!("\nProvisional decisions");
    if run.decisions().is_empty() {
        println!("  none");
    }
    for d in run.decisions() {
        show_provisional(run, d);
    }
}

struct Contribution {
    stage: Stage,
    usage: Usage,
    missing: String,
}

fn usage(store: &Store, attempts: &[Attempt]) {
    println!("\nUsage and estimated cost (the runtime's estimate, not a charge)");
    let mut all = Vec::new();
    for a in attempts {
        if matches!(
            a.stage,
            Stage::Test | Stage::PreMerge | Stage::Merge | Stage::Verdict | Stage::Approve
        ) {
            continue;
        }
        let (usage, reason) = match a.artifact {
            None if a.elapsed.is_none() => (None, "under way"),
            None => (None, "nothing recorded"),
            Some(digest) => match store.artifact(digest).map(|artifact| artifact.body) {
                Ok(Body::Output(output)) => match output.agent {
                    Some(agent) => (Some(agent.usage), "not reported"),
                    None => (None, "nothing recorded"),
                },
                _ => (None, "record unreadable"),
            },
        };
        all.push(Contribution {
            stage: a.stage,
            usage: usage.unwrap_or_default(),
            missing: format!("attempt {} ({}, {reason})", a.number, a.stage.name()),
        });
    }
    for stage in Stage::ORDER {
        let group: Vec<_> = all.iter().filter(|c| c.stage == stage).collect();
        if !group.is_empty() {
            show_usage(&stage.name(), &group);
        }
    }
    show_usage("Total", &all.iter().collect::<Vec<_>>());
}

fn show_usage(label: &str, group: &[&Contribution]) {
    let sum = |field: fn(&Usage) -> Option<u64>, cost: bool| {
        let mut missing = Vec::new();
        let mut total = 0u128;
        for c in group {
            match field(&c.usage) {
                Some(n) => total += u128::from(n),
                None => missing.push(c.missing.as_str()),
            }
        }
        if missing.len() == group.len() {
            return "unknown".into();
        }
        let value = if cost {
            format!("${:.4}", total as f64 / 1e6)
        } else {
            total.to_string()
        };
        if missing.is_empty() {
            value
        } else {
            format!("{value} (partial: nothing from {})", missing.join(", "))
        }
    };
    println!(
        "  {label}: input tokens {} (of which cached {}), output tokens {}, estimated cost {}",
        sum(|u| u.input, false),
        sum(|u| u.cached, false),
        sum(|u| u.output, false),
        sum(|u| u.estimated_cost, true)
    );
    let absent: Vec<_> = group
        .iter()
        .filter(|c| c.usage == Usage::default())
        .map(|c| c.missing.as_str())
        .collect();
    if !absent.is_empty() {
        println!("    No usage from {}", absent.join(", "));
    }
}

#[cfg(test)]
#[path = "../../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::*;
    use processfile::engine::Work;
    use processfile::model::{Objection, ObjectionKind, PlanArbitration, PlanRuling};

    fn record(entry: Entry) -> Timed {
        (
            Recorded {
                sequence: 0,
                id: String::new(),
                recorded_at: String::new(),
                rules: processfile::engine::RULES,
                snapshot: Digest::of("snapshot"),
                entry,
                artifact: None,
                decisions: vec![],
            },
            0,
        )
    }

    fn history(process: Process) -> Vec<Timed> {
        vec![record(Entry::Created {
            task: Digest::of("task"),
            process: Box::new(process),
        })]
    }

    fn add(history: &mut Vec<Timed>, attempt: u32, stage: Stage, end: End) {
        let work = Work {
            attempt,
            stage,
            answers: 0,
            inputs: BTreeMap::new(),
            since: None,
        };
        history.push(record(Entry::Event(Event::Started(work))));
        history.push(record(Entry::Event(Event::Finished {
            attempt,
            end,
            flags: Default::default(),
        })));
    }

    #[test]
    fn a_check_keeps_what_it_concluded() {
        let mut events = history(common::process("base"));
        let check = |objections| End::Completed(StageResult::CheckPlan(objections));
        add(&mut events, 1, Stage::CheckPlan, check(vec![]));
        add(
            &mut events,
            2,
            Stage::CheckPlan,
            check(vec![Objection {
                kind: ObjectionKind::Preference,
                summary: "another approach".into(),
            }]),
        );
        add(
            &mut events,
            3,
            Stage::ArbitratePlan,
            End::Completed(StageResult::ArbitratePlan(PlanArbitration {
                rulings: vec![PlanRuling::Proceed(common::judgment(false))],
                missing_information: None,
            })),
        );
        add(&mut events, 4, Stage::CheckPlan, End::Interrupted);
        let list = attempts(&events, &BTreeMap::new());
        assert_eq!(list[0].outcome, "succeeded, accepted the plan");
        assert_eq!(
            list[1].outcome,
            "succeeded, rejected the plan with 1 objection"
        );
        assert_eq!(list[2].outcome, "succeeded");
        assert_eq!(list[3].outcome, "did not succeed: interrupted");
    }

    #[test]
    fn checks_are_judged_by_the_process_at_the_time() {
        let mut process = common::process("base");
        let mut events = history(process.clone());
        let result = |checks| End::Completed(StageResult::Test(checks));
        let failed = result(BTreeMap::from([("unit".into(), CheckStatus::Failed)]));
        add(&mut events, 1, Stage::Test, failed.clone());
        add(&mut events, 2, Stage::Test, result(BTreeMap::new()));
        add(
            &mut events,
            3,
            Stage::Test,
            result(BTreeMap::from([
                ("unit".into(), CheckStatus::Passed),
                ("lint".into(), CheckStatus::Failed),
            ])),
        );
        process.checks.get_mut("unit").unwrap().required = false;
        events.push(record(Entry::Event(Event::Refreshed {
            process: Box::new(process),
            evidence: Digest::of("refresh"),
            outcome: Refresh::Conflicts(Default::default()),
        })));
        add(&mut events, 4, Stage::Test, failed);
        let list = attempts(&events, &BTreeMap::new());
        assert_eq!(list[0].outcome, "did not succeed: unit FAILED");
        assert!(list[1].outcome.contains("unit not reported"));
        assert_eq!(list[2].outcome, "succeeded");
        assert_eq!(list[3].outcome, "succeeded");
    }

    #[test]
    fn interrupted_merge_is_unknown_until_settled() {
        let mut events = history(common::process("base"));
        add(&mut events, 1, Stage::Merge, End::Interrupted);
        let checked = |found| record(Entry::Event(Event::MergeChecked { attempt: 1, found }));
        let outcome = |events: &[Timed]| attempts(events, &BTreeMap::new()).remove(0).outcome;
        assert_eq!(outcome(&events), "outcome unknown: interrupted");
        events.push(checked(MergeFound::Unknown));
        assert_eq!(outcome(&events), "outcome unknown: interrupted");
        events.push(checked(MergeFound::NotMerged));
        assert_eq!(
            outcome(&events),
            "did not succeed: not merged (interrupted)"
        );
    }
}
