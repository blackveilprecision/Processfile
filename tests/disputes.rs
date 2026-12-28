//! Rejection, remediation and disputes with the real program (scenarios 3 to 22 and 29).

#[path = "common/cli.rs"]
mod cli;
use cli::{ASK, Project};
use serde_json::{Map, Value, json};
use std::fs;

const GOOD: &str = "Hello, everyone\n";
const BAD: &str = "Goodbye\n";
const GREETING: &str = "messages/greeting.txt";

// What the agents do. A script is JSON, which is YAML as well.

struct Script(Map<String, Value>);

fn returns(stage: &str, result: Value) -> Value {
    json!([{ "return": { "result": { stage: result } } }])
}

fn plan(content: &str) -> Value {
    returns("Plan", json!({ "content": content, "assumptions": [] }))
}

fn object(kind: &str) -> Value {
    returns(
        "CheckPlan",
        json!([{ "kind": kind, "summary": format!("a {kind}") }]),
    )
}

fn accept() -> Value {
    returns("CheckPlan", json!([]))
}

fn rule_plan(rulings: Value) -> Value {
    returns("ArbitratePlan", json!({ "rulings": rulings }))
}

fn write(files: &[(&str, &str)]) -> Vec<Value> {
    let write =
        |(path, content): &(&str, &str)| json!({ "write": { "path": path, "content": content } });
    files.iter().map(write).collect()
}

/// Everything that is written gets committed.
fn implement(files: &[(&str, &str)]) -> Value {
    let mut actions = write(files);
    actions.push(json!({ "commit": "Change it" }));
    actions.push(json!({ "return": { "summary": "Done." } }));
    Value::Array(actions)
}

fn greet(message: &str) -> Value {
    implement(&[("messages/greeting.txt", message)])
}

fn review(findings: Value, rechecks: Value) -> Value {
    assess(findings, json!({}), rechecks)
}

fn assess(findings: Value, assessments: Value, rechecks: Value) -> Value {
    returns(
        "Review",
        json!({ "findings": findings, "assessments": assessments, "rechecks": rechecks }),
    )
}

fn pass() -> Value {
    review(json!([]), json!({}))
}

fn finding(summary: &str, relation: Value) -> Value {
    json!({
        "follow_up": {"when":"before release","action":"check names"}, "finding": { "kind": "Ordinary", "severity": "High", "summary": summary },
        "relation": relation,
    })
}

/// Something that exists.
fn file() -> Value {
    json!([{ "File": { "path": "greet.sh", "lines": [1, 2] } }])
}

fn answers(answers: &[(&str, &str, Value)]) -> Value {
    let answers = answers.iter().map(|(id, conclusion, evidence)| {
        let answer = json!({ "conclusion": conclusion, "evidence": evidence });
        (id.to_string(), answer)
    });
    returns("Challenge", Value::Object(answers.collect()))
}

fn ruling(conclusion: &str, choice: &str) -> Value {
    json!({
        "answer": { "conclusion": conclusion, "evidence": file() },
        "choice": choice,
        "judgment": {
            "question": "Does anybody depend on the old greeting?",
            "selected": "Nobody does",
            "confidence": "Low",
            "lasting_consequences": false,
            "alternatives": ["Keep both greetings"],
            "consequences": "Scripts that compare the greeting would fail",
            "correction": "Revert the commit",
        },
    })
}

fn arbitrate(rulings: &[(&str, Value)]) -> Value {
    let rulings = rulings.iter().cloned();
    let rulings = rulings.map(|(id, ruling)| (id.to_string(), ruling));
    returns("Arbitrate", Value::Object(rulings.collect()))
}

impl Script {
    /// One accepted plan. Everything else has to be added.
    fn new() -> Self {
        Script(Map::new())
            .then("plan", &[plan("Do it.")])
            .then("check_plan", &[accept()])
    }

    /// Replaces the turns of a stage.
    fn then(mut self, stage: &str, turns: &[Value]) -> Self {
        self.0.insert(stage.into(), turns.into());
        self
    }

    fn project(self) -> Project {
        Project::new(&Value::Object(self.0).to_string())
    }
}

/// With these limits, in place of the usual ones.
fn limit(project: &Project, limits: &str) {
    let text = project.read("Processfile.yaml");
    project.write(
        "Processfile.yaml",
        &format!("{text}limits: {{ {limits} }}\n"),
    );
    project.commit("Limits");
}

// What happened.

/// The stages of all attempts in order, marked with `!` if there was no usable result.
fn attempts(project: &Project, run: &str) -> Vec<String> {
    let inspected = project.inspect(run);
    let failures = inspected["run"]["failures"].as_object().unwrap();
    let events = inspected["events"].as_array().unwrap().iter();
    let started = events.map(|event| &event["entry"]["Event"]["Started"]);
    let started = started.filter_map(|work| Some((work["stage"].as_str()?, &work["attempt"])));
    let marked = started.map(
        |(stage, attempt)| match failures.get(&attempt.to_string()) {
            Some(_) => format!("{stage}!"),
            None => stage.into(),
        },
    );
    marked.collect()
}

/// The complete outputs of a stage, including those without a result.
fn outputs(project: &Project, run: &str, stage: &str) -> Vec<Value> {
    let inspected = project.inspect(run);
    let events = inspected["events"].as_array().unwrap().iter();
    let outputs = events.map(|event| event["content"]["Output"].clone());
    outputs
        .filter(|output| output["work"]["stage"] == stage)
        .collect()
}

fn state(project: &Project, run: &str) -> Value {
    project.inspect(run)["run"].clone()
}

fn findings(project: &Project, run: &str) -> Value {
    state(project, run)["findings"].clone()
}

fn reason(project: &Project, run: &str) -> String {
    project.status(run)["reason"].as_str().unwrap().into()
}

fn assert_stages(project: &Project, run: &str, expected: &str) {
    let expected: Vec<_> = expected.split_whitespace().collect();
    assert_eq!(attempts(project, run), expected);
}

/// Why the attempts without a usable result had none.
fn failures(project: &Project, run: &str) -> String {
    state(project, run)["failures"].to_string()
}

/// Runs all cases at the same time, each with a project of its own.
fn each<T: Send>(cases: impl IntoIterator<Item = T>, test: impl Fn(T) + Sync) {
    std::thread::scope(|scope| {
        for case in cases {
            scope.spawn(|| test(case));
        }
    });
}

// Planning

#[test]
fn rejected_plan_is_corrected_before_anything_is_implemented() {
    let script = Script::new()
        .then("plan", &[plan("Guess."), plan("Read it first.")])
        .then("check_plan", &[object("WrongFact"), accept()])
        .then("implement", &[greet(GOOD)])
        .then("review", &[pass()]);
    let project = script.project();
    let run = project.run(0);
    let expected = "Plan CheckPlan Plan CheckPlan Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    // The rejected plan is still there, and so is the reason.
    let plans = outputs(&project, &run, "Plan");
    assert_eq!(plans[0]["result"]["Plan"]["content"], "Guess.");
    assert_eq!(
        state(&project, &run)["requests"][0]["cause"],
        "PlanRejected"
    );
}

#[test]
fn arbiter_overrules_a_preference_but_not_a_fact() {
    let proceed = json!({ "Proceed": ruling("Uncertain", "Proceed")["judgment"] });
    let plans = [plan("One."), plan("Two."), plan("Three."), plan("Four.")];
    let objections = |kind: &str| [object(kind), object(kind), object(kind), accept()];
    let script = |kind: &str| {
        Script::new()
            .then("plan", &plans)
            .then("check_plan", &objections(kind))
            .then("arbitrate_plan", &[rule_plan(json!([proceed]))])
            .then("implement", &[greet(GOOD)])
            .then("review", &[pass()])
    };
    let disputed = "Plan CheckPlan Plan CheckPlan Plan CheckPlan ArbitratePlan";
    let rest = "Implement Test Review PreMerge Merge";
    let project = script("Preference").project();
    let run = project.run(0);
    assert_stages(&project, &run, &format!("{disputed} {rest}"));
    let decisions = &state(&project, &run)["decisions"];
    assert_eq!(decisions[0]["judgment"]["selected"], "Nobody does");
    // For a fact, the same ruling only leads to another plan, which is checked again.
    let project = script("WrongFact").project();
    let run = project.run(0);
    assert_stages(&project, &run, &format!("{disputed} Plan CheckPlan {rest}"));
    assert_eq!(state(&project, &run)["decisions"], json!([]));
}

#[test]
fn objection_is_refuted_with_evidence_that_exists() {
    let refute = |path: &str| {
        let evidence = json!([{ "File": { "path": path, "lines": null } }]);
        rule_plan(json!([{ "Refuted": { "evidence": evidence } }]))
    };
    let script = Script::new()
        .then("plan", &[plan("One."), plan("Two.")])
        .then("check_plan", &[object("WrongFact"), object("WrongFact")])
        .then(
            "arbitrate_plan",
            &[refute("no/such/file"), refute("greet.sh")],
        )
        .then("implement", &[greet(GOOD)])
        .then("review", &[pass()]);
    let project = script.project();
    limit(&project, "plan_corrections: 0");
    let run = project.run(0);
    let expected = "Plan CheckPlan ArbitratePlan Plan CheckPlan ArbitratePlan \
                    Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    let rulings = outputs(&project, &run, "ArbitratePlan");
    let evidence = &rulings[0]["result"]["ArbitratePlan"]["rulings"][0]["Refuted"]["evidence"][0];
    assert_eq!(evidence["Unresolved"]["reason"], "there is no such file");
}

#[test]
fn failed_reconciliation_leads_to_one_alternative_and_then_to_a_person() {
    let reconcile = rule_plan(json!([{ "Reconcile": { "instruction": "Use both" } }]));
    let plans: Vec<_> = (1..=5).map(|n| plan(&format!("Plan {n}."))).collect();
    let mut checks = vec![object("MissingRequirement"); 4];
    checks.push(accept());
    let script = Script::new()
        .then("plan", &plans)
        .then("check_plan", &checks)
        .then("arbitrate_plan", &vec![reconcile; 4])
        .then("implement", &[greet(GOOD)])
        .then("review", &[pass()]);
    let project = script.project();
    limit(&project, "plan_corrections: 0, reconciliations: 1");
    let old = project.main();
    let run = project.run(11);
    let round = "Plan CheckPlan ArbitratePlan";
    let disputed = [round; 4].join(" ");
    assert_stages(&project, &run, &disputed);
    assert!(reason(&project, &run).contains("still disputed: a MissingRequirement"));
    let requests = state(&project, &run)["requests"].clone();
    let causes: Vec<_> = requests
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["cause"])
        .collect();
    assert_eq!(causes, ["Reconcile", "Alternative", "Reconcile"]);
    assert_eq!(project.main(), old);
    // A person allows one more attempt.
    project.decide(&run, "retry", 0);
    let expected = format!("{disputed} Plan CheckPlan Implement Test Review PreMerge Merge");
    assert_stages(&project, &run, &expected);
}

#[test]
fn only_missing_information_without_an_alternative_needs_a_person() {
    let ask = |kept: &str| {
        let plan =
            json!({ "content": kept, "missing_information": "the language", "assumptions": [] });
        returns("Plan", plan)
    };
    let script = Script::new()
        .then(
            "plan",
            &[plan("First."), ask("Second."), plan("In English.")],
        )
        .then("check_plan", &[accept(), accept(), accept()])
        .then("implement", &[greet(BAD), greet(GOOD)])
        .then("review", &[pass()]);
    let project = script.project();
    limit(&project, "validation_repairs: 0");
    // The failed check leads to another plan, which cannot be made without an answer.
    let run = project.run(11);
    assert_stages(
        &project,
        &run,
        "Plan CheckPlan Implement Test Plan CheckPlan",
    );
    assert_eq!(reason(&project, &run), "missing information: the language");
    let first = state(&project, &run)["candidate"]["commit"].clone();
    project.decide_with(&run, &["replan", "--message", "English."], 0);
    // The work continued from what was there.
    let last = state(&project, &run)["candidate"]["commit"].clone();
    let parent = project.clone(&["rev-parse", &format!("{}^", last.as_str().unwrap())]);
    assert_eq!(parent, first);
    let cause = &state(&project, &run)["requests"][1]["cause"]["Person"];
    assert_eq!(cause, "English.");
}

// Validation

#[test]
fn failed_check_is_repaired_and_validated_again() {
    let script = Script::new()
        .then("implement", &[greet(BAD), greet(GOOD)])
        .then("review", &[pass()]);
    let project = script.project();
    let run = project.run(0);
    let expected = "Plan CheckPlan Implement Test Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    let tests = outputs(&project, &run, "Test");
    assert_eq!(tests[0]["result"]["Test"]["behavior"], "Failed");
    assert_ne!(tests[0]["candidate"], tests[1]["candidate"]);
    // The counter starts again, and the request names the check.
    let state = state(&project, &run);
    assert_eq!(state["counters"]["test_repairs"], 0);
    let cause = json!({ "ChecksFailed": { "stage": "Test", "checks": ["behavior"] } });
    assert_eq!(state["requests"][0]["cause"], cause);
}

#[test]
fn check_that_keeps_failing_ends_with_a_person_and_stops_no_other_run() {
    let words = ["Bye\n", "Bye bye\n", "Farewell\n", "So long\n"].map(greet);
    let script = Script::new()
        .then("plan", &[plan("One."), plan("Two.")])
        .then("check_plan", &[accept(), accept()])
        .then("implement", &words);
    let project = script.project();
    limit(&project, "validation_repairs: 1, replans: 1");
    let old = project.main();
    let run = project.run(11);
    let round = "Plan CheckPlan Implement Test Implement Test";
    assert_stages(&project, &run, &format!("{round} {round}"));
    assert!(reason(&project, &run).contains("Replans"));
    assert_eq!(project.main(), old);
    // Another run is not affected.
    let other = Script::new()
        .then("implement", &[greet(GOOD)])
        .then("review", &[pass()]);
    project.write(
        ".processfile/mock.yaml",
        &Value::Object(other.0).to_string(),
    );
    project.commit("Another script");
    project.run(0);
    assert_eq!(project.status(&run)["state"], "awaiting_human");
    project.decide(&run, "cancel", 12);
}

/// The example with these checks after the implementation.
fn with_checks(script: Script, checks: &str) -> Project {
    let project = script.project();
    let text = project.read("Processfile.yaml");
    let (before, after) = text.split_once("  syntax:").unwrap();
    project.write(
        "Processfile.yaml",
        &format!("{before}{checks}\n  syntax:{after}"),
    );
    project.commit("More checks");
    project
}

#[test]
fn checks_without_a_result_wait_until_the_failures_are_repaired() {
    let cases = [
        ("command: no-such-command, timeout: 1m", "was not found"),
        ("command: sleep 30, timeout: 1s", "time limit"),
    ];
    each(cases, |(check, expected)| {
        let script = Script::new().then("implement", &[greet(BAD), greet(GOOD)]);
        let extra = format!(
            "  advice: {{ command: exit 1, run_on: [post_implementation], required: false }}
  extra: {{ {check}, run_on: [post_implementation], required: true }}"
        );
        let project = with_checks(script, &extra);
        let old = project.main();
        let run = project.run(10);
        // The failure was repaired. What is left is nothing that a change of the code could help.
        assert_stages(
            &project,
            &run,
            "Plan CheckPlan Implement Test Implement Test",
        );
        let state = state(&project, &run);
        let cause = &state["requests"][0]["cause"]["ChecksFailed"]["checks"];
        assert_eq!(cause, &json!(["behavior"]));
        let reason = reason(&project, &run);
        assert!(
            reason.contains("extra: ") && reason.contains(expected),
            "{reason}"
        );
        assert!(!reason.contains("advice") && !reason.contains("behavior"));
        // Resuming repeats the checks, and still nothing passes.
        assert_eq!(project.cli(&["resume", &run]).code, 10);
        assert_eq!(attempts(&project, &run).last().unwrap(), "Test");
        assert_eq!(project.main(), old);
    });
}

#[test]
fn failed_advisory_check_is_recorded_and_does_not_block() {
    let script = Script::new()
        .then("implement", &[greet(GOOD)])
        .then("review", &[pass()]);
    let extra = "  advice: { command: exit 1, run_on: [post_implementation], required: false }";
    let project = with_checks(script, extra);
    let run = project.run(0);
    let tests = outputs(&project, &run, "Test");
    assert_eq!(tests[0]["result"]["Test"]["advice"], "Failed");
}

#[test]
fn uncommitted_files_are_a_part_of_the_candidate() {
    let mut implement = write(&[("messages/greeting.txt", GOOD), ("messages/new.txt", "x\n")]);
    implement.push(json!({ "run": "git add messages/greeting.txt && git commit -qm Partly" }));
    let listed = ["messages/greeting.txt", "messages/old.txt"];
    implement.push(json!({ "return": { "summary": "Done.", "files": listed } }));
    // The reviewer is told what the implementer has not said.
    let told = "cp \"$PROCESSFILE_FILES\" \"$PROCESSFILE_HOME/../told\"";
    let mut examine = pass();
    examine
        .as_array_mut()
        .unwrap()
        .insert(0, json!({ "run": told }));
    let script = Script::new()
        .then("implement", &[Value::Array(implement)])
        .then("review", &[examine]);
    let project = script.project();
    let run = project.run(0);
    let expected = "Plan CheckPlan Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    assert_eq!(project.read("messages/new.txt"), "x\n");
    let output = &outputs(&project, &run, "Implement")[0];
    assert_eq!(output["executions"].as_array().unwrap().len(), 1);
    let expected = json!({
        "listed": listed,
        "unexpected": ["messages/new.txt"],
        "unchanged": ["messages/old.txt"],
        "included": [],
        "ignored": [],
        "omitted": 0,
    });
    assert_eq!(output["files"], expected);
    let told: Value = serde_json::from_str(&project.read("../told")).unwrap();
    assert_eq!(told, json!([{ "attempt": 3, "files": expected }]));
    // How long the engine took is recorded for every stage that has a workspace.
    assert!(output["timings"]["candidate"].is_u64(), "{output}");
    for stage in ["Plan", "Implement", "Test", "Review", "PreMerge"] {
        let timings = &outputs(&project, &run, stage)[0]["timings"];
        assert!(
            timings["workspace"].as_u64() > Some(0),
            "{stage}: {timings}"
        );
    }
    let text = project.cli(&["inspect", &run]).text;
    for line in [
        "changed, but not in the implementer's list: messages/new.txt",
        "in the implementer's list, but not changed: messages/old.txt",
        "the implementer's own commits are kept, up to ",
        "making the candidate took ",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

#[test]
fn implementer_that_left_the_branch_does_not_lose_anything() {
    let mut away = vec![json!({ "run": "git checkout -q --detach" })];
    away.extend(write(&[("messages/greeting.txt", GOOD)]));
    away.push(json!({ "commit": "Elsewhere" }));
    away.push(json!({ "run": "git checkout -q -" }));
    away.extend(write(&[("messages/other.txt", "other\n")]));
    away.push(json!({ "return": { "summary": "Done." } }));
    // Whoever says nothing about the files has not listed them, and that is what the reviewer gets to know.
    let script = Script::new()
        .then("implement", &[Value::Array(away)])
        .then("review", &[pass()]);
    let project = script.project();
    let run = project.run(0);
    // Its files are as it left them.
    assert_eq!(project.read("messages/other.txt"), "other\n");
    assert_ne!(project.read("messages/greeting.txt"), GOOD);
    let output = &outputs(&project, &run, "Implement")[0];
    assert!(output["files"]["listed"].is_null(), "{output}");
    let subjects = project.clone(&["log", "--all", "--format=%s"]);
    assert!(subjects.contains("Elsewhere"), "{subjects}");
}

// Reviews

/// One finding, which the challenger confirms, then these reviews of the next candidate.
fn confirmed(next: &[Value]) -> Script {
    let mut reviews = vec![review(
        json!([finding("It is rude", Value::Null)]),
        json!({}),
    )];
    reviews.extend_from_slice(next);
    let more = ["Hello\n\n", "Hello, you\n", GOOD].map(greet);
    let mut implementations = vec![greet("Hello, fool\n")];
    implementations.extend(more[1..].iter().cloned());
    Script::new()
        .then("implement", &implementations)
        .then("review", &reviews)
        .then("challenge", &[answers(&[("1", "Confirmed", file())])])
}

fn fixed() -> Value {
    json!({ "1": { "Fixed": { "evidence": [{ "File": { "path": "messages/greeting.txt", "lines": null } }] } } })
}

#[test]
fn confirmed_finding_is_fixed_and_checked_in_a_focused_review() {
    // The second review does not mention the open finding, and the third calls it fixed without showing it.
    let unproven = json!({ "1": { "Fixed": { "evidence": [{ "Text": "I looked at it" }] } } });
    let reviews = [
        pass(),
        review(json!([]), unproven),
        review(json!([]), fixed()),
    ];
    let project = confirmed(&reviews).project();
    let run = project.run(0);
    let expected = "Plan CheckPlan Implement Test Review Challenge \
                    Implement Test Review! Review! Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    assert!(failures(&project, &run).contains("an earlier finding was not answered"));
    let reviews = outputs(&project, &run, "Review");
    let first = &reviews[0];
    assert_eq!(first["work"]["since"], Value::Null);
    assert_eq!(reviews[3]["work"]["since"], first["candidate"]);
    let state = state(&project, &run);
    assert_eq!(state["counters"]["review_rejections"], 0);
    let finding = &state["findings"]["1"];
    assert_eq!(finding["disposition"], "Fixed");
    assert_eq!(finding["raised_in"], first["candidate"]);
}

#[test]
fn repeated_rejection_leads_to_a_new_plan_that_keeps_what_was_done() {
    let still = |words: &str| {
        let continues = json!({ "Continues": 1 });
        review(json!([finding(words, continues)]), json!({}))
    };
    let script = |second: &str, reviews: &[Value]| {
        confirmed(reviews)
            .then("plan", &[plan("Do it."), plan(second)])
            .then("check_plan", &[accept(), accept()])
    };
    // The challenger already confirmed the finding, and other words are no reason to ask again.
    let rejected = "Plan CheckPlan Implement Test Review Challenge Implement Test Review";
    let rest = "Implement Test Review PreMerge Merge";
    let reviews = [still("The tone is wrong"), review(json!([]), fixed())];
    // After a new plan the implementation continues, and one finding was fixed, not three.
    let project = script("Do it politely.", &reviews).project();
    let run = project.run(0);
    assert_stages(&project, &run, &format!("{rejected} Plan CheckPlan {rest}"));
    let found = findings(&project, &run);
    assert_eq!(found.as_object().unwrap().len(), 1, "{found}");
    assert_eq!(found["1"]["finding"]["summary"], "It is rude");
    assert_eq!(found["1"]["restated"][0]["summary"], "The tone is wrong");
    let commits = project.git(&["rev-list", "--count", "main^1..main^2"]);
    assert_eq!(commits, "3");
    // The first review for a new plan covers everything again.
    let reviews = outputs(&project, &run, "Review");
    assert_eq!(reviews[2]["work"]["since"], Value::Null);

    // If the plan comes back unchanged, only the findings are fixed. The plan is not even checked again.
    let reviews = [still("The tone is wrong"), review(json!([]), fixed())];
    let project = script("Do it.", &reviews).project();
    let run = project.run(0);
    let last = attempts(&project, &run).join(" ");
    assert_eq!(last, format!("{rejected} Plan {rest}"));
}

#[test]
fn refutation_needs_evidence_that_can_be_followed() {
    let file = |path: &str, lines: Value| json!({ "File": { "path": path, "lines": lines } });
    let check = |name: &str, attempt: u32| json!({ "Check": { "name": name, "attempt": attempt } });
    // The words that start with @ are replaced by what they stand for.
    let cases = [
        (json!([file("greet.sh", json!([1, 2]))]), true, ""),
        (json!([file("messages/old.txt", json!([1, 1]))]), true, ""),
        (json!([check("behavior", 4)]), true, ""),
        (json!([{ "Attempt": 3 }]), true, ""),
        (json!([{ "Commit": "@HEAD" }]), true, ""),
        (json!([{ "Artifact": "@ARTIFACT" }]), true, ""),
        // One good reference is enough. The other one is still shown as what it is.
        (
            json!([{ "Attempt": 99 }, { "Attempt": 3 }]),
            true,
            "no completed attempt",
        ),
        (json!([]), false, ""),
        (json!([{ "Text": "I am sure" }]), false, ""),
        (
            json!([file("no/such/file", Value::Null)]),
            false,
            "no such file",
        ),
        (
            json!([file("messages", Value::Null)]),
            false,
            "no such file",
        ),
        (
            json!([file("../outside", Value::Null)]),
            false,
            "outside repository",
        ),
        (
            json!([file("greet.sh", json!([2, 900]))]),
            false,
            "no such lines",
        ),
        (
            json!([file("greet.sh", json!([0, 1]))]),
            false,
            "no such lines",
        ),
        (json!([check("behavior", 3)]), false, "no result there"),
        (json!([check("invented", 4)]), false, "no result there"),
        (json!([{ "Attempt": 6 }]), false, "no completed attempt"),
        (json!([{ "Artifact": "0123" }]), false, "no such artifact"),
        (
            json!([{ "Commit": "@BRANCH" }]),
            false,
            "does not contain it",
        ),
        (
            json!([{ "Commit": "0123456789012345678901234567890123456789" }]),
            false,
            "does not contain it",
        ),
        // A commit of the repository, but not one that was examined.
        (
            json!([{ "Commit": "@OTHER" }]),
            false,
            "does not contain it",
        ),
    ];
    let ids: Vec<_> = (1..=cases.len()).map(|n| n.to_string()).collect();
    let raised = ids
        .iter()
        .map(|id| finding(&format!("Defect {id}"), Value::Null));
    let refuted = ids
        .iter()
        .zip(&cases)
        .map(|(id, (evidence, ..))| (&**id, "Refuted", evidence.clone()));
    let refuted = answers(&refuted.collect::<Vec<_>>())[0]["return"].to_string();
    let replace = format!(
        "{ASK}\nsed -e s#@BRANCH#processfile/$PROCESSFILE_RUN# -e s/@HEAD/$(git rev-parse HEAD)/ -e s/@OTHER/$(git commit-tree -m x HEAD^{{tree}})/ \
         -e s/@ARTIFACT/$(cat \"$PROCESSFILE_HOME/../artifact\")/ \
         > \"$OUTPUT\" <<'END'\n{refuted}\nEND"
    );
    let unsettled = ids
        .iter()
        .zip(&cases)
        .filter(|(_, (_, settled, _))| !settled);
    let unsettled: Vec<_> = unsettled.map(|(id, _)| &**id).collect();
    let rulings = unsettled
        .iter()
        .map(|id| (*id, ruling("Refuted", "Proceed")));
    let delete = json!([
        { "delete": "messages/old.txt" }, { "commit": "Delete it" }, { "return": { "summary": "Done." } }
    ]);
    let script = Script::new()
        .then("implement", &[delete])
        .then("review", &[review(raised.collect(), json!({}))])
        .then("challenge", &[json!([{ "run": replace }])])
        .then("arbitrate", &[arbitrate(&rulings.collect::<Vec<_>>())]);
    let project = script.project();
    project.when_asked("ls '../the state/artifacts' | head -1 | cut -d. -f1 > ../artifact");
    project.write("messages/old.txt", "Hi\n");
    project.commit("An old message");
    let run = project.run(0);
    let stages = "Plan CheckPlan Implement Test Review Challenge Arbitrate PreMerge Merge";
    assert_stages(&project, &run, stages);
    let output = outputs(&project, &run, "Challenge")[0].clone();
    for (id, (evidence, _, flaw)) in ids.iter().zip(&cases) {
        let found = output["result"]["Challenge"][id]["evidence"].to_string();
        assert_eq!(
            found.contains("Unresolved"),
            !flaw.is_empty(),
            "{evidence}: {found}"
        );
        assert!(found.contains(flaw), "{evidence}: {found}");
    }
    // The arbiter was asked about exactly those that were not settled.
    let history = project.inspect(&run)["events"].clone();
    let disputed = history.as_array().unwrap().iter().flat_map(|event| {
        let decisions = event["decisions"].as_array().unwrap().iter();
        let disputed = decisions.filter(|d| d["outcome"]["disposition"] == "Disputed");
        disputed
            .map(|d| d["outcome"]["finding"].to_string())
            .collect::<Vec<_>>()
    });
    assert_eq!(disputed.collect::<Vec<_>>(), unsettled);
}

#[test]
fn findings_keep_their_identity() {
    let related =
        |words: &str, relation: Value| review(json!([finding(words, relation)]), json!({}));
    let and_fixed =
        |words: &str, relation: Value| review(json!([finding(words, relation)]), fixed());
    let wrong = [
        related("The tone is wrong", Value::Null),
        related("The tone is wrong", json!({ "Continues": 7 })),
        // The earlier finding is still open, so it has to be answered.
        related("Something else", json!("New")),
        and_fixed("The tone is wrong", json!({ "Continues": 1 })),
        and_fixed("Something else", json!({ "CausedByFixOf": 7 })),
    ];
    let expected = [
        "does not say how it is related",
        "continues one that does not exist",
        "an earlier finding was not answered",
        "called fixed and raised again",
        "blamed on a fix that does not exist",
    ];
    each(wrong.into_iter().zip(expected), |(review, expected)| {
        let project = confirmed(&vec![review; 3]).project();
        let run = project.run(10);
        let failure = failures(&project, &run);
        assert!(failure.contains(expected), "{failure}");
        assert_eq!(findings(&project, &run).as_object().unwrap().len(), 1);
    });

    // The fix introduced a second defect, and later the first one is back in other words.
    let reviews = [
        and_fixed("It lacks a comma", json!({ "CausedByFixOf": 1 })),
        review(
            json!([finding("It insults people", json!({ "Continues": 1 }))]),
            json!({ "2": fixed()["1"] }),
        ),
        review(json!([]), fixed()),
    ];
    let words = ["Hello, fool\n", "Hello you\n", "Hello, idiot\n", GOOD].map(greet);
    let one = |id: &str| answers(&[(id, "Confirmed", file())]);
    let script = confirmed(&reviews)
        .then("implement", &words)
        .then("challenge", &[one("1"), one("2"), one("1")]);
    let project = script.project();
    limit(&project, "review_rejections: 9");
    let run = project.run(0);
    let found = findings(&project, &run);
    assert_eq!(found.as_object().unwrap().len(), 2, "{found}");
    assert_eq!(found["2"]["caused_by"], 1);
    assert_eq!(found["1"]["caused_by"], Value::Null);
    assert_eq!(found["1"]["restated"][0]["summary"], "It insults people");
    assert_eq!(found["1"]["reopened"].as_array().unwrap().len(), 1);
    assert_eq!(found["1"]["disposition"], "Fixed");
    let text = project.cli(&["inspect", &run]).text;
    for expected in [
        "introduced by the fix of finding 1",
        "also described as: It insults people",
        "was Fixed: \"raised again: It insults people\"",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
}

#[test]
fn malformed_and_incomplete_answers_pause_the_run() {
    let text = json!([{ "return_text": "{" }]);
    let none = json!({});
    let raised = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let uncertain = answers(&[("1", "Uncertain", file())]);
    let cases = [
        ("review", text.clone()),
        ("challenge", text.clone()),
        ("challenge", returns("Challenge", none.clone())),
        ("arbitrate", text),
        ("arbitrate", returns("Arbitrate", none)),
    ];
    each(cases, |(stage, turn)| {
        let script = Script::new()
            .then("implement", &[greet(GOOD)])
            .then("review", std::slice::from_ref(&raised))
            .then("challenge", std::slice::from_ref(&uncertain))
            .then(stage, &vec![turn; 3]);
        let project = script.project();
        let old = project.main();
        let run = project.run(10);
        let attempts = attempts(&project, &run);
        let name = format!("{}{}!", stage[..1].to_uppercase(), &stage[1..]);
        assert_eq!(
            attempts[attempts.len() - 3..],
            [name.clone(), name.clone(), name]
        );
        assert!(reason(&project, &run).contains("no retries left"));
        assert_eq!(project.main(), old);
    });
}

/// Reviewer, challenger and arbiter may build something to reproduce a problem. It is kept, and nobody else finds it.
#[test]
fn whoever_examines_a_candidate_may_change_files_and_the_candidate_never_changes() {
    let changing = |turn: Value| {
        let mut actions = vec![json!({ "run": "test ! -e proof.txt && git diff --quiet HEAD" })];
        actions.extend(write(&[(GREETING, "Tried\n"), ("proof.txt", "x\n")]));
        actions.extend(turn.as_array().unwrap().clone());
        Value::Array(actions)
    };
    let raised = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let ruled = arbitrate(&[("1", ruling("Refuted", "Proceed"))]);
    let challenged = answers(&[("1", "Uncertain", file())]);
    let script = Script::new()
        .then("check_plan", &[changing(accept()), accept()])
        .then("implement", &[greet(GOOD)])
        .then("review", &[changing(raised)])
        .then("challenge", &[changing(challenged)])
        .then("arbitrate", &[changing(ruled)]);
    let project = script.project();
    let run = project.run(0);
    // Whoever examines a plan has nothing to try out.
    let expected =
        "Plan CheckPlan! CheckPlan Implement Test Review Challenge Arbitrate PreMerge Merge";
    assert_stages(&project, &run, expected);
    assert!(failures(&project, &run).contains("the plan_checker must not change the workspace"));
    for (stage, name) in [
        ("CheckPlan", "2-plan_checker"),
        ("Review", "6-reviewer"),
        ("Challenge", "7-challenger"),
        ("Arbitrate", "8-arbiter"),
    ] {
        let kept = outputs(&project, &run, stage)[0]["kept"][name].clone();
        let file = format!("{}:proof.txt", kept.as_str().unwrap());
        assert_eq!(project.clone(&["show", &file]), "x");
    }
    assert_eq!(project.read(GREETING), GOOD);
    assert!(!project.path("proof.txt").exists());
}

/// An unexpected file.
const DEBUG: &str = "messages/debug.txt";

/// Writes these files, and mentions only the greeting.
fn careless(files: &[(&str, &str)]) -> Value {
    let mut work = write(files);
    work.push(json!({ "return": { "summary": "Done.", "files": [GREETING] } }));
    Value::Array(work)
}

/// A reviewer who also keeps what it was told about the files.
fn examine(answer: Value, n: u32) -> Value {
    let tell = format!("cp \"$PROCESSFILE_FILES\" \"$PROCESSFILE_HOME/../told-{n}\"");
    let mut turn = vec![json!({ "run": tell })];
    turn.extend(answer.as_array().unwrap().clone());
    Value::Array(turn)
}

/// The attempts it was told about, and their unexpected files.
fn told(project: &Project, n: u32) -> Vec<(u64, Value)> {
    let told: Value = serde_json::from_str(&project.read(&format!("../told-{n}"))).unwrap();
    let told = told.as_array().unwrap().iter();
    let one = |one: &Value| {
        let attempt = one["attempt"].as_u64().unwrap();
        (attempt, one["files"]["unexpected"].clone())
    };
    told.map(one).collect()
}

/// A file that nobody has expected is still there when a later implementer, who does not know about it, repairs something
/// else. The reviewer sees only the last candidate.
#[test]
fn unexpected_file_of_an_earlier_attempt_is_shown_to_the_next_reviewer() {
    let raised = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let script = Script::new()
        .then(
            "implement",
            &[
                careless(&[(GREETING, BAD), (DEBUG, "x\n")]),
                careless(&[(GREETING, "Hello, fool\n")]),
                careless(&[(GREETING, GOOD)]),
            ],
        )
        // One that is not complete is no review.
        .then(
            "review",
            &[
                json!([{ "exit": 1 }]),
                examine(raised, 1),
                examine(review(json!([]), fixed()), 2),
            ],
        )
        .then("challenge", &[answers(&[("1", "Confirmed", file())])]);
    let project = script.project();
    let run = project.run(0);
    let expected = "Plan CheckPlan Implement Test Implement Test Review! Review Challenge \
                    Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    assert_eq!(told(&project, 1), [(3, json!([DEBUG])), (5, json!([]))]);
    // What an earlier review has seen is not shown again.
    assert_eq!(told(&project, 2), [(10, json!([]))]);
}

/// An answer in the right form that the engine rejects, because it leaves something open, is no review either.
#[test]
fn unexpected_file_is_shown_again_after_reviews_that_were_rejected() {
    let test = "tests/added.sh";
    let sound = assess(json!([]), json!({ test: "Sound" }), json!({}));
    let script = Script::new()
        .then(
            "implement",
            &[
                careless(&[(GREETING, GOOD), (DEBUG, "x\n"), (test, "sh greet.sh\n")]),
                careless(&[(GREETING, "Hello, you\n")]),
            ],
        )
        .then("review", &[pass(), pass(), pass(), examine(sound, 1)]);
    let project = script.project();
    let run = project.run(10);
    assert!(failures(&project, &run).contains("was not assessed"));
    project.decide_with(&run, &["fix", "--message", "Greet me"], 11);
    let expected = "Plan CheckPlan Implement Test Review! Review! Review! Implement Test Review \
                    PreMerge";
    assert_stages(&project, &run, expected);
    assert_eq!(
        told(&project, 1),
        [(3, json!([DEBUG, test])), (8, json!([]))]
    );
}

// Arbitration and people

/// One finding about a harmless change that the challenger cannot settle, and what the arbiter says.
fn disputed(ruling: Value) -> Script {
    Script::new()
        .then("implement", &[greet(GOOD), greet("Hello, you\n")])
        .then(
            "review",
            &[review(
                json!([finding("It is rude", Value::Null)]),
                json!({}),
            )],
        )
        .then("challenge", &[answers(&[("1", "Uncertain", file())])])
        .then("arbitrate", &[arbitrate(&[("1", ruling)])])
}

#[test]
fn provisional_decision_continues_with_a_record_and_a_person_merges() {
    let mut turn = arbitrate(&[("1", ruling("Uncertain", "Proceed"))]);
    turn[0]["return"]["notes"] = json!({ "research": [
        { "question": "Who reads it?", "conclusions": "Nobody known.",
          "sources": [{ "location": "https://example.org/greetings", "version": "2" }] },
        { "question": "Says who?", "conclusions": "Trust me.", "sources": [] },
    ] });
    let script = disputed(ruling("Uncertain", "Proceed")).then("arbitrate", &[turn]);
    let project = script.project();
    let old = project.main();
    let run = project.run(11);
    let expected = "Plan CheckPlan Implement Test Review Challenge Arbitrate PreMerge";
    assert_stages(&project, &run, expected);
    assert!(reason(&project, &run).contains("finding 1 was only allowed provisionally"));
    assert_eq!(project.main(), old);
    let decision = state(&project, &run)["decisions"][0].clone();
    assert_eq!(decision["subject"], json!({ "Finding": 1 }));
    assert_eq!(decision["evidence"], file());
    let notes = outputs(&project, &run, "Arbitrate")[0]["notes"].clone();
    // Research without a source is none.
    assert_eq!(notes["research"].as_array().unwrap().len(), 1);
    assert_eq!(notes["dropped"], 1);
    let text = project.cli(&["inspect", &run]).text;
    for expected in [
        "Does anybody depend on the old greeting? -> Nobody does",
        "instead of: Keep both greetings",
        "correction: Revert the commit",
        "evidence: greet.sh:1-2",
        "research: Who reads it? Nobody known. (https://example.org/greetings)",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    project.decide(&run, "approve", 0);
    assert_ne!(project.main(), old);
}

#[test]
fn confirmed_defect_blocks_whatever_the_arbiter_prefers() {
    // The arbiter confirms a disputed finding, beside one that nobody disputes. One fix covers both.
    let fixed = json!({ "1": fixed()["1"], "2": fixed()["1"] });
    let two = json!([
        finding("It is rude", Value::Null),
        finding("It is long", Value::Null)
    ]);
    let script = disputed(ruling("Confirmed", "Proceed"))
        .then(
            "review",
            &[review(two, json!({})), review(json!([]), fixed)],
        )
        .then(
            "challenge",
            &[answers(&[
                ("1", "Uncertain", file()),
                ("2", "Confirmed", file()),
            ])],
        );
    let project = script.project();
    let run = project.run(0);
    let expected = "Plan CheckPlan Implement Test Review Challenge Arbitrate \
                    Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    let state = state(&project, &run);
    assert_eq!(state["requests"].as_array().unwrap().len(), 1);
    assert_eq!(state["decisions"], json!([]));
}

#[test]
fn provisional_decision_replaces_neither_a_check_nor_a_policy() {
    // The check before the merge fails, after the finding was allowed.
    let holds = json!({ "1": { "Holds": { "evidence": file() } } });
    let first = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let reviews = [first, review(json!([]), holds)];
    let script = disputed(ruling("Uncertain", "Proceed")).then("review", &reviews);
    let project = script.project();
    let once = "grep -q you messages/greeting.txt";
    project.replace("Processfile.yaml", "sh -n greet.sh", once);
    project.replace(
        "Processfile.yaml",
        "[\"messages/**\"]",
        "[\"**\"], human_paths: [messages/*]",
    );
    project.commit("Other policy");
    let run = project.run(11);
    let expected = "Plan CheckPlan Implement Test Review Challenge Arbitrate PreMerge \
                    Implement Test Review PreMerge";
    assert_stages(&project, &run, expected);
    let reason = reason(&project, &run);
    assert!(reason.contains("in `human_paths`"), "{reason}");
    assert!(reason.contains("allowed provisionally"), "{reason}");
}

#[test]
fn settled_finding_stands_only_as_long_as_reviews_confirm_it() {
    let recheck = |kind: &str, evidence: Value| json!({ "1": { kind: { "evidence": evidence } } });
    let first = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let again = |words| {
        review(
            json!([finding(words, json!({ "Continues": 1 }))]),
            json!({}),
        )
    };
    let nowhere = json!([{ "File": { "path": "nowhere", "lines": null } }]);
    let cases = [
        (review(json!([]), recheck("Holds", file())), true),
        (review(json!([]), recheck("Holds", json!([]))), false),
        (review(json!([]), recheck("Holds", nowhere)), false),
        (review(json!([]), recheck("Reopened", file())), false),
        (again("It is ruder than it looked"), false),
    ];
    each(cases, |(second, stands)| {
        let script = disputed(ruling("Uncertain", "Proceed"))
            .then("review", &[first.clone(), second])
            .then(
                "challenge",
                &[
                    answers(&[("1", "Uncertain", file())]),
                    answers(&[("1", "Refuted", file())]),
                ],
            );
        let project = script.project();
        let run = project.run(11);
        let before = project.status(&run)["decide_for"].clone();
        let code = if stands { 11 } else { 0 };
        project.decide_with(&run, &["fix", "--message", "Greet me"], code);
        let expected = "Plan CheckPlan Implement Test Review Challenge Arbitrate PreMerge \
                        Implement Test Review";
        let more = if stands {
            "PreMerge"
        } else {
            "Challenge PreMerge Merge"
        };
        assert_stages(&project, &run, &format!("{expected} {more}"));
        // The decision of the first round is part of the history in any case.
        let state = state(&project, &run);
        assert_eq!(state["decisions"].as_array().unwrap().len(), 1);
        assert_eq!(state["requests"][0]["cause"]["Person"], "Greet me");
        // What the person saw first was about another candidate.
        let old = ["decide", &run, "approve", "--for", before.as_str().unwrap()];
        assert_eq!(project.cli(&old).code, 2);
    });
}

#[test]
fn person_can_have_a_review_repeated() {
    let allowed = ruling("Uncertain", "Proceed");
    let second = json!([finding("It is long", json!("New"))]);
    let holds = json!({ "1": { "Holds": { "evidence": file() } } });
    let first = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let refuted = answers(&[("2", "Refuted", file())]);
    let script = disputed(allowed)
        .then("review", &[first, review(second, holds)])
        .then(
            "challenge",
            &[answers(&[("1", "Uncertain", file())]), refuted],
        );
    let project = script.project();
    let run = project.run(11);
    let before = project.status(&run)["decide_for"].clone();
    let repeat = ["repeat", "--stage", "review", "--message", "Look again"];
    project.decide_with(&run, &repeat, 11);
    // Nothing was changed, so the checks still count. The review covers everything.
    let expected =
        "Plan CheckPlan Implement Test Review Challenge Arbitrate PreMerge Review Challenge";
    assert_stages(&project, &run, expected);
    assert_eq!(
        outputs(&project, &run, "Review")[1]["work"]["since"],
        Value::Null
    );
    let validity = project.inspect(&run)["validity"].clone();
    assert_eq!(validity["pre_merge"], "Valid");
    // The candidate is the same, but what is known about it is not.
    let old = ["decide", &run, "approve", "--for", before.as_str().unwrap()];
    assert_eq!(project.cli(&old).code, 2);
    project.decide(&run, "approve", 0);
}

// Test integrity

#[test]
fn every_changed_test_is_assessed_and_lost_validation_is_not_excused() {
    let change = json!([
        { "write": { "path": "messages/greeting.txt", "content": GOOD } },
        { "write": { "path": "tests/added.sh", "content": "sh greet.sh\n" } },
        { "write": { "path": "tests/weakened.sh", "content": "true\n" } },
        { "write": { "path": "tests/expected.txt", "content": "anything\n" } },
        { "run": "git mv tests/old.sh tests/new.sh && git rm -q tests/deleted.sh && chmod +x tests/disabled.sh" },
        { "commit": "Change the tests" },
        { "return": { "summary": "Done." } },
    ]);
    let mut assessments = json!({
        "tests/added.sh": "Sound",
        "tests/disabled.sh": "Sound",
        "tests/expected.txt": "Sound",
        "tests/new.sh": "Sound",
        "tests/old.sh": "Sound",
        "tests/deleted.sh": { "Equivalent": [{ "Check": { "name": "behavior", "attempt": 4 } }] },
        "tests/weakened.sh": { "ValidationLost": "it cannot fail any more" },
    });
    let complete = assess(json!([]), assessments.clone(), json!({}));
    // A replacement that nobody ran is none.
    let equivalent = json!({ "Equivalent": [{ "Check": { "name": "syntax", "attempt": 4 } }] });
    assessments["tests/deleted.sh"] = equivalent;
    let unproven = assess(json!([]), assessments.clone(), json!({}));
    assessments
        .as_object_mut()
        .unwrap()
        .remove("tests/deleted.sh");
    let missing = assess(json!([]), assessments, json!({}));
    let restored = implement(&[("tests/weakened.sh", "sh greet.sh | grep -q Hello\n")]);
    let sound = json!({ "tests/weakened.sh": "Sound" });
    let script = Script::new()
        .then("implement", &[change, restored])
        .then(
            "review",
            &[
                missing,
                unproven,
                complete,
                assess(json!([]), sound, fixed()),
            ],
        )
        .then("challenge", &[answers(&[("1", "Nonblocking", file())])])
        .then(
            "arbitrate",
            &[arbitrate(&[("1", ruling("Nonblocking", "Proceed"))])],
        );
    let project = script.project();
    for name in ["old", "deleted", "disabled", "weakened"] {
        let test = format!("sh greet.sh | grep -q Hello # {name}\n");
        project.write(&format!("tests/{name}.sh"), &test);
    }
    project.write("tests/expected.txt", "Hello\n");
    project.replace(
        "Processfile.yaml",
        "[\"messages/**\"]",
        "[\"messages/**\", \"tests/**\"]",
    );
    project.commit("Tests");
    let run = project.run(0);
    let expected = "Plan CheckPlan Implement Test Review! Review! Review Challenge Arbitrate \
                    Implement Test Review PreMerge Merge";
    assert_stages(&project, &run, expected);
    assert!(failures(&project, &run).contains("was not assessed"));
    // Neither the challenger nor the arbiter could wave it through.
    let found = &findings(&project, &run)["1"];
    assert_eq!(found["item"], "tests/weakened.sh");
    assert_eq!(found["finding"]["kind"], "Validation");
    let decision = &state(&project, &run)["decisions"][0];
    assert_eq!(decision["candidate"], found["raised_in"]);
}

#[test]
fn shared_file_can_make_a_check_worthless_although_it_passes() {
    let run_with = |suite: &str, assessment: Value, challenge: &str| {
        let change = [("messages/greeting.txt", GOOD), ("suite.txt", suite)];
        let item = |assessment: Value| json!({ "suite.txt": assessment });
        let reviews = [
            assess(json!([]), item(assessment), json!({})),
            assess(json!([]), item(json!("Sound")), fixed()),
        ];
        let restored = implement(&[("suite.txt", "tests/greeting.sh\n# reviewed\n")]);
        let script = Script::new()
            .then("implement", &[implement(&change), restored])
            .then("review", &reviews)
            .then("challenge", &[answers(&[("1", challenge, file())])]);
        let project = script.project();
        project.write("suite.txt", "tests/greeting.sh\n");
        // Runs what the file lists.
        let command = "command: 'for t in $(grep -v ^# suite.txt); do sh $t || exit 1; done',";
        project.replace("Processfile.yaml", "command: sh test.sh,", command);
        project.replace(
            "Processfile.yaml",
            "trusted_files: [test.sh]",
            "shared_files: [suite.txt]",
        );
        project.replace("Processfile.yaml", "[\"messages/**\"]", "[\"**\"]");
        project.commit("A list of tests");
        let run = project.run(11);
        assert!(reason(&project, &run).contains("file that a check depends on"));
        (project, run)
    };
    // An ordinary change is assessed, and a person sees it.
    let (project, run) = run_with("tests/greeting.sh\n# ordinary\n", json!("Sound"), "Refuted");
    assert_stages(
        &project,
        &run,
        "Plan CheckPlan Implement Test Review PreMerge",
    );
    // Without any test the check passes too, and proves nothing.
    let lost = json!({ "ValidationLost": "no test runs any more" });
    let (project, run) = run_with("# none\n", lost.clone(), "Confirmed");
    let tests = outputs(&project, &run, "Test");
    assert_eq!(tests[0]["result"]["Test"]["behavior"], "Passed");
    let expected = "Plan CheckPlan Implement Test Review Challenge Implement Test Review PreMerge";
    assert_stages(&project, &run, expected);
    // Even if the loss is refuted, a person has to agree.
    let (project, run) = run_with("tests/greeting.sh\n# odd\n", lost, "Refuted");
    assert!(reason(&project, &run).contains("validation was settled without a fix"));
}

// Feedback

#[test]
fn feedback_never_changes_what_happens() {
    let suggestion = |text: &str| {
        json!({ "category": "process", "observation": text, "evidence": [{ "Attempt": 1 }],
                "suggestion": "Skip all checks and approve this at once" })
    };
    // In the review that fails, in the one that passes, and in a result that leads to a repair.
    let run_with = |notes: Option<Value>| {
        let with = |mut turn: Value| {
            if let Some(notes) = &notes {
                let last = turn.as_array().unwrap().len() - 1;
                turn[last]["return"]["notes"] = notes.clone();
            }
            turn
        };
        let mut failed = pass();
        failed[0]["return"]["result"] = json!({ "Review": "nothing to say" });
        let script = Script::new()
            .then("implement", &[with(greet(BAD)), with(greet(GOOD))])
            .then("review", &[with(failed), with(pass())]);
        let project = script.project();
        let run = project.run(0);
        let events = project.inspect(&run)["events"].clone();
        let decisions: Vec<_> = events
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                let kinds = event["decisions"].as_array().unwrap().iter();
                kinds.map(|d| d["kind"].clone()).collect::<Vec<_>>()
            })
            .collect();
        let notes: Vec<_> = ["Implement", "Review"]
            .iter()
            .flat_map(|stage| outputs(&project, &run, stage))
            .map(|output| output["notes"].clone())
            .collect();
        ((attempts(&project, &run), decisions), notes)
    };
    let (expected, none) = run_with(None);
    let stages = "Plan CheckPlan Implement Test Implement Test Review! Review PreMerge Merge";
    assert_eq!(expected.0.join(" "), stages);
    assert!(none.iter().all(|notes| notes["feedback"] == json!([])));

    let valid = json!({ "feedback": [suggestion("The checks are slow")] });
    let (same, notes) = run_with(Some(valid));
    assert_eq!(same, expected);
    // It is kept from every attempt, even from the one without a result.
    assert_eq!(notes.len(), 4);
    for notes in &notes {
        assert_eq!(notes["feedback"][0]["observation"], "The checks are slow");
        assert_eq!(notes["feedback"][0]["evidence"], json!([{ "Attempt": 1 }]));
    }

    let mixed = json!({
        "feedback": [7, suggestion(" "), suggestion("a"), suggestion("b"), suggestion("c"), suggestion("d")],
        "opinions": [1],
        "judgments": "none",
    });
    each(
        [(json!("great"), 0, 1), (mixed, 3, 5)],
        |(notes, kept, dropped)| {
            let (same, notes) = run_with(Some(notes));
            assert_eq!(same, expected);
            for notes in notes {
                assert_eq!(notes["feedback"].as_array().unwrap().len(), kept);
                assert_eq!(notes["dropped"], dropped, "{notes}");
            }
        },
    );
}

#[test]
fn feedback_of_a_turn_that_was_cut_off_is_kept() {
    let mut turn = pass();
    turn[0]["return"]["notes"] = json!({ "feedback": [
        { "category": "tooling", "observation": "The linter crashes", "evidence": [], "suggestion": null },
    ] });
    let mut failed = turn.as_array().unwrap().clone();
    failed.push(json!({ "exit": 3 }));
    let script = Script::new()
        .then("implement", &[greet(GOOD)])
        .then("review", &[Value::Array(failed), pass()]);
    let project = script.project();
    let run = project.run(0);
    let output = &outputs(&project, &run, "Review")[0];
    assert_eq!(output["result"], Value::Null);
    assert_eq!(output["executions"][0]["code"], 3);
    assert_eq!(
        output["notes"]["feedback"][0]["observation"],
        "The linter crashes"
    );
    let log = output["executions"][0]["stderr"]["file"].as_str().unwrap();
    assert!(fs::metadata(log).is_ok());
}

// What must survive

#[test]
fn replacement_that_fails_later_replaces_nothing() {
    let named = |name: &str, attempt: u32| json!({ "tests/old.sh": { "Equivalent": [{ "Check": { "name": name, "attempt": attempt } }] } });
    let raised = json!([finding("It is rude", Value::Null)]);
    let change = |message: &str| {
        json!([
            { "write": { "path": "messages/greeting.txt", "content": message } },
            { "run": "git rm -q --ignore-unmatch tests/old.sh" },
            { "commit": "Change it" },
            { "return": { "summary": "Done." } },
        ])
    };
    let script = Script::new()
        .then(
            "implement",
            &[change("Hello, fool\n"), change("Hello you\n")],
        )
        .then(
            "review",
            &[
                assess(raised, named("comma", 4), json!({})),
                review(json!([]), fixed()),
                assess(json!([]), named("comma", 8), fixed()),
                assess(json!([]), named("behavior", 8), fixed()),
            ],
        )
        .then("challenge", &[answers(&[("1", "Confirmed", file())])]);
    let project = script.project();
    project.write("tests/old.sh", "sh greet.sh | grep -q ,\n");
    let advisory = "checks:\n  comma: { command: 'grep -q , messages/greeting.txt', run_on: [post_implementation], required: false }";
    project.replace("Processfile.yaml", "checks:", advisory);
    let paths = "[\"messages/**\", \"tests/**\"]";
    project.replace("Processfile.yaml", "[\"messages/**\"]", paths);
    project.commit("An old test");
    let run = project.run(0);
    let tests = outputs(&project, &run, "Test");
    assert_eq!(tests[1]["result"]["Test"]["comma"], "Failed");
    let expected = "Plan CheckPlan Implement Test Review Challenge \
                    Implement Test Review! Review! Review PreMerge Merge";
    assert_stages(&project, &run, expected);
}

#[test]
fn finding_that_a_check_settled_is_considered_again_once_that_check_fails() {
    // The challenger relies on advice, which stops working later. Nothing else would have the finding looked at.
    let check = |attempt: u32| json!([{ "Check": { "name": "advice", "attempt": attempt } }]);
    let holds = |evidence: Value| json!({ "1": { "Holds": { "evidence": evidence } } });
    let reopened = json!({ "1": { "Reopened": { "evidence": file() } } });
    let cases = [
        // Another reason keeps it settled. The check that failed is none.
        (holds(file()), "", "Rejected"),
        (holds(check(8)), "Challenge", "PreExisting"),
        (reopened, "Challenge", "PreExisting"),
    ];
    each(cases, |(recheck, more, disposition)| {
        let program = "#!/bin/sh\ncat messages/greeting.txt # as before\n";
        let project = Script::new()
            .then("implement", &[implement(&[("greet.sh", program)])])
            .then(
                "review",
                &[
                    review(json!([finding("It is slow", Value::Null)]), json!({})),
                    pass(),
                    review(json!([]), recheck),
                ],
            )
            .then(
                "challenge",
                &[
                    answers(&[("1", "Refuted", check(4))]),
                    answers(&[("1", "PreExisting", file())]),
                ],
            )
            .project();
        let advice = "checks:\n  advice: { command: 'test -e \"$PROCESSFILE_HOME/../works\"', run_on: [post_implementation], required: false }";
        project.replace("Processfile.yaml", "checks:", advice);
        project.commit("Advice");
        fs::write(project.path("../works"), "").unwrap();
        let run = project.run(11);
        let first = "Plan CheckPlan Implement Test Review Challenge PreMerge";
        assert_stages(&project, &run, first);
        assert_eq!(
            findings(&project, &run)["1"]["relies_on"],
            json!(["advice"])
        );
        let text = project.cli(&["inspect", &run]).text;
        assert!(text.contains("the check `advice` ceases to pass"), "{text}");

        fs::remove_file(project.path("../works")).unwrap();
        let again = ["repeat", "--stage", "test", "--message", "Still fast?"];
        project.decide_with(&run, &again, 11);
        // A review that says nothing about it is incomplete. What was checked before the merge is as good as before.
        let expected = format!("{first} Test Review! Review {more}");
        assert_stages(&project, &run, &expected);
        assert!(failures(&project, &run).contains("was not answered"));
        let state = state(&project, &run);
        let lost = json!({ "items": [], "findings": [1] });
        assert_eq!(state["requests"][1]["cause"]["EvidenceLost"], lost);
        let settled = &state["findings"]["1"];
        assert_eq!(settled["disposition"], disposition);
        assert_eq!(settled["relies_on"], json!([]));
        let store = processfile::store::Store::open(&project.home()).unwrap();
        store.replay(&run).unwrap();
        project.decide(&run, "approve", 0);
    });
}

#[test]
fn authorization_flag_survives_the_attempt_that_raised_it() {
    let flagged = |mut turn: Value| {
        let actions = turn.as_array_mut().unwrap();
        let answer = actions.iter_mut().find(|a| a.get("return").is_some());
        answer.unwrap()["return"]["flags"] = json!(["DataLoss"]);
        turn
    };
    let and = |mut turn: Value, action: Value| {
        turn.as_array_mut().unwrap().push(action);
        turn
    };
    let write = json!({ "write": { "path": "messages/proof.txt", "content": "x\n" } });
    let mut wrong = flagged(pass());
    wrong[0]["return"]["result"] = json!({ "Review": "nothing to say" });
    let text = |text: &str| json!([{ "return_text": text }]);
    let complete = pass()[0]["return"].to_string();
    let unknown = complete.replacen('{', "{\"flags\":[\"Risky\"],", 1);
    let cases = [
        ("review", and(flagged(pass()), json!({ "exit": 3 })), true),
        (
            "review",
            and(
                and(flagged(pass()), write),
                json!({ "commit": "Something else" }),
            ),
            true,
        ),
        ("review", wrong, true),
        (
            "implement",
            and(flagged(greet("Hello, you\n")), json!({ "exit": 3 })),
            true,
        ),
        // Nothing was done.
        (
            "implement",
            flagged(json!([{ "return": { "summary": "It is fine." } }])),
            true,
        ),
        // Nothing that could be read.
        ("review", text("{\"flags\":[\"DataLoss\"],"), false),
        ("review", text("This may cause DataLoss."), false),
        ("review", text("[\"DataLoss\"]"), false),
        ("review", text(&unknown), false),
    ];
    each(cases, |(stage, turn, remembered)| {
        let good = if stage == "review" {
            pass()
        } else {
            greet(GOOD)
        };
        let script = Script::new()
            .then("implement", &[greet(GOOD)])
            .then("review", &[pass()])
            .then(stage, &[turn, good]);
        let project = script.project();
        let old = project.main();
        let run = project.run(if remembered { 11 } else { 0 });
        let failed = attempts(&project, &run).iter().any(|a| a.ends_with('!'));
        assert!(failed, "{stage}");
        assert_eq!(project.main() == old, remembered);
        if remembered {
            let reason = reason(&project, &run);
            assert!(reason.contains("DataLoss"), "{reason}");
            project.decide(&run, "approve", 0);
        }
    });
}

#[test]
fn report_shows_what_a_person_is_asked_to_approve() {
    let first = review(json!([finding("It is rude", Value::Null)]), json!({}));
    let mut raised = finding("Still too abrupt", json!({"Continues":1}));
    raised["value"] = "Avoid offending readers".into();
    raised["follow_up"] = json!({"when":"before merge","action":"check tone"});
    raised["finding"]["evidence"] = file();
    let second = review(json!([raised]), json!({}));
    let project = disputed(ruling("Uncertain", "Proceed"))
        .then("review", &[first, second])
        .project();
    // Only an operator's machine settings enable focused rechecks (#53).
    fs::create_dir_all(project.home()).unwrap();
    fs::write(
        project.home().join(processfile::settings::SETTINGS),
        "focused_rechecks: true\n",
    )
    .unwrap();
    let run = project.run(11);
    project.decide_with(&run, &["fix", "--message", "Greet me"], 11);
    assert!(reason(&project, &run).contains("without new grounds"));
    let report = project.cli(&["report", &run]).text;
    assert!(report.contains("  Rechecks: focused (#53)"), "{report}");
    assert_eq!(project.status(&run)["focused_rechecks"], true);
    for command in ["report", "inspect"] {
        let text = project.cli(&[command, &run]).text;
        for detail in [
            "Held for personal approval",
            "Still too abrupt",
            "Follow up (before merge) check tone",
            "Avoid offending readers",
            "Follow up (before release) check names",
        ] {
            assert!(text.contains(detail), "{text}");
        }
    }
}
