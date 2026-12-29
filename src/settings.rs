//! The settings of the machine (§3). They belong to the user: no repository has them, and no stage can write them.

use crate::boundary::real;
use serde::de::{Error, value::StrDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The file, next to the engine's state. That is hidden from agents and checks, wherever it is.
pub const SETTINGS: &str = "settings.yaml";

/// Below the home directory, one login directory of Claude Code per alias. Every boundary hides it, configured or not.
pub const ACCOUNTS: &str = ".claude-accounts";

/// The login directory of an alias.
pub fn login(home: &Path, name: &str) -> PathBuf {
    home.join(ACCOUNTS).join(name)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub capacity: crate::config::Resources,
    /// More places that agents and checks can write (§6).
    pub writable: Vec<String>,
    /// Who may act in the user's place (§10).
    pub delegates: Vec<Grant>,
    pub authorizations: Vec<Authorization>,
    /// Which Claude Code logins turns may use, in this order (§5). Without it, the one that the engine's environment names.
    pub claude_accounts: Option<ClaudeAccounts>,
    /// Focused rechecks of #53 (docs/review-value.md) for runs created from now on. Off by default. It grants nothing.
    pub focused_rechecks: bool,
}

/// Only names: each is the login directory `~/.claude-accounts/<name>`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaudeAccounts {
    pub order: Vec<String>,
    /// Only this one, and never another.
    #[serde(default)]
    pub pin: Option<String>,
}

impl ClaudeAccounts {
    /// Those that may be used, in order.
    pub fn candidates(&self) -> Vec<&str> {
        match &self.pin {
            Some(pin) => vec![pin.as_str()],
            None => self.order.iter().map(String::as_str).collect(),
        }
    }
}

fn check_accounts(accounts: &ClaudeAccounts, macos: bool) -> Result<(), String> {
    if macos {
        return Err(
            "claude_accounts is not supported on macOS: Claude Code may take its login from the keychain, which no \
             boundary can confine to one alias"
                .into(),
        );
    }
    if accounts.order.is_empty() {
        return Err("`order` must name at least one account".into());
    }
    let mut seen: Vec<&String> = Vec::new();
    for name in &accounts.order {
        // It is one directory, and part of a command that people copy.
        let simple = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || !name.chars().all(simple) {
            return Err(format!(
                "`{name:?}` must consist of letters, digits, `-`, `_` and `.`"
            ));
        }
        if seen.iter().any(|other| other.eq_ignore_ascii_case(name)) {
            return Err(format!("`{name}` is named twice"));
        }
        seen.push(name);
    }
    if let Some(pin) = &accounts.pin
        && !accounts.order.contains(pin)
    {
        return Err(format!("the pin `{pin}` is not in `order`"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Approve,
    Fix,
}

fn approving() -> BTreeSet<Permission> {
    BTreeSet::from([Permission::Approve])
}
fn only_approving(may: &BTreeSet<Permission>) -> bool {
    may.len() == 1 && may.contains(&Permission::Approve)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowedReason {
    BrokenCompatibility,
    LastingConsequences,
}

/// Each entry is a name as text. An enum would also accept a mapping such as `{broken_compatibility: }`.
fn named<'de, D: Deserializer<'de>>(from: D) -> Result<BTreeSet<AllowedReason>, D::Error> {
    let mut allowed = BTreeSet::new();
    for name in Vec::<String>::deserialize(from)? {
        let text = StrDeserializer::<D::Error>::new(&name);
        let reason = AllowedReason::deserialize(text)
            .map_err(|e| D::Error::custom(format!("allow_reasons: {e}")))?;
        if !allowed.insert(reason) {
            return Err(D::Error::custom(format!(
                "allow_reasons names `{name}` twice"
            )));
        }
    }
    if allowed.is_empty() {
        return Err(D::Error::custom(
            "allow_reasons must name `broken_compatibility`, `lasting_consequences` or both",
        ));
    }
    Ok(allowed)
}

/// Keep denying unknown fields so older readers refuse new authority in settings and records.
/// A person lets somebody else approve merges or ask for corrections.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub delegate: String,
    pub granted_by: String,
    /// A checkout, or its Git directory.
    pub repository: String,
    pub target: String,
    #[serde(default = "approving", skip_serializing_if = "only_approving")]
    pub may: BTreeSet<Permission>,
    /// Omission allows no additional reasons and preserves published grant identifiers.
    #[serde(
        default,
        skip_serializing_if = "BTreeSet::is_empty",
        deserialize_with = "named"
    )]
    pub allow_reasons: BTreeSet<AllowedReason>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authorization {
    pub run: String,
    pub repository: String,
    pub target: String,
    pub base: String,
    pub tree: String,
    pub delegate: String,
    pub granted_by: String,
}

impl Authorization {
    fn check(&self) -> Result<(), String> {
        check_scope(
            &self.delegate,
            &self.granted_by,
            &self.repository,
            &self.target,
        )?;
        let hex = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        if self.run.len() != 8
            || !hex(&self.run)
            || !matches!(self.base.len(), 40 | 64)
            || self.tree.len() != self.base.len()
            || !hex(&self.base)
            || !hex(&self.tree)
        {
            return Err(
                "expected full lowercase hexadecimal run, base and tree identifiers".into(),
            );
        }
        if [&self.repository, &self.target, &self.granted_by]
            .iter()
            .any(|s| s.contains(['*', '?', '[']))
        {
            return Err("wildcards are not allowed".into());
        }
        Ok(())
    }

    pub fn covers(&self, git: &str, target: &str) -> bool {
        covers(&self.repository, &self.target, git, target)
    }
}

impl Settings {
    pub fn authorization(&self, run: &str) -> Result<&Authorization, String> {
        let mut entries = self.authorizations.iter().filter(|a| a.run == run);
        let entry = entries
            .next()
            .ok_or_else(|| format!("no authorization for {run} (missing or withdrawn)"))?;
        if entries.next().is_some() {
            return Err(format!("several authorizations for {run}"));
        }
        Ok(entry)
    }

    /// What the user has set for the state in this directory. Without the file, nothing.
    pub fn read(state: &Path) -> Result<Self, String> {
        let file = state.join(SETTINGS);
        let content = match fs::read_to_string(&file) {
            Ok(content) => content,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let settings = serde_saphyr::from_str::<Option<Self>>(&content);
        let settings = settings.map_err(|e| format!("{}: {e}", file.display()))?;
        let settings = settings.unwrap_or_default();
        for grant in &settings.delegates {
            let checked = grant.check();
            checked.map_err(|e| format!("{}: delegates: {e}", file.display()))?;
        }
        for entry in &settings.authorizations {
            entry
                .check()
                .map_err(|e| format!("{}: authorizations: {e}", file.display()))?;
        }
        if let Some(accounts) = &settings.claude_accounts {
            check_accounts(accounts, cfg!(target_os = "macos"))
                .map_err(|e| format!("{}: claude_accounts: {e}", file.display()))?;
        }
        Ok(settings)
    }

    /// The grants for merges into this branch of the repository with this Git directory. Nobody has two.
    pub fn grants(&self, git: &str, target: &str) -> Result<Vec<Grant>, String> {
        let mut grants: Vec<Grant> = Vec::new();
        for grant in self.delegates.iter().filter(|g| g.covers(git, target)) {
            let same = |other: &Grant| other.delegate.eq_ignore_ascii_case(&grant.delegate);
            if grants.iter().any(same) {
                let name = &grant.delegate;
                return Err(format!(
                    "{SETTINGS}: delegates: `{name}` has several grants for `{target}`"
                ));
            }
            grants.push(grant.clone());
        }
        Ok(grants)
    }
}

impl Grant {
    fn check(&self) -> Result<(), String> {
        if self.may.is_empty() {
            return Err("`may` must name `approve`, `fix` or both".into());
        }
        check_scope(
            &self.delegate,
            &self.granted_by,
            &self.repository,
            &self.target,
        )
    }
    fn covers(&self, git: &str, target: &str) -> bool {
        covers(&self.repository, &self.target, git, target)
    }
}

fn check_scope(
    delegate: &str,
    granted_by: &str,
    repository: &str,
    target: &str,
) -> Result<(), String> {
    // It is part of a command that people copy.
    let simple = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if !delegate.starts_with(char::is_alphanumeric) || !delegate.chars().all(simple) {
        let name = delegate;
        return Err(format!(
            "`{name:?}` must consist of letters, digits, `-`, `_` and `.`"
        ));
    }
    let person = granted_by.trim();
    if person.is_empty() || person.contains(char::is_control) {
        return Err("`granted_by` must name a person".into());
    }
    if person.eq_ignore_ascii_case(delegate) {
        return Err(format!("`{person}` cannot grant to themselves"));
    }
    if !repository.starts_with('/') {
        return Err(format!("`{}` must begin with `/`", repository));
    }
    if target.is_empty() {
        return Err("`target` must name a branch".into());
    }
    Ok(())
}

fn covers(repository: &str, branch: &str, git: &str, target: &str) -> bool {
    let repository = Path::new(repository);
    let git = real(Path::new(git));
    branch == target && (real(repository) == git || real(&repository.join(".git")) == git)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Settings, String> {
        let state = tempfile::tempdir().unwrap();
        fs::write(state.path().join(SETTINGS), text).unwrap();
        Settings::read(state.path())
    }

    /// What this pool means where pools are supported, on whatever system this runs. The settings as a whole have to agree
    /// on Linux, and to refuse it on macOS.
    fn pool(text: &str) -> Result<ClaudeAccounts, String> {
        let text = format!("claude_accounts:{text}\n");
        let settings = serde_saphyr::from_str::<Settings>(&text).map_err(|e| e.to_string());
        let parsed = settings.map(|settings| settings.claude_accounts.unwrap());
        let supported = parsed.clone().and_then(|accounts| {
            check_accounts(&accounts, false)?;
            Ok(accounts)
        });
        let read = read(&text).map(|settings| settings.claude_accounts.unwrap());
        if cfg!(target_os = "macos") {
            let refused = read.unwrap_err();
            let expected = match &parsed {
                Ok(_) => "claude_accounts is not supported on macOS",
                Err(_) => "unknown field",
            };
            assert!(refused.contains(expected), "{text}: {refused}");
        } else {
            assert_eq!(read.as_ref().ok(), supported.as_ref().ok(), "{text}");
        }
        supported
    }

    #[test]
    fn claude_accounts_are_only_names_in_order_with_an_optional_pin() {
        assert_eq!(read("capacity: {}\n").unwrap().claude_accounts, None);
        let both = pool(" { order: [main, spare] }").unwrap();
        assert_eq!(both.candidates(), ["main", "spare"]);
        let pinned = pool(" { order: [main, spare], pin: spare }").unwrap();
        assert_eq!(pinned.candidates(), ["spare"]);
        for (text, says) in [
            ("{ order: [] }", "at least one"),
            ("{ order: [a, a] }", "twice"),
            ("{ order: [a, A] }", "twice"),
            ("{ order: [a/b] }", "must consist"),
            ("{ order: ['..'] }", "must consist"),
            ("{ order: ['.a'] }", "must consist"),
            ("{ order: [a], pin: b }", "not in `order`"),
            ("{ order: [a], directory: /tmp }", "unknown field"),
            ("{ aliases: [a] }", "unknown field"),
        ] {
            let error = pool(&format!(" {text}")).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        // The example of the README.
        let example = include_str!("../README.md")
            .split_once("```yaml\nclaude_accounts:")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        let example = pool(example).unwrap();
        assert_eq!(
            (example.order.len(), example.candidates()),
            (2, vec!["main"])
        );
        let accounts = ClaudeAccounts {
            order: vec!["a".into()],
            pin: None,
        };
        assert!(check_accounts(&accounts, false).is_ok());
        let refused = check_accounts(&accounts, true).unwrap_err();
        assert!(refused.contains("not supported on macOS"), "{refused}");
    }
}
