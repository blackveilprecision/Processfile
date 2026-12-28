//! Offline experiment. Only the synthetic fixture supplies admission evidence.
#[path = "wire.rs"]
mod wire;
use processfile::{
    artifact::Ending,
    cli,
    config::RuntimeKind,
    form,
    model::Stage,
    runtime::{self, Failed, Read},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use wire::Wire;

fn unknown(reason: &str) -> Failed {
    Failed::Unknown(reason.into())
}
type Checked<T> = Result<T, Failed>;

// Built only as an integration test module. Even supplied fixture proofs
// cannot select a different executable by supplying its hash.
pub static FAKE_DIGEST: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(|| {
    Sha256::digest(fs::read(env!("CARGO_BIN_EXE_fake-codex")).unwrap()).into()
});

pub struct Binary(pub PathBuf, pub [u8; 32]);
impl Binary {
    fn verify(&self) -> Checked<()> {
        let path = &self.0;
        if path.is_absolute()
            && path.is_file()
            && fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            && fs::read(path).is_ok_and(|bytes| Sha256::digest(bytes)[..] == self.1)
        {
            Ok(())
        } else {
            Err(unknown("unverified executable"))
        }
    }
}

#[derive(Default)]
pub struct Proofs {
    pub contained: Option<()>,
    pub no_charges: Option<()>,
    pub allowance: Option<u32>,
}
pub struct Fixture {
    pub server: Binary,
    pub helpers: Vec<Binary>,
    pub env: BTreeMap<String, String>,
    pub proofs: Proofs,
    pub input: PathBuf,
    pub prompt: String,
    pub model: String,
    pub stage: Stage,
    pub timeout: Duration,
    pub cancel_after: Option<Duration>,
}
/// A tool item of the current turn that ended badly, kept as reported.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolFailure {
    pub item_id: Value,
    pub item_type: String,
    pub status: Value,
    pub exit_code: Option<i64>,
    /// The structured error, or the first 4 KiB of a command's output.
    pub error: Value,
}
/// The cause of the last failed read of the required input.
#[derive(Clone, Debug, PartialEq)]
pub struct InputFailure {
    pub item_id: Value,
    pub command: String,
    pub status: Value,
    pub exit_code: Option<i64>,
    pub output: String,
}
/// What is known about a tool call that was under way when the turn was interrupted.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ToolEnd {
    #[default]
    None,
    /// The server reported the item's end and then the interrupted turn. Only its word.
    Reported,
    Uncertain(String),
}
#[derive(Default, Debug)]
pub struct Record {
    pub spawned: Option<Instant>,
    pub thread: Option<String>,
    pub starts: usize,
    pub turns: usize,
    /// Request id and method of every denied server request.
    pub denials: Vec<(Value, String)>,
    pub stale: usize,
    /// Messages for the turn after `turn/interrupt` was sent. None of them count.
    pub late: usize,
    pub interrupted: bool,
    pub tool_failures: Vec<ToolFailure>,
    pub input_failure: Option<InputFailure>,
    pub tool_end: ToolEnd,
}
pub struct Outcome {
    pub read: Read,
    pub ending: Ending,
    pub record: Record,
}

impl Fixture {
    fn check(&self) -> Checked<String> {
        let p = &self.proofs;
        if p.contained.is_none() || p.no_charges.is_none() || p.allowance.unwrap_or_default() == 0 {
            return Err(unknown("missing admission proof"));
        }
        for key in self.env.keys() {
            let name = key.to_ascii_uppercase();
            if ["KEY", "TOKEN", "SECRET", "PASSWORD", "OPENAI_BASE_URL"]
                .iter()
                .any(|s| name.contains(s))
            {
                return Err(unknown("forbidden environment"));
            }
        }
        let home = self
            .env
            .get("CODEX_HOME")
            .ok_or(unknown("missing configuration"))?;
        tempfile::NamedTempFile::new_in(home)
            .and_then(|f| f.close())
            .map_err(|_| unknown("configuration unavailable"))?;
        for helper in &self.helpers {
            helper.verify()?
        }
        let path = &self.input;
        if !path.is_file()
            || path.canonicalize().as_ref().ok() != Some(path)
            || !path
                .as_os_str()
                .as_encoded_bytes()
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(b))
        {
            return Err(unknown("invalid input path"));
        }
        let contents = fs::read_to_string(path)
            .ok()
            .filter(|c| !c.is_empty())
            .ok_or(unknown("the required input cannot be read"))?;
        if self.server.1 != *FAKE_DIGEST {
            return Err(unknown("only the fixture executable is allowed"));
        }
        self.server.verify()?;
        Ok(contents)
    }
    pub fn run(&mut self, resume: Option<&str>) -> Outcome {
        let mut record = Record::default();
        let mut ending = Ending::Exited;
        let mut read = self
            .execute(resume, &mut record, &mut ending)
            .unwrap_or_else(|error| Read {
                answer: Err(error),
                flags: Default::default(),
                notes: Default::default(),
                model: None,
                version: None,
                session: None,
                usage: Default::default(),
            });
        read.session = record.thread.clone().or(resume.map(Into::into));
        Outcome {
            read,
            ending,
            record,
        }
    }
    fn execute(
        &mut self,
        resume: Option<&str>,
        record: &mut Record,
        ending: &mut Ending,
    ) -> Checked<Read> {
        let contents = self.check()?;
        let cwd = self.input.parent().unwrap();
        record.spawned = Some(Instant::now());
        let wire = Wire::start(
            Command::new(&self.server.0)
                .env_clear()
                .envs(&self.env)
                .current_dir(cwd),
        )?;
        record.starts += 1;
        let mut client = Client { wire, record };
        let init = client.call(
            "initialize",
            json!({"clientInfo":{"name":"fixture","version":"0.1"}}),
            Instant::now() + self.timeout,
        )?;
        if !init["userAgent"].is_string() {
            return Err(unknown("initialization"));
        }
        client.wire.send(json!({"method":"initialized"}))?;
        let mut ask = |method, params| client.call(method, params, Instant::now() + self.timeout);
        if ask("account/read", json!({"refreshToken":false}))?["account"]["type"] != "chatgpt" {
            return Err(unknown("subscription unavailable"));
        }
        limits(&ask("account/rateLimits/read", json!({}))?["rateLimits"])?;
        let mut params =
            json!({"model":self.model,"cwd":cwd,"sandbox":"read-only","approvalPolicy":"never"});
        let method = if let Some(id) = resume {
            params["threadId"] = json!(id);
            "thread/resume"
        } else {
            "thread/start"
        };
        let result = ask(method, params)?;
        let thread = id(&result["thread"])?;
        if resume.is_some_and(|old| old != thread) {
            return Err(unknown("wrong thread"));
        }
        client.record.thread = Some(thread.into());
        let params = json!({"threadId":thread,"input":[{"type":"text","text":self.prompt}],"outputSchema":form::schema(self.stage)});
        *self.proofs.allowance.as_mut().unwrap() -= 1;
        client.record.turns += 1;
        let cancel = self.cancel_after.is_some_and(|d| d < self.timeout);
        let end = Instant::now() + self.cancel_after.unwrap_or(self.timeout).min(self.timeout);
        let mut turn = None;
        let mut events = Events::new(&self.input, contents);
        let result = client.collect(thread, params, end, &mut turn, &mut events);
        client.record.tool_failures = std::mem::take(&mut events.tool_failures);
        let stop = |client: &mut Client, events: &Events| {
            if let Some(turn) = &turn {
                client.record.tool_end = client.interrupt(thread, turn, &events.running)
            }
        };
        match result {
            Ok(true) => {
                let (read, failure) = events.finish(self.stage)?;
                client.record.input_failure = failure;
                Ok(read)
            }
            Ok(false) => {
                *ending = if cancel {
                    Ending::Cancelled
                } else {
                    Ending::TimedOut
                };
                stop(&mut client, &events);
                Err(unknown("turn stopped"))
            }
            Err(e) => {
                if matches!(e, Failed::UsageLimited { .. }) {
                    stop(&mut client, &events)
                }
                Err(e)
            }
        }
    }
}

fn id(object: &Value) -> Checked<&str> {
    object["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(unknown("missing id"))
}
fn limited(reset: &Value) -> Failed {
    Failed::UsageLimited {
        resets_at: reset.as_u64().map(|s| s.to_string()),
    }
}
fn limits(value: &Value) -> Checked<()> {
    let credits = &value["credits"];
    if credits["hasCredits"] != false
        || credits["unlimited"] != false
        || !credits.get("balance").is_some_and(|balance| {
            balance.is_null() || matches!(balance.as_str(), Some("0" | "0.00"))
        })
    {
        return Err(unknown("credits not excluded"));
    }
    for name in ["primary", "secondary"] {
        let window = &value[name];
        match window["usedPercent"].as_u64() {
            Some(0..=99) => (),
            Some(100) => return Err(limited(&window["resetsAt"])),
            _ => return Err(unknown("missing limits")),
        }
    }
    Ok(())
}

struct Client<'a> {
    wire: Wire,
    record: &'a mut Record,
}
impl Client<'_> {
    // Server requests can arrive at any point, including during initialization.
    fn next(&mut self, end: Instant) -> Checked<Option<Value>> {
        while let Some(v) = self.wire.next(end)? {
            match (v.get("method"), v.get("id")) {
                (Some(Value::String(method)), Some(id)) => {
                    self.wire.deny(id, method)?;
                    self.record.denials.push((id.clone(), method.clone()));
                }
                (Some(Value::String(_)), None) | (None, Some(_)) => return Ok(Some(v)),
                _ => return Err(unknown("invalid envelope")),
            }
        }
        Ok(None)
    }
    fn call(&mut self, method: &str, params: Value, end: Instant) -> Checked<Value> {
        let request = self.wire.request(method, params)?;
        while let Some(v) = self.next(end)? {
            if v["method"] == "account/rateLimits/updated" {
                limits(&v["params"]["rateLimits"])?;
                continue;
            }
            if v["id"] == request {
                if method == "thread/resume"
                    && v["error"]["message"]
                        .as_str()
                        .is_some_and(cli::lacks_session)
                {
                    return Err(Failed::Incomplete("lost session".into()));
                }
                return response(v);
            }
            self.record.stale += 1;
        }
        Err(unknown("preflight timeout"))
    }
    fn collect(
        &mut self,
        thread: &str,
        params: Value,
        end: Instant,
        turn: &mut Option<String>,
        events: &mut Events,
    ) -> Checked<bool> {
        let request = self.wire.request("turn/start", params)?;
        while let Some(v) = self.next(end)? {
            let p = &v["params"];
            if v["method"] == "account/rateLimits/updated" {
                if let Err(e) = limits(&p["rateLimits"]) {
                    return Err(match e {
                        Failed::UsageLimited { .. } => e,
                        _ => limited(&Value::Null),
                    });
                }
                continue;
            }
            if turn.is_none() && v["id"] == request {
                *turn = Some(id(&response(v)?["turn"])?.into());
                continue;
            }
            let Some(active) = turn.as_deref() else {
                self.record.stale += 1;
                continue;
            };
            let completed = v["method"] == "turn/completed";
            let event_turn = if completed {
                &p["turn"]["id"]
            } else {
                &p["turnId"]
            };
            if p["threadId"] != thread || event_turn != active {
                self.record.stale += 1;
                continue;
            }
            match v["method"].as_str() {
                Some("item/started" | "item/completed") => {
                    events.item(&p["item"], v["method"] == "item/completed")?
                }
                Some("thread/tokenUsage/updated") => {
                    events.usage = p["tokenUsage"]["total"].clone()
                }
                Some("turn/completed") => {
                    let t = &p["turn"];
                    *turn = None;
                    return match t["status"].as_str() {
                        Some("completed") if t["error"].is_null() => Ok(true),
                        Some("failed") if t["error"]["codexErrorInfo"] == "usageLimitExceeded" => {
                            Err(limited(&t["error"]["resetsAt"]))
                        }
                        _ => Err(unknown("turn failed")),
                    };
                }
                _ => (),
            }
        }
        Ok(false)
    }
    /// Asks the server to stop, waits a short grace period, then ends the child. Nothing that arrives counts.
    fn interrupt(&mut self, thread: &str, turn: &str, running: &BTreeSet<String>) -> ToolEnd {
        self.record.interrupted = true;
        let _ = self
            .wire
            .request("turn/interrupt", json!({"threadId":thread,"turnId":turn}));
        let end = Instant::now() + GRACE;
        let mut open = running.clone();
        let mut tools = !open.is_empty();
        let mut interrupted = false;
        while let Ok(Some(v)) = self.next(end) {
            let p = &v["params"];
            let completed = v["method"] == "turn/completed";
            let event_turn = if completed {
                &p["turn"]["id"]
            } else {
                &p["turnId"]
            };
            if p["threadId"] != thread || event_turn != turn {
                continue;
            }
            self.record.late += 1;
            // A start that crossed the interrupt is still a call that may run. Neither counts as evidence.
            if let Some(id) = tool(&p["item"]) {
                match v["method"].as_str() {
                    Some("item/started") => {
                        tools = true;
                        open.insert(id.into());
                    }
                    Some("item/completed") => {
                        open.remove(id);
                    }
                    _ => (),
                }
            }
            if completed {
                interrupted = p["turn"]["status"] == "interrupted";
                break;
            }
        }
        self.wire.kill();
        match open.iter().next() {
            Some(id) => ToolEnd::Uncertain(format!(
                "cancelled during tool call {id}; its end was not observed"
            )),
            None if !tools => ToolEnd::None,
            None if interrupted => ToolEnd::Reported,
            None => ToolEnd::Uncertain(
                "cancelled during a tool call; the interrupted turn was not reported".into(),
            ),
        }
    }
}
/// The id of a tool item, which may run until its end is reported.
fn tool(item: &Value) -> Option<&str> {
    let kind = item["type"].as_str()?;
    if matches!(kind, "commandExecution" | "mcpToolCall" | "dynamicToolCall") {
        item["id"].as_str()
    } else {
        None
    }
}
const GRACE: Duration = Duration::from_millis(200);
const KIB4: usize = 4096;
fn head(text: &str) -> String {
    let mut end = text.len().min(KIB4);
    while !text.is_char_boundary(end) {
        end -= 1
    }
    text[..end].into()
}
fn response(mut v: Value) -> Checked<Value> {
    if v.get("error").is_some() || !v["result"].is_object() {
        return Err(unknown("request failed"));
    }
    Ok(v["result"].take())
}

fn reads(command: &str, path: &Path) -> bool {
    for cat in ["cat", "/bin/cat"] {
        let read = format!("{cat} {}", path.display());
        if command == read {
            return true;
        }
        for shell in ["sh", "bash", "/bin/sh", "/bin/bash"] {
            for flag in ["-c", "-lc"] {
                if command == format!("{shell} {flag} '{read}'") {
                    return true;
                }
            }
        }
    }
    false
}

struct Events {
    path: PathBuf,
    contents: String,
    message: Option<String>,
    usage: Value,
    helpers: bool,
    /// Tool items that started and have not completed.
    running: BTreeSet<String>,
    tool_failures: Vec<ToolFailure>,
    read: bool,
    failed: Option<InputFailure>,
}
impl Events {
    fn new(path: &Path, contents: String) -> Self {
        Self {
            path: path.into(),
            contents,
            message: None,
            usage: Value::Null,
            helpers: false,
            running: BTreeSet::new(),
            tool_failures: Vec::new(),
            read: false,
            failed: None,
        }
    }
    fn item(&mut self, item: &Value, done: bool) -> Checked<()> {
        let kind = item["type"].as_str().ok_or(unknown("invalid item"))?;
        if let Some(id) = tool(item) {
            if done {
                self.running.remove(id);
            } else {
                self.running.insert(id.into());
            }
        }
        if !done
            && !matches!(
                kind,
                "collabAgentToolCall" | "collabToolCall" | "subAgentActivity"
            )
        {
            return Ok(());
        }
        let status = &item["status"];
        let exit_code = item["exitCode"].as_i64();
        match kind {
            "collabAgentToolCall" | "collabToolCall" | "subAgentActivity" => self.helpers = true,
            "agentMessage" => {
                match &item["phase"] {
                    Value::Null => (),
                    phase if phase == "commentary" => return Ok(()),
                    phase if phase == "final_answer" => (),
                    _ => return Err(unknown("unknown message phase")),
                }
                self.message = Some(
                    item["text"]
                        .as_str()
                        .ok_or(unknown("invalid message"))?
                        .into(),
                )
            }
            "commandExecution" => {
                let output = item["aggregatedOutput"].as_str().unwrap_or_default();
                if exit_code.is_some_and(|c| c != 0) || status == "failed" || status == "declined" {
                    self.tool_failures.push(ToolFailure {
                        item_id: item["id"].clone(),
                        item_type: kind.into(),
                        status: status.clone(),
                        exit_code,
                        error: json!(head(output)),
                    })
                }
                let Some(command) = item["command"].as_str().filter(|c| reads(c, &self.path))
                else {
                    return Ok(());
                };
                if status == "completed"
                    && exit_code == Some(0)
                    && item["aggregatedOutput"] == self.contents.as_str()
                {
                    self.read = true
                } else {
                    self.failed = Some(InputFailure {
                        item_id: item["id"].clone(),
                        command: command.into(),
                        status: status.clone(),
                        exit_code,
                        output: head(output),
                    })
                }
            }
            "mcpToolCall" | "dynamicToolCall" if !item["error"].is_null() || status == "failed" => {
                self.tool_failures.push(ToolFailure {
                    item_id: item["id"].clone(),
                    item_type: kind.into(),
                    status: status.clone(),
                    exit_code,
                    error: item["error"].clone(),
                })
            }
            _ => (),
        }
        Ok(())
    }
    fn finish(self, stage: Stage) -> Checked<(Read, Option<InputFailure>)> {
        let mut file = tempfile::NamedTempFile::new().map_err(|_| unknown("temporary output"))?;
        let mut emit = |v: Value| writeln!(file, "{v}").map_err(|_| unknown("output write"));
        if let Some(text) = self.message {
            emit(json!({"type":"item.completed","item":{"type":"agent_message","text":text}}))?
        }
        if self.helpers {
            emit(json!({"type":"item.started","item":{"type":"collab_tool_call"}}))?
        }
        let u = self.usage;
        emit(
            json!({"type":"turn.completed","usage":{"input_tokens":u["inputTokens"],"cached_input_tokens":u["cachedInputTokens"],"output_tokens":u["outputTokens"]}}),
        )?;
        let mut read = runtime::read(RuntimeKind::Codex, file.path(), stage, Some(0));
        let open = matches!(read.answer, Ok(_) | Err(Failed::Incomplete(_)));
        if open && !self.read {
            read.answer = Err(match &self.failed {
                // Only fixed words, so that no provider output can look like a lost session.
                Some(f) => unknown(&format!(
                    "the required input could not be read ({}, exit {})",
                    f.status
                        .as_str()
                        .filter(|s| ["completed", "failed", "declined", "inProgress"].contains(s))
                        .unwrap_or("unknown status"),
                    f.exit_code.map_or("none".into(), |c| c.to_string())
                )),
                None => Failed::Incomplete("the input was not read".into()),
            })
        }
        Ok((read, if self.read { None } else { self.failed }))
    }
}
