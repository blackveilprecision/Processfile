//! Agents (§5): the command for one turn, and what its output means.
//!
//! The only runtime so far is the mock, a hidden command of this program that follows a script. It gets the same workspace
//! and the same supervision as any other agent, and nothing more is believed about what it returns.

use crate::artifact::{Agent, Notes};
use crate::config::{RuntimeKind, Snapshot};
use crate::engine::StageResult;
use crate::git::{Failure, Git};
use crate::model::{Flag, Stage};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

/// The hidden command of this program that plays an agent.
pub const COMMAND: &str = "__mock";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// What an agent hands in as one JSON file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Returned {
    /// Everything but an implementation, which is found in the workspace instead.
    #[serde(default)]
    result: Option<StageResult>,
    /// What an implementer says about its work.
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    flags: BTreeSet<Flag>,
    #[serde(default)]
    notes: Option<Value>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug)]
pub struct Answer {
    pub agent: Agent,
    pub result: Option<StageResult>,
    pub summary: Option<String>,
    pub flags: BTreeSet<Flag>,
    pub notes: Notes,
}

/// Reads the output file. The error says why it is not a complete answer for this stage.
pub fn read(file: &Path, runtime: &str, stage: Stage, feedback: u32) -> Result<Answer, String> {
    let size = fs::metadata(file).map_err(|_| "no output was returned")?;
    if size.len() > MAX_BYTES {
        return Err("the output is larger than 16 MiB".into());
    }
    let content = fs::read(file).map_err(|e| format!("the output cannot be read: {e}"))?;
    let returned: Returned =
        serde_json::from_slice(&content).map_err(|e| format!("malformed output: {e}"))?;
    let expected = match (&returned.result, &returned.summary) {
        (None, Some(summary)) => stage == Stage::Implement && !summary.trim().is_empty(),
        (Some(result), None) => stage != Stage::Implement && result.stage() == stage,
        _ => false,
    };
    if !expected {
        return Err(format!("the output is no answer for `{}`", stage.name()));
    }
    // Notes are optional, so bad ones never spoil a good result.
    let notes = returned.notes.and_then(|n| serde_json::from_value(n).ok());
    let mut notes: Notes = notes.unwrap_or_default();
    notes.feedback.truncate(feedback as usize);
    Ok(Answer {
        agent: Agent {
            runtime: runtime.into(),
            model: returned.model,
        },
        result: returned.result,
        summary: returned.summary,
        flags: returned.flags,
        notes,
    })
}

/// The arguments of this program for a turn of the mock.
pub fn mock_arguments(script: &Path, output: &Path, stage: Stage, turn: u32) -> Vec<String> {
    let path = |path: &Path| path.to_string_lossy().into_owned();
    vec![
        COMMAND.into(),
        path(script),
        path(output),
        stage.name(),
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
    /// Commits everything with this message.
    Commit(String),
    /// Runs this in a shell, which must succeed.
    Run(String),
    /// Hands in this output.
    Return(Value),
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
                let status = Command::new("sh").args(["-c", command]).status()?;
                if !status.success() {
                    return Err(format!("`{command}` failed: {status}").into());
                }
            }
            Action::Return(value) => fs::write(output, value.to_string())?,
            Action::ReturnText(text) => fs::write(output, text)?,
            Action::Exit(code) => return Ok(*code),
        }
    }
    Ok(0)
}
