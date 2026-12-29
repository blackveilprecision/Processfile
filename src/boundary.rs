//! The rules of the operating system within which every agent and check runs (§6): `sandbox-exec` on macOS, `bwrap` on
//! Linux. They prevent accidents, not attacks.
//!
//! Nearly everything can be read, and the network is open. Written can only be the workspace of the stage, temporary
//! directories, the directories in which common tools keep caches and packages, what the user has added on this machine
//! and, for an agent, the files of its own CLI. `docs/isolation-research.md` says how this was found and what it leaves
//! open.

use crate::config::RuntimeKind;
use crate::settings::{ACCOUNTS, SETTINGS, Settings};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// Caches and packages of common tools, below the home directory. The toolchains of Rust are not among them: `rustup` would
/// change or remove those that the user builds with, and building only reads them.
const TOOLS: [&str; 32] = [
    ".cache",
    "Library/Caches",
    "Library/Developer",
    "Library/pnpm",
    ".cargo",
    ".npm",
    ".bun",
    ".deno",
    ".yarn",
    ".pnpm-store",
    ".local/share/pnpm",
    ".local/share/uv",
    ".local/share/virtualenv",
    "go/pkg",
    ".gradle",
    ".m2",
    ".nuget",
    ".dotnet",
    ".conan2",
    ".ccache",
    ".swiftpm",
    ".gem",
    ".bundle",
    ".cocoapods",
    ".pub-cache",
    ".mix",
    ".hex",
    ".cabal",
    ".stack",
    ".ivy2",
    ".sbt",
    ".matplotlib",
];

/// Settings in these directories, which would change every later build of the user. The programs there are protected as well,
/// if they are on the `PATH`.
const TOOL_SETTINGS: [&str; 9] = [
    ".cargo/config.toml",
    ".cargo/config",
    ".cargo/credentials.toml",
    ".gradle/init.gradle",
    ".gradle/init.d",
    ".gradle/gradle.properties",
    ".m2/settings.xml",
    ".bundle/config",
    ".gem/credentials",
];

/// Where keys are. Of `.ssh`, what is not secret stays readable. The logins of Claude accounts are only seen by a turn
/// that uses one of them, by the settings or as its usual login.
const HIDDEN: [&str; 7] = [
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".config/gcloud",
    ".netrc",
    ACCOUNTS,
];

/// Personal aliases and functions, which the shell of an agent would load. One that asks a question stops it.
const SHELL: [&str; 10] = [
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_aliases",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".aliases",
];

/// The files of a CLI: its agents may write there, except for settings, and nobody else gets to see the login.
struct Cli {
    kind: RuntimeKind,
    /// Moves the directory.
    variable: &'static str,
    directory: &'static str,
    settings: &'static [&'static str],
    login: &'static str,
    /// A login in a variable, which only this CLI gets.
    login_variable: Option<&'static str>,
    /// A file besides the directory. The CLI replaces it, so names that continue it are included.
    file: Option<&'static str>,
}

const CLIS: [Cli; 2] = [
    Cli {
        kind: RuntimeKind::ClaudeCode,
        variable: "CLAUDE_CONFIG_DIR",
        directory: ".claude",
        settings: &[
            "settings.json",
            "settings.local.json",
            "CLAUDE.md",
            "skills",
            "commands",
            "agents",
            "rules",
            "plugins",
            "hooks",
        ],
        login: ".credentials.json",
        login_variable: Some("CLAUDE_CODE_OAUTH_TOKEN"),
        file: Some(".claude.json"),
    },
    Cli {
        kind: RuntimeKind::Codex,
        variable: "CODEX_HOME",
        directory: ".codex",
        settings: &[
            "config.toml",
            "hooks.json",
            "AGENTS.md",
            "AGENTS.override.md",
            "rules",
            "skills",
            "prompts",
            "plugins",
        ],
        login: "auth.json",
        login_variable: None,
        file: None,
    },
];

/// A variable with such a name is not passed on.
const SECRET_NAME: &str = "(?i)(^|_)(KEYS?|PAT|PASSWD|PASSPHRASE|CREDENTIALS?|SECRETS|TOKENS)(_|$)\
                           |(PASSWORD|TOKEN|SECRET|APIKEY|ACCESSKEY)(_|$)|_(PASS|PWD|AUTH)$";

/// Nor is one with a login in an address. A name alone is one only for HTTP, where it can be a token.
const LOGIN_IN_ADDRESS: &str = r"://[^/@\s:]*:[^/@\s]+@|(?i:https?)://[^/@\s]+@";

/// These would have a build put its output somewhere else than into the workspace. There, a check could find what was built
/// from something else, and two runs would share it.
const OUTPUT_DIRECTORIES: [&str; 8] = [
    "CARGO_BUILD_BUILD_DIR",
    "CARGO_BUILD_TARGET_DIR",
    "CARGO_TARGET_DIR",
    "CABAL_BUILDDIR",
    "DUNE_BUILD_DIR",
    "MIX_BUILD_PATH",
    "MIX_BUILD_ROOT",
    "SWIFTPM_BUILD_DIR",
];

/// What a surrounding session of an agent has set. Neither a turn nor a check is a part of that, and some of these would let
/// it write into that session, or behave differently. A setting of the user for a CLI belongs into the process definition,
/// where it is seen.
const SESSION: &str = "^(CLAUDE|CODEX_|AI_AGENT$|AGENT$)";

/// These would have a CLI use another service or account than its login, which could be paid for by use.
const SERVICE: &str = "^(ANTHROPIC_|OPENAI_|AWS_BEARER_)";

pub type Variables = BTreeMap<String, String>;

/// Who runs within a boundary, and where.
pub struct Stage<'a> {
    /// The state directory of the engine. Nothing in it can be seen but the directories named here.
    pub state: &'a Path,
    /// The user's repository and its worktrees, wherever they are.
    pub checkouts: Vec<PathBuf>,
    /// The workspace, which is also where builds put their output.
    pub workspace: &'a Path,
    pub writable: Vec<PathBuf>,
    pub readable: Vec<PathBuf>,
    /// `None` for a check.
    pub agent: Option<RuntimeKind>,
    /// For Claude Code, the login directory of the account that it uses, if the machine has several. Without links.
    pub account: Option<&'a Path>,
}

#[derive(Debug)]
pub struct Boundary {
    /// The program that sets it up, with its arguments. The command to run follows.
    pub prefix: Vec<String>,
    /// Variables that are not passed on.
    pub withheld: BTreeSet<String>,
    /// Variables that are set.
    pub environment: Variables,
}

/// The variables of this program. None of those that matter here has a value that is not UTF-8.
pub fn variables() -> Variables {
    let all = std::env::vars_os();
    all.map(|(name, value)| {
        let [name, value] = [name, value].map(|text| text.to_string_lossy().into_owned());
        (name, value)
    })
    .collect()
}

impl Boundary {
    /// The error says why nothing can run.
    pub fn new(stage: &Stage, variables: &Variables) -> Result<Self, String> {
        let rules = Rules::new(stage, variables)?;
        let (mut withheld, environment) = environment(stage, variables, &rules.home)?;
        // Whichever is applied first, a variable that is set is passed on.
        withheld.retain(|name| !environment.contains_key(name));
        Ok(Boundary {
            prefix: match cfg!(target_os = "macos") {
                true => rules.macos()?,
                false => rules.linux()?,
            },
            withheld,
            environment,
        })
    }

    /// This program within it, for a short question that needs no supervisor.
    pub fn command(&self, program: &str) -> Result<Command, String> {
        let [first, rules @ ..] = &self.prefix[..] else {
            return Err("there is no boundary".into());
        };
        let mut command = Command::new(first);
        command.args(rules).arg(program).envs(&self.environment);
        for name in &self.withheld {
            command.env_remove(name);
        }
        Ok(command)
    }

    /// Whether anything can run within it.
    pub fn try_out(&self) -> Result<(), String> {
        match self.command("true")?.stdin(Stdio::null()).output() {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => Err(unavailable(&String::from_utf8_lossy(&output.stderr))),
            Err(e) => Err(unavailable(&e.to_string())),
        }
    }
}

/// Says what can be done if the boundary cannot be set up, for this reason.
pub fn unavailable(reason: &str) -> String {
    let (program, remedy) = match cfg!(target_os = "macos") {
        true => (
            "sandbox-exec",
            "It is a part of macOS, and does not work within another sandbox",
        ),
        false => (
            "bwrap",
            "Install the package `bubblewrap`. If it is there, the system has to allow it unprivileged user namespaces, \
             which some distributions restrict (on Ubuntu with AppArmor)",
        ),
    };
    let reason = match reason.trim() {
        "" => "it said nothing",
        reason => reason,
    };
    format!(
        "agents and checks only run within a boundary, and `{program}` cannot set it up: {reason}. {remedy}"
    )
}

/// Complete paths without symbolic links, because the rules are about what a path leads to.
struct Rules {
    home: PathBuf,
    temporary: Vec<PathBuf>,
    /// Directories that can be written, with everything in them that is not named below.
    tools: Vec<PathBuf>,
    /// Files that can be written, together with those whose names continue theirs.
    files: Vec<PathBuf>,
    /// Can be read only.
    fixed: BTreeSet<PathBuf>,
    /// Directories between one that can be written and something protected in it. Moving them away would move that as well.
    between: BTreeSet<PathBuf>,
    /// Cannot even be read.
    hidden: BTreeSet<PathBuf>,
    ssh: PathBuf,
    state: PathBuf,
    /// Within the state directory.
    readable: Vec<PathBuf>,
    writable: Vec<PathBuf>,
    /// The one login directory that this turn sees in the hidden place of all accounts.
    account: Option<PathBuf>,
}

impl Rules {
    fn new(stage: &Stage, variables: &Variables) -> Result<Self, String> {
        let variable = |name: &str| variables.get(name).filter(|value| !value.is_empty());
        let home =
            variable("HOME").ok_or("`HOME` is not set, so nothing there can be protected")?;
        let home = real(Path::new(home));
        let below =
            |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|name| home.join(name)).collect() };
        let state = real(stage.state);
        let checkouts: Vec<_> = stage.checkouts.iter().map(|path| real(path)).collect();
        for place in checkouts.iter().chain([&state]) {
            if home.starts_with(place) {
                let place = place.display();
                return Err(format!(
                    "{place} contains the home directory, which cannot be protected as a whole. Use another place"
                ));
            }
        }

        let mut temporary: Vec<_> = match cfg!(target_os = "macos") {
            true => ["/private/tmp", "/private/var/tmp", "/private/var/folders"].as_slice(),
            false => &["/tmp", "/var/tmp"],
        }
        .iter()
        .map(|path| real(Path::new(path)))
        .collect();
        let own = variable("TMPDIR").map(|path| real(Path::new(path)));
        temporary.extend(own.filter(|own| own.is_dir() && !home.starts_with(own)));

        let mut tools = below(&TOOLS);
        let mut fixed = below(&TOOL_SETTINGS);
        let (mut hidden, mut files) = (below(&HIDDEN), Vec::new());
        if stage.agent.is_some() {
            hidden.extend(below(&SHELL));
        }
        let settings = Settings::read(&state)?;
        let accounts = real(&home.join(ACCOUNTS));
        let claude = stage.agent == Some(RuntimeKind::ClaudeCode);
        // Without the setting, the usual login may be in the place of all accounts as well, also after a rollback.
        let usual = variable(CLIS[0].variable)
            .filter(|_| claude && stage.account.is_none() && settings.claude_accounts.is_none());
        let usual = match usual {
            None => None,
            Some(named) => {
                let others = HIDDEN.iter().filter(|name| **name != ACCOUNTS);
                let mut others: Vec<_> = others.map(|name| real(&home.join(name))).collect();
                others.extend([state.clone(), real(&home.join(".ssh"))]);
                others.extend(checkouts.iter().cloned());
                among_accounts(Path::new(named), &accounts, &others)
                    .map_err(|why| format!("`{}` {why}", CLIS[0].variable))?
            }
        };
        let account = stage.account.filter(|_| claude).or(usual.as_deref());
        // The directories of its own CLI.
        let mut own = Vec::new();
        for cli in CLIS {
            let usual = home.join(cli.directory);
            let moved = variable(cli.variable).map(PathBuf::from);
            let directory = moved.unwrap_or_else(|| usual.clone());
            let logins = [&usual, &directory].map(|place| place.join(cli.login));
            if stage.agent == Some(cli.kind) {
                own.push(real(&directory));
                // Then nothing of the usual login is its own.
                let directory = match account {
                    Some(account) => {
                        hidden.extend(logins);
                        account.to_path_buf()
                    }
                    None => directory,
                };
                own.push(real(&directory));
                fixed.extend(cli.settings.iter().map(|name| directory.join(name)));
                tools.push(directory);
                files.extend(cli.file.map(|name| real(&home.join(name))));
            } else {
                // An earlier login may still be in the usual place.
                hidden.extend(logins);
            }
        }
        let places: Vec<_> = checkouts.iter().chain([&home, &state]).collect();
        hidden.extend(led_away(&home.join(ACCOUNTS), &places, &own)?);
        // The login of its account, even if the engine's environment names it, or a link leads to it.
        if let Some(account) = account {
            let login = real(&account.join(CLIS[0].login));
            hidden.retain(|path| real(path) != login);
        }
        // No program that the user calls is replaced.
        let path = variable("PATH").map_or("", String::as_str);
        for path in std::env::split_paths(path).filter(|path| path.is_absolute()) {
            // Some tools keep programs and packages in one directory, which has to stay writable as a whole.
            if tools.iter().any(|tool| real(tool) == real(&path)) {
                let entries = fs::read_dir(&path).into_iter().flatten().flatten();
                fixed.extend(entries.map(|e| e.path()).filter(|path| path.is_file()));
            }
            fixed.push(path);
        }
        // A link and what it leads to are both protected.
        let mut fixed: BTreeSet<_> = fixed
            .iter()
            .flat_map(|path| [beside(path), real(path)])
            .collect();
        let ssh = real(&home.join(".ssh"));
        let hidden: BTreeSet<_> = hidden.iter().map(|path| real(path)).collect();
        let mut protected: BTreeSet<_> = checkouts.iter().chain([&ssh, &state]).cloned().collect();
        protected.extend(hidden.iter().cloned());

        let mut tools: Vec<_> = tools.iter().map(|path| real(path)).collect();
        for place in additions(&settings, &state, &home)? {
            let within = |other: &&PathBuf| place.starts_with(other);
            let reason = if home.starts_with(&place) {
                "contains the home directory".into()
            } else if let Some(other) = protected.iter().chain(&fixed).find(within) {
                format!("is protected with {}", other.display())
            } else if !place.exists() {
                "does not exist".into()
            } else {
                tools.push(place);
                continue;
            };
            let file = state.join(SETTINGS);
            let (file, place) = (file.display(), place.display());
            return Err(format!("{file}: {place} {reason}"));
        }
        // The login of its account is the one exception, and only from the place of all accounts.
        let account = account.map(real);
        if let Some(account) = &account {
            let within = |place: &&PathBuf| account.starts_with(place) && **place != accounts;
            if let Some(other) = protected.iter().find(within) {
                let (account, other) = (account.display(), other.display());
                return Err(format!("{account} is protected with {other}"));
            }
        }
        // Nothing in a protected place becomes writable again, such as `~/go/pkg` if `~/go` is a checkout.
        tools.retain(|tool| {
            Some(tool) == account.as_ref() || !protected.iter().any(|place| tool.starts_with(place))
        });
        tools.sort();
        tools.dedup();
        let roots = || tools.iter().chain(&temporary);
        // Everywhere else, nothing can be written anyway.
        fixed.retain(|path| roots().any(|root| path.starts_with(root) && path != root));
        fixed.extend(protected);

        let [readable, writable] = [&stage.readable, &stage.writable]
            .map(|paths| paths.iter().map(|path| real(path)).collect::<Vec<_>>());
        let mut between = BTreeSet::new();
        for path in &fixed {
            let above = path.ancestors().skip(1);
            between.extend(above.filter(|above| {
                roots().any(|root| above.starts_with(root) && above != root)
                    && !fixed.iter().any(|fixed| above.starts_with(fixed))
            }));
        }
        let between = between.into_iter().map(PathBuf::from).collect();
        Ok(Rules {
            home,
            temporary,
            tools,
            files,
            fixed,
            between,
            hidden,
            ssh,
            state,
            readable,
            writable,
            account,
        })
    }

    /// The last rule that fits decides.
    fn macos(&self) -> Result<Vec<String>, String> {
        fn each<'a>(
            kind: &str,
            paths: impl IntoIterator<Item = &'a PathBuf>,
        ) -> Result<String, String> {
            let rule = |path: &PathBuf| Ok(format!(" ({kind} {})", quoted(text(path)?)));
            paths.into_iter().map(rule).collect()
        }
        let writable = each("subpath", self.temporary.iter().chain(&self.tools))?;
        let files: String = self
            .files
            .iter()
            .map(|file| {
                let file = text(file)?;
                let continued = quoted(&format!("{file}."));
                Ok(format!(" (literal {}) (prefix {continued})", quoted(file)))
            })
            .collect::<Result<_, String>>()?;
        let fixed = each("subpath", &self.fixed)?;
        let moved = each("literal", self.between.iter().chain(&self.tools))?;
        let secret = each(
            "subpath",
            self.hidden.iter().chain([&self.ssh, &self.state]),
        )?;
        let seen = each("subpath", [&self.ssh, &self.state])?;
        let ssh = text(&self.ssh)?;
        let public = format!(
            "^{}/(known_hosts[^/]*|config|config\\.d(/.*)?|[^/]*\\.pub)$",
            regex::escape(ssh)
        );
        let public = public.replace('"', "\\\"");
        let ssh = quoted(ssh);
        let readable = each("subpath", self.readable.iter().chain(&self.writable))?;
        let own = each("subpath", &self.writable)?;
        // Its place is hidden as a whole, so the one login is shown again, without what is protected in it. Of the place
        // itself only the metadata is, which resolving a path needs.
        let mut login = String::new();
        if let Some(account) = &self.account {
            let within = |path: &&PathBuf| path.starts_with(account) && *path != account;
            let fixed = each("subpath", self.fixed.iter().filter(within))?;
            let hidden = self.hidden.iter().chain([&self.ssh, &self.state]);
            let hidden = each("subpath", hidden.filter(within))?;
            let shown = quoted(text(account)?);
            login = format!(
                "(allow file-read* (subpath {shown}))(allow file-write* (subpath {shown}))\
                 (deny file-write-unlink (literal {shown}))"
            );
            if let Some(above) = account.parent() {
                let above = quoted(text(above)?);
                login += &format!("(allow file-read-metadata (literal {above}))");
            }
            // Without any path, a rule would be about everything.
            for (what, paths) in [("file-write*", fixed), ("file-read*", hidden)] {
                if !paths.is_empty() {
                    login += &format!("(deny {what}{paths})");
                }
            }
        }
        // `ps` has special rights, with which nothing else can start here.
        let rules = format!(
            "(version 1)(allow default)\
             (allow process-exec (with no-sandbox) (literal \"/bin/ps\"))\
             (deny file-write*)(allow file-write* (subpath \"/dev\"){writable}{files})\
             (deny file-write*{fixed})(deny file-write-unlink{moved})\
             (deny file-read*{secret}){login}(allow file-read-metadata{seen})\
             (allow file-read* (literal {ssh}) (regex #\"{public}\"))\
             (allow file-read*{readable})(allow file-write*{own})"
        );
        Ok(vec!["sandbox-exec".into(), "-p".into(), rules])
    }

    /// Everything is seen as it is, but cannot be written, and other views of single places cover that. The processes are
    /// among themselves, and the kernel ends all of them with the first one, or with whoever has started it.
    fn linux(&self) -> Result<Vec<String>, String> {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum View {
            Written,
            Read,
            /// An empty directory.
            Empty,
            /// An empty file.
            Nothing,
            /// Within a hidden place.
            Shown,
            Own,
        }
        let mut views = BTreeMap::new();
        let mut view = |path: &Path, view: View| {
            let known = views.entry(path.to_path_buf()).or_insert(view);
            *known = view.max(*known);
        };
        let writable = self.tools.iter().chain(&self.between).chain(&self.files);
        writable
            .filter(|path| path.exists())
            .for_each(|path| view(path, View::Written));
        // Only what is there can be covered, and no link.
        let fixed = self.fixed.iter();
        fixed
            .filter(|path| path.exists() && !path.is_symlink())
            .for_each(|path| view(path, View::Read));
        for path in self.hidden.iter().chain([&self.state]) {
            if path.exists() {
                let hidden = if path.is_dir() {
                    View::Empty
                } else {
                    View::Nothing
                };
                view(path, hidden);
            }
        }
        // The socket of an SSH agent, which can be here as well, shows no key.
        let mut places = vec![self.ssh.clone()];
        while let Some(place) = places.pop() {
            for entry in fs::read_dir(place).into_iter().flatten().flatten() {
                let (path, name) = (entry.path(), entry.file_name());
                let name = name.to_string_lossy();
                let public = name.starts_with("known_hosts") || name.ends_with(".pub");
                if path.is_file() && !public && name != "config" {
                    view(&real(&path), View::Nothing);
                } else if path.is_dir() && !path.is_symlink() && name != "config.d" {
                    places.push(path);
                }
            }
        }
        for (paths, kind) in [(&self.readable, View::Shown), (&self.writable, View::Own)] {
            paths.iter().for_each(|path| view(path, kind));
        }
        let mut arguments: Vec<String> = "bwrap --ro-bind / / --dev-bind /dev /dev --proc /proc \
                                          --unshare-pid --die-with-parent"
            .split_whitespace()
            .map(String::from)
            .collect();
        let mut add = |words: &[&str]| arguments.extend(words.iter().map(|word| word.to_string()));
        for path in &self.temporary {
            add(&["--bind", text(path)?, text(path)?]);
        }
        // What is further down covers what is above it.
        let mut order: Vec<_> = views.iter().collect();
        order.sort_by_key(|(path, _)| (path.components().count(), *path));
        for (path, view) in &order {
            let path = text(path)?;
            match view {
                View::Written | View::Own => add(&["--bind", path, path]),
                View::Read | View::Shown => add(&["--ro-bind", path, path]),
                View::Empty => add(&["--tmpfs", path]),
                View::Nothing => add(&["--ro-bind", "/dev/null", path]),
            }
        }
        for (path, _) in order.iter().filter(|(_, view)| **view == View::Empty) {
            add(&["--remount-ro", text(path)?]);
        }
        add(&["--"]);
        Ok(arguments)
    }
}

/// The login directory that this path names, if it is in the place of all accounts. A turn can only see it alone if it is
/// a directory of its own directly there, with no link that is hidden with that place. Otherwise the error says why not,
/// without any path. A missing login file is left to the login check: the login may be a token, or in the keychain.
fn among_accounts(
    named: &Path,
    accounts: &Path,
    others: &[PathBuf],
) -> Result<Option<PathBuf>, &'static str> {
    let mut place = named.to_path_buf();
    // A link outside may lead there. No system follows more links than this.
    for _ in 0..40 {
        let seen = beside(&place);
        if !seen.starts_with(accounts) {
            let Ok(target) = fs::read_link(&seen) else {
                return Ok(None);
            };
            place = seen.parent().unwrap_or(Path::new("/")).join(target);
            continue;
        }
        if !named.is_absolute() || named.components().any(|part| part == Component::ParentDir) {
            return Err("leads to the place of all accounts, but is no complete path without `..`");
        }
        if seen == accounts {
            return Err("names the place of all accounts, and not the login of one");
        }
        if seen.parent() != Some(accounts) {
            return Err("names no directory directly in the place of all accounts");
        }
        match fs::symlink_metadata(&seen) {
            Ok(meta) if meta.is_dir() => {}
            Ok(meta) if meta.is_symlink() => {
                return Err("leads to a link in the place of all accounts, which is not supported");
            }
            Ok(_) => return Err("names no directory"),
            Err(_) => return Err("names a directory that does not exist or cannot be examined"),
        }
        // This does not follow a link.
        match fs::symlink_metadata(seen.join(CLIS[0].login)) {
            Ok(meta) if meta.is_file() => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Ok(_) => return Err("names a directory whose login is no file of its own"),
            Err(_) => return Err("names a directory whose login cannot be examined"),
        }
        if others.iter().any(|other| seen.starts_with(other)) {
            return Err("names a directory in another protected place");
        }
        return Ok(Some(real(&seen)));
    }
    Ok(None)
}

/// Where links in the place of all accounts lead to, outside of it: an entry, the login of an entry, or both. An agent
/// could otherwise read a login there. Refuses if that cannot be hidden, a place that contains the home directory, a
/// checkout or the state, or one of the stage's own CLI, or if it cannot be examined. The refusal names no place outside.
fn led_away(root: &Path, places: &[&PathBuf], own: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let refuse =
        |name: &str, why: &str| Err(format!("`~/{name}` {why}; links are not supported there"));
    let unhidden = |target: &PathBuf| {
        let overlaps = |place: &PathBuf| place.starts_with(target) || target.starts_with(place);
        places.iter().any(|place| place.starts_with(target)) || own.iter().any(overlaps)
    };
    // What a link leads to. `None` where there is nothing at all.
    let follow = |path: &Path| match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err("cannot be examined"),
        Ok(_) => fs::canonicalize(path)
            .map(Some)
            .map_err(|_| "cannot be examined"),
    };
    let accounts = match follow(root) {
        Ok(Some(accounts)) => accounts,
        Ok(None) => return Ok(Vec::new()),
        Err(why) => return refuse(ACCOUNTS, why),
    };
    // Its accounts are not hidden from a turn on one of them.
    let around = |place: &PathBuf| accounts.starts_with(place);
    if root.is_symlink() && (places.iter().any(|place| around(place)) || own.iter().any(around)) {
        return refuse(
            ACCOUNTS,
            "leads to a place that cannot be hidden from this stage",
        );
    }
    // A file is hidden as a whole.
    if !accounts.is_dir() {
        return Ok(Vec::new());
    }
    let Ok(entries) = fs::read_dir(&accounts) else {
        return refuse(ACCOUNTS, "cannot be examined");
    };
    let mut targets = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return refuse(ACCOUNTS, "cannot be examined");
        };
        let name = format!("{ACCOUNTS}/{}", entry.file_name().to_string_lossy());
        let path = entry.path();
        let mut links = vec![path.clone()];
        // Through a link to a directory as well.
        if path.is_dir() {
            links.push(path.join(CLIS[0].login));
        }
        for link in links {
            let target = match follow(&link) {
                Ok(Some(target)) => target,
                Ok(None) => continue,
                Err(why) => return refuse(&name, why),
            };
            if target.starts_with(&accounts) {
                continue;
            }
            if unhidden(&target) {
                return refuse(
                    &name,
                    "leads to a place that cannot be hidden from this stage",
                );
            }
            targets.push(target);
        }
    }
    Ok(targets)
}

/// What the user has added to the places that can be written.
fn additions(settings: &Settings, state: &Path, home: &Path) -> Result<Vec<PathBuf>, String> {
    let file = state.join(SETTINGS);
    let complete = |place: &String| match place.strip_prefix("~/") {
        Some(rest) => Ok(real(&home.join(rest))),
        None if place.starts_with('/') => Ok(real(Path::new(place))),
        None => Err(format!(
            "{}: `{place}` must begin with `/` or `~/`",
            file.display()
        )),
    };
    settings.writable.iter().map(complete).collect()
}

/// Which variables are not passed on, and which are set. A CLI gets its own login, unless that is one that is paid for by
/// use.
fn environment(
    stage: &Stage,
    variables: &Variables,
    home: &Path,
) -> Result<(BTreeSet<String>, Variables), String> {
    let pattern = |pattern| Regex::new(pattern).map_err(|e| e.to_string());
    let (secret, login_in_address) = (pattern(SECRET_NAME)?, pattern(LOGIN_IN_ADDRESS)?);
    let own = CLIS.iter().find(|cli| Some(cli.kind) == stage.agent);
    // With an account, the login is that one alone.
    let own = own
        .and_then(|cli| cli.login_variable)
        .filter(|_| stage.account.is_none());
    let is_secret =
        |name: &str, value: &str| secret.is_match(name) || login_in_address.is_match(value);
    let (session, service) = (pattern(SESSION)?, pattern(SERVICE)?);
    let place = |name: &str| CLIS.iter().any(|cli| cli.variable == name);
    let withheld = variables.iter().filter(|(name, value)| {
        let name = name.as_str();
        let foreign = session.is_match(name) && !place(name)
            || stage.agent.is_some() && service.is_match(name);
        OUTPUT_DIRECTORIES.contains(&name)
            || own != Some(name) && (foreign || is_secret(name, value))
    });
    let withheld = withheld.map(|(name, _)| name.clone()).collect();

    // Cargo's configuration can move the output as well. That of the repository may, but only within the workspace.
    let setting = pattern(r#"(?m)^[^#\n]*\b(target|build)-dir["']?\s*=\s*["']*([^"'\n]*)"#)?;
    let leaves = |value: &str| {
        value.starts_with(['/', '{']) && !value.starts_with("{workspace-root}")
            || value.split('/').any(|part| part == "..")
    };
    let cargo = variables.get("CARGO_HOME").map(PathBuf::from);
    let cargo = cargo.unwrap_or_else(|| home.join(".cargo"));
    let above = stage
        .workspace
        .ancestors()
        .map(|above| above.join(".cargo"));
    let mut environment = Variables::new();
    if let Some(account) = stage
        .account
        .filter(|_| stage.agent == Some(RuntimeKind::ClaudeCode))
    {
        let account = text(account)?.to_string();
        environment.insert(CLIS[0].variable.into(), account);
    }
    for place in above.chain([cargo]) {
        let own = place.parent() == Some(stage.workspace);
        for file in ["config.toml", "config"].map(|name| place.join(name)) {
            let content = fs::read_to_string(file).unwrap_or_default();
            for setting in setting.captures_iter(&content) {
                if own && !leaves(&setting[2]) {
                    continue;
                }
                let (name, value) = match &setting[1] {
                    "target" => {
                        let target = stage.workspace.join("target");
                        ("CARGO_TARGET_DIR", target.to_string_lossy().into_owned())
                    }
                    _ => ("CARGO_BUILD_BUILD_DIR", "{workspace-root}/target".into()),
                };
                environment.insert(name.into(), value);
            }
        }
    }
    Ok((withheld, environment))
}

/// The path without symbolic links, as far as it exists.
pub fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| beside(path))
}

/// The same, but a link at the end stays one.
fn beside(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => path.to_path_buf(),
    }
}

pub(crate) fn text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("{} is not UTF-8, which is not supported", path.display()))
}

pub(crate) fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use RuntimeKind::{ClaudeCode, Codex};

    /// The text of the rules for macOS can be examined everywhere, but only macOS shows what they do.
    #[test]
    fn macos_shows_one_login_after_hiding_all() {
        let temp = tempfile::tempdir().unwrap();
        let home = real(temp.path());
        let [a, b] = ["a", "b"].map(|name| home.join(ACCOUNTS).join(name));
        for place in [&a, &b, &home.join("state/work")] {
            fs::create_dir_all(place).unwrap();
        }
        let variables = Variables::from([
            ("HOME".into(), text(&home).unwrap().into()),
            ("CLAUDE_CONFIG_DIR".into(), text(&a).unwrap().into()),
        ]);
        let shown = format!("(allow file-read* (subpath {}))", quoted(text(&a).unwrap()));
        for agent in [None, Some(Codex), Some(ClaudeCode)] {
            let stage = Stage {
                state: &home.join("state"),
                checkouts: vec![home.join("project")],
                workspace: &home.join("state/work"),
                writable: vec![home.join("state/work")],
                readable: Vec::new(),
                agent,
                account: None,
            };
            let rules = Rules::new(&stage, &variables).unwrap().macos().unwrap();
            let rules = &rules[2];
            assert!(!rules.contains(text(&b).unwrap()), "{rules}");
            assert!(!rules.contains("(deny file-read*)"), "{rules}");
            let Some(at) = rules.find(&shown) else {
                assert_ne!(agent, Some(ClaudeCode), "{rules}");
                continue;
            };
            assert_eq!(agent, Some(ClaudeCode), "{rules}");
            // The last rule that fits decides.
            let (before, after) = rules.split_at(at);
            assert!(before.contains("(deny file-read*"), "{rules}");
            assert!(!after.contains("(deny file-write*)"), "{rules}");
            let (_, denied) = after.split_once("(deny file-write* ").unwrap();
            assert!(denied.contains(text(&a.join("settings.json")).unwrap()));
        }
    }
}
