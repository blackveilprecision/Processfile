//! What happens after the program, its supervisors or its agents were killed at any point.

#[path = "common/cli.rs"]
mod cli;
use cli::{
    AUTOMATIC, Project, RUN, assert_launched_once, completed, counted, each, let_go, recover,
    until, with_own_git, with_slow_git,
};
use processfile::store::Store;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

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
    // On Linux, the kernel ends a group as soon as its supervisor was killed, which may be before this.
    let gone = || {
        let group = target.strip_prefix('-').and_then(|g| g.parse().ok());
        group.is_some_and(|group| !exists(group))
    };
    assert!(kill.status().unwrap().success() || gone(), "{target}");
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
    let new = format!("{old}..main");
    let merges = ["rev-list", "--count", "--first-parent", "--merges", &new];
    assert_eq!(project.git(&merges), "1");
    assert_eq!(project.git(&["rev-parse", "main^1"]), old);
    let status = || project.cli(&["status"]).text;
    assert_eq!(project.changes(), "", "{}", status());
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
    // Taking it up again is no retry.
    assert_eq!(project.status(&run)["counters"]["interruptions"], 0);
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
            // On Linux, the kernel ends it as well.
            match cfg!(target_os = "macos") {
                true => assert!(exists(group), "the agent is still there"),
                false => until("the end of the agent", || !exists(group)),
            }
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
        if cfg!(target_os = "macos") {
            assert!(recovered(end).contains("stopped processes"), "{end}");
        }
        let execution = &end["content"]["Output"]["executions"][0];
        assert_eq!(execution["ending"], "Unseen");
        assert_launched_once(&project);
        assert_merged_once(&project, &old);
        assert!(!project.path("../survived").exists());
    }
}

/// An implementer that starts a process in its own group just before it ends, long after its supervisor was killed. The
/// process writes into the workspace once `go` exists, or ends with the project. Returns the project, the first commit and
/// the run. On Linux nothing outlives a supervisor, because the kernel ends it.
#[cfg(target_os = "macos")]
fn left_behind() -> (Project, String, String) {
    let late = "touch \"$PROCESSFILE_HOME/../waits\"; sleep 4\n\
         (while [ -d \"$PROCESSFILE_HOME\" ] && [ ! -e \"$PROCESSFILE_HOME/../go\" ]; do sleep 0.05; done; \
         echo late > late.txt) &";
    let first = format!("implement:\n  - - run: {late:?}\n    - exit: 1\n");
    let project = counted(&AUTOMATIC.replace("implement:\n", &first));
    let old = project.main();
    let (engine, run) = until_waiting(&project);
    let (supervisor, group) = launched(&project, &run, "3/implementer");
    kill(engine);
    signal(&supervisor.to_string());
    let leader = || Command::new("ps").args(["-p", &group.to_string()]).output();
    until("the end of the command", || {
        !leader().unwrap().status.success()
    });
    assert!(exists(group), "its child is still there");
    (project, old, run)
}

#[test]
#[cfg(target_os = "macos")]
fn workspace_with_a_process_that_nobody_can_identify_is_not_used() {
    let (project, old, run) = left_behind();
    let (_, group) = launched(&project, &run, "3/implementer");
    let work = project.home().join("runs").join(&run).join("work");
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 10, "{}", result.text);
    // It says what a person can do, now and later, and nothing was stopped, started or removed.
    for text in [result.text, project.status(&run)["reason"].to_string()] {
        assert!(text.contains(&format!("process group {group}")), "{text}");
        assert!(text.contains("--ignore-group"), "{text}");
    }
    assert!(exists(group));
    assert_eq!(project.status(&run)["under_way"]["attempt"], 3);
    assert!(ends(&project, &run, 3).is_empty());
    // Not even for a run that is cancelled.
    project.decide(&run, "cancel", 12);
    assert!(work.exists());
    // Other runs do not have to wait for that. This one has nothing to do with the first.
    let script = project.read(".processfile/mock.yaml");
    let (start, rest) = script.split_once("implement:\n").unwrap();
    let rest = &rest[rest.find("  - - run: sh note.sh implement").unwrap()..];
    let rest = &rest[rest[5..].find("  - - ").unwrap() + 5..];
    project.write(
        ".processfile/mock.yaml",
        &format!("{start}implement:\n{rest}"),
    );
    let base = project.commit("Without it");
    fs::remove_file(project.path("../launches")).unwrap();
    project.run(0);
    assert_eq!(project.git(&["rev-parse", "main^1"]), base);
    // Once it has ended, what it wrote is not lost.
    let_go(&project);
    until("the end of the process", || !exists(group));
    assert_eq!(project.cli(&["resume", &run]).code, 12);
    assert!(!work.exists());
    let files = format!("refs/processfile/{run}/kept/final-files:late.txt");
    assert_eq!(project.clone(&["show", &files]), "late");
    assert_ne!(base, old);
}

/// Not even a process that has left the command's group and session outlives a supervisor that is killed.
#[test]
#[cfg(target_os = "linux")]
fn nothing_survives_a_killed_supervisor() {
    let late = "(setsid sh -c 'touch \"$PROCESSFILE_HOME/../waits\"; sleep 3; echo late > late.txt; sleep 60' &); sleep 60";
    let first = format!("implement:\n  - - run: {late:?}\n");
    let project = counted(&AUTOMATIC.replace("implement:\n", &first));
    let old = project.main();
    let (engine, run) = until_waiting(&project);
    let (supervisor, _) = launched(&project, &run, "3/implementer");
    kill(engine);
    signal(&supervisor.to_string());
    thread::sleep(Duration::from_secs(4));
    let work = project.home().join("runs").join(&run).join("work");
    assert!(work.exists() && !work.join("late.txt").exists());
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_merged_once(&project, &old);
}

#[test]
#[cfg(target_os = "macos")]
fn next_attempt_begins_after_the_last_process_of_the_one_before() {
    // It ends while the program still looks.
    let (project, old, run) = left_behind();
    let resumed = project.start(&["resume", &run]);
    thread::sleep(Duration::from_secs(1));
    assert_eq!(project.status(&run)["under_way"]["attempt"], 3);
    let_go(&project);
    let (code, text) = finish(resumed);
    assert_eq!(code, Some(11), "{text}");
    // The next attempt found what it had left, which nobody has expected.
    project.decide(&run, "approve", 0);
    assert_merged_once(&project, &old);
    let late = project.git(&["show", "main:late.txt"]);
    assert_eq!(late, "late");

    // Or a person says that it is none of ours.
    let (project, _, run) = left_behind();
    let (_, group) = launched(&project, &run, "3/implementer");
    assert_eq!(project.cli(&["resume", &run]).code, 10);
    let other = project.cli(&["resume", &run, "--ignore-group", "1"]);
    assert_eq!(other.code, 10, "{}", other.text);
    let ignored = ["resume", &run, "--ignore-group", &group.to_string()];
    let result = project.cli(&ignored);
    assert_eq!(result.code, 0, "{}", result.text);
    assert!(exists(group), "it is not stopped");
    assert!(recovered(&ends(&project, &run, 3)[0]).contains("a person"));
    let_go(&project);
}

#[test]
fn process_group_that_only_has_the_same_number_is_not_stopped() {
    let project = waiting(counted);
    let old = project.main();
    let (engine, run) = until_waiting(&project);
    let (supervisor, group) = launched(&project, &run, "3/implementer");
    kill(engine);
    // All of the attempt is gone, and its number is given to somebody else at once.
    signal(&supervisor.to_string());
    signal(&format!("-{group}"));
    // Not in the same second, which is as exactly as some systems know it.
    thread::sleep(Duration::from_secs(1));
    let mut stranger = Command::new("sleep");
    let mut stranger = stranger.arg("60").process_group(0).spawn().unwrap();
    let place = attempts(&project, &run).join("3/implementer/child");
    let mut child: Value = serde_json::from_slice(&fs::read(&place).unwrap()).unwrap();
    child["group"] = stranger.id().into();
    fs::write(&place, child.to_string()).unwrap();
    let result = project.cli(&["resume", &run]);
    let alive = stranger.try_wait().unwrap().is_none();
    let _ = stranger.kill();
    stranger.wait().unwrap();
    assert!(alive, "a stranger was killed");
    assert_eq!(result.code, 10, "{}", result.text);
    // After a restart of the computer, no process can be one of ours.
    let mut stranger = Command::new("sleep");
    let mut stranger = stranger.arg("60").process_group(0).spawn().unwrap();
    child["group"] = stranger.id().into();
    child["boot"] = "earlier".into();
    fs::write(&place, child.to_string()).unwrap();
    let_go(&project);
    let script_ends = project.cli(&["resume", &run]);
    assert!(stranger.try_wait().unwrap().is_none());
    stranger.kill().unwrap();
    stranger.wait().unwrap();
    // The script has no second turn for the implementer, but it was asked for one.
    assert_eq!(script_ends.code, 10, "{}", script_ends.text);
    assert!(recovered(&ends(&project, &run, 3)[0]).contains("restarted"));
    assert_eq!(project.main(), old);
}

/// A command counts as ended when nothing of it is left, however it ended.
#[test]
fn process_that_cannot_be_stopped_keeps_the_workspace_occupied() {
    for (command, timeout) in [("true", "1m"), ("sleep 30", "1s")] {
        let project = counted(AUTOMATIC);
        // One process of the check is still listed after it was killed, as if it hung in the kernel.
        let stuck = project.path("../stuck");
        let check = format!(
            "sh test.sh && {{ [ -e '{0}' ] || {{ echo 1 > '{0}'; {command}; }}; }}",
            stuck.display()
        );
        project.write("stuck.sh", &check);
        project.replace("Processfile.yaml", "sh test.sh", "sh stuck.sh");
        let limit = format!("required: true, timeout: {timeout}");
        project.replace("Processfile.yaml", "required: true, timeout: 1m", &limit);
        let old = project.commit("Stuck");
        let place = project.path("../bin");
        fs::create_dir(&place).unwrap();
        let find = Command::new("sh").args(["-c", "command -v ps"]).output();
        let ps = String::from_utf8(find.unwrap().stdout).unwrap();
        let slow = format!(
            "#!/bin/sh\n{} \"$@\"\ncase \"$*\" in *stat*) [ ! -s '{1}' ] || \
             sed 's/.*\"group\":\\([0-9]*\\).*/\\1 D/' '{2}'/runs/*/attempts/4/behavior/child;; esac\n",
            ps.trim(),
            stuck.display(),
            project.home().display()
        );
        fs::write(place.join("ps"), slow).unwrap();
        fs::set_permissions(place.join("ps"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", place.display(), cli::path());
        let result = project.cli_with(&RUN, &[("PATH", &path)]);
        assert_eq!(result.code, 10, "{command}: {}", result.text);
        let run = project.latest().unwrap();
        assert!(ends(&project, &run, 4).is_empty());
        assert_eq!(project.main(), old);
        // Then it is gone.
        fs::write(&stuck, "").unwrap();
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_merged_once(&project, &old);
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
fn run_stays_occupied_until_the_last_git_command_of_its_owner_has_ended() {
    let project = counted(AUTOMATIC);
    let old = project.main();
    let engine = with_slow_git(&project, "checkout --quiet --detach");
    kill(engine);
    let run = project.latest().unwrap();
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 2, "{}", result.text);
    let_go(&project);
    until("the end of git", || {
        project.status(&run)["process_works_on_it"] == false
    });
    assert_eq!(project.cli(&["resume", &run]).code, 0);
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
        let subjects = project.clone(&["log", "--all", "--format=%s"]);
        assert!(subjects.contains("Greet everyone"), "{subjects}");
    }
}

/// Adds a second check after the implementation, which runs a script.
fn with_later_check(project: &Project, script: &str) {
    project.write("later.sh", script);
    let later =
        "  later: { command: sh later.sh, run_on: [post_implementation], required: true }\ntests: ";
    project.replace("Processfile.yaml", "tests: ", later);
    project.commit("Later check");
}

#[test]
fn cancelled_run_launches_nothing_more() {
    for (point, expected) in [
        ("attempt-started", ""),
        (
            "check-judged",
            "1 plan\n2 check_plan\n3 implement\n4 behavior\n",
        ),
    ] {
        let project = counted(AUTOMATIC);
        with_later_check(&project, "sh note.sh later");
        project.crash(&RUN, point);
        let run = project.latest().unwrap();
        project.decide(&run, "cancel", 12);
        let launches = fs::read_to_string(project.path("../launches")).unwrap_or_default();
        assert_eq!(launches, expected, "{point}");
    }
}

#[test]
fn check_is_not_judged_by_what_ran_after_it() {
    let project = counted(AUTOMATIC);
    // The first check ends well, but has changed a file, so it has no result. The workspace of the next one is clean.
    let changes = "sh test.sh && echo >> greet.sh";
    project.replace("Processfile.yaml", "sh test.sh", changes);
    // Nobody may touch it while that check still needs it, so its output has to stay.
    let waits = "mkdir build && touch build/output \"$PROCESSFILE_HOME/../waits\"
        until [ -e \"$PROCESSFILE_HOME/../go\" ]; do test -e build/output || exit 1; sleep 0.05; done";
    project.write(".gitignore", "build/\n");
    with_later_check(&project, waits);
    let (engine, run) = until_waiting(&project);
    kill(engine);
    let engine = project.start(&["resume", &run]);
    thread::sleep(Duration::from_secs(1));
    let_go(&project);
    let (code, text) = finish(engine);
    assert_eq!(code, Some(10), "{text}");
    let output = &ends(&project, &run, 4)[0]["content"]["Output"];
    let results = &output["result"]["Test"];
    assert!(results["behavior"]["NoResult"].is_string(), "{results}");
    assert_eq!(results["later"], "Passed");
    assert_eq!(output["executions"].as_array().unwrap().len(), 2);
}

#[test]
fn files_that_were_kept_before_a_crash_are_still_reported() {
    let first =
        "review:\n  - - write: { path: junk.txt, content: mine }\n    - return: { result: null }";
    let project = counted(&AUTOMATIC.replace("review:", first));
    let old = project.main();
    project.crash(&RUN, "files-kept");
    let run = project.latest().unwrap();
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    let kept = &ends(&project, &run, 5)[0]["content"]["Output"]["kept"]["5-reviewer"];
    let file = format!("{}:junk.txt", kept.as_str().unwrap());
    assert_eq!(project.clone(&["show", &file]), "mine");
    assert_launched_once(&project);
    assert_merged_once(&project, &old);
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

#[test]
fn supervisor_that_is_killed_at_any_point_leaves_nothing_running() {
    let points = ["locked", "claimed", "recorded", "launched", "ended"];
    each(points, |point| {
        let project = eventful();
        let old = project.main();
        let point = format!("supervisor-{point}");
        // Every supervisor is killed there, until there are no retries left.
        let result = project.cli_with(&RUN, &[("PROCESSFILE_FAULT", &point)]);
        assert_eq!(result.code, 10, "{point}: {}", result.text);
        let run = project.latest().unwrap();
        let begun = ["supervisor-launched", "supervisor-ended"].contains(&point.as_str());
        for attempt in 1..=3 {
            let end = &ends(&project, &run, attempt)[0]["entry"]["Event"]["Finished"]["end"];
            assert_eq!(end, "Interrupted", "{point}");
            let place = attempts(&project, &run).join(format!("{attempt}/planner"));
            // It is not sure to have written anything, but it cannot have if it was never told to begin.
            assert!(begun || !place.join("../output.json").exists(), "{point}");
            if point != "supervisor-locked" && point != "supervisor-claimed" {
                let (_, group) = launched(&project, &run, &format!("{attempt}/planner"));
                assert!(!exists(group), "{point}");
            }
        }
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_merged_once(&project, &old);
        assert_launched_once(&project);
    });
}

#[test]
fn locks_that_a_killed_implementer_left_do_not_stop_the_next_one() {
    let first =
        "implement:\n  - - run: touch \"$(git rev-parse --git-dir)/index.lock\"\n    - exit: 1";
    let project = counted(&AUTOMATIC.replace("implement:", first));
    let old = project.main();
    let run = project.run(0);
    let end = &ends(&project, &run, 4)[0];
    assert!(recovered(end).contains("index.lock"), "{end}");
    assert_merged_once(&project, &old);
}

#[test]
fn usage_limit_pauses_the_run_until_somebody_resumes_it() {
    for (limit, expected) in [
        ("2030-01-31T18:00:00Z", Some("2030-01-31T18:00:00Z")),
        ("null", None),
        // Whatever this is, it is no time.
        ("\"\\e[2J soon\"", None),
    ] {
        let first = format!("review:\n  - - limit_usage: {limit}");
        let project = counted(&AUTOMATIC.replace("review:", &first));
        let old = project.main();
        let run = project.run(10);
        let status = project.status(&run);
        assert_eq!(status["state"], "paused");
        assert_eq!(status["resets_at"].as_str(), expected);
        let reason = status["reason"].as_str().unwrap();
        assert!(reason.contains("usage limit"), "{reason}");
        assert!(reason.contains(expected.unwrap_or("not known")), "{reason}");
        // It uses up no retry, and what was done before is still valid.
        assert_eq!(status["counters"]["failures_in_a_row"], 0);
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        let expected = [
            "Plan",
            "CheckPlan",
            "Implement",
            "Test",
            "Review",
            "PreMerge",
            "Merge",
        ];
        assert_eq!(completed(&project, &run), expected);
        assert_merged_once(&project, &old);
    }
}

// Logs and workspaces

#[test]
fn long_log_is_shortened_and_the_check_still_counts() {
    let project = Project::new(AUTOMATIC);
    let long = "echo first; head -c 12000000 /dev/zero | tr '\\0' x; echo last; echo fine >&2";
    project.write("long.sh", long);
    // This one leaves its parent and its process group before anybody sees it, and keeps the log open. On macOS it cannot
    // be found. On Linux it ends with the boundary.
    let escapes = "left=\"$PROCESSFILE_HOME/../left\"\n\
         perl -e 'exit if fork; setpgrp; open F, q(>), shift; close F; sleep 20' \"$left\" &\n\
         until [ -e \"$left\" ]; do sleep 0.05; done";
    project.write("escapes.sh", escapes);
    project.replace("Processfile.yaml", "sh test.sh", "sh long.sh");
    project.replace("Processfile.yaml", "sh -n greet.sh", "sh escapes.sh");
    project.commit("Long log");
    let run = project.run(0);
    let execution = &ends(&project, &run, 4)[0]["content"]["Output"]["executions"][0];
    // Shortened is not the same as incomplete.
    assert_eq!(execution["ending"], "Exited");
    assert_eq!(execution["code"], 0);
    let log = fs::read_to_string(execution["stdout"]["file"].as_str().unwrap()).unwrap();
    let omitted = 12_000_000 + 11 - 8 * 1024 * 1024;
    assert_eq!(execution["stdout"]["omitted"], omitted);
    assert!(log.starts_with("first\nxxx") && log.ends_with("xxxlast\n"));
    assert!(log.contains(&format!("\n[{omitted} bytes were left out here]\n")));
    assert!(log.len() < 8 * 1024 * 1024 + 100);
    assert_eq!(execution["stderr"]["omitted"], 0);
    assert_eq!(execution["stdout"]["open"], false);
    let escaped = &ends(&project, &run, 6)[0]["content"]["Output"]["executions"][0];
    let found = cfg!(target_os = "linux");
    assert_eq!(escaped["stdout"]["open"], !found);
    let text = project.cli(&["inspect", &run]).text;
    assert!(text.contains("SHORTENED") && text.contains("CLOSED EARLY") != found);
}

#[test]
fn workspaces_are_removed_without_losing_anything() {
    let script = AUTOMATIC.replace(
        "    - commit: Greet everyone\n",
        "    - commit: First thoughts\n    \
         - run: git commit --quiet --amend -m 'Second thoughts'\n    \
         - run: git checkout --quiet --detach && git commit --quiet --allow-empty -m Elsewhere\n    \
         - run: git checkout --quiet -\n    \
         - run: git update-ref refs/worktree/aside $(git commit-tree -m Aside 'HEAD^{tree}')\n    \
         - write: { path: open.txt, content: not committed }\n    \
         - run: touch \"$PROCESSFILE_HOME/../waits\"\n    \
         - wait_for: /nowhere\n",
    );
    // The cleaning is cut off as well.
    for point in ["cleanup-recorded", "cleanup-removed"] {
        let project = counted(&script);
        let (engine, run) = until_waiting(&project);
        let place = |name: &str| project.home().join("runs").join(&run).join(name);
        kill(engine);
        // Nothing is removed as long as the run can go on.
        assert!(place("work").exists() && place("check").exists());
        let status = project.status(&run);
        let point_now = status["decide_for"].as_str().unwrap();
        project.crash(&["decide", &run, "cancel", "--for", point_now], point);
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 12, "{}", result.text);
        assert!(!place("work").exists() && !place("check").exists());
        let kept = project.clone(&["log", "--all", "--format=%s"]);
        for commit in ["First thoughts", "Second thoughts", "Elsewhere", "Aside"] {
            assert!(kept.contains(commit), "{kept}");
        }
        let files = format!("refs/processfile/{run}/kept/final-files:open.txt");
        assert_eq!(project.clone(&["show", &files]), "not committed");
        // Logs and records are what explains the run later.
        assert!(
            attempts(&project, &run)
                .join("3/implementer/stdout")
                .exists()
        );
        let text = project.cli(&["inspect", &run]).text;
        assert!(text.contains("final-files is kept in commit"), "{text}");
        assert_eq!(project.cli(&["resume", &run]).code, 12);
    }
}

/// Cancels a run whose implementer has done this in its workspace, and returns the project and the run.
fn cancelled_after(work: &str, point: Option<&str>) -> (Project, String) {
    // Quoted for YAML.
    let work = format!("{:?}", format!("set -e\n{work}"));
    let script = AUTOMATIC.replace(
        "    - commit: Greet everyone\n",
        &format!(
            "    - commit: Greet everyone\n    - run: {work}\n    \
             - run: touch \"$PROCESSFILE_HOME/../waits\"\n    - wait_for: /nowhere\n"
        ),
    );
    let project = counted(&script);
    project.write("lines.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    project.write(".gitignore", "build/\n");
    project.commit("Lines");
    let (engine, run) = until_waiting(&project);
    kill(engine);
    let status = project.status(&run);
    let now = status["decide_for"].as_str().unwrap();
    let cancel = ["decide", &run, "cancel", "--for", now];
    match point {
        Some(point) => {
            project.crash(&cancel, point);
        }
        None => assert_eq!(project.cli(&cancel).code, 12),
    }
    (project, run)
}

/// What the implementer did, which snapshots there are then, and what some of their files are.
type Staged<'a> = (
    &'a str,
    &'a [&'a str],
    &'a [(&'a str, &'a str, Option<&'a str>)],
);

#[test]
fn staged_content_is_kept_when_the_workspace_is_removed() {
    let cases: [Staged; 10] = [
        ("true", &[], &[]),
        // Only staged: on disk it is as committed again.
        (
            "echo staged > lines.txt; git add lines.txt\ngit show HEAD:lines.txt > lines.txt",
            &["final-staged"],
            &[("final-staged", "lines.txt", Some("staged"))],
        ),
        // Three versions.
        (
            "echo staged > lines.txt; git add lines.txt; git update-index --split-index; echo disk > lines.txt",
            &["final-files", "final-staged"],
            &[
                ("final-files", "lines.txt", Some("disk")),
                ("final-staged", "lines.txt", Some("staged")),
            ],
        ),
        // Only one of two changes in a file is staged.
        (
            "sed s/1/one/ lines.txt > new; cp new lines.txt; git add lines.txt\n\
             sed s/9/nine/ new > lines.txt; rm new",
            &["final-files", "final-staged"],
            &[
                (
                    "final-files",
                    "lines.txt",
                    Some("one\n2\n3\n4\n5\n6\n7\n8\nnine"),
                ),
                (
                    "final-staged",
                    "lines.txt",
                    Some("one\n2\n3\n4\n5\n6\n7\n8\n9"),
                ),
            ],
        ),
        // The same is not kept twice.
        (
            "echo same > lines.txt; echo same > new.txt; git add --all; echo more > more.txt",
            &["final-files"],
            &[
                ("final-files", "new.txt", Some("same")),
                ("final-files", "more.txt", Some("more")),
            ],
        ),
        // An addition that is not on disk any more, and one that Git would ignore.
        (
            "mkdir build; echo new > new.txt; echo built > build/out; echo junk > build/junk\n\
             git add --force new.txt build/out; rm new.txt; echo edited > build/out",
            &["final-files", "final-staged"],
            &[
                ("final-files", "build/out", Some("edited")),
                ("final-files", "build/junk", None),
                ("final-staged", "new.txt", Some("new")),
                ("final-staged", "build/out", Some("built")),
                ("final-staged", "build/junk", None),
            ],
        ),
        // A deletion that only the index has.
        (
            "git rm --quiet --cached lines.txt",
            &["final-staged"],
            &[("final-staged", "lines.txt", None)],
        ),
        // A merge that was not finished: the sides that are not on disk, and what else is staged. Ours is in the commit.
        (
            "git checkout --quiet --detach; echo theirs > lines.txt; git commit --quiet --all -m Theirs\n\
             theirs=$(git rev-parse HEAD); git checkout --quiet -\n\
             echo ours > lines.txt; git commit --quiet --all -m Ours\n\
             if git merge --quiet $theirs; then exit 1; fi\n\
             echo staged > new.txt; git add new.txt; rm new.txt",
            &["final-files", "final-staged-base", "final-staged-theirs"],
            &[
                (
                    "final-staged-base",
                    "lines.txt",
                    Some("1\n2\n3\n4\n5\n6\n7\n8\n9"),
                ),
                ("final-staged-base", "new.txt", Some("staged")),
                ("final-staged-theirs", "lines.txt", Some("theirs")),
            ],
        ),
        // A branch that has no commit yet.
        (
            "git checkout --quiet --orphan other; echo staged > lines.txt; git add lines.txt; echo disk > lines.txt",
            &["final-files", "final-staged"],
            &[("final-staged", "lines.txt", Some("staged"))],
        ),
        // Without an index, nothing is staged.
        ("rm \"$(git rev-parse --git-dir)/index\"", &[], &[]),
    ];
    each(cases, |(work, snapshots, contents)| {
        // The cleaning is cut off as well, before and after it was recorded.
        let first = (!snapshots.is_empty()).then_some("files-kept");
        for point in [first, Some("cleanup-recorded")] {
            let (project, run) = cancelled_after(work, point);
            for _ in 0..2 {
                assert_eq!(project.cli(&["resume", &run]).code, 12, "{work}");
            }
            assert!(!project.home().join("runs").join(&run).join("work").exists());
            let place = format!("refs/processfile/{run}/kept/");
            let names = ["for-each-ref", "--format=%(refname)", &place];
            let names = project.clone(&names).replace(&place, "");
            let files =
                |name: &&str| name.starts_with("final-files") || name.starts_with("final-staged");
            let names: Vec<_> = names.lines().filter(files).collect();
            assert_eq!(names, snapshots, "{work}");
            for (name, path, content) in contents {
                let listed =
                    project.clone(&["ls-tree", "-r", "--name-only", &format!("{place}{name}")]);
                assert_eq!(
                    listed.lines().any(|line| line == *path),
                    content.is_some(),
                    "{work}"
                );
                if let Some(content) = content {
                    let shown = project.clone(&["show", &format!("{place}{name}:{path}")]);
                    assert_eq!(&shown, content, "{work}");
                }
            }
            let text = project.cli(&["inspect", &run]).text;
            for name in snapshots {
                assert!(
                    text.contains(&format!("{name} is kept in commit")),
                    "{text}"
                );
            }
        }
    });
}

#[test]
fn workspace_that_cannot_be_examined_is_not_removed() {
    // What is damaged, and how it is repaired. Git itself does not complain about either of the logs.
    let own = "own=$(git rev-parse --git-dir)";
    let cases = [
        (
            "cp \"$own/index\" \"$own/saved\"; echo broken > \"$own/index\"",
            "mv \"$own/saved\" \"$own/index\"",
        ),
        (
            "cp \"$own/logs/HEAD\" \"$own/saved\"; echo broken > \"$own/logs/HEAD\"",
            "mv \"$own/saved\" \"$own/logs/HEAD\"",
        ),
        (
            "chmod 0 \"$own/logs/$(git symbolic-ref HEAD)\"",
            "chmod 600 \"$own/logs/$(git symbolic-ref HEAD)\"",
        ),
        // A commit that only the log knows. It is there, but cannot be read.
        (
            "git commit --quiet --allow-empty -m Lost; id=$(git rev-parse HEAD); git reset --quiet --soft HEAD~1\n\
             file=\"$own/objects/$(echo $id | cut -c 1-2)/$(echo $id | cut -c 3-)\"\n\
             echo \"$file\" > \"$own/which\"; cp \"$file\" \"$own/saved\"; chmod u+w \"$file\"; echo broken > \"$file\"",
            "cat \"$own/saved\" > \"$(cat \"$own/which\")\"",
        ),
    ];
    each(cases, |(damage, repair)| {
        let (project, run) = cancelled_after(&format!("{own}\n{damage}"), None);
        let work = project.home().join("runs").join(&run).join("work");
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 12);
        assert!(
            result.text.contains("NOT removed"),
            "{damage}: {}",
            result.text
        );
        assert!(work.exists());
        let mut shell = Command::new("sh");
        let shell = shell.current_dir(&work);
        let status = shell.args(["-c", &format!("{own}\n{repair}")]).status();
        assert!(status.unwrap().success());
        let result = project.cli(&["resume", &run]);
        assert!(
            result.text.contains("removed the workspaces"),
            "{damage}: {}",
            result.text
        );
        assert!(!work.exists());
    });
}

#[test]
fn workspace_that_cannot_be_removed_does_not_change_the_result() {
    let project = counted(AUTOMATIC);
    let old = project.main();
    // Ignored, so that the candidate is complete, and impossible to delete.
    let blocks = "sh -n greet.sh && mkdir -p build/d && touch build/d/f && chmod 500 build/d";
    project.replace("Processfile.yaml", "sh -n greet.sh", blocks);
    project.write(".gitignore", "build/\n");
    let base = project.commit("Blocks");
    let result = project.cli(&RUN);
    assert_eq!(result.code, 0, "{}", result.text);
    assert!(result.text.contains("NOT removed"), "{}", result.text);
    assert_ne!(base, old);
    assert_merged_once(&project, &base);
    let run = project.latest().unwrap();
    let place = project.home().join("runs").join(&run).join("check");
    let locked = place.join("build/d");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert!(!place.exists());
}

// The merge

fn lock(project: &Project) -> PathBuf {
    project.path(".git/index.lock")
}

/// The script of the example, in which the plan can be checked, and the candidate reviewed, once more.
fn steady() -> String {
    let twice = |script: String, turn: &str| script.replace(turn, &format!("{turn}{turn}"));
    let checked = "  - - return: { result: { CheckPlan: [] } }\n";
    let reviewed =
        "  - - return: { result: { Review: { findings: [], assessments: {}, rechecks: {} } } }\n";
    twice(twice(AUTOMATIC.into(), checked), reviewed)
}

/// Runs until the program is killed at this point of the merge.
fn cut_off(point: &str) -> (Project, String, String) {
    let project = counted(&steady());
    let old = project.main();
    project.crash(&RUN, point);
    let run = project.latest().unwrap();
    (project, old, run)
}

fn merge(project: &Project, run: &str) -> Value {
    let inspected = project.inspect(run);
    let mut events = inspected["events"].as_array().unwrap().iter().rev();
    let merge = events.find(|event| !event["content"]["Output"]["merge"].is_null());
    merge.unwrap()["content"]["Output"].clone()
}

#[test]
fn merge_that_was_cut_off_happens_exactly_once() {
    let before = [
        "merge-fetched",
        "lock-written",
        "lock-linked",
        "lock-taken",
        "merge-intended",
        "merge-moved",
        "files-updated",
        "index-written",
        "index-installed",
        "merge-ended",
    ];
    each(before.into_iter().enumerate(), |(n, point)| {
        let (project, old, run) = cut_off(point);
        let moved = project.main();
        assert_eq!(moved != old, n >= 5, "{point}");
        if point == "merge-moved" {
            assert!(
                project
                    .cli(&["report", &run])
                    .text
                    .contains("Merge: unknown")
            );
        }
        // Neither does it matter if the recovery is cut off as well.
        let again = ["lock-released", "files-updated", "attempt-ended"][n % 3];
        let mut command = project.command(&["resume", &run]);
        command.env("PROCESSFILE_FAULT", again).output().unwrap();
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{point}: {}", result.text);
        assert_merged_once(&project, &old);
        assert!(moved == old || project.main() == moved, "{point}");
        assert_launched_once(&project);
        let merge = merge(&project, &run);
        assert_eq!(merge["merge"]["checkout"], "Updated", "{point}: {merge}");
    });
}

#[test]
fn lock_is_only_removed_if_it_is_shown_to_be_ours() {
    // This one was marked, so the next process recognizes it, and says that it removed it.
    let (project, old, run) = cut_off("merge-intended");
    assert!(lock(&project).exists());
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    let removed = merge(&project, &run)["recovered"].to_string();
    assert!(removed.contains("index.lock"), "{removed}");
    assert_merged_once(&project, &old);

    // One without a mark, one of somebody else at the same place, and one that only looks like ours.
    let foreign = |project: &Project, run: &str, content: &str| {
        fs::remove_file(lock(project)).unwrap();
        fs::write(
            lock(project),
            content.replace("RUN", &format!("processfile run {run} 0")),
        )
        .unwrap();
    };
    for (point, content) in [
        ("lock-linked", ""),
        ("merge-intended", "theirs"),
        ("merge-intended", "RUN"),
    ] {
        let (project, old, run) = cut_off(point);
        foreign(&project, &run, content);
        let expected = fs::read(lock(&project)).unwrap();
        for _ in 0..2 {
            let result = project.cli(&["resume", &run]);
            assert_eq!(result.code, 10, "{}", result.text);
            let reason = project.status(&run)["reason"].to_string();
            assert!(reason.contains("make sure of that, and then remove"));
            assert!(reason.contains("index.lock"), "{reason}");
            assert_eq!(fs::read(lock(&project)).unwrap(), expected);
            assert_eq!(project.main(), old);
        }
        fs::remove_file(lock(&project)).unwrap();
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_merged_once(&project, &old);
    }

    // After the merge, such a lock only keeps the files from being updated.
    let (project, old, run) = cut_off("merge-moved");
    foreign(&project, &run, "theirs");
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_eq!(fs::read_to_string(lock(&project)).unwrap(), "theirs");
    assert_ne!(project.main(), old);
    let pending = merge(&project, &run)["merge"]["checkout"]["Pending"].to_string();
    assert!(pending.contains("index.lock"), "{pending}");
    assert_eq!(project.read("messages/greeting.txt"), "Hello\n");
}

#[test]
fn files_that_the_user_changed_meanwhile_stay_as_they_are() {
    // Before any file was updated, or after all of them were.
    for point in ["merge-moved", "files-updated"] {
        let (project, old, run) = cut_off(point);
        project.write("messages/greeting.txt", "mine\n");
        project.write("notes.txt", "also mine\n");
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{}", result.text);
        assert!(result.text.contains("NOT UPDATED"), "{}", result.text);
        assert_eq!(project.read("messages/greeting.txt"), "mine\n");
        assert_eq!(project.read("notes.txt"), "also mine\n");
        assert_eq!(project.git(&["rev-parse", "main^1"]), old);
        assert!(!lock(&project).exists());
    }
    // A file that nobody else touches does not matter.
    let (project, _, run) = cut_off("files-updated");
    project.write("notes.txt", "mine\n");
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_eq!(merge(&project, &run)["merge"]["checkout"], "Updated");
    assert_eq!(project.changes(), "?? notes.txt");
}

/// A commit on top of another one, which no branch has.
fn commit_on(project: &Project, parent: &str) -> String {
    let tree = format!("{parent}^{{tree}}");
    project.git(&["commit-tree", &tree, "-p", parent, "-m", "Newer"])
}

#[test]
fn target_that_moved_on_its_own_is_left_alone() {
    let main = "refs/heads/main";
    // Somebody was faster, and nothing of ours was merged.
    let (project, old, run) = cut_off("merge-intended");
    let newer = commit_on(&project, &old);
    project.git(&["update-ref", main, &newer]);
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert!(result.text.contains("merge: TargetMoved"));
    assert_merged_once(&project, &newer);

    // It went on after our merge. Without a log, the merge is still part of its history.
    for logged in [true, false] {
        let (project, _, run) = cut_off("merge-moved");
        let merged = project.main();
        let newer = commit_on(&project, &merged);
        if !logged {
            project.git(&["config", "core.logAllRefUpdates", "false"]);
            fs::remove_file(project.path(".git/logs/refs/heads/main")).unwrap();
        }
        project.git(&["update-ref", main, &newer]);
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_eq!(project.main(), newer);
        let output = merge(&project, &run);
        assert_eq!(output["merge"]["new"], merged);
        let pending = output["merge"]["checkout"]["Pending"].to_string();
        assert!(pending.contains("no longer at the merge"), "{pending}");
    }

    // Somebody has undone our merge. It happened nevertheless, and is not repeated.
    let (project, old, run) = cut_off("merge-moved");
    project.git(&["update-ref", main, &old]);
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_eq!(project.main(), old);
}

/// Ways to have no log of what happened to the target.
#[derive(Clone, Copy, Debug)]
enum Log {
    Kept,
    /// Git never wrote one.
    Off,
    Deleted,
    Expired,
}

/// Like `cut_off`, with this log.
fn cut_off_without(log: Log, point: &str) -> (Project, String, String) {
    let project = counted(&steady());
    if matches!(log, Log::Off) {
        project.git(&["config", "core.logAllRefUpdates", "false"]);
        fs::remove_dir_all(project.path(".git/logs")).unwrap();
    }
    let old = project.main();
    project.crash(&RUN, point);
    match log {
        Log::Kept | Log::Off => {}
        Log::Deleted => fs::remove_dir_all(project.path(".git/logs")).unwrap(),
        Log::Expired => {
            project.git(&[
                "reflog",
                "expire",
                "--expire=now",
                "--expire-unreachable=now",
                "--all",
            ]);
        }
    }
    let run = project.latest().unwrap();
    (project, old, run)
}

const LOGS: [Log; 4] = [Log::Kept, Log::Off, Log::Deleted, Log::Expired];

#[test]
fn merge_that_somebody_has_undone_is_not_repeated() {
    // The recovery itself may be cut off as well, at any point, and more than once.
    let again: [&[&str]; 5] = [
        &[],
        &["merge-found"],
        &["merge-found", "merge-settled", "merge-ended"],
        &["merge-settled", "attempt-ended", "merge-ended"],
        &["witness-removed", "witness-removed", "witness-removed"],
    ];
    each(LOGS.into_iter().enumerate(), |(n, log)| {
        // The branch and the witnesses are all that is left, or the settled merge is.
        for (point, again) in [
            ("merge-moved", again[n]),
            ("merge-moved", again[4 - n]),
            ("merge-settled", again[(n + 1) % 5]),
            ("merge-ended", again[(n + 2) % 5]),
        ] {
            let (project, old, run) = cut_off_without(log, point);
            assert_ne!(project.main(), old);
            project.git(&["update-ref", "refs/heads/main", &old]);
            for point in again {
                let mut command = project.command(&["resume", &run]);
                command.env("PROCESSFILE_FAULT", point).output().unwrap();
            }
            let result = project.cli(&["resume", &run]);
            assert_eq!(result.code, 0, "{log:?} {point}: {}", result.text);
            assert_eq!(project.main(), old, "{log:?} {point}: merged again");
            let status = project.status(&run);
            assert_eq!(status["state"], "completed");
            // What happened since is told apart from the merge.
            let text = project.cli(&["status", &run]).text;
            assert!(text.contains("Merged"), "{text}");
            assert!(
                text.contains("does not contain the merge any more"),
                "{text}"
            );
            assert_eq!(
                project.read("messages/greeting.txt") == "Hello\n",
                point == "merge-moved"
            );
            let references = project.git(&["for-each-ref", "--format=%(refname)"]);
            assert_eq!(references, "refs/heads/main");
        }
    });
}

#[test]
fn merge_without_a_log_happens_exactly_once() {
    each(LOGS, |log| {
        let (project, old, run) = cut_off_without(log, "merge-intended");
        assert_eq!(project.main(), old);
        assert_eq!(project.cli(&["resume", &run]).code, 0);
        assert_merged_once(&project, &old);
        // Somebody else was faster.
        let (project, old, run) = cut_off_without(log, "merge-intended");
        let newer = commit_on(&project, &old);
        project.git(&["update-ref", "refs/heads/main", &newer]);
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{}", result.text);
        assert!(result.text.contains("merge: TargetMoved"));
        assert_merged_once(&project, &newer);
        // Undone after the run was cancelled, but before anybody looked.
        let (project, old, run) = cut_off_without(log, "merge-moved");
        project.git(&["update-ref", "refs/heads/main", &old]);
        project.decide(&run, "cancel", 0);
        assert_eq!(project.status(&run)["state"], "completed");
        assert_eq!(project.main(), old);
    });
}

/// A merge in which Git itself was killed, right before or after it moved the target. Then the target was moved to
/// `elsewhere`, or back.
fn cut_off_in_git(before: bool, elsewhere: bool) -> (Project, String, String) {
    let (project, old, run) = cut_off_without(Log::Kept, "merge-moved");
    project.git(&["update-ref", "-d", &format!("refs/processfile/{run}/moved")]);
    let target = match elsewhere {
        true => commit_on(&project, &old),
        false => old.clone(),
    };
    if before {
        // What Git leaves then. Its log is written already, and claims the opposite.
        fs::write(project.path(".git/refs/heads/main"), format!("{target}\n")).unwrap();
    } else {
        project.git(&["update-ref", "refs/heads/main", &target]);
    }
    assert_eq!(project.main(), target);
    assert_eq!(project.cli(&["resume", &run]).code, 11);
    (project, old, run)
}

#[test]
fn merge_that_cannot_be_established_is_left_to_a_person() {
    let cases = [(true, false), (false, false), (true, true), (false, true)];
    each(cases, |(before, elsewhere)| {
        let start = || cut_off_in_git(before, elsewhere);
        let (project, _, run) = start();
        let report = project.cli(&["report", &run]).text;
        assert!(report.contains("Merge: unknown") && !report.contains("Merge: not merged"));
        let target = project.main();
        let status = project.status(&run);
        let reason = status["reason"].to_string();
        assert!(reason.contains("unknown whether"), "{reason}");
        assert!(reason.contains("not-merged"), "{reason}");
        // Looking again changes nothing, and even cancelling needs to know first.
        project.decide(&run, "retry", 11);
        project.decide(&run, "cancel", 11);
        assert_eq!(project.main(), target);
        // Whoever knows that it did not happen can stop the run with that.
        project.decide(&run, "not-merged", 12);
        assert!(
            project
                .cli(&["report", &run])
                .text
                .contains("Merge: not merged")
        );
        assert_eq!(project.main(), target);

        // It happened, and somebody has undone it. The word may be recorded without anybody acting on it.
        let (project, _, run) = start();
        let target = project.main();
        let now = project.status(&run)["decide_for"].clone();
        let merged = ["decide", &run, "merged", "--for", now.as_str().unwrap()];
        project.crash(&merged, "merge-settled");
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{}", result.text);
        assert_eq!(project.main(), target);
        assert!(result.text.contains("does not contain the merge any more"));

        // It did not happen, so it is done now, unless somebody was faster.
        let (project, old, run) = start();
        let target = project.main();
        let now = project.status(&run)["decide_for"].clone();
        let not_merged = ["decide", &run, "not-merged", "--for", now.as_str().unwrap()];
        project.crash(&not_merged, "witness-removed");
        let result = project.cli(&["resume", &run]);
        assert_eq!(result.code, 0, "{}", result.text);
        assert_eq!(result.text.contains("merge: TargetMoved"), elsewhere);
        assert_merged_once(&project, if elsewhere { &target } else { &old });
    });

    // What can be seen counts more than what a person says.
    let (project, _, run) = cut_off_in_git(false, true);
    let merged = project.git(&["rev-parse", &format!("refs/processfile/{run}/moving")]);
    project.git(&["update-ref", "refs/heads/main", &merged]);
    let text = project.decide(&run, "not-merged", 0);
    assert!(text.contains("Merged"), "{text}");
    assert_eq!(merge(&project, &run)["merge"]["checkout"], "Updated");
}

/// Nobody is asked to allow another refresh for a target that is gone.
#[test]
fn target_that_is_deleted_after_an_unclear_merge_pauses_the_run() {
    let project = counted(&steady());
    let limits = "version: 1\nlimits: { refreshes: 0 }";
    project.replace("Processfile.yaml", "version: 1", limits);
    let old = project.commit("Limits");
    // Git was killed, and somebody has moved the target back.
    project.crash(&RUN, "merge-moved");
    let run = project.latest().unwrap();
    project.git(&["update-ref", "-d", &format!("refs/processfile/{run}/moved")]);
    project.git(&["update-ref", "refs/heads/main", &old]);
    assert_eq!(project.cli(&["resume", &run]).code, 11);
    project.git(&["checkout", "--quiet", "--detach"]);
    project.git(&["branch", "--quiet", "-D", "main"]);
    project.decide(&run, "not-merged", 10);
    let reason = project.status(&run)["reason"].to_string();
    assert!(reason.contains("does not exist any more"), "{reason}");
    project.git(&["checkout", "--quiet", "-b", "main", &old]);
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_merged_once(&project, &old);
}

/// Git moves references that are files one after the other, in the order in which it is told to, so it can be killed in
/// between. Its order decides what the witnesses are worth.
#[test]
fn git_that_is_killed_within_the_merge_never_leaves_a_wrong_answer() {
    each([0, 1, 2, 3], |moved| {
        let project = counted(AUTOMATIC);
        let old = project.main();
        let killed = format!("head -n {moved} | \"$real\" update-ref --stdin; kill -9 $PPID $$");
        let mut engine = with_own_git(&project, "update-ref -m", &killed);
        assert!(!engine.wait().unwrap().success());
        let run = project.latest().unwrap();
        assert_eq!(project.main() != old, moved >= 2);
        let result = project.cli(&["resume", &run]);
        if moved == 1 {
            assert_eq!(result.code, 11, "{}", result.text);
            assert_eq!(project.main(), old);
            project.decide(&run, "not-merged", 0);
        } else {
            assert_eq!(result.code, 0, "{}", result.text);
        }
        assert_merged_once(&project, &old);
    });
}

/// The transaction that merges outlives a program that is killed. Until it has ended, nobody can work on the run.
#[test]
fn merge_that_git_is_still_at_work_on_is_waited_for() {
    let project = counted(AUTOMATIC);
    let old = project.main();
    let engine = with_slow_git(&project, "update-ref -m");
    kill(engine);
    let run = project.latest().unwrap();
    assert_eq!(project.main(), old);
    for command in [
        &["resume", &run][..],
        &["resume", &run, "--ignore-group", "1"],
    ] {
        let result = project.cli(command);
        assert_eq!(result.code, 2, "{}", result.text);
    }
    let_go(&project);
    until("the end of git", || {
        project.status(&run)["process_works_on_it"] == false
    });
    assert_ne!(project.main(), old);
    assert_eq!(project.cli(&["resume", &run]).code, 0);
    assert_merged_once(&project, &old);
}

#[test]
fn cancelled_merge_is_not_carried_out_later() {
    let (project, old, run) = cut_off("merge-intended");
    project.decide(&run, "cancel", 12);
    assert_eq!(project.main(), old);
    assert_eq!(project.changes(), "");
    assert!(!lock(&project).exists());
    // What has happened already is completed instead.
    let (project, old, run) = cut_off("merge-moved");
    project.decide(&run, "cancel", 0);
    assert_eq!(project.status(&run)["state"], "completed");
    assert_merged_once(&project, &old);
}

// Every point

/// An implementer that commits nothing, and a finding that only the arbiter can settle. Every turn can be
/// repeated.
fn eventful() -> Project {
    let evidence = "[{ File: { path: greet.sh, lines: [1, 1] } }]";
    let stages = [
        (
            "plan",
            "return: { result: { Plan: { content: Do it., assumptions: [] } } }".to_string(),
        ),
        ("check_plan", "return: { result: { CheckPlan: [] } }".into()),
        (
            "implement",
            "write: { path: messages/greeting.txt, content: \"Hello, everyone\\n\" }\n    \
             - return: { summary: Done. }"
                .into(),
        ),
        (
            "review",
            "return: { result: { Review: { assessments: {}, rechecks: {}, findings: [{ follow_up: { when: Later, action: Shorten }, finding: \
             { kind: Ordinary, severity: High, summary: Too long }, relation: New }] } } }"
                .into(),
        ),
        (
            "challenge",
            format!(
                "return: {{ result: {{ Challenge: {{ \"1\": {{ conclusion: Uncertain, evidence: {evidence} }} }} }} }}"
            ),
        ),
        (
            "arbitrate",
            format!(
                "return: {{ result: {{ Arbitrate: {{ \"1\": {{ answer: {{ conclusion: Refuted, evidence: \
                 {evidence} }}, choice: Proceed, judgment: {{ question: Is it?, selected: Nobody minds, confidence: High, \
                 lasting_consequences: false }} }} }} }} }}"
            ),
        ),
    ];
    let script =
        stages.map(|(stage, turn)| format!("{stage}:\n{}", format!("  - - {turn}\n").repeat(6)));
    counted(&script.concat())
}

#[test]
fn run_that_is_killed_at_any_point_ends_like_one_that_is_not() {
    let project = eventful();
    let run = project.run(0);
    let expected = completed(&project, &run);
    assert_eq!(expected.len(), 9, "{expected:?}");
    let (next, points) = (AtomicU32::new(1), AtomicU32::new(0));
    each(0..8, |_| {
        loop {
            let point = next.fetch_add(1, Ordering::SeqCst);
            let project = eventful();
            let old = project.main();
            let mut command = project.command(&RUN);
            let command = command.env("PROCESSFILE_FAULT", format!("#{point}"));
            let output = command.output().unwrap();
            if output.status.signal() != Some(9) {
                // There are no more points. If it paused instead, its status says why.
                let said = [output.stdout, output.stderr].concat();
                let said = String::from_utf8_lossy(&said);
                assert_eq!(output.status.code(), Some(0), "{said}");
                return;
            }
            points.fetch_add(1, Ordering::SeqCst);
            let run = project.latest().unwrap();
            // The recovery is killed as well, twice, at some point.
            let again = [format!("#{}", point % 5 + 1), format!("#{}", point % 7 + 1)];
            recover(&project, &run, &again[..point as usize % 3], 0);

            let killed = String::from_utf8_lossy(&output.stderr);
            assert_eq!(completed(&project, &run), expected, "{killed}");
            assert_merged_once(&project, &old);
            assert_launched_once(&project);
            let state = project.inspect(&run)["run"].clone();
            assert_eq!(state["findings"]["1"]["disposition"], "Rejected");
            let store = Store::open(&project.home()).unwrap();
            store.replay(&run).unwrap();
            assert_eq!(store.inspect_artifacts().unwrap().flawed, []);
        }
    });
    let points = points.into_inner();
    assert!(points > 60, "{points}");
}

#[test]
fn upgrade_and_correction_commit_separately() {
    let p = Project::new(AUTOMATIC);
    let id = p.run(0);
    assert_eq!(p.cli(&["defect", "add", &id, "--message", "first"]).code, 0);
    p.published();
    let before = p.dump();
    let update = [
        "defect",
        "update",
        &id,
        "1",
        "--message",
        "second",
        "--severity",
        "high",
    ];
    p.crash(&update, "upgrade-made");
    assert_eq!(p.dump(), before);
    p.read_published();
    p.crash(&update, "upgrade-committed");
    let upgraded = p.dump();
    assert_eq!(
        upgraded["user_version"][0][0],
        rusqlite::types::Value::Integer(7)
    );
    assert!(upgraded["corrections"].is_empty());
    assert_eq!(upgraded["defects"], before["defects"]);
    p.crash(&update, "correction-recorded");
    assert_eq!(p.dump(), upgraded);
    assert_eq!(p.cli(&update).code, 0);
    assert_eq!(p.dump()["corrections"].len(), 1);
    let d = &p.inspect(&id)["defects"][0];
    assert_eq!(d["message"], "second");
    assert_eq!(d["severity"], "High");
}

#[test]
fn upgrade_and_feedback_commit_separately() {
    let p = Project::new(&cli::assumption());
    let id = p.run(0);
    cli::ok(&p, &["defect", "add", &id, "--message", "first"]);
    cli::ok(&p, &["defect", "update", &id, "1", "--message", "second"]);
    p.before_feedback();
    let before = p.dump();
    let args = ["decisions", "feedback", &id, "1", "agree"];
    p.crash(&args, "upgrade-made");
    assert_eq!(p.dump(), before);
    p.read_earlier(6);
    p.crash(&args, "upgrade-committed");
    let upgraded = p.dump();
    assert_eq!(
        upgraded["user_version"][0][0],
        rusqlite::types::Value::Integer(7)
    );
    assert!(upgraded["feedback"].is_empty());
    for (table, rows) in before {
        if !matches!(table.as_str(), "user_version" | "sqlite_schema") {
            assert_eq!(upgraded[&table], rows);
        }
    }
    p.crash(&args, "feedback-recorded");
    assert_eq!(p.dump(), upgraded);
    cli::ok(&p, &args);
    assert_eq!(p.dump()["feedback"].len(), 1);
    assert_eq!(p.inspect(&id)["feedback"][0]["number"], 1);
}
