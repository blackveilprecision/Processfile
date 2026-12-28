//! A single exact change to the trusted snapshot (§10).
#[path = "common/cli.rs"]
mod cli;

use cli::{AUTOMATIC, Project};
use processfile::store::Store;
use std::fs;

const FILE: &str = "Processfile.yaml";

struct Case {
    project: Project,
    run: String,
    base: String,
    tree: String,
    settings: String,
}

impl Case {
    fn new(config: impl FnOnce(String) -> String, script: impl FnOnce(String) -> String) -> Self {
        let p = Project::new(AUTOMATIC);
        let original = config(p.read(FILE).replace(
            "runtimes: {",
            "runtimes: { unused: { type: claude-code, model: old },",
        ));
        let expected = original.replace("model: old", "model: new");
        let change = format!(
            "path: {FILE}, content: {}",
            serde_json::to_string(&expected).unwrap()
        );
        p.write(FILE, &original);
        p.write(
            ".processfile/mock.yaml",
            &script(AUTOMATIC.replace(
                r#"path: messages/greeting.txt, content: "Hello, everyone\n""#,
                &change,
            )),
        );
        let base = p.commit("Unused runtime");
        let result = p.cli(&["run", "--input", "../task.md", "--reserve"]);
        assert_eq!(result.code, 0, "{}", result.text);
        let run = p.latest().unwrap();
        assert!(result.text.contains(&base));
        assert_eq!(p.inspect(&run)["run"]["issued"], 0);
        p.write(FILE, &expected);
        p.write(
            "../change.patch",
            &format!("{}\n", p.git(&["diff", "--", FILE])),
        );
        p.write(FILE, &original);
        let index = |args: &[&str]| {
            let out = cli::command("git")
                .current_dir(p.path(""))
                .env("GIT_INDEX_FILE", p.path("../index"))
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        index(&["read-tree", &base]);
        index(&["apply", "--cached", "../change.patch"]);
        let tree = index(&["write-tree"]);
        let who = format!(
            "delegate: reviewer, granted_by: Ada, repository: '{}', target: main",
            p.path("").display()
        );
        let settings = format!(
            "delegates:\n  - {{ {who}, may: [approve, fix], allow_reasons: [broken_compatibility, lasting_consequences] }}\nauthorizations:\n  - {{ {who}, run: '{run}', base: '{base}', tree: '{tree}' }}\n"
        );
        let case = Self {
            project: p,
            run,
            base,
            tree,
            settings,
        };
        case.set(&case.settings);
        case
    }

    fn set(&self, settings: &str) {
        fs::write(self.project.home().join("settings.yaml"), settings).unwrap();
    }

    fn command(&self, name: &str, code: i32) -> String {
        let result = self.project.cli(&[name, &self.run]);
        assert_eq!(result.code, code, "{}", result.text);
        result.text
    }

    fn wait(&self) {
        self.command("authorize", 0);
        self.command("resume", 11);
    }

    fn offer(&self) -> Option<String> {
        let status = self.project.status(&self.run);
        status["commands"].as_array().unwrap().iter().find_map(|s| {
            s.as_str()
                .unwrap()
                .strip_suffix(" --as reviewer")
                .map(|s| s.split_whitespace().last().unwrap().into())
        })
    }

    fn approve<'a>(&'a self, id: &'a str) -> [&'a str; 7] {
        [
            "decide", &self.run, "approve", "--for", id, "--as", "reviewer",
        ]
    }
}

fn reserved() -> Case {
    Case::new(|s| s, |s| s)
}

#[test]
fn only_the_model_changes() {
    let c = reserved();
    c.command("authorize", 0);
    c.wait();
    let p = &c.project;
    let id = c.offer().unwrap();
    let result = p.cli(&c.approve(&id));
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(p.git(&["rev-parse", "main^{tree}"]), c.tree);
    c.set("");
    assert_eq!(p.status(&c.run)["authorization"]["state"], "used");
    for name in ["status", "inspect", "report"] {
        let text = c.command(name, 0);
        assert!(
            text.contains(&c.tree) && text.contains("reviewer") && text.contains("Ada"),
            "{text}"
        );
    }
    let store = Store::open(&p.home()).unwrap();
    assert_eq!(store.replay(&c.run).unwrap(), store.load(&c.run).unwrap());
}

impl Case {
    fn refused(&self, args: &[&str]) -> String {
        let p = &self.project;
        let before = p.inspect(&self.run);
        let main = p.main();
        let result = p.cli(args);
        assert_eq!(result.code, 2, "{args:?}: {}", result.text);
        assert_eq!(p.inspect(&self.run), before);
        assert_eq!(p.main(), main);
        result.text
    }

    fn blocked(&self) {
        assert!(self.offer().is_none());
        self.refused(&self.approve("stale"));
        assert_eq!(self.project.main(), self.base);
    }

    fn delivery(&self) -> processfile::store::Delivery {
        let store = Store::open(&self.project.home()).unwrap();
        let run = store.load(&self.run).unwrap();
        let (id, event) = store.authorized_approval(&run).unwrap();
        processfile::store::Delivery {
            run: self.run.clone(),
            id,
            epoch: None,
            event,
            output: None,
        }
    }
}

#[test]
fn exact_tree_includes_modes_and_even_automatic_paths() {
    for change in [
        "chmod +x Processfile.yaml",
        "echo extra > messages/extra",
        "echo '# extra' >> Processfile.yaml",
    ] {
        let c = Case::new(
            |s| s,
            |s| {
                s.replace(
                    "    - commit:",
                    &format!("    - run: \"{change}\"\n    - commit:"),
                )
            },
        );
        c.wait();
        assert!(c.command("status", 0).contains("tree differs"));
        // Even a caller claiming the expected tree cannot substitute it for the commit's actual tree.
        let mut store = Store::open(&c.project.home()).unwrap();
        let run = store.load(&c.run).unwrap();
        let at = run.decision_point();
        let grant = store.grants(&run).unwrap().remove(0);
        let delivery = processfile::store::Delivery {
            run: c.run.clone(),
            id: at.id_for_authorized(&grant, run.authorization().unwrap()),
            epoch: None,
            event: processfile::engine::Event::DelegatedAuthorized {
                at: Box::new(at),
                grant,
                tree: c.tree.clone(),
            },
            output: None,
        };
        assert!(store.apply(&delivery).is_err());
        assert_eq!(store.load(&c.run).unwrap(), run);
        c.blocked();
    }
}

#[test]
fn other_reasons_still_need_a_person() {
    for reason in [
        "human",
        "shared",
        "Security",
        "DataLoss",
        "BrokenCompatibility",
        "lasting",
        "no required",
    ] {
        let c = Case::new(
            |s| match reason {
                "human" => s.replace(
                    "automatic_paths:",
                    "human_paths: [Processfile.yaml], automatic_paths:",
                ),
                "shared" => s.replace(
                    "trusted_files:",
                    "shared_files: [Processfile.yaml], trusted_files:",
                ),
                "no required" => {
                    s.replace("required: true", "required: false")
                        + "allow_no_required_checks: true\n"
                }
                _ => s,
            },
            |s| match reason {
                "shared" => s.replace(
                    "assessments: {}",
                    "assessments: { Processfile.yaml: Sound }",
                ),
                "lasting" => s.replace(
                    "assumptions: []",
                    "assumptions: [{question: Lasting?, selected: Chosen, confidence: High, \
                     lasting_consequences: true}]",
                ),
                "Security" | "DataLoss" | "BrokenCompatibility" => {
                    s.replace("summary:", &format!("flags: [{reason}], summary:"))
                }
                _ => s,
            },
        );
        c.wait();
        assert!(
            c.command("status", 0)
                .contains("another reason requires a person"),
            "{reason}"
        );
        c.blocked();
    }
}

#[test]
fn failed_required_check_never_reaches_approval() {
    let c = Case::new(
        |s| s.replace("sh test.sh", "exit 1") + "limits: { validation_repairs: 0, replans: 0 }\n",
        |s| s,
    );
    c.wait();
    c.blocked();
    assert!(
        !Store::open(&c.project.home())
            .unwrap()
            .load(&c.run)
            .unwrap()
            .awaits_trusted_approval()
    );
}

#[test]
fn reservation_is_optional_and_cannot_be_bound_late() {
    let c = reserved();
    c.project.decide(&c.run, "cancel", 12);
    c.refused(&["authorize", &c.run]);
    let c = reserved();
    c.command("resume", 11);
    c.refused(&["authorize", &c.run]);
    c.blocked();
}

#[cfg(feature = "faults")]
#[test]
fn interrupted_first_attempt_already_closes_binding() {
    for point in ["attempt-started", "attempt-recorded"] {
        let c = reserved();
        c.project.crash(&["resume", &c.run], point);
        c.refused(&["authorize", &c.run]);
    }
}

#[test]
fn binding_requires_one_exact_entry_and_an_approve_grant() {
    let c = reserved();
    let p = &c.project;
    let (grant, entry) = c.settings.split_once("authorizations:\n").unwrap();
    let unchanged = p.git(&["rev-parse", "main^{tree}"]);
    let blob = p.git(&["rev-parse", "main:Processfile.yaml"]);
    for invalid in [
        String::new(),
        entry.repeat(2),
        entry.replace(&c.run, "deadbeef"),
        entry.replace(&c.run, "*"),
        entry.replace("main", "next"),
        entry.replace("main", "*"),
        entry.replace("reviewer", "other"),
        entry.replace("Ada", "Other"),
        entry.replace("Ada", "REVIEWER"),
        entry.replace(p.path("").to_str().unwrap(), "/other"),
        entry.replace(&c.base, &unchanged),
        entry.replace(&c.tree, &c.base),
        entry.replace(&c.tree, &blob),
        entry.replace(&c.tree, &unchanged),
        entry.replace(&c.tree, &"a".repeat(c.tree.len())),
        entry.replace(&c.tree, &c.tree[..10]),
        entry.replace("tree:", "other:"),
        entry.replace("tree:", "unknown: x, tree:"),
    ] {
        c.set(&format!("{grant}authorizations:\n{invalid}"));
        c.refused(&["authorize", &c.run]);
    }
    c.set(&c.settings);
    assert_eq!(
        p.cli_with(&["authorize", &c.run], &[("PROCESSFILE_RUN", &c.run)])
            .code,
        2
    );
    c.command("authorize", 0);
    c.set(&c.settings.replace("reviewer", "second"));
    c.refused(&["authorize", &c.run]);
}

#[test]
fn no_authority_from_repository_or_check() {
    let c = Case::new(
        |s| {
            s.replace("command: sh test.sh",r#"command: 'if echo overwrite > "$PROCESSFILE_HOME/settings.yaml"; then exit 1; fi; sh test.sh'"#)
        },
        |s| s,
    );
    c.wait();
    assert_eq!(
        fs::read_to_string(c.project.home().join("settings.yaml")).unwrap(),
        c.settings
    );
    c.project
        .write(FILE, &(c.project.read(FILE) + "authorizations: []\n"));
    assert_eq!(c.project.cli(&["validate", "--worktree"]).code, 2);
}

#[test]
fn current_settings_identifier_and_live_target_are_checked_again() {
    let c = reserved();
    c.wait();
    let p = &c.project;
    let delivery = c.delivery();
    let id = &delivery.id;
    let mut store = Store::open(&p.home()).unwrap();
    let run = store.load(&c.run).unwrap();
    let at = run.decision_point();
    let grant = store.grants(&run).unwrap().remove(0);
    for wrong in [at.id(), at.id_for(&grant)] {
        c.refused(&c.approve(&wrong));
    }
    c.refused(&[
        "decide",
        &c.run,
        "fix",
        "--message",
        "change",
        "--as",
        "reviewer",
        "--for",
        id,
    ]);
    let mut false_tree = c.delivery();
    let processfile::engine::Event::DelegatedAuthorized { tree, .. } = &mut false_tree.event else {
        unreachable!()
    };
    *tree = c.base.clone();
    assert!(store.apply(&false_tree).is_err());
    let (grant, entries) = c.settings.split_once("authorizations:").unwrap();
    for settings in [
        grant.to_string(),
        format!("authorizations:{entries}"),
        format!("{}{entries}", c.settings),
        c.settings.replace(&c.tree, &c.base),
        c.settings.replace("approve, fix", "fix"),
        c.settings.replace("approve, fix", "approve"),
        c.settings.replace("Ada", "Someone"),
        format!("{}{}", grant, c.settings.trim_start_matches("delegates:\n")),
    ] {
        c.set(&settings);
        c.refused(&c.approve(id));
        assert!(store.apply(&delivery).is_err());
        assert_eq!(store.load(&c.run).unwrap(), run);
    }
    c.set(&c.settings);
    assert_eq!(&c.offer().unwrap(), id);
    p.write("later", "moved");
    p.commit("Move target");
    assert!(c.command("status", 0).contains("target moved"));
    c.refused(&c.approve(id));
    assert!(store.apply(&delivery).is_err());
    assert_eq!(store.load(&c.run).unwrap(), run);
}

#[test]
fn duplicate_delivery_survives_withdrawal_and_restart() {
    let c = reserved();
    c.wait();
    let delivery = c.delivery();
    let home = c.project.home();
    let first = Store::open(&home).unwrap().apply(&delivery).unwrap();
    c.set("");
    let mut store = Store::open(&home).unwrap();
    let again = store.apply(&delivery).unwrap();
    assert!(again.repeated);
    assert_eq!(first.sequence, again.sequence);
    assert_eq!(first.run, again.run);
    assert_eq!(store.replay(&c.run).unwrap(), first.run);
}

#[test]
fn state_version_requires_exactly_the_corresponding_format() {
    let c = reserved();
    let db = c.project.db();
    for (version, wrong) in [(8, 9), (9, 8)] {
        if version == 9 {
            c.command("authorize", 0);
        }
        let actual: i32 = db
            .query_row("SELECT state_version FROM runs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(actual, version);
        assert_eq!(
            c.project.inspect(&c.run)["run"]
                .get("authorization")
                .is_some(),
            version == 9
        );
        db.execute("UPDATE runs SET state_version=?1", [wrong])
            .unwrap();
        assert!(
            Store::open(&c.project.home())
                .unwrap()
                .load(&c.run)
                .is_err()
        );
        db.execute("UPDATE runs SET state_version=?1", [version])
            .unwrap();
    }
}

#[cfg(feature = "faults")]
#[test]
fn recorded_approval_survives_a_crash_through_merge() {
    for point in ["attempt-started", "merge-intended", "merge-moved"] {
        let c = reserved();
        c.wait();
        let p = &c.project;
        p.crash(&c.approve(&c.offer().unwrap()), point);
        c.set("");
        c.command("resume", 0);
        assert_eq!(p.git(&["rev-parse", "main^{tree}"]), c.tree);
        assert_eq!(p.git(&["rev-parse", "main^"]), c.base);
        assert_eq!(p.status(&c.run)["authorization"]["state"], "used");
    }
}

#[cfg(feature = "faults")]
#[test]
fn one_decision_even_after_a_new_review_or_refresh() {
    for refresh in [false, true] {
        let c = Case::new(
            |s| s,
            |s| {
                s.replace(
                    "implement:",
                    "  - - return: { result: { CheckPlan: [] } }\nimplement:",
                ) + "  - - return: { result: { Review: { findings: [{ follow_up: { when: Later, action: Shorten }, finding: { kind: Ordinary, severity: Low, summary: Follow-up, evidence: [] } }], assessments: {}, rechecks: {} } } }\n"
            },
        );
        c.wait();
        let p = &c.project;
        let id = c.offer().unwrap();
        let candidate = p.status(&c.run)["candidate"].clone();
        p.crash(&c.approve(&id), "clone-created");
        if refresh {
            p.write("later", "move");
            let moved = p.commit("Move target");
            c.command("resume", 11);
            assert_eq!(p.status(&c.run)["base"], moved);
            assert_eq!(p.main(), moved);
        } else {
            p.decide_with(
                &c.run,
                &["repeat", "--stage", "review", "--message", "look again"],
                11,
            );
            assert_eq!(p.status(&c.run)["candidate"], candidate);
        }
        assert!(c.offer().is_none());
        assert!(c.refused(&c.approve(&id)).contains("used"));
        p.decide(&c.run, "approve", 0);
    }
}

#[test]
fn incomplete_candidate_objects_refuse_even_the_expected_tree() {
    for path in [FILE, "messages/greeting.txt"] {
        let c = reserved();
        c.wait();
        let p = &c.project;
        let delivery = c.delivery();
        let clone = fs::read_dir(p.home().join("repositories"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let status = p.status(&c.run);
        let commit = status["candidate"].as_str().unwrap();
        let id = p.clone(&["rev-parse", &format!("{commit}:{path}")]);
        let object = clone.join("objects").join(&id[..2]).join(&id[2..]);
        assert!(object.is_file(), "{object:?}");
        fs::remove_file(object).unwrap();
        assert!(c.offer().is_none());
        assert!(
            c.refused(&c.approve(&delivery.id))
                .contains("invalid or missing Git objects")
        );
        assert!(Store::open(&p.home()).unwrap().apply(&delivery).is_err());
    }
}

#[test]
fn incomplete_and_malformed_expected_trees_are_refused_at_binding() {
    let c = reserved();
    let p = &c.project;
    let missing = "1".repeat(c.tree.len());
    let tree = |line: String| {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = cli::command("git")
            .current_dir(p.path(""))
            .args(["mktree", "--missing"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let nested = tree(format!("100644 blob {missing}\tfile\n"));
    let incomplete = tree(format!("040000 tree {nested}\tdir\n"));
    let mut contents = b"100644 .git\0".to_vec();
    contents.extend(vec![1; c.tree.len() / 2]);
    fs::write(p.path("../raw"), contents).unwrap();
    let malformed = p.git(&["hash-object", "--literally", "-t", "tree", "-w", "../raw"]);
    // A complete tree can still fail Git's strict validation.
    let blob = p.git(&["rev-parse", "main:Processfile.yaml"]);
    let invalid_name = tree(format!("100644 blob {blob}\t.git\n"));
    for id in [incomplete, malformed, invalid_name] {
        c.set(&c.settings.replace(&c.tree, &id));
        assert!(
            c.refused(&["authorize", &c.run])
                .contains("invalid or missing Git objects")
        );
    }

    let submodule = tree(format!("160000 commit {}\tmodule\n", c.base));
    c.set(&c.settings.replace(&c.tree, &submodule));
    assert!(
        c.refused(&["authorize", &c.run])
            .contains("submodules are not supported: module")
    );
}

#[test]
fn unused_authorization_is_inactive_after_personal_approval_or_cancellation() {
    for (action, code) in [("approve", 0), ("cancel", 12)] {
        let c = reserved();
        c.wait();
        c.project.decide(&c.run, action, code);
        let state = "inactive (run finished, unused)";
        assert_eq!(c.project.status(&c.run)["authorization"]["state"], state);
        assert!(c.command("status", 0).contains(state));
        assert!(c.offer().is_none());
    }
}

#[test]
fn verification_needs_temporary_storage_at_binding_and_approval() {
    let c = reserved();
    let p = &c.project;
    let missing = p.path("missing");
    let env = [("TMPDIR", missing.to_str().unwrap())];
    let failure = "Git verification failed: cannot create temporary directory";
    let result = p.cli_with(&["authorize", &c.run], &env);
    assert_eq!(result.code, 2);
    assert!(result.text.contains(failure), "{}", result.text);
    assert!(p.status(&c.run)["authorization"].is_null());
    c.wait();
    let id = c.offer().unwrap();
    let status = p.cli_with(&["status", &c.run], &env);
    assert_eq!(status.code, 0);
    assert!(status.text.contains(failure), "{}", status.text);
    assert!(!status.text.contains("--as reviewer"));
    let before = p.inspect(&c.run);
    let result = p.cli_with(&c.approve(&id), &env);
    assert_eq!(result.code, 2);
    assert!(result.text.contains(failure), "{}", result.text);
    assert_eq!(p.inspect(&c.run), before);
    assert_eq!(p.main(), c.base);
    assert_eq!(c.offer(), Some(id));
}
