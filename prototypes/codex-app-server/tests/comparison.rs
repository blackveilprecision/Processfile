mod common;
use common::{Case, adapter::ToolEnd, classify};
use processfile::{
    artifact::{Ending, Usage},
    boundary::Boundary,
    cli,
    config::RuntimeKind::Codex,
    engine::End,
    form,
    model::Stage,
    runtime::{self, Answer, Failed, Turn},
};
use serde_json::json;
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[test]
fn classification() {
    let lost = "no rollout found for thread id";
    for ending in [Ending::Cancelled, Ending::Unseen] {
        assert_eq!(
            classify(
                ending,
                Err(Failed::UsageLimited { resets_at: None }),
                false,
                ""
            ),
            Err(End::Interrupted)
        );
    }
    assert_eq!(
        classify(
            Ending::TimedOut,
            Err(Failed::UsageLimited { resets_at: None }),
            false,
            ""
        ),
        Err(End::UsageLimited { resets_at: None })
    );
    assert!(matches!(
        classify(Ending::TimedOut, Ok(Answer::default()), false, ""),
        Err(End::Incomplete(_))
    ));
    for (reason, stderr) in [(lost, ""), ("", lost)] {
        for resume in [true, false] {
            let outcome = classify(
                Ending::Exited,
                Err(Failed::Unknown(reason.into())),
                resume,
                stderr,
            );
            assert!(matches!(
                (resume, outcome),
                (true, Err(End::Incomplete(_))) | (false, Err(End::Blocked(_)))
            ));
        }
    }
    assert_eq!(
        classify(
            Ending::Exited,
            Err(Failed::Incomplete("bad".into())),
            false,
            ""
        ),
        Err(End::Incomplete("bad".into()))
    );
    assert_eq!(
        classify(Ending::Exited, Ok(Answer::default()), false, ""),
        Ok(())
    );
}

#[derive(Default)]
struct Sample {
    failure: Option<End>,
    session: Option<String>,
    usage: Usage,
    probes: Duration,
    turn: Duration,
    starts: usize,
    turns: usize,
    /// §5, which production enforces through the supervisor: a tool call may have survived the cancel.
    paused: bool,
    tool_failures: usize,
}
impl Sample {
    fn resume(&self) -> Option<&str> {
        if !self.paused
            && matches!(
                self.failure,
                Some(End::Interrupted | End::UsageLimited { .. })
            )
        {
            self.session.as_deref()
        } else {
            None
        }
    }
    fn label(&self) -> &'static str {
        if self.paused {
            return "paused";
        }
        match self.failure {
            None => "accepted",
            Some(End::Incomplete(_)) => "incomplete",
            Some(End::Blocked(_)) => "blocked",
            Some(End::UsageLimited { .. }) => "limited",
            Some(End::Interrupted) => "interrupted",
            _ => panic!("unexpected outcome"),
        }
    }
    fn tokens(&self) -> String {
        let u = &self.usage;
        match (u.input, u.cached, u.output) {
            (Some(i), Some(c), Some(o)) => format!("{i}/{c}/{o}"),
            (None, None, None) => "?".into(),
            _ => panic!("partial fixture totals"),
        }
    }
}

fn current(c: &Case, session: Option<&str>) -> Sample {
    let mut prefix = vec!["/usr/bin/env".into(), "-i".into()];
    prefix.extend(
        c.app
            .env
            .iter()
            .map(|(key, value)| format!("{key}={value}")),
    );
    let boundary = Boundary {
        prefix,
        environment: Default::default(),
        withheld: Default::default(),
    };
    let prompt = c.dir.join("prompt");
    let schema = c.dir.join("schema");
    let output = c.dir.join("output");
    let stderr = c.dir.join("stderr");
    fs::write(&prompt, &c.app.prompt).unwrap();
    fs::write(&schema, form::schema(c.app.stage).to_string()).unwrap();
    let start = Instant::now();
    let login = cli::examine(Codex, &boundary);
    let probes = start.elapsed();
    if let Err(e) = login {
        return Sample {
            probes,
            failure: Some(End::Blocked(e)),
            session: session.map(Into::into),
            ..Default::default()
        };
    }
    let invocation = runtime::invocation(
        Codex,
        &Turn {
            stage: c.app.stage,
            number: 1,
            model: Some(&c.app.model),
            research: false,
            prompt: &prompt,
            schema: &schema,
            continues: session,
            script: &prompt,
            output: &output,
        },
    )
    .unwrap();
    let start = Instant::now();
    let mut child = match Command::new(&c.app.server.0)
        .args(invocation.arguments)
        .env_clear()
        .envs(&c.app.env)
        .envs(invocation.environment)
        .current_dir(&c.dir)
        .stdin(File::open(invocation.input.unwrap()).unwrap())
        .stdout(File::create(invocation.output.unwrap()).unwrap())
        .stderr(File::create(&stderr).unwrap())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            return Sample {
                probes,
                failure: Some(End::FailedToStart(e.to_string())),
                session: session.map(Into::into),
                ..Default::default()
            };
        }
    };
    let (ending, code) = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break (Ending::Exited, status.code());
        }
        let elapsed = start.elapsed();
        let cancel = c.app.cancel_after.is_some_and(|d| elapsed >= d);
        if cancel || elapsed >= c.app.timeout {
            child.kill().unwrap();
            child.wait().unwrap();
            break (
                if cancel {
                    Ending::Cancelled
                } else {
                    Ending::TimedOut
                },
                None,
            );
        }
        thread::sleep(Duration::from_millis(1))
    };
    let read = runtime::read(Codex, &output, c.app.stage, code);
    let failure = classify(
        ending,
        read.answer,
        session.is_some(),
        &fs::read_to_string(stderr).unwrap(),
    )
    .err();
    Sample {
        probes,
        turn: start.elapsed(),
        failure,
        usage: read.usage,
        // As src/executor.rs does: an attempt cut off before the provider names the thread keeps the prior one.
        session: read.session.or(session.map(Into::into)),
        ..Default::default()
    }
}

fn pair(c: &mut Case, previous: Option<&[Sample; 2]>) -> [Sample; 2] {
    c.save();
    let offset = c.log().len();
    let mut a = current(c, previous.and_then(|p| p[0].resume()));
    let session = previous.and_then(|p| p[1].resume());
    let o = c.run(session);
    let failure = classify(o.ending, o.read.answer, session.is_some(), "").err();
    let mut b = Sample {
        turn: o.record.spawned.unwrap().elapsed(),
        failure,
        session: o.read.session,
        usage: o.read.usage,
        paused: matches!(o.record.tool_end, ToolEnd::Uncertain(_)),
        tool_failures: o.record.tool_failures.len(),
        ..Default::default()
    };
    for v in &c.log()[offset..] {
        match v["argv"][0].as_str() {
            Some("app-server") => b.starts += 1,
            Some("exec") => {
                a.starts += 1;
                a.turns += 1;
                let argv = v["argv"].as_array().unwrap();
                assert_eq!(argv.contains(&json!("resume")), session.is_some());
                assert!(argv.contains(&json!(c.app.model)));
            }
            Some(_) => a.starts += 1,
            None if v["method"] == "turn/start" => {
                b.turns += 1;
                assert_eq!(v["params"]["input"][0]["text"], c.app.prompt);
                assert_eq!(v["params"]["outputSchema"], form::schema(Stage::Implement))
            }
            None if v["method"] == "thread/start" || v["method"] == "thread/resume" => {
                assert_eq!(v["method"] == "thread/resume", session.is_some());
                assert_eq!(v["params"]["model"], c.app.model)
            }
            None if v.get("prompt").is_some() => assert_eq!(v["prompt"], c.app.prompt),
            _ => (),
        }
    }
    assert_eq!((b.starts, b.turns), (o.record.starts, o.record.turns));
    let mut samples = [a, b];
    if let Some(previous) = previous {
        for (sample, prior) in samples.iter_mut().zip(previous) {
            if prior.resume().is_some() {
                sample.usage = sample.usage.clone().without(&prior.usage)
            }
        }
    }
    samples
}

#[test]
fn fixtures_inherit_no_environment() {
    if std::env::var("FIXTURE_CHILD").as_deref() != Ok("yes") {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fixtures_inherit_no_environment"])
            .env_clear()
            .env("FIXTURE_CHILD", "yes")
            .env("SYNTHETIC_API_KEY", "invented")
            .env("SYNTHETIC_PLAIN", "invented")
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
            "{output:?}"
        );
        return;
    }
    for name in ["SYNTHETIC_API_KEY", "SYNTHETIC_PLAIN"] {
        assert_eq!(std::env::var(name).unwrap(), "invented")
    }
    let mut c = Case::new("ok");
    for sample in pair(&mut c, None) {
        assert_eq!(sample.label(), "accepted")
    }
    let mut commands = Vec::new();
    for v in c.log() {
        if let Some(cmd) = v["argv"][0].as_str() {
            commands.push(cmd.to_owned());
            if cmd == "login" {
                assert_eq!(v["argv"][1], "status")
            }
            assert_eq!(v["home"], true);
            assert_eq!(v["config"], true);
            let mut names: Vec<_> = v["names"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            #[cfg(target_os = "macos")]
            names.retain(|n| *n != "__CF_USER_TEXT_ENCODING");
            names.sort();
            assert_eq!(names, ["CODEX_HOME", "HOME", "PATH", "SCENARIO"]);
        }
    }
    assert_eq!(commands, ["--version", "login", "exec", "app-server"]);
}

#[test]
fn comparison() {
    for (name, cli, app) in [
        ("ok", "accepted", "accepted"),
        ("wrong", "incomplete", "incomplete"),
        ("missing", "incomplete", "incomplete"),
        ("flags", "incomplete", "incomplete"),
        ("malformed", "blocked", "blocked"),
        ("failure", "blocked", "blocked"),
        ("crash", "blocked", "blocked"),
        ("limit", "limited", "limited"),
        ("limitHang", "limited", "limited"),
        ("timeout", "incomplete", "incomplete"),
        ("cancel", "interrupted", "interrupted"),
        ("logout", "blocked", "blocked"),
        ("key", "blocked", "blocked"),
        ("unread", "accepted", "incomplete"),
        ("unrelated", "accepted", "incomplete"),
        ("denied", "accepted", "blocked"),
        ("toolError", "accepted", "accepted"),
        ("silent", "incomplete", "incomplete"),
        ("toolCancel", "interrupted", "interrupted"),
        ("toolIgnored", "interrupted", "paused"),
        ("resume", "accepted", "accepted"),
        ("lost", "incomplete", "incomplete"),
        ("fresh", "accepted", "accepted"),
    ] {
        let mut c = Case::new(match name {
            "resume" | "lost" => "cancel",
            "fresh" => "crash",
            _ => name,
        });
        let previous = match name {
            "resume" | "lost" | "fresh" => {
                let samples = pair(&mut c, None);
                for s in &samples {
                    assert_eq!(
                        s.label(),
                        if name == "fresh" {
                            "blocked"
                        } else {
                            "interrupted"
                        }
                    );
                    assert_eq!(s.resume().is_some(), name != "fresh")
                }
                c.app.cancel_after = None;
                c.data["fault"] = json!(name);
                c.data["turn"] = json!("two");
                Some(samples)
            }
            _ => None,
        };
        let [a, b] = pair(&mut c, previous.as_ref());
        assert_eq!((a.label(), b.label()), (cli, app), "{name}");
        assert_eq!(a.tokens(), b.tokens(), "{name}");
        let starts = if matches!(name, "logout" | "key") {
            (2, 0, 1, 0)
        } else if name == "lost" {
            // exec resume was launched, but thread/resume failed before turn/start.
            (3, 1, 1, 0)
        } else {
            (3, 1, 1, 1)
        };
        assert_eq!((a.starts, a.turns, b.starts, b.turns), starts);
        // The CLI parser drops tool items, so it can report none.
        let failures = match name {
            "toolError" => 2,
            "denied" => 1,
            _ => 0,
        };
        assert_eq!(b.tool_failures, failures, "{name}");
        if b.paused {
            // No further attempt in this scenario.
            assert_eq!(b.resume(), None);
        }
        println!(
            "| {name} | {cli} | {app} | {:.1} + {:.1} | {:.1} | {} | {}/{} | {}/{} | {} |",
            a.probes.as_secs_f64() * 1000.,
            a.turn.as_secs_f64() * 1000.,
            b.turn.as_secs_f64() * 1000.,
            a.tokens(),
            a.starts,
            a.turns,
            b.starts,
            b.turns,
            b.tool_failures
        );
    }
}

#[test]
fn early_cancel_keeps_session() {
    let mut c = Case::new("cancel");
    let first = pair(&mut c, None);
    // The resumed attempt is cancelled before the CLI names its thread and before the turn starts.
    c.data["fault"] = json!("early");
    c.data["turn"] = json!("two");
    let second = pair(&mut c, Some(&first));
    for (s, prior) in second.iter().zip(&first) {
        assert_eq!(s.label(), "interrupted");
        assert_eq!(s.resume(), Some("t"));
        assert_eq!(s.resume(), prior.resume());
    }
}

#[test]
fn infrastructure_pauses_without_rework() {
    for case in ["helper", "file", "readonly", "input"] {
        let mut c = Case::new("ok");
        match case {
            "helper" => c
                .app
                .helpers
                .push(common::adapter::Binary(c.dir.join("absent"), [0; 32])),
            "file" => {
                c.app
                    .env
                    .insert("CODEX_HOME".into(), c.app.input.display().to_string());
            }
            _ => {
                let path = if case == "readonly" {
                    c.dir.join("config")
                } else {
                    c.app.input.clone()
                };
                let mode = if case == "readonly" { 0o500 } else { 0o000 };
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
                if fs::read_dir(&path).is_ok() && tempfile::tempfile_in(&path).is_ok()
                    || case == "input" && fs::read(&path).is_ok()
                {
                    eprintln!("privileged user, {case} case inconclusive");
                    continue;
                }
            }
        }
        let outcome = c.run(None);
        assert_eq!(outcome.record.starts, 0, "{case}");
        if case == "input" {
            assert!(matches!(
                &outcome.read.answer,
                Err(Failed::Unknown(r)) if r == "the required input cannot be read"
            ));
        }
        assert!(matches!(
            classify(outcome.ending, outcome.read.answer, false, ""),
            Err(End::Blocked(_))
        ));
        assert!(c.log().is_empty());
        assert_eq!(c.app.proofs.allowance, Some(50));
    }
}
