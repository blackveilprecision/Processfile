//! What `status`, `inspect` and `report` show.

#![deny(clippy::print_stdout)]

pub mod decisions;
pub mod metrics;
mod one_run;
pub use one_run::one_run;

use processfile::artifact::{
    Agent, Body, Checkout, Ending, Files, Log, Output, Research, Resolution, Side, Usage,
};
use processfile::engine::{
    Action, ApprovedBy, Cause, End, Event, Next, PauseReason, ProvisionalDecision, Refresh, Run,
    StageResult, Status, Subject, TrackedFinding, Validity, Wait,
};
use processfile::executor::{self, Outside};
use processfile::git::Failure;
use processfile::model::{
    Assessment, Digest, Finding, FindingId, Judgment, PathReason, PlanRuling, Raised, Recheck,
    Reference, Relation, Ruling, Severity, Stage,
};
use processfile::policy::ApprovalReason;
use processfile::provenance::Kind;
use processfile::settings::Grant;
use processfile::store::{Defect, Entry, Feedback, Recorded, Store};
use processfile::workspace::clone_directory;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Discard output once the reader is gone so later command errors still surface.
pub struct Quiet<W> {
    inner: W,
    gone: bool,
}

pub fn stdout() -> Quiet<io::StdoutLock<'static>> {
    Quiet {
        inner: io::stdout().lock(),
        gone: false,
    }
}

impl<W: Write> Write for Quiet<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.gone {
            match self.inner.write(buf) {
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => self.gone = true,
                result => return result,
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.gone {
            match self.inner.flush() {
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => self.gone = true,
                result => return result,
            }
        }
        Ok(())
    }
}

/// What a person can decide now. The engine is asked, instead of repeating its rules here.
fn possible(run: &Run) -> Vec<&'static str> {
    let text = || "text".to_string();
    let repeats = Stage::ORDER
        .into_iter()
        .map(|stage| ("repeat", Action::Repeat(stage, text())));
    let actions = [
        ("approve", Action::Approve),
        ("retry", Action::Retry),
        ("merged", Action::Merged(true)),
        ("not-merged", Action::Merged(false)),
        ("fix", Action::Fix(text())),
        ("replan", Action::Replan(text())),
    ];
    let mut possible = Vec::new();
    for (name, action) in actions
        .into_iter()
        .chain(repeats)
        .chain([("cancel", Action::Cancel)])
    {
        let at = run.decision_point();
        let accepted = run
            .clone()
            .apply(run.id(), Event::Decided { at, action })
            .is_ok();
        if accepted && !possible.contains(&name) {
            possible.push(name);
        }
    }
    possible
}

fn commands(
    run: &Run,
    busy: bool,
    grants: &[Grant],
    authorization: &AuthorizationStatus,
) -> Vec<String> {
    let mut commands = Vec::new();
    let abandoned = match run.status() {
        Status::Running => !busy,
        Status::Stopped => !busy && run.under_way().is_some(),
        status => matches!(status, Status::Paused { .. }),
    };
    if abandoned {
        commands.push(format!("processfile resume {}", run.id()));
    }
    let point = run.decision_point().id();
    for action in possible(run) {
        let options = match action {
            "fix" | "replan" => " --message <text>",
            "repeat" => " --stage <stage> --message <text>",
            _ => "",
        };
        commands.push(format!(
            "processfile decide {} {action} --for {point}{options}",
            run.id()
        ));
    }
    let at = run.decision_point();
    if let Some(id) = &authorization.offer
        && let Some(entry) = run.authorization()
    {
        commands.push(format!(
            "processfile decide {} approve --for {id} --as {}",
            run.id(),
            entry.delegate
        ));
    }
    for grant in grants {
        let (at, grant) = (at.clone(), grant.clone());
        let (id, name) = (at.id_for(&grant), grant.delegate.clone());
        let approved = Event::Delegated {
            at: Box::new(at.clone()),
            grant: grant.clone(),
        };
        if run.clone().apply(run.id(), approved).is_ok() {
            commands.push(format!(
                "processfile decide {} approve --for {id} --as {name}",
                run.id()
            ));
        }
        let fix = Event::DelegatedFix {
            at: Box::new(at),
            grant,
            message: "text".into(),
        };
        if run.clone().apply(run.id(), fix).is_ok() {
            commands.push(format!(
                "processfile decide {} fix --for {id} --as {name} --message <text>",
                run.id()
            ));
        }
    }
    commands
}

fn corrections(run: &Run) -> impl Iterator<Item = (u32, &Grant)> {
    run.requests()
        .iter()
        .filter_map(|request| match &request.cause {
            Cause::Delegated { grant, .. } => Some((request.number, grant)),
            _ => None,
        })
}

/// Who approved the merge last, and whether that still counts. Only the rules that decided it can tell.
fn approval(run: &Run, other_rules: Option<u32>) -> Option<(&ApprovedBy, Option<bool>)> {
    let StageResult::Approve(approval) = &run.latest(Stage::Approve)?.result else {
        return None;
    };
    let counts = || run.validity(Stage::Approve) == Validity::Valid;
    Some((&approval.by, other_rules.is_none().then(counts)))
}

fn explain_approval((by, counts): (&ApprovedBy, Option<bool>)) -> String {
    let by = match by {
        ApprovedBy::ByPerson(true) => "by a person".into(),
        ApprovedBy::ByPerson(false) => "by policy, which needed nobody for it".into(),
        ApprovedBy::ByAuthorizedDelegate {
            grant,
            authorization,
        } => format!(
            "by the delegate `{}` for {} with advance authorization for tree {}",
            grant.delegate, grant.granted_by, authorization.tree
        ),
        ApprovedBy::ByDelegate(grant) => {
            format!(
                "by the delegate `{}` for {}",
                grant.delegate, grant.granted_by
            )
        }
    };
    match counts {
        Some(false) => format!("{by}, which does not count any more"),
        _ => by,
    }
}

/// The rules that a run was decided by, if this program has others.
fn other_rules(last: Option<&Recorded>) -> Option<u32> {
    let rules = last?.rules;
    (rules != processfile::engine::RULES).then_some(rules)
}

/// The state in a word, and the reason, for example why nobody can go on with it.
fn state(run: &Run, home: &Path, busy: bool) -> (&'static str, String) {
    let occupied = || {
        let occupied = (!busy).then(|| executor::occupied(home, run)).flatten();
        occupied.map_or_else(String::new, |occupied| occupied.to_string())
    };
    let reason = match run.status() {
        Status::Running | Status::Stopped => occupied(),
        status => why(status),
    };
    (state_word(run.status()), reason)
}

fn state_word(status: &Status) -> &'static str {
    match status {
        Status::Running => "running",
        Status::Completed => "completed",
        Status::Stopped => "stopped",
        Status::Paused { .. } => "paused",
        Status::AwaitingHuman(_) => "awaiting_human",
    }
}

fn why(status: &Status) -> String {
    match status {
        Status::Running | Status::Completed | Status::Stopped => String::new(),
        Status::Paused { stage, reason } => {
            let reason = match reason {
                PauseReason::Capacity(reason) => format!("no capacity: {reason}"),
                PauseReason::Blocked(reason) => reason.clone(),
                PauseReason::RetriesExhausted(reason) => format!("no retries left: {reason}"),
                PauseReason::UsageLimited { resets_at } => match resets_at {
                    Some(time) => format!("usage limit, until {time}"),
                    None => "usage limit, and it is not known until when".into(),
                },
            };
            format!("{}: {reason}", stage.name())
        }
        Status::AwaitingHuman(wait) => match wait {
            Wait::Approval(reasons) => {
                let reasons: Vec<_> = reasons.iter().map(explain).collect();
                format!("approval of the merge, because {}", reasons.join("; "))
            }
            Wait::MissingInformation(what) => format!("missing information: {what}"),
            Wait::PlanDeadlock(points) => {
                format!("the plan is still disputed: {}", points.join("; "))
            }
            Wait::Limit(limit) => format!("a limit is used up: {limit:?}"),
            Wait::UnknownMergeOutcome => {
                "it is unknown whether the merge happened. Look at the target, and say what you know: `merged`, \
                 even if it was undone, or `not-merged`. `retry` only looks again"
                    .into()
            }
        },
    }
}

fn explain(reason: &ApprovalReason) -> String {
    match reason {
        ApprovalReason::Path(PathReason::Unclassified) => {
            "a changed path is not in `automatic_paths`".into()
        }
        ApprovalReason::Path(PathReason::HumanPath) => "a changed path is in `human_paths`".into(),
        ApprovalReason::Path(PathReason::TrustedFile) => {
            "a file of the process definition was changed".into()
        }
        ApprovalReason::Path(PathReason::SharedFile) => {
            "a file that a check depends on was changed".into()
        }
        ApprovalReason::Flag(flag) => format!("an agent flagged {flag:?}"),
        ApprovalReason::ValidationDisputed(id) => {
            format!(
                "finding {} about validation was settled without a fix",
                id.0
            )
        }
        ApprovalReason::ProvisionallyAllowed(id) => {
            format!("finding {} was only allowed provisionally", id.0)
        }
        ApprovalReason::ReviewerDisagrees(id) => format!(
            "the reviewer repeated settled or deferred finding {} without new grounds. Decide whether it matters",
            id.0
        ),
        ApprovalReason::LastingConsequences => {
            "a provisional decision of the plan has lasting consequences".into()
        }
        ApprovalReason::RealRuntime => {
            "real agents took part, whose work is never merged without it".into()
        }
        ApprovalReason::NoRequiredChecks => {
            "NO REQUIRED CHECK has validated the candidate, which the process allows".into()
        }
    }
}

#[derive(Default)]
struct AuthorizationStatus {
    state: String,
    offer: Option<String>,
}

fn authorization_status(store: &Store, run: &Run) -> AuthorizationStatus {
    let mut result = AuthorizationStatus::default();
    result.state = if run.authorization().is_none() {
        return result;
    } else if run.authorization_used() {
        "used".into()
    } else if matches!(run.status(), Status::Completed | Status::Stopped) {
        "inactive (run finished, unused)".into()
    } else if !run.awaits_trusted_approval() {
        match store.authorization_grant(run) {
            Ok(_) => "bound".into(),
            Err(error) => error.to_string(),
        }
    } else {
        match store.authorized_approval(run) {
            Ok((id, _)) => {
                result.offer = Some(id);
                "in force".into()
            }
            Err(processfile::store::Error::Refused(_)) => "another reason requires a person".into(),
            Err(error) => error.to_string(),
        }
    };
    result
}

struct Facts {
    authorization: AuthorizationStatus,
    target: String,
    history: Vec<Recorded>,
    busy: bool,
    outside: Option<Outside>,
    /// Who may approve in the user's place, or what is wrong with the settings that say so.
    grants: Result<Vec<Grant>, String>,
}

fn facts(store: &Store, home: &Path, run: &Run) -> Result<Facts, Failure> {
    let snapshot = store.snapshot(&run.process().snapshot)?;
    let target = snapshot.config().map_err(|problem| problem.to_string())?;
    Ok(Facts {
        authorization: authorization_status(store, run),
        target: target.target,
        history: store.history(run.id())?,
        busy: executor::is_held(home, run.id()),
        outside: executor::outside(home, run),
        grants: match run.status() {
            Status::AwaitingHuman(Wait::Approval(_)) => {
                store.grants(run).map_err(|problem| problem.to_string())
            }
            _ => Ok(Vec::new()),
        },
    })
}

pub fn status_json(store: &Store, home: &Path, run: &Run) -> Result<Value, Failure> {
    let facts = facts(store, home, run)?;
    let (state, reason) = state(run, home, facts.busy);
    let next = match run.next() {
        Next::Run(work) => Some(work.stage.name()),
        _ => None,
    };
    let other_rules = other_rules(facts.history.last());
    let grants = facts.grants.as_deref().unwrap_or_default();
    let resets_at = match run.status() {
        Status::Paused {
            reason: PauseReason::UsageLimited { resets_at },
            ..
        } => resets_at.as_ref(),
        _ => None,
    };
    let mut status = json!({
        "run": run.id(),
        "state": state,
        "reason": reason,
        "resets_at": resets_at,
        "target": facts.target,
        "base": run.process().base,
        "candidate": run.candidate().map(|c| &c.commit),
        "ready_to_start": next,
        "under_way": run.under_way().map(|work| json!({
            "attempt": work.attempt,
            "stage": work.stage.name(),
            "outside": facts.outside,
        })),
        "process_works_on_it": facts.busy,
        "decided_by_other_rules": other_rules,
        "decide_for": run.decision_point().id(),
        "commands": if other_rules.is_none() { commands(run, facts.busy, grants,&facts.authorization) } else { Vec::new() },
        "counters": run.counters(),
        "focused_rechecks": run.focused_rechecks(),
    });
    if let Some(entry) = run.authorization() {
        status["authorization"] = json!(entry);
        status["authorization"]["state"] = json!(facts.authorization.state);
    }
    if let Some((by, counts)) = approval(run, other_rules) {
        status["approval"] = json!(by);
        status["approval"]["counts"] = json!(counts);
    }
    if let Err(problem) = &facts.grants {
        status["delegates_problem"] = json!(problem);
    }
    let corrections: Vec<_> = corrections(run)
        .map(|(number, grant)| json!({"request":number,"by_delegate":grant}))
        .collect();
    if !corrections.is_empty() {
        status["delegated_corrections"] = Value::Array(corrections);
    }
    Ok(status)
}

pub fn status(out: &mut dyn Write, store: &Store, home: &Path, run: &Run) -> Result<(), Failure> {
    let facts = facts(store, home, run)?;
    let (state, reason) = state(run, home, facts.busy);
    writeln!(out, "Run {}: {state}", run.id())?;
    if !reason.is_empty() {
        writeln!(out, "  Reason:    {reason}")?;
    }
    writeln!(
        out,
        "  Target:    {} at {}",
        facts.target,
        run.process().base
    )?;
    if run.focused_rechecks() {
        writeln!(
            out,
            "  Rechecks:  focused (#53), recorded when the run was created"
        )?;
    }
    if let Some(candidate) = run.candidate() {
        writeln!(out, "  Candidate: {}", candidate.commit)?;
        if let (_, Some(repository), _) = store.open_run(run.id())? {
            let clone = clone_directory(home, &repository);
            writeln!(
                out,
                "  Changes:   git --git-dir='{}' diff {} {}",
                clone.display(),
                run.process().base,
                candidate.commit
            )?;
        }
    }
    if let Some(approval) = approval(run, other_rules(facts.history.last())) {
        writeln!(out, "  Approval:  {}", explain_approval(approval))?;
    }
    for (number, grant) in corrections(run) {
        writeln!(
            out,
            "  Correction: request {number}, asked for by the delegate `{}` for {}",
            grant.delegate, grant.granted_by
        )?;
    }
    for evidence in run.evidence() {
        if let StageResult::Merge(result) = &evidence.result {
            writeln!(out, "  Merge:     {result:?}")?;
        }
    }
    if let Some(output) = last_merge(store, &facts.history)
        && let Some(merge) = output.merge
    {
        match merge.checkout {
            Checkout::None => writeln!(out, "  Checkout:  the target is not checked out")?,
            Checkout::Updated => writeln!(out, "  Checkout:  updated")?,
            Checkout::Undone => writeln!(
                out,
                "  Checkout:  left alone. Somebody has moved the target since, and it does not contain the merge any more"
            )?,
            Checkout::Pending(reason) => {
                writeln!(out, "  Checkout:  NOT UPDATED: {reason}")?;
                writeln!(
                    out,
                    "             when that is resolved, and if the target is still checked out there: \
                     git read-tree -m -u {} {}",
                    merge.old, merge.new
                )?;
            }
        }
    }
    if let (Some(work), Some(outside)) = (run.under_way(), facts.outside) {
        writeln!(
            out,
            "  Under way: attempt {} ({}), {outside:?}{}",
            work.attempt,
            work.stage.name(),
            if facts.busy {
                ""
            } else {
                ", and no process works on the run"
            }
        )?;
    }
    if let Some(rules) = other_rules(facts.history.last()) {
        writeln!(
            out,
            "  Decided by rules {rules}, but this program has rules {}. It can only be inspected.",
            processfile::engine::RULES
        )?;
        return Ok(());
    }
    if let Err(problem) = &facts.grants {
        writeln!(out, "  Delegates: none can approve, because of {problem}")?;
    }
    let grants = facts.grants.as_deref().unwrap_or_default();
    if let Some(entry) = run.authorization() {
        writeln!(
            out,
            "  Advance authorization: {} for {} by {}, base {}, tree {}",
            facts.authorization.state, entry.delegate, entry.granted_by, entry.base, entry.tree
        )?;
    }
    let commands = commands(run, facts.busy, grants, &facts.authorization);
    if !commands.is_empty() {
        writeln!(out, "  Possible now:")?;
        for command in commands {
            writeln!(out, "    {command}")?;
        }
    }
    Ok(())
}

fn last_merge(store: &Store, history: &[Recorded]) -> Option<Output> {
    let digest = history.last()?.artifact.as_ref()?;
    match store.artifact(digest).ok()?.body {
        Body::Output(output) => Some(*output),
        Body::Task(_) => None,
    }
}

pub fn inspect(
    out: &mut dyn Write,
    store: &Store,
    home: &Path,
    id: &str,
    as_json: bool,
) -> Result<(), Failure> {
    let run = store.load(id)?;
    let history = store.history(id)?;
    let defects = store.defects(id)?;
    let feedback = store.feedback(id)?;
    // An artifact that is missing or damaged is reported in its place.
    let artifact = |recorded: &Recorded| {
        let digest = recorded.artifact.as_ref()?;
        Some(store.artifact(digest).map_err(|e| e.to_string()))
    };
    if as_json {
        let events: Vec<_> = history
            .iter()
            .map(|recorded| {
                let mut event = json!(recorded);
                event["content"] = match artifact(recorded) {
                    None => Value::Null,
                    Some(Ok(artifact)) => json!(artifact.body),
                    Some(Err(flaw)) => json!({ "flaw": flaw }),
                };
                event
            })
            .collect();
        let validity: serde_json::Map<_, _> = Stage::ORDER
            .into_iter()
            .map(|stage| (stage.name(), json!(run.validity(stage))))
            .collect();
        let mut output = json!({
            "status": status_json(store, home, &run)?,
            "validity": validity,
            "run": run,
            "defects": defects,
            "events": events,
        });
        if !feedback.is_empty() {
            output["feedback"] = json!(feedback);
        }
        writeln!(out, "{output:#}")?;
        return Ok(());
    }
    status(out, store, home, &run)?;
    writeln!(out, "\nEvidence")?;
    for stage in Stage::ORDER {
        writeln!(out, "  {:<14} {:?}", stage.name(), run.validity(stage))?;
    }
    if !run.requests().is_empty() {
        writeln!(out, "\nRequests to repeat a stage")?;
    }
    for request in run.requests() {
        let cause = match &request.cause {
            Cause::Delegated { grant, message } => format!(
                "the delegate `{}` of {}: {message:?}",
                grant.delegate, grant.granted_by
            ),
            other => format!("{other:?}"),
        };
        writeln!(
            out,
            "  {} {}: {cause}",
            request.number,
            request.stage.name()
        )?;
    }
    if !run.findings().is_empty() {
        writeln!(out, "\nFindings")?;
    }
    for (id, tracked) in run.findings() {
        show_finding(out, *id, tracked)?;
    }
    if !run.decisions().is_empty() {
        writeln!(out, "\nProvisional decisions")?;
    }
    for (i, decision) in run.decisions().iter().enumerate() {
        show_provisional(out, &run, decision)?;
        for entry in feedback.iter().filter(|f| f.decision as usize == i + 1) {
            show_feedback(out, entry)?;
        }
    }
    if !defects.is_empty() {
        writeln!(out, "\nDefects found after the merge")?;
    }
    for defect in &defects {
        let severity = defect_severity(defect.severity);
        writeln!(
            out,
            "  {} {} [{severity}]: {}",
            defect.number, defect.recorded_at, defect.message
        )?;
        writeln!(out, "    merged by run {id} as {}", defect.merge_commit)?;
        if let Some(first) = &defect.first {
            let mut message = first.message.as_str();
            let mut severity = first.severity;
            writeln!(
                out,
                "    first {} [{}]: {message}",
                defect.recorded_at,
                defect_severity(severity)
            )?;
            for c in &defect.corrections {
                message = c.message.as_deref().unwrap_or(message);
                severity = c.severity.or(severity);
                writeln!(
                    out,
                    "    corrected {} [{}]: {message}",
                    c.recorded_at,
                    defect_severity(severity)
                )?;
            }
        }
    }
    if let Ok(cleaned) = fs::read(executor::run_directory(home, id).join("cleaned.json")) {
        writeln!(out, "\nWorkspaces")?;
        writeln!(out, "  removed after the run")?;
        let kept: BTreeMap<String, String> = serde_json::from_slice(&cleaned)?;
        for (name, commit) in kept {
            writeln!(out, "  {name} is kept in commit {commit}")?;
        }
    }
    let (_, repository, _) = store.open_run(id)?;
    let clone = repository.map_or_else(String::new, |repository| {
        format!(
            " --git-dir='{}'",
            clone_directory(home, &repository).display()
        )
    });
    writeln!(out, "\nEvents")?;
    for recorded in &history {
        writeln!(
            out,
            "  {:>3} {} {}",
            recorded.sequence,
            recorded.recorded_at,
            describe(&recorded.entry)
        )?;
        match artifact(recorded) {
            Some(Ok(artifact)) => {
                if let Body::Output(output) = artifact.body {
                    show_output(out, &output, &clone)?;
                }
            }
            Some(Err(flaw)) => writeln!(out, "        ! {flaw}")?,
            None => {}
        }
        if let Entry::Event(Event::Finished { attempt, .. }) = &recorded.entry
            && let Some(failure) = run.failures().get(attempt)
        {
            writeln!(out, "        no usable result: {failure}")?;
        }
        for decision in &recorded.decisions {
            writeln!(out, "        -> {:?}: {}", decision.kind, decision.outcome)?;
            if decision.kind == Kind::Refresh {
                writeln!(out, "           from {}", decision.reason["from"])?;
                writeln!(
                    out,
                    "           changed process: {}",
                    decision.reason["process"]
                )?;
                writeln!(
                    out,
                    "           evidence that is stale now: {}",
                    decision.reason["stale"]
                )?;
            }
        }
    }
    Ok(())
}

fn show_feedback(out: &mut dyn Write, entry: &Feedback) -> io::Result<()> {
    let kind = json!(entry.kind);
    write!(
        out,
        "    feedback on decision {}, {} {}",
        entry.decision,
        entry.recorded_at,
        kind.as_str().unwrap()
    )?;
    if let Some(message) = &entry.message {
        write!(out, ": {message}")?;
    }
    writeln!(out)
}

// Match the latest plan by content, as in Run::approval_reasons.
fn superseded(run: &Run, subject: &Subject) -> bool {
    matches!(subject,Subject::Plan(plan) if *plan != Digest::of(&run.plan()))
}

fn show_provisional(
    out: &mut dyn Write,
    run: &Run,
    decision: &ProvisionalDecision,
) -> io::Result<()> {
    show_decision(out, decision, superseded(run, &decision.subject))
}

fn show_decision(
    out: &mut dyn Write,
    decision: &ProvisionalDecision,
    superseded: bool,
) -> io::Result<()> {
    let judgment = &decision.judgment;
    let about = match &decision.subject {
        Subject::Finding(id) => format!("finding {}", id.0),
        Subject::Plan(_) if superseded => "a superseded plan".into(),
        Subject::Plan(_) => "the latest plan".into(),
    };
    writeln!(
        out,
        "  About {about}: {} -> {}",
        judgment.question, judgment.selected
    )?;
    writeln!(
        out,
        "    confidence {:?}, lasting consequences: {}",
        judgment.confidence, judgment.lasting_consequences
    )?;
    if !judgment.alternatives.is_empty() {
        writeln!(out, "    instead of: {}", judgment.alternatives.join("; "))?;
    }
    for (what, text) in [
        ("consequences", &judgment.consequences),
        ("correction", &judgment.correction),
    ] {
        if let Some(text) = text {
            writeln!(out, "    {what}: {text}")?;
        }
    }
    for reference in &decision.evidence {
        writeln!(out, "    evidence: {}", cite(reference))?;
    }
    Ok(())
}

fn show_follow_up(out: &mut dyn Write, tracked: &TrackedFinding) -> io::Result<()> {
    if let Some(f) = &tracked.follow_up {
        writeln!(out, "      Follow up ({}) {}", f.when, f.action)?;
    }
    for held in &tracked.held {
        if let Some(resolved) = &held.resolved_in {
            writeln!(out, "      Held on {}, resolved in {resolved}", held.commit)?;
        } else {
            writeln!(out, "      Held for personal approval on {}", held.commit)?;
        }
        if let Some(f) = &held.follow_up {
            writeln!(out, "        Follow up ({}) {}", f.when, f.action)?;
        }
        if let Some(f) = &held.raised {
            writeln!(out, "        [{:?}] {}", f.severity, f.summary)?;
            if let Some(b) = &f.behavior {
                writeln!(out, "        {b}")?;
            }
        }
        writeln!(
            out,
            "        Value: {}",
            held.value.as_deref().unwrap_or("unspecified")
        )?;
        for r in &held.evidence {
            writeln!(out, "        {}", cite(r))?;
        }
    }
    Ok(())
}

fn show_finding(out: &mut dyn Write, id: FindingId, tracked: &TrackedFinding) -> io::Result<()> {
    let Finding {
        summary, behavior, ..
    } = &tracked.finding;
    writeln!(
        out,
        "  {} [{:?}] {:?}: {summary}",
        id.0,
        tracked.severity(),
        tracked.disposition
    )?;
    if let Some(behavior) = behavior {
        writeln!(out, "      {behavior}")?;
    }
    writeln!(
        out,
        "      raised in {}, last seen in {}",
        tracked.raised_in, tracked.seen_in
    )?;
    if let Some(earlier) = tracked.caused_by {
        writeln!(out, "      introduced by the fix of finding {}", earlier.0)?;
    }
    for form in &tracked.restated {
        writeln!(out, "      also described as: {}", form.summary)?;
    }
    show_follow_up(out, tracked)?;
    for reopening in &tracked.reopened {
        let reason: Vec<_> = reopening.reason.iter().map(cite).collect();
        writeln!(
            out,
            "      reopened on {}, was {:?}: {}",
            reopening.seen_in,
            reopening.disposition,
            reason.join(", ")
        )?;
    }
    for reference in tracked.finding.evidence.iter().chain(&tracked.basis) {
        writeln!(out, "      evidence: {}", cite(reference))?;
    }
    for check in &tracked.relies_on {
        writeln!(
            out,
            "      considered again if the check `{check}` ceases to pass"
        )?;
    }
    Ok(())
}

fn cite(reference: &Reference) -> String {
    match reference {
        Reference::File { path, lines: None } => path.clone(),
        Reference::File {
            path,
            lines: Some((first, last)),
        } => format!("{path}:{first}-{last}"),
        Reference::Commit(id) => format!("commit {id}"),
        Reference::Check { name, attempt } => format!("check `{name}` in attempt {attempt}"),
        Reference::Attempt(attempt) => format!("attempt {attempt}"),
        Reference::Artifact(digest) => format!("artifact {}", digest.as_str()),
        Reference::Text(text) => format!("\"{text}\""),
        Reference::Unresolved { claimed, reason } => {
            format!("{} (NOT FOUND: {reason})", cite(claimed))
        }
    }
}

/// What is known about an agent, and nothing about the rest.
fn explain_agent(agent: &Agent) -> Vec<String> {
    let session = agent.session.as_ref().map(|id| format!("session {id}"));
    let known = [agent.model.clone(), agent.version.clone(), session];
    let known: Vec<_> = known.into_iter().flatten().collect();
    let Usage {
        input,
        cached,
        output,
        estimated_cost,
    } = &agent.usage;
    let cached = cached.map_or_else(String::new, |cached| format!(" ({cached} cached)"));
    let used = [
        input.map(|input| format!("{input} tokens in{cached}")),
        output.map(|output| format!("{output} out")),
        estimated_cost.map(|cost| format!("estimated at ${:.4} by the CLI", cost as f64 / 1e6)),
    ];
    let used: Vec<_> = used.into_iter().flatten().collect();
    let lines = [("agent", known), ("usage", used)].into_iter();
    lines
        .filter(|(_, parts)| !parts.is_empty())
        .map(|(what, parts)| format!("{what}: {}", parts.join(", ")))
        .collect()
}

fn show_output(out: &mut dyn Write, output: &Output, clone: &str) -> io::Result<()> {
    for flag in &output.flags {
        writeln!(out, "        a person has to authorize this: {flag:?}")?;
    }
    if let Some(summary) = &output.summary {
        writeln!(out, "        {summary}")?;
    }
    for line in output.result.iter().flat_map(explain_result) {
        writeln!(out, "        {}", line.replace('\n', "\n          "))?;
    }
    for execution in &output.executions {
        writeln!(
            out,
            "        `{}` took {} ms, exit code {:?}",
            execution.command, execution.milliseconds, execution.code
        )?;
        match execution.ending {
            Ending::Exited => {}
            Ending::TimedOut => writeln!(out, "          stopped at the time limit")?,
            Ending::Cancelled => writeln!(out, "          stopped, because the run was cancelled")?,
            Ending::Unseen => writeln!(
                out,
                "          INCOMPLETE: its supervisor was killed, so nobody saw its end. The logs may lack theirs"
            )?,
        }
        for log in [&execution.stdout, &execution.stderr] {
            writeln!(out, "          log {}{}", log.file, explain_log(log))?;
        }
    }
    if let Some(agent) = &output.agent {
        for line in explain_agent(agent) {
            writeln!(out, "        {line}")?;
        }
    }
    for what in &output.recovered {
        writeln!(out, "        recovery: {what}")?;
    }
    if let Some(resolution) = &output.resolution {
        show_resolution(
            out,
            resolution,
            clone,
            output.candidate.as_deref().unwrap_or("HEAD"),
        )?;
    }
    if let Some(files) = &output.files {
        show_files(out, files)?;
    }
    for (name, commit) in &output.kept {
        match name.ends_with("-commits") {
            true => writeln!(
                out,
                "        the implementer's own commits are kept, up to {commit}"
            )?,
            false => writeln!(
                out,
                "        what {name} left behind is kept in commit {commit}"
            )?,
        }
    }
    let timings = &output.timings;
    for (what, milliseconds) in [
        ("preparing the workspace", timings.workspace),
        ("making the candidate", timings.candidate),
    ] {
        if let Some(milliseconds) = milliseconds {
            writeln!(out, "        {what} took {milliseconds} ms")?;
        }
    }
    for Research {
        question,
        conclusions,
        sources,
        ..
    } in &output.notes.research
    {
        let sources: Vec<_> = sources.iter().map(|s| s.location.as_str()).collect();
        writeln!(
            out,
            "        research: {question} {conclusions} ({})",
            sources.join(", ")
        )?;
    }
    for feedback in &output.notes.feedback {
        writeln!(
            out,
            "        feedback: {}: {}",
            feedback.category, feedback.observation
        )?;
    }
    Ok(())
}

/// Where the files of a candidate are not what its implementer says about them.
fn show_files(out: &mut dyn Write, files: &Files) -> io::Result<()> {
    if files.listed.is_none() {
        writeln!(
            out,
            "        the implementer does not say which files it has changed"
        )?;
    }
    for (what, paths) in [
        (
            "changed, but not in the implementer's list",
            &files.unexpected,
        ),
        (
            "in the implementer's list, but not changed",
            &files.unchanged,
        ),
        ("included, although Git ignores it", &files.included),
        ("not included, because Git ignores it", &files.ignored),
    ] {
        for path in paths {
            writeln!(out, "        {what}: {path}")?;
        }
    }
    if files.omitted > 0 {
        writeln!(out, "        and {} more that Git ignores", files.omitted)?;
    }
    Ok(())
}

fn because(evidence: &[Reference]) -> String {
    let evidence: Vec<_> = evidence.iter().map(cite).collect();
    match evidence.is_empty() {
        true => " (NO EVIDENCE)".into(),
        false => format!(" ({})", evidence.join(", ")),
    }
}

fn judged(judgment: &Judgment) -> String {
    format!("{} -> {}", judgment.question, judgment.selected)
}

fn explain_ruling(ruling: &Ruling) -> String {
    format!(
        "{:?}{}, chose {:?}: {}",
        ruling.answer.conclusion,
        because(&ruling.answer.evidence),
        ruling.choice,
        judged(&ruling.judgment)
    )
}

/// What a stage came to, with everything that it bases that on.
fn explain_result(result: &StageResult) -> Vec<String> {
    let missing = |what: &Option<String>| what.iter().map(|m| format!("missing: {m}")).collect();
    match result {
        StageResult::Plan(plan) => {
            let mut lines: Vec<_> = missing(&plan.missing_information);
            lines.push(plan.content.trim_end().into());
            let assumed = plan.assumptions.iter();
            lines.extend(assumed.map(|judgment| format!("assumed: {}", judged(judgment))));
            lines
        }
        StageResult::CheckPlan(objections) if objections.is_empty() => vec!["accepted".into()],
        StageResult::CheckPlan(objections) => {
            let lines = objections.iter();
            lines
                .map(|o| format!("{:?}: {}", o.kind, o.summary))
                .collect()
        }
        StageResult::ArbitratePlan(arbitration) => {
            let mut lines: Vec<_> = missing(&arbitration.missing_information);
            lines.extend((1..).zip(&arbitration.rulings).map(|(n, ruling)| {
                let ruling = match ruling {
                    PlanRuling::Refuted { evidence } => format!("refuted{}", because(evidence)),
                    PlanRuling::Reconcile { instruction } => format!("to reconcile: {instruction}"),
                    PlanRuling::Proceed(judgment) => format!("overruled: {}", judged(judgment)),
                };
                format!("objection {n} {ruling}")
            }));
            lines
        }
        StageResult::Implement(candidate) => {
            let mut lines = vec![format!("candidate {}", candidate.commit)];
            let assess = candidate.inventory.keys();
            lines.extend(assess.map(|item| format!("{item} has to be assessed")));
            lines
        }
        StageResult::Test(checks) | StageResult::PreMerge(checks) => {
            let lines = checks.iter();
            lines
                .map(|(name, status)| format!("{name}: {status:?}"))
                .collect()
        }
        StageResult::Review(review) => {
            let raised = review.findings.iter().map(
                |Raised {
                     finding,
                     relation,
                     follow_up,
                     value,
                 }| {
                    let follow = follow_up
                        .as_ref()
                        .map(|f| format!(", follow up ({}) {}", f.when, f.action))
                        .unwrap_or_default();
                    let gain = value
                        .as_ref()
                        .map(|v| format!(", value: {v}"))
                        .unwrap_or_default();
                    let relation = match relation {
                        None | Some(Relation::New) => String::new(),
                        Some(Relation::Continues(id)) => format!(", continues finding {}", id.0),
                        Some(Relation::CausedByFixOf(id)) => {
                            format!(", caused by the fix of finding {}", id.0)
                        }
                    };
                    let (severity, summary) = (finding.severity, &finding.summary);
                    format!(
                        "raised [{severity:?}]{relation}: {summary}{}{follow}{gain}",
                        because(&finding.evidence)
                    )
                },
            );
            let assessed = review
                .assessments
                .iter()
                .map(|(item, assessment)| match assessment {
                    Assessment::Sound => format!("{item} is sound"),
                    Assessment::Equivalent(evidence) => {
                        format!("{item} is replaced{}", because(evidence))
                    }
                    Assessment::ValidationLost(what) => format!("{item} LOSES VALIDATION: {what}"),
                });
            let answered = review.rechecks.iter().map(|(id, recheck)| {
                let (what, evidence) = match recheck {
                    Recheck::Fixed { evidence } => ("is fixed", evidence),
                    Recheck::Holds { evidence } => ("stays as it is", evidence),
                    Recheck::Reopened {
                        evidence,
                        value: None,
                    } => ("is open again", evidence),
                    Recheck::Reopened { evidence, value } => {
                        return format!(
                            "reviewer asked to reopen finding {}, value: {}{}",
                            id.0,
                            value.as_deref().unwrap_or("unspecified"),
                            because(evidence)
                        );
                    }
                };
                format!("finding {} {what}{}", id.0, because(evidence))
            });
            let mut lines: Vec<_> = raised.chain(assessed).chain(answered).collect();
            if review.findings.is_empty() {
                lines.insert(0, "raised nothing".into());
            }
            lines
        }
        StageResult::Challenge(answers) => {
            let answers = answers.iter().map(|(id, answer)| {
                format!(
                    "finding {}: {:?}{}",
                    id.0,
                    answer.conclusion,
                    because(&answer.evidence)
                )
            });
            answers.collect()
        }
        StageResult::Arbitrate(rulings) => {
            let rulings = rulings
                .iter()
                .map(|(id, ruling)| format!("finding {}: {}", id.0, explain_ruling(ruling)));
            rulings.collect()
        }
        // The engine decides these, so they are among the decisions.
        StageResult::Verdict(_) | StageResult::Approve(_) => Vec::new(),
        StageResult::Merge(result) => vec![format!("{result:?}")],
    }
}

fn show_resolution(
    out: &mut dyn Write,
    resolution: &Resolution,
    clone: &str,
    now: &str,
) -> io::Result<()> {
    let Resolution {
        candidate,
        base,
        merged,
        lost,
    } = resolution;
    writeln!(
        out,
        "        the candidate resolves a conflict between {candidate} and the base {base}"
    )?;
    writeln!(
        out,
        "          what the implementer decided: git{clone} diff {merged} {now}"
    )?;
    if lost.is_empty() {
        writeln!(out, "          no change of either side is missing")?;
    }
    for loss in lost {
        let side = match loss.side {
            Side::Candidate => "the earlier candidate",
            Side::Target => "the target",
        };
        let how = if loss.whole { "ALL of" } else { "PART of" };
        writeln!(
            out,
            "          {}: {how} the change of {side} is gone ({} added lines are missing, {} removed ones are back)",
            loss.path, loss.added, loss.removed
        )?;
    }
    Ok(())
}

fn explain_log(log: &Log) -> String {
    let mut text = String::new();
    if log.omitted > 0 {
        let omitted = log.omitted;
        text = format!(", SHORTENED: {omitted} bytes were left out in the middle");
    }
    if log.open {
        text += ", CLOSED EARLY: something still wrote after the command had ended";
    }
    text
}

fn describe(entry: &Entry) -> String {
    match entry {
        Entry::Created { .. } => "created".into(),
        Entry::Event(Event::Started(work)) => {
            format!("started {} {}", work.attempt, work.stage.name())
        }
        Entry::Event(Event::Finished { attempt, end, .. }) => match end {
            End::Completed(result) => {
                format!("finished {attempt} {}", result.stage().name())
            }
            End::Incomplete(_) | End::FailedToStart(_) => format!("finished {attempt}"),
            end => format!("finished {attempt} without a result: {end:?}"),
        },
        Entry::Event(Event::TargetRead { moved, .. }) => match moved {
            true => "the target has moved".into(),
            false => "the target is still at the base".into(),
        },
        Entry::Event(Event::Refreshed {
            process, outcome, ..
        }) => match outcome {
            Refresh::Merged(candidate) => format!(
                "merged the new base {} into the candidate: {}",
                process.base, candidate.commit
            ),
            Refresh::Conflicts(paths) => format!(
                "the new base {} conflicts with the candidate: {paths:?}",
                process.base
            ),
        },
        Entry::Event(Event::NotRefreshed { problem, .. }) => match problem {
            Some(problem) => format!("not refreshed: {problem}"),
            None => "the target is at the base again".into(),
        },
        Entry::Event(Event::MergeChecked { attempt, found }) => {
            format!("looked for the merge of attempt {attempt}: {found:?}")
        }
        Entry::Event(Event::Resumed { .. }) => "resumed".into(),
        Entry::Event(Event::Decided { action, .. }) => format!("a person decided: {action:?}"),
        Entry::Event(Event::Authorized(a)) => format!(
            "{} authorized {} to approve tree {} on base {} in advance",
            a.granted_by, a.delegate, a.tree, a.base
        ),
        Entry::Event(Event::DelegatedAuthorized { grant, tree, .. }) => format!(
            "the delegate `{}` of {} approved the merge under advance authorization for tree {tree}",
            grant.delegate, grant.granted_by
        ),
        Entry::Event(Event::DelegatedFix { grant, message, .. }) => format!(
            "the delegate `{}` of {} asked for a correction: {message:?}",
            grant.delegate, grant.granted_by
        ),
        Entry::Event(Event::Delegated { grant, .. }) => {
            let (delegate, person) = (&grant.delegate, &grant.granted_by);
            format!("the delegate `{delegate}` of {person} approved the merge")
        }
    }
}

fn defect_severity(severity: Option<Severity>) -> String {
    match severity {
        Some(s) => format!("{s:?}"),
        None => "severity unspecified".into(),
    }
}

pub fn defect_list(
    out: &mut impl Write,
    defects: &[Defect],
    unreadable: &[String],
    json: bool,
) -> io::Result<()> {
    if json {
        return writeln!(
            out,
            "{}",
            json!({"defects":defects,"unreadable":unreadable})
        );
    }
    for d in defects {
        writeln!(
            out,
            "{} {} [{}] {}: {}",
            d.run,
            d.number,
            defect_severity(d.severity),
            d.recorded_at,
            d.message
        )?;
        writeln!(out, "    merged as {}", d.merge_commit)?;
        if !d.corrections.is_empty() {
            let times = d
                .corrections
                .iter()
                .map(|c| c.recorded_at.as_str())
                .collect::<Vec<_>>();
            writeln!(
                out,
                "    corrections: {}, at {}",
                times.len(),
                times.join(", ")
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind;

    struct Failing {
        error: ErrorKind,
        calls: usize,
    }

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            Err(self.error.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.calls += 1;
            Err(self.error.into())
        }
    }

    #[test]
    fn only_a_broken_pipe_stops_writes_and_flushes() {
        let failing = |error| Quiet {
            inner: Failing { error, calls: 0 },
            gone: false,
        };
        for flush_first in [false, true] {
            let mut out = failing(ErrorKind::BrokenPipe);
            if flush_first {
                out.flush().unwrap();
            }
            out.write_all(b"first").unwrap();
            out.write_all(b"second").unwrap();
            out.flush().unwrap();
            assert_eq!(out.inner.calls, 1);
        }
        let mut out = failing(ErrorKind::Other);
        assert_eq!(out.write_all(b"text").unwrap_err().kind(), ErrorKind::Other);
        assert_eq!(out.flush().unwrap_err().kind(), ErrorKind::Other);
    }
}
