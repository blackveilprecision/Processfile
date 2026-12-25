//! What the engine decided in one step, and why (§12). Derived from the run before and after an event, so the engine does
//! not have to know about it.

use crate::engine::{AttemptState, Run, StageResult, TrackedFinding, Validity};
use crate::model::{Limit, Process, Stage};
use crate::policy::Disposition;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub kind: Kind,
    pub outcome: Value,
    pub reason: Value,
    /// Positions in `Run::evidence`, which only ever grows.
    pub evidence: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// An attempt ended, but its result does not count, or is not known.
    Attempt,
    Finding,
    /// A decision under uncertainty, made by an agent and accepted by policy.
    Provisional,
    Verdict,
    Approval,
    /// A stage has to be repeated.
    Request,
    /// The base moved. Says what became stale, and how the process changed.
    Refresh,
    /// A person's retry added to a limit.
    Grant,
    Status,
}

/// The parts of the process that decisions depend on and that are different now. Planner and implementer are not among them:
/// a new definition of these applies from their next turn, and makes nothing stale.
fn changed(before: &Process, after: &Process) -> Vec<String> {
    let parts = |process: &Process| -> BTreeMap<String, Value> {
        let mut parts = BTreeMap::from(
            [
                ("plan_checker", json!(process.plan_checker)),
                ("reviewer", json!(process.reviewer)),
                ("challenger", json!(process.challenger)),
                ("arbiter", json!(process.arbiter)),
                ("environment", json!(process.environment)),
                ("blocking_severity", json!(process.blocking_severity)),
                ("approval_policy", json!(process.approval_policy)),
                ("real_runtime", json!(process.real_runtime)),
                ("limits", json!(process.limits)),
            ]
            .map(|(name, value)| (name.to_string(), value)),
        );
        let checks = process.checks.iter();
        parts.extend(checks.map(|(name, check)| (format!("checks.{name}"), json!(check))));
        parts
    };
    let (before, after) = (parts(before), parts(after));
    let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let different = names
        .into_iter()
        .filter(|n| before.get(*n) != after.get(*n));
    different.cloned().collect()
}

/// `before` is `None` for a new run.
pub fn decisions(before: Option<&Run>, after: &Run) -> Vec<Decision> {
    let mut decisions = Vec::new();
    let mut add = |kind, outcome: Value, reason: Value, evidence: Vec<usize>| {
        decisions.push(Decision {
            kind,
            outcome,
            reason,
            evidence,
        });
    };
    let known = before.map_or(0, |run| run.evidence().len());
    let new: Vec<usize> = (known..after.evidence().len()).collect();
    // The evidence of these stages that the computed evidence at `end` was based on.
    let basis = |stages: &[Stage], end: usize| -> Vec<usize> {
        let earlier = &after.evidence()[..end];
        let last = |stage| earlier.iter().rposition(|e| e.stage == stage);
        let valid = stages
            .iter()
            .filter(|stage| after.validity(**stage) == Validity::Valid);
        valid.filter_map(|stage| last(*stage)).collect()
    };

    if let Some(before) = before.filter(|run| run.process().base != after.process().base) {
        let known = |run: &Run| {
            let process = run.process();
            json!({ "base": process.base, "snapshot": process.snapshot,
                    "candidate": run.candidate().map(|c| &c.commit) })
        };
        let stale = Stage::ORDER.into_iter().filter_map(|stage| {
            let now = after.validity(stage);
            let lost = before.validity(stage) == Validity::Valid && now != Validity::Valid;
            lost.then(|| (stage.name(), json!(now)))
        });
        let reason = json!({
            "from": known(before),
            "process": changed(before.process(), after.process()),
            "stale": stale.collect::<serde_json::Map<_, _>>(),
        });
        add(Kind::Refresh, known(after), reason, Vec::new());
    }
    let ended = before
        .and_then(Run::under_way)
        .filter(|_| after.under_way().is_none());
    if let Some(work) = ended {
        let state = after.attempt(work.attempt);
        if state != AttemptState::Completed(Validity::Valid) {
            let failure = after.failures().get(&work.attempt);
            let reason =
                json!({ "stage": work.stage, "attempt": work.attempt, "failure": failure });
            add(Kind::Attempt, json!(state), reason, new.clone());
        }
    }
    for (id, tracked) in after.findings() {
        let earlier = before.and_then(|run| run.findings().get(id));
        let state = |t: &TrackedFinding| {
            let basis = (t.basis.clone(), t.relies_on.clone());
            (t.disposition, t.restated.len(), t.reopened.len(), basis)
        };
        if earlier.map(state) != Some(state(tracked)) {
            let outcome = json!({
                "finding": id,
                "disposition": tracked.disposition,
                "restated": tracked.restated.len(),
                "reopened": tracked.reopened.len(),
                "relies_on": tracked.relies_on,
            });
            add(Kind::Finding, outcome, json!(tracked.basis), new.clone());
        }
    }
    let known = before.map_or(0, |run| run.decisions().len());
    for decision in &after.decisions()[known..] {
        let outcome = json!(decision.judgment.selected);
        add(
            Kind::Provisional,
            outcome,
            json!(decision),
            new[..new.len().min(1)].to_vec(),
        );
    }
    for position in &new {
        match &after.evidence()[*position].result {
            StageResult::Verdict(verdict) => {
                let blocking: Vec<_> = after
                    .findings()
                    .iter()
                    .filter(|(_, t)| matches!(t.disposition, Disposition::Blocking { .. }))
                    .map(|(id, _)| id)
                    .collect();
                let stages = [Stage::Review, Stage::Challenge, Stage::Arbitrate];
                let reason = json!({ "blocking": blocking });
                let evidence = basis(&stages, *position);
                add(Kind::Verdict, json!(verdict), reason, evidence);
            }
            StageResult::Approve(approval) => {
                let outcome = json!({ "by_person": approval.by_person });
                let evidence = basis(&Stage::ORDER[..10], *position);
                add(Kind::Approval, outcome, json!(approval.reasons), evidence);
            }
            _ => {}
        }
    }
    let known = before.map_or(0, |run| run.requests().len());
    for request in &after.requests()[known..] {
        let outcome = json!({ "number": request.number, "stage": request.stage });
        let evidence = request.evidence.into_iter().collect();
        add(Kind::Request, outcome, json!(request.cause), evidence);
    }
    for limit in [
        Limit::Reconciliations,
        Limit::Replans,
        Limit::Refreshes,
        Limit::StageAttempts,
    ] {
        let now = after.allowance(limit);
        if before.is_some_and(|run| now.granted > run.allowance(limit).granted) {
            let reason = json!({ "configured": now.configured, "used": now.used });
            let outcome = json!({ "limit": limit, "granted": now.granted });
            add(Kind::Grant, outcome, reason, Vec::new());
        }
    }
    if before.is_none_or(|run| run.status() != after.status() || run.revision() != after.revision())
    {
        let reason = json!({ "revision": after.revision() });
        add(Kind::Status, json!(after.status()), reason, new);
    }
    decisions
}
