//! Who approves a merge: a person, a delegate they named in the settings of the machine, or policy (§10).

#[path = "common/cli.rs"]
mod cli;

use cli::{APPROVAL, AUTOMATIC, Project, RUN};
use processfile::engine::{Event, Refused};
use processfile::settings::{Grant, SETTINGS};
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
    };
    let delivery = Delivery {
        run: run.clone(),
        id: "claimed".into(),
        epoch: None,
        event: Event::Delegated {
            at: state.decision_point(),
            grant: claimed,
        },
        output: None,
    };
    let result = store.apply(&delivery);
    assert!(matches!(result, Err(Error::NotGranted(_))), "{result:?}");
    set(&project, &[grant(&project).replace("Ada", "Grace")]);
    let result = store.apply(&delivery);
    assert!(matches!(result, Err(Error::NotGranted(_))), "{result:?}");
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
