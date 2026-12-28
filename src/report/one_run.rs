//! A summary of one run, without replaying it under today's rules.
use super::*;
use processfile::engine::{MergeFound, MergeResult, checks_of};
use processfile::model::{CheckStatus, Digest, Process};
use processfile::store::Timed;

pub fn one_run(out: &mut dyn Write, store: &Store, home: &Path, id: &str) -> Result<(), Failure> {
    let (run, history) = store.timed_history(id)?;
    let busy = executor::is_held(home, id);
    let (state, reason) = state(&run, home, busy);
    writeln!(out, "Run {id}: {state}")?;
    if run.is_cancelled() && !matches!(run.status(), Status::Completed) {
        writeln!(out, "  Reason: a person cancelled the run")?;
    }
    if !reason.is_empty() {
        writeln!(out, "  Reason: {reason}")?;
    }
    if let Some(commit) = merged(&run) {
        writeln!(out, "  Merged as: {commit}")?;
    } else if let Some(work) = unknown(&run) {
        writeln!(
            out,
            "  Merge: unknown; it is not yet established whether attempt {} merged",
            work.attempt
        )?;
    } else {
        writeln!(out, "  Merge: not merged")?;
    }
    let rules = other_rules(history.last().map(|(event, _)| event));
    if let Some(approval) = approval(&run, rules) {
        writeln!(out, "  Approval: {}", explain_approval(approval))?;
    }
    let unfinished = !matches!(run.status(), Status::Completed | Status::Stopped);
    if unfinished {
        writeln!(out, "  This run has not ended.")?;
        if !busy {
            writeln!(out, "  No process works on the run.")?;
        }
    }
    if let Some(rules) = rules {
        writeln!(out, "  Decided by other rules ({rules}).")?;
    }
    let (first, start) = &history[0];
    if let Entry::Created {
        focused_rechecks: true,
        ..
    } = first.entry
    {
        writeln!(
            out,
            "  Rechecks: focused (#53), recorded when the run was created"
        )?;
    }
    let (last, end) = history.last().unwrap();
    let scope = if unfinished {
        " so far; the run has not ended"
    } else {
        ""
    };
    writeln!(
        out,
        "\nTime from {} to {}: {}{scope}",
        first.recorded_at,
        last.recorded_at,
        duration(end - start)
    )?;
    let attempts = attempts(&history, run.failures());
    show_stages(out, &attempts)?;
    intervals(out, &history, "AwaitingHuman", "Waiting for a person")?;
    intervals(out, &history, "Paused", "Pauses for technical reasons")?;
    findings(out, &run)?;
    decisions(out, &history, &run)?;
    usage(out, store, &attempts)?;
    Ok(())
}

pub(super) fn merged(run: &Run) -> Option<&String> {
    run.evidence().iter().find_map(|e| match &e.result {
        StageResult::Merge(MergeResult::Merged(commit)) => Some(commit),
        _ => None,
    })
}
pub(super) fn unknown(run: &Run) -> Option<&processfile::engine::Work> {
    run.unclear_merge()
        .or_else(|| run.under_way().filter(|w| w.stage == Stage::Merge))
}
pub(super) fn duration(ms: i64) -> String {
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

pub(super) struct Attempt<'a> {
    pub(super) number: u32,
    pub(super) stage: Stage,
    pub(super) start: &'a Timed,
    pub(super) elapsed: Option<i64>,
    pub(super) artifact: Option<&'a Digest>,
    pub(super) outcome: String,
    pub(super) result: &'static str,
    pub(super) objections: Option<usize>,
}

pub(super) fn attempts<'a>(
    history: &'a [Timed],
    failures: &BTreeMap<u32, String>,
) -> Vec<Attempt<'a>> {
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
                result: "under_way",
                objections: None,
                outcome: "under way, incomplete".into(),
            }),
            Entry::Event(Event::Finished { attempt, end, .. }) => {
                if let Some(a) = attempts.last_mut().filter(|a| a.number == *attempt) {
                    a.elapsed = Some(time - a.start.1);
                    a.artifact = event.artifact.as_ref();
                    (a.outcome, a.result, a.objections) =
                        outcome(a.stage, end, process.unwrap(), failures.get(attempt));
                }
            }
            Entry::Event(Event::MergeChecked { attempt, found }) => {
                if let Some(a) = attempts.last_mut().filter(|a| a.number == *attempt) {
                    let reason = a
                        .outcome
                        .strip_prefix("outcome unknown: ")
                        .unwrap_or(&a.outcome);
                    (a.outcome, a.result) = match found {
                        MergeFound::Unknown => continue,
                        MergeFound::Merged(_) => ("succeeded".into(), "succeeded"),
                        MergeFound::NotMerged => (
                            format!("did not succeed: not merged ({reason})"),
                            "not_merged",
                        ),
                        MergeFound::TargetMoved => (
                            format!("did not succeed: target moved ({reason})"),
                            "target_moved",
                        ),
                    };
                }
            }
            _ => {}
        }
    }
    attempts
}

fn outcome(
    stage: Stage,
    end: &End,
    process: &Process,
    failure: Option<&String>,
) -> (String, &'static str, Option<usize>) {
    // A completed result can still have been rejected by the engine.
    if let (End::Completed(_), Some(failure)) = (end, failure) {
        return (format!("did not succeed: {failure}"), "refused", None);
    }
    let mut reason = executor::summary(end);
    let result = match end {
        End::Completed(StageResult::Merge(MergeResult::Unknown))
        | End::Interrupted
        | End::Incomplete(_)
        | End::UsageLimited { .. }
            if stage == Stage::Merge =>
        {
            return (format!("outcome unknown: {reason}"), "unknown", None);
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
                return ("succeeded".into(), "succeeded", None);
            }
            "checks_not_passed"
        }
        End::Completed(StageResult::Merge(MergeResult::TargetMoved)) => {
            reason = "target moved".into();
            "target_moved"
        }
        End::Completed(StageResult::CheckPlan(objections)) => {
            let text = match objections.len() {
                0 => "succeeded, accepted the plan".into(),
                1 => "succeeded, rejected the plan with 1 objection".into(),
                n => format!("succeeded, rejected the plan with {n} objections"),
            };
            return (
                text,
                if objections.is_empty() {
                    "succeeded"
                } else {
                    "rejected_plan"
                },
                Some(objections.len()),
            );
        }
        End::Completed(_) => return ("succeeded".into(), "succeeded", None),
        _ => executor::failure(end).unwrap(),
    };
    (format!("did not succeed: {reason}"), result, None)
}

fn show_stages(out: &mut dyn Write, attempts: &[Attempt]) -> io::Result<()> {
    writeln!(out, "\nStages and attempts")?;
    if attempts.is_empty() {
        writeln!(out, "  none")?;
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
        writeln!(out, "  {}: {count} attempt{plural}, {sum}", stage.name())?;
        for a in group {
            let time = a
                .elapsed
                .map(duration)
                .unwrap_or_else(|| format!("started {}", a.start.0.recorded_at));
            writeln!(out, "    attempt {}: {time}, {}", a.number, a.outcome)?;
        }
    }
    Ok(())
}

pub(super) struct Interval<'a> {
    pub(super) from: &'a str,
    pub(super) to: Option<&'a str>,
    pub(super) ms: Option<i64>,
    pub(super) outcome: &'a Value,
}

pub(super) fn spans<'a>(history: &'a [Timed], key: &str) -> Vec<Interval<'a>> {
    let mut spans = Vec::new();
    let mut open = None;
    for (event, time) in history {
        for decision in event.decisions.iter().filter(|d| d.kind == Kind::Status) {
            if let Some((from, start, outcome)) = open.take() {
                spans.push(Interval {
                    from,
                    to: Some(&event.recorded_at),
                    ms: Some(time - start),
                    outcome,
                });
            }
            if decision.outcome.get(key).is_some() {
                open = Some((event.recorded_at.as_str(), *time, &decision.outcome));
            }
        }
    }
    if let Some((from, _, outcome)) = open {
        spans.push(Interval {
            from,
            to: None,
            ms: None,
            outcome,
        });
    }
    spans
}

fn intervals(out: &mut dyn Write, history: &[Timed], key: &str, title: &str) -> io::Result<()> {
    writeln!(out, "\n{title}")?;
    let spans = spans(history, key);
    if spans.is_empty() {
        writeln!(out, "  none")?;
        return Ok(());
    }
    let mut total = 0;
    for span in &spans {
        let from = span.from;
        let reason = serde_json::from_value(span.outcome.clone())
            .map(|status| why(&status))
            .unwrap_or_else(|_| span.outcome.to_string());
        if let (Some(to), Some(ms)) = (span.to, span.ms) {
            total += ms;
            writeln!(out, "  from {from} to {to}, {}: {reason}", duration(ms))?;
        } else {
            writeln!(out, "  from {from}, not ended (incomplete): {reason}")?;
        }
    }
    if key == "AwaitingHuman" {
        if spans.last().unwrap().to.is_none() {
            writeln!(
                out,
                "  Total: incomplete ({} in ended waits)",
                duration(total)
            )?;
        } else {
            writeln!(out, "  Total: {}", duration(total))?;
        }
    }
    Ok(())
}

fn findings(out: &mut dyn Write, run: &Run) -> io::Result<()> {
    writeln!(out, "\nFindings")?;
    if run.findings().is_empty() {
        writeln!(out, "  none")?;
    }
    for (id, f) in run.findings() {
        writeln!(
            out,
            "  {} [{:?}] {:?}: {}",
            id.0,
            f.severity(),
            f.disposition,
            f.finding.summary
        )?;
        show_follow_up(out, f)?;
        for e in run.evidence() {
            if let StageResult::Arbitrate(rulings) = &e.result
                && let Some(r) = rulings.get(id)
            {
                writeln!(
                    out,
                    "    Ruling in attempt {}: {}",
                    e.attempt,
                    explain_ruling(r)
                )?;
            }
        }
    }
    Ok(())
}

fn decisions(out: &mut dyn Write, history: &[Timed], run: &Run) -> io::Result<()> {
    writeln!(out, "\nDecisions by people")?;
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
        writeln!(
            out,
            "  {} {action}, in answer to: {reason}",
            event.recorded_at
        )?;
    }
    if !any {
        writeln!(out, "  none")?;
    }
    let mut delegated = history.iter().filter_map(|(event, _)| match &event.entry {
        Entry::Event(Event::Delegated { at, grant }) => Some((event, at, grant, None)),
        Entry::Event(Event::DelegatedAuthorized { at, grant, tree }) => {
            Some((event, at, grant, Some(tree)))
        }
        _ => None,
    });
    if let Some(first) = delegated.next() {
        writeln!(out, "\nApprovals by delegates")?;
        for (event, at, grant, tree) in std::iter::once(first).chain(delegated) {
            writeln!(
                out,
                "  {} `{}` for {}, on `{}`, in answer to: {}",
                event.recorded_at,
                grant.delegate,
                grant.granted_by,
                grant.target,
                why(&at.status)
            )?;
            if let Some(tree) = tree {
                writeln!(out, "    advance authorization for tree {tree}")?;
            }
        }
    }
    let mut first = true;
    for (event, _) in history {
        if let Entry::Event(Event::DelegatedFix { at, grant, message }) = &event.entry {
            if first {
                writeln!(out, "\nCorrections asked for by delegates")?;
                first = false;
            }
            writeln!(
                out,
                "  {} `{}` for {}, on `{}`, {message:?}, in answer to: {}",
                event.recorded_at,
                grant.delegate,
                grant.granted_by,
                grant.target,
                why(&at.status)
            )?;
        }
    }
    writeln!(out, "\nProvisional decisions")?;
    if run.decisions().is_empty() {
        writeln!(out, "  none")?;
    }
    for d in run.decisions() {
        show_provisional(out, run, d)?;
    }
    Ok(())
}

pub(super) struct Contribution {
    pub(super) stage: Stage,
    pub(super) usage: Usage,
    pub(super) missing: String,
}

fn usage(out: &mut dyn Write, store: &Store, attempts: &[Attempt]) -> io::Result<()> {
    writeln!(
        out,
        "\nUsage and estimated cost (the runtime's estimate, not a charge)"
    )?;
    let mut all = Vec::new();
    for a in attempts {
        let Some((agent, reason)) = turn(store, a) else {
            continue;
        };
        let usage = agent.map(|(agent, _)| agent.usage);
        all.push(Contribution {
            stage: a.stage,
            usage: usage.unwrap_or_default(),
            missing: format!("attempt {} ({}, {reason})", a.number, a.stage.name()),
        });
    }
    totals(out, &all)
}

pub(super) fn turn(store: &Store, a: &Attempt) -> Option<(Option<(Agent, Digest)>, &'static str)> {
    if matches!(
        a.stage,
        Stage::Test | Stage::PreMerge | Stage::Merge | Stage::Verdict | Stage::Approve
    ) {
        return None;
    }
    let (usage, reason) = match a.artifact {
        None if a.elapsed.is_none() => (None, "under way"),
        None => (None, "nothing recorded"),
        Some(digest) => match store.artifact(digest).map(|artifact| artifact.body) {
            Ok(Body::Output(output)) => match output.agent {
                Some(agent) => (Some((agent, output.snapshot)), "not reported"),
                None => (None, "nothing recorded"),
            },
            _ => (None, "record unreadable"),
        },
    };
    Some((usage, reason))
}

pub(super) fn totals(out: &mut dyn Write, all: &[Contribution]) -> io::Result<()> {
    for stage in Stage::ORDER {
        let group: Vec<_> = all.iter().filter(|c| c.stage == stage).collect();
        if !group.is_empty() {
            show_usage(out, &stage.name(), &group)?;
        }
    }
    show_usage(out, "Total", &all.iter().collect::<Vec<_>>())?;
    Ok(())
}

pub(super) fn show_usage(
    out: &mut dyn Write,
    label: &str,
    group: &[&Contribution],
) -> io::Result<()> {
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
    writeln!(
        out,
        "  {label}: input tokens {} (of which cached {}), output tokens {}, estimated cost {}",
        sum(|u| u.input, false),
        sum(|u| u.cached, false),
        sum(|u| u.output, false),
        sum(|u| u.estimated_cost, true)
    )?;
    let absent: Vec<_> = group
        .iter()
        .filter(|c| c.usage == Usage::default())
        .map(|c| c.missing.as_str())
        .collect();
    if !absent.is_empty() {
        writeln!(out, "    No usage from {}", absent.join(", "))?;
    }
    Ok(())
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
            focused_rechecks: false,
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
