#[path = "common/cli.rs"]
mod cli;
use cli::{ASK, AUTOMATIC, Project, RUN, assumption, files, next_run, ok, until};
use serde_json::{Value, json};

#[test]
fn listing_without_state() {
    let p = Project::new(AUTOMATIC);
    let result = p.cli(&["decisions", "list", "--json"]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(
        serde_json::from_str::<Value>(&result.text).unwrap(),
        json!({"decisions":[],"unreadable":[]})
    );
    assert_eq!(p.cli(&["decisions", "list", "missing"]).code, 2);
    assert!(!p.home().exists());
}

fn list(p: &Project, args: &[&str]) -> Value {
    let text = ok(p, &[&["decisions", "list", "--json"][..], args].concat());
    serde_json::from_str::<Value>(&text).unwrap()["decisions"].take()
}

#[test]
fn list_and_refusals_preserve_the_published_state() {
    let p = Project::new(&assumption());
    let run = p.run(0);
    next_run(&p, &assumption());
    let other = p.run(0);
    p.before_feedback();
    let before = p.dump();
    assert_eq!(list(&p, &[]).as_array().unwrap().len(), 2);
    assert!(ok(&p, &["decisions", "list", &run]).contains("Which greeting?"));
    assert_eq!(p.cli(&["decisions", "list", "missing"]).code, 2);
    assert_eq!(p.dump(), before);
    let empty = Project::new(AUTOMATIC);
    let refuse = |id: &str, n: &str, kind: &str, extra: &[&str], error: &str| {
        let args = [&["decisions", "feedback", id, n, kind][..], extra].concat();
        let env = if error == "inside a stage" {
            vec![("PROCESSFILE_RUN", "stage")]
        } else {
            vec![]
        };
        let r = p.cli_with(&args, &env);
        assert_eq!(r.code, 2, "{}", r.text);
        assert!(r.text.contains(error), "{}", r.text);
        assert_eq!(p.dump(), before);
        p.read_earlier(6);
        assert_eq!(empty.cli_with(&args, &env).code, 2);
        assert!(!empty.home().exists());
    };
    refuse("missing", "1", "agree", &[], "no run");
    refuse(&run, "0", "agree", &[], "no decision 0");
    refuse(&run, "99", "agree", &[], "no decision 99");
    refuse(&run, "x", "agree", &[], "invalid value");
    refuse(&run, "1", "unknown", &[], "invalid value");
    refuse(&run, "1", "agree", &[], "inside a stage");
    for kind in [
        "agree",
        "disagree",
        "accept-anyway",
        "supersede",
        "defer",
        "context",
        "preference",
    ] {
        if !matches!(kind, "agree" | "defer") {
            refuse(&run, "1", kind, &[], "requires --message");
        }
        refuse(&run, "1", kind, &["--message", " \t "], "blank");
    }

    p.db()
        .execute("UPDATE runs SET state_version=99 WHERE id=?1", [&other])
        .unwrap();
    let damaged = p.dump();
    for args in [
        vec!["decisions", "list", &other],
        vec!["decisions", "feedback", &other, "1", "agree"],
    ] {
        let r = p.cli(&args);
        assert_eq!(r.code, 2);
        assert!(r.text.contains("state version 99"), "{}", r.text);
        assert_eq!(empty.cli(&args).code, 2);
        assert!(!empty.home().exists());
    }
    let all = p
        .command(&["decisions", "list", "--json"])
        .output()
        .unwrap();
    assert!(all.status.success());
    assert!(String::from_utf8(all.stderr).unwrap().contains(&other));
    let data: Value = serde_json::from_slice(&all.stdout).unwrap();
    assert_eq!(data["unreadable"], json!([other]));
    assert_eq!(data["decisions"].as_array().unwrap().len(), 1);
    assert_eq!(data["decisions"][0]["run"], run);
    assert_eq!(p.dump(), damaged);
    p.db()
        .execute("UPDATE runs SET state_version=8 WHERE id=?1", [&other])
        .unwrap();
    p.read_earlier(6);
}

#[test]
fn duplicate_requires_an_upgraded_state() {
    let p = Project::new(&assumption());
    let id = p.run(0);
    p.before_feedback();
    for args in [
        vec!["agree"],
        vec!["context", "--message", "first"],
        vec!["context", "--message", "second"],
        vec!["agree"],
    ] {
        let command = [&["decisions", "feedback", &id, "1"][..], &args].concat();
        ok(&p, &command);
        let before = p.dump();
        assert_eq!(
            before["user_version"][0][0],
            rusqlite::types::Value::Integer(7)
        );
        let r = p.cli(&command);
        assert_eq!(r.code, 2);
        assert!(r.text.contains("already the last feedback"));
        assert_eq!(p.dump(), before);
    }
}

#[test]
fn feedback_is_serial_and_permanent() {
    let p = Project::new(&assumption());
    let id = p.run(0);
    let race = |a, b| {
        let db = p.db();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let children = [a, b].map(|message| {
            p.start(&[
                "decisions",
                "feedback",
                &id,
                "1",
                "context",
                "--message",
                message,
            ])
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        db.execute_batch("COMMIT").unwrap();
        let mut codes =
            children.map(|child| child.wait_with_output().unwrap().status.code().unwrap());
        codes.sort();
        codes
    };
    assert_eq!(race("one", "two"), [0, 0]);
    assert_eq!(race("three", "three"), [0, 2]);
    let history = &p.inspect(&id)["feedback"];
    assert_eq!(history.as_array().unwrap().len(), 3);
    for (i, entry) in history.as_array().unwrap().iter().enumerate() {
        assert_eq!(entry["number"], i + 1);
        assert!(entry["recorded_at"].as_str().unwrap().ends_with('Z'));
    }
    assert_ne!(history[0]["message"], history[1]["message"]);
    assert_eq!(history[2]["message"], "three");
    let before = p.dump();
    for sql in [
        "UPDATE feedback SET message='changed'",
        "DELETE FROM feedback",
        "INSERT OR REPLACE INTO feedback SELECT * FROM feedback",
        "UPDATE OR REPLACE feedback SET number=1 WHERE number=2",
    ] {
        let e = p.db().execute_batch(sql).unwrap_err();
        assert!(e.to_string().contains("feedback never changes"));
        assert_eq!(p.dump(), before);
    }
}

#[test]
fn order_numbers_and_marks() {
    let p = Project::new(&assumption().replace(
        "assumptions: [",
        "assumptions: [{question: Routine?, selected: Chosen, confidence: High, lasting_consequences: false}, ",
    ));
    let a = p.run(0);
    let dispute = include_str!("../examples/greeting/dispute.yaml").replace(
        "assumptions: []",
        "assumptions: [
            {question: Lasting?, selected: Chosen, confidence: High, lasting_consequences: true},
            {question: Low?, selected: Chosen, confidence: Low, lasting_consequences: false},
            {question: Unknown?, selected: Chosen, confidence: Unknown, lasting_consequences: false},
            {question: Another?, selected: Chosen, confidence: Medium, lasting_consequences: false}]",
    );
    next_run(&p, &dispute);
    let b = p.run(11);
    let rows = list(&p, &[]);
    assert_eq!(rows, list(&p, &["--all"]));
    let order = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!([r["run"], r["number"]]))
        .collect::<Vec<_>>();
    assert_eq!(
        Value::Array(order),
        json!([[b, 1], [b, 3], [b, 2], [b, 4], [b, 5], [a, 2], [a, 1]])
    );
    for id in [&a, &b] {
        let inspect = p.inspect(id);
        for row in list(&p, &[id]).as_array().unwrap() {
            assert_eq!(row["run"], *id);
            let d = &inspect["run"]["decisions"][row["number"].as_u64().unwrap() as usize - 1];
            assert!(d.is_object());
            for key in ["subject", "candidate", "judgment", "evidence"] {
                assert_eq!(row[key], d[key]);
            }
            assert_eq!(row["feedback"], json!([]));
            assert_eq!(row["settled"], false);
            assert_eq!(row["superseded"], false);
        }
    }
    let text = ok(&p, &["decisions", "list"]);
    for expected in [
        "About finding 2",
        "Does a script depend",
        "No, so the greeting can change",
        "confidence Medium, lasting consequences: false",
        "instead of: Keep the old greeting",
        "consequences: A script",
        "correction: Revert one commit.",
        "evidence: ",
        "Not listed: 0 superseded, 0 settled, 1 routine.",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(text.matches("Run ").count(), 6);
    assert!(!text.contains("Routine?"));
    assert!(!text.contains("agree") && !text.contains("was right") && !text.contains("was wrong"));
    ok(&p, &["decisions", "feedback", &a, "1", "agree"]);
    ok(&p, &["decisions", "feedback", &a, "2", "defer"]);
    // An entry on a different decision does not make a repeat admissible.
    let before = p.dump();
    assert_eq!(p.cli(&["decisions", "feedback", &a, "1", "agree"]).code, 2);
    assert_eq!(p.dump(), before);
    let text = ok(&p, &["decisions", "list", &a]);
    assert!(text.contains("0 superseded, 1 settled, 0 routine"));
    assert!(!text.contains(&b));
    assert!(ok(&p, &["decisions", "list", "--all"]).contains("decision 1 [settled, routine]"));
}

#[test]
fn last_verdict_or_defer_counts() {
    let p = Project::new(&assumption());
    let id = p.run(0);
    let record = |kind, settled| {
        ok(
            &p,
            &[
                "decisions",
                "feedback",
                &id,
                "1",
                kind,
                "--message",
                "reason",
            ],
        );
        let row = &list(&p, &[])[0];
        assert_eq!(row["settled"], Value::Bool(settled));
        assert_eq!(
            row["feedback"].as_array().unwrap().last().unwrap()["kind"],
            kind
        );
        assert_eq!(
            ok(&p, &["decisions", "list"]).contains("Which greeting?"),
            !settled
        );
    };
    for kind in ["agree", "disagree", "accept-anyway", "supersede"] {
        record("context", false);
        record("preference", false);
        record(kind, true);
        record("context", true);
        record("preference", true);
        record("defer", false);
    }
}

fn replan(script: &str, plan: bool) {
    let p = Project::new(script);
    let mut child = p.start(&RUN);
    let asked = p.path("../asked");
    until("stage waiting for feedback", || asked.exists());
    let id = p.latest().unwrap();
    ok(
        &p,
        &[
            "decisions",
            "feedback",
            &id,
            "1",
            "context",
            "--message",
            "during work",
        ],
    );
    let mut first = list(&p, &[])[0].clone();
    assert_eq!(first["number"], 1);
    assert_eq!(first["superseded"], false);
    assert_eq!(first["feedback"][0]["message"], "during work");
    std::fs::remove_file(asked).unwrap();
    let code = child.wait().unwrap().code();
    assert!(matches!(code, Some(0 | 11)), "{code:?}");
    first["superseded"] = json!(plan);
    let after = list(&p, &[&id]);
    assert_eq!(after[0]["number"], 2);
    assert_eq!(after[1], first);
    assert_eq!(list(&p, &["--all"]), after);
    assert_eq!(
        ok(&p, &["decisions", "list"]).contains("during work"),
        !plan
    );
    let all = ok(&p, &["decisions", "list", &id, "--all"]);
    assert!(all.find("decision 2").unwrap() < all.find("decision 1").unwrap());
    assert!(all.contains("during work"));
    if plan {
        ok(&p, &["decisions", "feedback", &id, "1", "agree"]);
        assert!(ok(&p, &["decisions", "list"]).contains("1 superseded, 0 settled, 0 routine"));
        assert!(
            ok(&p, &["decisions", "list", "--all"]).contains("decision 1 [superseded, settled]")
        );
    } else {
        assert_eq!(first["subject"]["Finding"], 1);
        assert_eq!(first["routine"], false);
    }
}

#[test]
fn plan_feedback_survives_replanning() {
    let script = assumption().replace("check_plan:", &format!(
        "  - - return:
        result:
          Plan:
            content: Better
            assumptions: [{{question: New?, selected: Chosen, confidence: Low, lasting_consequences: false}}]
check_plan:
  - - run: '{ASK}'
    - return: {{ result: {{ CheckPlan: [{{kind: WrongFact, summary: Wrong}}] }} }}"));
    replan(&script, true);
}

#[test]
fn finding_feedback_survives_replanning() {
    let script = include_str!("../examples/greeting/replanned.yaml")
        .replace("conclusion: Confirmed", "conclusion: Uncertain")
        .replace("  - - return:\n        result:\n          Plan:\n            content: Let greet.sh always start",
            &format!("  - - run: '{ASK}'\n    - return:\n        result:\n          Plan:\n            content: Let greet.sh always start"))
        .replace("assumptions: []\ncheck_plan:", "assumptions: [{question: New?, selected: Chosen, confidence: Low, lasting_consequences: false}]\ncheck_plan:");
    replan(&script, false);
}

#[test]
fn only_feedback_and_inspection_change() {
    let p = Project::new(&assumption());
    let merged = p.run(0);
    next_run(&p, &assumption());
    let other = p.run(0);
    let mut script = assumption()
        .replace("lasting_consequences: false", "lasting_consequences: true")
        .replace(
            "review:\n",
            "  - - write: { path: messages/greeting.txt, content: \"Hello, friends\\n\" }\n    - return: { summary: Fixed }\nreview:\n",
        );
    script.push_str(AUTOMATIC.split_once("review:\n").unwrap().1);
    next_run(&p, &script);
    let waiting = p.run(11);
    assert!(
        p.status(&waiting)["reason"]
            .as_str()
            .unwrap()
            .contains("lasting consequences")
    );
    let snapshot = || {
        let mut rows = p.dump();
        rows.remove("feedback");
        (rows, files(&p.home().join("artifacts")), files(&p.path("")))
    };
    let outputs = || {
        [
            vec!["status", &merged],
            vec!["status", &merged, "--json"],
            vec!["status", &waiting, "--json"],
            vec!["status", "--json"],
            vec!["report", &merged],
            vec!["metrics", &merged],
            vec!["metrics", &merged, "--json"],
            vec!["inspect", &other],
            vec!["inspect", &other, "--json"],
        ]
        .map(|args| ok(&p, &args))
    };
    let before_output = outputs();
    let text = ok(&p, &["inspect", &merged]);
    let json = ok(&p, &["inspect", &merged, "--json"]);
    assert!(!text.contains("feedback on decision"));
    assert!(p.inspect(&merged).get("feedback").is_none());
    let before = snapshot();
    let marker = "PrivateFeedbackText923";
    for id in [&merged, &waiting] {
        for kind in ["disagree", "preference", "agree"] {
            ok(
                &p,
                &["decisions", "feedback", id, "1", kind, "--message", marker],
            );
        }
    }
    assert_eq!(snapshot(), before);
    assert_eq!(outputs(), before_output);
    let after = ok(&p, &["inspect", &merged]);
    assert_eq!(after.matches("feedback on decision 1,").count(), 3);
    assert!(after.contains(&format!(" preference: {marker}")));
    assert_eq!(
        after
            .split_inclusive('\n')
            .filter(|line| !line.contains("feedback on decision"))
            .collect::<String>(),
        text
    );
    let mut inspected = p.inspect(&merged);
    let entries = inspected
        .as_object_mut()
        .unwrap()
        .remove("feedback")
        .unwrap();
    assert_eq!(entries, list(&p, &[&merged])[0]["feedback"]);
    assert_eq!(format!("{inspected:#}\n"), json);
    p.decide_with(&waiting, &["fix", "--message", "Change the wording"], 11);
    for (path, content) in files(&p.home()) {
        if !path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("processfile.db")
        {
            assert!(
                !String::from_utf8_lossy(&content).contains(marker),
                "{path:?}"
            );
        }
    }
}
