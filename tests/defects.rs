#[path = "common/cli.rs"]
mod cli;
use cli::{APPROVAL, ASK, AUTOMATIC, Project, RUN, until};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[test]
fn listing_without_state() {
    let p = Project::new(AUTOMATIC);
    let empty = p.cli(&["defect", "list", "--json"]);
    assert_eq!(empty.code, 0, "{}", empty.text);
    assert_eq!(
        serde_json::from_str::<Value>(&empty.text).unwrap(),
        json!({"defects":[],"unreadable":[]})
    );
    assert!(!p.home().exists());
}

fn ok(p: &Project, args: &[&str]) -> String {
    let result = p.cli(args);
    assert_eq!(result.code, 0, "{args:?}: {}", result.text);
    result.text
}

fn next_run(p: &Project, script: &str) {
    p.write("messages/greeting.txt", "Hello\n");
    p.write(".processfile/mock.yaml", script);
    p.commit("Prepare another change");
}

#[test]
fn refusals_preserve_published_state() {
    let p = Project::new(APPROVAL);
    let waiting = p.run(11);
    next_run(&p, AUTOMATIC);
    let run = p.run(0);
    ok(
        &p,
        &[
            "defect",
            "add",
            &run,
            "--message",
            "old",
            "--severity",
            "low",
        ],
    );
    p.published();
    let before = p.dump();
    let empty = Project::new(AUTOMATIC);
    for (id, n, args, error) in [
        ("absent", "1", vec!["--message", "new"], "no run"),
        (&run, "0", vec!["--message", "new"], "no defect 0"),
        (&run, "99", vec!["--message", "new"], "no defect 99"),
        (&waiting, "1", vec!["--message", "new"], "has not merged"),
        (&run, "1", vec!["--message", "  "], "say what is wrong"),
        (&run, "1", vec!["--severity", "wrong"], "invalid value"),
        (&run, "1", vec![], "give --message"),
        (&run, "1", vec!["--message", "old"], "nothing to change"),
        (&run, "1", vec!["--severity", "low"], "nothing to change"),
        (
            &run,
            "1",
            vec!["--message", "old", "--severity", "low"],
            "nothing to change",
        ),
        (&run, "1", vec!["--message", "new"], "inside a stage"),
    ] {
        let env = if error == "inside a stage" {
            vec![("PROCESSFILE_RUN", "stage")]
        } else {
            vec![]
        };
        let command = [&["defect", "update", id, n][..], &args].concat();
        let r = p.cli_with(&command, &env);
        assert_eq!(r.code, 2, "{}", r.text);
        assert!(r.text.contains(error), "{}", r.text);
        assert_eq!(p.dump(), before);
        p.read_published();
        assert_eq!(empty.cli_with(&command, &env).code, 2);
        assert!(!empty.home().exists());
    }
}

#[test]
fn corrections_keep_every_wording() {
    let p = Project::new(AUTOMATIC);
    let run = p.run(0);
    ok(&p, &["defect", "add", &run, "--message", "first text"]);
    let original = p.inspect(&run)["defects"][0].clone();
    let time = original["recorded_at"].as_str().unwrap();
    let commit = p.main();
    assert_eq!(
        original,
        json!({"number":1,"run":run,"message":"first text","severity":null,"recorded_at":time,"merge_commit":commit})
    );
    let expected = format!(
        "Defects found after the merge\n  1 {time} [severity unspecified]: first text\n    merged by run {run} as {commit}\n"
    );
    assert!(ok(&p, &["inspect", &run]).contains(&expected));
    let reports = || {
        [
            ok(&p, &["status", &run]),
            ok(&p, &["status", &run, "--json"]),
            ok(&p, &["report", &run]),
        ]
    };
    let before = reports();
    for args in [
        vec!["--severity", "low"],
        vec!["--message", "next", "--severity", "low"],
        vec!["--message", "last", "--severity", "high"],
    ] {
        ok(&p, &[&["defect", "update", &run, "1"][..], &args].concat());
    }
    let unchanged = p.cli(&["defect", "update", &run, "1", "--message", "last"]);
    assert_eq!(unchanged.code, 2);
    assert!(unchanged.text.contains("nothing to change"));
    assert_eq!(before, reports());
    let d = p.inspect(&run)["defects"][0].clone();
    assert_eq!(d["first"], json!({"message":"first text","severity":null}));
    assert_eq!(d["severity"], "High");
    assert_eq!(d["message"], "last");
    for key in ["recorded_at", "merge_commit", "run", "number"] {
        assert_eq!(original[key], d[key]);
    }
    let list = ok(&p, &["defect", "list", &run]);
    assert!(list.contains(&format!(
        "{run} 1 [High] {time}: last\n    merged as {commit}\n    corrections: 3, at "
    )));
    let inspect = ok(&p, &["inspect", &run]);
    assert!(inspect.contains(&format!("first {time} [severity unspecified]: first text")));
    for (i, (message, severity, wording)) in [
        (Value::Null, json!("Low"), "[Low]: first text"),
        (json!("next"), Value::Null, "[Low]: next"),
        (json!("last"), json!("High"), "[High]: last"),
    ]
    .into_iter()
    .enumerate()
    {
        let c = &d["corrections"][i];
        let at = c["recorded_at"].as_str().unwrap();
        assert_eq!(
            *c,
            json!({"number":i+1,"message":message,"severity":severity,"after_defects":1,"recorded_at":at})
        );
        assert!(list.contains(at));
        assert!(inspect.contains(&format!("corrected {at} {wording}")));
    }
    assert_eq!(
        serde_json::from_str::<Value>(&ok(&p, &["defect", "list", &run, "--json"])).unwrap(),
        json!({"defects":[d],"unreadable":[]})
    );
}

#[test]
fn listing_names_unreadable_runs_and_never_upgrades() {
    let p = Project::new(AUTOMATIC);
    assert_eq!(p.cli(&["defect", "list", "unknown"]).code, 2);
    assert!(!p.home().exists());
    let a = p.run(0);
    assert!(ok(&p, &["defect", "list", &a]).is_empty());
    next_run(&p, AUTOMATIC);
    let b = p.run(0);
    for (id, text) in [(&a, "one"), (&b, "two"), (&b, "three")] {
        ok(&p, &["defect", "add", id, "--message", text]);
    }
    p.published();
    let before = p.dump();
    let list = ok(&p, &["defect", "list"]);
    assert!(list.find(": two").unwrap() < list.find(": three").unwrap());
    assert!(list.find(": three").unwrap() < list.find(": one").unwrap());
    assert!(!ok(&p, &["defect", "list", &a]).contains(&b));
    assert_eq!(p.cli(&["defect", "list", "unknown"]).code, 2);
    assert_eq!(p.dump(), before);
    p.read_published();
    p.db()
        .execute("UPDATE runs SET state_version=99 WHERE id=?1", [&b])
        .unwrap();
    let error = p.cli(&["defect", "list", &b]);
    assert_eq!(error.code, 2);
    assert!(error.text.contains(&b) && error.text.contains("state version 99"));
    let all = p.command(&["defect", "list", "--json"]).output().unwrap();
    assert!(all.status.success());
    assert!(String::from_utf8(all.stderr).unwrap().contains(&b));
    let data: Value = serde_json::from_slice(&all.stdout).unwrap();
    assert_eq!(data["unreadable"], json!([b]));
    assert_eq!(data["defects"].as_array().unwrap().len(), 1);
    assert_eq!(data["defects"][0]["run"], a);
}

#[test]
fn upgrade_preserves_all_rows() {
    for with_defect in [false, true] {
        let p = Project::new(AUTOMATIC);
        let id = p.run(0);
        if with_defect {
            ok(&p, &["defect", "add", &id, "--message", "old"]);
        }
        p.published();
        let before = p.dump();
        let first = ok(&p, &["inspect", &id, "--json"]);
        let after = p.dump();
        assert_eq!(
            after["user_version"][0][0],
            rusqlite::types::Value::Integer(6)
        );
        for (table, rows) in before {
            if !matches!(table.as_str(), "sqlite_schema" | "user_version") {
                assert_eq!(after[&table], rows);
            }
        }
        assert_eq!(first, ok(&p, &["inspect", &id, "--json"]));
        assert_eq!(after, p.dump());
    }
}

#[test]
fn concurrent_corrections_use_the_last_committed_values() {
    let p = Project::new(AUTOMATIC);
    let id = p.run(0);
    ok(&p, &["defect", "add", &id, "--message", "old"]);
    let race = |a, b| {
        let db = p.db();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let children = [a, b].map(|option| p.start(&["defect", "update", &id, "1", option]));
        std::thread::sleep(std::time::Duration::from_millis(150));
        db.execute_batch("COMMIT").unwrap();
        let mut codes =
            children.map(|child| child.wait_with_output().unwrap().status.code().unwrap());
        codes.sort();
        codes
    };
    assert_eq!(race("--message=new", "--severity=medium"), [0, 0]);
    assert_eq!(race("--message=last", "--message=last"), [0, 2]);
    let d = p.inspect(&id)["defects"][0].clone();
    assert_eq!(d["message"], "last");
    assert_eq!(d["severity"], "Medium");
    let history = d["corrections"].as_array().unwrap();
    assert_eq!(history.len(), 3);
    assert!(history[..2].iter().any(|c| c["message"] == "new"));
}

fn files(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut result = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            result.extend(files(&path));
        } else {
            result.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    result
}

#[test]
fn writes_leave_both_runs_and_repository_alone() {
    let p = Project::new(AUTOMATIC);
    let id = p.run(0);
    next_run(
        &p,
        &AUTOMATIC.replace(
            "review:\n  - - return:",
            &format!("review:\n  - - run: '{ASK}'\n    - return:"),
        ),
    );
    let mut child = p.start(&RUN);
    let asked = p.path("../asked");
    until("review", || asked.exists());
    let snapshot = || {
        let mut rows = p.dump();
        rows.remove("defects");
        rows.remove("corrections");
        (rows, files(&p.home().join("artifacts")), files(&p.path("")))
    };
    let before = snapshot();
    ok(&p, &["defect", "add", &id, "--message", "old"]);
    assert_eq!(snapshot(), before);
    ok(&p, &["defect", "update", &id, "1", "--message", "new"]);
    assert_eq!(snapshot(), before);
    fs::remove_file(asked).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
}
