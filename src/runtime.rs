//! Agents (§5): the command for one turn, and what its output means.
//!
//! There are three runtimes: Claude Code and Codex (`cli`), and the mock, a hidden command of this program that follows a
//! script. All get the same workspace, the same instruction and the same supervision, and nothing more is believed about
//! what they return.

use crate::artifact::{Notes, Research, Usage};
use crate::cli;
use crate::config::RuntimeKind;
use crate::engine::StageResult;
use crate::form::{self, Said};
use crate::git::{Failure, Git};
use crate::model::{Flag, Stage};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

/// The hidden command of this program that plays an agent.
pub const COMMAND: &str = "__mock";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// What a runtime needs to know to start a turn. The files are in the directory of the attempt.
pub struct Turn<'a> {
    pub stage: Stage,
    /// How often this stage was started, including now.
    pub number: u32,
    pub model: Option<&'a str>,
    /// Whether external sources may be consulted (§8).
    pub research: bool,
    pub prompt: &'a Path,
    /// The form of the answer.
    pub schema: &'a Path,
    /// The session that this turn goes on with, instead of a new one.
    pub continues: Option<&'a str>,
    /// What the mock does.
    pub script: &'a Path,
    /// Where the answer goes, in the one place where the agent can write there.
    pub output: &'a Path,
}

/// How a turn is started.
pub struct Invocation {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    /// The file that the command reads as its input.
    pub input: Option<PathBuf>,
    /// The file that gets everything the command prints, instead of a log that is cut if it is too long.
    pub output: Option<PathBuf>,
}

pub fn invocation(kind: RuntimeKind, turn: &Turn) -> Result<Invocation, Failure> {
    if kind != RuntimeKind::Mock {
        return Ok(cli::invocation(kind, turn));
    }
    let path = |path: &Path| path.to_string_lossy().into_owned();
    Ok(Invocation {
        program: std::env::current_exe()?,
        arguments: vec![
            COMMAND.into(),
            path(turn.script),
            path(turn.output),
            turn.stage.name(),
            turn.number.to_string(),
        ],
        environment: BTreeMap::new(),
        input: None,
        output: None,
    })
}

/// What the mock hands in as one JSON file, together with `flags` and `notes`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Returned {
    /// Everything but an implementation, which is found in the workspace instead.
    #[serde(default)]
    result: Option<StageResult>,
    /// What an implementer says about its work.
    #[serde(default)]
    summary: Option<String>,
    /// The files that it says it has changed.
    #[serde(default)]
    files: Option<Vec<String>>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Default)]
pub struct Answer {
    pub result: Option<StageResult>,
    pub summary: Option<String>,
    pub files: Option<Vec<String>>,
}

/// Why a turn has no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    /// What came is no complete answer for the stage. Another attempt may give one.
    Incomplete(String),
    /// The account has no usage left.
    UsageLimited {
        /// When it can go on, if the runtime says so.
        resets_at: Option<String>,
    },
    /// Nobody can tell from this whether another attempt would help, or what it would cost.
    Unknown(String),
}

/// The mock refuses to work because the account has no usage left.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageLimit {
    #[serde(default)]
    resets_at: Option<String>,
}

#[derive(Debug)]
pub struct Read {
    pub answer: Result<Answer, Failed>,
    /// The risks that a person has to accept. They count even without a complete answer, but bad ones spoil it.
    pub flags: BTreeSet<Flag>,
    /// They are optional, so bad ones never spoil a good answer, and good ones are kept even if there is no answer.
    pub notes: Notes,
    pub model: Option<String>,
    pub version: Option<String>,
    pub session: Option<String>,
    pub usage: Usage,
}

/// Reads what a turn has returned. `code` is the exit code of the command.
pub fn read(kind: RuntimeKind, output: &Path, stage: Stage, code: Option<i32>) -> Read {
    if kind == RuntimeKind::Mock {
        return read_mock(output, stage, code);
    }
    let said = cli::read(kind, output, code);
    let (answer, flags, notes) = match said.answer {
        Ok(value) => {
            let (rest, flags, notes) = open(value);
            let answer = rest.and_then(|rest| form::read(stage, rest).map_err(malformed));
            let answer = answer.and_then(|said| match said {
                Said::Implemented(work) if work.summary.trim().is_empty() => {
                    Err(malformed("the summary is empty"))
                }
                Said::Implemented(work) => Ok(Answer {
                    result: None,
                    summary: Some(work.summary),
                    files: Some(work.files),
                }),
                Said::Result(result) => Ok(Answer {
                    result: Some(result),
                    ..Answer::default()
                }),
            });
            (answer.map_err(Failed::Incomplete), flags, notes)
        }
        Err(failed) => (Err(failed), BTreeSet::new(), Notes::default()),
    };
    Read {
        answer,
        flags,
        notes,
        model: said.model,
        version: said.version,
        session: said.session,
        usage: said.usage,
    }
}

fn malformed(e: impl std::fmt::Display) -> String {
    format!("malformed output: {e}")
}

/// Takes flags and notes out of an answer. The rest is an error if the flags are not valid.
fn open(mut value: Value) -> (Result<Value, String>, BTreeSet<Flag>, Notes) {
    let mut take = |field| {
        value
            .as_object_mut()
            .and_then(|object| object.remove(field))
    };
    let (flags, notes) = (take("flags"), take("notes"));
    // Each one is taken by itself, so that a misspelled one does not hide another.
    let items = flags
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    let valid = items.filter_map(|flag| Flag::deserialize(flag).ok());
    let valid: BTreeSet<Flag> = valid.collect();
    let all = flags.map_or(
        Ok(BTreeSet::new()),
        serde_json::from_value::<BTreeSet<Flag>>,
    );
    let notes = notes.map_or_else(Notes::default, read_notes);
    (all.map(|_| value).map_err(malformed), valid, notes)
}

/// Reads the output file of the mock.
fn read_mock(file: &Path, stage: Stage, code: Option<i32>) -> Read {
    let content = match fs::metadata(file).map(|file| file.len()) {
        Err(_) => Err("no output was returned".into()),
        Ok(size) if size > MAX_BYTES => Err("the output is larger than 16 MiB".into()),
        Ok(_) => fs::read(file).map_err(|e| format!("the output cannot be read: {e}")),
    };
    let mut read = Read {
        answer: Err(Failed::Incomplete(String::new())),
        flags: BTreeSet::new(),
        notes: Notes::default(),
        model: None,
        version: None,
        session: None,
        usage: Usage::default(),
    };
    let value = content.and_then(|c| serde_json::from_slice::<Value>(&c).map_err(malformed));
    let answer = value.and_then(|value| {
        let (rest, flags, notes) = open(value);
        (read.flags, read.notes) = (flags, notes);
        rest
    });
    let answer = answer.map(|mut value| {
        let limit = value.as_object_mut().and_then(|o| o.remove("usage_limit"));
        (value, limit.and_then(|l| UsageLimit::deserialize(l).ok()))
    });
    read.answer = match (answer, code) {
        (Ok((_, Some(UsageLimit { resets_at }))), _) => Err(Failed::UsageLimited {
            resets_at: resets_at.filter(|time| is_time(time)),
        }),
        (_, Some(code)) if code != 0 => Err(Failed::Incomplete(format!("exit code {code}"))),
        (_, None) => Err(Failed::Incomplete("ended by a signal".into())),
        (Err(reason), _) => Err(Failed::Incomplete(reason)),
        (Ok((value, None)), _) => {
            let returned = serde_json::from_value(value).map_err(malformed);
            let answer = returned.and_then(|mut returned: Returned| {
                read.model = returned.model.take();
                check_answer(returned, stage)
            });
            answer.map_err(Failed::Incomplete)
        }
    };
    read
}

/// Whether this looks like a date and time, such as `2030-01-31T18:00:00Z`. It is only ever shown to people.
pub(crate) fn is_time(text: &str) -> bool {
    let form: String = text
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    let zone = form.strip_prefix("0000-00-00T00:00:00");
    zone.is_some_and(|zone| ["Z", "+00:00", "-00:00"].contains(&zone))
}

fn check_answer(returned: Returned, stage: Stage) -> Result<Answer, String> {
    let expected = match (&returned.result, &returned.summary) {
        (None, Some(summary)) => stage == Stage::Implement && !summary.trim().is_empty(),
        (Some(result), None) => {
            stage != Stage::Implement && result.stage() == stage && returned.files.is_none()
        }
        _ => false,
    };
    if !expected {
        return Err(format!("the output is no answer for `{}`", stage.name()));
    }
    Ok(Answer {
        result: returned.result,
        summary: returned.summary,
        files: returned.files,
    })
}

/// Takes what is valid, item by item.
fn read_notes(value: Value) -> Notes {
    let mut notes = Notes::default();
    let Value::Object(kinds) = value else {
        notes.dropped = 1;
        return notes;
    };
    for (kind, items) in kinds {
        let Value::Array(items) = items else {
            notes.dropped += 1;
            continue;
        };
        for item in items {
            let taken = match kind.as_str() {
                "feedback" => take(item, &mut notes.feedback, |f| {
                    !f.observation.trim().is_empty()
                }),
                "judgments" => take(item, &mut notes.judgments, |_| true),
                "research" => take(item, &mut notes.research, |r: &Research| {
                    r.sources.iter().any(|s| !s.location.trim().is_empty())
                }),
                _ => false,
            };
            notes.dropped += u32::from(!taken);
        }
    }
    notes
}

fn take<T: DeserializeOwned>(item: Value, into: &mut Vec<T>, valid: fn(&T) -> bool) -> bool {
    let item = serde_json::from_value(item).ok().filter(valid);
    let taken = item.is_some();
    into.extend(item);
    taken
}

/// For each stage, the actions of its first turn, its second, and so on.
type Script = BTreeMap<String, Vec<Vec<Action>>>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Write {
        path: String,
        content: String,
    },
    Delete(String),
    /// Commits everything with this message, in the repository of the workspace. No candidate depends on that.
    Commit(String),
    /// Runs this in a shell, which must succeed and can write to `$OUTPUT` what it hands in.
    Run(String),
    /// Waits until this file exists.
    WaitFor(String),
    /// Hands in this output.
    Return(Value),
    /// Refuses to work, as a runtime does when the account has no usage left, with the time when that ends if it is known.
    LimitUsage(Option<String>),
    /// Hands in this text, whatever it is.
    ReturnText(String),
    Exit(i32),
}

/// Plays one turn in the current directory, and returns the exit code.
pub fn mock(script: &Path, output: &Path, stage: &str, turn: usize) -> Result<i32, Failure> {
    let script: Script = serde_saphyr::from_str(&fs::read_to_string(script)?)?;
    let turns = script.get(stage).map_or(&[][..], Vec::as_slice);
    let actions = turn.checked_sub(1).and_then(|turn| turns.get(turn));
    let actions = actions.ok_or_else(|| format!("no script for turn {turn} of `{stage}`"))?;
    for action in actions {
        match action {
            Action::Write { path, content } => {
                if let Some(parent) = Path::new(path).parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(path, content)?;
            }
            Action::Delete(path) => fs::remove_file(path)?,
            Action::Commit(message) => {
                let git = Git::at(".");
                git.run(&["add", "--all"])?;
                git.run(&["commit", "--quiet", "--message", message])?;
            }
            Action::Run(command) => {
                let status = Command::new("sh")
                    .args(["-c", command])
                    .env("OUTPUT", output)
                    .status()?;
                if !status.success() {
                    return Err(format!("`{command}` failed: {status}").into());
                }
            }
            Action::WaitFor(path) => {
                while !Path::new(path).exists() {
                    thread::sleep(Duration::from_millis(20));
                }
            }
            Action::Return(value) => fs::write(output, value.to_string())?,
            Action::LimitUsage(resets_at) => {
                let limit = json!({ "usage_limit": { "resets_at": resets_at } });
                fs::write(output, limit.to_string())?;
                return Ok(1);
            }
            Action::ReturnText(text) => fs::write(output, text)?,
            Action::Exit(code) => return Ok(*code),
        }
    }
    Ok(0)
}
