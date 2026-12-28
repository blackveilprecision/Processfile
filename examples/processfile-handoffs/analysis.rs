use super::*;

const CLASSES: [&str; 6] = [
    "active",
    "hold",
    "contention",
    "capacity",
    "unknown",
    "avoidable",
];
const GAPS: [&str; 6] = [
    "ready_to_review_requested",
    "ready_to_check_started",
    "review_requested_to_started",
    "decision_requested_to_received",
    "received_to_recorded",
    "recorded_to_resumed",
];
const BOUNDS: [&str; 2] = [
    "implement_end_to_review_record",
    "wait_end_to_attempt_record",
];
type Counts = BTreeMap<String, i128>;
fn zeros(keys: &[&str]) -> Counts {
    keys.iter().map(|k| (k.to_string(), 0)).collect()
}
#[derive(Default, Serialize)]
struct Measure {
    count: usize,
    ms: i128,
    missing: usize,
}
#[derive(Serialize)]
struct Gap<'a> {
    kind: &'static str,
    from: Option<Time>,
    to: Option<Time>,
    candidate: &'a str,
    revision: u32,
    number: u32,
    #[serde(rename = "try")]
    attempt: u32,
}
#[derive(Serialize)]
struct Boundary {
    source: &'static str,
    kind: &'static str,
    from: Time,
    to: Option<Time>,
}
fn boundaries(r: &Run) -> Vec<Boundary> {
    let mut result = vec![];
    for (i, a) in r.attempts.iter().enumerate() {
        if a.stage == "implement"
            && a.result == "succeeded"
            && let Some(ms) = a.ms
        {
            let from = Time(a.from.0 + ms);
            let to = r.attempts[i + 1..]
                .iter()
                .find(|a| matches!(a.stage.as_str(), "plan" | "implement" | "review"))
                .filter(|a| a.stage == "review" && a.from >= from)
                .map(|a| a.from);
            result.push(Boundary {
                source: "export",
                kind: BOUNDS[0],
                from,
                to,
            })
        }
    }
    let mut waits: Vec<_> = r.waits.iter().chain(&r.pauses).collect();
    waits.sort_by_key(|w| w.from);
    for (i, w) in waits.iter().enumerate() {
        if let Some(from) = w.to {
            let to = r
                .attempts
                .iter()
                .find(|a| a.from >= from)
                .map(|a| a.from)
                .filter(|&end| waits.get(i + 1).is_none_or(|next| next.from > end));
            result.push(Boundary {
                source: "export",
                kind: BOUNDS[1],
                from,
                to,
            })
        }
    }
    result
}

struct Interval<'a> {
    from: Time,
    to: Time,
    class: &'a str,
    queue: bool,
}
#[derive(Serialize)]
struct Segment {
    from: Time,
    to: Time,
    class: &'static str,
    queue: Option<&'static str>,
}
fn partition(t: &Span, intervals: &[Interval]) -> Vec<Segment> {
    let mut cuts = BTreeSet::from([t.from, t.to]);
    for i in intervals {
        cuts.extend([i.from, i.to]);
    }
    let mut result = vec![];
    for (&from, &to) in cuts.iter().zip(cuts.iter().skip(1)) {
        let covers = |i: &Interval| i.from <= from && i.to >= to;
        let class = CLASSES
            .into_iter()
            .find(|&c| intervals.iter().any(|i| covers(i) && i.class == c))
            .unwrap_or("unknown");
        let queue = CLASSES.into_iter().find(|&c| {
            intervals
                .iter()
                .any(|i| i.queue && covers(i) && i.class == c)
        });
        result.push(Segment {
            from,
            to,
            class,
            queue,
        });
    }
    result
}

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
struct Key<'a> {
    candidate: &'a str,
    revision: u32,
    what: &'a str,
    number: u32,
    attempt: u32,
    stretch: u32,
}
type Endpoints<'a> = BTreeMap<&'a str, Vec<(Time, &'a Note)>>;
type Points<'a> = BTreeMap<Key<'a>, Endpoints<'a>>;

fn check_order(points: &Points, issues: &mut Vec<Value>) {
    // BTree order puts candidate first, then groups tries by activity and number.
    // Carry every earlier endpoint across missing events and try boundaries.
    let mut earlier = Vec::new();
    let mut last = None;
    for (key, entries) in points {
        let series = (key.candidate, key.revision, key.what, key.number);
        if last != Some(series) {
            earlier.clear();
            let ready = Key {
                what: "candidate",
                number: 1,
                attempt: 1,
                stretch: 1,
                ..*key
            };
            if key.what != "candidate"
                && let Some(p) = points.get(&ready)
            {
                earlier.extend_from_slice(&p["ready"])
            }
            last = Some(series);
        }
        for event in events(key.what) {
            if let Some(observed) = entries.get(event) {
                if observed.len() > 1 {
                    issues.extend(observed.iter().map(|(_, n)| n.issue("conflicting")));
                }
                for &(at, note) in observed {
                    for &(before, other) in &earlier {
                        if before > at {
                            issues
                                .extend([other.issue("out_of_order"), note.issue("out_of_order")]);
                        }
                    }
                }
                earlier.extend_from_slice(observed);
            }
        }
    }
}

#[derive(Default)]
struct Evidence<'a> {
    profile: Option<&'a Record>,
    invalid_action: bool,
    actions: Vec<&'a str>,
    disputed: bool,
    segments: Vec<Segment>,
    gaps: Vec<Gap<'a>>,
    boundaries: Vec<Boundary>,
}
fn observe<'a>(r: &Run, notes: &'a [Note], issues: &mut Vec<Value>) -> Evidence<'a> {
    let start = issues.len();
    let mut e = Evidence {
        boundaries: boundaries(r),
        ..Default::default()
    };
    let mut intervals = vec![];
    let mut points = Points::new();
    let mut profiles = vec![];
    let inside = |t: Time| r.time.from <= t && t <= r.time.to;
    for note in notes {
        match &note.record {
            Record::Run { .. } => profiles.push(note),
            Record::Intervention { at, kind, .. } => {
                if inside(*at) {
                    e.actions.push(kind)
                } else {
                    issues.push(note.issue("outside_run"));
                    e.invalid_action = true;
                }
            }
            Record::Interval {
                from,
                to,
                class,
                basis,
                ..
            } => {
                if !inside(*from) || !inside(*to) {
                    issues.push(note.issue("outside_run"))
                }
                if to <= from {
                    issues.push(note.issue("empty_interval"))
                }
                let queue = matches!(
                    basis.as_deref(),
                    Some(
                        "full"
                            | "reservation"
                            | "no_suitable_host"
                            | "missed_opening"
                            | "excess_reservation"
                            | "late_release"
                            | "queue"
                    )
                );
                intervals.push(Interval {
                    from: *from,
                    to: *to,
                    class,
                    queue,
                })
            }
            Record::Point {
                candidate,
                revision,
                what,
                number,
                attempt,
                stretch,
                event,
                at,
                ..
            } => {
                if !inside(*at) {
                    issues.push(note.issue("outside_run"))
                }
                let key = Key {
                    candidate,
                    revision: *revision,
                    what,
                    number: *number,
                    attempt: *attempt,
                    stretch: *stretch,
                };
                points
                    .entry(key)
                    .or_default()
                    .entry(event)
                    .or_default()
                    .push((*at, note));
            }
        }
    }
    match profiles.as_slice() {
        [only] => e.profile = Some(&only.record),
        [] => (),
        _ => issues.extend(profiles.iter().map(|n| n.issue("conflicting"))),
    }
    check_order(&points, issues);
    for (&key, p) in &points {
        let get = |name: &str| p.get(name).map(|x| x[0].0);
        let ready = points
            .get(&Key {
                what: "candidate",
                number: 1,
                attempt: 1,
                stretch: 1,
                ..key
            })
            .map(|p| p["ready"][0].0);
        let mut gap = |kind, from: Option<Time>, to: Option<Time>| {
            if from.is_some() || to.is_some() {
                e.gaps.push(Gap {
                    kind,
                    from,
                    to,
                    candidate: key.candidate,
                    revision: key.revision,
                    number: key.number,
                    attempt: key.attempt,
                })
            }
        };
        if matches!(key.what, "review" | "check") {
            let starts = p.get("started").map_or(&[][..], Vec::as_slice);
            let finishes = p.get("finished").map_or(&[][..], Vec::as_slice);
            match (starts, finishes) {
                ([(from, _)], [(to, _)]) if from <= to => intervals.push(Interval {
                    from: *from,
                    to: *to,
                    class: "active",
                    queue: false,
                }),
                ([], _) | (_, []) => issues.extend(
                    starts
                        .iter()
                        .chain(finishes)
                        .map(|(_, n)| n.issue("unpaired_activity")),
                ),
                _ => (), // check_order reports conflicting or reversed endpoints.
            }
            // Resumption adds active time without a new request or readiness gap.
            if key.stretch > 1 {
                continue;
            }
        }
        match key.what {
            "candidate" => {
                for (what, kind) in [("review", GAPS[0]), ("check", GAPS[1])] {
                    if !points.keys().any(|k| {
                        k.candidate == key.candidate
                            && k.revision == key.revision
                            && k.what == what
                            && k.attempt == 1
                            && k.stretch == 1
                    }) {
                        gap(kind, ready, None)
                    }
                }
            }
            "review" => {
                if key.attempt == 1 {
                    gap(GAPS[0], ready, get("requested"))
                }
                gap(GAPS[2], get("requested"), get("started"))
            }
            "check" if key.attempt == 1 => gap(GAPS[1], ready, get("started")),
            "decision" => {
                gap(GAPS[3], get("requested"), get("received"));
                gap(GAPS[4], get("received"), get("recorded"));
                gap(GAPS[5], get("recorded"), get("resumed"));
            }
            _ => (),
        }
    }
    e.disputed = issues.len() != start;
    if e.disputed {
        intervals.clear();
        e.gaps.clear()
    }
    e.segments = partition(&r.time, &intervals);
    e
}
#[derive(Serialize)]
struct Actions {
    with_coverage: usize,
    without_coverage: usize,
    counts: Counts,
}
impl Default for Actions {
    fn default() -> Self {
        Self {
            with_coverage: 0,
            without_coverage: 0,
            counts: zeros(&[
                "required_gate",
                "required_escalation",
                "routine_action",
                "repeated_approval",
            ]),
        }
    }
}
impl Actions {
    fn add(&mut self, e: &Evidence) {
        if !e.invalid_action
            && matches!(
                e.profile,
                Some(Record::Run {
                    interventions_complete: true,
                    ..
                })
            )
        {
            self.with_coverage += 1
        } else {
            self.without_coverage += 1
        }
        for &kind in &e.actions {
            *self.counts.get_mut(kind).unwrap() += 1
        }
    }
}
#[derive(Default, Serialize)]
struct Attempts {
    failed_starts: usize,
    repeats: usize,
    retries: usize,
    rework: usize,
    unattributed: usize,
    missing_turns: usize,
}
impl Attempts {
    fn add(&mut self, r: &Run) {
        let mut seen = BTreeSet::new();
        let mut succeeded = BTreeSet::new();
        for (i, a) in r.attempts.iter().enumerate() {
            let stage = a.stage.as_str();
            if a.result == "not_started" {
                self.failed_starts += 1
            }
            if a.turn.as_ref().is_some_and(|t| t.missing.is_some()) {
                self.missing_turns += 1
            }
            if !seen.insert(stage) {
                self.repeats += 1;
                let prev = &r.attempts[i - 1];
                if prev.stage == stage
                    && matches!(
                        prev.result.as_str(),
                        "not_started"
                            | "interrupted"
                            | "incomplete"
                            | "usage_limited"
                            | "blocked"
                            | "no_capacity"
                            | "refused"
                    )
                {
                    self.retries += 1
                } else if matches!(stage, "plan" | "implement") && succeeded.contains(stage) {
                    self.rework += 1
                } else {
                    self.unattributed += 1
                }
            }
            if a.result == "succeeded" {
                succeeded.insert(stage);
            }
        }
    }
}
#[derive(Default, Serialize)]
struct Queue {
    total_ms: i128,
    by_class: Counts,
    beside_active: Counts,
}
#[derive(Default, Serialize)]
struct Group {
    ended: usize,
    merged: usize,
    incomplete: usize,
    incomplete_ms: i128,
    disputed: usize,
    without_run_record: usize,
    with_queue: usize,
    without_queue: usize,
    elapsed_ms: i128,
    classes: Counts,
    queue: Option<Queue>,
    gaps: BTreeMap<&'static str, Measure>,
    boundaries: BTreeMap<&'static str, Measure>,
    eligibility: Counts,
    interventions: Actions,
    routine_interventions: Actions,
    approvals: Counts,
    skipped_checks: i128,
    unknown_skipped_checks: usize,
    defects: Counts,
    attempts: Attempts,
    counters: Counters,
    #[serde(skip)]
    changes: BTreeMap<String, String>,
}
impl Group {
    fn new() -> Self {
        Self {
            classes: zeros(&CLASSES),
            eligibility: zeros(&["routine", "not_routine", "unknown"]),
            approvals: zeros(&["person", "delegate", "policy"]),
            gaps: GAPS.map(|k| (k, Measure::default())).into(),
            boundaries: BOUNDS.map(|k| (k, Measure::default())).into(),
            ..Default::default()
        }
    }
    fn timing(&mut self, e: &Evidence) {
        if e.disputed {
            self.disputed += 1
        }
        if e.segments.iter().any(|s| s.queue.is_some()) {
            self.with_queue += 1
        } else {
            self.without_queue += 1
        }
        for s in &e.segments {
            let ms = i128::from(s.to.0 - s.from.0);
            self.elapsed_ms += ms;
            *self.classes.get_mut(s.class).unwrap() += ms;
            if let Some(c) = s.queue {
                let q = self.queue.get_or_insert_with(|| Queue {
                    total_ms: 0,
                    by_class: zeros(&CLASSES[2..]),
                    beside_active: zeros(&CLASSES[2..]),
                });
                q.total_ms += ms;
                *q.by_class.get_mut(c).unwrap() += ms;
                if s.class == "active" {
                    *q.beside_active.get_mut(c).unwrap() += ms
                }
            }
        }
        for (kind, m) in &mut self.gaps {
            let mut spans = vec![];
            for g in e.gaps.iter().filter(|g| g.kind == *kind) {
                if let (Some(a), Some(b)) = (g.from, g.to) {
                    spans.push((a.0, b.0));
                    m.count += 1
                } else {
                    m.missing += 1
                }
            }
            spans.sort();
            let mut end = i64::MIN;
            for (a, b) in spans {
                m.ms += i128::from((b - a.max(end)).max(0));
                end = end.max(b);
            }
        }
        for b in &e.boundaries {
            let m = self.boundaries.get_mut(b.kind).unwrap();
            if let Some(to) = b.to {
                m.count += 1;
                m.ms += i128::from(to.0 - b.from.0)
            } else {
                m.missing += 1
            }
        }
    }
    fn add(&mut self, r: &Run, e: &Evidence) {
        self.ended += 1;
        self.timing(e);
        self.interventions.add(e);
        let (eligibility, quality, skipped) = if let Some(Record::Run {
            eligibility,
            quality,
            skipped_checks,
            ..
        }) = e.profile
        {
            (eligibility.as_str(), quality.as_str(), *skipped_checks)
        } else {
            self.without_run_record += 1;
            ("unknown", "unknown", None)
        };
        *self.eligibility.get_mut(eligibility).unwrap() += 1;
        if eligibility == "routine" {
            self.routine_interventions.add(e)
        }
        if let Some(n) = skipped {
            self.skipped_checks += i128::from(n)
        } else {
            self.unknown_skipped_checks += 1
        }
        if let Some(commit) = &r.merge_commit {
            self.merged += 1;
            // Count each change once. Adverse outcomes take precedence over acceptance.
            let rank = |q: &str| match q {
                "reverted" => 3,
                "regressed" => 2,
                "accepted" => 1,
                _ => 0,
            };
            let current = self
                .changes
                .entry(commit.clone())
                .or_insert_with(|| quality.into());
            if rank(quality) > rank(current) {
                *current = quality.into()
            }
        }
        if let Some(a) = &r.approval {
            *self.approvals.get_mut(&a.by).unwrap() += 1
        }
        for d in &r.defects {
            let severity = r
                .corrections
                .iter()
                .rev()
                .find(|c| c.defect == d.number)
                .map_or(&d.severity, |c| &c.severity);
            *self.defects.entry(severity.clone()).or_default() += 1;
        }
        self.attempts.add(r);
        self.counters.replans += r.counters.replans;
        self.counters.refreshes += r.counters.refreshes;
        self.counters.interruptions += r.counters.interruptions;
    }
    fn finish(self, days: f64) -> Value {
        let mut v = json!(self);
        for m in v["boundaries"].as_object_mut().unwrap().values_mut() {
            m["source"] = json!("export");
            m["not_found"] = m.as_object_mut().unwrap().remove("missing").unwrap();
        }
        let e = self.elapsed_ms;
        let c = self.classes["avoidable"];
        let u = self.classes["unknown"];
        let share = |n: i128| (e > 0).then(|| 10000 * n / e);
        v["coverage"] = json!(share(e - u));
        v["confirmed_share"] = json!(share(c));
        v["upper_share"] = json!(share(c + u));
        v["target"] = json!(if e == 0 {
            "not_applicable"
        } else if 10 * c >= e {
            "fail"
        } else if 10 * (c + u) < e {
            "pass"
        } else {
            "inconclusive"
        });
        let mut quality = zeros(&["accepted", "unknown", "reverted", "regressed"]);
        for q in self.changes.values() {
            *quality.get_mut(q).unwrap() += 1
        }
        v["per_day"] = json!({"lower":quality["accepted"] as f64/days,"upper":(quality["accepted"]+quality["unknown"]) as f64/days});
        v["quality"] = json!(quality);
        v
    }
}
#[derive(Serialize, Ord, PartialOrd, Eq, PartialEq)]
struct Cohort<'a> {
    snapshot: &'a str,
    rules: u32,
    complexity: &'a str,
    risk: &'a str,
    capacity: Option<u32>,
}
pub(super) fn report(
    data: &Export,
    notes: &BTreeMap<&str, Vec<Note>>,
    since: Time,
    until: Time,
    private: bool,
    issues: &mut Vec<Value>,
) -> Value {
    let mut all = Group::new();
    let mut groups = BTreeMap::new();
    let mut runs = vec![];
    let mut outside = 0;
    for r in &data.runs {
        let t = &r.time;
        let rows = &notes[r.run.as_str()];
        let status = if t.from >= until || (t.ended && t.to < since) {
            "outside_period"
        } else if !t.ended || t.to >= until {
            "incomplete"
        } else {
            "ended"
        };
        let e = if status == "ended" {
            observe(r, rows, issues)
        } else {
            let mut profiles = rows
                .iter()
                .filter(|n| matches!(n.record, Record::Run { .. }));
            let profile = profiles
                .next()
                .map(|n| &n.record)
                .filter(|_| profiles.next().is_none());
            Evidence {
                profile,
                ..Default::default()
            }
        };
        if private {
            runs.push(json!({
                "run": r.run, "status": status, "disputed": e.disputed,
                "export": {
                    "source": "export", "time": r.time, "attempts": r.attempts,
                    "waits": r.waits, "pauses": r.pauses, "why": r.why,
                },
                "observations": {"source": "observed", "entries": rows},
                "segments": e.segments, "gaps": e.gaps, "boundaries": e.boundaries,
            }));
        }
        if status == "outside_period" {
            outside += 1;
            continue;
        }
        let (complexity, risk, capacity) = match e.profile {
            Some(Record::Run {
                complexity,
                risk,
                capacity,
                ..
            }) => (complexity.as_str(), risk.as_str(), *capacity),
            _ => ("unknown", "unknown", None),
        };
        let key = Cohort {
            snapshot: &r.snapshot,
            rules: r.rules,
            complexity,
            risk,
            capacity,
        };
        for group in [&mut all, groups.entry(key).or_insert_with(Group::new)] {
            if status == "incomplete" {
                group.incomplete += 1;
                group.incomplete_ms += i128::from(t.to.min(until).0 - t.from.0);
            } else {
                group.add(r, &e)
            }
        }
    }
    let days = (until.0 - since.0) as f64 / 86400000.;
    let cohorts: Vec<_> = groups
        .into_iter()
        .map(|(key, g)| json!({"key":key,"summary":g.finish(days)}))
        .collect();
    let mut v = json!({
        "since": since, "until": until, "days": days,
        "all": all.finish(days), "cohorts": cohorts,
        "outside_period": outside, "unreadable": data.unreadable.len(),
        "units": "UTC epoch milliseconds, shares and coverage per 10000",
        "scope": concat!(
            "Ended readable runs only. Exports lack request and receipt times and do not ",
            "classify elapsed time. Queue overlaps classes. Uncovered intervention counts ",
            "are lower bounds."
        ),
    });
    if private {
        v["runs"] = json!(runs)
    }
    v
}
