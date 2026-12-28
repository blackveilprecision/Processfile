//! The process definition of a project (§3): reading it, checking it, and freezing it as a snapshot.
//!
//! Resolution happens once, before a run starts or its base changes. The engine receives the resulting `Process`.

use crate::artifact;
use crate::form;
use crate::model::{self, Digest, Process, Severity, Trigger};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

pub const FILE: &str = "Processfile.yaml";
const VERSION: u32 = 1;
/// The largest file that a process definition may name.
pub const MAX_BYTES: usize = 1024 * 1024;
const MAX_SECONDS: u32 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    /// The branch that candidates are merged into. Whether it is a valid name is up to Git (see `git::define`).
    pub target: String,
    #[serde(default)]
    pub research: bool,
    pub runtimes: BTreeMap<String, Runtime>,
    pub roles: Roles,
    #[serde(default)]
    pub checks: BTreeMap<String, Check>,
    /// Without a required check, nothing but opinions stands between a candidate and the target. This has to be wanted,
    /// and a person then approves every merge.
    #[serde(default)]
    pub allow_no_required_checks: bool,
    #[serde(default)]
    pub tests: Tests,
    #[serde(default)]
    pub review: Review,
    #[serde(default)]
    pub approval: Approval,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    #[serde(rename = "type")]
    pub kind: RuntimeKind,
    /// As its CLI names it. Without one, the CLI chooses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What the mock runtime does. Other runtimes have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeKind {
    Codex,
    ClaudeCode,
    /// Follows a script. For tests and demonstrations.
    Mock,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roles {
    pub planner: Role,
    pub plan_checker: Role,
    pub implementer: Role,
    pub reviewer: Role,
    pub challenger: Role,
    pub arbiter: Role,
}

impl Roles {
    pub fn all(&self) -> [(&'static str, &Role); 6] {
        [
            ("planner", &self.planner),
            ("plan_checker", &self.plan_checker),
            ("implementer", &self.implementer),
            ("reviewer", &self.reviewer),
            ("challenger", &self.challenger),
            ("arbiter", &self.arbiter),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub runtime: String,
    pub prompt: String,
    #[serde(default)]
    pub timeout: Timeout,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    pub cpus: Option<std::num::NonZeroU32>,
    pub memory: Option<Size>,
    pub disk: Option<Size>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size(pub u64);

impl Serialize for Size {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{}MiB", self.0 >> 20))
    }
}

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let size = text
            .strip_suffix("MiB")
            .map(|n| (n, 1 << 20))
            .or_else(|| text.strip_suffix("GiB").map(|n| (n, 1 << 30)))
            .filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|(n, unit)| n.parse::<u64>().ok()?.checked_mul(unit));
        size.filter(|n| *n > 0)
            .map(Size)
            .ok_or_else(|| serde::de::Error::custom("expected a positive size in MiB or GiB"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    pub command: Option<String>,
    #[serde(flatten)]
    pub resources: Resources,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<Requires>,
    pub command: String,
    pub run_on: BTreeSet<RunOn>,
    pub required: bool,
    #[serde(default)]
    pub timeout: Timeout,
    #[serde(default)]
    pub trusted_files: BTreeSet<String>,
    #[serde(default)]
    pub shared_files: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOn {
    PostImplementation,
    PreMerge,
}

/// Which files are tests, by path or by content.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tests {
    pub paths: Vec<String>,
    pub content: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Review {
    pub blocking_severity: Blocking,
}

impl Default for Review {
    fn default() -> Self {
        Review {
            blocking_severity: Blocking::High,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocking {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Approval {
    pub automatic_paths: Vec<String>,
    pub human_paths: Vec<String>,
}

/// All limits may be 0, which allows nothing of the kind. The upper bounds only catch mistakes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub plan_corrections: u32,
    pub reconciliations: u32,
    pub validation_repairs: u32,
    pub review_rejections: u32,
    pub replans: u32,
    pub refreshes: u32,
    pub stage_attempts: u32,
    pub retries: u32,
    /// Feedback items kept from one result.
    pub feedback: u32,
}

impl Default for Limits {
    fn default() -> Self {
        let limits = model::Limits::default();
        Limits {
            plan_corrections: limits.plan_corrections,
            reconciliations: limits.reconciliations,
            validation_repairs: limits.validation_repairs,
            review_rejections: limits.review_rejections,
            replans: limits.replans,
            refreshes: limits.refreshes,
            stage_attempts: limits.stage_attempts,
            retries: limits.retries,
            feedback: 3,
        }
    }
}

impl Limits {
    /// Every limit with its upper bound.
    fn all(&self) -> [(&'static str, u32, u32); 9] {
        [
            ("plan_corrections", self.plan_corrections, 100),
            ("reconciliations", self.reconciliations, 100),
            ("validation_repairs", self.validation_repairs, 100),
            ("review_rejections", self.review_rejections, 100),
            ("replans", self.replans, 100),
            ("refreshes", self.refreshes, 100),
            ("stage_attempts", self.stage_attempts, 1000),
            ("retries", self.retries, 100),
            ("feedback", self.feedback, 100),
        ]
    }
}

/// Written as a whole number with a unit: `90s`, `30m` or `2h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeout {
    pub seconds: u32,
}

impl Default for Timeout {
    fn default() -> Self {
        Timeout { seconds: 30 * 60 }
    }
}

impl Timeout {
    fn parse(text: &str) -> Option<Self> {
        let unit = text.chars().last()?;
        let factor = match unit {
            's' => 1,
            'm' => 60,
            'h' => 60 * 60,
            _ => return None,
        };
        let number = &text[..text.len() - 1];
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let seconds = number.parse::<u32>().ok()?.checked_mul(factor)?;
        (1..=MAX_SECONDS)
            .contains(&seconds)
            .then_some(Timeout { seconds })
    }
}

impl Serialize for Timeout {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{}s", self.seconds))
    }
}

impl<'de> Deserialize<'de> for Timeout {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Timeout::parse(&text).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "`{text}` is not a timeout from 1s to 24h, such as 90s, 30m or 2h"
            ))
        })
    }
}

/// Something that keeps a process definition from being used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The setting, such as `checks.lint.command`, or the file.
    pub at: String,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

impl std::error::Error for Problem {}

/// The files of one revision. A run only ever uses a trusted one, the base commit.
pub trait Source {
    /// Returns `None` if there is no such file.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String>;
}

/// The files as they are on disk now, for checking a definition before it is committed.
pub struct WorkingCopy(pub PathBuf);

impl Source for WorkingCopy {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let error = |e: std::io::Error| e.to_string();
        let root = self.0.canonicalize().map_err(error)?;
        let real = match root.join(path).canonicalize() {
            Ok(real) => real,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error(e)),
        };
        // Git would read the link itself, or find nothing. A name in another case is no match either.
        if real != root.join(path) {
            return Err("is reached through a symbolic link or written in another case".into());
        }
        std::fs::read(real).map(Some).map_err(error)
    }
}

/// A process definition with the content of every file it depends on. It never changes: a different definition is another
/// snapshot, and a run keeps the one it was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// `Processfile.yaml`, the prompts and the trusted files.
    files: BTreeMap<String, String>,
}

impl Snapshot {
    /// Reads and checks everything, and reports all problems at once.
    pub fn resolve(source: &dyn Source) -> Result<Self, Vec<Problem>> {
        let mut reader = Reader {
            source,
            files: BTreeMap::new(),
            problems: Vec::new(),
        };
        reader.keep(FILE, FILE);
        let Some(text) = reader.files.get(FILE) else {
            return Err(reader.problems);
        };
        let config = parse(text).map_err(|problem| vec![problem])?;
        reader.problems = config.problems();
        for (name, role) in config.roles.all() {
            reader.keep(&format!("roles.{name}.prompt"), &role.prompt);
        }
        for (name, runtime) in &config.runtimes {
            if let Some(script) = &runtime.script {
                reader.keep(&format!("runtimes.{name}.script"), script);
            }
        }
        for (name, check) in &config.checks {
            for path in &check.trusted_files {
                reader.keep(&format!("checks.{name}.trusted_files"), path);
            }
            for path in &check.shared_files {
                reader.read(&format!("checks.{name}.shared_files"), path);
            }
        }
        if reader.problems.is_empty() {
            Ok(Snapshot {
                files: reader.files,
            })
        } else {
            Err(reader.problems)
        }
    }

    pub fn id(&self) -> Digest {
        Digest::of(self)
    }

    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    pub fn config(&self) -> Result<Config, Problem> {
        parse(self.file(FILE))
    }

    /// The content of a file that the snapshot keeps.
    pub fn file(&self, path: &str) -> &str {
        self.files.get(path).map_or("", String::as_str)
    }

    /// What the engine needs to know: digests of everything that evidence can depend on.
    pub fn process(&self, base: &str, environment: Digest) -> Result<Process, Problem> {
        let config = self.config()?;
        // Timeouts are left out: a stage that ended in time is not affected by them.
        let role = |name: &str, role: &Role| {
            let runtime = config.runtimes.get(&role.runtime);
            let script = runtime.and_then(|r| r.script.as_deref());
            let script = script.map(|path| self.file(path));
            let prompt = self.file(&role.prompt);
            let stages = form::stages(name).iter();
            let forms: Vec<_> = stages.map(|stage| form::schema(*stage)).collect();
            Digest::of(&(name, prompt, runtime, script, forms, artifact::VERSION))
        };
        let checks = config.checks.iter().map(|(name, check)| {
            let trusted: Vec<_> = check
                .trusted_files
                .iter()
                .map(|path| (path, self.file(path)))
                .collect();
            let run_on = check.run_on.iter().map(|run_on| match run_on {
                RunOn::PostImplementation => Trigger::PostImplementation,
                RunOn::PreMerge => Trigger::PreMerge,
            });
            let check = model::Check {
                definition: Digest::of(&(&check.command, trusted, &check.shared_files)),
                run_on: run_on.collect(),
                required: check.required,
            };
            (name.clone(), check)
        });
        let limits = &config.limits;
        Ok(Process {
            snapshot: self.id(),
            base: base.into(),
            plan_checker: role("plan_checker", &config.roles.plan_checker),
            reviewer: role("reviewer", &config.roles.reviewer),
            challenger: role("challenger", &config.roles.challenger),
            arbiter: role("arbiter", &config.roles.arbiter),
            checks: checks.collect(),
            environment,
            blocking_severity: match config.review.blocking_severity {
                Blocking::Low => Severity::Low,
                Blocking::Medium => Severity::Medium,
                Blocking::High => Severity::High,
                Blocking::Critical => Severity::Critical,
            },
            approval_policy: Digest::of(&config.approval),
            real_runtime: config.roles.all().iter().any(|(_, role)| {
                let runtime = config.runtimes.get(&role.runtime);
                runtime.is_none_or(|runtime| runtime.kind != RuntimeKind::Mock)
            }),
            limits: model::Limits {
                plan_corrections: limits.plan_corrections,
                reconciliations: limits.reconciliations,
                validation_repairs: limits.validation_repairs,
                review_rejections: limits.review_rejections,
                replans: limits.replans,
                refreshes: limits.refreshes,
                stage_attempts: limits.stage_attempts,
                retries: limits.retries,
            },
        })
    }
}

/// Reads the files that a definition names, and collects what is wrong with them.
struct Reader<'a> {
    source: &'a dyn Source,
    files: BTreeMap<String, String>,
    problems: Vec<Problem>,
}

impl Reader<'_> {
    fn problem(&mut self, at: &str, message: String) {
        self.problems.push(Problem {
            at: at.into(),
            message,
        });
    }

    fn read(&mut self, at: &str, path: &str) -> Option<Vec<u8>> {
        if let Err(reason) = check_path(path) {
            self.problem(at, format!("`{path}` {reason}"));
            return None;
        }
        match self.source.read(path) {
            Ok(Some(content)) => return Some(content),
            Ok(None) => self.problem(at, format!("`{path}` does not exist")),
            Err(reason) => self.problem(at, format!("`{path}` {reason}")),
        }
        None
    }

    /// Reads a file whose content becomes part of the snapshot.
    fn keep(&mut self, at: &str, path: &str) {
        if self.files.contains_key(path) {
            return;
        }
        let Some(content) = self.read(at, path) else {
            return;
        };
        if content.len() > MAX_BYTES {
            return self.problem(at, format!("`{path}` is larger than 1 MiB"));
        }
        match String::from_utf8(content) {
            Ok(text) if text.trim().is_empty() => self.problem(at, format!("`{path}` is empty")),
            Ok(text) => {
                self.files.insert(path.into(), text);
            }
            Err(_) => self.problem(at, format!("`{path}` is not UTF-8 text")),
        }
    }
}

fn parse(text: &str) -> Result<Config, Problem> {
    #[derive(Deserialize)]
    struct Head {
        version: Option<u32>,
    }
    let problem = |message: String| Problem {
        at: FILE.into(),
        message,
    };
    // A later version may have other settings, so the version is looked at first.
    if let Ok(Head { version: Some(v) }) = serde_saphyr::from_str(text)
        && v != VERSION
    {
        return Err(problem(format!(
            "version {v} is not supported, only version {VERSION} is"
        )));
    }
    // Unknown settings and duplicate keys are errors.
    serde_saphyr::from_str(text).map_err(|e| {
        let advice = ", set DuplicateKeyPolicy in Options if acceptable";
        problem(e.to_string().replace(advice, "").replace("<input>", FILE))
    })
}

// It becomes an argument of a command, and must not be taken for an option.
pub fn is_model_name(model: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-_.:/[]@".contains(&b);
    (1..=100).contains(&model.len()) && model.bytes().all(allowed) && !model.starts_with('-')
}

impl Config {
    /// What is wrong apart from the files that the definition names.
    fn problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        let mut problem = |at: String, message: String| problems.push(Problem { at, message });
        if !self.allow_no_required_checks && !self.checks.values().any(|c| c.required) {
            let message = "no check is required, so nothing would have to validate a candidate. Set \
                           `allow_no_required_checks: true` if that is intended; a person then approves every merge";
            problem("checks".into(), message.into());
        }
        for (name, runtime) in &self.runtimes {
            if (runtime.kind == RuntimeKind::Mock) != runtime.script.is_some() {
                let message = "is needed for the type `mock`, and only there";
                problem(format!("runtimes.{name}.script"), message.into());
            }
            if runtime
                .model
                .as_ref()
                .is_some_and(|model| !is_model_name(model))
            {
                problem(
                    format!("runtimes.{name}.model"),
                    "is not the name of a model".into(),
                );
            } else if runtime.kind == RuntimeKind::Mock && runtime.model.is_some() {
                problem(
                    format!("runtimes.{name}.model"),
                    "the type `mock` has none".into(),
                );
            }
        }
        for (section, names) in [
            ("runtimes", self.runtimes.keys().collect::<Vec<_>>()),
            ("checks", self.checks.keys().collect()),
        ] {
            for name in names {
                if !is_name(name) {
                    let message = "a name consists of 1 to 64 letters, digits, `-` and `_`";
                    problem(format!("{section}.{name}"), message.into());
                }
            }
        }
        for (name, role) in self.roles.all() {
            if !self.runtimes.contains_key(&role.runtime) {
                problem(
                    format!("roles.{name}.runtime"),
                    format!("there is no runtime `{}`", role.runtime),
                );
            }
        }
        for (name, check) in &self.checks {
            if check
                .requires
                .as_ref()
                .and_then(|r| r.command.as_ref())
                .is_some_and(|s| s.trim().is_empty())
            {
                problem(format!("checks.{name}.requires.command"), "is empty".into());
            }
            if check.command.trim().is_empty() {
                problem(format!("checks.{name}.command"), "is empty".into());
            }
            if check.run_on.is_empty() {
                let message = "is empty, so the check would never run";
                problem(format!("checks.{name}.run_on"), message.into());
            }
            for path in check.trusted_files.intersection(&check.shared_files) {
                problem(
                    format!("checks.{name}"),
                    format!("`{path}` cannot be both trusted and shared"),
                );
            }
        }
        for (at, patterns) in [
            ("tests.paths", &self.tests.paths),
            ("approval.automatic_paths", &self.approval.automatic_paths),
            ("approval.human_paths", &self.approval.human_paths),
        ] {
            for pattern in patterns {
                if let Err(e) = glob(pattern) {
                    problem(at.into(), e.to_string());
                } else if pattern.is_empty() {
                    problem(at.into(), "a pattern is empty".into());
                }
            }
        }
        for pattern in &self.tests.content {
            if let Err(e) = regex::bytes::Regex::new(pattern) {
                problem("tests.content".into(), e.to_string());
            }
        }
        for (name, value, max) in self.limits.all() {
            if value > max {
                problem(
                    format!("limits.{name}"),
                    format!("{value} is not between 0 and {max}"),
                );
            }
        }
        problems
    }
}

fn is_name(name: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    (1..=64).contains(&name.len()) && name.bytes().all(allowed)
}

/// As in Git, `*` stays within a directory and `**` does not.
pub fn glob(pattern: &str) -> Result<globset::GlobMatcher, globset::Error> {
    let glob = globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()?;
    Ok(glob.compile_matcher())
}

/// Paths are written as Git writes them, relative to the root of the repository.
fn check_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.contains(|c: char| c.is_control() || c == '\\') {
        return Err("is not a path");
    }
    if Path::new(path).is_absolute() {
        return Err("is not relative to the repository");
    }
    let mut parts = path.split('/');
    if parts.any(|part| part.is_empty() || part == "." || part == "..") {
        return Err("must not contain `.`, `..` or empty parts");
    }
    if path
        .split('/')
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case(".git"))
    {
        return Err("belongs to Git");
    }
    Ok(())
}
