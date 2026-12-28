//! Runs with Claude Code and Codex, which are played by `tests/fakes/agent.sh`. What it prints was taken from the real ones,
//! which a local fake model had made say it. No test starts a real agent.

#[path = "common/cli.rs"]
mod cli;
use cli::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const PAID: &str = r#"{"loggedIn": true, "authMethod": "api_key", "apiProvider": "firstParty", "apiKeySource": "ANTHROPIC_API_KEY"}"#;
const SUBSCRIBED: &str = r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty", "subscriptionType": "max"}"#;
const LIMIT: &str = "You\u{2019}ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits \
                     or try again at Dec 26th, 2026 7:46 AM.";

struct Agents {
    project: Project,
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
        let agents = Agents { project };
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
        let path = format!("{}:{}", self.place("bin").display(), path());
        let environment = [&[("PATH", path.as_str())], environment].concat();
        self.project.cli_with(arguments, &environment)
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
        let path = format!("{}:{}", self.place("bin").display(), path());
        let mut engine = self.project.command(arguments);
        engine.env("PATH", path).stdout(Stdio::null());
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
    "what acting now gains",
    "Report repeats even without new evidence",
    "Lost or weakened validation needs neither",
    "Unresolved held repetitions require personal approval",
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
