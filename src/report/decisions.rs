use super::*;
use processfile::model::Confidence;
use serde::Serialize;
use std::cmp::Reverse;

#[derive(Serialize)]
pub struct Row {
    run: String,
    number: usize,
    #[serde(flatten)]
    decision: ProvisionalDecision,
    superseded: bool,
    settled: bool,
    routine: bool,
    feedback: Vec<Feedback>,
}

pub fn rows(run: Run, feedback: Vec<Feedback>) -> Vec<Row> {
    let mut by_decision = BTreeMap::<_, Vec<_>>::new();
    for entry in feedback {
        by_decision
            .entry(entry.decision as usize)
            .or_default()
            .push(entry);
    }
    run.decisions()
        .iter()
        .enumerate()
        .map(|(i, decision)| {
            let number = i + 1;
            let feedback = by_decision.remove(&number).unwrap_or_default();
            let settled = feedback
                .iter()
                .rev()
                .find_map(|f| f.kind.settles())
                .unwrap_or(false);
            let routine = matches!(decision.subject, Subject::Plan(_))
                && decision.judgment.confidence == Confidence::High
                && !decision.judgment.lasting_consequences;
            Row {
                run: run.id().into(),
                number,
                superseded: superseded(&run, &decision.subject),
                decision: decision.clone(),
                settled,
                routine,
                feedback,
            }
        })
        .collect()
}

pub fn list(
    out: &mut dyn Write,
    mut rows: Vec<Row>,
    unreadable: &[String],
    all: bool,
    as_json: bool,
) -> io::Result<()> {
    // A stable sort keeps newer runs first and numbers ascending within each run.
    rows.sort_by_key(|row| {
        let j = &row.decision.judgment;
        Reverse((j.lasting_consequences, j.confidence))
    });
    if as_json {
        return writeln!(
            out,
            "{:#}",
            json!({"decisions":rows,"unreadable":unreadable})
        );
    }
    let mut hidden = [0; 3];
    for row in rows {
        let marks = [row.superseded, row.settled, row.routine];
        if !all && let Some(index) = marks.iter().position(|&mark| mark) {
            hidden[index] += 1;
            continue;
        }
        write!(out, "Run {}, decision {}", row.run, row.number)?;
        let names = ["superseded", "settled", "routine"]
            .into_iter()
            .zip(marks)
            .filter_map(|(name, mark)| mark.then_some(name))
            .collect::<Vec<_>>();
        if !names.is_empty() {
            write!(out, " [{}]", names.join(", "))?;
        }
        writeln!(out)?;
        show_decision(out, &row.decision, row.superseded)?;
        for entry in &row.feedback {
            show_feedback(out, entry)?;
        }
    }
    if !all {
        let [superseded, settled, routine] = hidden;
        writeln!(
            out,
            "Not listed: {superseded} superseded, {settled} settled, {routine} routine. Use --all to see them."
        )?;
    }
    Ok(())
}
