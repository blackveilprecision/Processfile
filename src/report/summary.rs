//! Combine exports before computing any statistics.
use super::*;
use serde::de::IgnoredAny;
use std::collections::BTreeSet;

#[derive(Default, Serialize)]
pub(super) struct Group {
    pub(super) runs: Vec<Record>,
    pub(super) unreadable: BTreeSet<Id>,
}

#[derive(Deserialize)]
struct Header {
    version: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    version: u32,
    runs: Vec<Record>,
    unreadable: Vec<Id>,
    #[serde(rename = "summary")]
    _summary: Option<IgnoredAny>,
    #[serde(rename = "baseline")]
    _baseline: Option<IgnoredAny>,
}

fn load(path: &Path) -> Result<Import, Failure> {
    let bytes = fs::read(path)?;
    let header: Header = serde_json::from_slice(&bytes)?;
    if header.version != 1 {
        return Err(format!("unsupported metrics version {}", header.version).into());
    }
    let mut data: Import = serde_json::from_slice(&bytes)?;
    for r in &mut data.runs {
        if !r.valid() {
            return Err(format!("invalid record for run {}", r.run).into());
        }
        r.usage_total = Totals::new(&r.attempts);
    }
    Ok(data)
}

pub(super) fn read(paths: &[PathBuf]) -> Result<Group, Trouble> {
    let mut group = Group::default();
    let mut copies: BTreeMap<Id, Vec<Record>> = BTreeMap::new();
    for path in paths {
        let data = load(path).map_err(|e| Trouble::Invalid(format!("{}: {e}", path.display())))?;
        debug_assert_eq!(data.version, 1);
        group.unreadable.extend(data.unreadable);
        for r in data.runs {
            copies.entry(r.run.clone()).or_default().push(r)
        }
    }
    for (id, records) in copies {
        group.unreadable.remove(&id);
        group.runs.push(combine(records).ok_or_else(|| {
            Trouble::Invalid(format!("exports contradict each other about run {id}"))
        })?);
    }
    Ok(group)
}

// Compare even the superseded copies at each length. Defects have an
// independent append-only history. Approval validity depends on the reader.
fn extend<T: PartialEq>(longest: &mut Vec<T>, mut other: Vec<T>) -> bool {
    if other.len() > longest.len() {
        std::mem::swap(longest, &mut other)
    }
    longest.starts_with(&other)
}

fn agree(a: &mut Option<bool>, b: Option<bool>) -> bool {
    if a.is_none() {
        *a = b
    }
    b.is_none() || *a == b
}

fn combine(mut copies: Vec<Record>) -> Option<Record> {
    copies.sort_by_key(|r| r.events.len());
    let mut defects = Vec::new();
    let mut best: Option<Record> = None;
    for mut r in copies {
        if !extend(&mut defects, std::mem::take(&mut r.defects)) {
            return None;
        }
        if let Some(old) = &mut best {
            if !r.events.starts_with(&old.events) {
                return None;
            }
            if old.events.len() == r.events.len() {
                if let (Some(a), Some(b)) = (&mut old.approval, &mut r.approval) {
                    if !agree(&mut a.counts, b.counts) {
                        return None;
                    }
                    b.counts = a.counts;
                }
                if *old != r {
                    return None;
                }
            }
        }
        best = Some(r);
    }
    let mut best = best?;
    best.defects = defects;
    Some(best)
}

#[derive(Serialize)]
struct Summary<'a> {
    runs: usize,
    unreadable: usize,
    merged: usize,
    states: BTreeMap<&'a str, usize>,
    cancelled: usize,
    versions: Vec<ProcessVersion<'a>>,
    measures: Vec<Measure>,
}
#[derive(Serialize)]
struct ProcessVersion<'a> {
    snapshot: &'a Hash,
    rules: u32,
    runs: usize,
}

#[derive(Serialize)]
struct Measure {
    measure: String,
    runs: usize,
    missing_attempts: Option<usize>,
    median: Option<f64>,
    p90: Option<f64>,
}
#[derive(Serialize)]
struct Difference<'a> {
    measure: &'a str,
    median: Option<f64>,
    p90: Option<f64>,
}

fn statistics(mut values: Vec<f64>) -> (Option<f64>, Option<f64>) {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return (None, None);
    }
    (
        Some((values[(n - 1) / 2] + values[n / 2]) / 2.),
        (n >= 10).then(|| values[(9 * n).div_ceil(10) - 1]),
    )
}

fn measures(merged: &[&Record]) -> Vec<Measure> {
    let mut rows = Vec::new();
    let mut add =
        |name: &str, missing_attempts: Option<usize>, field: &dyn Fn(&Record) -> Option<f64>| {
            let values: Vec<_> = merged.iter().filter_map(|r| field(r)).collect();
            let runs = values.len();
            let (median, p90) = statistics(values);
            rows.push(Measure {
                measure: name.into(),
                runs,
                missing_attempts,
                median,
                p90,
            });
        };
    add("time_to_merge_ms", None, &|r| {
        r.time.ended.then_some(r.time.ms as f64)
    });
    add("time_without_waits_and_pauses_ms", None, &|r| {
        let idle = r
            .waits
            .iter()
            .chain(&r.pauses)
            .map(|s| s.ms.map(i128::from))
            .sum::<Option<i128>>()?;
        r.time
            .ended
            .then_some((i128::from(r.time.ms) - idle) as f64)
    });
    add("attempts", None, &|r| Some(r.attempts.len() as f64));
    add("repeated_attempts", None, &|r| {
        let stages: BTreeSet<_> = r.attempts.iter().map(|a| a.stage).collect();
        Some((r.attempts.len() - stages.len()) as f64)
    });
    add("rejected_plans", None, &|r| Some(r.rejected() as f64));
    add("repairs", None, &|r| {
        Some(f64::from(r.counters.test_repairs) + f64::from(r.counters.pre_merge_repairs))
    });
    add("review_rejections", None, &|r| {
        Some(r.counters.review_rejections.into())
    });
    add("replans", None, &|r| Some(r.counters.replans.into()));
    for s in std::iter::once("").chain(SEVERITIES).chain(["unspecified"]) {
        let suffix = if s.is_empty() {
            String::new()
        } else {
            format!("_{s}")
        };
        if s != "unspecified" {
            add(&format!("findings{suffix}"), None, &|r| {
                Some(
                    r.findings
                        .iter()
                        .filter(|f| s.is_empty() || f.severity == s)
                        .map(|f| f64::from(f.count))
                        .sum(),
                )
            });
        }
        add(&format!("defects{suffix}"), None, &|r| {
            Some(
                r.defects
                    .iter()
                    .filter(|d| s.is_empty() || d.severity == s)
                    .count() as f64,
            )
        });
    }
    let mut usage = |name, field: fn(&Totals) -> &Total| {
        let missing = merged.iter().map(|r| field(&r.usage_total).missing).sum();
        add(name, Some(missing), &|r| {
            let t = field(&r.usage_total);
            t.total.filter(|_| t.missing == 0).map(|n| n as f64)
        });
    };
    usage("input_tokens", |u| &u.input);
    usage("cached_tokens", |u| &u.cached);
    usage("output_tokens", |u| &u.output);
    usage("estimated_cost", |u| &u.estimated_cost);
    rows
}

impl Group {
    fn summary(&self) -> Summary<'_> {
        let mut versions = BTreeMap::new();
        let mut states = BTreeMap::from([
            ("running", 0),
            ("paused", 0),
            ("awaiting_human", 0),
            ("completed", 0),
            ("stopped", 0),
        ]);
        let mut merged = Vec::new();
        for r in &self.runs {
            *versions.entry((&r.snapshot, r.rules)).or_insert(0) += 1;
            if r.merge == "merged" {
                merged.push(r)
            } else {
                *states.entry(&r.state).or_default() += 1
            }
        }
        Summary {
            runs: self.runs.len(),
            unreadable: self.unreadable.len(),
            merged: merged.len(),
            states,
            cancelled: self.runs.iter().filter(|r| r.cancelled).count(),
            versions: versions
                .into_iter()
                .map(|((snapshot, rules), runs)| ProcessVersion {
                    snapshot,
                    rules,
                    runs,
                })
                .collect(),
            measures: measures(&merged),
        }
    }

    fn ids(&self) -> BTreeSet<&Id> {
        self.unreadable
            .iter()
            .chain(self.runs.iter().map(|r| &r.run))
            .collect()
    }

    pub(super) fn show(
        &self,
        out: &mut dyn Write,
        baseline: Option<&Self>,
        json: bool,
        single: bool,
    ) -> Result<(), Trouble> {
        if let Some(b) = baseline
            && let Some(id) = self.ids().intersection(&b.ids()).next()
        {
            return Err(Trouble::Invalid(format!("run {id} is in both groups")));
        }
        let summary = self.summary();
        let other = baseline.map(Self::summary);
        let differences: Vec<_> = other
            .iter()
            .flat_map(|s| &s.measures)
            .zip(&summary.measures)
            .map(|(b, a)| Difference {
                measure: &a.measure,
                median: a.median.zip(b.median).map(|(x, y)| x - y),
                p90: a.p90.zip(b.p90).map(|(x, y)| x - y),
            })
            .collect();
        if json {
            #[derive(Serialize)]
            struct Export<'a> {
                version: u32,
                #[serde(flatten)]
                group: &'a Group,
                summary: &'a Summary<'a>,
                #[serde(skip_serializing_if = "Option::is_none")]
                baseline: Option<Value>,
            }
            let export = Export {
                version: 1,
                group: self,
                summary: &summary,
                baseline: other
                    .as_ref()
                    .map(|s| json!({"summary":s,"differences":differences})),
            };
            writeln!(
                out,
                "{}",
                serde_json::to_string_pretty(&export).map_err(Failure::from)?
            )?;
        } else {
            if other.is_none() {
                for r in &self.runs {
                    r.show(out)?
                }
                for id in &self.unreadable {
                    writeln!(out, "Unreadable run {id}")?
                }
            }
            if !single {
                summary.show(out, other.as_ref(), &differences)?
            }
        }
        Ok(())
    }
}

impl Summary<'_> {
    fn heading(&self, out: &mut dyn Write, title: &str) -> io::Result<()> {
        writeln!(
            out,
            "{title}: {} runs, {} unreadable, {} merged, {} cancelled",
            self.runs, self.unreadable, self.merged, self.cancelled
        )?;
        for (state, count) in &self.states {
            write!(out, "  {state} {count}")?
        }
        writeln!(out)?;
        for v in &self.versions {
            writeln!(
                out,
                "  Snapshot {}, rules {}: {} runs",
                v.snapshot, v.rules, v.runs
            )?
        }
        Ok(())
    }
    fn show(
        &self,
        out: &mut dyn Write,
        other: Option<&Self>,
        differences: &[Difference],
    ) -> io::Result<()> {
        self.heading(out, "Current")?;
        if let Some(b) = other {
            b.heading(out, "Baseline")?
        }
        writeln!(
            out,
            "Merged runs (estimated cost in millionths of a dollar)"
        )?;
        write!(out, "{:<40} {:>36}", "Measure", "Current")?;
        if other.is_some() {
            write!(out, " {:>36} {:>16}", "Baseline", "Difference")?
        }
        writeln!(out)?;
        for (i, m) in self.measures.iter().enumerate() {
            let b = other.map(|s| &s.measures[i]);
            for p90 in [false, true] {
                if p90 && m.p90.is_none() && b.is_none_or(|v| v.p90.is_none()) {
                    continue;
                }
                let cell = |v: &Measure| {
                    let value = if p90 { v.p90 } else { v.median }
                        .map_or("unknown".into(), |n| n.to_string());
                    let missing = v
                        .missing_attempts
                        .map_or(String::new(), |n| format!(", {n} missing attempts"));
                    format!("{value} (n={}{missing})", v.runs)
                };
                let label = if p90 { "P90" } else { "median" };
                write!(
                    out,
                    "{:<40} {:>36}",
                    format!("{} {label}", m.measure),
                    cell(m)
                )?;
                if let Some(b) = b {
                    let diff = &differences[i];
                    let n = if p90 { diff.p90 } else { diff.median };
                    write!(
                        out,
                        " {:>36} {:>16}",
                        cell(b),
                        n.map_or("unknown".into(), |x| format!("{x:+}"))
                    )?;
                }
                writeln!(out)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn middle_and_nearest_rank() {
        for (n, expected) in [
            (0, (None, None)),
            (9, (Some(5.), None)),
            (10, (Some(5.5), Some(9.))),
            (11, (Some(6.), Some(10.))),
        ] {
            assert_eq!(statistics((1..=n).rev().map(f64::from).collect()), expected)
        }
    }
    #[test]
    fn all_orders_keep_the_longest_consistent_list() {
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let collect = |lists: [Vec<&'static str>; 3]| {
                let mut d = vec![];
                order
                    .iter()
                    .all(|&i| extend(&mut d, lists[i].clone()))
                    .then_some(d)
            };
            assert_eq!(collect([vec!["low"], vec![], vec!["high"]]), None);
            assert_eq!(
                collect([vec![], vec!["low"], vec!["low", "high"]]),
                Some(vec!["low", "high"])
            );
        }
    }
    #[test]
    fn unknown_validity_is_compatible_with_either_answer() {
        for known in [true, false] {
            let mut counts = None;
            assert!(agree(&mut counts, Some(known)));
            assert!(agree(&mut counts, None));
            assert_eq!(counts, Some(known));
            assert!(!agree(&mut counts, Some(!known)));
        }
    }
}
