#[path = "common/cli.rs"]
mod cli;
use cli::{APPROVAL, ASK, AUTOMATIC, Project, RUN, until};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;

fn metrics(p: &Project, args: &[&str], code: i32) -> String {
    let snapshot = || {
        let db = fs::read(p.home().join("processfile.db")).ok();
        let mut files = Vec::new();
        for dir in [p.home(), p.home().join("artifacts")] {
            for entry in fs::read_dir(dir).into_iter().flatten() {
                let entry = entry.unwrap();
                match entry.file_name().to_str().unwrap() {
                    "diagnostics.jsonl" | "processfile.db-shm" => continue,
                    "processfile.db-wal" if entry.metadata().unwrap().len() == 0 => continue,
                    _ => files.push(entry.path()),
                }
            }
        }
        files.sort();
        (
            p.home().exists(),
            db,
            files,
            p.git(&["rev-parse", "HEAD"]),
            p.changes(),
        )
    };
    let before = snapshot();
    let result = p.command(&[&["metrics"], args].concat()).output().unwrap();
    assert_eq!(before, snapshot());
    assert_eq!(result.status.code(), Some(code), "{args:?}: {result:?}");
    if code != 0 {
        assert!(result.stdout.is_empty());
        return String::from_utf8(result.stderr).unwrap();
    }
    String::from_utf8(result.stdout).unwrap()
}

fn export(p: &Project, args: &[&str]) -> Value {
    serde_json::from_str(&metrics(p, &[args, &["--json"]].concat(), 0)).unwrap()
}

#[test]
fn no_initialization_or_migration() {
    let p = Project::new(AUTOMATIC);
    assert!(metrics(&p, &[], 0).contains("0 runs"));
    assert_eq!(export(&p, &[])["runs"], json!([]));
    assert!(metrics(&p, &["nobody"], 1).contains("no run"));
    assert!(!p.home().exists());
    fs::create_dir(p.home()).unwrap();
    let path = p.home().join("processfile.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../src/schema.sql")).unwrap();
    db.execute_batch("PRAGMA application_id=0x50724669; PRAGMA user_version=1; PRAGMA journal_mode=wal; INSERT INTO runs VALUES('old',1,1,'{}');").unwrap();
    drop(db);
    assert_eq!(export(&p, &[])["unreadable"], json!(["old"]));
    assert!(metrics(&p, &["old"], 1).contains("state version"));
    assert!(!p.home().join("artifacts").exists());
    let db = Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        1
    );
    db.execute_batch("PRAGMA user_version=999;").unwrap();
    drop(db);
    assert!(metrics(&p, &[], 2).contains("999"));
}

#[test]
fn open_and_failed_attempts_and_cancelled_pauses() {
    let p = Project::new(&AUTOMATIC.replace("review:", "review:\n  - - limit_usage: null"));
    let id = p.run(10);
    let paused = export(&p, &[&id]);
    assert_eq!(paused["runs"][0]["pauses"][0]["why"], "usage_limited");
    assert!(paused["runs"][0]["pauses"][0]["ms"].is_null());
    assert_eq!(paused["summary"]["states"]["paused"], 1);
    p.decide(&id, "cancel", 12);
    let stopped = export(&p, &[]);
    assert_eq!(stopped["summary"]["states"]["stopped"], 1);
    assert_eq!(stopped["summary"]["cancelled"], 1);
    assert_eq!(stopped["summary"]["merged"], 0);
    let p = Project::new("plan:\n  - - exit: 1\n  - - exit: 1\n  - - exit: 1");
    let id = p.run(10);
    let failed = export(&p, &[&id]);
    assert_eq!(failed["runs"][0]["why"], "retries_exhausted");
    assert_eq!(failed["runs"][0]["attempts"].as_array().unwrap().len(), 3);
    assert_eq!(failed["summary"]["merged"], 0);
    let p = Project::new(&AUTOMATIC.replacen(
        "plan:\n",
        &format!("plan:\n  - - run: '{ASK}'\n    - exit: 1\n"),
        1,
    ));
    let mut child = p.start(&RUN);
    let asked = p.path("../asked");
    until("planning", || asked.exists());
    let running = export(&p, &[]);
    fs::remove_file(asked).unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(running["summary"]["states"]["running"], 1);
    assert_eq!(running["runs"][0]["attempts"][0]["result"], "under_way");
    assert!(running["runs"][0]["attempts"][0]["ms"].is_null());
}

#[test]
fn combining_snapshots_and_comparing_disjoint_groups() {
    let p = Project::new(APPROVAL);
    let id = p.run(11);
    let waiting = export(&p, &[]);
    assert_eq!(waiting["summary"]["states"]["awaiting_human"], 1);
    assert_eq!(waiting["runs"][0]["waits"][0]["why"], "approval");
    assert!(waiting["runs"][0]["waits"][0]["ms"].is_null());
    p.decide(&id, "approve", 0);
    let merged = export(&p, &[&id]);
    let r = &merged["runs"][0];
    assert_eq!(r["approval"]["by"], "person");
    assert_eq!(r["merge_commit"], p.main());
    assert_eq!(r["findings"][0]["severity"], "high");
    assert_eq!(r["usage_total"]["input"]["total"], Value::Null);
    assert!(r["usage_total"]["input"]["missing"].as_u64().unwrap() > 0);
    let text = metrics(&p, &[&id], 0);
    assert!(
        text.contains("Total: input tokens unknown")
            && !text.contains("tokens 0")
            && !text.contains("$0")
    );
    assert_eq!(
        p.cli(&["defect", "add", &id, "--message", "defectMarker"])
            .code,
        0
    );
    let later = export(&p, &[]);
    assert_eq!(later["runs"][0]["defects"][0]["severity"], "unspecified");
    assert!(!later.to_string().contains("defectMarker"));
    let db = Connection::open(p.home().join("processfile.db")).unwrap();
    db.execute_batch("DROP TRIGGER events_keep; UPDATE events SET rules=99;")
        .unwrap();
    let old = export(&p, &[]);
    assert_eq!(old["runs"][0]["rules"], 99);
    assert!(old["runs"][0]["approval"]["counts"].is_null());

    let p = Project::new(AUTOMATIC);
    for (name, data) in [("wait", &waiting), ("merged", &merged), ("later", &later)] {
        p.write(name, &data.to_string())
    }
    for (a, b) in [("wait", "merged"), ("merged", "wait"), ("merged", "merged")] {
        assert_eq!(export(&p, &["--from", a, "--from", b]), merged);
    }
    assert_eq!(export(&p, &["--from", "later", "--from", "merged"]), later);
    for field in ["version", "events", "ms", "model"] {
        let mut bad = merged.clone();
        match field {
            "version" => bad[field] = json!(2),
            "events" => bad["runs"][0][field][0] = json!("0".repeat(64)),
            "model" => bad["runs"][0]["attempts"][0]["turn"][field] = json!("file:/private"),
            _ => bad["runs"][0]["time"][field] = json!(-9),
        }
        p.write("bad", &bad.to_string());
        let error = metrics(&p, &["--from", "merged", "--from", "bad"], 2);
        if matches!(field, "events" | "ms") {
            for part in [&id[..], "merged", "bad", "leave out"] {
                assert!(error.contains(part), "{error}");
            }
        }
    }
    assert!(metrics(&p, &["--from", "merged", "--baseline", "wait"], 2).contains(&id));
    let mut base = merged.clone();
    base["runs"][0]["run"] = json!("another");
    base["runs"][0]["time"]["ms"] = json!(r["time"]["ms"].as_i64().unwrap() - 10);
    p.write("base", &base.to_string());
    let args = ["--from", "merged", "--baseline", "base"];
    let comparison = export(&p, &args);
    assert_eq!(comparison["baseline"]["differences"][0]["median"], 10.);
    assert_eq!(
        comparison["baseline"]["summary"]["versions"],
        merged["summary"]["versions"]
    );
    let text = metrics(&p, &args, 0);
    assert!(
        text.contains("+0.010s")
            && text.contains("Baseline: 1 runs")
            && text.matches("Snapshot").count() == 2
    );
    p.write("comparison", &comparison.to_string());
    assert_eq!(export(&p, &["--from", "comparison"]), merged);
    assert!(!p.home().exists());
}

#[test]
fn merged_times_exclude_both_waits_and_pauses_and_empty_findings_are_positive_zero() {
    let p = Project::new(AUTOMATIC);
    p.run(0);
    let mut data = export(&p, &[]);
    let r = &mut data["runs"][0];
    r["findings"] = json!([]);
    r["time"]["ms"] = json!(90000);
    r["waits"] =
        json!([{"from":r["time"]["from"],"to":r["time"]["to"],"ms":20000,"why":"approval"}]);
    r["pauses"] =
        json!([{"from":r["time"]["from"],"to":r["time"]["to"],"ms":5000,"why":"blocked"}]);
    for a in r["attempts"].as_array_mut().unwrap() {
        if !a["turn"].is_null() {
            a["turn"]["estimated_cost"] = json!(0);
        }
    }
    r["attempts"][0]["turn"]["estimated_cost"] = json!(1250000);
    p.write("../timed", &data.to_string());
    let args = ["--from", "../timed"];
    let summary = &export(&p, &args)["summary"];
    let median = |name| {
        summary["measures"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["measure"] == name)
            .unwrap()["median"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(median("time_to_merge_ms"), 90000.);
    assert_eq!(median("time_without_waits_and_pauses_ms"), 65000.);
    assert_eq!(median("estimated_cost"), 1250000.);
    assert_eq!(median("findings").to_bits(), 0.0_f64.to_bits());
    let text = metrics(&p, &args, 0);
    let summary = text.split_once("Current:").unwrap().1;
    assert!(!summary.contains("-0"));
    assert!(summary.contains("1m 30.000s") && summary.contains("1m 5.000s"));
    assert!(summary.contains("$1.2500"));
}

#[test]
fn percentiles_and_missing_attempts() {
    let p = Project::new(AUTOMATIC);
    let id = p.run(0);
    let mut data = export(&p, &[&id]);
    let template = data["runs"][0].clone();
    assert_eq!(template["approval"]["by"], "policy");
    for count in [9, 10] {
        let mut runs = vec![];
        for i in 1..=count {
            let mut r = template.clone();
            r["run"] = json!(format!("run{i}"));
            r["time"]["ms"] = json!(i);
            for a in r["attempts"].as_array_mut().unwrap() {
                if !a["turn"].is_null() {
                    a["turn"]["input"] = json!(i)
                }
            }
            if i == 1 {
                r["attempts"][0]["turn"]["input"] = Value::Null
            }
            runs.push(r);
        }
        data["runs"] = json!(runs);
        p.write("../many", &data.to_string());
        let result = export(&p, &["--from", "../many"]);
        let rows = result["summary"]["measures"].as_array().unwrap();
        assert_eq!(rows[0]["median"], f64::from(count + 1) / 2.);
        assert_eq!(
            rows[0]["p90"],
            if count == 9 { Value::Null } else { json!(9.) }
        );
        assert_eq!(
            metrics(&p, &["--from", "../many"], 0).contains("P90"),
            count == 10
        );
        let usage = rows
            .iter()
            .find(|m| m["measure"] == "input_tokens")
            .unwrap();
        assert_eq!(usage["runs"], count - 1);
        assert_eq!(usage["missing_attempts"], 1);
        assert!(usage["p90"].is_null());
    }
}

#[test]
fn export_includes_no_contents() {
    let script=APPROVAL.replace("Let greet.sh","planMarker greet.sh").replace("A name with","findingMarker with")
        .replace("tests/name.sh","tests/pathMarker.sh")
        .replace("review:\n","  - - write: { path: messages/greeting.txt, content: Hello }\n    - commit: fixMarkerCommit\n    - return: { summary: implementationMarker }\n  - - return: { summary: Unchanged }\nreview:\n  - - exit: 73\n");
    let p = Project::new(&script);
    p.write("../task.md", "taskMarker");
    let definition = p
        .read("Processfile.yaml")
        .replace("main", "branchMarker")
        .replace("behavior:", "checkMarker:")
        .replace("runtime: mock", "runtime: runtimeMarker")
        .replace("{ mock:", "{ runtimeMarker:");
    p.write("Processfile.yaml", &definition);
    p.commit("Setup");
    p.git(&["branch", "-m", "branchMarker"]);
    let id = p.run(11);
    p.decide_with(&id, &["fix", "--message", "fixMarker"], 11);
    fs::write(p.home().join(processfile::settings::SETTINGS),format!("delegates:\n  - {{ delegate: delegateMarker, granted_by: personMarker, repository: '{}', target: branchMarker, may: [approve, fix] }}\n",p.path("").display())).unwrap();
    let status = p.status(&id);
    let fix = status["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|c| c.contains("fix --for") && c.contains("--as delegateMarker"))
        .unwrap()
        .replace("<text>", "correctionMarker");
    let result = p.cli(&fix.split_whitespace().skip(1).collect::<Vec<_>>());
    assert_eq!(result.code, 11, "{}", result.text);
    let status = p.status(&id);
    let command = status["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|s| s.ends_with("--as delegateMarker"))
        .unwrap();
    let result = p.cli(&command.split_whitespace().skip(1).collect::<Vec<_>>());
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(
        p.cli(&["defect", "add", &id, "--message", "defectMarker"])
            .code,
        0
    );
    assert_eq!(
        p.cli(&["defect", "update", &id, "1", "--message", "correctedMarker"])
            .code,
        0
    );
    let report = p.cli(&["report", &id]).text;
    for marker in [
        "exit code 73",
        "fixMarker",
        "correctionMarker",
        "findingMarker",
        "personMarker",
        "delegateMarker",
    ] {
        assert!(report.contains(marker), "{report}");
    }
    let data = export(&p, &[]);
    assert_eq!(data["runs"][0]["approval"]["by"], "delegate");
    p.write("../data", &data.to_string());
    let mut base = data.clone();
    base["runs"][0]["run"] = json!("different");
    p.write("../base", &base.to_string());
    for output in [
        data,
        export(&p, &["--from", "../data"]),
        export(&p, &["--baseline", "../base"]),
    ] {
        let text = output.to_string();
        for secret in [
            "Marker",
            "exit code 73",
            p.home().parent().unwrap().to_str().unwrap(),
        ] {
            assert!(!text.contains(secret), "{secret}");
        }
    }
}

#[test]
fn corrections_and_defects_are_one_history() {
    let p = Project::new(AUTOMATIC);
    let id = p.run(0);
    assert_eq!(
        p.cli(&[
            "defect",
            "add",
            &id,
            "--message",
            "first",
            "--severity",
            "low"
        ])
        .code,
        0
    );
    p.published();
    let early = export(&p, &[]);
    p.read_published();
    assert_eq!(early["version"], 1);
    assert!(early["runs"][0].get("corrections").is_none());
    p.write("early", &early.to_string());
    assert_eq!(export(&p, &["--from", "early"]), early);
    assert_eq!(
        p.cli(&["defect", "update", &id, "1", "--severity", "high"])
            .code,
        0
    );
    let corrected = export(&p, &[]);
    assert_eq!(corrected["version"], 2);
    let r = &corrected["runs"][0];
    assert_eq!(r["defects"], early["runs"][0]["defects"]);
    let at = &p.inspect(&id)["defects"][0]["corrections"][0]["recorded_at"];
    assert_eq!(
        r["corrections"],
        json!([{"after_defects":1,"defect":1,"severity":"high","recorded_at":at}])
    );
    for (name, expected) in [("defects", 1.), ("defects_low", 0.), ("defects_high", 1.)] {
        let row = corrected["summary"]["measures"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["measure"] == name)
            .unwrap();
        assert_eq!(row["median"], expected);
    }
    let text = metrics(&p, &[&id], 0);
    assert!(
        text.contains("  1 high ")
            && text.contains(&format!("corrected {} high", at.as_str().unwrap()))
    );
    assert_eq!(
        p.cli(&["defect", "add", &id, "--message", "second"]).code,
        0
    );
    let late = export(&p, &[]);
    p.write("late", &late.to_string());
    assert_eq!(export(&p, &["--from", "late"]), late);
    for (a, b) in [("early", "late"), ("late", "early")] {
        assert_eq!(export(&p, &["--from", a, "--from", b]), late);
    }
    for (field, value) in [
        ("after_defects", json!(2)),
        ("severity", json!("low")),
        ("recorded_at", json!("2001-01-01T00:00:00.000Z")),
    ] {
        let mut bad = late.clone();
        bad["runs"][0]["corrections"][0][field] = value;
        p.write("other", &bad.to_string());
        let error = metrics(&p, &["--from", "late", "--from", "other"], 2);
        for part in ["late", "other", "leave out"] {
            assert!(error.contains(part), "{error}");
        }
    }
    for (field, value) in [
        ("after_defects", json!(3)),
        ("defect", json!(2)),
        ("severity", json!("unknown")),
    ] {
        let mut bad = late.clone();
        bad["runs"][0]["corrections"][0][field] = value;
        p.write("invalid", &bad.to_string());
        metrics(&p, &["--from", "invalid"], 2);
    }
    // Corrections of different defects stay in recording order, including text-only changes.
    for number in ["2", "1"] {
        assert_eq!(
            p.cli(&["defect", "update", &id, number, "--message", "reworded"])
                .code,
            0
        );
    }
    let latest = export(&p, &[]);
    let corrections = latest["runs"][0]["corrections"].as_array().unwrap();
    assert_eq!(corrections.len(), 3);
    for (c, (defect, after, severity)) in
        corrections
            .iter()
            .zip([(1, 1, "high"), (2, 2, "unspecified"), (1, 2, "high")])
    {
        assert_eq!(c["defect"], defect);
        assert_eq!(c["after_defects"], after);
        assert_eq!(c["severity"], severity);
    }
    p.write("latest", &latest.to_string());
    assert_eq!(export(&p, &["--from", "latest", "--from", "late"]), latest);
    let mut wrong = late;
    wrong["version"] = json!(1);
    p.write("wrong", &wrong.to_string());
    metrics(&p, &["--from", "wrong"], 2);
}
