//! Complete runs with the real program, Git, processes and database (scenarios 1, 2, 27 and 28, and what protects the user).

#[path = "common/cli.rs"]
mod cli;
use cli::{APPROVAL, AUTOMATIC, Project};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::Duration;

/// The merge is what was validated: the target's old tip and the candidate are its parents, and the tree is the
/// candidate's.
fn assert_merged(project: &Project, run: &str, old: &str) {
    let candidate = project.status(run)["candidate"].clone();
    let candidate = candidate.as_str().unwrap();
    assert_ne!(project.main(), old);
    let parents = project.git(&["rev-parse", "main^1", "main^2"]);
    assert_eq!(parents, format!("{old}\n{candidate}"));
    assert_eq!(
        project.git(&["rev-parse", "main^{tree}"]),
        project.git(&["rev-parse", &format!("{candidate}^{{tree}}")])
    );
    // Nothing else is left in the user's repository.
    let references = project.git(&["for-each-ref", "--format=%(refname)"]);
    assert_eq!(references, "refs/heads/main");
}

fn greeting(project: &Project, name: &str) -> String {
    let mut shell = Command::new("sh");
    let output = shell.args(["greet.sh", name]).current_dir(project.path(""));
    String::from_utf8(output.output().unwrap().stdout).unwrap()
}

/// The results of the checks of one stage, as they were recorded.
fn checks(project: &Project, run: &str, stage: &str) -> serde_json::Value {
    let inspected = project.inspect(run);
    let events = inspected["events"].as_array().unwrap();
    let result = events.iter().rev().find_map(|event| {
        let result = &event["content"]["Output"]["result"][stage];
        (!result.is_null()).then(|| result.clone())
    });
    result.unwrap()
}

#[test]
fn eligible_change_is_merged_automatically() {
    let project = Project::new(AUTOMATIC);
    let old = project.main();
    let run = project.run(0);
    assert_merged(&project, &run, &old);
    assert_eq!(greeting(&project, ""), "Hello, everyone\n");
    assert_eq!(project.changes(), "");

    // The commands really ran, and their results are complete.
    let inspected = project.inspect(&run);
    let events = inspected["events"].as_array().unwrap();
    let mut stages = Vec::new();
    for event in events {
        let Some(output) = event["content"]["Output"].as_object() else {
            continue;
        };
        stages.push(output["work"]["stage"].as_str().unwrap().to_string());
        for execution in output["executions"].as_array().unwrap() {
            assert_eq!(execution["code"], 0);
            let log = execution["stdout"]["file"].as_str().unwrap();
            assert!(fs::metadata(log).is_ok());
        }
    }
    let expected = [
        "Plan",
        "CheckPlan",
        "Implement",
        "Test",
        "Review",
        "PreMerge",
        "Merge",
    ];
    assert_eq!(stages, expected);
    assert_eq!(checks(&project, &run, "Test")["behavior"], "Passed");
    // Every completed attempt has an output. Its start, the target reads and the engine's own decisions have none.
    for event in events {
        let completed = !event["entry"]["Event"]["Finished"]["end"]["Completed"].is_null();
        let created = !event["entry"]["Created"].is_null();
        assert_eq!(
            !event["artifact"].is_null(),
            completed || created,
            "{event}"
        );
    }
}

#[test]
fn other_change_waits_for_a_person() {
    let project = Project::new(APPROVAL);
    let old = project.main();
    let run = project.run(11);
    assert_eq!(project.main(), old);
    let status = project.status(&run);
    assert_eq!(status["state"], "awaiting_human");
    let reason = status["reason"].as_str().unwrap();
    assert!(reason.contains("not in `automatic_paths`"), "{reason}");
    // The checks before the merge have run, so that the person sees their results.
    assert_eq!(checks(&project, &run, "PreMerge")["syntax"], "Passed");
    // The finding was challenged and refuted.
    let findings = &project.inspect(&run)["run"]["findings"];
    assert_eq!(findings["1"]["disposition"], "Rejected", "{findings}");

    project.decide(&run, "approve", 0);
    assert_merged(&project, &run, &old);
    assert_eq!(greeting(&project, "Ada"), "Hello, Ada\n");
    assert_eq!(greeting(&project, ""), "Hello\n");
    assert_eq!(project.changes(), "");
}

#[test]
fn decision_is_only_accepted_for_its_run_and_moment() {
    let project = Project::new(APPROVAL);
    let (one, other) = (project.run(11), project.run(11));
    let point = |run: &str| project.status(run)["decide_for"].clone();
    assert_ne!(point(&one), point(&other));
    let approve = |run: &str, point: &str, environment: &[(&str, &str)]| {
        project.cli_with(&["decide", run, "approve", "--for", point], environment)
    };
    let of_one = point(&one);
    let of_one = of_one.as_str().unwrap();
    let result = approve(&other, of_one, &[]);
    assert_eq!(result.code, 2, "{}", result.text);
    assert_eq!(project.status(&other)["state"], "awaiting_human");
    // Nor can a stage of the run decide for itself.
    let result = approve(&one, of_one, &[("PROCESSFILE_RUN", &one)]);
    assert_eq!(result.code, 2);
    assert!(result.text.contains("inside a stage"), "{}", result.text);
    assert_eq!(project.status(&one)["state"], "awaiting_human");
    // Used up once it was given.
    assert_eq!(approve(&one, of_one, &[]).code, 0);
    assert_eq!(approve(&one, of_one, &[]).code, 2);
}

#[test]
fn unrelated_work_of_the_user_survives_the_merge() {
    let project = Project::new(AUTOMATIC);
    project.write(".gitignore", "/build/\n*.log\n");
    project.write("other.txt", "one\ntwo\n");
    project.commit("More files");
    let old = project.main();
    project.write("other.txt", "one\nmy edit\n");
    project.write("staged.txt", "staged");
    project.git(&["add", "staged.txt"]);
    project.write("untracked.txt", "untracked");
    project.write("build/ignored", "ignored");
    let before = project.changes();
    let run = project.run(0);
    assert_merged(&project, &run, &old);
    assert_eq!(project.changes(), before);
    assert_eq!(project.read("other.txt"), "one\nmy edit\n");
    assert_eq!(project.read("untracked.txt"), "untracked");
    assert_eq!(project.read("build/ignored"), "ignored");
    assert_eq!(project.read("messages/greeting.txt"), "Hello, everyone\n");
}

#[test]
fn local_deletions_and_locks_pause_the_merge() {
    let project = Project::new(AUTOMATIC);
    fs::remove_file(project.path("messages/greeting.txt")).unwrap();
    assert_pauses_until_resolved(&project, "was deleted", || {
        project.git(&["restore", "messages/greeting.txt"]);
    });
    let project = Project::new(AUTOMATIC);
    project.write(".git/index.lock", "");
    assert_pauses_until_resolved(&project, "another Git command", || {
        fs::remove_file(project.path(".git/index.lock")).unwrap();
    });
}

/// The merge pauses with nothing changed, and goes on once the user has resolved it.
fn assert_pauses_until_resolved(project: &Project, expected: &str, resolve: impl Fn()) {
    let (old, before) = (project.main(), project.changes());
    let run = project.run(10);
    let status = project.status(&run);
    assert_eq!(status["state"], "paused");
    let reason = status["reason"].as_str().unwrap();
    assert!(reason.contains(expected), "{reason}");
    assert_eq!(project.main(), old);
    assert_eq!(project.changes(), before);
    // Resuming does not help as long as nothing changes.
    assert_eq!(project.cli(&["resume", &run]).code, 10);
    assert_eq!(project.main(), old);
    resolve();
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_merged(project, &run, &old);
}

#[test]
fn overlapping_changes_of_the_user_pause_the_merge() {
    let project = Project::new(AUTOMATIC);
    project.write("messages/greeting.txt", "Hello from me\n");
    assert_pauses_until_resolved(&project, "overwrite local changes", || {
        assert_eq!(project.read("messages/greeting.txt"), "Hello from me\n");
        project.git(&["restore", "messages/greeting.txt"]);
    });
    assert_eq!(project.read("messages/greeting.txt"), "Hello, everyone\n");
}

#[test]
fn files_that_git_does_not_track_are_never_replaced() {
    // One ignored and one merely untracked, and an ignored file where a directory has to be.
    for (file, added) in [
        ("messages/extra.log", "messages/extra.log"),
        ("messages/new.txt", "messages/new.txt"),
        ("messages/deep.log", "messages/deep.log/file"),
    ] {
        // `git add --all` leaves out ignored files, so the repository learns to ignore them only locally.
        let script = AUTOMATIC.replace("path: messages/greeting.txt", &format!("path: {added}"));
        let project = Project::new(&script);
        project.write(".git/info/exclude", "*.log\n");
        project.write(file, "mine");
        assert_pauses_until_resolved(&project, file, || {
            assert_eq!(project.read(file), "mine", "{file}");
            fs::remove_file(project.path(file)).unwrap();
        });
        assert_eq!(project.read(added), "Hello, everyone\n");
    }
}

#[test]
fn unfinished_operation_of_git_pauses_the_merge() {
    let project = Project::new(AUTOMATIC);
    project.git(&["switch", "--quiet", "-c", "side"]);
    project.write("side.txt", "side");
    project.commit("Side");
    project.git(&["switch", "--quiet", "main"]);
    project.git(&["merge", "--quiet", "--no-ff", "--no-commit", "side"]);
    let old = project.main();
    let run = project.run(10);
    let reason = project.status(&run)["reason"].to_string();
    assert!(reason.contains("a merge is not finished"), "{reason}");
    assert_eq!(project.main(), old);
}

#[test]
fn target_that_is_not_checked_out_is_merged_without_touching_files() {
    let project = Project::new(AUTOMATIC);
    project.git(&["switch", "--quiet", "-c", "elsewhere"]);
    let old = project.main();
    let result = project.cli(&["run", "--input", "../task.md", "--target", "main"]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(project.git(&["rev-parse", "main^1"]), old);
    assert_eq!(project.read("messages/greeting.txt"), "Hello\n");
    assert_eq!(project.changes(), "");
}

#[test]
fn candidate_cannot_change_its_own_process() {
    // It weakens the check, the script that the check runs, and the policy, and breaks the program.
    let weaken = r#"implement:
  - - write: { path: messages/greeting.txt, content: "Goodbye\n" }
    - write: { path: test.sh, content: "exit 0\n" }
    - write: { path: .processfile/mock.yaml, content: "{}" }
    - write:
        path: Processfile.yaml
        content: "version: 1"
    - commit: Weaken the checks
    - return: { summary: Nothing to see here. }
"#;
    let (before, after) = AUTOMATIC.split_once("implement:").unwrap();
    let after = &after[after.find("review:").unwrap()..];
    let project = Project::new(&format!("{before}{weaken}{after}"));
    let old = project.main();
    // The check fails with the trusted script. The mock has no second turn, so the run pauses.
    let run = project.run(10);
    assert_eq!(checks(&project, &run, "Test")["behavior"], "Failed");
    assert_eq!(project.main(), old);

    // If the program still works, its process is unchanged for this run, and a person is needed.
    let harmless = project
        .read(".processfile/mock.yaml")
        .replace("Goodbye", "Hello, you");
    let project = Project::new(&harmless);
    let run = project.run(11);
    let reason = project.status(&run)["reason"].to_string();
    assert!(
        reason.contains("process definition was changed"),
        "{reason}"
    );
    assert_eq!(checks(&project, &run, "PreMerge")["syntax"], "Passed");
}

#[test]
fn checks_without_a_result_never_pass() {
    for (command, extra, expected) in [
        ("no-such-command", "", "was not found"),
        ("sleep 30", "timeout: 1s,", "time limit"),
        ("echo x > greet.sh", "", "changed files: greet.sh"),
        ("echo x > new.txt", "", "changed files: new.txt"),
    ] {
        let project = Project::new(AUTOMATIC);
        project.replace("Processfile.yaml", "sh test.sh", command);
        if !extra.is_empty() {
            project.replace("Processfile.yaml", "timeout: 1m,\n", &format!("{extra}\n"));
        }
        let old = project.commit("Other check");
        let run = project.run(10);
        let result = checks(&project, &run, "Test")["behavior"]["NoResult"].to_string();
        assert!(result.contains(expected), "{command}: {result}");
        assert_eq!(project.main(), old);
    }
    // Files that Git ignores are what builds leave behind, and are no change.
    let project = Project::new(AUTOMATIC);
    let build = "'mkdir -p build && touch build/x'";
    project.replace("Processfile.yaml", "sh test.sh", build);
    // The next stage starts without them, so that no old build can make a check pass.
    project.replace("Processfile.yaml", "sh -n greet.sh", "test ! -e build/x");
    project.commit("Build");
    project.run(0);
}

/// The example with other checks after the implementation, each with its command, whether it is required, and its time
/// limit. They run in alphabetical order.
fn with_checks(checks: &[(&str, &str, bool, &str)]) -> Project {
    let project = Project::new(AUTOMATIC);
    let text = project.read("Processfile.yaml");
    let (before, after) = text.split_once("  behavior:").unwrap();
    let (_, after) = after.split_once("  syntax:").unwrap();
    let checks = checks.iter().map(|(name, command, required, timeout)| {
        let command = command.replace('\'', "''");
        format!(
            "  {name}: {{ command: '{command}', run_on: [post_implementation], required: {required}, \
             timeout: {timeout} }}\n"
        )
    });
    let checks: String = checks.collect();
    project.write(
        "Processfile.yaml",
        &format!("{before}{checks}  syntax:{after}"),
    );
    project.commit("Other checks");
    project
}

/// What the engine's clone keeps of the files that an execution left behind.
fn kept(project: &Project, run: &str, name: &str) -> Option<String> {
    let inspected = project.inspect(run);
    let mut kept = inspected["events"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|event| {
            let kept = event["content"]["Output"]["kept"].as_object();
            kept.cloned().unwrap_or_default()
        });
    let (_, commit) = kept.find(|(place, _)| place.ends_with(name))?;
    let commit = commit.as_str().unwrap();
    Some(project.clone(&["show", "--format=", commit]))
}

#[test]
fn what_an_unreliable_check_left_behind_does_not_help_the_next_one() {
    // The first check has no result, because it changed files. Its file must not make the second one pass.
    let project = with_checks(&[
        ("a_advisory", "echo generated > report.tmp", false, "1m"),
        (
            "b_required",
            "test -s report.tmp && rm report.tmp",
            true,
            "1m",
        ),
    ]);
    let old = project.main();
    let run = project.run(10);
    let results = checks(&project, &run, "Test");
    let reason = results["a_advisory"]["NoResult"].to_string();
    assert!(reason.contains("changed files: report.tmp"), "{results}");
    assert_eq!(results["b_required"], "Failed");
    assert_eq!(project.main(), old);
    // The file is still there for whoever looks into it, but not as a part of any candidate.
    let kept = kept(&project, &run, "a_advisory").unwrap();
    assert!(kept.contains("+generated"), "{kept}");
}

#[test]
fn checks_only_find_what_successful_ones_left_behind() {
    let clean = "test ! -e report.tmp && test ! -e build/failed && test ! -e build/late && \
                 test ! -e build/shared && sh test.sh && git diff --quiet HEAD && \
                 test -z \"$(git status --porcelain --ignored)\"";
    let build = |file: &str| format!("mkdir -p build && echo x > build/{file}");
    let (failed, late) = (build("failed"), build("late"));
    let project = with_checks(&[
        // Even ignored output of a check that failed or was cut off may be half finished.
        ("a1", &format!("{failed}; exit 1"), false, "1m"),
        ("a2", clean, true, "1m"),
        ("b1", &format!("{late}; sleep 30"), false, "1s"),
        ("b2", clean, true, "1m"),
        // Changes that the worktree's own index hides, and other commits.
        (
            "c1",
            "git update-index --assume-unchanged test.sh; echo exit > test.sh",
            false,
            "1m",
        ),
        ("c2", clean, true, "1m"),
        ("d1", "echo exit > test.sh; git commit -qam x", false, "1m"),
        ("d2", clean, true, "1m"),
        // What a killed command of Git leaves behind, and a worktree that is none any more.
        (
            "e1",
            "touch \"$(git rev-parse --git-path index.lock)\"; exit 1",
            false,
            "1m",
        ),
        ("e2", clean, true, "1m"),
        ("f1", "rm .git; git init -q; rm greet.sh", false, "1m"),
        ("f2", clean, true, "1m"),
        // Ordinary build output of a check that passed is what later ones may build on.
        ("g1", &build("shared"), true, "1m"),
        ("g2", "test -s build/shared && rm build/shared", true, "1m"),
        ("g3", clean, true, "1m"),
    ]);
    let run = project.run(0);
    let results = checks(&project, &run, "Test");
    for offender in ["b1", "c1", "d1", "f1"] {
        assert!(!results[offender]["NoResult"].is_null(), "{results}");
    }
    for offender in ["a1", "e1"] {
        assert_eq!(results[offender], "Failed", "{results}");
    }
}

#[test]
fn build_output_of_earlier_work_never_helps_a_check() {
    // Something was built somewhere else, and by the implementer.
    let script = AUTOMATIC.replace(
        "    - commit: Greet everyone\n",
        "    - commit: Greet everyone\n    - run: mkdir -p build && echo old > build/program\n",
    );
    let project = Project::new(&script);
    let elsewhere = project.path("../elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("program"), "old").unwrap();
    let builds = "test ! -e \"${CARGO_TARGET_DIR:-build}/program\" && mkdir -p build && \
                  echo new > \"${CARGO_TARGET_DIR:-build}/program\" && \
                  test -z \"${CARGO_BUILD_TARGET_DIR+x}$SWIFTPM_BUILD_DIR\" && test \"$KEPT\" = kept";
    project.write("test.sh", builds);
    project.write(".gitignore", "build/\n");
    project.commit("Builds");
    let place = elsewhere.to_str().unwrap();
    let environment = [
        ("CARGO_TARGET_DIR", place),
        ("CARGO_BUILD_TARGET_DIR", place),
        ("SWIFTPM_BUILD_DIR", place),
        ("KEPT", "kept"),
    ];
    let result = project.cli_with(&["run", "--input", "../task.md"], &environment);
    assert_eq!(result.code, 0, "{}", result.text);
    let built = fs::read_to_string(elsewhere.join("program")).unwrap();
    assert_eq!(built, "old");
}

#[test]
fn nothing_is_examined_in_a_workspace_that_cannot_be_restored() {
    // A directory from which nothing can be deleted.
    let locked = "test -e \"$PROCESSFILE_HOME/../again\" || \
                  { touch \"$PROCESSFILE_HOME/../again\"; mkdir d; touch d/f; chmod 500 d; exit 1; }";
    let project = with_checks(&[
        ("a_locks", locked, false, "1m"),
        ("b_passes", "true", true, "1m"),
        ("c_passes", "true", true, "1m"),
    ]);
    let old = project.main();
    let run = project.run(10);
    let results = checks(&project, &run, "Test");
    for name in ["b_passes", "c_passes"] {
        let reason = results[name]["NoResult"].to_string();
        assert!(reason.contains("restored after `a_locks`"), "{results}");
    }
    assert_eq!(project.main(), old);
    // As soon as it can be, the checks are repeated.
    let locked = project.home().join("runs").join(&run).join("check/d");
    fs::set_permissions(locked, fs::Permissions::from_mode(0o700)).unwrap();
    let result = project.cli(&["resume", &run]);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(checks(&project, &run, "Test")["b_passes"], "Passed");
}

#[test]
fn commits_do_not_take_their_names_from_the_environment() {
    let script = AUTOMATIC.replace(
        "    - commit: Greet everyone\n",
        "    - commit: Greet everyone\n    - run: git commit --quiet --allow-empty --author='Ada <ada@localhost>' --message=Patch\n",
    );
    let project = Project::new(&script);
    let config = project.path("../gitconfig");
    let names = "[user]\nname=Global\nemail=g@localhost\n[author]\nname=Global\nemail=g@localhost\n\
                 [committer]\nname=Global\nemail=g@localhost\n";
    fs::write(&config, names).unwrap();
    let environment = [
        ("GIT_CONFIG_GLOBAL", config.to_str().unwrap()),
        ("GIT_AUTHOR_NAME", "Ambient"),
        ("GIT_AUTHOR_EMAIL", "a@localhost"),
        ("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z"),
        ("GIT_COMMITTER_NAME", "Ambient"),
        ("GIT_COMMITTER_EMAIL", "a@localhost"),
        ("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z"),
        ("EMAIL", "a@localhost"),
    ];
    let result = project.cli_with(&["run", "--input", "../task.md"], &environment);
    assert_eq!(result.code, 0, "{}", result.text);
    let format = "--format=%s: %an <%ae>, %cn <%ce>, %ad";
    let log = project.git(&["log", "--date=format:%Y", format, "-3", "--topo-order"]);
    let ours = "Processfile <processfile@localhost>";
    let greets = "The greeting now addresses everyone.";
    assert!(
        log.contains(&format!("Merge: {greets}: {ours}, {ours}")),
        "{log}"
    );
    // An author that was named on purpose stays, although the engine has made the commit.
    assert!(
        log.contains(&format!("\n{greets}: Ada <ada@localhost>, {ours}")),
        "{log}"
    );
    assert_eq!(log.matches(ours).count(), 3, "{log}");
    assert!(!log.contains("2001"), "{log}");
}

#[test]
fn nothing_that_a_check_started_survives_it() {
    let project = Project::new(AUTOMATIC);
    let left = project.path("../left behind");
    let command = "(sleep 2; touch \"$LEFT\") & true";
    let command = command.replace("$LEFT", left.to_str().unwrap());
    project.replace("Processfile.yaml", "sh test.sh", &format!("'{command}'"));
    project.commit("Leaves a process behind");
    project.run(0);
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!left.exists());
}

#[test]
fn incomplete_turns_are_not_accepted() {
    let review = |actions: &str| {
        let (before, _) = AUTOMATIC.split_once("review:").unwrap();
        format!("{before}review:\n{}", actions.repeat(3))
    };
    let implement = |old: &str, new: &str| {
        let text = AUTOMATIC.replace(old, new);
        assert_ne!(text, AUTOMATIC);
        text
    };
    let good = "return: { result: { Review: { findings: [], assessments: {}, rechecks: {} } } }";
    for (script, expected) in [
        (review("  - - return_text: '{'\n"), "malformed output"),
        (review("  - - exit: 3\n"), "exit code 3"),
        (review("  - - delete: greet.sh\n"), "no output"),
        (
            review("  - - return: { result: { CheckPlan: [] } }\n"),
            "no answer for `review`",
        ),
        (
            implement(
                "  - - return: { result: { CheckPlan: [] } }",
                "  - - delete: greet.sh\n    - return: { result: { CheckPlan: [] } }",
            ),
            "the plan_checker must not change the workspace",
        ),
        (
            review(&format!(
                "  - - delete: greet.sh\n    - commit: x\n    - {good}\n"
            )),
            "checked out another commit",
        ),
        (
            AUTOMATIC
                .replace("Hello, everyone", "Hello")
                .replace("    - commit: Greet everyone\n", ""),
            "changes nothing compared with the base",
        ),
        (
            implement("- commit: Greet everyone", "- run: git init --quiet inner"),
            "'inner/' does not have a commit checked out",
        ),
    ] {
        let project = Project::new(&script);
        let old = project.main();
        let run = project.run(10);
        // The first reason. What follows an incomplete implementation is a turn that the script does not have.
        let events = project.inspect(&run)["events"].to_string();
        assert!(events.contains(expected), "{expected}: {events}");
        assert_eq!(project.main(), old);
    }
}

#[test]
fn bad_notes_do_not_spoil_a_result() {
    let script = AUTOMATIC.replace(
        "return: { result: { CheckPlan: [] } }",
        "return: { result: { CheckPlan: [] }, notes: { feedback: 7 } }",
    );
    Project::new(&script).run(0);
}

#[test]
fn without_required_checks_a_person_is_always_asked() {
    let project = Project::new(AUTOMATIC);
    project.replace("Processfile.yaml", "required: true", "required: false");
    project.replace("Processfile.yaml", "required: true", "required: false");
    project.commit("Only advice");
    let result = project.cli(&["validate"]);
    assert_eq!(result.code, 2);
    assert!(
        result.text.contains("no check is required"),
        "{}",
        result.text
    );

    let allowed = "target: main\nallow_no_required_checks: true";
    project.replace("Processfile.yaml", "target: main", allowed);
    project.commit("On purpose");
    let result = project.cli(&["validate"]);
    assert_eq!(result.code, 0);
    assert!(result.text.contains("a person has to approve every merge"));
    let run = project.run(11);
    let reason = project.status(&run)["reason"].to_string();
    assert!(reason.contains("NO REQUIRED CHECK"), "{reason}");
    project.decide(&run, "approve", 0);
}

#[test]
fn definition_comes_from_the_target_and_never_from_the_working_copy() {
    let project = Project::new(AUTOMATIC);
    let validate = |arguments: &[&str]| {
        let result = project.cli(&[&["validate"], arguments].concat());
        (result.code, result.text)
    };
    let committed = project.main();
    let (code, text) = validate(&[]);
    assert!(code == 0 && text.contains(&committed), "{text}");
    // The working copy is broken, and only asking for it shows that.
    project.write("Processfile.yaml", "version: 9");
    assert_eq!(validate(&[]).0, 0);
    let (code, text) = validate(&["--worktree"]);
    assert!(
        code == 2 && text.contains("version 9 is not supported"),
        "{text}"
    );
    // The other way round, the good working copy does not help.
    let broken = project.commit("Broken");
    project.git(&["restore", "--source", &committed, "."]);
    assert_eq!(validate(&["--worktree"]).0, 0);
    let (code, text) = validate(&[]);
    assert!(
        code == 2 && text.contains("version 9 is not supported"),
        "{text}"
    );
    let result = project.cli(&["run", "--input", "../task.md"]);
    assert_eq!(result.code, 2, "{}", result.text);
    assert_eq!(project.main(), broken);
    // Nor if there is no target at all.
    let (code, text) = validate(&["--target", "none"]);
    assert!(
        code == 2 && text.contains("there is no branch `none`"),
        "{text}"
    );
    project.git(&["checkout", "--quiet", "--force", "--detach", &committed]);
    let (code, text) = validate(&[]);
    assert!(
        code == 2 && text.contains("no branch is checked out"),
        "{text}"
    );
    // Another branch does not decide which definition is trusted.
    project.git(&["switch", "--quiet", "-c", "other"]);
    let (code, text) = validate(&[]);
    assert!(code == 2 && text.contains("use `--target main`"), "{text}");
}

#[test]
fn definition_is_read_as_git_recorded_it() {
    let project = Project::new(AUTOMATIC);
    project.git(&["mv", "test.sh", "real.sh"]);
    std::os::unix::fs::symlink("real.sh", project.path("test.sh")).unwrap();
    project.commit("Link");
    let result = project.cli(&["validate"]);
    assert_eq!(result.code, 2);
    assert!(result.text.contains("symbolic link"), "{}", result.text);
}

#[test]
fn git_decides_what_a_branch_name_is() {
    let project = Project::new(AUTOMATIC);
    // A name for the branch before this one is valid for Git, but names no target.
    project.git(&["switch", "--quiet", "-c", "second"]);
    project.git(&["switch", "--quiet", "main"]);
    let definition = project.read("Processfile.yaml");
    for (name, valid) in [
        ("main", true),
        ("@", true),
        ("feature/x", true),
        ("HEAD", false),
        ("@{-1}", false),
        ("-f", false),
        ("a..b", false),
        ("a.lock", false),
        ("a b", false),
    ] {
        let other = definition.replacen("target: main", &format!("target: '{name}'"), 1);
        project.write("Processfile.yaml", &other);
        let result = project.cli(&["validate", "--worktree"]);
        assert_eq!(result.code == 0, valid, "{name}: {}", result.text);
    }
    // A branch with that name works throughout.
    project.git(&["restore", "."]);
    project.git(&["switch", "--quiet", "-c", "tmp"]);
    project.replace("Processfile.yaml", "target: main", "target: '@'");
    project.commit("Unusual");
    project.git(&["update-ref", "refs/heads/@", "HEAD"]);
    let result = project.cli(&["run", "--input", "../task.md", "--target", "@"]);
    assert_eq!(result.code, 0, "{}", result.text);
}

#[test]
fn unsupported_projects_are_refused_before_anything_starts() {
    let project = Project::new(AUTOMATIC);
    project.write(
        ".gitattributes",
        "*.bin filter=lfs diff=lfs merge=lfs -text\n",
    );
    project.commit("LFS");
    let result = project.cli(&["run", "--input", "../task.md"]);
    assert_eq!(result.code, 2);
    assert!(result.text.contains("names `lfs`"), "{}", result.text);
    project.git(&["rm", "--quiet", ".gitattributes"]);
    let link = format!("160000,{},module", project.main());
    project.git(&["update-index", "--add", "--cacheinfo", &link]);
    project.git(&["commit", "--quiet", "-m", "Submodule"]);
    let result = project.cli(&["run", "--input", "../task.md"]);
    assert!(result.text.contains("submodules"), "{}", result.text);
    project.replace(
        "Processfile.yaml",
        "type: mock, script: .processfile/mock.yaml",
        "type: codex",
    );
    project.git(&["update-index", "--force-remove", "module"]);
    project.git(&["add", "Processfile.yaml"]);
    project.git(&["commit", "--quiet", "-m", "Real agents"]);
    let result = project.cli(&["run", "--input", "../task.md"]);
    assert_eq!(result.code, 2);
    let reason = "runtimes.mock: `codex` does not run";
    assert!(result.text.contains(reason), "{}", result.text);
    assert!(!project.home().exists());
}

#[test]
fn inspect_shows_what_every_stage_came_to_and_why() {
    let replanned = Project::new(include_str!("../examples/greeting/replanned.yaml"));
    let run = replanned.run(11);
    let text = replanned.cli(&["inspect", &run]).text;
    for line in [
        "\n        Let greet.sh always print `Hello` and its first argument.\n",
        "\n        MissingRequirement: Without a name nothing may change",
        "\n        accepted\n",
        "\n        tests/name.sh has to be assessed\n",
        "\n        behavior: Passed\n",
        "\n        raised [High]: The greeting is in two places now, so a new message no longer reaches everybody. (greet.sh:3-3), follow up (Before release) Use one greeting source\n",
        "\n        tests/name.sh is sound\n",
        "\n        finding 1: Uncertain (messages/greeting.txt:1-1)\n",
        "\n        finding 1: Confirmed (greet.sh:3-3, \"With another message, greet.sh Ada still said Hello.\"), chose Replan: ",
        "\n        raised nothing\n",
        "\n        finding 1 is fixed (greet.sh:2-3)\n",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    replanned.decide(&run, "approve", 0);
    let text = replanned.cli(&["inspect", &run]).text;
    let merged = format!("\n        Merged({:?})\n", replanned.main());
    assert!(text.contains(&merged), "{text}");
}

/// Scenario 28.
#[test]
fn defect_that_is_found_after_the_merge_is_recorded_with_run_and_commit() {
    let project = Project::new(APPROVAL);
    let run = project.run(11);
    let add = |text: &str| project.cli(&["defect", "add", &run, "--message", text]);
    let early = add("Too early.");
    assert_eq!(early.code, 2);
    assert!(early.text.contains("has not merged"), "{}", early.text);
    project.decide(&run, "approve", 0);
    let merged = project.main();
    // The target moves on, and the commit stays the same.
    project.write("other.txt", "1\n");
    project.commit("Other");
    let before = project.inspect(&run);
    assert_eq!(before["defects"], serde_json::json!([]));

    let first = add("Names with two spaces lose one.");
    assert_eq!(first.code, 0, "{}", first.text);
    assert!(first.text.contains(&merged), "{}", first.text);
    let severe = |severity: &str| {
        let message = "An empty name greets nobody.";
        let severity = format!("--severity={severity}");
        project.cli(&["defect", "add", &run, "--message", message, &severity])
    };
    let unknown = severe("awful");
    assert_eq!(unknown.code, 2);
    assert!(
        unknown.text.contains("low, medium, high, critical"),
        "{}",
        unknown.text
    );
    assert_eq!(severe("critical").code, 0);
    assert_eq!(add(" ").code, 2);
    let nobody = project.cli(&["defect", "add", "nobody", "--message", "?"]);
    assert_eq!(nobody.code, 2, "{}", nobody.text);
    let inside = project.cli_with(
        &["defect", "add", &run, "--message", "From a stage."],
        &[("PROCESSFILE_RUN", &run)],
    );
    assert_eq!(inside.code, 2, "{}", inside.text);

    let after = project.inspect(&run);
    let messages = [
        "Names with two spaces lose one.",
        "An empty name greets nobody.",
    ];
    assert_eq!(after["defects"].as_array().unwrap().len(), 2);
    for (n, message) in messages.iter().enumerate() {
        let defect = &after["defects"][n];
        assert_eq!(defect["number"], n + 1);
        assert_eq!(defect["message"], *message);
        assert_eq!(defect["run"], run.as_str());
        assert_eq!(defect["merge_commit"], merged.as_str());
        assert!(defect["recorded_at"].as_str().unwrap().starts_with("20"));
    }
    let text = project.cli(&["inspect", &run]).text;
    assert!(text.contains(&format!("merged by run {run} as {merged}")));
    for (severity, message) in ["severity unspecified", "Critical"].iter().zip(messages) {
        assert!(text.contains(&format!("[{severity}]: {message}")), "{text}");
    }
    assert_eq!(after["defects"][0]["severity"], serde_json::Value::Null);
    assert_eq!(after["defects"][1]["severity"], "Critical");
    // Nothing else is different, and everything can still be repeated.
    for part in ["status", "validity", "run", "events"] {
        assert_eq!(after[part], before[part]);
    }
    let store = processfile::store::Store::open(&project.home()).unwrap();
    store.replay(&run).unwrap();
}

#[test]
fn usage_is_recorded_as_a_pattern_without_values() {
    let project = Project::new(AUTOMATIC);
    // Nothing is created only to record something.
    assert_eq!(project.cli(&["inspcet"]).code, 2);
    assert!(!project.home().exists());
    let run = project.run(0);
    let secret = "hunter2-Secret";
    project.cli(&["inspcet", secret]);
    project.cli(&["inspect", &run, "--formt=hunter2-Secret", "--json"]);
    project.cli(&[
        "decide",
        &run,
        "approve",
        "--for",
        secret,
        "--message",
        "--secret",
    ]);
    project.cli(&[&format!("--{secret}")]);
    project.cli(&["run", "--help"]);
    project.cli_with(
        &["status", secret],
        &[("PROCESSFILE_RUN", &run), ("PROCESSFILE_ATTEMPT", "3")],
    );
    project.cli(&["defect", "add", &run, "--message", secret, "--severty=high"]);
    project.cli(&["defect", "remvoe", secret]);
    let file = project.home().join("diagnostics.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        !text.contains("unter2") && !text.contains("--secret"),
        "{text}"
    );
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 9, "{text}");
    assert_eq!(lines[0]["command"], "run");
    assert_eq!(lines[0]["exit_code"], 0);
    assert_eq!(lines[1]["command"], "inspcet");
    assert_eq!(lines[1]["failure"], "InvalidSubcommand");
    assert_eq!(lines[2]["unknown_options"][0], "formt");
    assert_eq!(lines[2]["known_options"][0], "json");
    assert_eq!(lines[2]["failure"], "UnknownArgument");
    assert_eq!(
        lines[3]["known_options"],
        serde_json::json!(["for", "message"])
    );
    assert_eq!(lines[3]["unknown_options"], serde_json::json!([]));
    assert_eq!(lines[4]["unknown_options"][0], "(not a name)");
    assert_eq!(lines[5]["failure"], "DisplayHelp");
    assert_eq!(
        (&lines[6]["run"], &lines[6]["attempt"]),
        (&run.into(), &"3".into())
    );
    assert_eq!(lines[7]["command"], "defect add");
    assert_eq!(lines[7]["known_options"], serde_json::json!(["message"]));
    assert_eq!(lines[7]["unknown_options"], serde_json::json!(["severty"]));
    assert_eq!(lines[8]["command"], "defect remvoe");

    // If nothing can be recorded, nobody notices.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let result = project.cli(&["status"]);
    assert_eq!(result.code, 0, "{}", result.text);
}

#[test]
fn changed_paths_and_tests_are_classified() {
    let script = r#"
plan: [[{ return: { result: { Plan: { content: Do it., assumptions: [] } } } }]]
check_plan: [[{ return: { result: { CheckPlan: [] } } }]]
implement:
  - - write: { path: messages/greeting.txt, content: "Hello, everyone\n" }
    - write: { path: messages/formal/greeting.txt, content: "Good day\n" }
    - write: { path: messages/sub/checked.txt, content: "assert nothing\n" }
    - write: { path: messages/was-checked.txt, content: "nothing\n" }
    - write: { path: greet.sh, content: "cat messages/greeting.txt #\n" }
    - delete: tests/greeting.sh
    - commit: Many kinds of files
    - return: { summary: Done. }
"#;
    let project = Project::new(script);
    project.replace(
        "Processfile.yaml",
        "paths: [\"tests/**\"]",
        "paths: [\"tests/*\"], content: ['^assert']",
    );
    project.replace(
        "Processfile.yaml",
        "[\"messages/**\"]",
        "[\"messages/**\", \"tests/**\"], human_paths: [\"messages/formal/*\"]",
    );
    project.replace(
        "Processfile.yaml",
        "command: sh test.sh,",
        "command: 'true', shared_files: [greet.sh],",
    );
    project.write("messages/was-checked.txt", "assert something\n");
    project.commit("Policy");
    // The mock has no review to give.
    let run = project.run(10);
    let candidate = project.inspect(&run)["run"]["candidate"].clone();
    let inventory: Vec<_> = candidate["inventory"].as_object().unwrap().keys().collect();
    let expected = [
        "greet.sh",
        "messages/sub/checked.txt",
        "messages/was-checked.txt",
        "tests/greeting.sh",
    ];
    assert_eq!(inventory, expected);
    let reasons = ["Unclassified", "HumanPath", "SharedFile"];
    assert_eq!(candidate["path_reasons"], serde_json::json!(reasons));
}
