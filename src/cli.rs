//! Claude Code and Codex (§5): how a turn of each is started, and what its output means.
//!
//! Both print one JSON object per line. Only what is needed is read of it, and whatever is not understood ends in a pause,
//! never in an answer. What the calls load, and what they leave out, was tried with the installed versions:
//! `docs/isolation-research.md`, §2.

use crate::artifact::Usage;
use crate::boundary::Boundary;
use crate::config::RuntimeKind;
use crate::form;
use crate::runtime::{Failed, Invocation, Turn};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::Path;
use std::process::Stdio;

/// Tools of Claude Code that have no place in a turn: they reach other sessions of the user, start more agents than anybody
/// expects, or put off work until after the turn.
const NO_TOOLS: &str =
    "CronCreate,EnterWorktree,ListAgents,RemoteTrigger,ScheduleWakeup,SendMessage,Workflow";
const RESEARCH_TOOLS: &str = "WebFetch,WebSearch";

/// The name of the program, which is looked up on the `PATH`.
fn program(kind: RuntimeKind) -> &'static str {
    match kind {
        RuntimeKind::ClaudeCode => "claude",
        RuntimeKind::Codex => "codex",
        RuntimeKind::Mock => "",
    }
}

/// The call for a turn. The prompt is its input, so that no list of processes shows it.
pub fn invocation(kind: RuntimeKind, turn: &Turn) -> Invocation {
    let words = |words: &str| words.split_whitespace().map(String::from).collect();
    let mut arguments: Vec<String>;
    let mut environment = BTreeMap::new();
    if kind == RuntimeKind::ClaudeCode {
        arguments = words(
            "-p --output-format stream-json --verbose --permission-mode bypassPermissions \
             --strict-mcp-config --disable-slash-commands --setting-sources",
        );
        let schema = form::schema(turn.stage).to_string();
        let forbidden = match turn.research {
            true => NO_TOOLS.into(),
            false => format!("{NO_TOOLS},{RESEARCH_TOOLS}"),
        };
        let settings = json!({ "disableAllHooks": true }).to_string();
        arguments.extend(["".into(), "--settings".into(), settings]);
        arguments.extend(["--disallowedTools".into(), forbidden]);
        arguments.extend(["--json-schema".into(), schema]);
        if let Some(session) = turn.continues {
            arguments.extend(["--resume".into(), session.into()]);
        }
        // Otherwise it reads what an earlier turn has noted about the same directory.
        environment.insert("CLAUDE_CODE_DISABLE_AUTO_MEMORY".into(), "1".into());
    } else {
        arguments = words(
            "exec --json --dangerously-bypass-approvals-and-sandbox --ignore-user-config \
             --ignore-rules --disable hooks --disable plugins --disable apps \
             -c project_doc_max_bytes=0 -c skills.include_instructions=false -c",
        );
        // It is on by itself, unless it is set.
        let search = if turn.research { "live" } else { "disabled" };
        arguments.push(format!("web_search=\"{search}\""));
        let schema = turn.schema.to_string_lossy().into_owned();
        arguments.extend(["--output-schema".into(), schema]);
    }
    if let Some(model) = turn.model {
        arguments.extend(["--model".into(), model.into()]);
    }
    if kind == RuntimeKind::Codex {
        if let Some(session) = turn.continues {
            arguments.extend(["resume".into(), session.into()]);
        }
        arguments.push("-".into());
    }
    Invocation {
        program: program(kind).into(),
        arguments,
        environment,
        input: Some(turn.prompt.into()),
        output: Some(turn.output.into()),
    }
}

/// Whether a CLI says that it does not have the session that it was to go on with. It has asked no model then.
pub fn lacks_session(said: &str) -> bool {
    let sayings = [
        "No conversation found with session ID",
        "no rollout found for thread id",
    ];
    sayings.iter().any(|saying| said.contains(saying))
}

/// What a CLI says about itself and its login within this boundary: its version, or why it is not used. No model is asked.
pub fn examine(kind: RuntimeKind, boundary: &Boundary) -> Result<String, String> {
    let name = program(kind);
    let ask = |arguments: &[&str]| {
        let mut command = boundary.command(name)?;
        let output = command.args(arguments).stdin(Stdio::null()).output();
        let output = output.map_err(|e| format!("`{name}`: {e}"))?;
        let [said, complained] = [output.stdout, output.stderr]
            .map(|text| String::from_utf8_lossy(&text).trim().to_string());
        Ok::<_, String>((output.status.success(), said, complained))
    };
    let (known, version, complained) = ask(&["--version"])?;
    if !known || version.is_empty() {
        let reason = excerpt(&complained);
        return Err(format!(
            "`{name}` does not run. Is it installed, and on the `PATH`? {reason}"
        ));
    }
    let arguments = match kind {
        RuntimeKind::Codex => ["login", "status"],
        _ => ["auth", "status"],
    };
    let (succeeded, said, complained) = ask(&arguments)?;
    match kind {
        RuntimeKind::Codex => codex_login(&format!("{said}\n{complained}"))?,
        _ => claude_login(&said)?,
    }
    // What it says about a login only counts if it could examine it. The output is not shown, as it can name an account.
    if !succeeded {
        let command = format!("{name} {}", arguments.join(" "));
        return Err(format!(
            "`{command}` names a login, but failed, so it is not used. Try `{command}` by hand, or log in again"
        ));
    }
    Ok(excerpt(&version))
}

/// Only a login that belongs to a subscription is used. What is not known to be one could be paid for by use.
fn claude_login(status: &str) -> Result<(), String> {
    let status: Value = serde_json::from_str(status).unwrap_or_default();
    let is =
        |field: &str, values: &[&str]| status[field].as_str().is_some_and(|v| values.contains(&v));
    if status["loggedIn"] == json!(false) {
        return Err(
            "`claude` has no login. Use `claude auth login`, or put a token of `claude setup-token` into \
             `CLAUDE_CODE_OAUTH_TOKEN`"
                .into(),
        );
    }
    let key = status["apiKeySource"]
        .as_str()
        .is_some_and(|key| key != "none");
    let subscribed = status["loggedIn"] == json!(true)
        && is("apiProvider", &["firstParty"])
        && is("authMethod", &["claude.ai", "oauth_token"]);
    if !subscribed || key {
        return Err(
            "`claude auth status` names no login of a subscription. One that is paid for by use is not used".into(),
        );
    }
    Ok(())
}

/// The output is not shown, because it can contain a part of a key.
fn codex_login(status: &str) -> Result<(), String> {
    let mut lines = status.lines().map(str::trim);
    if lines.clone().any(|line| line == "Not logged in") {
        return Err("`codex` has no login. Use `codex login`".into());
    }
    match lines.any(|line| line == "Logged in using ChatGPT") {
        true => Ok(()),
        false => Err(
            "`codex login status` names no login with ChatGPT. One that is paid for by use is not used".into(),
        ),
    }
}

/// What one turn has printed.
#[derive(Debug)]
pub struct Said {
    pub session: Option<String>,
    pub version: Option<String>,
    pub model: Option<String>,
    pub usage: Usage,
    /// The answer in the form that was asked for, or why there is none.
    pub answer: Result<Value, Failed>,
}

/// Reads the output, however long it is. `code` is what the CLI ended with.
pub fn read(kind: RuntimeKind, output: &Path, code: Option<i32>) -> Said {
    let mut events = Vec::new();
    let mut reading = None;
    match File::open(output) {
        Ok(file) => {
            for line in BufReader::new(file).split(b'\n') {
                match line {
                    // Something else than an event is of no interest.
                    Ok(line) => events.extend(serde_json::from_slice(&line).ok().filter(matters)),
                    Err(e) => {
                        reading = Some(e.to_string());
                        break;
                    }
                }
            }
        }
        // It did not get that far.
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => reading = Some(e.to_string()),
    }
    let mut said = match kind {
        RuntimeKind::ClaudeCode => claude(&events, code),
        _ => codex(&events, code),
    };
    if let Some(reason) = reading {
        let reason = format!("its output cannot be read: {reason}");
        said.answer = Err(Failed::Unknown(reason));
    }
    said
}

/// The rest is what tools did, which can be large.
fn matters(event: &Value) -> bool {
    match event["type"].as_str() {
        Some("user" | "item.updated") => false,
        Some("assistant") => !event["error"].is_null(),
        Some("item.started" | "item.completed") => matches!(
            event["item"]["type"].as_str(),
            Some("agent_message" | "collab_tool_call" | "sub_agent_activity")
        ),
        _ => true,
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(String::from)
}

/// Why a CLI failed, as far as it says so.
fn unknown(reason: Option<&str>, code: Option<i32>) -> Failed {
    let ended = match code {
        Some(0) => "ended without a result".into(),
        Some(code) => format!("failed with exit code {code}"),
        None => "was ended by a signal".into(),
    };
    Failed::Unknown(match reason.map(excerpt).filter(|r| !r.is_empty()) {
        Some(reason) => format!("{ended}: {reason}"),
        None => ended,
    })
}

/// The beginning of something that somebody else has written, on one line.
fn excerpt(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    let line: String = words
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    match line.char_indices().nth(300) {
        Some((end, _)) => format!("{} ...", &line[..end]),
        None => line,
    }
}

impl Said {
    fn nothing() -> Self {
        Said {
            session: None,
            version: None,
            model: None,
            usage: Usage::default(),
            answer: Err(unknown(None, None)),
        }
    }
}

fn claude(events: &[Value], code: Option<i32>) -> Said {
    let mut said = Said::nothing();
    let (mut result, mut refused, mut paid, mut resets) = (None, false, false, None);
    for event in events {
        if said.session.is_none() {
            said.session = text(&event["session_id"]);
        }
        match event["type"].as_str() {
            Some("system") if event["subtype"] == "init" => {
                said.version = text(&event["claude_code_version"]);
                said.model = text(&event["model"]);
            }
            Some("rate_limit_event") => {
                let limit = &event["rate_limit_info"];
                // The latest one counts, because the CLI may have waited for the end of an earlier one.
                refused = limit["status"] == "rejected";
                paid |= limit["isUsingOverage"] == true;
                if refused || paid {
                    resets = limit["resetsAt"].as_u64().map(time);
                }
            }
            Some("assistant") => refused |= event["error"] == "rate_limit",
            // If there are several, the last one contains the totals.
            Some("result") => result = Some(event),
            _ => {}
        }
    }
    if let Some(result) = result {
        said.usage = claude_usage(result);
    }
    let good = code == Some(0) && result.is_some_and(|result| result["is_error"] == false);
    said.answer = if paid || refused && !good {
        Err(Failed::UsageLimited { resets_at: resets })
    } else if result.is_some_and(|r| r["subtype"] == "error_max_structured_output_retries") {
        Err(Failed::Incomplete(
            "no answer in the form that was asked for".into(),
        ))
    } else if let Some(result) = result.filter(|_| good) {
        match &result["structured_output"] {
            Value::Null => Err(Failed::Incomplete(
                "it ended without an answer in the form that was asked for".into(),
            )),
            answer => Ok(answer.clone()),
        }
    } else {
        let reason = result.and_then(|result| match &result["errors"] {
            Value::Array(errors) => errors.first().and_then(Value::as_str),
            _ => result["result"].as_str(),
        });
        Err(unknown(reason, code))
    };
    said
}

/// The totals of all models that took part, also for agents within the turn. If one of them says nothing about something,
/// the total is unknown.
fn claude_usage(result: &Value) -> Usage {
    let models: Vec<_> = match &result["modelUsage"] {
        Value::Object(models) if !models.is_empty() => models.values().collect(),
        _ => return Usage::default(),
    };
    let sum = |field: &str| -> Option<u64> { models.iter().map(|m| m[field].as_u64()).sum() };
    let cached = sum("cacheReadInputTokens");
    let written = sum("cacheCreationInputTokens");
    let new = sum("inputTokens");
    let cost = result["total_cost_usd"]
        .as_f64()
        .filter(|cost| *cost >= 0.0);
    Usage {
        input: [new, written, cached].into_iter().sum(),
        cached,
        output: sum("outputTokens"),
        estimated_cost: cost.map(|cost| (cost * 1e6).round() as u64),
    }
}

fn codex(events: &[Value], code: Option<i32>) -> Said {
    let mut said = Said::nothing();
    let (mut completed, mut problem, mut message) = (false, None, None);
    let mut helpers = false;
    for event in events {
        match (event["type"].as_str(), event["item"]["type"].as_str()) {
            (_, Some("collab_tool_call" | "sub_agent_activity")) => helpers = true,
            (Some("item.completed"), Some("agent_message")) => {
                message = event["item"]["text"].as_str();
            }
            (Some("thread.started"), _) => said.session = text(&event["thread_id"]),
            // An error may be followed by another try that succeeds.
            (Some("error"), _) => problem = event["message"].as_str(),
            (Some("turn.failed"), _) => {
                completed = false;
                problem = event["error"]["message"].as_str().or(problem);
            }
            (Some("turn.completed"), _) => {
                completed = true;
                let usage = &event["usage"];
                said.usage = Usage {
                    input: usage["input_tokens"].as_u64(),
                    cached: usage["cached_input_tokens"].as_u64(),
                    output: usage["output_tokens"].as_u64(),
                    estimated_cost: None,
                };
            }
            _ => {}
        }
    }
    if helpers {
        // Codex counts only its own requests, and not those of the agents it started. Part of the usage is no total.
        said.usage = Usage::default();
    }
    said.answer = match (completed && code == Some(0), problem) {
        (true, _) => {
            // The schema applies to the last message.
            let answer = message.ok_or("there is no answer".to_string());
            let answer = answer.and_then(|a| serde_json::from_str(a).map_err(|e| e.to_string()));
            answer.map_err(|e| Failed::Incomplete(format!("malformed output: {e}")))
        }
        (false, Some(problem)) if problem.contains("hit your usage limit") => {
            Err(Failed::UsageLimited {
                resets_at: named_time(problem),
            })
        }
        (false, problem) => Err(unknown(problem, code)),
    };
    said
}

/// The time that Codex names in its message, in its words. It is only ever shown to people.
fn named_time(message: &str) -> Option<String> {
    let (_, time) = message.split_once("try again at ")?;
    let time = time.trim().trim_end_matches('.');
    let plain = |c: char| c.is_ascii_alphanumeric() || " ,:-+".contains(c);
    let known =
        time.len() <= 40 && time.contains(|c: char| c.is_ascii_digit()) && time.chars().all(plain);
    known.then(|| time.into())
}

/// `2030-01-31T18:00:00Z` for a number of seconds since 1970.
pub(crate) fn time(seconds: u64) -> String {
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Years are counted from March, so that a leap day is the last one.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day = shifted % 146_097;
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (day, month) = (
        day - (153 * month + 2) / 5 + 1,
        if month < 10 { month + 3 } else { month - 9 },
    );
    let year = year + era * 400 + i64::from(month <= 2);
    let (hours, minutes, seconds) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the CLI prints it, with something in between that is no event.
    fn read_from(kind: RuntimeKind, events: &[Value], code: Option<i32>) -> Said {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("events.jsonl");
        let lines: Vec<_> = events.iter().map(|event| format!("{event}\n")).collect();
        std::fs::write(&file, lines.join("no event\n")).unwrap();
        read(kind, &file, code)
    }

    fn claude_with(events: &[Value], code: i32) -> Said {
        read_from(RuntimeKind::ClaudeCode, events, Some(code))
    }

    fn codex_with(events: &[Value], code: Option<i32>) -> Said {
        read_from(RuntimeKind::Codex, events, code)
    }

    fn result(fields: Value) -> Value {
        let mut result = json!({ "type": "result", "subtype": "success", "is_error": false, "result": "",
                                 "structured_output": { "a": 1 } });
        let fields = fields.as_object().unwrap().clone();
        result.as_object_mut().unwrap().extend(fields);
        result
    }

    fn limit(status: &str, overage: bool) -> Value {
        json!({ "type": "rate_limit_event",
                "rate_limit_info": { "status": status, "resetsAt": 0, "isUsingOverage": overage } })
    }

    #[test]
    fn times_are_those_of_the_calendar() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (1_798_300_000, "2026-12-26T15:46:40Z"),
            (4_102_444_799, "2099-12-31T23:59:59Z"),
        ] {
            assert_eq!(time(seconds), expected);
        }
    }

    /// Everything has to be right by itself: one part that is not is enough to be paid for by use.
    #[test]
    fn only_a_login_of_a_subscription_is_used() {
        let login = |field: &str, value: Value| {
            let mut status =
                json!({ "loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty" });
            status[field] = value;
            claude_login(&status.to_string()).is_ok()
        };
        assert!(login("authMethod", json!("claude.ai")));
        assert!(login("authMethod", json!("oauth_token")));
        assert!(login("apiKeySource", json!("none")));
        for (field, value) in [
            ("loggedIn", json!(false)),
            ("loggedIn", Value::Null),
            ("authMethod", json!("api_key")),
            ("authMethod", Value::Null),
            ("apiProvider", json!("bedrock")),
            ("apiProvider", Value::Null),
            ("apiKeySource", json!("ANTHROPIC_API_KEY")),
        ] {
            assert!(!login(field, value.clone()), "{field} {value}");
        }
        assert!(claude_login("").is_err());
        assert!(codex_login("Logged in using ChatGPT").is_ok());
        for status in ["", "Not logged in", "Logged in using an API key - sk-..."] {
            assert!(codex_login(status).is_err(), "{status}");
        }
    }

    #[test]
    fn unknown_usage_is_not_zero_and_totals_count_once() {
        let model = |input: Value| {
            json!({ "inputTokens": input, "outputTokens": 10, "cacheReadInputTokens": 0,
                                           "cacheCreationInputTokens": 3 })
        };
        let usage = |fields| claude_with(&[result(fields)], 0).usage;
        assert_eq!(usage(json!({})), Usage::default());
        // A call that failed before a model answered.
        let nothing =
            json!({ "modelUsage": {}, "total_cost_usd": 0, "usage": { "input_tokens": 0 } });
        assert_eq!(usage(nothing), Usage::default());
        // One model says nothing about its input, so nobody knows the total.
        let partly =
            usage(json!({ "modelUsage": { "a": model(json!(1)), "b": model(Value::Null) } }));
        let expected = Usage {
            input: None,
            cached: Some(0),
            output: Some(20),
            estimated_cost: None,
        };
        assert_eq!(partly, expected);
        // Work in the background can lead to a second result, whose totals include the first.
        let first =
            result(json!({ "modelUsage": { "a": model(json!(1)) }, "total_cost_usd": 0.5 }));
        let second =
            result(json!({ "modelUsage": { "a": model(json!(5)) }, "total_cost_usd": 0.75 }));
        let both = claude_with(&[first, second], 0).usage;
        assert_eq!((both.input, both.estimated_cost), (Some(8), Some(750_000)));

        let turn = |usage: Value| json!({ "type": "turn.completed", "usage": usage });
        let said = codex_with(
            &[turn(json!({ "input_tokens": 5, "output_tokens": 0 }))],
            Some(0),
        );
        let expected = Usage {
            input: Some(5),
            cached: None,
            output: Some(0),
            estimated_cost: None,
        };
        assert_eq!(said.usage, expected);
        assert_eq!(
            codex_with(&[turn(Value::Null)], Some(0)).usage,
            Usage::default()
        );
        // Another agent took part, whose usage Codex does not report.
        let helper = json!({ "type": "item.started", "item": { "type": "collab_tool_call" } });
        let both = [helper, turn(json!({ "input_tokens": 5 }))];
        assert_eq!(codex_with(&both, Some(0)).usage, Usage::default());
    }

    #[test]
    fn only_a_turn_that_ended_well_has_an_answer() {
        let limited = || {
            Err(Failed::UsageLimited {
                resets_at: Some("1970-01-01T00:00:00Z".into()),
            })
        };
        let good = || result(json!({}));
        let bad = || result(json!({ "is_error": true, "result": "x" }));
        let retries = json!({ "type": "result", "subtype": "error_max_structured_output_retries",
                              "is_error": true, "errors": ["x"] });
        let incomplete =
            |answer: &Result<Value, Failed>| matches!(answer, Err(Failed::Incomplete(_)));
        let unknown = |answer: &Result<Value, Failed>| matches!(answer, Err(Failed::Unknown(_)));

        assert_eq!(claude_with(&[good()], 0).answer, Ok(json!({ "a": 1 })));
        // A warning, or a limit that was waited for, is none.
        assert!(
            claude_with(&[limit("allowed_warning", false), good()], 0)
                .answer
                .is_ok()
        );
        assert!(
            claude_with(
                &[limit("rejected", false), limit("allowed", false), good()],
                0
            )
            .answer
            .is_ok()
        );
        assert_eq!(
            claude_with(&[limit("rejected", false), bad()], 1).answer,
            limited()
        );
        assert_eq!(
            claude_with(&[limit("rejected", false)], 1).answer,
            limited()
        );
        // The subscription is used up, and what goes beyond it would be paid for.
        assert_eq!(
            claude_with(&[limit("allowed", true), good()], 0).answer,
            limited()
        );
        let refused = json!({ "type": "assistant", "error": "rate_limit" });
        let answer = claude_with(&[refused, bad()], 1).answer;
        assert_eq!(answer, Err(Failed::UsageLimited { resets_at: None }));
        assert!(incomplete(&claude_with(&[retries], 1).answer));
        // Some errors are a list. And only the beginning says which model takes part.
        let failed = json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["why"] });
        let init = json!({ "type": "system", "subtype": "init", "model": "m", "session_id": "s" });
        let status = json!({ "type": "system", "subtype": "status", "model": "other" });
        let said = claude_with(&[init, status, failed], 1);
        assert_eq!(said.model.as_deref(), Some("m"));
        let Err(Failed::Unknown(reason)) = said.answer else {
            panic!("{:?}", said.answer);
        };
        assert_eq!(reason, "failed with exit code 1: why");
        for (events, code) in [
            (vec![bad()], 0),
            (vec![bad()], 1),
            (vec![good()], 1),
            (vec![], 0),
        ] {
            assert!(
                unknown(&claude_with(&events, code).answer),
                "{events:?} {code}"
            );
        }

        let message = |text: &str| json!({ "type": "item.completed", "item": { "type": "agent_message", "text": text } });
        let done = || json!({ "type": "turn.completed", "usage": {} });
        let error = |text: &str| json!({ "type": "error", "message": text });
        assert_eq!(
            codex_with(&[message("{}"), done()], Some(0)).answer,
            Ok(json!({}))
        );
        // It lost the connection for a moment.
        assert!(
            codex_with(&[error("again"), message("{}"), done()], Some(0))
                .answer
                .is_ok()
        );
        // Only what it says is an answer, and not what it thought or did afterwards.
        let thought =
            json!({ "type": "item.completed", "item": { "type": "reasoning", "text": "x" } });
        assert_eq!(
            codex_with(&[message("{}"), thought, done()], Some(0)).answer,
            Ok(json!({}))
        );
        assert!(incomplete(&codex_with(&[done()], Some(0)).answer));
        for (events, code) in [
            (vec![message("{}")], Some(0)),
            (vec![message("{}"), done()], Some(1)),
            (vec![message("{}"), done()], None),
            (
                vec![message("{}"), done(), json!({ "type": "turn.failed" })],
                Some(0),
            ),
        ] {
            assert!(
                unknown(&codex_with(&events, code).answer),
                "{events:?} {code:?}"
            );
        }
        for (said, time) in [
            ("You've hit your usage limit. Try again later.", None),
            (
                "You've hit your usage limit or try again at 3:05 PM.",
                Some("3:05 PM"),
            ),
            ("You've hit your usage limit, try again at <b>1</b>.", None),
        ] {
            let resets_at = time.map(String::from);
            assert_eq!(
                codex_with(&[error(said)], Some(1)).answer,
                Err(Failed::UsageLimited { resets_at })
            );
        }
    }
}
