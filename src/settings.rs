//! The settings of the machine (§3). They belong to the user: no repository has them, and no stage can write them.

use crate::boundary::real;
use serde::de::{Error, value::StrDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// The file, next to the engine's state. That is hidden from agents and checks, wherever it is.
pub const SETTINGS: &str = "settings.yaml";

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub capacity: crate::config::Resources,
    /// More places that agents and checks can write (§6).
    pub writable: Vec<String>,
    /// Who may act in the user's place (§10).
    pub delegates: Vec<Grant>,
    pub authorizations: Vec<Authorization>,
    /// Focused rechecks of #53 (docs/review-value.md) for runs created from now on. Off by default. It grants nothing.
    pub focused_rechecks: bool,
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
