//! What happens after the program, its supervisors or its agents were killed at any point.

#[path = "common/cli.rs"]
mod cli;
use cli::{AUTOMATIC, Project, until};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command};

const RUN: [&str; 3] = ["run", "--input", "../task.md"];

/// A project whose agents and checks note every launch, with its attempt.
fn counted(script: &str) -> Project {
    let project = Project::new("{}");
    let note = "echo \"$PROCESSFILE_ATTEMPT $1\" >> \"$PROCESSFILE_HOME/../launches\"";
    project.write("note.sh", note);
    let script = script.replace("  - - ", "  - - run: sh note.sh agent\n    - ");
    project.write(".processfile/mock.yaml", &script);
    project.replace(
        "Processfile.yaml",
        "sh test.sh",
        "sh note.sh behavior && sh test.sh",
    );
    project.replace(
        "Processfile.yaml",
        "sh -n greet.sh",
        "sh note.sh syntax && sh -n greet.sh",
    );
    project.commit("Count");
    project
}

/// Nothing is ever launched twice for the same attempt.
fn assert_launched_once(project: &Project) {
    let launches = fs::read_to_string(project.path("../launches")).unwrap();
    let mut lines: Vec<_> = launches.lines().collect();
    let count = lines.len();
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(lines.len(), count, "{launches}");
}

/// The script of the example in which the implementer waits after its commit until `go` exists.
fn waiting(project: impl Fn(&str) -> Project) -> Project {
    let script = AUTOMATIC.replace(
        "    - commit: Greet everyone\n",
        "    - commit: Greet everyone\n    - run: touch \"$PROCESSFILE_HOME/../waits\"\n    - wait_for: GO\n",
    );
    let project = project(&script);
    let go = project.path("../go");
    let script = project.read(".processfile/mock.yaml");
    let script = script.replace("GO", &format!("{:?}", go.to_str().unwrap()));
    project.write(".processfile/mock.yaml", &script);
    project.commit("Wait");
    project
}

fn let_go(project: &Project) {
    fs::write(project.path("../go"), "").unwrap();
}

/// Starts a run and returns it as soon as the implementer waits.
fn until_waiting(project: &Project) -> (Child, String) {
    let engine = project.start(&RUN);
    until("the implementer", || project.path("../waits").exists());
    (engine, project.latest().unwrap())
}

fn kill(mut process: Child) {
    process.kill().unwrap();
    process.wait().unwrap();
}

fn finish(process: Child) -> (Option<i32>, String) {
    let output = process.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.code(), text)
}

fn attempts(project: &Project, run: &str) -> PathBuf {
    project.home().join("runs").join(run).join("attempts")
}

/// The processes of an execution: its supervisor, and the group of the command.
fn launched(project: &Project, run: &str, place: &str) -> (u64, u64) {
    let child = fs::read(attempts(project, run).join(place).join("child")).unwrap();
    let child: Value = serde_json::from_slice(&child).unwrap();
    (
        child["supervisor"].as_u64().unwrap(),
        child["group"].as_u64().unwrap(),
    )
}

fn signal(target: &str) {
    let mut kill = Command::new("sh");
    let kill = kill.args(["-c", "kill -s KILL -- $0", target]);
    assert!(kill.status().unwrap().success());
}

fn exists(group: u64) -> bool {
    let mut ps = Command::new("ps");
    let output = ps.args(["-A", "-o", "pgid=,stat="]).output().unwrap();
    let output = String::from_utf8(output.stdout).unwrap();
    output.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields[0] == group.to_string() && !fields[1].starts_with('Z')
    })
}

/// The recorded ends of an attempt.
fn ends(project: &Project, run: &str, attempt: u32) -> Vec<Value> {
    let inspected = project.inspect(run);
    let events = inspected["events"].as_array().unwrap().iter();
    events
        .filter(|event| event["entry"]["Event"]["Finished"]["attempt"] == attempt)
        .cloned()
        .collect()
}

fn recovered(end: &Value) -> String {
    end["content"]["Output"]["recovered"].to_string()
}

/// Merged exactly once, and nothing of ours is left in the user's repository.
fn assert_merged_once(project: &Project, old: &str) {
    let merges = ["rev-list", "--count", "--merges", &format!("{old}..main")];
    assert_eq!(project.git(&merges), "1");
    assert_eq!(project.git(&["rev-parse", "main^1"]), old);
    assert_eq!(project.changes(), "");
    let references = project.git(&["for-each-ref", "--format=%(refname)"]);
    assert_eq!(references, "refs/heads/main");
    for file in fs::read_dir(project.path(".git")).unwrap().flatten() {
        let name = file.file_name().into_string().unwrap();
        assert!(
            !name.contains(".lock") && !name.contains("processfile"),
            "{name}"
        );
    }
    let greeting = project.read("messages/greeting.txt");
    assert_eq!(greeting, "Hello, everyone\n");
}

#[test]
fn agent_that_outlives_the_engine_is_awaited_and_collected_once() {
    let project = waiting(counted);
    let old = project.main();
    let (engine, run) = until_waiting(&project);
    // While the engine works, nobody else can.
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 2);
    assert!(result.text.contains("another process works on"));
    kill(engine);
    let status = project.status(&run);
    assert_eq!(status["under_way"]["outside"], "Executing", "{status}");
    assert_eq!(status["process_works_on_it"], false);
    assert!(status["commands"][0].as_str().unwrap().contains("resume"));

    // Of two that take it up at once, one is refused. The other waits for the agent.
    let mut both = vec![
        project.start(&["resume", &run]),
        project.start(&["resume", &run]),
    ];
    let mut refused = None;
    until("one to be refused", || {
        both.iter_mut().any(|p| p.try_wait().unwrap().is_some())
    });
    for (n, process) in both.iter_mut().enumerate() {
        if process.try_wait().unwrap().is_some() {
            refused = Some(n);
        }
    }
    let (code, text) = finish(both.remove(refused.unwrap()));
    assert_eq!(code, Some(2), "{text}");
    assert_eq!(project.status(&run)["under_way"]["attempt"], 3);
    let_go(&project);
    let (code, text) = finish(both.remove(0));
    assert_eq!(code, Some(0), "{text}");
    assert_launched_once(&project);
    let ends = ends(&project, &run, 3);
    assert_eq!(ends.len(), 1);
    assert!(recovered(&ends[0]).contains("collected `implementer`"));
    assert_merged_once(&project, &old);
}

#[test]
fn agent_that_finished_without_the_engine_is_collected() {
    let project = waiting(counted);
    let old = project.main();
    let (engine, run) = until_waiting(&project);
    kill(engine);
    let_go(&project);
    until("the end", || {
        project.status(&run)["under_way"]["outside"] == "AwaitingOutcome"
    });
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_launched_once(&project);
    assert_merged_once(&project, &old);
}

/// The implementer commits half of its work, and is killed together with its supervisor or not at all.
#[test]
fn survivors_of_a_lost_supervisor_are_stopped_and_their_commit_is_continued() {
    for engine_dies in [true, false] {
        let project = waiting(|script| {
            // A second turn, which finds the commit of the first one.
            let second = "\nimplement:\n  - - run: 'true'\n    - run: test \"$(git log -1 --format=%s)\" = 'Greet everyone'\n    - return: { summary: Continued. }\nreview:";
            let script = script.replace("\nreview:", second);
            let (before, second) = script.rsplit_once("\nimplement:\n").unwrap();
            let script = format!("{before}\n{second}");
            let project = counted(&script);
            // Whatever survives would leave a trace.
            let trace = "    - wait_for: GO\n    - run: touch \"$PROCESSFILE_HOME/../survived\"\n";
            project.replace(".processfile/mock.yaml", "    - wait_for: GO\n", trace);
            project
        });
        let old = project.main();
        let (engine, run) = until_waiting(&project);
        let (supervisor, group) = launched(&project, &run, "3/implementer");
        let process = if engine_dies {
            kill(engine);
            signal(&supervisor.to_string());
            assert!(exists(group), "the agent is still there");
            let state = project.status(&run)["under_way"]["outside"].clone();
            assert_eq!(state, "NeedsReconciliation");
            project.start(&["resume", &run])
        } else {
            signal(&supervisor.to_string());
            engine
        };
        let (code, text) = finish(process);
        assert_eq!(code, Some(0), "{text}");
        assert!(!exists(group));
        let_go(&project);
        let end = &ends(&project, &run, 3)[0];
        assert_eq!(end["entry"]["Event"]["Finished"]["end"], "Interrupted");
        assert!(recovered(end).contains("stopped processes"), "{end}");
        let execution = &end["content"]["Output"]["executions"][0];
        assert_eq!(execution["ending"], "Unseen");
        assert_launched_once(&project);
        assert_merged_once(&project, &old);
        assert!(!project.path("../survived").exists());
    }
}

#[test]
fn owner_that_was_replaced_cannot_do_anything_any_more() {
    let project = waiting(counted);
    let old = project.main();
    let (engine, run) = until_waiting(&project);
    // Without its lock, another process can take over the run although the first one still works.
    fs::remove_file(project.home().join("runs").join(&run).join("lock")).unwrap();
    let second = project.start(&["resume", &run]);
    let (code, text) = finish(engine);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("another process has taken over the run"),
        "{text}"
    );
    // It did not stop the agent, which belongs to the new owner now.
    assert_eq!(project.status(&run)["under_way"]["outside"], "Executing");
    let_go(&project);
    let (code, text) = finish(second);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(ends(&project, &run, 3).len(), 1);
    assert_launched_once(&project);
    assert_merged_once(&project, &old);
}

#[test]
fn cancelling_stops_what_is_running() {
    for engine_dies in [false, true] {
        let project = waiting(counted);
        let old = project.main();
        let (engine, run) = until_waiting(&project);
        let (_, group) = launched(&project, &run, "3/implementer");
        if engine_dies {
            kill(engine);
            project.decide(&run, "cancel", 12);
        } else {
            let point = project.status(&run)["decide_for"].clone();
            let cancel = ["decide", &run, "cancel", "--for", point.as_str().unwrap()];
            // It may still see the engine stop.
            assert!([0, 12].contains(&project.cli(&cancel).code));
            let (code, text) = finish(engine);
            assert_eq!(code, Some(12), "{text}");
        }
        assert!(!exists(group));
        let status = project.status(&run);
        assert_eq!(status["state"], "stopped");
        assert!(status["under_way"].is_null(), "{status}");
        let end = &ends(&project, &run, 3)[0];
        let execution = &end["content"]["Output"]["executions"][0];
        assert_eq!(execution["ending"], "Cancelled");
        assert_eq!(project.main(), old);
        // Its commit is not lost.
        let branch = format!("processfile/{run}");
        let subject = project.clone(&["log", "-1", "--format=%s", &branch]);
        assert_eq!(subject, "Greet everyone");
    }
}

#[test]
fn flag_of_an_interrupted_attempt_still_needs_a_person() {
    let flagged = "review:\n  - - return: { flags: [Security], result: null }\n    - run: touch \"$PROCESSFILE_HOME/../waits\"\n    - wait_for: /nowhere";
    let script = AUTOMATIC.replace("review:", flagged);
    let project = counted(&script);
    let engine = project.start(&RUN);
    until("the reviewer", || project.path("../waits").exists());
    let run = project.latest().unwrap();
    let (supervisor, _) = launched(&project, &run, "5/reviewer");
    kill(engine);
    signal(&supervisor.to_string());
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 11, "{}", result.text);
    let reason = project.status(&run)["reason"].to_string();
    assert!(reason.contains("flagged Security"), "{reason}");
}
