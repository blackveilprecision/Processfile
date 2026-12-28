//! What happens when the target moves while a run is at work or waits (scenarios 23 to 26).

#[path = "common/cli.rs"]
mod cli;
use cli::{
    ASK, Project, RUN, assert_launched_once, completed, counted, each, let_go, own_git, recover,
    until, with_slow_git,
};
use processfile::store::Store;
use serde_json::{Value, json};
use std::os::unix::process::ExitStatusExt;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

const PLAN: &str = "return: { result: { Plan: { content: Do it., assumptions: [] } } }";
const ACCEPT: &str = "return: { result: { CheckPlan: [] } }";
const REJECT: &str =
    "return: { result: { CheckPlan: [{ kind: WrongFact, summary: The base has changed. }] } }";
const PASS: &str =
    "return: { result: { Review: { findings: [], assessments: {}, rechecks: {} } } }";
/// Something happens to the target while the reviewer works.
static MOVE: LazyLock<String> = LazyLock::new(|| format!("run: {ASK:?}"));
const GREET: &str = "run: echo 'Hello, everyone' > messages/greeting.txt\n    - commit: Greet everyone\n    \
     - return: { summary: Done. }";
/// This path needs a person.
const PROGRAM: &str =
    "run: echo '# checked' >> greet.sh\n    - commit: Comment\n    - return: { summary: Done. }";

fn then(first: &str, second: &str) -> String {
    format!("{first}\n    - {second}")
}

/// A script with these turns. Stages that are not named do what is asked, as often as necessary.
fn script(stages: &[(&str, &[&str])]) -> String {
    let usual = [
        ("plan", PLAN),
        ("check_plan", ACCEPT),
        ("implement", GREET),
        ("review", PASS),
    ];
    let named = |name: &str| stages.iter().find(|(stage, _)| *stage == name);
    let usual = usual.map(|(stage, turn)| {
        let first = named(stage).map_or(&[][..], |(_, turns)| turns);
        (stage, [first, &[turn; 9]].concat())
    });
    let others = stages
        .iter()
        .filter(|(name, _)| !usual.iter().any(|(stage, _)| stage == name));
    let others = others.map(|(name, turns)| (*name, turns.to_vec()));
    let stages = usual.clone().into_iter().chain(others);
    let text = stages.map(|(stage, turns)| {
        let turns = turns.iter().map(|turn| format!("  - - {turn}\n"));
        format!("{stage}:\n{}", turns.collect::<String>())
    });
    text.collect()
}

/// `MOVE` does this in the project of the user.
fn moving(stages: &[(&str, &[&str])], how: &str) -> Project {
    let project = Project::new(&script(stages));
    project.when_asked(how);
    project
}

const COMMIT: &str = "git add --all && git commit --quiet -m";

/// What was recorded about each refresh.
fn refreshes(project: &Project, run: &str) -> Vec<Value> {
    let inspected = project.inspect(run);
    let events = inspected["events"].as_array().unwrap().iter();
    let decisions = events.flat_map(|event| event["decisions"].as_array().unwrap().clone());
    decisions.filter(|d| d["kind"] == "refresh").collect()
}

fn contains(project: &Project, commit: &str, older: &str) -> bool {
    let bases = project.git(&["merge-base", commit, older]);
    bases == project.git(&["rev-parse", older])
}

/// The merge has these parents and exactly the tree of the candidate, and everything can be repeated from the records.
fn assert_merged(project: &Project, run: &str, target: &str) -> String {
    let status = project.status(run);
    assert_eq!(status["state"], "completed");
    let candidate = status["candidate"].as_str().unwrap();
    assert_eq!(
        project.git(&["rev-parse", "main^@", "main^{tree}"]),
        format!(
            "{target}\n{candidate}\n{}",
            project.git(&["rev-parse", &format!("{candidate}^{{tree}}")])
        )
    );
    assert!(contains(project, candidate, target));
    assert_eq!(project.changes(), "");
    let store = Store::open(&project.home()).unwrap();
    store.replay(run).unwrap();
    candidate.into()
}

/// What was in a workspace and is in no candidate.
fn kept(project: &Project, run: &str) -> Vec<String> {
    let place = format!("refs/processfile/{run}/kept/");
    let kept = project.clone(&["for-each-ref", "--format=%(refname)", &place]);
    kept.lines().map(|name| name.replace(&place, "")).collect()
}

const FIRST: [&str; 5] = ["Plan", "CheckPlan", "Implement", "Test", "Review"];
const AGAIN: [&str; 5] = ["CheckPlan", "Test", "Review", "PreMerge", "Merge"];

#[test]
fn moved_target_repeats_checks_and_review_and_keeps_the_implementation() {
    // It moves three times, and that is one refresh.
    let how = format!("for n in 1 2 3; do echo $n > other.txt; {COMMIT} \"Other $n\"; done");
    let project = moving(&[("review", &[&then(&MOVE, PASS)])], &how);
    let old = project.main();
    let run = project.run(0);
    let target = project.git(&["rev-parse", "main^1"]);
    assert!(contains(&project, &target, &old) && target != old);
    let candidate = assert_merged(&project, &run, &target);
    assert_eq!(completed(&project, &run), [FIRST, AGAIN].concat());
    assert_eq!(project.read("other.txt"), "3\n");
    assert_eq!(project.read("messages/greeting.txt"), "Hello, everyone\n");
    // The candidate is what the implementer made, and the new base.
    let parents = project.git(&["show", "--no-patch", "--format=%P %an", &candidate]);
    let subject = project.git(&[
        "show",
        "--no-patch",
        "--format=%s",
        &format!("{candidate}^1"),
    ]);
    assert!(
        parents.ends_with(&format!("{target} Processfile")),
        "{parents}"
    );
    assert_eq!(subject, "Done.");

    let refreshes = refreshes(&project, &run);
    assert_eq!(refreshes.len(), 1);
    assert_eq!(refreshes[0]["reason"]["from"]["base"], old.as_str());
    assert_eq!(refreshes[0]["outcome"]["base"], target.as_str());
    assert_eq!(refreshes[0]["outcome"]["candidate"], candidate.as_str());
    // The definition is the same, but everything that the new base touches is stale, and nothing else.
    assert_eq!(refreshes[0]["reason"]["process"], json!([]));
    let stale = refreshes[0]["reason"]["stale"].as_object().unwrap();
    let stale: Vec<_> = stale.keys().map(String::as_str).collect();
    assert_eq!(stale, ["check_plan", "review", "test", "verdict"]);
    let text = project.cli(&["inspect", &run]).text;
    assert!(text.contains("merged the new base"), "{text}");
}

#[test]
fn plan_that_the_new_base_contradicts_is_made_again() {
    let how = format!("echo 1 > other.txt; {COMMIT} Other");
    let stages_ = [
        ("check_plan", &[ACCEPT, REJECT][..]),
        (
            "plan",
            &[
                PLAN,
                "return: { result: { Plan: { content: Do it differently., assumptions: [] } } }",
            ],
        ),
        (
            "implement",
            &[
                GREET,
                "run: echo 'Hello, world' > messages/greeting.txt\n    - commit: Greet the world\n    \
         - return: { summary: Done. }",
            ],
        ),
        ("review", &[&then(&MOVE, PASS)]),
    ];
    let project = moving(&stages_, &how);
    let run = project.run(0);
    let target = project.git(&["rev-parse", "main^1"]);
    assert_merged(&project, &run, &target);
    let again = [
        "CheckPlan",
        "Plan",
        "CheckPlan",
        "Implement",
        "Test",
        "Review",
        "PreMerge",
        "Merge",
    ];
    assert_eq!(completed(&project, &run), [&FIRST[..], &again].concat());
    // The implementer went on from the refreshed candidate.
    assert_eq!(project.read("messages/greeting.txt"), "Hello, world\n");
    assert_eq!(kept(&project, &run), ["3-commits", "9-commits"]);
}

#[test]
fn changed_process_applies_and_says_what_it_made_stale() {
    let project = Project::new(&script(&[("implement", &[PROGRAM])]));
    let run = project.run(11);
    let before = project.inspect(&run)["run"]["process"].clone();
    project.write(".processfile/review.md", "Look twice.");
    let old = "reviewer:     { runtime: mock, prompt: .processfile/prompt.md";
    let new = "reviewer:     { runtime: mock, prompt: .processfile/review.md";
    project.replace("Processfile.yaml", old, new);
    project.commit("Look twice");
    // The approval was for something else.
    project.decide(&run, "approve", 11);
    let after = project.inspect(&run);
    assert_ne!(after["run"]["process"]["snapshot"], before["snapshot"]);
    let refresh = &refreshes(&project, &run)[0];
    assert_eq!(refresh["reason"]["process"], json!(["reviewer"]));
    assert_eq!(refresh["reason"]["from"]["snapshot"], before["snapshot"]);
    assert_eq!(
        refresh["outcome"]["snapshot"],
        after["run"]["process"]["snapshot"]
    );
    let stale = &refresh["reason"]["stale"];
    assert!(
        stale["review"].to_string().contains("Definition"),
        "{stale}"
    );
    assert!(!stale["test"].to_string().contains("Checks"), "{stale}");
    assert!(
        stale["approve"].is_object() && stale.get("plan").is_none(),
        "{stale}"
    );
    assert_eq!(project.status(&run)["counters"]["replans"], 0);

    // Now the target allows such a change without a person. Then nobody is asked again.
    project.replace("Processfile.yaml", "[\"messages/**\"]", "[\"**\"]");
    let target = project.commit("Trust");
    project.decide(&run, "approve", 0);
    assert_merged(&project, &run, &target);
    let refresh = &refreshes(&project, &run)[1];
    assert_eq!(refresh["reason"]["process"], json!(["approval_policy"]));
}

#[test]
fn process_never_comes_from_the_candidate() {
    let weaken = "run: sed -e 's/sh test.sh/true/' Processfile.yaml > new && mv new Processfile.yaml\n    \
         - commit: No tests\n    - return: { summary: Done. }";
    let project = Project::new(&script(&[("implement", &[weaken])]));
    let run = project.run(11);
    let before = project.inspect(&run)["run"]["process"].clone();
    project.write("other.txt", "newer");
    let target = project.commit("Other");
    let text = project.decide(&run, "approve", 11);
    assert!(
        text.contains("a file of the process definition was changed"),
        "{text}"
    );
    let after = project.inspect(&run)["run"]["process"].clone();
    assert_eq!(after["base"], target.as_str());
    // Git has merged both, but only the version of the target counts.
    let candidate = project.status(&run)["candidate"]
        .as_str()
        .unwrap()
        .to_string();
    let merged = project.clone(&["show", &format!("{candidate}:Processfile.yaml")]);
    assert!(merged.contains("command: true"), "{merged}");
    assert_eq!(after["snapshot"], before["snapshot"]);
    assert_eq!(after["checks"], before["checks"]);
}

#[test]
fn new_definition_says_what_counts_as_a_test() {
    let assessed = "return: { result: { Review: { findings: [], assessments: { greet.sh: Sound }, rechecks: {} } } }";
    let project = Project::new(&script(&[
        ("implement", &[PROGRAM]),
        ("review", &[PASS, assessed]),
    ]));
    let run = project.run(11);
    let inventory = || project.inspect(&run)["run"]["candidate"]["inventory"].clone();
    assert_eq!(inventory(), json!({}));
    project.replace(
        "Processfile.yaml",
        "[\"tests/**\"]",
        "[\"tests/**\", greet.sh]",
    );
    project.commit("The program tests itself");
    project.decide(&run, "approve", 11);
    assert!(inventory()["greet.sh"].is_string(), "{}", inventory());
}

/// The target changes the same line, and brings a new implementer.
fn conflicting(resolve: &[&str], review: &[&str]) -> Project {
    let work = "run: mkdir -p tests && echo true > tests/more.sh && echo 1 > messages/more.txt";
    let first = then(work, GREET);
    let project = Project::new("{}");
    let turns: Vec<_> = [&[&*first][..], resolve].concat();
    let new = script(&[("implement", &turns), ("review", review)]);
    std::fs::write(project.path("../new.yaml"), &new).unwrap();
    let moved = format!(
        "[ -e other.txt ] || {{ echo 'Hello, you' > messages/greeting.txt; echo 1 > other.txt; \
         cp ../new.yaml .processfile/mock.yaml; {COMMIT} Conflict; }}"
    );
    let assessed = "return: { result: { Review: { findings: [], assessments: { tests/more.sh: Sound }, rechecks: {} } } }";
    let old = script(&[
        ("implement", &[&first]),
        ("review", &[&then(&MOVE, assessed)]),
    ]);
    project.when_asked(&moved);
    project.write(".processfile/mock.yaml", &old);
    let paths = "automatic_paths: [\"messages/**\"";
    let more = format!("{paths}, \"tests/**\"");
    project.replace("Processfile.yaml", paths, &more);
    project.commit("Script");
    project
}

/// What the reviews were told about the resolution of a conflict.
fn resolutions(inspected: &Value) -> Vec<Value> {
    let events = inspected["events"].as_array().unwrap().iter();
    let told = events.map(|event| event["content"]["Output"]["resolution"].clone());
    told.filter(|resolution| !resolution.is_null()).collect()
}

const ASSESSED: &str = "return: { result: { Review: { findings: [], assessments: { tests/more.sh: Sound }, rechecks: {} } } }";
const RESOLVE: &str = "run: grep -q '<<<<<<<' messages/greeting.txt && test -e other.txt && test -e tests/more.sh\n    \
     - run: echo 'Hello, all of you' > messages/greeting.txt\n    - commit: Resolve\n    - return: { summary: Both. }";

#[test]
fn conflict_is_resolved_by_the_implementer_of_the_new_base() {
    let project = conflicting(&[RESOLVE], &[PASS, ASSESSED]);
    let run = project.run(0);
    let target = project.git(&["rev-parse", "main^1"]);
    let candidate = assert_merged(&project, &run, &target);
    let again = [
        "CheckPlan",
        "Implement",
        "Test",
        "Review",
        "PreMerge",
        "Merge",
    ];
    assert_eq!(completed(&project, &run), [&FIRST[..], &again].concat());
    assert_eq!(project.read("messages/greeting.txt"), "Hello, all of you\n");
    assert_eq!(project.read("messages/more.txt"), "1\n");
    let inspected = project.inspect(&run);
    let cause = &inspected["run"]["requests"][0]["cause"]["BaseConflict"];
    assert_eq!(cause["base"], target.as_str());
    assert_eq!(cause["paths"], json!(["messages/greeting.txt"]));
    // It is a real merge of the earlier candidate and the base.
    let parents = project.git(&["show", "--no-patch", "--format=%P", &candidate]);
    assert!(parents.ends_with(&format!(" {target}")), "{parents}");
    let text = project.cli(&["inspect", &run]).text;
    assert!(text.contains("conflicts with the candidate"), "{text}");
    // The new line takes the place of both.
    assert!(text.contains("resolves a conflict between"), "{text}");
    // The command from inspect must show the same conflict after garbage collection.
    let command = text.split_once("what the implementer decided: ").unwrap().1;
    let command = command.lines().next().unwrap();
    let compare = || {
        let output = cli::command("sh").args(["-c", command]).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let before = compare();
    assert!(
        before.contains("-<<<<<<< ") && before.contains("-Hello, you\n"),
        "{before}"
    );
    project.clone(&["gc", "--quiet", "--prune=now"]);
    assert_eq!(compare(), before);
}

#[test]
fn resolution_cannot_drop_anything_silently() {
    let lost = |side: &str, path: &str, added: u32, removed: u32| json!({ "side": side, "path": path, "whole": true, "added": added, "removed": removed });
    // Starting anew from the base, or going on without it, is a merge of both nevertheless, and what is missing is named.
    let anew = |side: &str| {
        format!("run: git reset --quiet --hard {side}\n    - return: {{ summary: Easier. }}")
    };
    let without = "run: echo 2 > messages/more.txt; echo 'Hello, you all' > messages/greeting.txt; \
         git rm --quiet tests/more.sh\n    - return: { summary: Anew. }";
    let without = then("run: git reset --quiet --hard HEAD^2", without);
    let project = conflicting(&[&anew("HEAD^2"), &without], &[PASS, PASS, ASSESSED]);
    let run = project.run(0);
    let text = project.cli(&["inspect", &run]).text;
    assert!(
        text.contains("changes nothing compared with the base"),
        "{text}"
    );
    assert!(text.contains("resolves a conflict between"), "{text}");
    let project = conflicting(&[&anew("HEAD^1")], &[PASS, ASSESSED]);
    let run = project.run(11);
    let inspected = project.inspect(&run);
    let told = resolutions(&inspected).pop().unwrap();
    let told: Vec<_> = told["lost"].as_array().unwrap().iter().collect();
    let of_target = |loss: &&Value| loss["side"] == "Target" && loss["whole"] == true;
    assert!(told.iter().all(of_target), "{told:?}");
    let paths: Vec<_> = told
        .iter()
        .map(|loss| loss["path"].as_str().unwrap())
        .collect();
    let expected = [
        ".processfile/mock.yaml",
        "messages/greeting.txt",
        "other.txt",
    ];
    assert_eq!(paths, expected);
    // The target is in the candidate, so nobody can take that for a base that was not merged.
    let candidate = project.status(&run)["candidate"].clone();
    let merged = ["merge-base", candidate.as_str().unwrap(), &project.main()];
    assert_eq!(project.clone(&merged), project.main());

    // It may decide against its own changes, but that is recorded, and what a test covered has to be assessed.
    let drop = "run: git checkout --quiet HEAD^2 -- messages/greeting.txt && git rm --quiet --force tests/more.sh\n    \
         - commit: Resolve\n    - return: { summary: Mostly theirs. }";
    let project = conflicting(&[drop], &[PASS, PASS, ASSESSED]);
    let run = project.run(0);
    let inspected = project.inspect(&run);
    let expected = json!([
        lost("Candidate", "messages/greeting.txt", 1, 0),
        lost("Candidate", "tests/more.sh", 1, 0),
    ]);
    assert_eq!(resolutions(&inspected).last().unwrap()["lost"], expected);
    let failures = inspected["run"]["failures"].to_string();
    assert!(failures.contains("was not assessed"), "{failures}");
}

/// The reviewer keeps what it was told, and says nothing about it.
const NOTE: &str = "run: cp \"$PROCESSFILE_RESOLUTION\" \"$PROCESSFILE_HOME/../told\"";

#[test]
fn reviewer_is_told_what_a_resolution_loses_within_a_file() {
    // Both sides change the first line. The candidate also checks its argument, and the target also says goodbye.
    let program = |last: &str, check: &str, bye: &str| {
        ["#!/bin/sh", check, "# 3", "# 4", bye, "# 6", "# 7", last]
            .map(|line| format!("{line}\n"))
            .concat()
    };
    let turn = |text: &str| {
        let write = json!({ "write": { "path": "greet.sh", "content": text } });
        format!("{write}\n    - commit: Change\n    - return: {{ summary: Done. }}")
    };
    let greet = "cat messages/greeting.txt";
    let ours = turn(&program(&format!("{greet} # ours"), "test $# -lt 2", "# 5"));
    let theirs = program(&format!("{greet} # theirs"), "# 2", "echo Bye >&2");
    let resolved = |check: &str, bye: &str| turn(&program(&format!("{greet} # both"), check, bye));
    let cases = [
        // Nothing but the line that conflicted, which now is another one.
        (resolved("test $# -lt 2", "echo Bye >&2"), 1, 1),
        (resolved("# 2", "echo Bye >&2"), 2, 1),
        (resolved("test $# -lt 2", "# 5"), 1, 2),
    ];
    each(cases, |(resolve, ours_lost, theirs_lost)| {
        // The first attempt to resolve it fails a check, and so the reviewer sees only the second one.
        let broken = "run: echo 'exit 3' > greet.sh\n    - commit: Broken\n    - return: { summary: Broken. }";
        let first = then(
            "run: grep -q ours greet.sh",
            &then("run: test -z \"$PROCESSFILE_RESOLUTION\"", &MOVE),
        );
        let stages: [(&str, &[&str]); 2] = [
            ("implement", &[&ours, broken, &resolve]),
            ("review", &[&then(&first, PASS), &then(NOTE, PASS)]),
        ];
        let project = moving(
            &stages,
            &format!("cp ../theirs.sh greet.sh; {COMMIT} Theirs"),
        );
        std::fs::write(project.path("../theirs.sh"), &theirs).unwrap();
        project.write("greet.sh", &program(greet, "# 2", "# 5"));
        project.commit("Longer");
        // Nobody has to decide because of what is lost, only because of the path.
        let run = project.run(11);
        let waits = project.status(&run)["reason"].to_string();
        assert!(waits.contains("not in `automatic_paths`"), "{waits}");
        assert!(!waits.contains(';'), "{waits}");
        let inspected = project.inspect(&run);
        let told = std::fs::read(project.path("../told")).unwrap();
        let told: Value = serde_json::from_slice(&told).unwrap();
        assert_eq!(resolutions(&inspected), std::slice::from_ref(&told));
        // Everything can be looked up.
        let cause = &inspected["run"]["requests"][0]["cause"]["BaseConflict"];
        assert_eq!(told["candidate"], cause["candidate"]);
        assert_eq!([&told["base"], &cause["base"]], [&json!(project.main()); 2]);
        let candidate = project.status(&run)["candidate"].clone();
        let commits = [&told["merged"], &candidate].map(|commit| commit.as_str().unwrap());
        let decided = project.clone(&["diff", commits[0], commits[1]]);
        let ours = format!("-<<<<<<< {}", told["candidate"].as_str().unwrap());
        assert!(decided.contains(&ours), "{decided}");
        let part = |side: &str, added: u32| json!({ "side": side, "path": "greet.sh", "whole": added == 2, "added": added, "removed": added - 1 });
        let expected = [part("Candidate", ours_lost), part("Target", theirs_lost)];
        assert_eq!(told["lost"], json!(expected));
        let text = project.cli(&["inspect", &run]).text;
        for (side, added) in [("earlier candidate", ours_lost), ("target", theirs_lost)] {
            // Each side has changed two lines.
            let how = if added == 2 { "ALL" } else { "PART" };
            let line = format!("greet.sh: {how} of the change of the {side} is gone ({added} ");
            assert!(text.contains(&line), "{text}");
        }
        Store::open(&project.home()).unwrap().replay(&run).unwrap();
        project.decide(&run, "approve", 0);
        assert_merged(&project, &run, told["base"].as_str().unwrap());
    });
}

#[test]
fn target_that_moves_all_the_time_stops_the_run_at_the_limit() {
    let how = format!("date >> other.txt; echo >> other.txt; {COMMIT} Other");
    let turn = then(&MOVE, PASS);
    let project = moving(&[("review", &[&*turn; 4])], &how);
    let run = project.run(11);
    let status = project.status(&run);
    assert!(
        status["reason"].to_string().contains("Refreshes"),
        "{status}"
    );
    assert_eq!(status["counters"]["refreshes"], 2);
    // One more is granted, and after that the target stands still.
    project.decide(&run, "retry", 11);
    project.decide(&run, "retry", 0);
    assert_eq!(project.status(&run)["counters"]["refreshes"], 4);
    assert_eq!(
        completed(&project, &run)
            .iter()
            .filter(|s| *s == "Implement")
            .count(),
        1
    );
}

#[test]
fn runs_that_wait_overnight_refresh_once_each_and_only_when_somebody_decides() {
    let change = "run: echo 1 > \"change-$PROCESSFILE_RUN.txt\"\n    - commit: Change\n    \
         - return: { summary: Done. }";
    let project = Project::new(&script(&[("implement", &[change])]));
    let runs = [0; 3].map(|_| project.run(11));
    let waiting = runs.clone().map(|run| project.status(&run));
    for (n, run) in runs.iter().enumerate() {
        // Whatever happened to the target meanwhile, nobody has worked on this run.
        assert_eq!(project.status(run), waiting[n]);
        // Looking after it does not refresh it either.
        assert_eq!(project.cli(&["resume", run]).code, 11);
        assert_eq!(project.status(run)["counters"], waiting[n]["counters"]);
        let seen = waiting[n]["decide_for"].as_str().unwrap();
        if n > 0 {
            let before = project.main();
            project.decide(run, "approve", 11);
            assert_eq!(project.main(), before);
            // The answer to the first question does not count for the second.
            let late = project.cli(&["decide", run, "approve", "--for", seen]);
            assert_eq!(late.code, 2, "{}", late.text);
        }
        let target = project.main();
        project.decide(run, "approve", 0);
        assert_merged(&project, run, &target);
        let counters = &project.status(run)["counters"];
        assert_eq!(counters["refreshes"], u32::from(n > 0));
        assert_eq!(counters["refreshes_in_a_row"], 0);
        let implemented = completed(&project, run);
        assert_eq!(implemented.iter().filter(|s| *s == "Implement").count(), 1);
        // Meanwhile, others work as well.
        for more in ["a", "b"] {
            project.write("other.txt", &format!("{n}{more}"));
            project.commit("Other");
        }
    }
}

#[test]
fn run_waits_for_a_target_that_it_can_continue_on() {
    let start = || {
        let project = Project::new(&script(&[("implement", &[PROGRAM])]));
        let run = project.run(11);
        (project, run)
    };
    let assert_stays = |project: &Project, run: &str, code: i32, reason: &str| {
        let before = project.inspect(run)["run"]["process"].clone();
        let text = project.decide(run, "approve", code);
        assert!(text.contains(reason), "{text}");
        assert_eq!(project.inspect(run)["run"]["process"], before);
        assert_eq!(project.status(run)["counters"]["refreshes"], 0);
    };
    // The process of the target cannot be used, until somebody repairs it.
    let (project, run) = start();
    project.replace("Processfile.yaml", "version: 1", "version: 1\nsurprise: 1");
    project.commit("Break");
    assert_stays(&project, &run, 10, "surprise");
    assert_eq!(project.cli(&["resume", &run]).code, 10);
    project.replace("Processfile.yaml", "surprise: 1", "");
    let target = project.commit("Repair");
    assert_eq!(project.cli(&["resume", &run]).code, 11);
    project.decide(&run, "approve", 0);
    assert_merged(&project, &run, &target);
    assert_eq!(project.status(&run)["counters"]["refreshes"], 1);

    // Its agents cannot be started here.
    let (project, run) = start();
    let mock = "{ type: mock, script: .processfile/mock.yaml }";
    project.replace("Processfile.yaml", mock, "{ type: codex }");
    project.commit("Real agents");
    assert_stays(&project, &run, 10, "runtimes.mock");

    // Its definition names another target. A run never follows that.
    let (project, run) = start();
    project.git(&["branch", "release"]);
    project.replace("Processfile.yaml", "target: main", "target: release");
    project.commit("Elsewhere");
    assert_stays(&project, &run, 10, "for the target `release`");

    // The target was rewritten. Merging would bring back what was removed there.
    let (project, run) = start();
    project.git(&["commit", "--quiet", "--amend", "-m", "Another beginning"]);
    assert_stays(&project, &run, 10, "it was rewritten");
    project.decide(&run, "cancel", 12);

    // Somebody else has made the same change.
    let (project, run) = start();
    project.write("greet.sh", &(project.read("greet.sh") + "# checked\n"));
    project.commit("The same");
    assert_stays(&project, &run, 10, "changes nothing compared with the base");
}

// What the review of an earlier base left behind

const FILE: &str = "[{ File: { path: greet.sh, line: 1, end_line: null } }]";

fn reviewed(findings: &str, assessments: &str, rechecks: &str) -> String {
    format!(
        "return: {{ result: {{ Review: {{ findings: [{findings}], assessments: {{ {assessments} }}, \
         rechecks: {{ {rechecks} }} }} }} }}"
    )
}

#[test]
fn stricter_target_has_earlier_minor_findings_answered() {
    let finding = "{ follow_up: { when: Later, action: Rephrase }, finding: { kind: Ordinary, severity: Medium, summary: Rude., behavior: null, \
                   evidence: [] }, relation: null }";
    let first = then(&MOVE, &reviewed(finding, "", ""));
    let fixed = reviewed("", "", &format!("1: {{ Fixed: {{ evidence: {FILE} }} }}"));
    let how = format!(
        "echo 'review: {{ blocking_severity: medium }}' >> Processfile.yaml; {COMMIT} Stricter"
    );
    let project = moving(&[("review", &[&first, PASS, &fixed])], &how);
    let run = project.run(0);
    let inspected = project.inspect(&run);
    let failures = inspected["run"]["failures"].to_string();
    assert!(failures.contains("was not answered"), "{failures}");
    let finding = &inspected["run"]["findings"]["1"];
    assert_eq!(finding["reopened"][0]["disposition"], "Minor");
    assert_eq!(finding["disposition"], "Fixed");
    let text = project.cli(&["inspect", &run]).text;
    assert!(text.contains("blocking severity is Medium now"), "{text}");
    assert_merged(&project, &run, &project.git(&["rev-parse", "main^1"]));
}

#[test]
fn check_that_replaces_a_test_that_disappeared_has_to_go_on_passing() {
    let add = "run: mkdir -p tests && echo true > tests/more.sh && echo '# checked' >> greet.sh\n    \
               - commit: Test it\n    - return: { summary: Done. }";
    let named = |check: &str, attempt: u32| {
        let check = format!("{{ Check: {{ name: {check}, attempt: {attempt} }} }}");
        reviewed(
            "",
            &format!("tests/more.sh: {{ Equivalent: [{check}] }}"),
            "",
        )
    };
    let first = then(&MOVE, &reviewed("", "tests/more.sh: Sound", ""));
    // The target gets the same test, so the candidate does not change it any more.
    let how = format!("mkdir -p tests; echo true > tests/more.sh; {COMMIT} Same");
    let review = [&*first, &named("advice", 7), PASS, &named("behavior", 10)];
    let project = moving(&[("implement", &[add]), ("review", &review)], &how);
    let advice = "checks:\n  advice: { command: 'test -e \"$PROCESSFILE_HOME/../works\"', \
                  run_on: [post_implementation], required: false }";
    project.replace("Processfile.yaml", "checks:", advice);
    project.commit("Advice");
    std::fs::write(project.path("../works"), "").unwrap();
    let run = project.run(11);
    assert_eq!(project.inspect(&run)["run"]["failures"], json!({}));
    std::fs::remove_file(project.path("../works")).unwrap();
    let again = ["repeat", "--stage", "test", "--message", "Flaky?"];
    project.decide_with(&run, &again, 11);
    let inspected = project.inspect(&run);
    let cause = &inspected["run"]["requests"][1]["cause"];
    let lost = json!({ "items": ["tests/more.sh"], "findings": [] });
    assert_eq!(cause["EvidenceLost"], lost);
    let failures = inspected["run"]["failures"].to_string();
    assert!(failures.contains("was not assessed"), "{failures}");
    let target = project.main();
    project.decide(&run, "approve", 0);
    assert_merged(&project, &run, &target);
}

// The target branch is gone

/// Somebody has checked out another branch and deleted the target.
const DELETE: &str = "git checkout --quiet -B other && git branch --quiet -D main";

/// The branch is back, either as it was or with one more commit.
fn restore(project: &Project, old: &str, moved: bool) -> String {
    let mut commit = old.to_string();
    if moved {
        let tree = format!("{old}^{{tree}}");
        commit = project.git(&["commit-tree", &tree, "-p", old, "-m", "Later"]);
    }
    project.git(&["branch", "main", &commit]);
    project.git(&["checkout", "--quiet", "main"]);
    commit
}

/// When the branch is deleted.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gone {
    BeforeFinalChecks,
    BeforeApproval,
    AfterApproval,
    DuringRefresh,
}

/// Brings a run to the point where its target is gone, and returns it with the commit that the target had. It may be
/// refreshed so many times.
fn without_target(gone: Gone, refreshes: u32) -> (Project, String, String) {
    let work = ("implement", &[PROGRAM][..]);
    let project = match gone {
        Gone::BeforeFinalChecks => moving(&[work, ("review", &[&then(&MOVE, PASS)])], DELETE),
        _ => moving(&[work], DELETE),
    };
    if gone == Gone::BeforeApproval {
        // The last check deletes it, but only once.
        let check = "[ -e \"$PROCESSFILE_HOME/../deleted\" ] || { touch \"$PROCESSFILE_HOME/../deleted\"; ASK; }";
        let check = format!("'{}'", check.replace("ASK", ASK));
        project.replace("Processfile.yaml", "sh -n greet.sh", &check);
    }
    let limits = format!("version: 1\nlimits: {{ refreshes: {refreshes} }}");
    project.replace("Processfile.yaml", "version: 1", &limits);
    project.commit("Limits");
    let old = project.main();
    let run = match gone {
        Gone::BeforeFinalChecks | Gone::BeforeApproval => project.run(10),
        Gone::AfterApproval => {
            let run = project.run(11);
            project.git(&["checkout", "--quiet", "-B", "other"]);
            project.git(&["branch", "--quiet", "-D", "main"]);
            project.decide(&run, "approve", 10);
            run
        }
        Gone::DuringRefresh => {
            let other = || {
                project.write("other.txt", "1\n");
                project.commit("Other")
            };
            let delete = |_: &str| {
                let git = "user";
                let delete = DELETE.replace("git ", &format!("{git} "));
                ("commit-tree".into(), delete)
            };
            approved_while_moving(&project, other, delete, 10).0
        }
    };
    (project, run, old)
}

#[test]
fn deleted_target_pauses_the_run_until_it_is_back() {
    use Gone::*;
    let cases = [
        BeforeFinalChecks,
        BeforeApproval,
        AfterApproval,
        DuringRefresh,
    ];
    each(
        cases
            .into_iter()
            .flat_map(|gone| [(gone, false), (gone, true)]),
        |(gone, moved)| {
            let (project, run, old) = without_target(gone, 1);
            let paused = project.status(&run);
            assert_eq!(paused["state"], "paused", "{gone:?}");
            let reason = paused["reason"].to_string();
            assert!(
                reason.contains("`main` does not exist any more"),
                "{reason}"
            );
            let assert_same = |status: &Value| {
                for what in ["candidate", "reason", "state"] {
                    assert_eq!(status[what], paused[what], "{gone:?}");
                }
                assert_eq!(status["counters"]["refreshes"], 0);
                assert_eq!(status["counters"]["failures_in_a_row"], 0);
            };
            // It looks again, only for this branch, and nothing is used up however often it does.
            let before = completed(&project, &run);
            for _ in 0..3 {
                assert_eq!(project.cli(&["resume", &run]).code, 10);
                assert_same(&project.status(&run));
            }
            assert_eq!(completed(&project, &run), before);
            assert_eq!(
                project.status(&run)["counters"]["attempts"],
                paused["counters"]["attempts"]
            );

            let target = restore(&project, &old, moved);
            // What was approved is merged if nothing has changed. Otherwise a person has to look again.
            let approved = !moved && matches!(gone, AfterApproval | DuringRefresh);
            let code = if approved { 0 } else { 11 };
            let result = project.cli(&["resume", &run]);
            assert_eq!(result.code, code, "{gone:?} {moved}: {}", result.text);
            if !approved {
                project.decide(&run, "approve", 0);
            }
            assert_merged(&project, &run, &target);
            assert_eq!(
                project.status(&run)["counters"]["refreshes"],
                u32::from(moved)
            );
            let implemented = completed(&project, &run);
            assert_eq!(implemented.iter().filter(|s| *s == "Implement").count(), 1);
        },
    );
}

/// It pauses, instead of asking a person to allow a refresh that would not help.
#[test]
fn deleted_target_is_no_question_of_the_refresh_limit() {
    use Gone::*;
    each([BeforeFinalChecks, BeforeApproval, AfterApproval], |gone| {
        let (project, run, old) = without_target(gone, 0);
        restore(&project, &old, false);
        let code = if gone == AfterApproval { 0 } else { 11 };
        assert_eq!(project.cli(&["resume", &run]).code, code, "{gone:?}");
    });
}

#[test]
fn run_without_a_target_can_be_cancelled() {
    let (project, run, _) = without_target(Gone::BeforeFinalChecks, 1);
    project.decide(&run, "cancel", 12);
    assert_eq!(project.status(&run)["state"], "stopped");
    assert_eq!(project.git(&["branch", "--list", "main"]), "");
}

/// Then Git cannot even look for the old name.
#[test]
fn deleted_target_may_have_made_room_for_a_shorter_name() {
    let rename = "git branch --quiet -m release/1 other && git branch release";
    let project = moving(&[("review", &[&then(&MOVE, PASS)])], rename);
    project.replace("Processfile.yaml", "target: main", "target: release/1");
    project.commit("Release");
    project.git(&["branch", "--quiet", "-m", "release/1"]);
    let run = project.run(10);
    let reason = project.status(&run)["reason"].to_string();
    assert!(
        reason.contains("`release/1` does not exist any more"),
        "{reason}"
    );
}

/// A branch that cannot be read is not the same as one that is gone. Nothing is recorded about it.
#[test]
fn target_that_cannot_be_read_is_not_taken_for_a_deleted_one() {
    let damage = "echo damaged > .git/refs/heads/main";
    let project = moving(&[("review", &[&then(&MOVE, PASS)])], damage);
    let old = project.main();
    let result = project.cli(&RUN);
    assert_eq!(result.code, 1, "{}", result.text);
    let run = project.latest().unwrap();
    assert_eq!(project.status(&run)["state"], "running");
    assert!(
        !result.text.contains("does not exist any more"),
        "{}",
        result.text
    );
    std::fs::write(project.path(".git/refs/heads/main"), format!("{old}\n")).unwrap();
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_merged(&project, &run, &old);
}

// Conflict markers

#[test]
fn conflict_that_is_left_in_the_files_is_not_resolved() {
    let staged =
        "run: echo half > messages/half.txt; git add --all\n    - return: { summary: Staged. }";
    let project = conflicting(&[staged, RESOLVE], &[PASS, ASSESSED]);
    let run = project.run(0);
    let target = project.git(&["rev-parse", "main^1"]);
    assert_merged(&project, &run, &target);
    assert_eq!(project.read("messages/greeting.txt"), "Hello, all of you\n");
    let inspected = project.inspect(&run);
    let failures = inspected["run"]["failures"].as_object().unwrap();
    assert_eq!(failures.len(), 1);
    let failure = failures.values().next().unwrap().as_str().unwrap();
    let lines = "conflict markers are left at messages/greeting.txt:1, messages/greeting.txt:3, \
                 messages/greeting.txt:5";
    assert!(failure.contains(lines), "{failure}");
    // The next attempt went on from there, so nothing is lost.
    assert_eq!(project.read("messages/half.txt"), "half\n");

    // If nobody resolves it, the run pauses with the reason, and can be continued.
    let more = "run: echo 1 > \"messages/$PROCESSFILE_ATTEMPT.txt\"; git add --all\n    \
                - commit: Again\n    - return: { summary: Staged. }";
    let project = conflicting(&[staged, more, more, RESOLVE], &[PASS, ASSESSED]);
    let run = project.run(10);
    let reason = project.status(&run)["reason"].to_string();
    assert!(reason.contains(lines), "{reason}");
    assert_eq!(project.cli(&["resume", &run]).code, 0);
}

// Interruptions

/// What a run on a moving target goes through, and how it is told to begin.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// The target moves during the first review, and nothing conflicts.
    Merges,
    /// Then, the implementer has to resolve a conflict.
    Conflicts,
    /// The target moves while a person decides, who then approves.
    Approved,
}

/// Every turn can be repeated, and nothing depends on how often the target was told to move.
fn moved_during(way: Way) -> Project {
    let same = match way {
        Way::Conflicts => "echo 'Hello, you' > messages/greeting.txt;",
        _ => "",
    };
    let once = format!("[ -e other.txt ] || {{ {same} echo 1 > other.txt; {COMMIT} Other; }}");
    let work = match way {
        Way::Approved => PROGRAM,
        _ => GREET,
    };
    let review = then(&MOVE, PASS);
    let stages: [(&str, &[&str]); 2] = match way {
        Way::Approved => [("implement", &[work; 3]), ("review", &[PASS; 3])],
        _ => [("implement", &[work; 3]), ("review", &[&*review; 3])],
    };
    let project = counted(&script(&stages));
    project.when_asked(&once);
    project
}

/// Begins, and returns the arguments of the command that meets the moved target.
fn begin(project: &Project, way: Way) -> Vec<String> {
    let arguments = match way {
        Way::Approved => {
            let run = project.run(11);
            project.write("other.txt", "1\n");
            project.commit("Other");
            let status = project.status(&run);
            let point = status["decide_for"].as_str().unwrap();
            ["decide", &run, "approve", "--for", point].join(" ")
        }
        _ => "run --input ../task.md".into(),
    };
    arguments.split(' ').map(String::from).collect()
}

/// Nothing was done twice, nothing that was committed is lost, and only what was examined was merged.
fn assert_as_expected(project: &Project, run: &str, way: Way, expected: &[String]) {
    let target = project.git(&["log", "main", "-1", "--format=%H", "--", "other.txt"]);
    assert_eq!(completed(project, run), expected);
    assert_launched_once(project);
    let recorded = refreshes(project, run);
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["outcome"]["base"], target.as_str());
    let status = project.status(run);
    assert_eq!(status["counters"]["refreshes"], 1);
    if way == Way::Approved {
        // The answer was for something else, however often the program has read it.
        assert_eq!(status["state"], "awaiting_human");
        assert_eq!(project.main(), target);
        project.decide(run, "approve", 0);
    }
    assert_merged(project, run, &target);
    // Whoever was killed, the reviewer was told what became of the conflict. The implementer has kept its own line.
    let resolutions = resolutions(&project.inspect(run));
    let mut lost: Vec<_> = resolutions.iter().map(|r| &r["lost"]).collect();
    // An attempt that was interrupted says so, too.
    lost.dedup();
    let line = json!([{ "side": "Target", "path": "messages/greeting.txt", "whole": true, "added": 1, "removed": 0 }]);
    let expected = if way == Way::Conflicts {
        &[&line][..]
    } else {
        &[]
    };
    assert_eq!(lost, expected);
    let place = |rest: &str| format!("refs/processfile/{run}/{rest}");
    let names = |rest: &str| project.clone(&["for-each-ref", "--format=%(refname)", &place(rest)]);
    let refreshed = place(&format!("refreshed-{target}"));
    let refreshed = if way == Way::Conflicts {
        ""
    } else {
        &refreshed
    };
    assert_eq!(names("refreshed-*"), refreshed);
    // There was nothing that only a workspace had, except the implementer's own commits.
    let kept = kept(project, run);
    assert!(
        kept.iter().all(|name| name.ends_with("-commits")),
        "{kept:?}"
    );
    let store = Store::open(&project.home()).unwrap();
    assert_eq!(store.inspect_artifacts().unwrap().flawed, []);
}

/// Kills the program at every point from the refresh on, and what recovers it as well. Everything before is the same without
/// one, and killed at every point elsewhere.
fn killed_at_every_point(way: Way) {
    let start = || {
        let project = moved_during(way);
        let arguments = begin(&project, way);
        (project, arguments)
    };
    let end = if way == Way::Approved { 11 } else { 0 };
    let (project, arguments) = start();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    assert_eq!(project.cli(&arguments).code, end);
    let run = project.latest().unwrap();
    let expected = completed(&project, &run);
    assert_as_expected(&project, &run, way, &expected);

    let (project, arguments) = start();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let text = project.crash(&arguments, "refresh-begun");
    let first = text.rsplit_once("(#").unwrap().1.split(')').next().unwrap();
    let (next, seen) = (
        AtomicU32::new(first.parse().unwrap()),
        std::sync::Mutex::new(String::new()),
    );
    each(0..6, |_| {
        loop {
            let point = next.fetch_add(1, Ordering::SeqCst);
            let (project, arguments) = start();
            let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
            let mut command = project.command(&arguments);
            let command = command.env("PROCESSFILE_FAULT", format!("#{point}"));
            let output = command.output().unwrap();
            if output.status.signal() != Some(9) {
                // If it paused instead, its status says why.
                let said = [output.stdout, output.stderr].concat();
                let said = String::from_utf8_lossy(&said);
                assert_eq!(output.status.code(), Some(end), "{said}");
                return;
            }
            let run = project.latest().unwrap();
            let again = [point % 5 + 1, point % 7 + 1, point % 3 + 1].map(|n| format!("#{n}"));
            recover(&project, &run, &again[..point as usize % 4], end);
            let killed = String::from_utf8(output.stderr).unwrap();
            println!("{killed}");
            assert_as_expected(&project, &run, way, &expected);
            seen.lock().unwrap().push_str(&killed);
        }
    });
    let seen = seen.into_inner().unwrap();
    let mut points = vec![
        "refresh-begun",
        "refresh-resolved",
        "refresh-fetched",
        "refresh-prepared",
        "refresh-recorded",
    ];
    points.extend(match way {
        Way::Conflicts => &["work-kept", "work-made", "work-moved"][..],
        _ => &["refresh-committed", "refresh-kept"],
    });
    for point in points {
        assert!(
            seen.contains(&format!("killed at {point} ")),
            "{point}: {seen}"
        );
    }
}

#[test]
fn refresh_that_is_killed_at_any_point_happens_once() {
    killed_at_every_point(Way::Merges);
}

#[test]
fn conflict_that_is_killed_at_any_point_is_resolved_once() {
    killed_at_every_point(Way::Conflicts);
}

#[test]
fn approval_of_an_earlier_candidate_never_merges_whatever_is_killed() {
    killed_at_every_point(Way::Approved);
}

/// A refresh that was cut off is not continued on a base that is no longer the latest.
#[test]
fn target_that_moves_on_during_an_interrupted_refresh_is_read_again() {
    let points = [
        "refresh-begun",
        "refresh-resolved",
        "refresh-fetched",
        "refresh-committed",
        "refresh-kept",
        "refresh-prepared",
    ];
    each(points, |point| {
        let project = moved_during(Way::Merges);
        project.crash(&RUN, point);
        let run = project.latest().unwrap();
        assert_eq!(project.status(&run)["counters"]["refreshes"], 0);
        project.write("more.txt", "2");
        let target = project.commit("More");
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_merged(&project, &run, &target);
        assert_eq!(refreshes(&project, &run).len(), 1);
        assert_eq!(project.status(&run)["counters"]["refreshes"], 1);

        // Or the target is where it was, and what was approved still is.
        let project = moved_during(Way::Approved);
        let arguments = begin(&project, Way::Approved);
        let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
        project.crash(&arguments, point);
        let run = project.latest().unwrap();
        project.git(&[
            "reset",
            "--quiet",
            "--hard",
            &format!("{}^", project.main()),
        ]);
        let base = project.main();
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_merged(&project, &run, &base);
        assert_eq!(refreshes(&project, &run).len(), 0);
    });
}

/// A person approves after the target has moved, and it moves once more, just before a `git` command of the refresh with
/// these arguments. Returns the run, the earlier base and what the program said.
fn approved_while_moving(
    project: &Project,
    first: impl Fn() -> String,
    during: impl Fn(&str) -> (String, String),
    code: i32,
) -> (String, String, String) {
    let run = project.run(11);
    let base = project.main();
    let status = project.status(&run);
    let point = status["decide_for"].as_str().unwrap();
    let moved = first();
    let (arguments, how) = during(&base);
    let arguments = arguments.replace("BASE", &moved);
    let how = format!(
        "[ -e '{0}/moved' ] || {{ touch '{0}/moved'; cd '{1}'; {how}; cd - > /dev/null; }}",
        project.path("..").display(),
        project.path("").display(),
    );
    let path = own_git(project, &arguments, &how);
    let decide = ["decide", &run, "approve", "--for", point];
    let result = project.cli_with(&decide, &[("PATH", &path)]);
    assert!(project.path("../moved").exists(), "{}", result.text);
    assert_eq!(result.code, code, "{arguments}: {}", result.text);
    (run, base, result.text)
}

/// The target is back before the refresh that it caused is recorded. Nothing crashes. So nothing has happened, and what was
/// approved is merged.
#[test]
fn target_that_is_back_before_the_refresh_is_recorded_changes_nothing() {
    let other = ("other.txt", "1\n");
    let conflict = ("greet.sh", "echo Conflict\n");
    let invalid = ("Processfile.yaml", "surprise: 1\n");
    let cases = [
        (other, "merge-tree"),
        (other, "commit-tree"),
        (other, "update-ref refs/processfile/"),
        (conflict, "merge-tree"),
        (invalid, "BASE"),
    ];
    each(cases, |((file, content), before)| {
        let project = Project::new(&script(&[("implement", &[PROGRAM])]));
        let (run, base, _) = approved_while_moving(
            &project,
            || {
                project.write(file, content);
                project.commit("Moved")
            },
            |base| (before.into(), format!("user reset --quiet --hard {base}")),
            0,
        );
        assert_merged(&project, &run, &base);
        // The first attempt to merge found that the target had moved.
        let expected = [&FIRST[..], &["PreMerge", "Merge", "Merge"]].concat();
        assert_eq!(completed(&project, &run), expected);
        assert_eq!(refreshes(&project, &run).len(), 0);
        assert_eq!(project.status(&run)["counters"]["refreshes"], 0);
    });
}

/// Only the latest commit of the target is merged and counted, whether it contains the one that was prepared or not.
#[test]
fn target_that_moves_on_before_the_refresh_is_recorded_is_prepared_again() {
    each([true, false], |contained| {
        let project = Project::new(&script(&[("implement", &[PROGRAM])]));
        let other = || {
            project.write("other.txt", "1\n");
            project.commit("Other")
        };
        let more = |base: &str| {
            let back = match contained {
                true => "true".into(),
                false => format!("user reset --quiet --hard {base}"),
            };
            let git = "user";
            let commit = format!("{git} add --all && {git} commit --quiet -m More");
            let before = "update-ref refs/processfile/".into();
            (before, format!("{back}; echo 2 > more.txt; {commit}"))
        };
        let (run, _, _) = approved_while_moving(&project, other, more, 11);
        let target = project.main();
        assert_eq!(project.path("other.txt").exists(), contained);
        // What was approved is something else now.
        project.decide(&run, "approve", 0);
        assert_merged(&project, &run, &target);
        let recorded = refreshes(&project, &run);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0]["outcome"]["base"], target.as_str());
        assert_eq!(project.status(&run)["counters"]["refreshes"], 1);
    });
}

/// It is not prepared for ever. The run waits as it is, and goes on when the target stands still.
#[test]
fn target_that_moves_during_every_preparation_pauses_the_run() {
    let project = Project::new(&script(&[("implement", &[PROGRAM])]));
    let run = project.run(11);
    let before = project.status(&run);
    project.write("other.txt", "1\n");
    project.commit("Other");
    let how = format!(
        "user -C '{}' commit --quiet --allow-empty -m Again",
        project.path("").display()
    );
    let path = own_git(&project, "commit-tree", &how);
    let point = before["decide_for"].as_str().unwrap();
    let decide = ["decide", &run, "approve", "--for", point];
    let result = project.cli_with(&decide, &[("PATH", &path)]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(result.text.contains("it moved 3 times"), "{}", result.text);
    let status = project.status(&run);
    assert_eq!(status["candidate"], before["candidate"]);
    assert_eq!(status["counters"]["refreshes"], 0);
    let target = project.main();
    assert_eq!(project.cli(&["resume", &run]).code, 11);
    project.decide(&run, "approve", 0);
    assert_merged(&project, &run, &target);
    assert_eq!(project.status(&run)["counters"]["refreshes"], 1);
}

/// The last read decides. A target that goes back right after it has gone back after the refresh, so the run has to wait
/// until the target contains the new base again.
#[test]
fn target_that_is_back_after_the_last_read_was_refreshed_before() {
    let project = Project::new(&script(&[("implement", &[PROGRAM])]));
    let run = project.run(11);
    let base = project.main();
    let status = project.status(&run);
    project.write("other.txt", "1\n");
    let target = project.commit("Other");
    let marks = project.path("..");
    let marks = marks.display();
    // The first time that the target is read after everything is prepared, it moves as soon as Git has answered.
    let how = format!(
        "case \"$*\" in\n*'update-ref refs/processfile/'*/refreshed-*) touch '{marks}/prepared';;\n\
         *'rev-parse --verify'*'refs/heads/main^{{commit}}')\n\
         if [ -e '{marks}/prepared' ] && [ ! -e '{marks}/moved' ]; then\n\
         touch '{marks}/moved'; \"$real\" \"$@\"; user -C '{}' reset --quiet --hard {base}; exit\nfi;;\nesac",
        project.path("").display()
    );
    let path = own_git(&project, "", &how);
    let point = status["decide_for"].as_str().unwrap();
    let decide = ["decide", &run, "approve", "--for", point];
    let result = project.cli_with(&decide, &[("PATH", &path)]);
    assert!(project.path("../moved").exists(), "{}", result.text);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(result.text.contains("it was rewritten"), "{}", result.text);
    assert_eq!(project.main(), base, "nothing was merged");
    assert_eq!(refreshes(&project, &run).len(), 1);
    project.git(&["reset", "--quiet", "--hard", &target]);
    assert_eq!(project.cli(&["resume", &run]).code, 11);
    project.decide(&run, "approve", 0);
    assert_merged(&project, &run, &target);
    assert_eq!(project.status(&run)["counters"]["refreshes"], 1);
}

/// An implementer that is killed with its supervisor while it resolves a conflict.
#[test]
fn resolution_that_was_cut_off_is_continued() {
    // After a commit of its own, or with a file that it has only just written.
    for commit in [true, false] {
        let wait = "run: touch \"$PROCESSFILE_HOME/../waits\"; sleep 60";
        let resolve =
            "run: echo 'Hello, all of you' > messages/greeting.txt; echo 1 > messages/note.txt";
        let first = match commit {
            true => format!("{resolve}\n    - commit: Resolve\n    - {wait}"),
            false => format!("{resolve}\n    - {wait}"),
        };
        // The next one finds what the first has done, and has nothing left to do.
        let second = "run: grep -q 'all of you' messages/greeting.txt && test -e messages/note.txt && test -e other.txt\n    \
             - return: { summary: Resolved. }";
        let moved = format!(
            "[ -e other.txt ] || {{ echo 'Hello, you' > messages/greeting.txt; echo 1 > other.txt; {COMMIT} Other; }}"
        );
        let review = then(&MOVE, PASS);
        let stages: [(&str, &[&str]); 2] = [
            ("implement", &[GREET, &first, second]),
            ("review", &[&review]),
        ];
        let project = moving(&stages, &moved);
        let mut engine = project.start(&RUN);
        until("the implementer", || project.path("../waits").exists());
        let run = project.latest().unwrap();
        let earlier = project.status(&run)["candidate"]
            .as_str()
            .unwrap()
            .to_string();
        let attempt = project.status(&run)["under_way"]["attempt"].to_string();
        let child = project
            .home()
            .join("runs")
            .join(&run)
            .join("attempts")
            .join(&attempt);
        let child = std::fs::read(child.join("implementer/child")).unwrap();
        let child: Value = serde_json::from_slice(&child).unwrap();
        for process in [engine.id().to_string(), child["supervisor"].to_string()] {
            let kill = format!("kill -s KILL {process}");
            let status = std::process::Command::new("sh")
                .args(["-c", &kill])
                .status();
            assert!(status.unwrap().success());
        }
        engine.wait().unwrap();
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{}", result.text);
        let target = project.git(&["rev-parse", "main^1"]);
        let candidate = assert_merged(&project, &run, &target);
        assert!(contains(&project, &candidate, &earlier));
        assert_eq!(project.read("messages/note.txt"), "1\n");
        let merges = [
            "rev-list",
            "--count",
            "--merges",
            &format!("{earlier}..{candidate}"),
        ];
        assert_eq!(project.git(&merges), "1");
        assert_eq!(project.status(&run)["counters"]["interruptions"], 1);
    }
}

/// A person cancels while the program is still merging the new base.
#[test]
fn run_that_is_cancelled_during_a_refresh_does_not_go_on() {
    let project = moved_during(Way::Merges);
    let mut engine = with_slow_git(&project, "merge-tree");
    let run = project.latest().unwrap();
    let before = project.status(&run);
    let main = project.main();
    project.decide(&run, "cancel", 0);
    let_go(&project);
    assert_eq!(engine.wait().unwrap().code(), Some(12));
    let status = project.status(&run);
    assert_eq!(status["state"], "stopped");
    assert_eq!(status["candidate"], before["candidate"]);
    assert_eq!(status["counters"]["refreshes"], 0);
    assert_eq!(project.main(), main);
    assert_eq!(completed(&project, &run), FIRST);
}

#[test]
fn conflict_without_saved_paths_resumes_at_implementation_and_review() {
    let fail = "run: exit 1";
    for project in [
        conflicting(&[fail, fail, fail, RESOLVE], &[PASS, ASSESSED]),
        conflicting(&[RESOLVE], &[PASS, fail, fail, fail, ASSESSED]),
    ] {
        let run = project.run(10);
        let target = project.main();
        let kept = format!("refs/processfile/{run}/conflict-{target}");
        let merge = project.clone(&["rev-parse", &kept]);
        // A previous version kept the merge but did not write this file.
        let directory = project.home().join("runs").join(&run);
        std::fs::remove_file(directory.join(format!("conflict-{merge}.json"))).unwrap();
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{}", result.text);
        assert_merged(&project, &run, &target);
        assert_eq!(project.read("messages/greeting.txt"), "Hello, all of you\n");
        let reviews = resolutions(&project.inspect(&run));
        assert_eq!(
            reviews.last().unwrap()["merged"],
            project.clone(&["rev-parse", &format!("{merge}^{{tree}}")])
        );
    }
}
