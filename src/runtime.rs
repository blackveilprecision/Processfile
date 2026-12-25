//! Agents (§5): the command for one turn, and what its output means.
//!
//! The only runtime so far is the mock, a hidden command of this program that follows a script. It gets the same workspace
//! and the same supervision as any other agent, and nothing more is believed about what it returns.

use crate::artifact::{Notes, Research};
use crate::config::{RuntimeKind, Snapshot};
use crate::engine::StageResult;
use crate::git::{Failure, Git};
use crate::model::{Flag, Stage};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

/// The hidden command of this program that plays an agent.
pub const COMMAND: &str = "__mock";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// What an agent hands in as one JSON file, together with `flags` and `notes`.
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

#[derive(Debug)]
pub struct Answer {
    pub model: Option<String>,
    pub result: Option<StageResult>,
    pub summary: Option<String>,
    pub files: Option<Vec<String>>,
}

/// The runtime refused to work because the account has no usage left.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageLimit {
    /// When it can go on, if the runtime says so.
    #[serde(default)]
    pub resets_at: Option<String>,
}

#[derive(Debug)]
pub struct Read {
    pub limit: Option<UsageLimit>,
    /// The error says why there is no complete answer for the stage.
    pub answer: Result<Answer, String>,
    /// The risks that a person has to accept. They count even without a complete answer, but bad ones spoil it.
    pub flags: BTreeSet<Flag>,
    /// They are optional, so bad ones never spoil a good answer, and good ones are kept even if there is no answer.
    pub notes: Notes,
}

/// Reads the output file.
pub fn read(file: &Path, stage: Stage) -> Read {
    let content = match fs::metadata(file).map(|file| file.len()) {
        Err(_) => Err("no output was returned".into()),
        Ok(size) if size > MAX_BYTES => Err("the output is larger than 16 MiB".into()),
        Ok(_) => fs::read(file).map_err(|e| format!("the output cannot be read: {e}")),
    };
    let malformed = |e: serde_json::Error| format!("malformed output: {e}");
    let value = content.and_then(|c| serde_json::from_slice::<Value>(&c).map_err(malformed));
    let mut value = match value {
        Ok(value) => value,
        Err(reason) => {
            return Read {
                limit: None,
                answer: Err(reason),
                flags: BTreeSet::new(),
                notes: Notes::default(),
            };
        }
    };
    let mut take = |field| {
        value
            .as_object_mut()
            .and_then(|object| object.remove(field))
    };
    let (flags, notes) = (take("flags"), take("notes"));
    let limit = take("usage_limit").and_then(|limit| UsageLimit::deserialize(limit).ok());
    let limit = limit.map(|limit| UsageLimit {
        resets_at: limit.resets_at.filter(|time| is_time(time)),
    });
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
    let answer = all.and_then(|_| serde_json::from_value(value));
    let answer = answer.map_err(malformed);
    Read {
        limit,
        answer: answer.and_then(|answer| check_answer(answer, stage)),
        flags: valid,
        notes: notes.map_or_else(Notes::default, read_notes),
    }
}

/// Whether this looks like a date and time, such as `2030-01-31T18:00:00Z`. It is only ever shown to people.
fn is_time(text: &str) -> bool {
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
        model: returned.model,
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

/// The arguments of this program for a turn of the mock.
pub fn mock_arguments(script: &Path, output: &Path, stage: &str, turn: u32) -> Vec<String> {
    let path = |path: &Path| path.to_string_lossy().into_owned();
    vec![
        COMMAND.into(),
        path(script),
        path(output),
        stage.into(),
        turn.to_string(),
    ]
}

/// Real runtimes follow in milestone 1b.
pub fn is_available(kind: RuntimeKind) -> bool {
    kind == RuntimeKind::Mock
}

pub fn mock_script<'a>(snapshot: &'a Snapshot, script: Option<&str>) -> &'a str {
    script.map_or("", |path| snapshot.file(path))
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
