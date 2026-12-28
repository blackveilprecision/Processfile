#![cfg(feature = "faults")]

#[path = "common/cli.rs"]
mod cli;
use cli::{APPROVAL, Project, RUN};
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

fn project(requires: &str) -> Project {
    // A refused attempt still advances the mock turn number.
    let plan = APPROVAL
        .split_once("plan:\n")
        .unwrap()
        .1
        .split_once("check_plan:")
        .unwrap()
        .0;
    let p =
        Project::new(&APPROVAL.replace("check_plan:", &format!("{}check_plan:", plan.repeat(3))));
    p.replace(
        "Processfile.yaml",
        "command: sh test.sh",
        &format!("requires: {{ {requires} }}, command: sh test.sh"),
    );
    p.commit("Declare prerequisites");
    p
}

fn attempt(p: &Project, id: &str, n: u32) -> PathBuf {
    p.home().join(format!("runs/{id}/attempts/{n}"))
}

#[test]
fn missing_helper() {
    let p = project("command: 'test -f \"$PROCESSFILE_HOME/../helper\"'");
    let result = p.cli(&RUN);
    assert!(result.text.contains("setup:"), "{}", result.text);
    let id = p.latest().unwrap();
    let dir = attempt(&p, &id, 1);
    assert!(dir.join("ready.behavior/stdout").exists());
    assert!(!dir.join("planner").exists());
    assert!(!dir.join("behavior").exists());
    p.write("../helper", "installed");
    let result = p.cli(&["resume", &id]);
    assert_eq!(result.code, 11, "{}", result.text);
}

fn outputs(p: &Project, id: &str) -> Vec<Value> {
    p.inspect(id)["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["content"]["Output"].clone())
        .filter(|o| !o.is_null())
        .collect()
}

fn test_result(p: &Project, id: &str) -> Value {
    outputs(p, id)
        .into_iter()
        .find_map(|o| o["result"].get("Test").cloned())
        .unwrap()
}

fn expect(p: &Project, args: &[&str], code: i32) -> String {
    let dir = p.path("../measures");
    let result = p.cli_with(args, &[("PROCESSFILE_MEASURES", dir.to_str().unwrap())]);
    assert_eq!(result.code, code, "{}", result.text);
    result.text
}

fn free(p: &Project) {
    for (file, text) in [
        ("cpus", "2"),
        ("before", "cpu  1 0 0 0 0\ncpu0\ncpu1"),
        ("after", "cpu  1 0 0 10 0\ncpu0\ncpu1"),
        ("meminfo", "MemTotal: 8192 kB\nMemAvailable: 4096 kB"),
        ("df", "header\n/dev/x 1000000 1000 999000 1% /"),
    ] {
        p.write(&format!("../measures/{file}"), text)
    }
}

#[test]
fn unwritable_inside_boundary_and_read_only_state() {
    let p = Project::new(APPROVAL);
    let write = format!("echo probe > {}/state", p.path("").display());
    p.replace(
        "Processfile.yaml",
        "command: sh test.sh",
        &format!("requires: {{ command: '{write}' }}, command: sh test.sh"),
    );
    p.commit("Write to checkout");
    let id = p.run(10);
    assert!(p.status(&id)["reason"].as_str().unwrap().contains("setup:"));
    assert!(!p.path("state").exists());
    assert!(
        Command::new("sh")
            .args(["-c", &write])
            .status()
            .unwrap()
            .success()
    );

    let p = project("command: 'echo ok >> \"$PROCESSFILE_HOME/../state\"'");
    p.write("../state", "");
    let mode =
        |bits| fs::set_permissions(p.path("../state"), fs::Permissions::from_mode(bits)).unwrap();
    mode(0o400);
    let id = p.run(10);
    assert!(!attempt(&p, &id, 1).join("planner").exists());
    mode(0o600);
    expect(&p, &["resume", &id], 11);
}

fn breaks_after_implementation() -> Project {
    let p = project("command: 'sh helper', memory: 2MiB");
    p.write("helper", "test ! -e \"$PROCESSFILE_HOME/../broken\"");
    p.replace(
        ".processfile/mock.yaml",
        "    - commit: Greet by name",
        r#"    - run: 'touch "$PROCESSFILE_HOME/../broken"'
    - write: { path: helper, content: "exit 0" }
    - write: { path: Processfile.yaml, content: "checks: {}" }
    - commit: Greet by name"#,
    );
    p.commit("Candidate tries to bypass the probe");
    free(&p);
    let text = expect(&p, &RUN, 10);
    assert!(text.contains("setup:"), "{text}");
    let id = p.latest().unwrap();
    assert!(attempt(&p, &id, 4).join("ready.behavior").exists());
    assert!(!attempt(&p, &id, 4).join("behavior").exists());
    fs::remove_file(p.path("../broken")).unwrap();
    p
}

#[test]
fn repair_resumes_same_candidate() {
    let p = breaks_after_implementation();
    let id = p.latest().unwrap();
    let before = p.status(&id);
    assert_eq!(before["counters"]["attempts"], 3);
    expect(&p, &["resume", &id], 11);
    assert_eq!(p.status(&id)["candidate"], before["candidate"]);
    assert_eq!(
        &cli::completed(&p, &id)[..4],
        ["Plan", "CheckPlan", "Implement", "Test"]
    );
    assert_eq!(test_result(&p, &id)["behavior"], "Passed");
}

#[test]
fn impossible_and_unmeasurable_on_agent_and_test() {
    for bad in ["MemTotal: 1024 kB\nMemAvailable: 1024 kB", "unknown"] {
        for check in [false, true] {
            let p = if check {
                breaks_after_implementation()
            } else {
                project("memory: 2MiB")
            };
            p.write("../measures/meminfo", bad);
            let text = if check {
                expect(&p, &["resume", &p.latest().unwrap()], 10)
            } else {
                expect(&p, &RUN, 10)
            };
            assert!(text.contains("setup:"), "{text}");
            let dir = attempt(&p, &p.latest().unwrap(), if check { 5 } else { 1 });
            assert!(!dir.join("planner").exists() && !dir.join("behavior").exists());
        }
    }
}

#[test]
fn advisory_refusals_do_not_block() {
    let p = project("command: 'true'");
    p.replace("Processfile.yaml","checks:",r#"checks:
  a: { command: 'exit 1', required: false, run_on: [post_implementation], requires: { command: 'command -v nonexistent_helper_61' } }
  b: { command: 'exit 1', required: false, run_on: [post_implementation], requires: { memory: 2GiB } }"#);
    p.commit("Advisory checks");
    free(&p);
    expect(&p, &RUN, 11);
    let id = p.latest().unwrap();
    let results = test_result(&p, &id);
    assert_eq!(results["behavior"], "Passed");
    for name in ["a", "b"] {
        assert!(
            results[name]["NoResult"]
                .as_str()
                .unwrap()
                .starts_with("setup:")
        );
        assert!(!attempt(&p, &id, 4).join(name).exists());
    }
}

fn export(p: &Project) -> Value {
    let text = cli::ok(p, &["metrics", "--json"]);
    p.write("../export", &text);
    cli::ok(p, &["metrics", "--from", "../export", "--json"]);
    serde_json::from_str::<Value>(&text).unwrap()["runs"][0].clone()
}

#[test]
fn synthetic_pressure_and_metrics() {
    for (need, file, busy) in [
        ("cpus: 1", "after", "cpu  100 0 0 0 0\ncpu0\ncpu1"),
        (
            "memory: 2MiB",
            "meminfo",
            "MemTotal: 8192 kB\nMemAvailable: 1 kB",
        ),
        (
            "disk: 1MiB",
            "df",
            "header\n/dev/x 1000000 800000 200000 80% /",
        ),
    ] {
        let p = project(need);
        free(&p);
        p.write(&format!("../measures/{file}"), busy);
        let text = expect(&p, &RUN, 10);
        assert!(text.contains("no capacity:"), "{text}");
        let id = p.latest().unwrap();
        assert!(!attempt(&p, &id, 1).join("planner").exists());
        let run = export(&p);
        assert_eq!(run["why"], "no_capacity");
        assert_eq!(run["attempts"][0]["result"], "no_capacity");
        assert_eq!(run["pauses"][0]["why"], "no_capacity");
        free(&p);
        expect(&p, &["resume", &id], 11);
        assert!(export(&p)["pauses"][0]["to"].is_string());
    }
}

fn command(p: &Project, args: &[&str]) -> Command {
    let mut c = p.command(args);
    c.env("PROCESSFILE_MEASURES", p.path("../measures"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn finish(child: Child, code: i32) {
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
}

fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

fn marker(p: &Project) {
    cli::until("marker", || p.path("../waiting").exists());
}

fn crash(p: &Project, point: &str) {
    let out = command(p, &RUN)
        .env("PROCESSFILE_FAULT", point)
        .output()
        .unwrap();
    assert!(out.status.code().is_none(), "{out:?}");
}

#[test]
fn product_failure_and_mixed_results() {
    for refusal in ["", "no capacity:", "setup:"] {
        let p = project("command: 'echo probe', memory: 2MiB");
        p.replace(
            "Processfile.yaml",
            "command: sh test.sh",
            r#"command: 'echo check >> "$PROCESSFILE_HOME/../count"; test -f fixed'"#,
        );
        p.replace("Processfile.yaml","checks:",r#"checks:
  later: { command: 'true', required: true, run_on: [post_implementation], requires: { memory: 2MiB } }"#);
        let fix = r#"  - - write: { path: fixed, content: "done" }
    - commit: Fix assertion
    - return: { summary: Fixed. }
"#;
        p.replace(
            ".processfile/mock.yaml",
            "review:",
            &format!("{fix}{fix}review:"),
        );
        p.commit("Two required checks");
        free(&p);
        crash(&p, "check-judged");
        let id = p.latest().unwrap();
        if !refusal.is_empty() {
            let bad = if refusal == "setup:" {
                "unknown"
            } else {
                "MemTotal: 8192 kB\nMemAvailable: 1 kB"
            };
            p.write("../measures/meminfo", bad);
            let text = expect(&p, &["resume", &id], 10);
            assert!(text.contains(&format!("implement: {refusal}")), "{text}");
            assert!(!attempt(&p, &id, 5).join("implementer").exists());
            let results = test_result(&p, &id);
            assert!(
                results["later"]["NoResult"]
                    .as_str()
                    .unwrap()
                    .starts_with(refusal)
            );
            assert!(!attempt(&p, &id, 4).join("later").exists());
            free(&p);
        }
        assert_eq!(p.read("../count"), "check\n");
        expect(&p, &["resume", &id], 11);
        assert_eq!(test_result(&p, &id)["behavior"], "Failed");
        let dir = attempt(&p, &id, if refusal.is_empty() { 5 } else { 6 });
        assert!(dir.join("implementer").exists());
        assert!(!dir.join("material/log-4-ready.behavior.stdout").exists());
        assert!(p.inspect(&id).to_string().contains("ChecksFailed"));
    }
}

#[test]
fn interrupted_probes_roles_and_checks_are_collected_once() {
    let p = project(r#"command: 'echo "$PROCESSFILE_ATTEMPT" >> "$PROCESSFILE_HOME/../probes"'"#);
    p.replace("Processfile.yaml","checks:",r#"checks:
  duplicate: { command: 'true', required: true, run_on: [post_implementation], timeout: 1m,
               trusted_files: [test.sh], requires: { command: 'echo "$PROCESSFILE_ATTEMPT" >> "$PROCESSFILE_HOME/../probes"' } }"#);
    p.commit("Shared probe");
    p.crash(&RUN, "execution-launched");
    let id = p.latest().unwrap();
    let dir = attempt(&p, &id, 1);
    cli::until("probe exit", || {
        dir.join("ready.behavior/exit.json").exists()
    });
    p.crash(&["resume", &id], "execution-launched");
    cli::until("role exit", || dir.join("planner/exit.json").exists());
    p.crash(&["resume", &id], "check-judged");
    expect(&p, &["resume", &id], 11);
    let probes = p.read("../probes");
    let mut seen = Vec::new();
    for o in outputs(&p, &id) {
        let n = o["work"]["attempt"].as_u64().unwrap();
        let names = o["executions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        if names.contains(&"ready.behavior") {
            assert_eq!(names[0], "ready.behavior");
            seen.push(n.to_string());
        }
        assert!(!names.contains(&"ready.duplicate"));
    }
    assert_eq!(seen, probes.lines().collect::<Vec<_>>());
    assert_eq!(&seen[..4], ["1", "2", "3", "4"]);
}

#[test]
fn selected_base_reaches_nested_commands_across_refresh() {
    let p = project("command: sh nested probe");
    p.write(
        "nested",
        r#"if [ "$1" = check ] && [ ! -f "$PROCESSFILE_HOME/../go" ]; then
  touch "$PROCESSFILE_HOME/../waiting"
  until [ -f "$PROCESSFILE_HOME/../go" ]; do sleep 0.05; done
fi
sh -c 'git rev-parse "$PROCESSFILE_BASE^{commit}"'
"#,
    );
    p.replace(
        "Processfile.yaml",
        "command: sh test.sh",
        "command: sh nested check",
    );
    p.replace(
        "Processfile.yaml",
        "trusted_files: [test.sh]",
        "trusted_files: [test.sh, nested]",
    );
    let old = p.commit("Nested helper");
    let child = p.start(&RUN);
    marker(&p);
    p.write("other", "new");
    let new = p.commit("Move target");
    p.write("../go", "");
    finish(child, 11);
    let id = p.latest().unwrap();
    let mut bases = Vec::new();
    for o in outputs(&p, &id) {
        if o["result"]["Test"].is_null() {
            continue;
        }
        let mut pair = Vec::new();
        for e in o["executions"].as_array().unwrap() {
            let log = e["stdout"]["file"].as_str().unwrap();
            pair.push(fs::read_to_string(log).unwrap().trim().to_owned());
        }
        bases.push(pair);
    }
    assert_eq!(bases, [[old.clone(), old], [new.clone(), new]]);
}

#[test]
fn skipped_check_or_probe_cannot_disrupt_a_later_launch() {
    for (probe, required) in [(false, true), (false, false), (true, false)] {
        let p = Project::new(APPROVAL);
        let declaration = |cmd: &str| {
            if probe {
                format!("command: 'true', requires: {{ command: '{cmd}' }}")
            } else {
                format!("command: '{cmd}'")
            }
        };
        let a = declaration("exit 1");
        let b = declaration("sh marker");
        p.write(
            "marker",
            r#"mkdir -p build
touch build/marker
echo ran >> "$PROCESSFILE_HOME/../count"
touch "$PROCESSFILE_HOME/../waiting"
until test -e "$PROCESSFILE_HOME/../go"; do sleep 0.05; done
test -e build/marker
"#,
        );
        p.replace("Processfile.yaml","checks:",&format!("checks:\n  a: {{ {a}, required: {required}, run_on: [post_implementation] }}\n  b: {{ {b}, required: false, run_on: [post_implementation] }}"));
        p.commit("Two ordered launches");
        let absent = if probe { "ready.a" } else { "a" };
        let child = command(&p, &RUN)
            .env("PROCESSFILE_NO_BOUNDARY", absent)
            .spawn()
            .unwrap();
        marker(&p);
        let id = p.latest().unwrap();
        kill(child);
        let child = p.start(&["resume", &id]);
        std::thread::sleep(std::time::Duration::from_millis(500));
        p.write("../go", "");
        finish(child, if required { 10 } else { 11 });
        assert_eq!(p.read("../count"), "ran\n");
        let dir = attempt(&p, &id, 4);
        assert!(!dir.join(absent).exists() && !dir.join("a").exists());
        let results = test_result(&p, &id);
        assert_eq!(results["b"], "Passed", "{results}");
        let why = results["a"]["NoResult"].as_str().unwrap();
        assert!(
            why.starts_with(if probe { "setup:" } else { "not run:" }),
            "{why}"
        );
    }
}

fn limited() -> Project {
    let p = project("memory: 2MiB");
    p.replace(
        "Processfile.yaml",
        "version: 1",
        "version: 1\nlimits: { retries: 0 }",
    );
    p.write(
        "wait",
        r#"dir="$PROCESSFILE_HOME/.."
echo "$PROCESSFILE_RUN $1" >> "$dir/launched"
if [ -f "$dir/hold-$1" ]; then
  touch "$dir/waiting"
  until [ -f "$dir/go" ]; do sleep 0.05; done
fi"#,
    );
    let script = p.read(".processfile/mock.yaml").replace(
        "  - - return:\n        result:\n          Plan:",
        "  - - run: sh wait planner\n    - return:\n        result:\n          Plan:",
    );
    p.write(".processfile/mock.yaml", &script);
    p.replace(
        "Processfile.yaml",
        "command: sh test.sh",
        "command: sh wait behavior && sh test.sh",
    );
    p.commit("One at a time");
    p.write("../the state/settings.yaml", "capacity: { memory: 2MiB }");
    free(&p);
    p
}

fn holding(p: &Project, name: &str) -> Child {
    p.write(&format!("../hold-{name}"), "");
    let child = command(p, &RUN).spawn().unwrap();
    marker(p);
    child
}

#[test]
fn competing_runs_reserve_during_agents_and_checks() {
    for name in ["planner", "behavior"] {
        let p = limited();
        let child = holding(&p, name);
        let text = expect(&p, &RUN, 10);
        assert!(text.contains("no capacity:"), "{text}");
        let id = p.latest().unwrap();
        assert!(!attempt(&p, &id, 1).join("planner").exists());
        p.write("../go", "");
        finish(child, 11);
        expect(&p, &["resume", &id], 11);
    }
}

#[test]
fn interrupted_launch_with_zero_retries() {
    for (name, n, compete) in [
        ("planner", 1, true),
        ("behavior", 4, true),
        ("planner", 1, false),
        ("prepared", 1, true),
    ] {
        let p = limited();
        let prepared = name == "prepared";
        if prepared {
            crash(&p, "workspace-prepared");
        } else {
            let child = command(&p, &RUN)
                .env("PROCESSFILE_PAUSE", format!("supervisor-started:{name}"))
                .env("PROCESSFILE_PAUSE_FILE", p.path("../release"))
                .spawn()
                .unwrap();
            cli::until("pending execution", || {
                p.latest().is_some_and(|id| {
                    attempt(&p, &id, n)
                        .join(name)
                        .join("supervisor.log")
                        .exists()
                })
            });
            kill(child);
        }
        let id = p.latest().unwrap();
        let before = p.status(&id);
        let other = compete.then(|| holding(&p, "planner"));
        if compete {
            p.write("../release", "");
        }
        let text = expect(&p, &["resume", &id], 10);
        let after = p.status(&id);
        if let Some(child) = other {
            assert!(text.contains("no capacity:"), "{text}");
            for key in ["attempts", "failures_in_a_row", "interruptions_in_a_row"] {
                assert_eq!(before["counters"][key], after["counters"][key]);
            }
            if !prepared {
                let place = attempt(&p, &id, n).join(name);
                assert!(place.join("forestalled").exists());
                assert!(!place.join("child").exists());
            }
            p.write("../go", "");
            finish(child, 11);
            expect(&p, &["resume", &id], 11);
            let launches = p.read("../launched");
            for stage in ["planner", "behavior"] {
                assert_eq!(
                    launches.matches(&format!("{id} {stage}")).count(),
                    1,
                    "{launches}"
                );
            }
        } else {
            assert!(text.contains("no retries left"), "{text}");
            p.write("../release", "");
        }
    }
}

#[test]
fn a_recovered_advisory_reservation_cannot_block_required_work() {
    let p = project("memory: 1MiB");
    free(&p);
    p.replace("Processfile.yaml","checks:",r#"checks:
  a: { command: sh wait, required: false, run_on: [post_implementation], requires: { memory: 4MiB } }"#);
    p.write(
        "wait",
        r#"touch "$PROCESSFILE_HOME/../waiting"
until test -e "$PROCESSFILE_HOME/../go"; do sleep 0.05; done"#,
    );
    p.commit("Larger advisory reservation");
    let child = command(&p, &RUN).spawn().unwrap();
    marker(&p);
    kill(child);
    let id = p.latest().unwrap();
    p.write(
        "../measures/meminfo",
        "MemTotal: 8192 kB\nMemAvailable: 2048 kB",
    );
    let child = command(&p, &["resume", &id]).spawn().unwrap();
    cli::until("resume collecting the advisory check", || {
        processfile::executor::is_held(&p.home(), &id)
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    p.write("../go", "");
    finish(child, 11);
    assert_eq!(test_result(&p, &id)["behavior"], "Passed");
}
