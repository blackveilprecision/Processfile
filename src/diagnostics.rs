//! How the command line is used, and where people and agents stumble. An agent that guesses at an option gives feedback
//! without knowing it. And which turns of agents have failed, with the version of their CLI.
//!
//! This is no part of any run: nothing here reaches the engine, and a failure to record is ignored. Lines are only
//! collected for now. Attempts before a success and the time they took follow from their order.
//!
//! No value is ever recorded. A name that the command line does not know is only recorded if it looks like one, because
//! it could be anything that was typed in the wrong place.

use crate::config::RuntimeKind;
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const FILE: &str = "diagnostics.jsonl";
/// shortcut: recording stops at this size; rotate the file when something reads it.
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub command: Option<String>,
    pub known_options: BTreeSet<String>,
    pub unknown_options: BTreeSet<String>,
}

#[derive(Serialize)]
struct Line<'a> {
    at: u64,
    version: &'a str,
    #[serde(flatten)]
    usage: Usage,
    /// The kind of usage error, or a request for help.
    failure: Option<String>,
    exit_code: Option<u8>,
    /// Set for commands that an agent or a check gave. Its stage, role and runtime are found with the attempt.
    run: Option<String>,
    attempt: Option<String>,
}

/// Reduces what was typed to a pattern.
pub fn usage(cli: &clap::Command, arguments: &[String]) -> Usage {
    let mut arguments = arguments.iter().peekable();
    let (mut known, mut command) = (cli, Vec::new());
    while known.has_subcommands()
        && let Some(name) = arguments.next_if(|a| !a.starts_with('-'))
    {
        let Some(found) = known.find_subcommand(name) else {
            command.push(name_or_unnamed(name));
            break;
        };
        command.push(found.get_name().into());
        known = found;
    }
    let mut usage = Usage {
        command: (!command.is_empty()).then(|| command.join(" ")),
        known_options: BTreeSet::new(),
        unknown_options: BTreeSet::new(),
    };
    while let Some(argument) = arguments.next() {
        if argument == "--" {
            break;
        }
        let Some(name) = argument.strip_prefix("--") else {
            // shortcut: no command has short options but -h and -V; look them up here once one does.
            continue;
        };
        let (name, value) = match name.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (name, None),
        };
        let mut options = known.get_arguments();
        let option = options.find(|option| option.get_long() == Some(name));
        let Some(option) = option else {
            if name == "help" || name == "version" {
                usage.known_options.insert(name.into());
            } else {
                usage.unknown_options.insert(name_or_unnamed(name));
            }
            continue;
        };
        usage.known_options.insert(name.into());
        if value.is_none() && option.get_action().takes_values() {
            // The value may look like an option.
            arguments.next();
        }
    }
    usage
}

fn name_or_unnamed(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_lowercase() || b == b'-';
    if (1..=24).contains(&text.len()) && text.bytes().all(plain) {
        text.into()
    } else {
        "(not a name)".into()
    }
}

/// A turn of an agent that has failed. The reason stays with the attempt, because it can quote anything.
#[derive(Serialize)]
pub struct Turn<'a> {
    pub kind: &'a str,
    pub runtime: RuntimeKind,
    /// Only the number in it is recorded.
    pub runtime_version: Option<String>,
    pub stage: String,
}

#[derive(Serialize)]
struct Failed<'a> {
    at: u64,
    version: &'a str,
    failed_turn: Turn<'a>,
    run: &'a str,
    attempt: u32,
}

/// Adds a line about a turn of a run. Never fails.
pub fn failed(home: &Path, mut turn: Turn, run: &str, attempt: u32) {
    let number = |word: &str| {
        let version = |b: u8| b.is_ascii_digit() || b == b'.';
        word.len() <= 24 && word.contains('.') && word.bytes().all(version)
    };
    let said = turn.runtime_version.unwrap_or_default();
    turn.runtime_version = said.split_whitespace().find(|w| number(w)).map(Into::into);
    let line = Failed {
        at: now(),
        version: env!("CARGO_PKG_VERSION"),
        failed_turn: turn,
        run,
        attempt,
    };
    add(home, &line);
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |time| time.as_secs())
}

/// Adds a line about a command. Never fails.
pub fn record(home: &Path, usage: Usage, failure: Option<String>, exit_code: Option<u8>) {
    let identifier = |name: &str| {
        let value = std::env::var(name).ok()?;
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        (value.len() <= 32 && value.bytes().all(plain)).then_some(value)
    };
    let line = Line {
        at: now(),
        version: env!("CARGO_PKG_VERSION"),
        usage,
        failure,
        exit_code,
        run: identifier(crate::executor::RUN),
        attempt: identifier(crate::executor::ATTEMPT),
    };
    add(home, &line);
}

/// Only if there is a state directory.
fn add(home: &Path, line: &impl Serialize) {
    let file = home.join(FILE);
    if !home.is_dir() || fs::metadata(&file).is_ok_and(|file| file.len() > MAX_BYTES) {
        return;
    }
    let Ok(mut line) = serde_json::to_vec(line) else {
        return;
    };
    line.push(b'\n');
    let mut options = OpenOptions::new();
    let file = options.append(true).create(true).mode(0o600).open(file);
    let _ = file.and_then(|mut file| file.write_all(&line));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_number_of_a_version_is_noted() {
        let home = tempfile::tempdir().unwrap();
        for (said, expected) in [
            ("codex-cli 0.179.0", Some("0.179.0")),
            ("2.1.358 (Claude Code)", Some("2.1.358")),
            ("/home/ada/bin.old says 7", None),
            ("1.1.1.1.1.1.1.1.1.1.1.1.1", None),
            ("", None),
        ] {
            let turn = Turn {
                kind: "blocked",
                runtime: RuntimeKind::Codex,
                runtime_version: Some(said.into()),
                stage: "plan".into(),
            };
            failed(home.path(), turn, "run", 1);
            let text = fs::read_to_string(home.path().join(FILE)).unwrap();
            let line: serde_json::Value =
                serde_json::from_str(text.lines().last().unwrap()).unwrap();
            let noted = line["failed_turn"]["runtime_version"].as_str();
            assert_eq!(noted, expected, "{text}");
            assert!(line["at"].as_u64().unwrap() > 1_700_000_000, "{text}");
        }
    }

    #[test]
    fn file_does_not_grow_forever() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(FILE);
        for (size, grows) in [(MAX_BYTES, true), (MAX_BYTES + 1, false)] {
            fs::write(&file, vec![b' '; size as usize]).unwrap();
            add(home.path(), &"a line");
            assert_eq!(fs::metadata(&file).unwrap().len() > size, grows);
        }
    }
}
