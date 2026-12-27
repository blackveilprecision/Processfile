#[path = "common/cli.rs"]
mod cli;

use cli::{APPROVAL, ASK, AUTOMATIC, Project, RUN, until};
use rusqlite::{Connection, types::Value};
use std::fs;
use std::process::Stdio;

fn database(project: &Project) -> Connection {
    Connection::open(project.home().join("processfile.db")).unwrap()
}

fn snapshot(project: &Project) -> (Vec<Vec<Value>>, Vec<std::path::PathBuf>, String, String) {
    let db = database(project);
    let mut data = Vec::new();
    for table in ["runs", "events", "decisions", "artifacts"] {
        let mut query = db
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .unwrap();
        let columns = query.column_count();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            data.push((0..columns).map(|i| row.get(i).unwrap()).collect());
        }
    }
    let mut files: Vec<_> = fs::read_dir(project.home().join("artifacts"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    (data, files, project.main(), project.changes())
}

fn report(project: &Project, run: &str) -> String {
    let before = snapshot(project);
    let result = project.cli(&["report", run]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(before, snapshot(project));
    result.text
}

#[test]
fn counts_retries_and_names_missing_usage() {
    let project = Project::new(&AUTOMATIC.replace("review:", "review:\n  - - exit: 1"));
    let text = report(&project, &project.run(0));
    for expected in [
        "review: 2 attempts",
        "plan: 1 attempt,",
        "did not succeed: incomplete: exit code 1",
        "Waiting for a person\n  none",
        "Total: input tokens unknown (of which cached unknown), output tokens unknown, estimated cost unknown",
        "attempt 5 (review,",
        "attempt 6 (review,",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(text.contains(&format!("Merged as: {}", project.main())));
    assert!(!text.contains("tokens 0") && !text.contains("$0"));
}

#[test]
fn approval_ends_a_ten_minute_wait() {
    let project = Project::new(APPROVAL);
    let run = project.run(11);
    let text = report(&project, &run);
    assert!(text.contains("This run has not ended"));
    assert!(text.contains("not ended (incomplete): approval of the merge"));
    assert!(text.contains("Total: incomplete"));
    project.decide(&run, "approve", 0);
    let inspected = project.inspect(&run);
    let events = inspected["events"].as_array().unwrap();
    let decision = events
        .iter()
        .find(|e| !e["entry"]["Event"]["Decided"].is_null())
        .unwrap();
    let db = database(&project);
    db.execute("DROP TRIGGER events_keep", []).unwrap();
    db.execute(
        "UPDATE events SET recorded_at = strftime('%Y-%m-%dT%H:%M:%fZ',
         1700000000 + sequence + CASE WHEN sequence >= ?1 THEN 599 ELSE 0 END, 'unixepoch')",
        [decision["sequence"].as_i64().unwrap()],
    )
    .unwrap();
    let text = report(&project, &run);
    assert!(text.contains("10m 0.000s: approval of the merge"), "{text}");
    assert!(text.contains("Total: 10m 0.000s"));
    let metrics = project.cli(&["metrics", &run]).text;
    assert!(metrics.contains("Total: 10m 0.000s"));
    assert!(metrics.contains("Approval: person"));
    assert_eq!(
        metrics.matches(": 1.000s, succeeded").count(),
        text.matches(": 1.000s, succeeded").count()
    );
    assert!(text.contains("approve, in answer to: approval of the merge, because"));
    assert!(text.contains(&format!(": 10m {}.000s\n", events.len() - 2)));
    let count = events
        .iter()
        .filter(|e| !e["entry"]["Event"]["Started"].is_null())
        .count();
    assert_eq!(text.matches("1 attempt, 1.000s").count(), count);
    assert_eq!(text.matches(": 1.000s, succeeded").count(), count);
}

#[test]
fn leaves_a_running_attempt_alone() {
    let script = AUTOMATIC.replace(
        "review:\n  - - return:",
        &format!("review:\n  - - run: '{ASK}'\n    - return:"),
    );
    let project = Project::new(&script);
    let mut child = project.start(&RUN);
    let asked = project.path("../asked");
    until("review", || asked.exists());
    let text = report(&project, &project.latest().unwrap());
    fs::remove_file(asked).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert!(text.contains("review: 1 attempt, incomplete"));
    let line = text.lines().find(|l| l.contains("attempt 5:")).unwrap();
    assert!(
        line.contains("started ") && line.ends_with(", under way, incomplete"),
        "{line}"
    );
}

#[test]
fn technical_pause_is_separate() {
    let project = Project::new(&AUTOMATIC.replace("review:", "review:\n  - - limit_usage: null"));
    let run = project.run(10);
    let text = report(&project, &run);
    assert!(text.contains("Waiting for a person\n  none"));
    assert!(text.contains("not ended (incomplete): review: usage limit"));
    assert!(text.contains("did not succeed: usage limit reached"));
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    let text = report(&project, &run);
    let pause = text
        .split_once("Pauses for technical reasons\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    assert!(pause.contains(" to ") && pause.contains("s: review: usage limit"));
}

#[test]
fn findings_rulings_and_decisions() {
    let project = Project::new(include_str!("../examples/greeting/dispute.yaml"));
    let run = project.run(11);
    let text = report(&project, &run);
    for expected in [
        "1 [High] Fixed",
        "2 [High] Allowed",
        "Ruling in attempt 13: Uncertain",
        "chose Proceed",
        "About finding 2: Does a script depend",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    project.decide(&run, "cancel", 12);
    let text = report(&project, &run);
    assert!(text.contains(": stopped\n  Reason: a person cancelled the run"));
    assert!(text.contains("cancel, in answer to: approval"));
}

#[test]
fn readable_with_other_rules_and_a_missing_record() {
    let project = Project::new(AUTOMATIC);
    let run = project.run(0);
    let db = database(&project);
    db.execute_batch("DROP TRIGGER events_keep; UPDATE events SET rules=99;")
        .unwrap();
    assert!(report(&project, &run).contains("other rules (99)"));
    let inspected = project.inspect(&run);
    let plan = inspected["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["content"]["Output"]["work"]["attempt"] == 1)
        .unwrap();
    let digest = plan["artifact"].as_str().unwrap();
    fs::remove_file(project.home().join(format!("artifacts/{digest}.json"))).unwrap();
    assert!(report(&project, &run).contains("attempt 1 (plan, record unreadable)"));
    assert_eq!(
        project.cli(&["report", "nobody"]).code,
        project.cli(&["inspect", "nobody"]).code
    );
}

#[test]
fn tells_rejected_plans_and_superseded_decisions_apart() {
    let a = "  - - return: { result: { Plan: { content: A, assumptions: [{ question: qa, selected: s, alternatives: [], confidence: High, consequences: null, correction: null, lasting_consequences: true }] } } }";
    let script = format!(
        "plan:
{a}
  - - return: {{ result: {{ Plan: {{ content: B, assumptions: [{{ question: qb, selected: s, alternatives: [], confidence: High, consequences: null, correction: null, lasting_consequences: false }}] }} }} }}
{a}
check_plan:
  - - exit: 1
  - - return: {{ result: {{ CheckPlan: [{{ kind: MissingRequirement, summary: one }}, {{ kind: WrongFact, summary: two }}] }} }}
  - - return: {{ result: {{ CheckPlan: [{{ kind: WrongFact, summary: two }}] }} }}
  - - return: {{ result: {{ CheckPlan: [] }} }}
implement:{}",
        AUTOMATIC.split_once("implement:").unwrap().1
    );
    let project = Project::new(&script);
    let run = project.run(11);
    let text = report(&project, &run);
    let metrics = project.cli(&["metrics", &run]).text;
    assert!(metrics.contains("Rejected plans: 2"));
    assert!(metrics.contains("rejected_plan, 2 objections"));
    for (attempt, expected) in [
        (2, "did not succeed: incomplete: exit code 1"),
        (3, "succeeded, rejected the plan with 2 objections"),
        (5, "succeeded, rejected the plan with 1 objection"),
        (7, "succeeded, accepted the plan"),
    ] {
        let prefix = format!("attempt {attempt}:");
        assert!(
            text.lines()
                .any(|line| line.trim_start().starts_with(&prefix) && line.ends_with(expected)),
            "{text}"
        );
    }
    for output in [text, project.cli(&["inspect", &run]).text] {
        assert!(output.contains("About the latest plan: qa"), "{output}");
        assert!(output.contains("About a superseded plan: qb"), "{output}");
        assert!(
            output.contains("a provisional decision of the plan has lasting consequences"),
            "{output}"
        );
    }

    let project = Project::new(&AUTOMATIC.replace(
        "assumptions: []",
        "assumptions: [{ question: only, selected: s, alternatives: [], confidence: High, consequences: null, correction: null, lasting_consequences: false }]",
    ));
    let run = project.run(0);
    for output in [report(&project, &run), project.cli(&["inspect", &run]).text] {
        assert!(output.contains("About the latest plan: only"), "{output}");
        assert!(!output.contains("superseded"), "{output}");
    }
}

fn gone() -> Stdio {
    // Shut down writes even if another child inherits a descriptor before we drop the reader.
    let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
    writer.shutdown(std::net::Shutdown::Write).unwrap();
    drop(reader);
    Stdio::from(std::os::fd::OwnedFd::from(writer))
}

fn reports(run: &str) -> [Vec<&str>; 16] {
    [
        vec!["decisions", "list"],
        vec!["decisions", "list", run],
        vec!["decisions", "list", "--json"],
        vec!["defect", "list"],
        vec!["defect", "list", run],
        vec!["defect", "list", "--json"],
        vec!["status"],
        vec!["status", "--json"],
        vec!["status", run],
        vec!["status", run, "--json"],
        vec!["inspect", run],
        vec!["inspect", run, "--json"],
        vec!["report", run],
        vec!["metrics"],
        vec!["metrics", run],
        vec!["metrics", run, "--json"],
    ]
}

#[test]
fn a_gone_reader_ends_quietly() {
    let project = Project::new(AUTOMATIC);
    let run = project.run(0);
    assert_eq!(
        project
            .cli(&["defect", "add", &run, "--message", "wrong"])
            .code,
        0
    );
    for args in reports(&run) {
        let output = project.command(&args).stdout(gone()).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    }
}

#[test]
fn a_gone_reader_preserves_errors() {
    let project = Project::new(AUTOMATIC);
    let run = project.run(0);
    assert_eq!(
        project
            .cli(&["defect", "add", &run, "--message", "wrong"])
            .code,
        0
    );
    let check = |args: &[&str], code, message: &str| {
        for stdout in [Stdio::piped(), gone()] {
            let output = project.command(args).stdout(stdout).output().unwrap();
            assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
            assert_eq!(output.stderr, message.as_bytes(), "{args:?}");
        }
    };
    for args in reports("nobody")
        .into_iter()
        .filter(|args| args.contains(&"nobody"))
    {
        if matches!(args[0], "status" | "defect" | "decisions") {
            check(&args, 2, "there is no run `nobody`\n");
        } else {
            check(&args, 1, "error: there is no run `nobody`\n");
        }
    }

    // Text inspection reads this file after printing the status.
    fs::write(
        project.home().join("runs").join(&run).join("cleaned.json"),
        "bad",
    )
    .unwrap();
    check(
        &["inspect", &run],
        1,
        "error: expected value at line 1 column 1\n",
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_reported() {
    let project = Project::new(AUTOMATIC);
    let run = project.run(0);
    assert_eq!(
        project
            .cli(&["defect", "add", &run, "--message", "wrong"])
            .code,
        0
    );
    for args in reports(&run) {
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let output = project.command(&args).stdout(full).output().unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {error}");
        assert!(error.starts_with("error:"), "{error}");
        assert!(error.contains("No space left on device"), "{error}");
        assert!(!error.contains("panicked"), "{error}");
    }
}
