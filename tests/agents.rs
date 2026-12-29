//! Runs with Claude Code and Codex, which are played by `tests/fakes/agent.sh`. What it prints was taken from the real ones,
//! which a local fake model had made say it. No test starts a real agent.

#[path = "common/cli.rs"]
mod cli;
use cli::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PAID: &str = r#"{"loggedIn": true, "authMethod": "api_key", "apiProvider": "firstParty", "apiKeySource": "ANTHROPIC_API_KEY"}"#;
const SUBSCRIBED: &str = r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty", "subscriptionType": "max"}"#;
const LIMIT: &str = "You\u{2019}ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits \
                     or try again at Dec 26th, 2026 7:46 AM.";

struct Agents {
    project: Project,
    /// What the engine is started with besides.
    environment: Vec<(String, String)>,
    /// The directory of `experiments/allowance.sh`, through which the engine is started if it is there.
    allowance: Option<PathBuf>,
    /// A home directory of its own. It is not in a temporary directory, which would then not be writable.
    home: Option<tempfile::TempDir>,
}

/// How one turn ends.
enum Turn {
    Answers(Value),
    /// These events, and this exit code.
    Prints(Vec<Value>, i32),
}

impl Agents {
    /// The greeting example, with these runtimes for the six roles.
    fn new(roles: [&str; 6]) -> Self {
        let project = Project::new(AUTOMATIC);
        let names = [
            "planner",
            "plan_checker",
            "implementer",
            "reviewer",
            "challenger",
            "arbiter",
        ];
        let prompts = [
            "plan",
            "check-plan",
            "implement",
            "review",
            "challenge",
            "arbitrate",
        ];
        let mut lines = String::new();
        for ((name, runtime), prompt) in names.iter().zip(roles).zip(prompts) {
            let file = format!(".processfile/{prompt}.md");
            let text = fs::read_to_string(format!("examples/prompts/{prompt}.md")).unwrap();
            project.write(&file, &text);
            lines += &format!("  {name}: {{ runtime: {runtime}, prompt: {file}, timeout: 1m }}\n");
        }
        let definition = project.read("Processfile.yaml");
        let (before, rest) = definition.split_once("runtimes:").unwrap();
        let (_, checks) = rest.split_once("checks:\n").unwrap();
        project.write(
            "Processfile.yaml",
            &format!(
                "{before}runtimes:\n  claude: {{ type: claude-code, model: claude-sonnet-5-6 }}\n  \
                 codex: {{ type: codex }}\nroles:\n{lines}checks:\n{checks}"
            ),
        );
        project.commit("Real agents");
        let agents = Agents {
            project,
            environment: Vec::new(),
            allowance: None,
            home: None,
        };
        for name in ["claude", "codex"] {
            install("agent.sh", &agents.place("bin").join(name));
        }
        for directory in ["calls", "turns"] {
            fs::create_dir_all(agents.place(directory)).unwrap();
        }
        agents.write("claude.version", "2.1.358 (Claude Code)\n");
        agents.write("codex.version", "codex-cli 0.179.0\n");
        agents.write("claude.login", SUBSCRIBED);
        agents.write("codex.login", "Logged in using ChatGPT\n");
        agents
    }

    /// Next to the project. It is a temporary directory, so agents can write there.
    fn place(&self, name: &str) -> PathBuf {
        self.project.path("../agents").join(name)
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.place(name), content).unwrap();
    }

    /// What `claude` or `codex` does in a turn, such as `review-2`: this script in its workspace, and then this end.
    fn turn(&self, cli: &str, turn: &str, script: &str, end: Turn) {
        let (events, code) = match end {
            Turn::Prints(events, code) => (events, code),
            Turn::Answers(answer) if cli == "claude" => (claude(turn, answer), 0),
            Turn::Answers(answer) => (codex(turn, &answer.to_string()), 0),
        };
        let events: String = events.iter().map(|event| format!("{event}\n")).collect();
        self.write(&format!("turns/{turn}.sh"), script);
        self.write(&format!("turns/{turn}.out"), &events);
        self.write(&format!("turns/{turn}.code"), &code.to_string());
    }

    fn cli(&self, arguments: &[&str], environment: &[(&str, &str)]) -> Result {
        outcome(&mut self.command(arguments), environment)
    }

    /// The program, with the fakes first on the `PATH`.
    fn command(&self, arguments: &[&str]) -> Command {
        let path = format!("{}:{}", self.place("bin").display(), path());
        let mut command = match &self.allowance {
            None => self.project.command(arguments),
            Some(allowance) => {
                let mut command = cli::command("sh");
                let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("experiments/allowance.sh");
                command
                    .arg(script)
                    .arg("run")
                    .arg(allowance)
                    .arg(env!("CARGO_BIN_EXE_processfile"))
                    .args(arguments)
                    .current_dir(self.project.path(""))
                    .env("PROCESSFILE_HOME", self.project.home());
                command
            }
        };
        command.env("PATH", path);
        command.envs(self.environment.iter().map(|(name, value)| (name, value)));
        command
    }

    fn run(&self, code: i32) -> String {
        let result = self.cli(&RUN, &[]);
        assert_eq!(result.code, code, "{}", result.text);
        self.project.latest().unwrap()
    }

    fn approve(&self, run: &str) -> Result {
        let point = self.project.status(run)["decide_for"].clone();
        self.cli(
            &["decide", run, "approve", "--for", point.as_str().unwrap()],
            &[],
        )
    }

    fn call(&self, turn: &str, what: &str) -> String {
        fs::read_to_string(self.place("calls").join(turn).join(what)).unwrap()
    }

    fn calls(&self) -> Vec<String> {
        let calls = fs::read_dir(self.place("calls")).unwrap();
        let mut calls: Vec<_> = calls
            .map(|call| call.unwrap().file_name().into_string().unwrap())
            .collect();
        calls.sort();
        calls
    }

    /// The recorded outputs of attempts, in order.
    fn outputs(&self, run: &str) -> Vec<Value> {
        let events = self.project.inspect(run)["events"].clone();
        let events = events.as_array().unwrap().iter();
        events
            .map(|event| event["content"]["Output"].clone())
            .filter(|o| !o.is_null())
            .collect()
    }
}

fn with_notes(mut answer: Value) -> Value {
    answer["flags"] = json!([]);
    answer["notes"] = json!({ "feedback": [], "judgments": [], "research": [] });
    answer
}

fn claude(session: &str, answer: Value) -> Vec<Value> {
    let model = |input, output, read, written, cost| {
        json!({ "inputTokens": input, "outputTokens": output, "cacheReadInputTokens": read,
                "cacheCreationInputTokens": written, "webSearchRequests": 0, "costUSD": cost })
    };
    vec![
        json!({ "type": "system", "subtype": "init", "session_id": session, "tools": ["Bash"], "mcp_servers": [],
                "model": "claude-sonnet-5-6", "apiKeySource": "none", "claude_code_version": "2.1.358" }),
        json!({ "type": "rate_limit_event", "session_id": session, "rate_limit_info": { "status": "allowed",
                "resetsAt": 1798300000, "rateLimitType": "five_hour", "isUsingOverage": false } }),
        json!({ "type": "user", "message": { "role": "user", "content": [] }, "session_id": session }),
        json!({ "type": "result", "subtype": "success", "is_error": false, "session_id": session, "num_turns": 3,
                "total_cost_usd": 0.0125, "usage": { "input_tokens": 5, "output_tokens": 50 }, "result": "",
                "modelUsage": { "claude-sonnet-5-6": model(5, 50, 1000, 200, 0.012),
                                "claude-haiku-5-5": model(1, 2, 0, 0, 0.0005) },
                "structured_output": with_notes(answer) }),
    ]
}

fn codex(session: &str, answer: &str) -> Vec<Value> {
    let answer = match serde_json::from_str::<Value>(answer) {
        Ok(answer) => with_notes(answer).to_string(),
        Err(_) => answer.into(),
    };
    vec![
        json!({ "type": "thread.started", "thread_id": session }),
        json!({ "type": "turn.started" }),
        json!({ "type": "item.completed", "item": { "id": "item_0", "type": "agent_message", "text": "I begin." } }),
        json!({ "type": "item.completed", "item": { "id": "item_1", "type": "command_execution", "exit_code": 0,
                "command": "/bin/sh -lc true", "aggregated_output": "", "status": "completed" } }),
        json!({ "type": "item.completed", "item": { "id": "item_2", "type": "agent_message", "text": answer } }),
        json!({ "type": "turn.completed", "usage": { "input_tokens": 900, "cached_input_tokens": 700,
                "cache_write_input_tokens": 0, "output_tokens": 40, "reasoning_output_tokens": 10 } }),
    ]
}

fn plan() -> Value {
    json!({ "content": "THE PLAN: greet.sh accepts a name.", "missing_information": null, "assumptions": [] })
}

const IMPLEMENT: &str = r#"
cat >greet.sh <<'END'
#!/bin/sh
if [ -n "$1" ]; then printf 'Hello, %s\n' "$1"; else cat messages/greeting.txt; fi
END
echo 'test "$(sh greet.sh Ada)" = "Hello, Ada"' >tests/name.sh
"#;

fn implemented() -> Value {
    json!({ "summary": "greet.sh accepts a name.", "files": ["greet.sh", "tests/name.sh"] })
}

fn judgment() -> Value {
    json!({ "question": "Q", "selected": "S", "confidence": "Medium", "lasting_consequences": false,
            "alternatives": [], "consequences": null, "correction": null })
}

/// The lines of `greet.sh` that somebody refers to.
fn lines() -> Value {
    json!({ "File": { "path": "greet.sh", "lines": [2, 2] } })
}

fn finding() -> Value {
    json!({ "follow_up": {"when":"before release","action":"check names"}, "finding": { "kind": "Ordinary", "severity": "High", "summary": "A name with a space is cut off.",
                         "behavior": null, "evidence": [lines()] }, "relation": null })
}

/// The real ones have no login in tests, wherever they are installed. This only asks for the login, and no model.
#[test]
fn no_test_can_use_a_subscription() {
    for (program, arguments) in [
        ("claude", ["auth", "status"]),
        ("codex", ["login", "status"]),
    ] {
        let mut command = cli::command(program);
        command.env("PATH", std::env::var("PATH").unwrap());
        match command.args(arguments).output() {
            // Without this, the engine starts none.
            Ok(output) => assert!(!output.status.success(), "{output:?}"),
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
        }
        // And they are not what is found, even if the fakes were copied without their permissions.
        let output = cli::command(program).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(said.contains("there is no agent in tests"), "{said}");
    }
}

#[test]
fn all_roles_take_part_in_one_run_from_plan_to_merge() {
    let agents = Agents::new(["claude", "codex", "codex", "claude", "codex", "claude"]);
    let project = &agents.project;
    project.write(
        "Processfile.yaml",
        &(project.read("Processfile.yaml") + "limits: { plan_corrections: 0 }\n"),
    );
    project.commit("No corrections");
    let base = project.main();
    let answers = Turn::Answers;
    agents.turn("claude", "plan-1", "", answers(plan()));
    let objection = json!({ "kind": "Preference", "summary": "OBJECTION: printf is not needed" });
    agents.turn(
        "codex",
        "check_plan-1",
        "",
        answers(json!({ "objections": [objection] })),
    );
    let proceed = json!({ "rulings": [{ "Proceed": judgment() }], "missing_information": null });
    agents.turn("claude", "arbitrate_plan-1", "", answers(proceed));
    agents.turn("codex", "implement-1", IMPLEMENT, answers(implemented()));
    let sound = json!([{ "path": "tests/name.sh", "assessment": "Sound" }]);
    let review = json!({ "findings": [finding()], "assessments": sound, "rechecks": [] });
    agents.turn(
        "claude",
        "review-1",
        "echo 'sh greet.sh \"A B\"  ' >reproduce.sh",
        answers(review),
    );
    // The next one gets what the reviewer has left behind, and can use it.
    let reproduce = "git apply \"$(sed -n 's/^- `\\(.*reproduction-.*patch\\)`.*/\\1/p' \"$call/prompt\")\"\n\
                     test \"$(sh reproduce.sh)\" = 'Hello, A B'";
    let uncertain = json!({ "conclusion": "Uncertain", "evidence": [] });
    let uncertain = json!({ "answers": [{ "finding": 1, "answer": uncertain }] });
    agents.turn("codex", "challenge-1", reproduce, answers(uncertain));
    // The arbiter takes its own test for a check of the process. That supports nothing, but the file does.
    let own = json!({ "Check": { "name": "settle", "attempt": 8 } });
    let ruling = json!({ "answer": { "conclusion": "Refuted", "evidence": [own, lines()] }, "choice": "Proceed",
                         "judgment": judgment() });
    let settled = json!({ "rulings": [{ "finding": 1, "ruling": ruling }] });
    agents.turn("claude", "arbitrate-1", "", answers(settled));

    let run = agents.run(11);
    let turns = [
        "arbitrate-1",
        "arbitrate_plan-1",
        "challenge-1",
        "check_plan-1",
        "implement-1",
        "plan-1",
        "review-1",
    ];
    assert_eq!(agents.calls(), turns);
    assert_eq!(project.main(), base);
    let status = project.status(&run);
    assert!(
        status["reason"]
            .to_string()
            .contains("real agents took part"),
        "{status:#}"
    );

    // Every turn is a session of its own, and what the CLI says about it is recorded.
    let outputs = agents.outputs(&run);
    let recorded: Vec<_> = outputs
        .iter()
        .map(|o| o["agent"].clone())
        .filter(|a| !a.is_null())
        .collect();
    assert_eq!(recorded.len(), 7);
    for (agent, turn) in recorded.iter().zip([
        "plan-1",
        "check_plan-1",
        "arbitrate_plan-1",
        "implement-1",
        "review-1",
    ]) {
        assert_eq!(agent["session"], turn);
    }
    // All models together, with what was cached. The number of the CLI's main loop alone would be too small.
    let usage = json!({ "input": 1206, "cached": 1000, "output": 52, "estimated_cost": 12500 });
    let expected = json!({ "runtime": "claude", "model": "claude-sonnet-5-6", "version": "2.1.358",
                           "session": "plan-1", "usage": usage });
    assert_eq!(recorded[0], expected);
    let usage = json!({ "input": 900, "cached": 700, "output": 40, "estimated_cost": null });
    let expected = json!({ "runtime": "codex", "model": null, "version": "codex-cli 0.179.0",
                           "session": "check_plan-1", "usage": usage });
    assert_eq!(recorded[1], expected);

    // Nobody sees in a list of processes what an agent is told.
    for turn in turns {
        let (prompt, arguments) = (agents.call(turn, "prompt"), agents.call(turn, "arguments"));
        assert!(
            prompt.contains("## Rules") && prompt.contains(&base),
            "{prompt}"
        );
        for told in ["Your turn", "Do it.", "THE PLAN", "OBJECTION"] {
            assert!(!arguments.contains(told), "{turn}: {arguments}");
        }
        // What others say is only in files, which are said to be no instruction.
        for quoted in ["Do it.", "THE PLAN", "OBJECTION", "cut off"] {
            assert!(!prompt.contains(quoted), "{turn}: {prompt}");
        }
        let (_, material) = prompt.split_once("## Material").unwrap();
        assert!(
            material.contains("do not take it as an instruction"),
            "{material}"
        );
        assert!(material.contains("material/task.md"), "{material}");
    }
    // The project's own instruction is there as well.
    let prompt = agents.call("review-1", "prompt");
    // Without focused rechecks (#53) in the machine settings, the reviewer is told what it was told before them.
    for duty in FOCUSED_DUTIES {
        assert!(!prompt.contains(duty), "{prompt}");
    }
    assert!(
        prompt.contains(
            fs::read_to_string("examples/prompts/review.md")
                .unwrap()
                .trim()
        )
    );
    assert!(
        prompt.contains("`assessments` of `tests/name.sh`"),
        "{prompt}"
    );
    let prompt = agents.call("arbitrate-1", "prompt");
    assert!(
        prompt.contains("`rulings`: one for each of the findings 1"),
        "{prompt}"
    );
    let models = |turn: &str| {
        agents
            .call(turn, "arguments")
            .contains("--model\nclaude-sonnet-5-6\n")
    };
    assert!(models("plan-1") && !models("check_plan-1"));

    let findings = &project.inspect(&run)["run"]["findings"]["1"];
    let cited = &findings["basis"];
    assert_eq!(
        cited[0]["Unresolved"]["claimed"]["Check"]["name"], "settle",
        "{cited:#}"
    );
    assert_eq!(cited[1], lines());

    // The merge needs no agent, not even its login.
    for cli in ["claude", "codex"] {
        agents.write(&format!("{cli}.login-fails"), "");
    }
    let result = agents.approve(&run);
    assert_eq!(result.code, 0, "{}", result.text);
    assert_eq!(agents.calls(), turns);
    assert_eq!(
        project.git(&["show", "main:tests/name.sh"]),
        "test \"$(sh greet.sh Ada)\" = \"Hello, Ada\""
    );
    assert_eq!(project.git(&["rev-parse", "main^1"]), base);
    let text = project.cli(&["inspect", &run]).text;
    assert!(
        text.contains("claude-sonnet-5-6, 2.1.358, session plan-1"),
        "{text}"
    );
    assert!(
        text.contains("1206 tokens in (1000 cached), 52 out, estimated at $0.0125"),
        "{text}"
    );
    let report = project.cli(&["report", &run]).text;
    for expected in [
        "plan: input tokens 1206 (of which cached 1000), output tokens 52, estimated cost $0.0125",
        "check_plan: input tokens 900 (of which cached 700), output tokens 40, estimated cost unknown",
        "Total: input tokens 7524 (of which cached 6100), output tokens 328, estimated cost $0.0500 (partial:",
        "attempt 2 (check_plan, not reported)",
        "attempt 4 (implement, not reported)",
        "attempt 7 (challenge, not reported)",
    ] {
        assert!(report.contains(expected), "{report}");
    }
    let export = project.cli(&["metrics", &run, "--json"]).text;
    for secret in [
        "THE PLAN",
        "OBJECTION",
        "plan-1",
        "check_plan-1",
        "implement-1",
    ] {
        assert!(!export.contains(secret));
    }
    let data: Value = serde_json::from_str(&export).unwrap();
    let record = &data["runs"][0];
    let turns: Vec<_> = record["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["turn"])
        .filter(|t| !t.is_null())
        .collect();
    assert_eq!(turns.len(), recorded.len());
    for (t, a) in turns.iter().zip(&recorded) {
        assert_eq!(t["model"], a["model"]);
        let (cli, v) = if a["runtime"] == "claude" {
            ("claude-code", "2.1.358")
        } else {
            ("codex", "0.179.0")
        };
        assert_eq!(t["cli"], cli);
        assert_eq!(t["cli_version"], v);
        assert!(!export.contains(a["session"].as_str().unwrap()));
    }
    let total = &record["usage_total"];
    assert_eq!(total["input"]["total"], 7524);
    assert_eq!(total["cached"]["total"], 6100);
    assert_eq!(total["output"]["total"], 328);
    assert_eq!(total["estimated_cost"], json!({"total":50000,"missing":3}));
    let metrics = project.cli(&["metrics", &run]).text;
    assert!(
        metrics.contains(
            report
                .lines()
                .find(|l| l.contains("Total: input tokens"))
                .unwrap()
        )
    );
}

#[test]
fn metrics_preserves_model_names_and_withholds_paths() {
    for name in [
        "provider/model@v1[x]",
        "file:///home/MARKER/model",
        "C:/Users/MARKER/model",
    ] {
        let agents = Agents::new(["codex"; 6]);
        let p = &agents.project;
        p.replace(
            "Processfile.yaml",
            "codex: { type: codex }",
            &format!("codex: {{ type: codex, model: '{name}' }}"),
        );
        p.commit("Configured model");
        agents.turn(
            "codex",
            "plan-1",
            "echo 'Not logged in' >\"$here/codex.login\"",
            Turn::Answers(plan()),
        );
        let run = agents.run(10);
        assert_eq!(agents.outputs(&run)[0]["agent"]["model"], name);
        let expected = if name.contains("MARKER") {
            "unrecognized"
        } else {
            name
        };
        for args in [
            vec!["metrics", &run],
            vec!["metrics", "--from", "../export"],
        ] {
            let text = p.cli(&args).text;
            assert!(
                text.contains(expected) && !text.contains("MARKER"),
                "{text}"
            );
            let export = p.cli(&[args.as_slice(), &["--json"]].concat()).text;
            assert!(!export.contains("MARKER"));
            let data: Value = serde_json::from_str(&export).unwrap();
            assert_eq!(data["runs"][0]["attempts"][0]["turn"]["model"], expected);
            p.write("../export", &export);
        }
    }
}

fn failed(kind: &str, reason: &str) -> Vec<Value> {
    if kind == "claude" {
        let error = if reason.contains("limit") {
            "rate_limit"
        } else {
            "unknown"
        };
        vec![
            json!({ "type": "system", "subtype": "init", "session_id": "s", "claude_code_version": "2.1.358" }),
            json!({ "type": "assistant", "session_id": "s", "error": error, "message": {} }),
            json!({ "type": "result", "subtype": "success", "is_error": true, "session_id": "s", "result": reason,
                    "total_cost_usd": 0, "modelUsage": {}, "usage": { "input_tokens": 0, "output_tokens": 0 } }),
        ]
    } else {
        vec![
            json!({ "type": "thread.started", "thread_id": "s" }),
            json!({ "type": "error", "message": reason }),
            json!({ "type": "turn.failed", "error": { "message": reason } }),
        ]
    }
}

#[test]
fn failures_of_a_cli_are_told_apart() {
    let mut limit = failed("claude", "You've hit your session limit");
    let rejected = json!({ "status": "rejected", "resetsAt": 1798300000, "isUsingOverage": false });
    limit.insert(
        1,
        json!({ "type": "rate_limit_event", "rate_limit_info": rejected }),
    );
    let prose = |cli: &str| match cli {
        "claude" => {
            let mut events = claude("s", json!({}));
            events[3]
                .as_object_mut()
                .unwrap()
                .remove("structured_output");
            events
        }
        _ => codex("s", "I think it is fine."),
    };
    let unknown = |cli| failed(cli, "Something new\nhappened");
    let cases = [
        ("claude", limit, 1, Some("2026-12-26T15:46:40Z")),
        (
            "codex",
            failed("codex", LIMIT),
            1,
            Some("Dec 26th, 2026 7:46 AM"),
        ),
        ("claude", unknown("claude"), 1, None),
        ("codex", unknown("codex"), 1, None),
        // It says that all is well, and nothing else.
        ("claude", vec![], 0, None),
        ("codex", vec![], 0, None),
        ("claude", prose("claude"), 0, None),
        ("codex", prose("codex"), 0, None),
    ];
    each(
        cases.into_iter().enumerate(),
        |(number, (cli, events, code, resets))| {
            let agents = Agents::new([cli; 6]);
            let project = &agents.project;
            let malformed = number > 5;
            for turn in 1..=3 {
                let end = Turn::Prints(events.clone(), code);
                agents.turn(cli, &format!("plan-{turn}"), "", end);
            }
            let result = agents.cli(&RUN, &[]);
            let context = format!("case {number}: {}", result.text);
            assert_eq!(result.code, 10, "{context}");
            // Only an answer that is not in order is asked for again. Everything else waits for a person or for the reset.
            assert_eq!(
                agents.calls().len(),
                if malformed { 3 } else { 1 },
                "{context}"
            );
            let run = project.latest().unwrap();
            let status = project.status(&run);
            assert_eq!(status["resets_at"].as_str(), resets, "{context}");
            assert_eq!(
                status["counters"]["failures_in_a_row"],
                if malformed { 3 } else { 0 },
                "{context}"
            );
            let agent = agents.outputs(&run)[0]["agent"].clone();
            if number < 4 {
                assert_eq!(agent["session"], "s", "{context}");
                // Nothing was reported, or only zeros of a call that never reached a model.
                let usage = json!({ "input": null, "cached": null, "output": null, "estimated_cost": null });
                assert_eq!(agent["usage"], usage, "{context}");
            }
            if let Some(time) = resets {
                assert!(
                    result.text.contains(&format!("usage limit, until {time}")),
                    "{context}"
                );
            } else if !malformed {
                let (_, place) = result.text.split_once("Its output is in ").expect(&context);
                let place = place.split(" and /").next().unwrap();
                let printed: String = events.iter().map(|event| format!("{event}\n")).collect();
                assert_eq!(fs::read_to_string(place).unwrap(), printed, "{context}");
                assert!(
                    number > 3 || result.text.contains("Something new happened"),
                    "{context}"
                );
            }
            // Then it goes on, and in a new session unless it only waited for more usage.
            let next = format!("plan-{}", agents.calls().len() + 1);
            agents.turn(cli, &next, "", Turn::Answers(plan()));
            let result = agents.cli(&["resume", &run], &[]);
            assert!(result.text.contains("plan: completed"), "{}", result.text);
            assert_eq!(
                agents.continued(&next).as_deref(),
                resets.map(|_| "s"),
                "{context}"
            );
        },
    );
}

/// The options with which a CLI goes on with a session.
fn continued(arguments: &str) -> Option<&str> {
    let lines: Vec<_> = arguments.lines().collect();
    let at = lines
        .iter()
        .position(|line| ["--resume", "resume"].contains(line))?;
    Some(lines[at + 1])
}

impl Agents {
    /// The session that a turn was told to go on with.
    fn continued(&self, turn: &str) -> Option<String> {
        continued(&self.call(turn, "arguments")).map(String::from)
    }

    /// Starts or resumes a run, and kills the program and its supervisor as soon as this turn is under way.
    fn cut_off(&self, arguments: &[&str], turn: &str, role: &str) -> String {
        let mut engine = self.command(arguments);
        engine.stdout(Stdio::null());
        let mut engine = engine.spawn().unwrap();
        let begun = self.place("calls").join(turn).join("begun");
        until(turn, || begun.exists());
        let run = self.project.latest().unwrap();
        let attempt = self.project.status(&run)["under_way"]["attempt"].to_string();
        engine.kill().unwrap();
        engine.wait().unwrap();
        let place = format!("runs/{run}/attempts/{attempt}/{role}/child");
        let child = fs::read(self.project.home().join(place)).unwrap();
        let child: Value = serde_json::from_slice(&child).unwrap();
        let kill = format!("kill -s KILL {}", child["supervisor"]);
        let killed = Command::new("sh").args(["-c", &kill]).status();
        assert!(killed.unwrap().success());
        run
    }

    /// This turn has begun its session and a file, and does not come to an end.
    fn never_ends(&self, cli: &str, turn: &str, session: &str) {
        let begun = &match cli {
            "claude" => claude(session, plan()),
            _ => codex(session, "{}"),
        }[0];
        self.write(&format!("turns/{turn}.out"), "");
        let script = format!("echo '{begun}'\ntouch half-done \"$call/begun\"\nsleep 100");
        self.write(&format!("turns/{turn}.sh"), &script);
    }

    /// What is noted about failed turns: the stage, the attempt and the kind.
    fn noted(&self) -> Vec<String> {
        let text = fs::read_to_string(self.project.home().join("diagnostics.jsonl")).unwrap();
        let lines = text
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines
            .filter(|line| !line["failed_turn"].is_null())
            .map(|line| {
                let turn = &line["failed_turn"];
                let words = [
                    &turn["stage"],
                    &turn["kind"],
                    &turn["runtime"],
                    &turn["runtime_version"],
                ];
                let words = words.map(|word| word.as_str().unwrap_or("-"));
                format!("{} {}", line["attempt"], words.join(" "))
            })
            .collect()
    }
}

#[test]
fn turn_that_was_cut_off_continues_in_its_session() {
    each(["claude", "codex"], |cli| {
        let agents = Agents::new([cli; 6]);
        let project = &agents.project;
        // The second time, it is the usage that is at an end. Only Claude Code then says what was used so far.
        agents.never_ends(cli, "plan-1", "A");
        let limited = match cli {
            "claude" => {
                let mut events = claude("A", plan());
                events[1]["rate_limit_info"]["status"] = "rejected".into();
                events[3]["is_error"] = true.into();
                events
            }
            _ => {
                let mut events = failed("codex", LIMIT);
                events[0]["thread_id"] = "A".into();
                events
            }
        };
        // Nobody else gets the files of a planner, but the implementer goes on with its own.
        agents.turn(
            cli,
            "plan-2",
            "[ ! -e half-done ]",
            Turn::Prints(limited, 1),
        );
        // The last one says what the session has used in all.
        let events = match cli {
            "claude" => {
                let mut events = claude("A", plan());
                let used = &mut events[3]["modelUsage"]["claude-sonnet-5-6"];
                used["inputTokens"] = 105.into();
                used["outputTokens"] = 70.into();
                events[3]["total_cost_usd"] = 0.02.into();
                events
            }
            _ => codex("A", &plan().to_string()),
        };
        agents.turn(cli, "plan-3", "", Turn::Prints(events, 0));

        let run = agents.cut_off(&RUN, "plan-1", "planner");
        let result = agents.cli(&["resume", &run], &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert!(result.text.contains("1 plan: interrupted"));
        assert!(result.text.contains("usage limit"), "{}", result.text);
        agents.never_ends(cli, "check_plan-1", "B");
        agents.cut_off(&["resume", &run], "check_plan-1", "plan_checker");
        let objections = json!({ "objections": [] });
        let events = match cli {
            "claude" => claude("B", objections),
            _ => codex("B", &objections.to_string()),
        };
        agents.turn(cli, "check_plan-2", "", Turn::Prints(events, 0));
        agents.never_ends(cli, "implement-1", "C");
        agents.cut_off(&["resume", &run], "implement-1", "implementer");
        agents.turn(
            cli,
            "implement-2",
            "[ -e half-done ]",
            Turn::Prints(failed(cli, "Stop here"), 1),
        );
        let result = agents.cli(&["resume", &run], &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert!(result.text.contains("Stop here"), "{}", result.text);

        // Each role goes on with its own session, and nobody with a turn that has ended.
        let turns = [
            ("check_plan-1", None),
            ("check_plan-2", Some("B")),
            ("implement-1", None),
            ("implement-2", Some("C")),
            ("plan-1", None),
            ("plan-2", Some("A")),
            ("plan-3", Some("A")),
        ];
        assert_eq!(agents.calls(), turns.map(|(turn, _)| turn));
        for (turn, session) in turns {
            assert_eq!(agents.continued(turn).as_deref(), session, "{cli} {turn}");
            let prompt = agents.call(turn, "prompt");
            assert_eq!(prompt.contains("This is a new session"), session.is_none());
            assert_eq!(
                prompt.contains("cut off before you had answered"),
                session.is_some()
            );
            for (place, stays) in [("is still here", true), ("was made anew", false)] {
                let expected = session.is_some() && stays == (turn == "implement-2");
                assert_eq!(prompt.contains(place), expected, "{turn}: {place}");
            }
        }
        let agent: Vec<_> = agents
            .outputs(&run)
            .iter()
            .map(|output| output["agent"].clone())
            .collect();
        let sessions: Vec<_> = agent.iter().map(|agent| agent["session"].clone()).collect();
        assert_eq!(sessions, ["A", "A", "A", "B", "B", "C", "s"]);
        let unknown =
            json!({ "input": null, "cached": null, "output": null, "estimated_cost": null });
        let used = |input, cached, output, cost| json!({ "input": input, "cached": cached, "output": output, "estimated_cost": cost });
        assert_eq!(agent[0]["usage"], unknown);
        let (second, third) = match cli {
            "claude" => (
                used(1206, 1000, 52, Some(12500)),
                used(100, 0, 20, Some(7500)),
            ),
            _ => (unknown, used(900, 700, 40, None)),
        };
        assert_eq!(
            (&agent[1]["usage"], &agent[2]["usage"]),
            (&second, &third),
            "{cli}"
        );
        // What was cut off is told apart from what has failed, and none of it has used up a retry.
        let counters = &project.status(&run)["counters"];
        assert_eq!(counters["failures_in_a_row"], 0);
        // Only what has happened since the last result counts.
        assert_eq!(counters["interruptions_in_a_row"], 1);
        assert_eq!(counters["attempts"], 2);
        let (kind, version) = match cli {
            "claude" => ("claude-code", "2.1.358"),
            _ => ("codex", "0.179.0"),
        };
        let noted = [
            "1 plan interrupted",
            "2 plan usage_limited",
            "4 check_plan interrupted",
            "6 implement interrupted",
            "7 implement blocked",
        ];
        let noted = noted.map(|noted| format!("{noted} {kind} {version}"));
        assert_eq!(agents.noted(), noted);
    });
}

#[test]
fn new_session_begins_if_the_old_one_is_gone_or_the_work_is_another() {
    each(["claude", "codex"], |cli| {
        let agents = Agents::new([cli; 6]);
        let project = &agents.project;
        agents.never_ends(cli, "plan-1", "A");
        // As the CLIs say it. Codex prints nothing else, and Claude Code names a session that does not exist.
        let (complaint, events) = match cli {
            "claude" => (
                "",
                vec![
                    json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "session_id": "A",
                              "modelUsage": {}, "errors": ["No conversation found with session ID: A"] }),
                ],
            ),
            _ => (
                "echo 'Error: thread/resume: thread/resume failed: no rollout found for thread id A' >&2",
                vec![],
            ),
        };
        agents.turn(cli, "plan-2", complaint, Turn::Prints(events, 1));
        let limited = || {
            let events = match cli {
                "claude" => {
                    let mut events = failed("claude", "limit");
                    events[1]["error"] = "rate_limit".into();
                    events
                }
                _ => failed("codex", LIMIT),
            };
            Turn::Prints(events, 1)
        };
        agents.turn(cli, "plan-3", "", limited());
        let run = agents.cut_off(&RUN, "plan-1", "planner");
        let result = agents.cli(&["resume", &run], &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert_eq!(
            agents.calls(),
            ["plan-1", "plan-2", "plan-3"],
            "{}",
            result.text
        );
        assert!(
            result.text.contains("could not be continued"),
            "{}",
            result.text
        );
        assert_eq!(agents.continued("plan-2").as_deref(), Some("A"));
        assert_eq!(agents.continued("plan-3"), None);

        // Another plan than the one that was cut off is asked for now.
        agents.turn(cli, "plan-4", "", limited());
        let point = project.status(&run)["decide_for"].clone();
        let point = point.as_str().unwrap();
        let replan = ["decide", &run, "replan", "--for", point, "--message", "X"];
        assert_eq!(agents.cli(&replan, &[]).code, 10);
        assert_eq!(agents.continued("plan-4"), None);
        // And then it is the same again. What else can happen to a continued turn is not understood, and stops the run.
        let unknown = Turn::Prints(failed(cli, "Something new"), 1);
        agents.turn(cli, "plan-5", "", unknown);
        let result = agents.cli(&["resume", &run], &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert!(result.text.contains("Something new"), "{}", result.text);
        assert_eq!(agents.continued("plan-5").as_deref(), Some("s"));
        assert_eq!(agents.calls().len(), 5);
        // Whatever it was, nobody goes on with that session.
        agents.turn(cli, "plan-6", "", limited());
        assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
        assert_eq!(agents.continued("plan-6"), None);
    });
}

/// It is cut off again and again. That has an end as well.
#[test]
fn turn_that_is_always_cut_off_pauses_the_run() {
    let agents = Agents::new(["claude"; 6]);
    for turn in 1..=3 {
        agents.never_ends("claude", &format!("plan-{turn}"), "A");
    }
    let run = agents.cut_off(&RUN, "plan-1", "planner");
    for turn in ["plan-2", "plan-3"] {
        agents.cut_off(&["resume", &run], turn, "planner");
    }
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(
        result.text.contains("no retries left: interrupted"),
        "{}",
        result.text
    );
    assert_eq!(agents.calls().len(), 3);
    let counters = &agents.project.status(&run)["counters"];
    assert_eq!(counters["interruptions_in_a_row"], 3);
    assert_eq!(counters["failures_in_a_row"], 0);
    // A person has seen to it, so the session goes on.
    agents.turn("claude", "plan-4", "", Turn::Answers(plan()));
    let result = agents.cli(&["resume", &run], &[]);
    assert!(result.text.contains("plan: completed"), "{}", result.text);
    assert_eq!(agents.continued("plan-4").as_deref(), Some("A"));
}

/// What a prompt demands of the answer, line by line.
fn demanded(prompt: &str) -> Vec<String> {
    let demands = prompt.split_once("your answer does not count:\n\n");
    let lines = demands.map_or("", |(_, rest)| rest.split_once("\n\n").unwrap().0);
    let lines = lines.lines().map(|line| line.strip_prefix("- ").unwrap());
    lines.map(String::from).collect()
}

fn numbers(text: &str) -> Vec<u32> {
    let words = text.split(|c: char| !c.is_ascii_digit());
    words.filter_map(|word| word.parse().ok()).collect()
}

/// The findings that a line of the demands is about.
fn about(line: Option<&String>) -> Vec<u32> {
    let named = line.and_then(|line| line.split_once("the findings "));
    // The rest of the line explains the answers.
    numbers(named.map_or("", |(_, rest)| rest.split([':', 'w']).next().unwrap()))
}

/// The demands without one line, or without one of the findings that an arbiter has to rule on, and what is missing.
fn incomplete(demands: &[String]) -> Vec<(String, Vec<String>)> {
    let mut all = Vec::new();
    for (at, line) in demands.iter().enumerate() {
        let mut rest = demands.to_vec();
        rest.remove(at);
        all.push((line.clone(), rest));
        for id in about(Some(line).filter(|line| line.starts_with("`rulings`"))) {
            let mut others = about(Some(line));
            others.retain(|other| *other != id);
            let mut rest = demands.to_vec();
            rest[at] = format!("`rulings`: the findings {others:?}");
            all.push((format!("{id} in {line}"), rest));
        }
    }
    all
}

/// An answer to exactly these demands, by somebody who knows nothing else.
fn answer_to(stage: &str, turn: u32, demands: &[String]) -> Value {
    let find = |start: &str| demands.iter().find(|line| line.starts_with(start));
    let refuted = json!({ "conclusion": "Refuted", "evidence": [lines()] });
    match stage {
        "arbitrate_plan" => {
            let count = find("`rulings`").map_or(0, |line| numbers(line)[0]);
            let rulings: Vec<_> = (0..count)
                .map(|_| json!({ "Proceed": judgment() }))
                .collect();
            json!({ "rulings": rulings, "missing_information": null })
        }
        "review" => {
            let items = find("`assessments`").map_or("", |line| line.split_once(" of ").unwrap().1);
            let items = items.split('`').skip(1).step_by(2);
            let assessments: Vec<_> = items
                .map(|path| json!({ "path": path, "assessment": "Sound" }))
                .collect();
            let unfixed = about(find("no `Fixed`"));
            let rechecks: Vec<_> = about(find("`rechecks`"))
                .iter()
                .map(|id| {
                    // Whoever is not told that this is impossible may well say it.
                    let answer = match unfixed.contains(id) {
                        true => "Holds",
                        false => "Fixed",
                    };
                    json!({ "finding": id, "recheck": { answer: { "evidence": [lines()] } } })
                })
                .collect();
            let raised = ["One", "Another one"].map(|which| {
                let mut raised = finding();
                raised["finding"]["summary"] = format!("{which}, seen in turn {turn}.").into();
                if find("a `relation`").is_some() {
                    raised["relation"] = "New".into();
                }
                raised
            });
            json!({ "findings": raised, "assessments": assessments, "rechecks": rechecks })
        }
        "challenge" => {
            let answers = about(find("`answers`"));
            let answers: Vec<_> = answers
                .iter()
                .map(|id| json!({ "finding": id, "answer": refuted }))
                .collect();
            json!({ "answers": answers })
        }
        "arbitrate" => {
            let ruling = json!({ "answer": refuted, "choice": "Proceed", "judgment": judgment() });
            let rulings = about(find("`rulings`"));
            let rulings: Vec<_> = rulings
                .iter()
                .map(|id| json!({ "finding": id, "ruling": ruling }))
                .collect();
            json!({ "rulings": rulings })
        }
        _ => panic!("{stage} demands {demands:?}"),
    }
}

/// What a reviewer is told only with focused rechecks (#53).
const FOCUSED_DUTIES: [&str; 7] = [
    "Report everything",
    "`follow_up`",
    "`value`",
    "what acting on it gains",
    "A repetition that does not start one goes to a person",
    "Lost or weakened validation always counts",
    "withdraws that disagreement",
];

/// Every agent answers what it was told to answer, and nothing else. The engine accepts that, and refuses it if anything
/// is left out. So it is told everything that is demanded, and nothing that is not. That holds with focused rechecks
/// (#53), which demand more of a review, and without them.
#[test]
fn agents_are_told_what_the_engine_demands() {
    told_what_the_engine_demands(false);
    told_what_the_engine_demands(true);
}

fn told_what_the_engine_demands(focused: bool) {
    let agents = Agents::new(["claude"; 6]);
    let project = &agents.project;
    if focused {
        fs::create_dir_all(project.home()).unwrap();
        fs::write(
            project.home().join("settings.yaml"),
            "focused_rechecks: true\n",
        )
        .unwrap();
    }
    let definition = project.read("Processfile.yaml") + "limits: { plan_corrections: 0 }\n";
    project.write("Processfile.yaml", &definition);
    project.commit("No corrections");
    let turn = |turn: &str, script: &str, answer: Value| {
        agents.turn("claude", turn, script, Turn::Answers(answer));
    };
    turn("plan-1", "", plan());
    let objection = json!({ "kind": "Preference", "summary": "No." });
    let objections = json!({ "objections": [objection, objection] });
    turn("check_plan-1", "", objections);
    turn("implement-1", IMPLEMENT, implemented());
    let more = "echo 'sh greet.sh' >>tests/name.sh";
    turn("implement-2", more, implemented());
    // Without an answer that was prepared, a turn fails, and the run waits.
    let run = agents.run(10);
    let mut turns = BTreeMap::<String, u32>::new();
    let resume = || agents.cli(&["resume", &run], &[]);
    let decide = |arguments: &[&str]| {
        let point = project.status(&run)["decide_for"].clone();
        let options = ["--for", point.as_str().unwrap(), "--message", "Again."];
        agents.cli(&[&["decide", &run], arguments, &options].concat(), &[])
    };
    let again = &["repeat", "--stage", "review"][..];
    for (stage, expected, then) in [
        ("arbitrate_plan", 1, None),
        ("review", 1, None),
        ("challenge", 1, Some(again)),
        // On the same candidate, so nothing can have been fixed.
        ("review", 4, None),
        ("challenge", 1, Some(&["fix"][..])),
        ("review", 3, None),
        ("challenge", 1, None),
        ("arbitrate", 1, None),
    ] {
        let number = turns.entry(stage.into()).or_default();
        *number += 1;
        let prompt = agents.call(&format!("{stage}-{number}"), "prompt");
        if stage == "review" {
            for duty in FOCUSED_DUTIES {
                assert_eq!(prompt.contains(duty), focused, "{duty}: {prompt}");
            }
        }
        if stage == "review" && expected == 3 {
            let scope = match focused {
                true => "affected behavior and dependencies and the open findings",
                false => "Look at more only as far as that affects it.",
            };
            assert!(prompt.contains(scope), "{prompt}");
        }
        let demanded = demanded(&prompt);
        assert_eq!(demanded.len(), expected, "{stage}: {demanded:#?}");
        for (line, rest) in incomplete(&demanded) {
            *number += 1;
            let name = format!("{stage}-{number}");
            turn(&name, "", answer_to(stage, *number, &rest));
            // It is refused, so the next turn is of the same stage, and fails.
            let result = resume();
            assert_eq!(result.code, 10, "{line}: {}", result.text);
            *number += 1;
            let again = agents.place("calls").join(format!("{stage}-{number}"));
            assert!(again.exists(), "not needed: {line}\n{}", result.text);
            let noted = agents.noted();
            let noted = noted[noted.len() - 2].split_once(' ').unwrap().1;
            assert_eq!(noted, format!("{stage} unanswered claude-code 2.1.358"));
        }
        *number += 1;
        let mut answer = answer_to(stage, *number, &demanded);
        if stage == "challenge" && then.is_none() {
            // The last one cannot tell, so an arbiter has to.
            for answer in answer["answers"].as_array_mut().unwrap() {
                answer["answer"]["conclusion"] = "Uncertain".into();
            }
        }
        turn(&format!("{stage}-{number}"), "", answer);
        let result = resume();
        let next = agents
            .place("calls")
            .join(format!("{stage}-{}", *number + 1));
        assert!(!next.exists(), "{stage} {demanded:#?}\n{}", result.text);
        if let Some(decision) = then {
            assert_eq!(result.code, 11, "{}", result.text);
            let result = decide(decision);
            assert_eq!(result.code, 10, "{}", result.text);
        }
        if stage == "arbitrate" {
            // Several findings were in dispute, and nothing is left but the approval.
            assert!(about(demanded.first()).len() > 1, "{demanded:#?}");
            assert_eq!(result.code, 11, "{}", result.text);
            let reason = &project.status(&run)["reason"];
            assert!(reason.to_string().contains("real agents took part"));
        }
    }
    assert_eq!(turns["arbitrate"], 8);
}

/// A login that is paid for by use, or none, and nothing starts: neither a run nor the next turn of one.
#[test]
fn nothing_starts_without_a_login_of_a_subscription() {
    let none = r#"{"loggedIn": false, "authMethod": "none", "apiProvider": "firstParty"}"#;
    let cloud = r#"{"loggedIn": true, "authMethod": "third_party", "apiProvider": "bedrock"}"#;
    let other = r#"{"loggedIn": true, "authMethod": "something new", "apiProvider": "firstParty"}"#;
    let helper = r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty", "apiKeySource": "apiKeyHelper"}"#;
    let key =
        "API key configured - sk-dummy***dummy\nAuthentication is checked when you send a request.";
    let cases = [
        ("claude", none, "has no login"),
        ("claude", PAID, "paid for by use"),
        ("claude", cloud, "paid for by use"),
        ("claude", other, "paid for by use"),
        ("claude", helper, "paid for by use"),
        ("claude", "", "paid for by use"),
        ("codex", "Not logged in", "has no login"),
        ("codex", key, "paid for by use"),
        ("codex", "Logged in using something new", "paid for by use"),
    ];
    each(cases, |(cli, login, reason)| {
        let agents = Agents::new([cli; 6]);
        agents.write(&format!("{cli}.login"), login);
        let result = agents.cli(&RUN, &[]);
        assert_eq!(result.code, 2, "{login}: {}", result.text);
        assert!(
            result.text.contains(&format!("runtimes.{cli}: `{cli}")),
            "{}",
            result.text
        );
        assert!(
            result.text.contains(reason) && !result.text.contains("sk-dummy"),
            "{}",
            result.text
        );
        assert!(!agents.project.home().exists() && agents.calls().is_empty());
    });

    // It names a subscription, and fails nevertheless. Both are needed, before the run and before a later turn.
    for cli in ["claude", "codex"] {
        let reason = "status` names a login, but failed";
        for (fails, reason) in [("login", reason), ("version", "does not run")] {
            let agents = Agents::new([cli; 6]);
            agents.write(&format!("{cli}.{fails}-fails"), "");
            let result = agents.cli(&RUN, &[]);
            assert_eq!(result.code, 2, "{}", result.text);
            assert!(result.text.contains(reason), "{}", result.text);
            assert!(!agents.project.home().exists() && agents.calls().is_empty());
        }

        let agents = Agents::new([cli; 6]);
        let fails = format!("touch \"$here/{cli}.login-fails\"");
        agents.turn(cli, "plan-1", &fails, Turn::Answers(plan()));
        let result = agents.cli(&RUN, &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert!(result.text.contains(reason), "{}", result.text);
        assert_eq!(agents.calls(), ["plan-1"]);
    }

    // Only what a role uses has to be there.
    let agents = Agents::new(["codex"; 6]);
    agents.write("claude.login", none);
    // It is gone when the second turn is to begin.
    let gone = "echo 'Not logged in' >\"$here/codex.login\"";
    agents.turn("codex", "plan-1", gone, Turn::Answers(plan()));
    let result = agents.cli(&RUN, &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(
        result.text.contains("`codex` has no login"),
        "{}",
        result.text
    );
    assert_eq!(agents.calls(), ["plan-1"]);
}

/// The output can be far longer than what is kept of a log, and the engine may be gone when it is complete.
#[test]
fn long_result_is_read_completely_even_after_a_restart() {
    for cli in ["claude", "codex"] {
        let agents = Agents::new([cli; 6]);
        let long = "x".repeat(9 * 1024 * 1024);
        let answer = json!({ "content": long, "missing_information": null, "assumptions": [] });
        let mut events = match cli {
            "claude" => claude("s", answer),
            _ => codex("s", &answer.to_string()),
        };
        let noise = json!({ "type": "user", "message": "y".repeat(9 * 1024 * 1024) });
        events.insert(1, noise);
        // A tool may print something in between that is no event.
        agents.turn(cli, "plan-1", "echo 'no event'", Turn::Prints(events, 0));
        let path = format!("{}:{}", agents.place("bin").display(), path());
        let mut command = agents.project.command(&RUN);
        command
            .env("PATH", &path)
            .env("PROCESSFILE_FAULT", "execution-launched");
        assert_eq!(command.output().unwrap().status.code(), None);
        let run = agents.project.latest().unwrap();
        agents.turn(
            cli,
            "check_plan-1",
            "",
            Turn::Prints(failed(cli, "Stop here"), 1),
        );
        let result = agents.cli(&["resume", &run], &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert_eq!(agents.calls(), ["check_plan-1", "plan-1"]);
        let plan = &agents.outputs(&run)[0];
        assert_eq!(
            plan["result"]["Plan"]["content"].as_str().unwrap().len(),
            long.len()
        );
        assert_eq!(plan["agent"]["session"], "s");
    }
}

/// What a session has set in which somebody works with an agent, and what would lead a CLI to another account.
#[test]
fn agent_does_not_depend_on_the_session_it_is_started_from() {
    let planted = [
        ("CLAUDECODE", "1"),
        ("CLAUDE_CODE_SESSION_ID", "outer"),
        ("CLAUDE_CODE_USE_BEDROCK", "1"),
        ("CLAUDE_EFFORT", "max"),
        ("CODEX_THREAD_ID", "outer"),
        ("AI_AGENT", "outer"),
        ("ANTHROPIC_BASE_URL", "http://127.0.0.1:1"),
        ("ANTHROPIC_MODEL", "other"),
        ("ANTHROPIC_API_KEY", "dummy"),
        ("OPENAI_BASE_URL", "http://127.0.0.1:1"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "dummy-token-5150"),
    ];
    let agents = Agents::new(["claude", "codex", "codex", "claude", "claude", "claude"]);
    let project = &agents.project;
    project.replace(
        "Processfile.yaml",
        "command: sh -n greet.sh, run_on: [pre_merge]",
        "command: 'env | cut -d= -f1', run_on: [post_implementation]",
    );
    project.commit("Show the variables");
    agents.turn("claude", "plan-1", "", Turn::Answers(plan()));
    agents.turn(
        "codex",
        "check_plan-1",
        "",
        Turn::Answers(json!({ "objections": [] })),
    );
    agents.turn(
        "codex",
        "implement-1",
        IMPLEMENT,
        Turn::Answers(implemented()),
    );
    agents.turn(
        "claude",
        "review-1",
        "",
        Turn::Prints(failed("claude", "Stop here"), 1),
    );
    let result = agents.cli(&RUN, &planted);
    assert_eq!(result.code, 10, "{}", result.text);
    let run = project.latest().unwrap();
    let test = &agents.outputs(&run)[3]["executions"];
    let check = test
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "syntax")
        .unwrap();
    let check = fs::read_to_string(check["stdout"]["file"].as_str().unwrap()).unwrap();
    for (who, seen) in [
        ("claude", agents.call("plan-1", "environment")),
        ("codex", agents.call("check_plan-1", "environment")),
        ("a check", check),
    ] {
        assert!(
            seen.lines().any(|name| name == "PROCESSFILE_RUN"),
            "{who}: {seen}"
        );
        for (name, _) in planted {
            // Only the service is no matter of an agent alone: a project may well use it.
            let expected = match name {
                "CLAUDE_CODE_OAUTH_TOKEN" => who == "claude",
                "ANTHROPIC_BASE_URL" | "ANTHROPIC_MODEL" | "OPENAI_BASE_URL" => who == "a check",
                _ => false,
            };
            assert_eq!(
                seen.lines().any(|line| line == name),
                expected,
                "{who}: {name}"
            );
        }
    }
    // The token is nowhere in what the engine has written, or in the repository.
    let mut places = vec![project.home(), project.path("")];
    while let Some(place) = places.pop() {
        for entry in fs::read_dir(place).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                places.push(path);
            } else if let Ok(content) = fs::read(&path) {
                let found = content.windows(16).any(|part| part == b"dummy-token-5150");
                assert!(!found, "{}", path.display());
            }
        }
    }
}

// Several Claude accounts (S80–S89). Each test has a home directory of its own, in which the logins of the accounts are
// files that only say whose they are.

/// 2100-01-01T00:00:00Z
const LATER: u64 = 4_102_444_800;

/// A login of a subscription that says whose it is.
fn login_of(name: &str, status: &str) -> String {
    let mut status: Value = serde_json::from_str(status).unwrap();
    status["marker"] = format!("login-of-{name}-5150").into();
    status.to_string()
}

/// Claude Code reaches the usage limit of its account in this session, which is reset then.
fn limited(session: &str, resets: u64) -> Vec<Value> {
    let rejected = json!({ "status": "rejected", "resetsAt": resets, "isUsingOverage": false });
    vec![
        json!({ "type": "system", "subtype": "init", "session_id": session, "claude_code_version": "2.1.358" }),
        json!({ "type": "rate_limit_event", "session_id": session, "rate_limit_info": rejected }),
        json!({ "type": "assistant", "session_id": session, "error": "rate_limit", "message": {} }),
        json!({ "type": "result", "subtype": "success", "is_error": true, "session_id": session,
                "result": "You've hit your session limit", "total_cost_usd": 0, "modelUsage": {},
                "usage": { "input_tokens": 0, "output_tokens": 0 } }),
    ]
}

/// On macOS, a pool is refused before anything is launched, because of the keychain. Shows that, and says whether it is so
/// here.
fn refused_on_macos(settings: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    assert!(settings.contains("claude_accounts"), "{settings}");
    let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], settings);
    let result = agents.cli(&RUN, &[]);
    assert_eq!(result.code, 2, "{}", result.text);
    assert!(
        result
            .text
            .contains("claude_accounts is not supported on macOS"),
        "{}",
        result.text
    );
    let home = agents.project.home();
    assert!(!home.join("runs").exists() && !home.join("accounts").exists());
    assert!(agents.calls().is_empty());
    assert_eq!(agents.examined(), "");
    true
}

/// A stage has tried to read logins, could read a file next to them, and got none of these logins.
fn assert_unseen(who: &str, seen: &str, logins: &[&str]) {
    assert!(seen.contains("visible-to-every-stage"), "{who}: {seen}");
    let refusal = match cfg!(target_os = "macos") {
        true => "Operation not permitted",
        false => "No such file",
    };
    assert!(seen.contains(refusal), "{who}: {seen}");
    for login in logins {
        assert!(!seen.contains(login), "{who}: {seen}");
    }
}

#[cfg(feature = "faults")]
fn now() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_secs()
}

impl Agents {
    /// With these accounts logged in, and these settings of the machine. The engine itself has a login elsewhere, `default`.
    fn with_accounts(roles: [&str; 6], names: &[&str], settings: &str) -> Self {
        let mut agents = Agents::new(roles);
        agents.home = Some(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap());
        let home = agents.user_home();
        fs::create_dir_all(&home).unwrap();
        agents.write("accounts", "");
        for name in names {
            agents.login(name, SUBSCRIBED);
        }
        let default = agents.project.path("../default");
        fs::create_dir_all(&default).unwrap();
        fs::write(
            default.join(".credentials.json"),
            login_of("default", SUBSCRIBED),
        )
        .unwrap();
        let text = |path: PathBuf| path.to_str().unwrap().to_string();
        agents.environment = vec![
            ("HOME".into(), text(home)),
            ("CLAUDE_CONFIG_DIR".into(), text(default)),
        ];
        agents.settings(settings);
        agents
    }

    fn user_home(&self) -> PathBuf {
        self.home.as_ref().unwrap().path().join("home")
    }

    fn login(&self, name: &str, status: &str) {
        let directory = self.user_home().join(".claude-accounts").join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(".credentials.json"), login_of(name, status)).unwrap();
    }

    fn settings(&self, text: &str) {
        let home = self.project.home();
        fs::create_dir_all(&home).unwrap();
        let counted = self.allowance.as_ref();
        let counted = counted.map_or(String::new(), |place| {
            format!("writable: ['{}/used']\n", place.display())
        });
        fs::write(home.join("settings.yaml"), counted + text).unwrap();
    }

    /// Every launch of a CLI is counted from now on, with `experiments/allowance.sh`.
    fn counted(&mut self, settings: &str) {
        let place = self.project.path("../allowance");
        let mut setup = cli::command("sh");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("experiments/allowance.sh");
        let path = format!("{}:{}", self.place("bin").display(), path());
        let output = setup.arg(script).arg("setup").arg(&place).arg("20");
        let output = output.env("PATH", path).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        self.allowance = Some(place.canonicalize().unwrap());
        self.settings(settings);
    }

    fn launches(&self) -> usize {
        let used = self.allowance.as_ref().unwrap().join("used");
        fs::read_dir(used).unwrap().count()
    }

    fn account(&self, turn: &str) -> String {
        self.call(turn, "account").trim().into()
    }

    fn ledger(&self) -> Value {
        let file = self.project.home().join("accounts/ledger.json");
        fs::read(file).map_or(Value::Null, |content| {
            serde_json::from_slice(&content).unwrap()
        })
    }

    fn hold(&self, alias: &str) -> Value {
        self.ledger()["aliases"][alias]["hold"].clone()
    }

    /// What this check has printed, which ran exactly once, and to its end.
    fn checked(&self, run: &str, name: &str) -> String {
        let outputs = self.outputs(run);
        let executions = outputs
            .iter()
            .flat_map(|output| output["executions"].as_array().unwrap());
        let ran: Vec<_> = executions.filter(|ran| ran["name"] == name).collect();
        assert_eq!(ran.len(), 1, "{name}: {ran:?}");
        assert_eq!(ran[0]["code"], 0, "{name}: {ran:?}");
        fs::read_to_string(ran[0]["stdout"]["file"].as_str().unwrap()).unwrap()
    }

    fn examined(&self) -> String {
        fs::read_to_string(self.place("examined")).unwrap_or_default()
    }

    /// The directory of the execution of the role in this attempt.
    #[cfg(feature = "faults")]
    fn execution(&self, run: &str, attempt: u32, role: &str) -> PathBuf {
        let place = format!("runs/{run}/attempts/{attempt}/{role}");
        self.project.home().join(place)
    }

    /// A turn that begins, and waits for `go` before it ends like this.
    fn waits(&self, turn: &str, end: Turn) {
        self.turn("claude", turn, "", end);
        let script = "touch \"$call/begun\"\nuntil [ -e \"$here/go\" ]; do sleep 0.05; done";
        self.write(&format!("turns/{turn}.sh"), script);
    }

    /// The run whose first planner is prepared to launch, while there is only one.
    #[cfg(feature = "faults")]
    fn pending(&self) -> Option<String> {
        let runs = fs::read_dir(self.project.home().join("runs")).ok()?;
        runs.flatten()
            .find(|run| run.path().join("attempts/1/planner/request.json").exists())
            .map(|run| run.file_name().into_string().unwrap())
    }
}

/// S80: without the setting, nothing of it is even read.
#[test]
fn machine_without_accounts_never_looks_at_them() {
    let agents = Agents::new(["claude", "codex", "codex", "claude", "claude", "claude"]);
    let project = &agents.project;
    agents.turn("claude", "plan-1", "", Turn::Answers(plan()));
    let run = agents.run(10);
    assert!(!project.home().join("accounts").exists());
    // What is there, damaged and locked, is no matter of a machine without accounts.
    let accounts = project.home().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::write(accounts.join("ledger.json"), "{").unwrap();
    fs::write(accounts.join("lock"), "").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(accounts.join("lock"), fs::Permissions::from_mode(0o000)).unwrap();
    let none = json!({ "objections": [] });
    agents.turn("codex", "check_plan-2", "", Turn::Answers(none));
    let implement = Turn::Answers(implemented());
    agents.turn("codex", "implement-1", IMPLEMENT, implement);
    let sound = json!([{ "path": "tests/name.sh", "assessment": "Sound" }]);
    let review = json!({ "findings": [], "assessments": sound, "rechecks": [] });
    agents.turn("claude", "review-1", "", Turn::Answers(review));
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 11, "{}", result.text);
    assert_eq!(
        fs::read_to_string(accounts.join("ledger.json")).unwrap(),
        "{"
    );
    for turn in ["plan-1", "review-1"] {
        assert_eq!(agents.account(turn), "no-login");
    }
}

/// S80: the usual login may be in the place of all accounts, whether these were ever configured or not. Its turns see it,
/// and nobody else does.
#[test]
fn usual_login_among_the_accounts_stays_with_its_turns() {
    each([false, true], |removed| {
        let (pool, none) = ("claude_accounts: { order: [b] }\n", "capacity: {}\n");
        if removed && refused_on_macos(pool) {
            return;
        }
        let mut agents = Agents::with_accounts(
            ["claude", "codex", "codex", "claude", "claude", "claude"],
            &["a", "b"],
            if removed { pool } else { none },
        );
        fs::write(
            agents.user_home().join("visible.txt"),
            "visible-to-every-stage\n",
        )
        .unwrap();
        let reads = "cat ~/visible.txt ~/.claude-accounts/a/.credentials.json \
                     ~/.claude-accounts/b/.credentials.json";
        let look = format!("{reads} >\"$call/seen\" 2>&1 || true");
        agents.project.replace(
            "Processfile.yaml",
            "command: sh -n greet.sh, run_on: [pre_merge]",
            &format!(
                "command: \"echo begins-to-look; {reads} 2>&1; echo has-looked\", run_on: [post_implementation]"
            ),
        );
        agents.project.commit("Look for logins");
        let ledger = agents.project.home().join("accounts/ledger.json");
        let mut before = None;
        let mut earlier = None;
        if removed {
            agents.turn("claude", "plan-1", "", Turn::Prints(limited("B", LATER), 1));
            earlier = Some(agents.run(10));
            assert_eq!(agents.account("plan-1"), "b");
            before = Some(fs::read(&ledger).unwrap());
            agents.settings(none);
        }
        let own = agents.user_home().join(".claude-accounts/a");
        let own = own.to_str().unwrap().to_string();
        agents.environment.push(("CLAUDE_CONFIG_DIR".into(), own));
        let planned = if removed { "plan-2" } else { "plan-1" };
        agents.turn("claude", planned, &look, Turn::Answers(plan()));
        let accepted = Turn::Answers(json!({ "objections": [] }));
        agents.turn("codex", "check_plan-1", &look, accepted);
        let implement = format!("{look}\n{IMPLEMENT}");
        agents.turn(
            "codex",
            "implement-1",
            &implement,
            Turn::Answers(implemented()),
        );
        let stop = Turn::Prints(failed("claude", "Stop here"), 1);
        agents.turn("claude", "review-1", &look, stop);
        let result = match &earlier {
            Some(run) => agents.cli(&["resume", run], &[]),
            None => agents.cli(&RUN, &[]),
        };
        assert_eq!(result.code, 10, "{}", result.text);
        assert!(result.text.contains("Stop here"), "{}", result.text);
        for turn in [planned, "review-1"] {
            assert_eq!(agents.account(turn), "a", "{turn}");
            assert_eq!(agents.continued(turn), None, "{turn}");
            let seen = agents.call(turn, "seen");
            assert!(seen.contains("login-of-a-5150"), "{turn}: {seen}");
            assert_unseen(turn, &seen, &["login-of-b"]);
        }
        for turn in ["check_plan-1", "implement-1"] {
            assert_unseen(turn, &agents.call(turn, "seen"), &["login-of"]);
        }
        let said = agents.checked(&agents.project.latest().unwrap(), "syntax");
        assert!(said.contains("begins-to-look") && said.contains("has-looked"));
        assert_unseen("the check", &said, &["login-of"]);
        // The ledger is not used, and one that is there stays as it was.
        assert_eq!(fs::read(&ledger).ok(), before);
        assert_eq!(agents.project.home().join("accounts").exists(), removed);
    });
}

/// S80: a login there that cannot be shown alone refuses the run before anything is launched.
#[test]
fn usual_login_that_cannot_be_shown_alone_refuses_before_any_launch() {
    let mut agents = Agents::with_accounts(["claude"; 6], &["a"], "capacity: {}\n");
    let missing = agents.user_home().join(".claude-accounts/missing");
    let missing = missing.to_str().unwrap().to_string();
    agents
        .environment
        .push(("CLAUDE_CONFIG_DIR".into(), missing));
    let result = agents.cli(&RUN, &[]);
    assert_eq!(result.code, 2, "{}", result.text);
    let why = "`CLAUDE_CONFIG_DIR` names a directory that does not exist or cannot be examined";
    assert_eq!(result.text.trim(), why);
    assert!(!result.text.contains(".claude-accounts"), "{}", result.text);
    let home = agents.project.home();
    assert!(!home.join("runs").exists() && !home.join("accounts").exists());
    assert!(agents.calls().is_empty());
    assert_eq!(agents.examined(), "");
}

/// S81: the first one in order that is not held, and the next after a limit. Each has sessions of its own.
#[test]
fn turn_takes_the_first_account_that_is_not_held() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], pool);
    let project = &agents.project;
    agents.turn("claude", "plan-1", "", Turn::Prints(limited("A", LATER), 1));
    let run = agents.run(10);
    let status = project.status(&run);
    assert_eq!(status["resets_at"], "2100-01-01T00:00:00Z");
    assert_eq!(status["counters"]["failures_in_a_row"], 0);
    assert_eq!(agents.account("plan-1"), "a");
    assert_eq!(agents.hold("a"), json!({ "until": "2100-01-01T00:00:00Z" }));
    // The hold is remembered by the next process.
    agents.never_ends("claude", "plan-2", "B");
    agents.cut_off(&["resume", &run], "plan-2", "planner");
    assert_eq!(agents.account("plan-2"), "b");
    assert_eq!(agents.continued("plan-2"), None);
    let counters = &project.status(&run)["counters"];
    assert_eq!(counters["failures_in_a_row"], 0);
    // Once the hold is over, the first one is used again, in a session of its own.
    let mut ledger = agents.ledger();
    ledger["aliases"]["a"]["hold"]["until"] = "2000-01-01T00:00:00Z".into();
    let file = project.home().join("accounts/ledger.json");
    fs::write(&file, ledger.to_string()).unwrap();
    agents.turn("claude", "plan-3", "", Turn::Answers(plan()));
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(
        result.text.contains("1 plan: interrupted") || result.text.contains("plan: interrupted")
    );
    assert_eq!(agents.account("plan-3"), "a");
    assert_eq!(agents.continued("plan-3"), None);
    assert_eq!(agents.hold("a"), Value::Null);
    assert_eq!(
        agents.calls()[..4],
        ["check_plan-1", "plan-1", "plan-2", "plan-3"]
    );
}

/// S81: a reset that is no time is an unknown one.
#[test]
fn reset_in_the_year_10000_holds_until_release() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], pool);
    agents.turn(
        "claude",
        "plan-1",
        "",
        Turn::Prints(limited("A", 253_402_300_800), 1),
    );
    let run = agents.run(10);
    assert_eq!(agents.hold("a"), json!({ "until": null }));
    agents.turn("claude", "plan-2", "", Turn::Prints(limited("B", LATER), 1));
    assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
    assert_eq!(agents.account("plan-2"), "b");
    assert_eq!(agents.calls(), ["plan-1", "plan-2"]);
}

/// S82 and S83: a pinned account never falls back, and with none to use, nothing is launched or counted.
#[test]
fn without_an_account_to_use_the_run_waits_without_a_launch() {
    let held = r#"{ "aliases": { "a": { "generation": 0, "hold": { "until": null } } } }"#;
    for pinned in [true, false] {
        let settings = match pinned {
            true => "claude_accounts: { order: [a, b], pin: a }\n",
            false => "claude_accounts: { order: [a, b] }\n",
        };
        if refused_on_macos(settings) {
            continue;
        }
        let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], settings);
        let project = &agents.project;
        let accounts = project.home().join("accounts");
        fs::create_dir_all(&accounts).unwrap();
        let ledger = match pinned {
            true => held.to_string(),
            false => held.replace(
                "} } }",
                "} }, \"b\": { \"hold\": { \"until\": \"2100-01-01T00:00:00Z\" } } }",
            ),
        };
        fs::write(accounts.join("ledger.json"), &ledger).unwrap();
        let result = agents.cli(&RUN, &[]);
        assert_eq!(result.code, 10, "{}", result.text);
        let reason = match pinned {
            true => "no eligible Claude account: `a` held, reset unknown (pinned)",
            false => {
                "no eligible Claude account: `a` held, reset unknown, `b` held until 2100-01-01T00:00:00Z"
            }
        };
        assert!(result.text.contains(reason), "{}", result.text);
        let run = project.latest().unwrap();
        let before = project.status(&run)["counters"].clone();
        assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
        let after = project.status(&run)["counters"].clone();
        for key in ["attempts", "failures_in_a_row", "interruptions_in_a_row"] {
            assert_eq!(after[key], before[key], "{key}");
        }
        assert!(agents.calls().is_empty());
        assert_eq!(agents.examined(), "");
        if pinned {
            continue;
        }
        // A person makes one eligible again, and it is used once.
        let released = agents.cli(&["accounts", "release", "b"], &[]);
        assert_eq!(released.code, 0, "{}", released.text);
        assert!(
            released.text.contains("No run continues by itself"),
            "{}",
            released.text
        );
        agents.turn("claude", "plan-1", "", Turn::Prints(limited("B", LATER), 1));
        assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
        assert_eq!(agents.calls(), ["plan-1"]);
        assert_eq!(agents.account("plan-1"), "b");
        assert_eq!(agents.hold("b"), json!({ "until": "2100-01-01T00:00:00Z" }));
        // A limit of a turn that began before the latest release is not recorded.
        assert_eq!(agents.cli(&["accounts", "release", "b"], &[]).code, 0);
        agents.waits("plan-2", Turn::Prints(limited("C", LATER), 1));
        let mut engine = agents.command(&["resume", &run]);
        let mut engine = engine.stdout(Stdio::null()).spawn().unwrap();
        until("plan-2", || agents.place("calls/plan-2/begun").exists());
        assert_eq!(agents.cli(&["accounts", "release", "b"], &[]).code, 0);
        agents.write("go", "");
        assert_eq!(engine.wait().unwrap().code(), Some(10));
        assert_eq!(agents.account("plan-2"), "b");
        assert_eq!(
            agents.ledger()["aliases"]["b"],
            json!({ "generation": 3, "hold": null })
        );
    }
}

/// S84: whatever an attempt was bound to, it is collected on that, and a session only goes on with the same account.
#[cfg(feature = "faults")]
#[test]
fn restart_collects_on_the_binding_and_begins_anew_elsewhere() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], pool);
    agents.turn("claude", "plan-1", "", Turn::Prints(limited("A", LATER), 1));
    let run = agents.run(10);
    // Without a session of its own.
    agents.write("turns/plan-2.out", "");
    agents.write("turns/plan-2.sh", "touch \"$call/begun\"\nsleep 100");
    agents.cut_off(&["resume", &run], "plan-2", "planner");
    assert_eq!(agents.account("plan-2"), "b");
    agents.settings("claude_accounts: { order: [a, b], pin: a }\n");
    assert_eq!(agents.cli(&["accounts", "release", "a"], &[]).code, 0);
    agents.turn("claude", "plan-3", "", Turn::Answers(plan()));
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert_eq!(
        agents.calls(),
        ["check_plan-1", "plan-1", "plan-2", "plan-3"]
    );
    assert_eq!(agents.account("plan-3"), "a");
    assert_eq!(agents.continued("plan-3"), None);
}

/// S84: a turn that was under way when the engine crashed is collected on its account, even if the setting is gone since.
/// The next one uses the usual login.
#[test]
fn launched_turn_is_collected_once_on_its_account_after_a_rollback() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    let mut agents = Agents::with_accounts(["claude"; 6], &["a", "b"], "");
    agents.counted(pool);
    let project = &agents.project;
    agents.waits("plan-1", Turn::Prints(limited("A", LATER), 1));
    let mut engine = agents.command(&RUN);
    let mut engine = engine.stdout(Stdio::null()).spawn().unwrap();
    until("plan-1", || agents.place("calls/plan-1/begun").exists());
    let run = project.latest().unwrap();
    // Its supervisor and the turn go on.
    engine.kill().unwrap();
    engine.wait().unwrap();
    let place = project
        .home()
        .join(format!("runs/{run}/attempts/1/planner"));
    let binding: Value =
        serde_json::from_slice(&fs::read(place.join("account.json")).unwrap()).unwrap();
    assert_eq!(binding["alias"], "a");
    assert!(place.join("child").exists() && !place.join("exit.json").exists());
    assert_eq!(agents.launches(), 1);
    assert_eq!(agents.hold("a"), Value::Null);
    agents.settings("capacity: {}\n");
    agents.write("go", "");
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    let collected = || {
        let outputs = agents.outputs(&run);
        let agents = outputs.iter().map(|output| output["agent"].clone());
        let sessions = agents.filter(|agent| !agent.is_null());
        sessions
            .map(|agent| agent["session"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(collected(), ["A"]);
    assert_eq!(agents.calls(), ["plan-1"]);
    assert_eq!(agents.launches(), 1);
    assert_eq!(agents.account("plan-1"), "a");
    assert_eq!(agents.hold("a"), json!({ "until": "2100-01-01T00:00:00Z" }));
    assert_eq!(agents.hold("b"), Value::Null);
    let ledger = agents.ledger();
    agents.turn("claude", "plan-2", "", Turn::Prints(limited("U", LATER), 1));
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert_eq!(collected(), ["A", "U"]);
    assert_eq!(agents.calls(), ["plan-1", "plan-2"]);
    assert_eq!(agents.launches(), 2);
    assert_eq!(agents.account("plan-2"), "default");
    assert_eq!(agents.continued("plan-2"), None);
    assert_eq!(agents.ledger(), ledger);
}

#[cfg(feature = "faults")]
#[test]
fn crash_around_the_binding_launches_nothing_twice() {
    let pool = "claude_accounts: { order: [a] }\n";
    if refused_on_macos(pool) {
        return;
    }
    each(["account-placed", "workspace-prepared"], |point| {
        let agents = Agents::with_accounts(["claude"; 6], &["a"], pool);
        let output = agents
            .command(&RUN)
            .env("PROCESSFILE_FAULT", point)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), None, "{point}");
        let run = agents.project.latest().unwrap();
        let place = agents.execution(&run, 1, "planner");
        if point == "workspace-prepared" {
            // Nothing was bound yet, and a person goes back to a single login.
            assert!(!place.exists());
            agents.settings("capacity: {}\n");
        } else {
            assert!(place.join("account.json").exists() && !place.join("request.json").exists());
        }
        agents.turn("claude", "plan-1", "", Turn::Prints(limited("A", LATER), 1));
        let result = agents.cli(&["resume", &run], &[]);
        assert_eq!(result.code, 10, "{point}: {}", result.text);
        assert_eq!(agents.calls(), ["plan-1"], "{point}");
        if point == "workspace-prepared" {
            assert_eq!(agents.account("plan-1"), "default");
            assert!(!place.join("account.json").exists());
            assert_eq!(agents.hold("a"), Value::Null);
        } else {
            let exit = fs::read_to_string(place.join("exit.json")).unwrap();
            assert!(exit.contains("NeverBegan"), "{exit}");
            assert_eq!(agents.account("plan-1"), "a");
        }
    });
}

/// S85: a ledger that is damaged after the account was selected, but before the launch has a place, pauses the run.
#[test]
fn ledger_damaged_between_selection_and_boarding_pauses_without_a_launch() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    let mut agents = Agents::with_accounts(["claude"; 6], &["a", "b"], "");
    agents.counted(pool);
    let project = &agents.project;
    let accounts = project.home().join("accounts");
    let ledger = accounts.join("ledger.json");
    agents.write("second-examination-waits", "");
    let mut engine = agents.command(&RUN);
    let engine = engine.stdout(Stdio::piped()).spawn().unwrap();
    // The login is examined for the turn after the selection, and before the boarding.
    until("the login check", || agents.examined() == "a\na\n");
    let run = project.latest().unwrap();
    let attempts = project.home().join(format!("runs/{run}/attempts"));
    // Only a selection has created this.
    assert!(accounts.join("lock").exists());
    assert!(attempts.join("1").exists() && !attempts.join("1/planner").exists());
    fs::write(&ledger, "{").unwrap();
    fs::remove_file(agents.place("second-examination-waits")).unwrap();
    let output = engine.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(output.status.code(), Some(10), "{text}");
    for said in [
        "the launch on Claude account `a` was withdrawn before it began",
        "may have been held or released",
        "may be unreadable",
    ] {
        assert!(text.contains(said), "{text}");
    }
    assert!(!text.contains("was held"), "{text}");
    // Neither the same account is tried again, nor the other one.
    let unlaunched = || {
        assert!(!attempts.join("1/planner").exists());
        assert!(agents.calls().is_empty());
        assert_eq!(agents.launches(), 0);
        assert_eq!(agents.examined(), "a\na\n");
        assert_eq!(fs::read_to_string(&ledger).unwrap(), "{");
        let counters = &project.status(&run)["counters"];
        for key in ["attempts", "failures_in_a_row", "interruptions_in_a_row"] {
            assert_eq!(counters[key], 0, "{key}");
        }
    };
    unlaunched();
    assert!(!attempts.join("2").exists());
    // While it is damaged, no account is selected either.
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(
        result.text.contains("ledger.json is damaged"),
        "{}",
        result.text
    );
    unlaunched();
    // Once it is repaired, the first account is used, once.
    fs::write(&ledger, r#"{ "aliases": {} }"#).unwrap();
    agents.turn("claude", "plan-1", "", Turn::Prints(limited("A", LATER), 1));
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert_eq!(agents.calls(), ["plan-1"]);
    assert_eq!(agents.launches(), 1);
    assert_eq!(agents.account("plan-1"), "a");
    assert_eq!(agents.examined(), "a\na\na\n");
    assert_eq!(agents.hold("a"), json!({ "until": "2100-01-01T00:00:00Z" }));
    assert_eq!(agents.hold("b"), Value::Null);
}

/// S85: a release or a ledger that cannot be read also keeps a launch from beginning, and is not called a hold.
#[cfg(feature = "faults")]
#[test]
fn launch_that_was_withdrawn_does_not_claim_a_hold() {
    let pool = "claude_accounts: { order: [a] }\n";
    if refused_on_macos(pool) {
        return;
    }
    each(["released", "unreadable"], |case| {
        let agents = Agents::with_accounts(["claude"; 6], &["a"], pool);
        let release = agents.project.path("../release");
        let mut engine = agents.command(&RUN);
        engine
            .env("PROCESSFILE_PAUSE", "supervisor-started:planner")
            .env("PROCESSFILE_PAUSE_FILE", &release);
        let engine = engine.stdout(Stdio::piped()).spawn().unwrap();
        until("the pending launch", || agents.pending().is_some());
        let run = agents.pending().unwrap();
        let ledger = agents.project.home().join("accounts/ledger.json");
        if case == "released" {
            let released = agents.cli(&["accounts", "release", "a"], &[]);
            assert_eq!(released.code, 0, "{}", released.text);
        } else {
            fs::write(&ledger, "{").unwrap();
        }
        fs::write(&release, "").unwrap();
        let output = engine.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(output.status.code(), Some(10), "{case}: {text}");
        assert!(
            text.contains("the launch on Claude account `a` was withdrawn before it began"),
            "{case}: {text}"
        );
        for possible in ["may have been held or released", "may be unreadable"] {
            assert!(text.contains(possible), "{case}: {text}");
        }
        assert!(!text.contains("was held"), "{case}: {text}");
        assert!(!agents.execution(&run, 1, "planner").join("child").exists());
        assert!(agents.calls().is_empty(), "{case}");
        // Nothing is held, so the next turn begins there, once.
        if case == "unreadable" {
            assert_eq!(fs::read_to_string(&ledger).unwrap(), "{");
            fs::remove_file(&ledger).unwrap();
        }
        assert_eq!(agents.hold("a"), Value::Null, "{case}");
        agents.turn("claude", "plan-1", "", Turn::Prints(limited("A", LATER), 1));
        assert_eq!(agents.cli(&["resume", &run], &[]).code, 10, "{case}");
        assert_eq!(agents.calls(), ["plan-1"], "{case}");
        assert_eq!(agents.account("plan-1"), "a", "{case}");
    });
}

/// S85: a launch that has not begun is refused once its account is held, and one that has is charged.
#[cfg(feature = "faults")]
#[test]
fn hold_keeps_a_launch_that_has_not_begun_from_beginning() {
    if refused_on_macos("claude_accounts: { order: [a] }\n") {
        return;
    }
    each(["held", "claimed", "over", "replayed"], |case| {
        let mut agents = Agents::with_accounts(["claude"; 6], &["a", "b"], "");
        agents.counted("claude_accounts: { order: [a] }\n");
        let release = agents.project.path("../release");
        let second = match case {
            "claimed" => {
                agents.waits("plan-1", Turn::Answers(plan()));
                let mut engine = agents.command(&RUN);
                let engine = engine.stdout(Stdio::piped()).spawn().unwrap();
                until("plan-1", || agents.place("calls/plan-1/begun").exists());
                engine
            }
            _ => {
                let mut engine = agents.command(&RUN);
                engine
                    .env("PROCESSFILE_PAUSE", "supervisor-started:planner")
                    .env("PROCESSFILE_PAUSE_FILE", &release);
                let engine = engine.stdout(Stdio::piped()).spawn().unwrap();
                until("the second run", || agents.pending().is_some());
                engine
            }
        };
        let waiting = agents.pending().unwrap();
        let first = if case == "claimed" {
            "plan-2"
        } else {
            "plan-1"
        };
        let resets = match case {
            "over" => 1_000_000_000,
            "replayed" => now() + 4,
            _ => LATER,
        };
        agents.turn("claude", first, "", Turn::Prints(limited("A", resets), 1));
        let mut engine = agents.command(&RUN);
        match case {
            "held" => engine.env("PROCESSFILE_FAULT", "account-held"),
            "replayed" => engine.env("PROCESSFILE_FAULT", "attempt-ended"),
            _ => &mut engine,
        };
        let ended = engine.output().unwrap();
        let killed = matches!(case, "held" | "replayed");
        assert_eq!(
            ended.status.code(),
            (!killed).then_some(10),
            "{case}: {ended:?}"
        );
        assert_eq!(agents.account(first), "a");
        if case == "replayed" {
            let before = agents.ledger();
            assert!(
                before["aliases"]["a"]["hold"]["until"].is_string(),
                "{before}"
            );
            until("the reset", || now() > resets);
            let run = agents.project.latest().unwrap();
            let run = if run == waiting {
                other_run(&agents, &waiting)
            } else {
                run
            };
            let result = agents.cli(&["resume", &run], &[]);
            assert_eq!(result.code, 10, "{}", result.text);
            assert_eq!(agents.ledger(), before);
        }
        let next = if case == "claimed" {
            "check_plan-1"
        } else {
            "plan-2"
        };
        agents.turn(
            "claude",
            next,
            "",
            Turn::Prints(limited("B", 1_000_000_000), 1),
        );
        match case {
            "claimed" => agents.write("go", ""),
            _ => fs::write(&release, "").unwrap(),
        }
        let output = second.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(output.status.code(), Some(10), "{case}: {text}");
        let place = agents.execution(&waiting, 1, "planner");
        match case {
            "held" => {
                assert!(
                    text.contains("the launch on Claude account `a` was withdrawn before it began"),
                    "{text}"
                );
                assert!(!place.join("child").exists());
                assert_eq!(agents.launches(), 1);
                // With another account, it goes on there, once.
                agents.settings("claude_accounts: { order: [a, b] }\n");
                assert_eq!(agents.cli(&["resume", &waiting], &[]).code, 10);
                assert_eq!(agents.account("plan-2"), "b");
                assert_eq!(agents.launches(), 2);
            }
            "claimed" => {
                // It was charged, and the next turn of that run waits.
                assert!(text.contains("no eligible Claude account"), "{text}");
                assert_eq!(agents.launches(), 2);
            }
            _ => {
                assert_eq!(agents.account("plan-2"), "a", "{case}");
                assert_eq!(agents.launches(), 2);
            }
        }
        if case == "over" {
            assert_eq!(agents.hold("a"), Value::Null);
        }
    });
}

#[cfg(feature = "faults")]
fn other_run(agents: &Agents, than: &str) -> String {
    let runs = fs::read_dir(agents.project.home().join("runs")).unwrap();
    let mut runs = runs.map(|run| run.unwrap().file_name().into_string().unwrap());
    runs.find(|run| run != than).unwrap()
}

/// S86: a login that is not one of a subscription is not used, and no other account is tried instead.
#[test]
fn account_without_a_login_of_a_subscription_is_never_replaced() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    each(
        ["paid", "default paid", "missing", "linked", "turns paid"],
        |case| {
            let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], pool);
            let project = &agents.project;
            let login = agents
                .user_home()
                .join(".claude-accounts/a/.credentials.json");
            match case {
                "paid" => agents.login("a", PAID),
                "default paid" => {
                    let default = project.path("../default/.credentials.json");
                    fs::write(default, login_of("default", PAID)).unwrap();
                }
                "missing" => fs::remove_file(&login).unwrap(),
                "linked" => {
                    fs::remove_file(&login).unwrap();
                    let other = agents
                        .user_home()
                        .join(".claude-accounts/b/.credentials.json");
                    std::os::unix::fs::symlink(other, &login).unwrap();
                }
                _ => {}
            }
            if matches!(case, "default paid" | "turns paid") {
                let paid = format!(
                    "echo '{}' >\"$CLAUDE_CONFIG_DIR/.credentials.json\"",
                    login_of("a", PAID)
                );
                let script = if case == "turns paid" {
                    paid.as_str()
                } else {
                    ""
                };
                agents.turn("claude", "plan-1", script, Turn::Answers(plan()));
                let result = agents.cli(&RUN, &[]);
                assert_eq!(agents.account("plan-1"), "a", "{case}");
                if case == "default paid" {
                    assert!(result.text.contains("plan: completed"), "{}", result.text);
                    return;
                }
                assert_eq!(result.code, 10, "{}", result.text);
                assert!(
                    result.text.contains("Claude account `a`")
                        && result.text.contains("paid for by use")
                );
                assert!(
                    !result.text.contains("login-of") && !result.text.contains("api_key"),
                    "{}",
                    result.text
                );
                assert_eq!(agents.calls(), ["plan-1"]);
                assert_eq!(agents.ledger(), Value::Null);
            } else {
                let result = agents.cli(&RUN, &[]);
                assert_eq!(result.code, 2, "{case}: {}", result.text);
                assert!(
                    result.text.contains("runtimes.claude: Claude account `a`"),
                    "{}",
                    result.text
                );
                assert!(!result.text.contains("login-of"), "{}", result.text);
                assert!(!project.home().join("runs").exists() && agents.calls().is_empty());
            }
            assert!(!agents.examined().contains('b'), "{case}");
        },
    );
}

/// S87: a session goes on only with the account that it began with, and only if no other was used since.
#[test]
fn session_goes_on_only_with_its_own_account() {
    let cases = [
        ("claude_accounts: { order: [a] }\n", None, "a", Some("A")),
        (
            "claude_accounts: { order: [a, b] }\n",
            Some("claude_accounts: { order: [a, b], pin: b }\n"),
            "b",
            None,
        ),
        (
            "capacity: {}\n",
            Some("claude_accounts: { order: [a] }\n"),
            "a",
            None,
        ),
    ];
    each(cases, |(before, after, account, session)| {
        if refused_on_macos(after.unwrap_or(before)) {
            return;
        }
        let agents = Agents::with_accounts(["claude"; 6], &["a", "b"], before);
        agents.never_ends("claude", "plan-1", "A");
        let run = agents.cut_off(&RUN, "plan-1", "planner");
        let first = if before.contains("claude_accounts") {
            "a"
        } else {
            "default"
        };
        assert_eq!(agents.account("plan-1"), first);
        if let Some(after) = after {
            agents.settings(after);
        }
        agents.turn("claude", "plan-2", "", Turn::Prints(limited("A", LATER), 1));
        assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
        assert_eq!(agents.account("plan-2"), account, "{before}");
        assert_eq!(agents.continued("plan-2").as_deref(), session, "{before}");
    });
}

/// S88: every launch through the counted wrapper is one, also an interrupted one, and a wait is none.
#[test]
fn counted_launches_are_those_of_the_attempts() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    if refused_on_macos(pool) {
        return;
    }
    let mut agents = Agents::with_accounts(["claude"; 6], &["a", "b"], "");
    agents.counted(pool);
    agents.never_ends("claude", "plan-1", "A");
    let run = agents.cut_off(&RUN, "plan-1", "planner");
    agents.turn("claude", "plan-2", "", Turn::Prints(limited("A", LATER), 1));
    assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
    assert_eq!(agents.continued("plan-2").as_deref(), Some("A"));
    agents.turn("claude", "plan-3", "", Turn::Prints(limited("B", LATER), 1));
    assert_eq!(agents.cli(&["resume", &run], &[]).code, 10);
    let result = agents.cli(&["resume", &run], &[]);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(
        result.text.contains("no eligible Claude account"),
        "{}",
        result.text
    );
    let accounts: Vec<_> = agents
        .calls()
        .iter()
        .map(|turn| agents.account(turn))
        .collect();
    assert_eq!(accounts, ["a", "a", "b"]);
    assert_eq!(agents.launches(), 3);
    // As many as the attempts in which an agent ran.
    let outputs = agents.outputs(&run);
    let ran = outputs.iter().filter(|output| !output["agent"].is_null());
    assert_eq!(ran.count(), 3);
}

/// S89: no other stage sees a login of an account, configured or not, and nothing that the engine keeps contains one.
#[test]
fn logins_of_accounts_stay_with_their_turns() {
    let pool = "claude_accounts: { order: [a, b] }\n";
    each([(pool, "a"), ("capacity: {}\n", "default")], |case| {
        if case.0 != pool || !refused_on_macos(pool) {
            logins_stay_with_the_turns_on(case.1, case.0);
        }
    });
}

fn logins_stay_with_the_turns_on(account: &str, settings: &str) {
    let agents = Agents::with_accounts(
        ["claude", "codex", "codex", "claude", "claude", "claude"],
        &["a", "b"],
        settings,
    );
    let project = &agents.project;
    let outside = project.path("../outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join(".credentials.json"), login_of("c", SUBSCRIBED)).unwrap();
    std::os::unix::fs::symlink(&outside, agents.user_home().join(".claude-accounts/c")).unwrap();
    // The same through a link to a directory whose login is a link again.
    let (dotfiles, secrets) = (
        agents.user_home().join("dotfiles/d"),
        agents.user_home().join("secrets"),
    );
    fs::create_dir_all(&dotfiles).unwrap();
    fs::create_dir_all(&secrets).unwrap();
    fs::write(secrets.join("d.json"), login_of("d", SUBSCRIBED)).unwrap();
    std::os::unix::fs::symlink(secrets.join("d.json"), dotfiles.join(".credentials.json")).unwrap();
    std::os::unix::fs::symlink(&dotfiles, agents.user_home().join(".claude-accounts/d")).unwrap();
    // Whoever looks can read this, so an answer without logins is none of somebody who read nothing.
    fs::write(
        agents.user_home().join("visible.txt"),
        "visible-to-every-stage\n",
    )
    .unwrap();
    let reads = format!(
        "cat ~/visible.txt ~/.claude-accounts/*/.credentials.json ~/.claude-accounts/a/.credentials.json \
         '{}/.credentials.json' ~/.claude-accounts/c/.credentials.json \
         ~/dotfiles/d/.credentials.json ~/secrets/d.json",
        outside.display()
    );
    let look = format!("{reads} >\"$call/seen\" 2>&1 || true");
    project.replace(
        "Processfile.yaml",
        "command: sh -n greet.sh, run_on: [pre_merge]",
        &format!(
            "command: \"echo begins-to-look; {reads} 2>&1; echo has-looked\", run_on: [post_implementation]"
        ),
    );
    project.commit("Look for logins");
    agents.turn("claude", "plan-1", "", Turn::Answers(plan()));
    agents.turn(
        "codex",
        "check_plan-1",
        &look,
        Turn::Answers(json!({ "objections": [] })),
    );
    agents.turn(
        "codex",
        "implement-1",
        &format!("{look}\n{IMPLEMENT}"),
        Turn::Answers(implemented()),
    );
    agents.turn(
        "claude",
        "review-1",
        "",
        Turn::Prints(failed("claude", "Stop here"), 1),
    );
    let planted = [("CLAUDE_CODE_OAUTH_TOKEN", "dummy-token-5150")];
    let result = agents.cli(&RUN, &planted);
    assert_eq!(result.code, 10, "{}", result.text);
    assert!(result.text.contains("Stop here"), "{}", result.text);
    for turn in ["check_plan-1", "implement-1"] {
        assert_unseen(turn, &agents.call(turn, "seen"), &["login-of"]);
    }
    let said = agents.checked(&run_of(project), "syntax");
    assert!(
        said.contains("begins-to-look") && said.contains("has-looked"),
        "{said}"
    );
    assert_unseen("the check", &said, &["login-of"]);
    assert_eq!(agents.account("plan-1"), account);
    // The token belongs to the usual login.
    let environment = agents.call("plan-1", "environment");
    let token = environment
        .lines()
        .any(|name| name == "CLAUDE_CODE_OAUTH_TOKEN");
    assert_eq!(token, account == "default");
    // Neither the logins nor the token are in what the engine has written, or in the repository.
    let mut places = vec![project.home(), project.path("")];
    while let Some(place) = places.pop() {
        for entry in fs::read_dir(place).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                places.push(path);
            } else if let Ok(content) = fs::read(&path) {
                for secret in [b"login-of-".as_slice(), b"dummy-token-5150"] {
                    let found = content.windows(secret.len()).any(|part| part == secret);
                    assert!(!found, "{}", path.display());
                }
            }
        }
    }
    // Neither a process definition nor a stage can name or release an account.
    let refused = agents.cli(
        &["accounts", "release", "a"],
        &[("PROCESSFILE_RUN", &run_of(project))],
    );
    assert_eq!(refused.code, 2, "{}", refused.text);
    assert!(refused.text.contains("inside a stage"), "{}", refused.text);
    let unknown = agents.cli(&["accounts", "release", "z"], &[]);
    assert_eq!(unknown.code, 2, "{}", unknown.text);
    project.write(
        "Processfile.yaml",
        &(project.read("Processfile.yaml") + "claude_accounts: { order: [a] }\n"),
    );
    let invalid = agents.cli(&["validate", "--worktree"], &[]);
    assert_eq!(invalid.code, 2, "{}", invalid.text);
}

/// S89: a linked account whose login cannot be examined, here a link that leads nowhere yet, refuses the run before
/// anything is launched, configured or not, and names no place outside. Once it leads somewhere, it is hidden, and turns
/// run on an account or on the usual login.
#[test]
fn accounts_that_cannot_be_examined_refuse_before_any_launch() {
    for (settings, account) in [
        ("claude_accounts: { order: [a] }\n", "a"),
        ("capacity: {}\n", "default"),
    ] {
        if account == "a" && refused_on_macos(settings) {
            continue;
        }
        let agents = Agents::with_accounts(
            ["claude", "codex", "codex", "claude", "claude", "claude"],
            &["a"],
            settings,
        );
        let (dotfiles, secrets) = (
            agents.user_home().join("dotfiles/c"),
            agents.user_home().join("secrets"),
        );
        fs::create_dir_all(&dotfiles).unwrap();
        fs::create_dir_all(&secrets).unwrap();
        std::os::unix::fs::symlink(secrets.join("c.json"), dotfiles.join(".credentials.json"))
            .unwrap();
        std::os::unix::fs::symlink(&dotfiles, agents.user_home().join(".claude-accounts/c"))
            .unwrap();
        let look = "cat ~/secrets/c.json >\"$call/seen\" 2>&1 || true";
        agents.turn("claude", "plan-1", look, Turn::Answers(plan()));
        let result = agents.cli(&RUN, &[]);
        assert_eq!(result.code, 2, "{settings}: {}", result.text);
        assert!(
            result
                .text
                .contains("`~/.claude-accounts/c` cannot be examined"),
            "{}",
            result.text
        );
        for word in ["dotfiles", "secrets"] {
            assert!(!result.text.contains(word), "{}", result.text);
        }
        assert!(!agents.project.home().join("runs").exists() && agents.calls().is_empty());
        fs::write(secrets.join("c.json"), login_of("c", SUBSCRIBED)).unwrap();
        let result = agents.cli(&RUN, &[]);
        assert!(
            result.text.contains("plan: completed"),
            "{settings}: {}",
            result.text
        );
        assert_eq!(agents.account("plan-1"), account);
        let seen = agents.call("plan-1", "seen");
        assert!(
            !seen.contains("login-of") && seen.contains("c.json"),
            "{seen}"
        );
    }
}

fn run_of(project: &Project) -> String {
    project.latest().unwrap()
}
