#[path = "common/cli.rs"]
mod cli;
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
    sync::OnceLock,
};
const METRICS: &str = include_str!("../examples/handoffs/metrics.json");
const NOTES: &str = include_str!("../examples/handoffs/observations.jsonl");
const M: i64 = 60000;
// Cargo only supplies CARGO_BIN_EXE for binaries. Ask Cargo for the example
// path once, including when this integration test is run on its own.
fn executable() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let build = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "--offline",
                "--profile",
                "test",
                "--example",
                "processfile-handoffs",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        String::from_utf8(build.stdout)
            .unwrap()
            .lines()
            .find_map(|line| {
                let msg: Value = serde_json::from_str(line).unwrap();
                msg["executable"].as_str().map(str::to_owned)
            })
            .unwrap()
    })
}
#[test]
fn exact_dates() {
    let measure = |since: &str| {
        Command::new(executable())
            .args([
                "--metrics",
                "examples/handoffs/metrics.json",
                "--since",
                since,
                "--until",
                "2026-01-03T00:00:00.000Z",
            ])
            .output()
            .unwrap()
    };
    assert_eq!(read(measure("1970-01-01T00:00:01.123Z"))["since"], 1123);
    assert_eq!(measure("2026-02-30T00:00:00.000Z").status.code(), Some(2));
}
fn invoke(data: &Value, notes: &str, copies: usize, private: bool) -> Output {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("export"), data.to_string()).unwrap();
    fs::write(dir.path().join("notes"), notes).unwrap();
    let mut cmd = Command::new(executable());
    cmd.current_dir(dir.path()).args([
        "--metrics",
        "export",
        "--since",
        "2026-01-01T00:00:00.000Z",
        "--until",
        "2026-01-03T00:00:00.000Z",
    ]);
    for _ in 0..copies {
        cmd.args(["--observations", "notes"]);
    }
    if private {
        cmd.arg("--runs");
    }
    cmd.output().unwrap()
}
fn read(out: Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}
fn example() -> Value {
    serde_json::from_str(METRICS).unwrap()
}
fn base() -> Value {
    let mut data = example();
    let mut r = data["runs"][0].take();
    r["attempts"] =
        json!([{"number":1,"stage":"test","result":"checks_not_passed","from":at(0),"ms":100*M}]);
    r["waits"] = json!([]);
    data["runs"] = json!([r]);
    data
}
fn at(m: i64) -> String {
    format!(
        "2026-01-01T{:02}:{:02}:00.000Z",
        10 + m.div_euclid(60),
        m.rem_euclid(60)
    )
}
fn interval(a: i64, b: i64, class: &str, basis: Option<&str>) -> Value {
    json!({"record":"interval","run":"a1","actor":"engine","from":at(a),"to":at(b),"class":class,"basis":basis})
}
fn avoid(n: i64) -> Value {
    interval(0, n, "avoidable", Some("handoff"))
}
fn active(a: i64, b: i64) -> Value {
    interval(a, b, "active", None)
}
fn point(what: &str, event: &str, m: i64, n: i64) -> Value {
    json!({"record":"point","run":"a1","actor":"engine","candidate":"abc1234","revision":1,"what":what,"event":event,"at":at(m),"try":n})
}
fn check(event: &str, m: i64) -> Value {
    point("check", event, m, 1)
}
fn run(data: &Value, rows: &[Value]) -> Value {
    let lines = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    read(invoke(data, &lines, 1, true))
}
fn issue(v: &Value, code: &str) {
    assert!(
        v["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == code),
        "{:?}",
        v["issues"]
    )
}

#[test]
fn existing_metrics_accepts_example_and_mock_exports_work() {
    let dir = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_processfile"))
        .env("PROCESSFILE_HOME", dir.path())
        .args([
            "metrics",
            "--from",
            "examples/handoffs/metrics.json",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let p = cli::Project::new(cli::APPROVAL);
    let id = p.run(11);
    for approved in [false, true] {
        if approved {
            p.decide(&id, "approve", 0);
        }
        let data = p.command(&["metrics", "--json"]).output().unwrap();
        let export: Value = serde_json::from_slice(&data.stdout).unwrap();
        let report = run(&export, &[]);
        assert_eq!(report["runs"][0]["run"], id);
    }
}
#[test]
fn synthetic_baseline() {
    let data = example();
    let report = read(invoke(&data, NOTES, 1, true));
    let g = &report["all"];
    assert_eq!(report["issues"], json!([]));
    assert_eq!(report["cohorts"].as_array().unwrap().len(), 2);
    assert_eq!(g["ended"], 2);
    assert_eq!(g["incomplete"], 1);
    assert_eq!(g["elapsed_ms"], 150 * M);
    assert_eq!(
        g["classes"],
        json!({"active":101*M,"hold":30*M,"contention":0,"capacity":0,"avoidable":10*M,"unknown":9*M})
    );
    assert_eq!(g["coverage"], 9400);
    assert_eq!(g["confirmed_share"], 666);
    assert_eq!(g["upper_share"], 1266);
    assert_eq!(g["target"], "inconclusive");
    assert_eq!(g["queue"]["total_ms"], 2 * M);
    assert_eq!(g["queue"]["by_class"]["contention"], 2 * M);
    assert_eq!(g["queue"]["beside_active"]["contention"], 2 * M);
    assert_eq!(g["with_queue"], 1);
    assert_eq!(g["per_day"], json!({"lower":0.5,"upper":1.0}));
    assert_eq!(g["approvals"]["person"], 1);
    assert_eq!(g["eligibility"]["routine"], 1);
    for (k, n) in [("interventions", 1), ("routine_interventions", 0)] {
        assert_eq!(g[k]["counts"]["required_gate"], 1);
        assert_eq!(g[k]["with_coverage"], 1);
        assert_eq!(g[k]["without_coverage"], n);
    }
    for k in ["failed_starts", "repeats", "retries"] {
        assert_eq!(g["attempts"][k], 1)
    }
    for (k, n) in [
        ("ready_to_review_requested", 0),
        ("ready_to_check_started", 0),
        ("review_requested_to_started", 2),
        ("decision_requested_to_received", 30),
        ("received_to_recorded", 10),
        ("recorded_to_resumed", 5),
    ] {
        assert_eq!(g["gaps"][k], json!({"ms":n*M,"count":1,"missing":0}));
    }
    for c in report["cohorts"].as_array().unwrap() {
        let s = &c["summary"];
        if c["key"]["capacity"] == 1 {
            assert_eq!(s["target"], "fail");
            assert_eq!(s["coverage"], 9500);
            assert_eq!(s["classes"]["active"], 55 * M)
        } else {
            assert_eq!(s["target"], "pass");
            assert_eq!(s["classes"]["active"], 46 * M);
            assert_eq!(s["classes"]["unknown"], 4 * M)
        }
    }
    let doubled = read(invoke(&data, NOTES, 2, false));
    assert_eq!(doubled["all"], *g);
    assert_eq!(doubled["duplicates"], NOTES.lines().count());
    let only = read(invoke(&data, "", 0, false));
    for marker in ["\"a1\"", "abcdef1", "a1a1a1"] {
        assert!(!doubled.to_string().contains(marker))
    }
    let x = &only["all"];
    assert_eq!(x["coverage"], 0);
    assert_eq!(x["target"], "inconclusive");
    assert_eq!(x["classes"]["unknown"], 150 * M);
    assert!(x["queue"].is_null());
    assert_eq!(x["interventions"]["counts"]["required_gate"], 0);
    assert_eq!(x["interventions"]["without_coverage"], 2);
    assert_eq!(
        x["boundaries"]["implement_end_to_review_record"]["ms"],
        20 * M
    );
    assert_eq!(x["boundaries"]["wait_end_to_attempt_record"]["ms"], 5 * M);
}
#[test]
fn strict_threshold_and_downtime() {
    let mut data = base();
    for result in ["succeeded", "checks_not_passed"] {
        data["runs"][0]["attempts"][0]["result"] = json!(result);
        assert_eq!(run(&data, &[])["all"]["classes"]["unknown"], 100 * M);
        assert_eq!(
            run(&data, &[avoid(100)])["all"]["classes"]["avoidable"],
            100 * M
        );
    }
    for (c, u, target) in [
        (6, 5, "inconclusive"),
        (10, 0, "fail"),
        (9, 0, "pass"),
        (5, 5, "inconclusive"),
    ] {
        let v = run(&data, &[avoid(c), active(c, 100 - u)]);
        assert_eq!(v["all"]["target"], target);
    }
    let mut rows = vec![active(0, 40), active(60, 100)];
    let v = run(&data, &rows);
    assert_eq!(v["all"]["classes"]["unknown"], 20 * M);
    assert_eq!(v["all"]["target"], "inconclusive");
    rows.push(interval(40, 60, "avoidable", Some("handoff")));
    let v = run(&data, &rows);
    assert_eq!(v["all"]["classes"]["avoidable"], 20 * M);
    assert_eq!(v["all"]["target"], "fail");
    data["runs"] = json!([]);
    assert_eq!(run(&data, &[])["all"]["target"], "not_applicable");
}
#[test]
fn interrupted_activity_keeps_one_handoff() {
    for what in ["check", "review"] {
        let mut rows = vec![
            point("candidate", "ready", 0, 1),
            point(what, "started", 5, 1),
            point(what, "finished", 20, 1),
        ];
        if what == "review" {
            rows.push(point(what, "requested", 2, 1));
        }
        for (event, time) in [("started", 60), ("finished", 70)] {
            let mut p = point(what, event, time, 1);
            p["stretch"] = json!(2);
            rows.push(p);
        }
        let v = run(&base(), &rows);
        assert_eq!(v["issues"], json!([]));
        assert_eq!(v["all"]["classes"]["active"], 25 * M);
        assert_eq!(v["all"]["classes"]["unknown"], 75 * M);
        let gaps = &v["all"]["gaps"];
        let once = |minutes: i64| json!({"count":1,"missing":0,"ms":minutes*M});
        if what == "check" {
            assert_eq!(gaps["ready_to_check_started"], once(5));
        } else {
            assert_eq!(gaps["ready_to_review_requested"], once(2));
            assert_eq!(gaps["review_requested_to_started"], once(3));
        }
        rows[2]["at"] = json!(at(65));
        issue(&run(&base(), &rows), "out_of_order");
    }
}
#[test]
fn complete_pairs_are_never_unpaired() {
    for what in ["check", "review"] {
        let mut rows = vec![
            point(what, "started", 40, 1),
            point(what, "finished", 20, 1),
        ];
        for code in ["out_of_order", "conflicting"] {
            let v = run(&base(), &rows);
            issue(&v, code);
            assert!(
                v["issues"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|i| i["code"] == code)
            );
            rows[1]["at"] = json!(at(60));
            rows.push(point(what, "finished", 80, 1));
        }
    }
}
#[test]
fn disputed_time() {
    let start = check("started", 40);
    let finish = check("finished", 20);
    let ready = point("candidate", "ready", 80, 1);
    let request = point("decision", "requested", 50, 1);
    for (mut rows, code) in [
        (vec![start.clone(), finish.clone()], "out_of_order"),
        (vec![start.clone()], "unpaired_activity"),
        (vec![finish.clone()], "unpaired_activity"),
        (
            vec![start.clone(), check("finished", 60), check("finished", 80)],
            "conflicting",
        ),
        (
            vec![start, point("check", "finished", 60, 2)],
            "unpaired_activity",
        ),
        (vec![active(40, 20)], "empty_interval"),
        (vec![point("candidate", "ready", 101, 1)], "outside_run"),
        (
            vec![
                ready.clone(),
                point("review", "started", 0, 1),
                point("review", "finished", 100, 1),
            ],
            "out_of_order",
        ),
        (
            vec![ready.clone(), check("started", 0), check("finished", 100)],
            "out_of_order",
        ),
        (
            vec![ready, point("decision", "requested", 10, 1)],
            "out_of_order",
        ),
        (
            vec![request, point("decision", "resumed", 20, 1)],
            "out_of_order",
        ),
        (
            vec![
                point("candidate", "ready", 0, 1),
                point("review", "requested", 50, 1),
                point("review", "started", 60, 1),
                point("review", "finished", 70, 1),
                point("check", "started", 10, 2),
                point("check", "finished", 20, 2),
                check("started", 30),
                check("finished", 40),
            ],
            "out_of_order",
        ),
    ] {
        rows.push(avoid(100));
        let v = run(&base(), &rows);
        issue(&v, code);
        let g = &v["all"];
        assert_eq!(g["disputed"], 1);
        assert_eq!(g["target"], "inconclusive");
        assert_eq!(g["classes"]["active"], 0);
        assert_eq!(g["classes"]["avoidable"], 0);
        assert_eq!(g["classes"]["unknown"], 100 * M);
        assert!(g["queue"].is_null());
        assert_eq!(v["runs"][0]["gaps"], json!([]));
    }
    let v = run(
        &base(),
        &[avoid(100), check("started", 32), check("finished", 45)],
    );
    assert_eq!(v["all"]["classes"]["active"], 13 * M);
    assert_eq!(v["all"]["classes"]["avoidable"], 87 * M);
    assert_eq!(v["all"]["target"], "fail");
}
#[test]
fn overlap_order_and_missing_gaps() {
    let rows = [
        point("candidate", "ready", 0, 1),
        point("review", "started", 0, 1),
        point("review", "finished", 100, 1),
    ];
    let g = &run(&base(), &rows)["all"];
    assert_eq!(g["target"], "pass");
    assert_eq!(g["classes"]["active"], 100 * M);
    assert_eq!(g["gaps"]["ready_to_review_requested"]["missing"], 1);
    assert_eq!(g["gaps"]["review_requested_to_started"]["missing"], 1);
    for (a, b) in [(10, 20), (20, 10), (0, 0)] {
        let v = run(
            &base(),
            &[
                rows[0].clone(),
                point("review", "requested", 0, 1),
                point("review", "started", a, 1),
                point("review", "finished", 2 * b + a, 1),
                check("started", b),
                check("finished", 2 * a + b),
            ],
        );
        assert_eq!(v["issues"], json!([]));
    }
    let mut rows = vec![];
    for n in [1, 2] {
        for (event, t) in [("requested", 0), ("started", 5), ("finished", 10)] {
            rows.push(point("review", event, 10 * n + t, n))
        }
    }
    let mut parallel = rows[..3].to_vec();
    for p in &mut parallel {
        p["number"] = json!(2)
    }
    rows.extend(parallel);
    let v = run(&base(), &rows);
    assert_eq!(
        v["all"]["gaps"]["review_requested_to_started"],
        json!({"count":3,"missing":0,"ms":10*M})
    );
    assert_eq!(v["all"]["classes"]["active"], 10 * M);
}
#[test]
fn queue_union_and_precedence() {
    let v = run(
        &base(),
        &[
            interval(0, 100, "avoidable", Some("missed_opening")),
            active(0, 10),
            active(0, 10),
            active(5, 15),
            interval(10, 20, "hold", Some("policy")),
            interval(10, 30, "contention", Some("full")),
            interval(20, 40, "capacity", Some("no_suitable_host")),
            interval(30, 50, "unknown", Some("queue")),
        ],
    );
    assert_eq!(v["duplicates"], 1);
    assert_eq!(
        v["all"]["classes"],
        json!({"active":15*M,"hold":5*M,"contention":10*M,"capacity":10*M,"unknown":10*M,"avoidable":50*M})
    );
    let q = &v["all"]["queue"];
    assert_eq!(q["total_ms"], 100 * M);
    assert_eq!(
        q["by_class"],
        json!({"contention":20*M,"capacity":10*M,"unknown":10*M,"avoidable":60*M})
    );
    assert_eq!(q["beside_active"]["contention"], 5 * M);
    assert_eq!(q["beside_active"]["avoidable"], 10 * M);
}
#[test]
fn intervention_coverage() {
    let profile: Value =
        serde_json::from_str(NOTES.lines().find(|s| s.contains("eligibility")).unwrap()).unwrap();
    let action = |m, kind: &str| json!({"record":"intervention","run":"a1","at":at(m),"kind":kind});
    for m in [-1, 101] {
        let mut data = base();
        let mut clean = data["runs"][0].clone();
        clean["run"] = json!("clean");
        data["runs"].as_array_mut().unwrap().push(clean);
        let mut other = profile.clone();
        other["run"] = json!("clean");
        let mut work = active(0, 100);
        work["run"] = json!("clean");
        let v = run(
            &data,
            &[
                profile.clone(),
                other,
                work,
                action(m, "routine_action"),
                action(50, "required_gate"),
            ],
        );
        issue(&v, "outside_run");
        assert_eq!(v["all"]["disputed"], 1);
        assert_eq!(v["all"]["classes"]["active"], 100 * M);
        assert_eq!(v["all"]["classes"]["unknown"], 100 * M);
        assert_eq!(v["all"]["quality"]["accepted"], 1);
        for k in ["interventions", "routine_interventions"] {
            let i = &v["all"][k];
            assert_eq!(i["counts"]["routine_action"], 0);
            assert_eq!(i["counts"]["required_gate"], 1);
            assert_eq!(i["without_coverage"], 1);
            assert_eq!(i["with_coverage"], 1);
        }
    }
    let v = run(
        &base(),
        &[
            profile.clone(),
            action(0, "routine_action"),
            action(100, "required_escalation"),
        ],
    );
    let i = &v["all"]["routine_interventions"];
    assert_eq!(i["with_coverage"], 1);
    assert_eq!(i["counts"]["routine_action"], 1);
    assert_eq!(i["counts"]["required_escalation"], 1);
    let mut conflict = profile.clone();
    conflict["risk"] = json!("high");
    let v = run(&base(), &[profile, conflict]);
    issue(&v, "conflicting");
    assert_eq!(v["all"]["eligibility"]["unknown"], 1);
    assert_eq!(v["all"]["interventions"]["without_coverage"], 1);
}
#[test]
fn period_and_missing_runs() {
    let mut data = base();
    data["runs"] = json!([]);
    data["unreadable"] = json!(["lost"]);
    for (i, time) in [
        "2025-12-31T23:59:59.999Z",
        "2026-01-01T00:00:00.000Z",
        "2026-01-03T00:00:00.000Z",
    ]
    .iter()
    .enumerate()
    {
        let mut r = base()["runs"][0].take();
        r["run"] = json!(i.to_string());
        r["attempts"] = json!([]);
        r["time"] = json!({"from":"2025-12-31T23:59:59.999Z","to":time,"ms":([0,1,172800001][i]),"ended":true});
        data["runs"].as_array_mut().unwrap().push(r);
    }
    let v = run(&data, &[active(0, 10)]);
    issue(&v, "unknown_run");
    assert_eq!(v["unreadable"], 1);
    assert_eq!(v["outside_period"], 1);
    assert_eq!(v["all"]["ended"], 1);
    assert_eq!(v["all"]["elapsed_ms"], 1);
    assert_eq!(v["all"]["incomplete"], 1);
    assert_eq!(v["all"]["incomplete_ms"], 172800001);
}
#[test]
fn repairs_boundaries_and_quality() {
    let mut data = base();
    data["version"] = json!(2);
    let r = &mut data["runs"][0];
    r["defects"] = json!([{"number":1,"recorded_at":at(100),"severity":"low"}]);
    r["corrections"] = json!([{"defect":1,"recorded_at":at(101),"severity":"medium"},{"defect":1,"recorded_at":at(102),"severity":"critical"}]);
    r["attempts"] = json!([]);
    for (i, (stage, result)) in [
        ("implement", "succeeded"),
        ("test", "checks_not_passed"),
        ("implement", "succeeded"),
        ("test", "succeeded"),
        ("review", "interrupted"),
        ("review", "succeeded"),
    ]
    .iter()
    .enumerate()
    {
        r["attempts"].as_array_mut().unwrap().push(
            json!({"stage":stage,"result":result,"number":i+1,"from":at(i as i64*10),"ms":5*M}),
        );
    }
    r["waits"] = json!([{"from":at(5),"to":at(6),"ms":M,"why":"approval"}]);
    r["pauses"] = json!([{"from":at(7),"to":at(8),"ms":M,"why":"blocked"}]);
    let v = run(&data, &[]);
    let g = &v["all"];
    assert_eq!(g["defects"]["critical"], 1);
    for k in ["retries", "rework", "unattributed"] {
        assert_eq!(g["attempts"][k], 1)
    }
    assert_eq!(g["attempts"]["repeats"], 3);
    let b = &g["boundaries"];
    assert_eq!(b["implement_end_to_review_record"]["ms"], 15 * M);
    assert_eq!(b["implement_end_to_review_record"]["not_found"], 1);
    assert_eq!(b["wait_end_to_attempt_record"]["not_found"], 1);
    assert_eq!(b["wait_end_to_attempt_record"]["ms"], 2 * M);
    for stage in ["plan", "test"] {
        data["runs"][0]["attempts"][3]["stage"] = json!(stage);
        if stage == "test" {
            data["runs"][0]["attempts"]
                .as_array_mut()
                .unwrap()
                .truncate(4)
        }
        assert_eq!(
            run(&data, &[])["all"]["boundaries"]["implement_end_to_review_record"]["not_found"],
            2
        );
    }
}
#[test]
fn private_errors() {
    let mut unknown = active(0, 1);
    unknown["secretMarker"] = json!(true);
    let mut invalid = active(0, 1);
    invalid["actor"] = json!("secretMarker");
    for line in [
        point("candidate", "ready", 0, 2).to_string(),
        check("requested", 0).to_string(),
        unknown.to_string(),
        invalid.to_string(),
        "secretMarker".into(),
    ] {
        let out = invoke(&base(), &line, 1, false);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(
            !String::from_utf8(out.stderr)
                .unwrap()
                .contains("secretMarker")
        );
    }
    let mut data = base();
    data["runs"][0]["run"] = json!("secretMarker");
    let out = invoke(&data, NOTES, 1, false);
    assert!(!format!("{out:?}").contains("secretMarker"));
    assert_eq!(read(out)["all"]["ended"], 1);
    let copy = data["runs"][0].clone();
    data["runs"].as_array_mut().unwrap().push(copy);
    assert_eq!(invoke(&data, "", 0, false).status.code(), Some(2));
}

#[test]
fn conflicting_endpoint_does_not_hide_reversal() {
    let v = run(
        &base(),
        &[
            check("started", 40),
            check("finished", 20),
            check("finished", 60),
        ],
    );
    issue(&v, "conflicting");
    issue(&v, "out_of_order");
    for line in [1, 2] {
        assert!(
            v["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "out_of_order" && i["line"] == line)
        );
    }
}

#[test]
fn capacity_resume_counts_as_a_retry() {
    let mut data = base();
    let r = &mut data["runs"][0];
    r["why"] = json!("no_capacity");
    r["pauses"] = json!([{"from":at(25),"to":at(30),"ms":5*M,"why":"no_capacity"}]);
    r["attempts"] = json!([]);
    for (i, (stage, result)) in [
        ("implement", "succeeded"),
        ("test", "checks_not_passed"),
        ("implement", "no_capacity"),
        ("implement", "succeeded"),
    ]
    .iter()
    .enumerate()
    {
        r["attempts"].as_array_mut().unwrap().push(
            json!({"stage":stage,"result":result,"number":i+1,"from":at(i as i64*10),"ms":5*M}),
        );
    }
    let p = cli::Project::new(cli::APPROVAL);
    p.write("../export", &data.to_string());
    cli::ok(&p, &["metrics", "--from", "../export", "--json"]);
    let counts = &run(&data, &[])["all"]["attempts"];
    assert_eq!(counts["retries"], 1);
    assert_eq!(counts["rework"], 1);
    assert_eq!(counts["unattributed"], 0);
}
