//! The content-free record shared by local measurements and exports.
use super::*;
use crate::Trouble;
use processfile::config::{RuntimeKind, is_model_name};
use processfile::model::Severity;
use processfile::policy::Disposition;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[path = "summary.rs"]
mod summary;

fn model(s: &str) -> bool {
    is_model_name(s)
        && !s.starts_with(['/', '.'])
        && !s.split('/').any(|part| part == "..")
        && !s.contains(":/")
        && !s.contains("//")
        && !s.to_ascii_lowercase().starts_with("file:")
}

fn version(s: &str) -> bool {
    s.len() <= 40
        && s.starts_with(|c: char| c.is_ascii_digit())
        && s.contains('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
}

fn timestamp(s: &str) -> bool {
    static TIME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}Z$")
            .unwrap()
    });
    TIME.is_match(s)
}

// Apply the same grammar to values from the store and from other machines.
macro_rules! checked {
    ($name:ident,$valid:expr) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        struct $name(String);
        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                if ($valid)(value.as_str()) {
                    Ok(Self(value))
                } else {
                    Err(concat!("invalid ", stringify!($name)))
                }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}
checked!(Id, |s: &str| (1..=64).contains(&s.len())
    && s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)));
checked!(Commit, |s: &str| (1..=64).contains(&s.len())
    && s.bytes().all(|b| b.is_ascii_alphanumeric()));
checked!(Hash, |s: &str| s.len() == 64
    && s.bytes().all(|b| b.is_ascii_hexdigit()));
checked!(Time, timestamp);
checked!(Model, model);
checked!(Version, |s: &str| s == "unrecognized" || version(s));

fn model_name(s: String) -> Model {
    Model::try_from(s).unwrap_or_else(|_| Model("unrecognized".into()))
}
fn cli_version(s: &str) -> Version {
    Version(
        s.split_whitespace()
            .find(|w| version(w))
            .unwrap_or("unrecognized")
            .into(),
    )
}

mod stage_name {
    use super::*;
    pub fn serialize<S: serde::Serializer>(stage: &Stage, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&stage.name())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Stage, D::Error> {
        let name = String::deserialize(d)?;
        Stage::ORDER
            .into_iter()
            .find(|s| s.name() == name)
            .ok_or_else(|| serde::de::Error::custom("invalid stage"))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    run: Id,
    state: String,
    why: Option<String>,
    cancelled: bool,
    merge: String,
    base: Commit,
    merge_commit: Option<Commit>,
    snapshot: Hash,
    rules: u32,
    events: Vec<Hash>,
    time: Span,
    waits: Vec<Interval>,
    pauses: Vec<Interval>,
    attempts: Vec<Attempt>,
    counters: Counters,
    findings: Vec<FindingCount>,
    defects: Vec<Defect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    corrections: Vec<Correction>,
    approval: Option<Approval>,
    usage_total: Totals,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Span {
    from: Time,
    to: Time,
    ms: i64,
    ended: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Interval {
    from: Time,
    to: Option<Time>,
    ms: Option<i64>,
    why: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    number: u32,
    #[serde(with = "stage_name")]
    stage: Stage,
    from: Time,
    ms: Option<i64>,
    result: String,
    objections: Option<usize>,
    turn: Option<Turn>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    missing: Option<String>,
    model: Option<Model>,
    cli: Option<RuntimeKind>,
    cli_version: Option<Version>,
    input: Option<u64>,
    cached: Option<u64>,
    output: Option<u64>,
    estimated_cost: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Counters {
    plan_corrections: u32,
    reconciliations: u32,
    test_repairs: u32,
    pre_merge_repairs: u32,
    review_rejections: u32,
    replans: u32,
    refreshes: u32,
    interruptions: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FindingCount {
    severity: String,
    disposition: String,
    count: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Defect {
    number: u32,
    severity: String,
    recorded_at: Time,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Correction {
    defect: u32,
    after_defects: u32,
    severity: String,
    recorded_at: Time,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    by: String,
    counts: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Totals {
    input: Total,
    cached: Total,
    output: Total,
    estimated_cost: Total,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Total {
    total: Option<u128>,
    missing: usize,
}
fn reason(status: &Status) -> Option<String> {
    Some(
        match status {
            Status::Paused { reason, .. } => match reason {
                PauseReason::Capacity(_) => "no_capacity",
                PauseReason::Blocked(_) => "blocked",
                PauseReason::UsageLimited { .. } => "usage_limited",
                PauseReason::RetriesExhausted(_) => "retries_exhausted",
            },
            Status::AwaitingHuman(wait) => match wait {
                Wait::Approval(_) => "approval",
                Wait::MissingInformation(_) => "missing_information",
                Wait::PlanDeadlock(_) => "plan_deadlock",
                Wait::Limit(_) => "limit",
                Wait::UnknownMergeOutcome => "unknown_merge",
            },
            _ => return None,
        }
        .into(),
    )
}

fn disposition(d: Disposition) -> &'static str {
    match d {
        Disposition::Open => "open",
        Disposition::Disputed => "disputed",
        Disposition::Blocking { replan: true } => "blocking_replan",
        Disposition::Blocking { replan: false } => "blocking",
        Disposition::Rejected => "rejected",
        Disposition::PreExisting => "pre_existing",
        Disposition::Nonblocking => "nonblocking",
        Disposition::Allowed => "allowed",
        Disposition::Minor => "minor",
        Disposition::Fixed => "fixed",
    }
}
fn severity(s: Severity) -> String {
    format!("{s:?}").to_ascii_lowercase()
}

impl Totals {
    fn new(attempts: &[Attempt]) -> Self {
        let sum = |field: fn(&Turn) -> Option<u64>| {
            let mut total = None;
            let mut missing = 0;
            for t in attempts.iter().filter_map(|a| a.turn.as_ref()) {
                if let Some(n) = field(t) {
                    *total.get_or_insert(0) += u128::from(n)
                } else {
                    missing += 1
                }
            }
            Total { total, missing }
        };
        Self {
            input: sum(|t| t.input),
            cached: sum(|t| t.cached),
            output: sum(|t| t.output),
            estimated_cost: sum(|t| t.estimated_cost),
        }
    }
}

fn turn(store: &Store, a: &one_run::Attempt) -> Option<Turn> {
    let (agent, why) = one_run::turn(store, a)?;
    let mut t = Turn {
        missing: None,
        model: None,
        cli: None,
        cli_version: None,
        input: None,
        cached: None,
        output: None,
        estimated_cost: None,
    };
    if let Some((agent, snapshot)) = agent {
        t.cli = store
            .snapshot(&snapshot)
            .ok()
            .and_then(|s| s.config().ok())
            .and_then(|c| c.runtimes.get(&agent.runtime).map(|r| r.kind));
        t.model = agent.model.map(model_name);
        t.cli_version = agent.version.as_deref().map(cli_version);
        t.input = agent.usage.input;
        t.cached = agent.usage.cached;
        t.output = agent.usage.output;
        t.estimated_cost = agent.usage.estimated_cost;
    } else {
        t.missing = Some(why.replace(' ', "_"));
    }
    Some(t)
}

fn record(store: &Store, id: &str) -> Result<Record, Failure> {
    let (run, history) = store.timed_history(id)?;
    let (first, start) = &history[0];
    let (last, end) = history.last().unwrap();
    let events = store
        .event_digests(id)?
        .into_iter()
        .take(history.len())
        .map(|d| Hash::try_from(d.as_str().to_owned()))
        .collect::<Result<_, _>>()?;
    let spans = |key| {
        one_run::spans(&history, key)
            .into_iter()
            .map(|s| {
                Ok(Interval {
                    from: s.from.to_owned().try_into()?,
                    to: s.to.map(|t| Time::try_from(t.to_owned())).transpose()?,
                    ms: s.ms,
                    why: serde_json::from_value(s.outcome.clone())
                        .ok()
                        .as_ref()
                        .and_then(reason),
                })
            })
            .collect::<Result<Vec<_>, Failure>>()
    };
    let attempts = one_run::attempts(&history, run.failures())
        .iter()
        .map(|a| {
            Ok(Attempt {
                number: a.number,
                stage: a.stage,
                from: a.start.0.recorded_at.clone().try_into()?,
                ms: a.elapsed,
                result: a.result.into(),
                objections: a.objections,
                turn: turn(store, a),
            })
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    let mut findings = BTreeMap::new();
    for f in run.findings().values() {
        *findings
            .entry((severity(f.severity()), disposition(f.disposition)))
            .or_insert(0) += 1;
    }
    let mut defects = vec![];
    let mut corrections = vec![];
    let level = |s: Option<Severity>| s.map(severity).unwrap_or_else(|| "unspecified".into());
    for d in store.defects(id)? {
        let mut current = d.first.map_or(d.severity, |w| w.severity);
        defects.push(Defect {
            number: d.number,
            severity: level(current),
            recorded_at: d.recorded_at.try_into()?,
        });
        for c in d.corrections {
            current = c.severity.or(current);
            corrections.push((
                c.number,
                Correction {
                    defect: d.number,
                    after_defects: c.after_defects,
                    severity: level(current),
                    recorded_at: c.recorded_at.try_into()?,
                },
            ));
        }
    }
    corrections.sort_by_key(|(number, _)| *number);
    let approval = approval(&run, other_rules(Some(last))).map(|(by, counts)| Approval {
        by: match by {
            ApprovedBy::ByPerson(true) => "person",
            ApprovedBy::ByPerson(false) => "policy",
            ApprovedBy::ByDelegate(_) | ApprovedBy::ByAuthorizedDelegate { .. } => "delegate",
        }
        .into(),
        counts,
    });
    let merge_commit = one_run::merged(&run)
        .cloned()
        .map(Commit::try_from)
        .transpose()?;
    let c = run.counters();
    Ok(Record {
        run: id.to_owned().try_into()?,
        state: state_word(run.status()).into(),
        why: reason(run.status()),
        cancelled: run.is_cancelled(),
        merge: if merge_commit.is_some() {
            "merged"
        } else if one_run::unknown(&run).is_some() {
            "unknown"
        } else {
            "not_merged"
        }
        .into(),
        base: run.process().base.clone().try_into()?,
        merge_commit,
        snapshot: run.process().snapshot.as_str().to_owned().try_into()?,
        rules: last.rules,
        events,
        time: Span {
            from: first.recorded_at.clone().try_into()?,
            to: last.recorded_at.clone().try_into()?,
            ms: end - start,
            ended: matches!(run.status(), Status::Completed | Status::Stopped),
        },
        waits: spans("AwaitingHuman")?,
        pauses: spans("Paused")?,
        usage_total: Totals::new(&attempts),
        attempts,
        counters: Counters {
            plan_corrections: c.plan_corrections,
            reconciliations: c.reconciliations,
            test_repairs: c.test_repairs,
            pre_merge_repairs: c.pre_merge_repairs,
            review_rejections: c.review_rejections,
            replans: c.replans,
            refreshes: c.refreshes,
            interruptions: c.interruptions,
        },
        findings: findings
            .into_iter()
            .map(|((severity, d), count)| FindingCount {
                severity,
                disposition: d.into(),
                count,
            })
            .collect(),
        defects,
        corrections: corrections.into_iter().map(|(_, c)| c).collect(),
        approval,
    })
}

const RESULTS: &[&str] = &[
    "under_way",
    "succeeded",
    "rejected_plan",
    "refused",
    "checks_not_passed",
    "target_moved",
    "not_merged",
    "unknown",
    "incomplete",
    "interrupted",
    "not_started",
    "usage_limited",
    "blocked",
    "no_capacity",
];
const REASONS: &[&str] = &[
    "blocked",
    "usage_limited",
    "retries_exhausted",
    "approval",
    "missing_information",
    "plan_deadlock",
    "limit",
    "unknown_merge",
    "no_capacity",
];
const MISSING: &[&str] = &["under_way", "nothing_recorded", "record_unreadable"];
const DISPOSITIONS: &[&str] = &[
    "open",
    "disputed",
    "blocking",
    "blocking_replan",
    "rejected",
    "pre_existing",
    "nonblocking",
    "allowed",
    "minor",
    "fixed",
];
const SEVERITIES: [&str; 4] = ["low", "medium", "high", "critical"];

impl Record {
    fn severity<'a>(&'a self, d: &'a Defect) -> &'a str {
        self.corrections
            .iter()
            .rev()
            .find(|c| c.defect == d.number)
            .map_or(&d.severity, |c| &c.severity)
    }

    // Only fixed vocabulary may pass through an import to either renderer.
    fn valid(&self) -> bool {
        let why = |s: &Option<String>| s.as_deref().is_none_or(|w| REASONS.contains(&w));
        !self.events.is_empty()
            && matches!(
                self.state.as_str(),
                "running" | "paused" | "awaiting_human" | "completed" | "stopped"
            )
            && why(&self.why)
            && matches!(self.merge.as_str(), "merged" | "not_merged" | "unknown")
            && (self.merge == "merged") == self.merge_commit.is_some()
            && self
                .waits
                .iter()
                .chain(&self.pauses)
                .all(|s| why(&s.why) && s.ms.is_some() == s.to.is_some())
            && self
                .approval
                .as_ref()
                .is_none_or(|a| matches!(a.by.as_str(), "person" | "delegate" | "policy"))
            && self
                .defects
                .iter()
                .all(|d| d.severity == "unspecified" || SEVERITIES.contains(&d.severity.as_str()))
            && self
                .corrections
                .windows(2)
                .all(|pair| pair[0].after_defects <= pair[1].after_defects)
            && self.corrections.iter().all(|c| {
                (c.severity == "unspecified" || SEVERITIES.contains(&c.severity.as_str()))
                    && c.after_defects as usize <= self.defects.len()
                    && self.defects[..c.after_defects as usize]
                        .iter()
                        .any(|d| d.number == c.defect)
            })
            && self.findings.iter().all(|f| {
                SEVERITIES.contains(&f.severity.as_str())
                    && DISPOSITIONS.contains(&f.disposition.as_str())
            })
            && self.attempts.iter().all(|a| {
                RESULTS.contains(&a.result.as_str())
                    && a.turn
                        .as_ref()
                        .is_none_or(|t| t.missing.as_deref().is_none_or(|w| MISSING.contains(&w)))
            })
    }

    fn rejected(&self) -> usize {
        self.attempts
            .iter()
            .filter(|a| a.result == "rejected_plan")
            .count()
    }

    fn show(&self, out: &mut dyn Write) -> io::Result<()> {
        use one_run::{Contribution, duration};
        write!(out, "Run {}: {}", self.run, self.state)?;
        if let Some(w) = &self.why {
            write!(out, " ({w})")?
        }
        if self.cancelled {
            write!(out, " cancelled")?
        }
        writeln!(
            out,
            "\n  Base: {}\n  Snapshot: {}, rules {}",
            self.base, self.snapshot, self.rules
        )?;
        match &self.merge_commit {
            Some(c) => writeln!(out, "  Merged as: {c}")?,
            None => writeln!(out, "  Merge: {}", self.merge.replace('_', " "))?,
        }
        if let Some(a) = &self.approval {
            writeln!(
                out,
                "  Approval: {} (counts: {})",
                a.by,
                match a.counts {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                }
            )?;
        } else {
            writeln!(out, "  Approval: none")?
        }
        writeln!(
            out,
            "Time from {} to {}: {}{}",
            self.time.from,
            self.time.to,
            duration(self.time.ms),
            if self.time.ended {
                ""
            } else {
                " so far; the run has not ended"
            }
        )?;
        for (title, spans) in [
            ("Waiting for a person", &self.waits),
            ("Pauses for technical reasons", &self.pauses),
        ] {
            writeln!(out, "{title}")?;
            let mut total = 0i128;
            for s in spans {
                write!(
                    out,
                    "  {} from {}",
                    s.why.as_deref().unwrap_or("unknown"),
                    s.from
                )?;
                if let (Some(to), Some(ms)) = (&s.to, s.ms) {
                    total += i128::from(ms);
                    writeln!(out, " to {to}, {}", duration(ms))?;
                } else {
                    writeln!(out, ", open")?
                }
            }
            if spans.iter().any(|s| s.ms.is_none()) {
                writeln!(out, "  Total: incomplete")?
            } else if let Ok(ms) = i64::try_from(total) {
                writeln!(out, "  Total: {}", duration(ms))?
            }
        }
        let mut all = Vec::new();
        for stage in Stage::ORDER {
            let group: Vec<_> = self.attempts.iter().filter(|a| a.stage == stage).collect();
            if group.is_empty() {
                continue;
            }
            writeln!(out, "{}: {} attempt(s)", stage.name(), group.len())?;
            for a in group {
                write!(
                    out,
                    "  attempt {}: {}, {}",
                    a.number,
                    a.ms.map(duration)
                        .unwrap_or_else(|| format!("open since {}", a.from)),
                    a.result
                )?;
                if let Some(n) = a.objections {
                    write!(out, ", {n} objections")?
                }
                writeln!(out)?;
                if let Some(t) = &a.turn {
                    let cli = match t.cli {
                        Some(RuntimeKind::Codex) => "codex",
                        Some(RuntimeKind::ClaudeCode) => "claude-code",
                        Some(RuntimeKind::Mock) => "mock",
                        None => "unknown",
                    };
                    let model = t.model.as_ref().map_or("unknown", |m| &m.0);
                    let version = t.cli_version.as_ref().map_or("unknown", |v| &v.0);
                    let reason = t
                        .missing
                        .as_deref()
                        .unwrap_or("not reported")
                        .replace('_', " ");
                    let c = Contribution {
                        stage,
                        usage: Usage {
                            input: t.input,
                            cached: t.cached,
                            output: t.output,
                            estimated_cost: t.estimated_cost,
                        },
                        missing: format!("attempt {} ({}, {reason})", a.number, stage.name()),
                    };
                    one_run::show_usage(out, &format!("  {model}, {cli} {version}"), &[&c])?;
                    all.push(c);
                }
            }
        }
        writeln!(out, "Rejected plans: {}", self.rejected())?;
        for (name, n) in json!(self.counters).as_object().unwrap() {
            writeln!(out, "  {name}: {n}")?
        }
        writeln!(out, "Findings")?;
        for f in &self.findings {
            writeln!(out, "  {} {}: {}", f.severity, f.disposition, f.count)?
        }
        writeln!(out, "Defects: {}", self.defects.len())?;
        for d in &self.defects {
            writeln!(out, "  {} {} {}", d.number, self.severity(d), d.recorded_at)?;
            for c in self.corrections.iter().filter(|c| c.defect == d.number) {
                writeln!(out, "    corrected {} {}", c.recorded_at, c.severity)?;
            }
        }
        writeln!(out, "Usage and estimated cost")?;
        one_run::totals(out, &all)?;
        let u = &self.usage_total;
        writeln!(
            out,
            "  Missing attempts: input {}, cached {}, output {}, cost {}",
            u.input.missing, u.cached.missing, u.output.missing, u.estimated_cost.missing
        )
    }
}

pub fn execute(
    id: Option<&str>,
    from: &[PathBuf],
    baseline: &[PathBuf],
    json: bool,
) -> Result<u8, Trouble> {
    let mut group = if from.is_empty() {
        let mut local = summary::Group::default();
        let store = Store::open_read_only(&crate::home()?)?;
        if let Some(id) = id {
            let store = store
                .as_ref()
                .ok_or_else(|| Failure::from(processfile::store::Error::NoSuchRun(id.into())))?;
            local.runs.push(record(store, id)?);
        } else if let Some(store) = store {
            for id in store.run_ids()? {
                match record(&store, &id) {
                    Ok(r) => local.runs.push(r),
                    Err(e) => {
                        eprintln!("{id}: {e}");
                        local
                            .unreadable
                            .insert(Id::try_from(id).map_err(Failure::from)?);
                    }
                }
            }
        }
        local
    } else {
        summary::read(from)?
    };
    group
        .runs
        .sort_by(|a, b| (&a.time.from, &a.run).cmp(&(&b.time.from, &b.run)));
    let comparison = if baseline.is_empty() {
        None
    } else {
        Some(summary::read(baseline)?)
    };
    let mut out = stdout();
    group.show(&mut out, comparison.as_ref(), json, id.is_some())?;
    out.flush()?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readme_lists_the_export_vocabulary() {
        let readme = include_str!("../../README.md");
        for (field, words) in [
            ("result", RESULTS),
            ("why", REASONS),
            ("missing", MISSING),
            ("severity", &SEVERITIES[..]),
            ("disposition", DISPOSITIONS),
        ] {
            let row = format!("| `{field}` | `{}` |", words.join("`, `"));
            assert!(readme.lines().any(|line| line == row), "{row}");
        }
    }

    #[test]
    fn recorded_names_and_imports_use_the_same_grammar() {
        for s in [
            "provider/model@v1",
            "name[1m]",
            "provider/model:free",
            "name:tag",
            "host:5000/name",
            &"a".repeat(100),
        ] {
            assert_eq!(model_name(s.into()).0, s);
            assert_eq!(serde_json::from_value::<Model>(json!(s)).unwrap().0, s);
        }
        for s in [
            &*"x".repeat(101),
            "a b",
            "/home/x/model",
            "../model",
            "a/../b",
            "-x",
            "file:///home/alice/private/model",
            "FILE:home/alice/model",
            "C:/Users/Alice/private/model",
            "c:/model",
            "gguf:/home/alice/model",
            "a//b",
        ] {
            assert_eq!(model_name(s.into()).0, "unrecognized");
            assert!(serde_json::from_value::<Model>(json!(s)).is_err());
        }
    }
    #[test]
    fn keep_only_version_words() {
        for (s, v) in [
            ("codex-cli 0.179.0", "0.179.0"),
            ("2.1.358 (Claude Code)", "2.1.358"),
            ("codex-cli 0.180.0-alpha.1", "0.180.0-alpha.1"),
            ("/home/ada/bin.old says 7", "unrecognized"),
        ] {
            assert_eq!(cli_version(s).0, v)
        }
    }
}
