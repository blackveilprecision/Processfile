//! Offline analysis. Only validated fields may reach the report or diagnostics.
mod analysis;
use clap::Parser;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    process::ExitCode,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    metrics: PathBuf,
    #[arg(long)]
    observations: Vec<PathBuf>,
    #[arg(long)]
    since: String,
    #[arg(long)]
    until: String,
    #[arg(long)]
    runs: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(try_from = "String")]
struct Time(i64);
impl TryFrom<String> for Time {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        thread_local! {
            static DB: Connection = Connection::open_in_memory().unwrap();
        }
        // Round trip to reject normalized dates. Keep milliseconds out of floating point.
        let err = "invalid UTC timestamp";
        if s.len() != 24 || s.get(11..13).is_none_or(|h| h >= "24") {
            return Err(err);
        }
        DB.with(|db| {
            db.query_row(
                "SELECT unixepoch(?1)*1000 + substr(?1,21,3)
                 WHERE strftime('%Y-%m-%dT%H:%M:%fZ',?1,'+0 days')=?1",
                [s],
                |row| row.get(0).map(Time),
            )
        })
        .map_err(|_| err)
    }
}

#[derive(Deserialize)]
struct Export {
    version: u32,
    runs: Vec<Run>,
    unreadable: Vec<String>,
}
#[derive(Deserialize)]
struct Run {
    run: String,
    snapshot: String,
    rules: u32,
    base: String,
    merge: String,
    merge_commit: Option<String>,
    events: Vec<String>,
    why: Option<String>,
    time: Span,
    attempts: Vec<Attempt>,
    waits: Vec<Wait>,
    pauses: Vec<Wait>,
    counters: Counters,
    approval: Option<Approval>,
    defects: Vec<Defect>,
    #[serde(default)]
    corrections: Vec<Correction>,
}
#[derive(Deserialize, Serialize)]
struct Span {
    from: Time,
    to: Time,
    ms: i64,
    ended: bool,
}
#[derive(Deserialize, Serialize)]
struct Wait {
    from: Time,
    to: Option<Time>,
    ms: Option<i64>,
    why: Option<String>,
}
#[derive(Deserialize, Serialize)]
struct Attempt {
    number: u32,
    stage: String,
    from: Time,
    ms: Option<i64>,
    result: String,
    #[serde(skip_serializing)]
    turn: Option<Turn>,
}
#[derive(Deserialize)]
struct Turn {
    missing: Option<String>,
}
#[derive(Deserialize)]
struct Approval {
    by: String,
}
#[derive(Deserialize, Default, Serialize)]
struct Counters {
    replans: u64,
    refreshes: u64,
    interruptions: u64,
}
#[derive(Deserialize)]
struct Defect {
    number: u32,
    severity: String,
    recorded_at: Time,
}
#[derive(Deserialize)]
struct Correction {
    defect: u32,
    severity: String,
    recorded_at: Time,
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
fn id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn hex(s: &str, min: usize) -> bool {
    (min..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
impl Run {
    fn valid(&self) -> bool {
        let commit = |s: &String| {
            (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
        };
        let why = |s: &Option<String>| s.as_deref().is_none_or(|w| REASONS.contains(&w));
        let severity =
            |s: &str| matches!(s, "low" | "medium" | "high" | "critical" | "unspecified");
        let t = &self.time;
        id(&self.run)
            && hex(&self.snapshot, 64)
            && self.events.iter().all(|e| hex(e, 64))
            && commit(&self.base)
            && self.merge_commit.as_ref().is_none_or(commit)
            && matches!(self.merge.as_str(), "merged" | "not_merged" | "unknown")
            && (self.merge == "merged") == self.merge_commit.is_some()
            && why(&self.why)
            && t.from <= t.to
            && t.to.0 - t.from.0 == t.ms
            && self.waits.iter().chain(&self.pauses).all(|w| {
                why(&w.why)
                    && w.ms == w.to.map(|end| end.0 - w.from.0)
                    && w.ms.is_none_or(|m| m >= 0)
            })
            && self.attempts.iter().all(|a| {
                processfile::model::Stage::ORDER
                    .iter()
                    .any(|s| s.name() == a.stage)
                    && RESULTS.contains(&a.result.as_str())
                    && a.ms.is_none_or(|m| {
                        m >= 0 && a.from.0.checked_add(m).is_some_and(|end| end <= t.to.0)
                    })
            })
            && self
                .approval
                .as_ref()
                .is_none_or(|a| matches!(a.by.as_str(), "person" | "delegate" | "policy"))
            && self
                .defects
                .iter()
                .all(|d| severity(&d.severity) && d.recorded_at >= t.from)
            && self.corrections.iter().all(|c| {
                severity(&c.severity)
                    && self
                        .defects
                        .iter()
                        .any(|d| d.number == c.defect && d.recorded_at <= c.recorded_at)
            })
            && [
                self.counters.replans,
                self.counters.interruptions,
                self.counters.refreshes,
            ]
            .iter()
            .all(|&n| n <= u32::MAX as u64)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "record", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    Point {
        run: String,
        candidate: String,
        revision: u32,
        what: String,
        #[serde(default = "one")]
        number: u32,
        #[serde(rename = "try", default = "one")]
        attempt: u32,
        #[serde(default = "one")]
        stretch: u32,
        event: String,
        at: Time,
        actor: String,
    },
    Interval {
        run: String,
        candidate: Option<String>,
        revision: Option<u32>,
        from: Time,
        to: Time,
        class: String,
        basis: Option<String>,
        actor: String,
    },
    Run {
        run: String,
        eligibility: String,
        complexity: String,
        risk: String,
        capacity: Option<u32>,
        quality: String,
        skipped_checks: Option<u32>,
        interventions_complete: bool,
    },
    Intervention {
        run: String,
        at: Time,
        kind: String,
    },
}
fn one() -> u32 {
    1
}
fn events(what: &str) -> &'static [&'static str] {
    match what {
        "candidate" => &["ready"],
        "review" => &["requested", "started", "finished"],
        "check" => &["started", "finished"],
        "decision" => &["requested", "received", "recorded", "resumed"],
        _ => &[],
    }
}
impl Record {
    fn checked_run(&self) -> Option<&str> {
        let role = |s: &str| {
            matches!(
                s,
                "engine" | "agent" | "check" | "person" | "delegate" | "unknown"
            )
        };
        let level = |s: &str| matches!(s, "low" | "medium" | "high" | "unknown");
        let (run, valid) = match self {
            Self::Point {
                run,
                candidate,
                revision,
                what,
                number,
                attempt,
                stretch,
                event,
                actor,
                ..
            } => (
                run,
                hex(candidate, 7)
                    && *revision > 0
                    && *number > 0
                    && *attempt > 0
                    && *stretch > 0
                    && (*stretch == 1 || matches!(event.as_str(), "started" | "finished"))
                    && role(actor)
                    && events(what).contains(&event.as_str())
                    && (what != "candidate" || (*number == 1 && *attempt == 1)),
            ),
            Self::Interval {
                run,
                candidate,
                revision,
                class,
                basis,
                actor,
                ..
            } => (
                run,
                role(actor)
                    && candidate.is_some() == revision.is_some()
                    && candidate.as_ref().is_none_or(|s| hex(s, 7))
                    && revision.is_none_or(|n| n > 0)
                    && matches!(
                        (class.as_str(), basis.as_deref()),
                        ("active", None)
                            | ("hold", Some("required_decision" | "usage_limit" | "policy"))
                            | ("contention", Some("full" | "reservation"))
                            | ("capacity", Some("no_suitable_host"))
                            | (
                                "avoidable",
                                Some(
                                    "missed_opening"
                                        | "excess_reservation"
                                        | "late_release"
                                        | "handoff"
                                )
                            )
                            | ("unknown", Some("queue" | "other"))
                    ),
            ),
            Self::Run {
                run,
                eligibility,
                complexity,
                risk,
                quality,
                ..
            } => (
                run,
                level(complexity)
                    && level(risk)
                    && matches!(eligibility.as_str(), "routine" | "not_routine" | "unknown")
                    && matches!(
                        quality.as_str(),
                        "accepted" | "reverted" | "regressed" | "unknown"
                    ),
            ),
            Self::Intervention { run, kind, .. } => (
                run,
                matches!(
                    kind.as_str(),
                    "required_gate"
                        | "required_escalation"
                        | "routine_action"
                        | "repeated_approval"
                ),
            ),
        };
        (valid && id(run)).then_some(run)
    }
}
#[derive(Serialize)]
struct Note {
    input: usize,
    line: usize,
    #[serde(flatten)]
    record: Record,
}
impl Note {
    fn issue(&self, code: &str) -> Value {
        json!({"input":self.input,"line":self.line,"code":code})
    }
}
fn execute(args: Args) -> Result<Value, String> {
    let since = Time::try_from(args.since)?;
    let until = Time::try_from(args.until)?;
    if since >= until {
        return Err("invalid period".into());
    }
    let bad = "input 0: invalid metrics export";
    let mut data: Export =
        serde_json::from_slice(&fs::read(args.metrics).map_err(|_| "input 0: read error")?)
            .map_err(|e| format!("input 0 line {}: invalid metrics export", e.line()))?;
    let mut notes = BTreeMap::new();
    if !matches!(data.version, 1 | 2) || !data.unreadable.iter().all(|s| id(s)) {
        return Err(bad.into());
    }
    data.runs.sort_by(|a, b| a.run.cmp(&b.run));
    for r in &data.runs {
        if !r.valid() || notes.insert(r.run.as_str(), Vec::new()).is_some() {
            return Err(bad.into());
        }
    }
    let mut seen = BTreeSet::new();
    let mut duplicates = 0;
    let mut issues = vec![];
    for (index, path) in args.observations.iter().enumerate() {
        let input = index + 1;
        let contents = fs::read(path).map_err(|_| format!("input {input}: read error"))?;
        for (index, bytes) in contents.split(|&b| b == b'\n').enumerate() {
            if bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let line = index + 1;
            let invalid = || format!("input {input} line {line}: invalid observation");
            let record: Record = serde_json::from_slice(bytes).map_err(|_| invalid())?;
            let rows = notes.get_mut(record.checked_run().ok_or_else(invalid)?);
            if !seen.insert(serde_json::to_vec(&record).unwrap()) {
                duplicates += 1;
                continue;
            }
            let note = Note {
                input,
                line,
                record,
            };
            if let Some(rows) = rows {
                rows.push(note)
            } else {
                issues.push(note.issue("unknown_run"))
            }
        }
    }
    let mut report = analysis::report(&data, &notes, since, until, args.runs, &mut issues);
    issues.sort_by_key(|i| {
        (
            i["input"].as_u64(),
            i["line"].as_u64(),
            i["code"].to_string(),
        )
    });
    issues.dedup();
    report["issues"] = json!(issues);
    report["duplicates"] = json!(duplicates);
    Ok(report)
}
fn main() -> ExitCode {
    let args = match Args::try_parse() {
        Ok(a) => a,
        Err(e) if !e.use_stderr() => e.exit(),
        Err(_) => {
            eprintln!("invalid arguments, see --help");
            return ExitCode::from(2);
        }
    };
    match execute(args) {
        Ok(report) => {
            println!("{report:#}");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
    }
}
