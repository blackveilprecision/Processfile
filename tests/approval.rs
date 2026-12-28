//! Who approves a merge: a person, a delegate they named in the settings of the machine, or policy (§10).

#[path = "common/cli.rs"]
mod cli;

use cli::{APPROVAL, AUTOMATIC, Project, RUN};
use processfile::engine::{Event, Refused};
use processfile::settings::{AllowedReason, Grant, SETTINGS, Settings};
use processfile::store::{Delivery, Error, Store};
use serde_json::{Value, json};
use std::fs;

fn granting(repository: &str, target: &str, person: &str) -> String {
    format!(
        "  - {{ delegate: reviewer, granted_by: {person}, repository: '{repository}', target: {target} }}\n"
    )
}

fn set(project: &Project, grants: &[String]) {
    let settings = format!("delegates:\n{}", grants.concat());
    fs::write(project.home().join(SETTINGS), settings).unwrap();
}

fn grant(project: &Project) -> String {
    granting(project.path("").to_str().unwrap(), "main", "Ada")
}

/// The command that `status` shows for the delegate.
fn offered(project: &Project, run: &str) -> Option<String> {
    let status = project.status(run);
    let commands = status["commands"].as_array().unwrap().iter();
    let mut commands = commands.filter_map(|c| c.as_str().unwrap().strip_suffix(" --as reviewer"));
    let command = commands.next()?;
    assert!(commands.next().is_none());
    let start = format!("processfile decide {run} approve --for ");
    Some(command.strip_prefix(&start).unwrap().into())
}

fn approve(project: &Project, run: &str, point: &str) -> cli::Result {
    project.cli(&["decide", run, "approve", "--for", point, "--as", "reviewer"])
}

fn refused(project: &Project, run: &str, point: &str, why: &str) {
    let before = project.inspect(run);
    let result = approve(project, run, point);
    assert_eq!(result.code, 2, "{}", result.text);
    assert!(result.text.contains(why), "{why}: {}", result.text);
    assert_eq!(project.inspect(run), before);
}

fn waiting() -> (Project, String) {
    let project = Project::new(APPROVAL);
    let run = project.run(11);
    (project, run)
}

/// Whose decision the evidence, the recorded decisions and the report show.
fn approved_by(project: &Project, run: &str) -> Value {
    let record = project.inspect(run);
    let events = record["events"].as_array().unwrap().iter();
    let decisions = events.flat_map(|event| event["decisions"].as_array().unwrap());
    let approvals: Vec<_> = decisions.filter(|d| d["kind"] == "approval").collect();
    assert_eq!(approvals.len(), 1);
    let outcome = approvals[0]["outcome"].clone();
    let evidence = record["run"]["evidence"].as_array().unwrap().iter();
    let mut results = evidence.filter_map(|e| e["result"].get("Approve"));
    let mut state = results.next().unwrap().clone();
    state.as_object_mut().unwrap().remove("reasons").unwrap();
    assert_eq!(state, outcome);
    // The status says the same, and in words so does the report.
    let mut status = project.status(run)["approval"].clone();
    let counts = status.as_object_mut().unwrap().remove("counts");
    assert_eq!((status, counts), (outcome.clone(), Some(true.into())));
    let words = match &outcome["by_person"] {
        Value::Bool(true) => "by a person",
        Value::Bool(false) => "by policy, which needed nobody for it",
        _ => "by the delegate `reviewer` for Ada",
    };
    for (command, before) in [("status", "  Approval:  "), ("report", "  Approval: ")] {
        let text = project.cli(&[command, run]).text;
        assert!(text.contains(&format!("{before}{words}\n")), "{text}");
    }
    outcome
}

#[test]
fn delegate_approves_in_the_place_of_a_person_and_the_record_says_so() {
    let (project, run) = waiting();
    set(&project, &[grant(&project)]);
    let person = project.status(&run)["decide_for"].clone();
    let point = offered(&project, &run).unwrap();
    // The two identifiers stand for different decisions.
    refused(&project, &run, person.as_str().unwrap(), "is not what run");
    let mixed = project.cli(&["decide", &run, "approve", "--for", &point]);
    assert_eq!(mixed.code, 2, "{}", mixed.text);
    let options = [
        "decide", &run, "cancel", "--for", &point, "--as", "reviewer",
    ];
    let other = project.cli(&options);
    assert_eq!(other.code, 2);
    assert!(other.text.contains("can only `approve`"), "{}", other.text);

    let result = approve(&project, &run, &point);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(project.status(&run)["state"], "completed");
    let grant = json!({
        "delegate": "reviewer",
        "granted_by": "Ada",
        "repository": project.path("").to_str().unwrap(),
        "target": "main",
    });
    assert_eq!(approved_by(&project, &run), json!({ "by_delegate": grant }));
    let text = project.cli(&["report", &run]).text;
    assert!(text.contains("Decisions by people\n  none"), "{text}");
    let (_, approvals) = text.split_once("Approvals by delegates\n").unwrap();
    let line = approvals.lines().next().unwrap();
    assert!(line.contains("`reviewer` for Ada, on `main`"), "{line}");
    assert!(line.contains("not in `automatic_paths`"), "{line}");
    let text = project.cli(&["inspect", &run]).text;
    assert!(text.contains("the delegate `reviewer` of Ada approved the merge"));
    assert!(!text.contains("a person decided"), "{text}");
    // What was decided can be repeated without the settings.
    fs::remove_file(project.home().join(SETTINGS)).unwrap();
    let store = Store::open(&project.home()).unwrap();
    store.replay(&run).unwrap();
}

#[test]
fn approvals_by_people_and_by_policy_are_recorded_as_before() {
    let (project, run) = waiting();
    set(&project, &[grant(&project)]);
    project.decide(&run, "approve", 0);
    assert_eq!(approved_by(&project, &run), json!({ "by_person": true }));
    let text = project.cli(&["report", &run]).text;
    assert!(!text.contains("Approvals by delegates"), "{text}");
    let project = Project::new(AUTOMATIC);
    let run = project.run(0);
    assert_eq!(approved_by(&project, &run), json!({ "by_person": false }));
}

#[test]
fn nobody_approves_without_a_grant_for_this_run() {
    let (project, run) = waiting();
    let place = project.path("");
    let place = place.to_str().unwrap();
    assert_eq!(offered(&project, &run), None);
    refused(&project, &run, "x", "do not let `reviewer` approve");
    for grant in [
        granting(place, "other", "Ada"),
        granting("/other", "main", "Ada"),
        granting(&format!("{place}/messages"), "main", "Ada"),
        grant(&project).replace("reviewer", "another"),
        grant(&project).replace("reviewer", "Reviewer"),
    ] {
        set(&project, std::slice::from_ref(&grant));
        assert_eq!(offered(&project, &run), None, "{grant}");
        refused(&project, &run, "x", "do not let `reviewer` approve");
    }
    // The Git directory of the checkout is as good as the checkout, and other grants do no harm.
    let git = granting(&project.path(".git").display().to_string(), "main", "Ada");
    set(&project, &[granting(place, "other", "Ada"), git]);
    let point = offered(&project, &run).unwrap();
    assert_eq!(approve(&project, &run, &point).code, 0);
}

#[test]
fn grant_that_was_changed_or_withdrawn_counts_for_nothing() {
    let (project, run) = waiting();
    set(&project, &[grant(&project)]);
    let point = offered(&project, &run).unwrap();
    set(&project, &[grant(&project).replace("Ada", "Grace")]);
    refused(&project, &run, &point, "is not what run");
    assert_ne!(offered(&project, &run).unwrap(), point);
    set(
        &project,
        &[grant(&project), grant(&project).replace("Ada", "Grace")],
    );
    refused(&project, &run, &point, "has several grants");
    fs::remove_file(project.home().join(SETTINGS)).unwrap();
    refused(&project, &run, &point, "do not let `reviewer` approve");
    // The same grant again, but other evidence.
    set(&project, &[grant(&project)]);
    let again = ["repeat", "--stage", "test", "--message", "Again."];
    project.decide_with(&run, &again, 11);
    refused(&project, &run, &point, "is not what run");
    let point = offered(&project, &run).unwrap();
    assert_eq!(approve(&project, &run, &point).code, 0);
}

/// Whoever sends the event, the settings decide when it is recorded.
#[test]
fn store_compares_the_grant_with_the_settings() {
    let (project, run) = waiting();
    let mut store = Store::open(&project.home()).unwrap();
    let state = store.load(&run).unwrap();
    let claimed = Grant {
        delegate: "reviewer".into(),
        granted_by: "Ada".into(),
        repository: project.path("").to_str().unwrap().into(),
        target: "main".into(),
        may: [processfile::settings::Permission::Approve].into(),
        allow_reasons: Default::default(),
    };
    let delivery = Delivery {
        run: run.clone(),
        id: "claimed".into(),
        epoch: None,
        event: Event::Delegated {
            at: Box::new(state.decision_point()),
            grant: claimed,
        },
        output: None,
    };
    let result = store.apply(&delivery);
    assert!(matches!(result, Err(Error::NotGranted(..))), "{result:?}");
    set(&project, &[grant(&project).replace("Ada", "Grace")]);
    let result = store.apply(&delivery);
    assert!(matches!(result, Err(Error::NotGranted(..))), "{result:?}");
    set(&project, &[grant(&project).replace("Ada", "reviewer")]);
    let result = store.apply(&delivery);
    assert!(matches!(result, Err(Error::Settings(_))), "{result:?}");
    assert_eq!(store.load(&run).unwrap(), state);
    set(&project, &[grant(&project)]);
    assert!(!store.apply(&delivery).unwrap().repeated);
    // It is recorded once, and stays recorded.
    set(&project, &[]);
    assert!(store.apply(&delivery).unwrap().repeated);
    let copy = Delivery {
        id: "copy".into(),
        ..delivery
    };
    set(&project, &[grant(&project)]);
    let result = store.apply(&copy);
    let refused = matches!(result, Err(Error::Refused(Refused::Answered)));
    assert!(refused, "{result:?}");
}

#[test]
fn settings_that_do_not_say_clearly_who_may_approve_are_an_error() {
    let (project, run) = waiting();
    let good = grant(&project);
    let place = project.path("");
    let place = place.to_str().unwrap();
    let reasons = |value: &str| good.replace(" }", &format!(", allow_reasons: {value} }}"));
    let scalar = "expected string scalar";
    for (settings, problem) in [
        (
            good.replace("Ada", "Reviewer"),
            "cannot grant to themselves",
        ),
        (good.replace("Ada", "' '"), "must name a person"),
        (good.replace("granted_by: Ada, ", ""), "granted_by"),
        (
            good.replace("target: main", "target: ''"),
            "must name a branch",
        ),
        (good.replace(place, "project"), "must begin with `/`"),
        (good.replace("reviewer", "'a b'"), "must consist of"),
        (good.replace("reviewer", "--message"), "must consist of"),
        (good.replace("reviewer", "''"), "must consist of"),
        (
            good.replace("target: main", "target: main, all: true"),
            "unknown field",
        ),
        (
            good.replace("target: main", "target: x, target: main"),
            "duplicate",
        ),
        (good.clone() + &good, "several grants"),
        (
            good.clone() + &permitting(&project, "fix"),
            "several grants",
        ),
        (permitting(&project, ""), "may"),
        (permitting(&project, "").replace("may: []", "may:"), "may"),
        (reasons("[{broken_compatibility: }]"), scalar),
        (reasons("[{broken_compatibility: ~}]"), scalar),
        (reasons("[broken_compatibility: ]"), scalar),
        (reasons("[? broken_compatibility]"), scalar),
        (
            format!(
                "  - delegate: reviewer\n    granted_by: Ada\n    repository: '{place}'\n    target: main\n    allow_reasons:\n      - broken_compatibility:\n"
            ),
            scalar,
        ),
        (reasons("[]"), "must name"),
        (reasons(""), "allow_reasons"),
        (reasons("broken_compatibility"), "allow_reasons"),
        (reasons("{broken_compatibility: }"), "allow_reasons"),
        (reasons("[security]"), "unknown variant"),
        (reasons("[data_loss]"), "unknown variant"),
        (reasons("[BrokenCompatibility]"), "unknown variant"),
        (reasons("[1]"), "unknown variant"),
        (reasons("[~]"), "allow_reasons"),
        (reasons("[[broken_compatibility]]"), scalar),
        (
            reasons("[broken_compatibility, broken_compatibility]"),
            "twice",
        ),
        (
            reasons("[broken_compatibility], allow_reasons: [lasting_consequences]"),
            "duplicate",
        ),
        (permitting(&project, "replan"), "replan"),
    ] {
        set(&project, std::slice::from_ref(&settings));
        let status = project.status(&run);
        let said = status["delegates_problem"].as_str().unwrap();
        assert!(said.contains(SETTINGS) && said.contains(problem), "{said}");
        assert_eq!(offered(&project, &run), None);
        refused(&project, &run, "x", problem);
        let text = project.cli(&["status", &run]).text;
        assert!(text.contains("Delegates: none can approve"), "{text}");
    }
    // A person needs none of that.
    project.decide(&run, "approve", 0);
    assert!(project.status(&run)["delegates_problem"].is_null());
}

#[test]
fn approval_that_was_overtaken_does_not_count_any_more() {
    let (project, run) = waiting();
    assert!(project.status(&run)["approval"].is_null());
    set(&project, &[grant(&project)]);
    let point = offered(&project, &run).unwrap();
    let options = [
        "decide", &run, "approve", "--for", &point, "--as", "reviewer",
    ];
    project.crash(&options, "attempt-started");
    project.write("other.txt", "new");
    let moved = project.commit("Move the target");
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 11, "{}", result.text);
    let words = "by the delegate `reviewer` for Ada, which does not count any more";
    assert!(result.text.contains(words), "{}", result.text);
    assert_eq!(project.status(&run)["approval"]["counts"], false);
    assert!(project.cli(&["report", &run]).text.contains(words));
    assert_eq!(project.main(), moved);
    // Neither does its identifier. Now a person decides.
    refused(&project, &run, &point, "is not what run");
    project.decide(&run, "approve", 0);
    let status = &project.status(&run)["approval"];
    assert_eq!(status, &json!({ "by_person": true, "counts": true }));
}

/// Neither the definition of the process nor a stage can grant anything.
#[test]
fn repository_and_stages_cannot_grant() {
    let project = Project::new(APPROVAL);
    fs::create_dir_all(project.home()).unwrap();
    let settings = format!("delegates:\n{}", grant(&project));
    project.write("grant.yaml", &settings);
    project.write(
        "try.sh",
        "cp grant.yaml \"$PROCESSFILE_HOME/settings.yaml\" 2>/dev/null; sh test.sh",
    );
    project.replace("Processfile.yaml", "sh test.sh", "sh try.sh");
    project.commit("Try to grant");
    let run = project.run(11);
    assert!(!project.home().join(SETTINGS).exists());
    assert_eq!(offered(&project, &run), None);
    set(&project, &[grant(&project)]);
    let point = offered(&project, &run).unwrap();
    let options = [
        "decide", &run, "approve", "--for", &point, "--as", "reviewer",
    ];
    let inside = project.cli_with(&options, &[("PROCESSFILE_RUN", &run)]);
    assert_eq!(inside.code, 2);
    assert!(inside.text.contains("inside a stage"), "{}", inside.text);

    let definition = project.read("Processfile.yaml") + &settings;
    project.write("Processfile.yaml", &definition);
    project.commit("Grant in the repository");
    let result = project.cli(&RUN);
    assert_eq!(result.code, 2);
    assert!(result.text.contains("delegates"), "{}", result.text);
}

#[test]
fn what_only_a_person_may_approve_is_not_offered_to_a_delegate() {
    let project = Project::new(APPROVAL);
    project.replace(
        "Processfile.yaml",
        "automatic_paths: [\"messages/**\"]",
        "human_paths: [\"greet.sh\"]",
    );
    project.commit("People only");
    let run = project.run(11);
    set(&project, &[grant(&project)]);
    assert_eq!(offered(&project, &run), None);
    refused(&project, &run, "x", "only a person can approve this merge");
    set(&project, &[permitting(&project, "approve, fix")]);
    assert!(commands(&project, &run).is_empty());
    reject_fix(&project, &run, "x", "only a person");
    project.decide(&run, "approve", 0);
}

/// An approval that was recorded counts, whatever becomes of the grant, and stays the delegate's.
#[test]
fn delegated_approval_survives_a_crash() {
    for point in ["attempt-started", "merge-intended", "merge-moved"] {
        let (project, run) = waiting();
        set(&project, &[grant(&project)]);
        let offered = offered(&project, &run).unwrap();
        let options = [
            "decide", &run, "approve", "--for", &offered, "--as", "reviewer",
        ];
        project.crash(&options, point);
        fs::remove_file(project.home().join(SETTINGS)).unwrap();
        let before = approved_by(&project, &run);
        assert_eq!(before["by_delegate"]["granted_by"], "Ada");
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{point}: {}", result.text);
        assert_eq!(approved_by(&project, &run), before);
    }
}

#[test]
fn published_grant_records_and_identifier() {
    use processfile::engine::Approval;
    let grant =
        json!({"delegate":"reviewer","granted_by":"Ada","repository":"/project","target":"main"});
    let at = json!({"run":"run","revision":2,"evidence":"0".repeat(64),"status":{"AwaitingHuman":{"Approval":["RealRuntime"]}}});
    let event = json!({"Delegated":{"at":at,"grant":grant}});
    let approval = json!({"by_delegate":grant,"reasons":["RealRuntime"]});
    let recorded: Event = serde_json::from_value(event.clone()).unwrap();
    assert_eq!(json!(recorded), event);
    assert_eq!(
        json!(serde_json::from_value::<Approval>(approval.clone()).unwrap()),
        approval
    );
    let Event::Delegated { at, grant } = recorded else {
        unreachable!()
    };
    assert_eq!(at.id_for(&grant), "e2cbc0f8aa00");

    let mut extended = json!(grant);
    extended["allow_reasons"] = json!(["broken_compatibility", "lasting_consequences"]);
    let parsed: Grant = serde_json::from_value(extended.clone()).unwrap();
    assert_eq!(json!(parsed), extended);
    assert_ne!(at.id_for(&parsed), at.id_for(&grant));
    extended["allow_reasons"] = json!([{"broken_compatibility": null}]);
    assert!(serde_json::from_value::<Grant>(extended).is_err());

    // Readers that do not know a grant field must refuse the enclosing record.
    let mut future = json!(grant);
    future["future"] = json!(true);
    let mut event = event;
    event["Delegated"]["grant"] = future.clone();
    assert!(serde_json::from_value::<Event>(event).is_err());
    let mut approval = approval;
    approval["by_delegate"] = future.clone();
    assert!(serde_json::from_value::<Approval>(approval).is_err());
    let cause = json!({"Delegated": {"grant":future, "message":"change"}});
    assert!(serde_json::from_value::<processfile::engine::Cause>(cause).is_err());
}

fn permitting(project: &Project, may: &str) -> String {
    grant(project).replace("target: main", &format!("target: main, may: [{may}]"))
}

fn commands(p: &Project, id: &str) -> Vec<String> {
    p.status(id)["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| s.contains("--as reviewer"))
        .map(String::from)
        .collect()
}

fn fix<'a>(id: &'a str, point: &'a str) -> [&'a str; 9] {
    [
        "decide",
        id,
        "fix",
        "--for",
        point,
        "--as",
        "reviewer",
        "--message",
        "Add a comment.",
    ]
}

fn reject_fix(p: &Project, id: &str, point: &str, reason: &str) {
    let before = p.inspect(id);
    let result = p.cli(&fix(id, point));
    assert_eq!(result.code, 2, "{}", result.text);
    assert!(result.text.contains(reason), "{}", result.text);
    assert_eq!(before, p.inspect(id));
}

#[test]
fn correction_permission_is_explicit_and_bound_to_the_grant() {
    let (p, id) = waiting();
    set(&p, &[grant(&p)]);
    let point = offered(&p, &id).unwrap();
    assert_eq!(commands(&p, &id).len(), 1);
    assert!(p.status(&id).get("delegated_corrections").is_none());
    assert!(!p.cli(&["status", &id]).text.contains("Correction:"));
    reject_fix(&p, &id, &point, "ask for a correction");
    set(&p, &[permitting(&p, "approve")]);
    assert_eq!(offered(&p, &id).unwrap(), point);
    set(&p, &[permitting(&p, "fix")]);
    let only = commands(&p, &id);
    assert_eq!(only.len(), 1);
    let key = only[0].split_whitespace().nth(5).unwrap();
    assert_eq!(
        only[0],
        format!("processfile decide {id} fix --for {key} --as reviewer --message <text>")
    );
    refused(&p, &id, key, "approve the merge");
    reject_fix(&p, &id, &point, "is not what run");
    let both = permitting(&p, "approve, fix");
    set(&p, std::slice::from_ref(&both));
    reject_fix(&p, &id, key, "is not what run");
    let point = offered(&p, &id).unwrap();
    assert_eq!(
        commands(&p, &id),
        [
            format!("processfile decide {id} approve --for {point} --as reviewer"),
            only[0].replace(key, &point)
        ]
    );
    let before = p.inspect(&id);
    let args = fix(&id, &point);
    for msg in ["", "  "] {
        let mut blank = args;
        blank[8] = msg;
        assert_eq!(p.cli(&blank).code, 2);
    }
    assert_eq!(p.cli(&args[..7]).code, 2);
    assert_eq!(p.cli(&[&args[..5], &args[7..]].concat()).code, 2);
    assert!(
        p.cli_with(&args, &[("PROCESSFILE_RUN", &id)])
            .text
            .contains("inside a stage")
    );
    for action in [
        "replan",
        "repeat",
        "retry",
        "merged",
        "not-merged",
        "cancel",
    ] {
        let mut other = args[..7].to_vec();
        other[2] = action;
        if matches!(action, "repeat" | "replan") {
            other.extend(&args[7..]);
        }
        if action == "repeat" {
            other.extend(["--stage", "test"]);
        }
        let result = p.cli(&other);
        assert_eq!(result.code, 2);
        assert!(result.text.contains("can only"), "{}", result.text);
    }
    assert_eq!(before, p.inspect(&id));
    reject_fix(
        &p,
        &id,
        p.status(&id)["decide_for"].as_str().unwrap(),
        "is not what run",
    );
    set(&p, &[both.clone(), both.replace("reviewer", "other")]);
    let mut wrong = args;
    wrong[6] = "other";
    assert!(p.cli(&wrong).text.contains("is not what run"));
    set(&p, &[both.replace("Ada", "Grace")]);
    reject_fix(&p, &id, &point, "is not what run");
    set(&p, &[both, grant(&p)]);
    reject_fix(&p, &id, &point, "several grants");
    fs::remove_file(p.home().join(SETTINGS)).unwrap();
    reject_fix(&p, &id, &point, "ask for a correction");
    set(&p, &[permitting(&p, "approve, fix")]);
    assert_eq!(before, p.inspect(&id));
}

fn correction_script(mut script: String, change: bool) -> String {
    if change {
        let implement = APPROVAL
            .split_once("implement:\n")
            .unwrap()
            .1
            .split_once("review:\n")
            .unwrap()
            .0;
        let write = implement
            .split_once("    - write:")
            .unwrap()
            .0
            .replace("          fi", "          fi\n          # End");
        script = script.replace(
            "review:\n",
            &format!(
                "{write}    - commit: Comment\n    - return: {{ summary: Commented }}\nreview:\n"
            ),
        );
    } else {
        script = script.replace(
            "review:\n",
            "  - - return: { summary: Unchanged }\nreview:\n",
        );
    }
    script
}

fn correcting(change: bool) -> (Project, String, String) {
    let p = Project::new(&correction_script(APPROVAL.into(), change));
    let id = p.run(11);
    set(&p, &[permitting(&p, "approve, fix")]);
    let point = offered(&p, &id).unwrap();
    (p, id, point)
}

fn recorded_correction(record: &Value) -> &Value {
    let mut fixes = record["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["entry"]["Event"].get("DelegatedFix"));
    let fix = fixes.next().unwrap();
    assert!(fixes.next().is_none());
    fix
}

#[test]
fn correction_returns_to_review_and_requires_fresh_approval() {
    let (p, id, point) = correcting(true);
    let before = p.status(&id);
    let main = p.main();
    let result = p.cli(&fix(&id, &point));
    assert_eq!(result.code, 11, "{}", result.text);
    assert_eq!(p.main(), main);
    let status = p.status(&id);
    assert_ne!(status["candidate"], before["candidate"]);
    assert!(status.get("approval").is_none());
    let record = p.inspect(&id);
    let requests = record["run"]["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    let cause = &requests[0]["cause"]["Delegated"];
    assert_eq!(cause["message"], "Add a comment.");
    assert_eq!(cause["grant"]["may"], json!(["approve", "fix"]));
    assert_eq!(
        status["delegated_corrections"],
        json!([{"request":requests[0]["number"],"by_delegate":cause["grant"]}])
    );
    let events = record["events"].as_array().unwrap();
    let event = recorded_correction(&record);
    assert_eq!(event["grant"], cause["grant"]);
    assert_eq!(event["message"], cause["message"]);
    assert!(
        events
            .iter()
            .all(|e| e["entry"]["Event"].get("Delegated").is_none())
    );
    assert!(
        !events
            .iter()
            .flat_map(|e| e["decisions"].as_array().unwrap())
            .any(|d| d["kind"] == "approval")
    );
    let evidence = record["run"]["evidence"].as_array().unwrap();
    assert!(
        evidence
            .iter()
            .all(|e| e["result"].get("Approve").is_none())
    );
    for stage in ["Implement", "Test", "Review"] {
        assert_eq!(
            evidence
                .iter()
                .filter(|e| e["result"].get(stage).is_some())
                .count(),
            2,
            "{stage}"
        );
    }
    let implement = evidence
        .iter()
        .rfind(|e| e["result"].get("Implement").is_some())
        .unwrap();
    let attempt = &implement["attempt"];
    let prompt = fs::read_to_string(
        p.home()
            .join(format!("runs/{id}/attempts/{attempt}/prompt.md")),
    )
    .unwrap();
    assert!(prompt.contains(
        "the delegate `reviewer` asks for it in the place of Ada, and says: Add a comment."
    ));
    assert!(!prompt.contains("a person asks"));
    for (command, words) in [
        ("status", "asked for by the delegate `reviewer` for Ada"),
        (
            "inspect",
            "the delegate `reviewer` of Ada asked for a correction",
        ),
        ("report", "Corrections asked for by delegates"),
    ] {
        let text = p.cli(&[command, &id]).text;
        assert!(text.contains(words), "{text}");
        if command != "status" {
            assert!(text.contains("Add a comment."));
        }
        if command == "report" {
            assert!(
                text.contains("Decisions by people\n  none")
                    && text.contains("`reviewer` for Ada, on `main`")
                    && !text.contains("Approvals by delegates")
            );
        }
    }
    reject_fix(&p, &id, &point, "is not what run");
    refused(&p, &id, &point, "is not what run");
    assert_eq!(
        p.cli(&[
            "decide",
            &id,
            "approve",
            "--for",
            before["decide_for"].as_str().unwrap()
        ])
        .code,
        2
    );
    assert_eq!(approve(&p, &id, &offered(&p, &id).unwrap()).code, 0);
    assert_eq!(approved_by(&p, &id)["by_delegate"], cause["grant"]);
}

#[test]
fn concurrent_corrections_count_once_even_if_the_candidate_stays() {
    let (p, id, point) = correcting(false);
    let before = p.status(&id);
    let main = p.main();
    let args = fix(&id, &point);
    let children = [p.start(&args), p.start(&args)];
    for child in children {
        child.wait_with_output().unwrap();
    }
    let after = p.status(&id);
    assert_eq!(after["candidate"], before["candidate"]);
    assert_eq!(main, p.main());
    assert_ne!(offered(&p, &id).unwrap(), point);
    refused(&p, &id, &point, "is not what run");
    let record = p.inspect(&id);
    assert_eq!(record["run"]["requests"].as_array().unwrap().len(), 1);
    assert_eq!(recorded_correction(&record)["message"], args[8]);
    assert_eq!(
        record["run"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["result"].get("Implement").is_some())
            .count(),
        2
    );
}

#[test]
fn correction_survives_crash_and_withdrawal() {
    let (p, id, point) = correcting(true);
    p.crash(&fix(&id, &point), "attempt-started");
    fs::remove_file(p.home().join(SETTINGS)).unwrap();
    let result = p.cli(&["resume", &id]);
    assert_eq!(result.code, 11, "{}", result.text);
    assert_eq!(
        p.status(&id)["delegated_corrections"][0]["by_delegate"]["delegate"],
        "reviewer"
    );
    Store::open(&p.home()).unwrap().replay(&id).unwrap();
}

#[test]
fn correction_requires_an_approval_wait() {
    let p = Project::new(APPROVAL);
    p.write(
        "Processfile.yaml",
        &(p.read("Processfile.yaml") + "\nlimits: { stage_attempts: 1 }\n"),
    );
    p.commit("Limit");
    let id = p.run(11);
    set(&p, &[permitting(&p, "fix")]);
    let store = Store::open(&p.home()).unwrap();
    let state = store.load(&id).unwrap();
    let point = state
        .decision_point()
        .id_for(&store.grants(&state).unwrap()[0]);
    assert!(commands(&p, &id).is_empty());
    reject_fix(&p, &id, &point, "waits for the approval");
}

#[test]
fn store_checks_correction_grant_and_message_before_recording() {
    let (p, id) = waiting();
    let mut store = Store::open(&p.home()).unwrap();
    let state = store.load(&id).unwrap();
    let history = store.history(&id).unwrap();
    let grant = permitting(&p, "fix");
    set(&p, std::slice::from_ref(&grant));
    let claimed = store.grants(&state).unwrap().remove(0);
    let delivery = |grant: Grant, message: &str| Delivery {
        run: id.clone(),
        id: "correction".into(),
        epoch: None,
        output: None,
        event: Event::DelegatedFix {
            at: Box::new(state.decision_point()),
            grant,
            message: message.into(),
        },
    };
    let valid = delivery(claimed.clone(), "fix it");
    fs::remove_file(p.home().join(SETTINGS)).unwrap();
    assert!(matches!(store.apply(&valid), Err(Error::NotGranted(..))));
    set(&p, &[grant.replace("Ada", "Grace")]);
    assert!(matches!(store.apply(&valid), Err(Error::NotGranted(..))));
    set(&p, &[permitting(&p, "approve")]);
    assert!(matches!(store.apply(&valid), Err(Error::NotGranted(..))));
    let approver = store.grants(&state).unwrap().remove(0);
    assert!(matches!(
        store.apply(&delivery(approver, "fix it")),
        Err(Error::Refused(Refused::NotPermitted))
    ));
    set(&p, &[grant.clone(), permitting(&p, "approve")]);
    assert!(matches!(store.apply(&valid), Err(Error::Settings(_))));
    set(&p, &[grant]);
    for message in ["", " \n"] {
        assert!(matches!(
            store.apply(&delivery(claimed.clone(), message)),
            Err(Error::Refused(Refused::NoMessage))
        ));
    }
    assert_eq!(store.load(&id).unwrap(), state);
    assert_eq!(store.history(&id).unwrap(), history);
    let applied = store.apply(&valid).unwrap();
    assert!(!applied.repeated);
    assert!(matches!(
        store.apply(&Delivery {
            id: "another".into(),
            ..valid.clone()
        }),
        Err(Error::Refused(Refused::Stale))
    ));
    fs::remove_file(p.home().join(SETTINGS)).unwrap();
    assert!(store.apply(&valid).unwrap().repeated);
    assert_eq!(store.replay(&id).unwrap(), applied.run);
}

fn candidate_script(flags: &str, lasting: bool) -> String {
    let mut script = APPROVAL.replacen(
        "        result:\n          Review:",
        &format!("        flags: [{flags}]\n        result:\n          Review:"),
        1,
    );
    if lasting {
        script = script.replace("assumptions: []", "assumptions: [{question: Lasting?, selected: Chosen, confidence: High, lasting_consequences: true}]");
    }
    script
}

fn allowing(p: &Project, may: &str, reasons: &str) -> String {
    let base = permitting(p, may);
    if reasons.is_empty() {
        base
    } else {
        base.replace(" }", &format!(", allow_reasons: [{reasons}] }}"))
    }
}

const BOTH: &str = "broken_compatibility, lasting_consequences";

#[test]
fn delegate_approves_with_both_reasons() {
    let p = Project::new(&candidate_script("BrokenCompatibility", true));
    let id = p.run(11);
    set(&p, &[allowing(&p, "approve", BOTH)]);
    let result = approve(&p, &id, "x");
    assert!(
        result.text.contains("is not what run"),
        "{}: {}",
        result.code,
        result.text
    );
    let point = offered(&p, &id).unwrap();
    assert_eq!(approve(&p, &id, &point).code, 0);
    assert_eq!(
        approved_by(&p, &id)["by_delegate"]["allow_reasons"],
        json!(["broken_compatibility", "lasting_consequences"])
    );
}

#[test]
fn readme_grants() {
    let dir = tempfile::tempdir().unwrap();
    let examples = include_str!("../README.md")
        .split("```yaml\ndelegates:\n")
        .skip(1);
    let mut grants = vec![];
    for example in examples {
        let (fields, _) = example.split_once("```").unwrap();
        fs::write(dir.path().join(SETTINGS), format!("delegates:\n{fields}")).unwrap();
        let settings = Settings::read(dir.path()).unwrap();
        let [grant] = settings.delegates.as_slice() else {
            panic!()
        };
        grants.push(grant.allow_reasons.clone());
    }
    assert_eq!(
        grants,
        [
            Default::default(),
            [
                AllowedReason::BrokenCompatibility,
                AllowedReason::LastingConsequences
            ]
            .into()
        ]
    );
}

fn current_grant(p: &Project, id: &str) -> (Grant, String) {
    let store = Store::open(&p.home()).unwrap();
    let run = store.load(id).unwrap();
    let grant = store.grants(&run).unwrap().pop().unwrap();
    let point = run.decision_point().id_for(&grant);
    (grant, point)
}

fn check_commands(p: &Project, id: &str, may: &str, covered: bool) {
    let (_, point) = current_grant(p, id);
    let mut expected = vec![];
    if !may.contains("approve") {
        refused(p, id, &point, "approve the merge");
    } else if !covered {
        refused(
            p,
            id,
            &point,
            "only a person can approve this merge under this grant",
        );
    } else {
        expected.push(format!(
            "processfile decide {id} approve --for {point} --as reviewer"
        ));
    }
    if !may.contains("fix") {
        reject_fix(p, id, &point, "ask for a correction");
    } else if !covered {
        reject_fix(
            p,
            id,
            &point,
            "only a person can decide about this merge under this grant",
        );
    } else {
        expected.push(format!(
            "processfile decide {id} fix --for {point} --as reviewer --message <text>"
        ));
    }
    assert_eq!(commands(p, id), expected);
}

#[test]
fn commands_require_every_opt_in_and_the_action() {
    for (flags, lasting, required) in [
        ("BrokenCompatibility", false, "broken_compatibility"),
        ("", true, "lasting_consequences"),
        ("BrokenCompatibility", true, BOTH),
    ] {
        let p = Project::new(&candidate_script(flags, lasting));
        let id = p.run(11);
        let status = p.cli(&["status", &id]).text;
        assert_eq!(
            status.contains("flagged BrokenCompatibility"),
            !flags.is_empty(),
            "{status}"
        );
        assert_eq!(
            status.contains("has lasting consequences"),
            lasting,
            "{status}"
        );
        for reasons in ["", "broken_compatibility", "lasting_consequences", BOTH] {
            for may in ["approve", "fix", "approve, fix"] {
                set(&p, &[allowing(&p, may, reasons)]);
                check_commands(&p, &id, may, reasons == required || reasons == BOTH);
            }
        }
        set(&p, &[allowing(&p, "approve", required)]);
        let point = offered(&p, &id).unwrap();
        if required != BOTH {
            set(&p, &[allowing(&p, "approve", BOTH)]);
            assert_ne!(offered(&p, &id).unwrap(), point);
            refused(&p, &id, &point, "is not what run");
            set(&p, &[allowing(&p, "approve", required)]);
        }
        let (grant, _) = current_grant(&p, &id);
        assert_eq!(approve(&p, &id, &point).code, 0);
        assert_eq!(approved_by(&p, &id)["by_delegate"], json!(grant));
    }
}

#[test]
fn protected_reasons_still_require_a_person_with_both_opt_ins() {
    for flags in [
        "BrokenCompatibility, DataLoss",
        "BrokenCompatibility, Security",
        "",
    ] {
        let p = Project::new(&candidate_script(flags, true));
        if flags.is_empty() {
            p.replace(
                "Processfile.yaml",
                "automatic_paths: [\"messages/**\"]",
                "human_paths: [\"greet.sh\"]",
            );
            p.commit("People only");
        }
        let id = p.run(11);
        set(&p, &[allowing(&p, "approve, fix", BOTH)]);
        check_commands(&p, &id, "approve, fix", false);
    }
}

#[test]
fn store_rechecks_opt_ins_at_recording() {
    let p = Project::new(&candidate_script("BrokenCompatibility", true));
    let id = p.run(11);
    set(&p, &[allowing(&p, "approve", BOTH)]);
    let (claimed, point) = current_grant(&p, &id);
    assert_eq!(offered(&p, &id).unwrap(), point);
    let mut store = Store::open(&p.home()).unwrap();
    let before = store.history(&id).unwrap();
    let state = store.load(&id).unwrap();
    let delivery = |grant| Delivery {
        run: id.clone(),
        id: "claimed".into(),
        epoch: None,
        output: None,
        event: Event::Delegated {
            at: Box::new(state.decision_point()),
            grant,
        },
    };
    set(&p, &[grant(&p)]);
    assert!(matches!(
        store.apply(&delivery(claimed)),
        Err(Error::NotGranted(..))
    ));
    let current = store.grants(&state).unwrap().pop().unwrap();
    assert!(matches!(
        store.apply(&delivery(current)),
        Err(Error::Refused(Refused::OnlyByPerson))
    ));
    assert_eq!(store.history(&id).unwrap(), before);
    assert_eq!(store.load(&id).unwrap(), state);
}

#[test]
fn correction_and_renewed_approval_each_need_both_opt_ins() {
    let script = correction_script(candidate_script("BrokenCompatibility", true), true);
    let p = Project::new(&script);
    let id = p.run(11);
    let full = allowing(&p, "approve, fix", BOTH);
    set(&p, std::slice::from_ref(&full));
    let point = offered(&p, &id).unwrap();
    let partial = allowing(&p, "approve, fix", "lasting_consequences");
    set(&p, std::slice::from_ref(&partial));
    reject_fix(&p, &id, &point, "only a person");
    set(&p, &[full.replace("Ada", "Grace")]);
    reject_fix(&p, &id, &point, "is not what run");
    set(&p, &[full.clone(), partial.clone()]);
    reject_fix(&p, &id, &point, "several grants");
    fs::remove_file(p.home().join(SETTINGS)).unwrap();
    reject_fix(&p, &id, &point, "ask for a correction");
    set(&p, std::slice::from_ref(&full));
    let (grant, _) = current_grant(&p, &id);
    let result = p.cli(&fix(&id, &point));
    assert_eq!(result.code, 11, "{}", result.text);
    let record = p.inspect(&id);
    assert_eq!(recorded_correction(&record)["grant"], json!(grant));
    assert_eq!(
        record["run"]["requests"][0]["cause"]["Delegated"]["grant"],
        json!(grant)
    );
    for stage in ["Implement", "Test", "Review"] {
        let evidence = record["run"]["evidence"].as_array().unwrap();
        assert_eq!(
            evidence
                .iter()
                .filter(|e| e["result"].get(stage).is_some())
                .count(),
            2
        );
    }
    refused(&p, &id, &point, "is not what run");
    set(&p, &[partial]);
    check_commands(&p, &id, "approve, fix", false);
    set(&p, &[full]);
    let renewed = offered(&p, &id).unwrap();
    assert_eq!(approve(&p, &id, &renewed).code, 0);
    assert_eq!(approved_by(&p, &id)["by_delegate"], json!(grant));
    fs::remove_file(p.home().join(SETTINGS)).unwrap();
    let store = Store::open(&p.home()).unwrap();
    assert_eq!(store.replay(&id).unwrap(), store.load(&id).unwrap());
    refused(&p, &id, &renewed, "approve the merge");
}

/// Only the machine settings enable focused rechecks (#53). `run` records them, and `status` shows what was recorded,
/// whatever the settings say later.
#[test]
fn focused_rechecks_are_recorded_from_the_settings_when_a_run_is_created() {
    for focused in [false, true] {
        let project = Project::new(APPROVAL);
        if focused {
            fs::create_dir_all(project.home()).unwrap();
            fs::write(project.home().join(SETTINGS), "focused_rechecks: true\n").unwrap();
        }
        let result = project.cli(&["run", "--input", "../task.md"]);
        assert_eq!(result.code, 11, "{}", result.text);
        let said = "Focused rechecks: on (recorded for this run)";
        assert_eq!(result.text.contains(said), focused, "{}", result.text);
        let run = result.text.split(' ').nth(1).unwrap();
        if focused {
            fs::remove_file(project.home().join(SETTINGS)).unwrap();
        }
        assert_eq!(project.status(run)["focused_rechecks"], focused);
        let status = project.cli(&["status", run]).text;
        let line = "  Rechecks:  focused (#53), recorded when the run was created";
        assert_eq!(status.contains(line), focused, "{status}");
        let report = project.cli(&["report", run]).text;
        assert_eq!(
            report.contains("  Rechecks: focused (#53)"),
            focused,
            "{report}"
        );
    }
}
