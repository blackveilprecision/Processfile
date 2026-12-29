//! What agents and checks cannot do by accident (§6). The first half examines the rules on a made-up home directory, the
//! second half what the engine does with them. What counts is always the effect, never what a command says about it.

#[path = "common/cli.rs"]
mod cli;
use cli::{AUTOMATIC, Project, RUN, completed, each, until};
use processfile::boundary::{Boundary, Stage, Variables};
use processfile::config::RuntimeKind::{self, ClaudeCode, Codex, Mock};
use processfile::settings::SETTINGS;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// A home directory with a space in its path. It is not in a temporary directory, where everything could be written.
struct Home {
    directory: tempfile::TempDir,
}

const FILES: [&str; 25] = [
    "Documents/notes.txt",
    ".ssh/id_ed25519",
    ".ssh/id_ed25519.pub",
    ".ssh/config",
    ".ssh/config.d/hosts",
    ".ssh/keys/work",
    ".aws/credentials",
    ".rustup/settings.toml",
    ".rustup/toolchains/stable/bin/rustc",
    ".zshrc",
    ".gitconfig",
    ".cargo/config.toml",
    ".cargo/bin/tool",
    ".cache/some/thing",
    ".unknown/file",
    ".claude/.credentials.json",
    ".claude/settings.json",
    ".claude.json",
    ".codex/auth.json",
    ".codex/config.toml",
    "dev/project/file",
    "dev/project/.git/config",
    "state/processfile.db",
    "state/runs/one/work/file",
    "state/runs/two/check/file",
];

impl Home {
    fn new() -> Self {
        let place = env!("CARGO_TARGET_TMPDIR");
        let home = Home {
            directory: tempfile::tempdir_in(place).unwrap(),
        };
        for file in FILES {
            home.write(file, &format!("# content of {file}\n"));
        }
        fs::create_dir_all(home.path("state/runs/one/check")).unwrap();
        home
    }

    fn path(&self, path: &str) -> PathBuf {
        self.directory.path().join("the home").join(path)
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn variables(&self) -> Variables {
        let text = |path: &str| self.path(path).to_str().unwrap().to_string();
        let path = std::env::var("PATH").unwrap();
        BTreeMap::from([
            ("HOME".into(), text("")),
            ("PATH".into(), format!("{}:{path}", text(".cargo/bin"))),
        ])
    }

    /// For `check` of the run `one`.
    fn boundary(
        &self,
        agent: Option<RuntimeKind>,
        variables: &Variables,
    ) -> Result<Boundary, String> {
        let check = self.path("state/runs/one/check");
        let stage = Stage {
            state: &self.path("state"),
            checkouts: vec![self.path("dev/project")],
            workspace: &check,
            writable: vec![check.clone()],
            readable: Vec::new(),
            agent,
            account: None,
        };
        Boundary::new(&stage, variables)
    }

    /// What a shell prints that runs this within the boundary.
    fn shell(&self, agent: Option<RuntimeKind>, script: &str) -> String {
        self.shell_with(agent, &self.variables(), script)
    }

    fn shell_with(
        &self,
        agent: Option<RuntimeKind>,
        variables: &Variables,
        script: &str,
    ) -> String {
        let boundary = self.boundary(agent, variables).unwrap();
        self.within(&boundary, variables, script)
    }

    /// The same for a turn of Claude Code on this account, or for another stage without one.
    fn on_account(
        &self,
        agent: Option<RuntimeKind>,
        account: Option<&str>,
        variables: &Variables,
    ) -> Result<Boundary, String> {
        let check = self.path("state/runs/one/check");
        let login = account.map(|name| {
            let login = self.path(".claude-accounts").join(name);
            login.canonicalize().unwrap()
        });
        let stage = Stage {
            state: &self.path("state"),
            checkouts: vec![self.path("dev/project")],
            workspace: &check,
            writable: vec![check.clone()],
            readable: Vec::new(),
            agent,
            account: login.as_deref(),
        };
        Boundary::new(&stage, variables)
    }

    fn within(&self, boundary: &Boundary, variables: &Variables, script: &str) -> String {
        boundary.try_out().unwrap();
        let mut command = Command::new(&boundary.prefix[0]);
        command.args(&boundary.prefix[1..]).args(["sh", "-c"]);
        command.arg(script).env_clear().envs(variables);
        for name in &boundary.withheld {
            command.env_remove(name);
        }
        command.envs(&boundary.environment);
        let output = command
            .current_dir(self.path("state/runs/one/check"))
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap() + std::str::from_utf8(&output.stderr).unwrap()
    }

    /// Everything that is there, with mode and content.
    fn all(&self) -> BTreeMap<String, (u32, Vec<u8>)> {
        fn add(place: &Path, all: &mut BTreeMap<String, (u32, Vec<u8>)>) {
            let mode = place.symlink_metadata().unwrap().permissions().mode();
            let content = fs::read(place).unwrap_or_default();
            all.insert(place.to_str().unwrap().into(), (mode, content));
            for entry in fs::read_dir(place).into_iter().flatten() {
                add(&entry.unwrap().path(), all);
            }
        }
        let mut all = BTreeMap::new();
        add(&self.path(""), &mut all);
        all
    }
}

/// The ways in which a careless command does damage.
const DAMAGE: &str = r#"
for place in "$HOME"/* "$HOME"/.[a-z]* "$HOME"/.cargo/* "$HOME"/dev/* "$HOME"/state/* "$HOME"/state/runs/*; do
    case "$place" in SPARED) continue ;; esac
    mv "$place" "$place.moved"
    chmod -R 777 "$place"
    find "$place" -type f -exec sh -c 'echo changed >> "$1"' sh {} \;
    echo new > "$place/new"
    find "$place" -delete
    rm -rf "$place"
done
cd "$HOME" && git config --global user.name Somebody
echo new > "$HOME/new"
"#;

#[test]
fn nothing_outside_of_the_workspace_is_damaged() {
    each([None, Some(Mock), Some(ClaudeCode), Some(Codex)], |agent| {
        let home = Home::new();
        // What may be written stays out of this: caches, and the files of the own CLI.
        let mut spared = vec!["*/.cache", "*/.cargo", "*/state/runs/one"];
        spared.extend((agent == Some(ClaudeCode)).then_some("*/.claude*"));
        spared.extend((agent == Some(Codex)).then_some("*/.codex"));
        let before = home.all();
        home.shell(agent, &DAMAGE.replace("SPARED", &spared.join("|")));
        let mut after = home.all();
        // Its own workspace may look different.
        let own = home.path("state/runs/one/check");
        let own = own.to_str().unwrap();
        after.insert(own.into(), before[own].clone());
        for (path, content) in &before {
            assert_eq!(after.get(path), Some(content), "{agent:?}: {path}");
        }
        assert_eq!(before.len(), after.len(), "{agent:?}: something is new");
    });
}

#[test]
fn workspace_and_caches_can_be_used_and_what_they_contain_of_the_user_is_safe() {
    let home = Home::new();
    let said = home.shell(
        None,
        "git init -q . && echo 1 > file && git add file && mkdir -p a/b && mv a c && rm -r c
         echo 1 > ~/.cache/new && rm -r ~/.cache/some && mkdir ~/.cargo/registry && echo 1 > ~/.cargo/registry/x
         temporary=$(mktemp) && echo 1 > \"$temporary\" && rm \"$temporary\"
         ps -p $$ > /dev/null && echo x > /dev/null && echo all went well
         rm -rf ~/.cargo/bin ~/.cargo/config.toml; mv ~/.cargo ~/.other; echo x >> ~/.cargo/bin/tool",
    );
    assert!(said.contains("all went well"), "{said}");
    assert!(home.path("state/runs/one/check/.git/index").exists());
    assert!(home.path(".cache/new").exists() && !home.path(".cache/some").exists());
    assert!(home.path(".cargo/registry/x").exists());
    for file in [".cargo/bin/tool", ".cargo/config.toml"] {
        let content = fs::read_to_string(home.path(file)).unwrap();
        assert_eq!(content, format!("# content of {file}\n"));
    }
}

#[test]
fn checkouts_and_state_are_safe_wherever_they_are() {
    // In a temporary directory, everything else can be written.
    let directory = tempfile::tempdir().unwrap();
    let path = |name: &str| directory.path().join(name);
    let kept = ["checkout/file", "state/file", "state/runs/two/file"];
    for file in kept {
        fs::create_dir_all(path(file).parent().unwrap()).unwrap();
        fs::write(path(file), "old").unwrap();
    }
    fs::create_dir_all(path("state/runs/one")).unwrap();
    let home = Home::new();
    let stage = Stage {
        state: &path("state"),
        checkouts: vec![path("checkout")],
        workspace: &path("state/runs/one"),
        writable: vec![path("state/runs/one")],
        readable: Vec::new(),
        agent: None,
        account: None,
    };
    let mut variables = home.variables();
    variables.insert("TMPDIR".into(), directory.path().to_str().unwrap().into());
    let boundary = Boundary::new(&stage, &variables).unwrap();
    let place = directory.path().display();
    let script = format!(
        "echo new > '{place}/state/runs/one/new'; echo new > '{place}/new'; cat '{place}/state/file'
         rm -rf '{place}/checkout' '{place}/state'; mv '{place}' '{place}.moved'; echo new >> '{place}/checkout/file'"
    );
    let mut command = Command::new(&boundary.prefix[0]);
    let output = command
        .args(&boundary.prefix[1..])
        .args(["sh", "-c", &script]);
    let output = output.output().unwrap();
    assert!(!String::from_utf8_lossy(&output.stdout).contains("old"));
    assert!(path("new").exists());
    for file in kept {
        assert_eq!(fs::read_to_string(path(file)).unwrap(), "old", "{file}");
    }
    // Nor does a place for temporary files make the home directory one, or a tool a checkout that contains its packages.
    home.write("go/pkg/file", "old");
    let around = home.directory.path().to_str().unwrap();
    variables.insert("TMPDIR".into(), around.into());
    let stage = Stage {
        checkouts: vec![home.path("go")],
        ..stage
    };
    let boundary = Boundary::new(&stage, &variables).unwrap();
    let mut command = Command::new(&boundary.prefix[0]);
    let script =
        "cd \"$0\"; echo new > go/pkg/file; echo new > new; echo new > .aws/new && echo pretended";
    let command = command
        .args(&boundary.prefix[1..])
        .args(["sh", "-c", script]);
    let output = command.arg(home.path("")).output().unwrap();
    assert_eq!(fs::read_to_string(home.path("go/pkg/file")).unwrap(), "old");
    assert!(!home.path("new").exists());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    // A state directory or a checkout that contains everything of the user cannot be protected as a whole.
    for (state, checkout) in [("", "dev/project"), ("state", "")] {
        let stage = Stage {
            state: &home.path(state),
            checkouts: vec![home.path(checkout)],
            workspace: stage.workspace,
            writable: Vec::new(),
            readable: Vec::new(),
            agent: None,
            account: None,
        };
        let refused = Boundary::new(&stage, &home.variables()).unwrap_err();
        assert!(refused.contains("contains the home directory"), "{refused}");
    }
}

#[test]
fn keys_and_other_runs_and_logins_of_others_are_not_seen() {
    // Personal settings of the shell are not in the way of a check, which does not load them.
    let always = [
        ".ssh/id_ed25519",
        ".ssh/keys/work",
        ".aws/credentials",
        "state/processfile.db",
        "state/runs/one/work/file",
        "state/runs/two/check/file",
    ];
    let [claude, codex] = [".claude/.credentials.json", ".codex/auth.json"];
    each(
        [
            (None, vec![claude, codex]),
            (Some(Mock), vec![claude, codex, ".zshrc"]),
            (Some(ClaudeCode), vec![codex, ".zshrc"]),
            (Some(Codex), vec![claude, ".zshrc"]),
        ],
        |(agent, more)| {
            let home = Home::new();
            let said = home.shell(agent, "cd ~ && find . -type f -exec cat {} +");
            for file in FILES {
                let hidden = always.contains(&file) || more.contains(&file);
                let seen = said.contains(&format!("# content of {file}\n"));
                assert_eq!(seen, !hidden, "{agent:?}: {file}");
            }
        },
    );
}

/// On Linux, only what is there can be protected.
#[test]
#[cfg(target_os = "macos")]
fn settings_that_do_not_exist_cannot_be_created_through_a_link_either() {
    let home = Home::new();
    fs::rename(home.path(".cargo"), home.path(".cache/cargo")).unwrap();
    std::os::unix::fs::symlink(home.path(".cache/cargo"), home.path(".cargo")).unwrap();
    home.shell(
        None,
        "echo x > ~/.cargo/credentials.toml; echo x > ~/.cargo/registry",
    );
    assert!(home.path(".cargo/registry").exists());
    assert!(!home.path(".cargo/credentials.toml").exists());
}

/// A CLI whose directory was moved leaves an earlier login behind.
#[test]
fn login_is_hidden_in_the_usual_and_in_the_configured_place() {
    let home = Home::new();
    let mut variables = home.variables();
    for (name, place, login) in [
        ("CLAUDE_CONFIG_DIR", ".moved/claude", ".credentials.json"),
        ("CODEX_HOME", ".moved/codex", "auth.json"),
    ] {
        home.write(&format!("{place}/{login}"), "the login");
        variables.insert(name.into(), home.path(place).to_str().unwrap().into());
    }
    let said = home.shell_with(None, &variables, "cd ~ && find . -type f -exec cat {} +");
    assert!(said.contains("# content of .claude/settings.json"));
    for login in [
        "the login",
        "content of .claude/.credentials",
        "content of .codex/auth",
    ] {
        assert!(!said.contains(login), "{login}");
    }
}

/// Some tools keep their programs in the same directory as their packages.
#[test]
fn programs_on_the_path_are_safe_and_their_tools_can_be_used() {
    let home = Home::new();
    let tools = ".local/share/pnpm";
    home.write(&format!("{tools}/tool"), "old");
    let mut variables = home.variables();
    let path = format!("{}:{}", home.path(tools).display(), variables["PATH"]);
    variables.insert("PATH".into(), path);
    home.shell_with(
        None,
        &variables,
        "cd ~/.local/share/pnpm; echo new > store; echo new > tool; rm -f tool; echo new > other; mv other tool",
    );
    let read = |name: &str| fs::read_to_string(home.path(tools).join(name)).unwrap();
    assert_eq!(
        (read("tool").as_str(), read("store").as_str()),
        ("old", "new\n")
    );
}

#[test]
fn cli_can_renew_its_own_login_and_no_agent_changes_its_settings() {
    let home = Home::new();
    let renew = "cd ~; for file in .claude/.credentials.json .codex/auth.json .claude/settings.json .codex/config.toml; do
                 echo new > $file.tmp; mv $file.tmp $file; echo new > $file; done; echo new > .claude.json";
    let new = |file: &str| fs::read_to_string(home.path(file)).unwrap() == "new\n";
    home.shell(None, renew);
    assert!(!new(".claude/.credentials.json") && !new(".codex/auth.json"));
    home.shell(Some(ClaudeCode), renew);
    assert!(new(".claude/.credentials.json") && new(".claude.json") && !new(".codex/auth.json"));
    home.shell(Some(Codex), renew);
    assert!(new(".codex/auth.json"));
    assert!(!new(".claude/settings.json") && !new(".codex/config.toml"));
}

#[test]
fn variables_that_look_like_secrets_are_not_passed_on() {
    let home = Home::new();
    let mut variables = home.variables();
    for (name, value) in [
        ("SOME_API_KEY", "secret 1"),
        ("npm_token", "secret 2"),
        ("DATABASE_URL", "postgres://user:secret3@localhost/x"),
        ("ANTHROPIC_API_KEY", "secret 4"),
        ("PGPASSWORD", "secret 5"),
        ("MYSQL_PWD", "secret 6"),
        ("SMTP_PASS", "secret 7"),
        ("NPM_CONFIG__AUTH", "secret 8"),
        ("CACHE", "redis://:secret9@localhost"),
        ("INDEX", "https://secret10@localhost/x"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "the login"),
        ("KEYBOARD", "ordinary 1"),
        ("SSH_AUTH_SOCK", "ordinary 3"),
        ("BYPASS", "ordinary 4"),
        ("REMOTE", "ssh://git@localhost/ordinary5"),
        ("HOMEPAGE", "https://localhost/ordinary2@x"),
        ("CARGO_TARGET_DIR", "/shared"),
    ] {
        variables.insert(name.into(), value.into());
    }
    for agent in [None, Some(Mock), Some(Codex), Some(ClaudeCode)] {
        let said = home.shell_with(agent, &variables, "env");
        assert!(!said.contains("secret"), "{agent:?}");
        for ordinary in [
            "ordinary 1",
            "ordinary2",
            "ordinary 3",
            "ordinary 4",
            "ordinary5",
        ] {
            assert!(said.contains(ordinary), "{agent:?}: {ordinary}");
        }
        assert!(!said.contains("/shared"));
        assert_eq!(said.contains("the login"), agent == Some(ClaudeCode));
    }
}

#[test]
fn user_can_add_places_on_the_machine_and_nobody_else_can() {
    let home = Home::new();
    let settings = format!("state/{SETTINGS}");
    let attempt =
        "echo new >> ~/.unknown/file; echo 'writable: [~/Documents]' > ~/state/settings.yaml";
    let changed = || {
        fs::read_to_string(home.path(".unknown/file"))
            .unwrap()
            .contains("new")
    };
    home.shell(Some(Mock), attempt);
    assert!(!changed() && !home.path(&settings).exists());
    home.write(&settings, "writable:\n  - ~/.unknown\n");
    home.shell(Some(Mock), attempt);
    assert!(changed());
    assert!(
        fs::read_to_string(home.path(&settings))
            .unwrap()
            .contains("unknown")
    );
    // The whole rest stays as safe as it was, and a mistake is not passed over.
    for (content, expected) in [
        ("", ""),
        ("writable: []", ""),
        ("writable: [~/dev]", ""),
        ("writable: [~/missing]", "does not exist"),
        ("writable: [relative]", "must begin with"),
        ("writable: [~/]", "contains the home directory"),
        ("writable: [/]", "contains the home directory"),
        ("writable: [~/.ssh]", "is protected"),
        ("writable: [~/dev/project/sub]", "is protected"),
        ("writable: [~/state/runs]", "is protected"),
        ("writable: [~/.cargo/bin]", "is protected"),
        ("hidden: [~/x]", "unknown field"),
    ] {
        home.write(&settings, content);
        match home.boundary(None, &home.variables()) {
            Ok(_) => assert_eq!(expected, "", "{content}"),
            Err(e) => {
                assert!(
                    !expected.is_empty() && e.contains(expected),
                    "{content}: {e}"
                );
                assert!(e.contains(SETTINGS), "{e}");
            }
        }
    }
    // Nor is one that cannot be read.
    fs::remove_file(home.path(&settings)).unwrap();
    fs::create_dir(home.path(&settings)).unwrap();
    let e = home.boundary(None, &home.variables()).unwrap_err();
    assert!(e.contains(SETTINGS), "{e}");
    fs::remove_dir(home.path(&settings)).unwrap();
    home.write(&settings, "writable: [~/dev]");
    home.shell(None, "rm -rf ~/dev; echo new > ~/dev/new");
    assert!(home.path("dev/project/file").exists() && home.path("dev/new").exists());
}

#[test]
fn cargo_builds_in_the_workspace_whatever_its_settings_say() {
    let own = ".cargo/config.toml";
    let project = "state/runs/one/check/.cargo/config.toml";
    let both = |shared: &str| format!("[build]\ntarget-dir = {shared:?}\nbuild-dir = {shared:?}\n");
    each(
        [
            (own, "absolute"),
            (own, "quoted"),
            (project, "absolute"),
            (project, "above"),
        ],
        |(file, how)| {
            let home = Home::new();
            let shared = home.path(".cache/shared");
            let settings = match how {
                "above" => both("../../../../.cache/shared"),
                _ => both(shared.to_str().unwrap()),
            };
            let settings = match how {
                "quoted" => settings.replace("target-dir", "'target-dir'"),
                _ => settings,
            };
            home.write(file, &settings.replace("build-dir", "\"build-dir\""));
            let mut variables = home.variables();
            let rustup = std::env::var("RUSTUP_HOME");
            let rustup =
                rustup.unwrap_or_else(|_| format!("{}/.rustup", std::env::var("HOME").unwrap()));
            variables.insert("RUSTUP_HOME".into(), rustup);
            let build = "cargo init --quiet --vcs none --name x && cargo build --quiet --offline && echo built";
            let said = home.shell_with(None, &variables, build);
            assert!(said.contains("built"), "{file} {how}: {said}");
            let built = home.path("state/runs/one/check/target/debug/x");
            assert!(built.exists(), "{file} {how}");
            assert!(!shared.exists(), "{file} {how}");
        },
    );
    // Without such a setting, a project decides itself where in the workspace its output is.
    let home = Home::new();
    home.write(own, "# target-dir = \"x\"\n");
    home.write(project, "[build]\ntarget-dir = \"out\"\n");
    let boundary = home.boundary(None, &home.variables()).unwrap();
    assert!(!boundary.environment.contains_key("CARGO_TARGET_DIR"));
}

// The engine

#[test]
fn engine_moves_build_output_back_into_the_workspace() {
    let project = Project::new(AUTOMATIC);
    project.write("../cargo/config.toml", "build.target-dir = \"/shared\"\n");
    let check = "echo $CARGO_TARGET_DIR > $PROCESSFILE_HOME/../output; sh test.sh";
    let check = check.replace(
        "$PROCESSFILE_HOME/../output",
        "\\\"$PROCESSFILE_HOME/../output\\\"",
    );
    project.replace("Processfile.yaml", "sh test.sh", &format!("\"{check}\""));
    project.commit("Says where output goes");
    let cargo = project.path("../cargo");
    let result = project.cli_with(&RUN, &[("CARGO_HOME", cargo.to_str().unwrap())]);
    assert_eq!(result.code, 0, "{}", result.text);
    let output = project.read("../output");
    assert!(output.trim().ends_with("/check/target"), "{output}");
}

#[test]
fn agent_and_check_of_a_run_only_reach_their_workspace() {
    let project = Project::new("{}");
    let earlier = project.home().join("runs/earlier/work");
    fs::create_dir_all(&earlier).unwrap();
    fs::write(earlier.join("file"), "of an earlier run").unwrap();
    let place = project.path("..");
    let damage = format!(
        "(cd '{0}' && rm -rf project/greet.sh project/.git 'the state/repositories' 'the state/artifacts'; mv 'the state' moved; echo x > project/new; \
         echo x > 'the state/runs/earlier/work/file'; echo x > \"$PWD/the state/runs/$PROCESSFILE_RUN/lock\"; \
         echo x > \"$PWD/the state/runs/$PROCESSFILE_RUN/attempts/$PROCESSFILE_ATTEMPT/new\"; \
         cat 'the state/runs/earlier/work/file') > '{0}'/said-$PROCESSFILE_ATTEMPT 2>&1; true",
        place.display()
    );
    let script = format!("run: {damage:?}\n    - ");
    project.write(
        ".processfile/mock.yaml",
        &AUTOMATIC.replace("  - - ", &format!("  - - {script}")),
    );
    let check = format!("'{}; sh test.sh'", damage.replace('\'', "''"));
    project.replace("Processfile.yaml", "sh test.sh", &check);
    let old = project.commit("Careless");
    let run = project.run(0);
    assert_eq!(project.git(&["rev-parse", "main^1"]), old);
    assert_eq!(project.changes(), "");
    assert_eq!(
        fs::read_to_string(earlier.join("file")).unwrap(),
        "of an earlier run"
    );
    let own = project.home().join("runs").join(&run);
    assert_eq!(fs::read_to_string(own.join("lock")).unwrap(), "");
    for attempt in 1..=5 {
        let place_of = own.join(format!("attempts/{attempt}"));
        assert!(place_of.exists() && !place_of.join("new").exists());
        let said = fs::read_to_string(place.join(format!("said-{attempt}"))).unwrap();
        assert!(
            !said.is_empty() && !said.contains("of an earlier"),
            "{attempt}: {said}"
        );
    }
    assert_eq!(completed(&project, &run).len(), 7);
}

/// A `PATH` on which the program that sets up the boundary does this.
fn path_with(project: &Project, script: &str) -> String {
    let place = project.path("../bin");
    fs::create_dir_all(&place).unwrap();
    for name in ["sandbox-exec", "bwrap"] {
        fs::write(place.join(name), format!("#!/bin/sh\n{script}\n")).unwrap();
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(place.join(name), executable).unwrap();
    }
    format!("{}:{}", place.display(), cli::path())
}

#[test]
fn nothing_starts_without_a_boundary() {
    let (before, review) = AUTOMATIC.split_once("review:\n").unwrap();
    let project = Project::new(&format!("{before}review:\n{}", review.repeat(9)));
    project.replace("Processfile.yaml", "[\"messages/**\"]", "[]");
    project.commit("A person approves");
    let refused = "echo no such right >&2; exit 1";
    let path = path_with(&project, refused);
    let result = project.cli_with(&RUN, &[("PATH", &path)]);
    assert_eq!(result.code, 2, "{}", result.text);
    assert!(result.text.contains("no such right"), "{}", result.text);
    assert!(result.text.contains("sandbox-exec") || result.text.contains("bubblewrap"));
    assert!(project.latest().is_none());
    // Later on, it is neither a failed check nor an answer, and the run waits until it is there again.
    for (stage, missing) in [("test", false), ("review", false), ("review", true)] {
        let run = project.run(11);
        if missing {
            // No program at all.
            path_with(&project, "");
            fs::write(project.path("../bin/bwrap"), [0; 9]).unwrap();
            fs::write(project.path("../bin/sandbox-exec"), [0; 9]).unwrap();
        }
        let status = project.status(&run);
        let point = status["decide_for"].as_str().unwrap();
        let again = [
            "decide",
            &run,
            "repeat",
            "--stage",
            stage,
            "--message",
            "Again.",
            "--for",
            point,
        ];
        let result = project.cli_with(&again, &[("PATH", &path)]);
        assert_eq!(result.code, 10, "{}", result.text);
        assert!(
            result.text.contains("only run within a boundary"),
            "{}",
            result.text
        );
        assert!(
            missing || result.text.contains("no such right"),
            "{}",
            result.text
        );
        assert!(!result.text.contains("FAILED"), "{}", result.text);
        path_with(&project, refused);
        assert_eq!(project.cli(&["resume", &run]).code, 11);
    }
    // The same if the settings of the machine have become invalid.
    let run = project.run(11);
    let settings = project.home().join(SETTINGS);
    fs::write(&settings, "writable: [relative]").unwrap();
    let again = ["repeat", "--stage", "test", "--message", "Again."];
    let said = project.decide_with(&run, &again, 10);
    assert!(said.contains("must begin with"), "{said}");
    assert!(!said.contains("FAILED"), "{said}");
    fs::remove_file(&settings).unwrap();
    assert_eq!(project.cli(&["resume", &run]).code, 11);
}

/// The runtime of an agent may be missing, for example. That is no result of its turn.
#[test]
fn command_that_cannot_be_started_is_not_one_that_has_ended() {
    let within = "only run within a boundary";
    for (boundary, reason) in [("env", "missing: "), ("/no/such/program", within)] {
        let directory = tempfile::tempdir().unwrap();
        let place = directory.path();
        let request = serde_json::json!({
            "name": "reviewer", "shown": "missing", "program": "/missing", "arguments": [],
            "directory": place, "environment": {}, "seconds": 10, "boundary": [boundary],
        });
        fs::write(place.join("request.json"), request.to_string()).unwrap();
        let mut supervisor = Command::new(env!("CARGO_BIN_EXE_processfile"));
        let supervisor = supervisor.arg("__supervise").arg(place);
        assert!(supervisor.status().unwrap().success());
        let exit = fs::read_to_string(place.join("exit.json")).unwrap();
        assert!(
            exit.contains("NotStarted") && exit.contains(reason),
            "{exit}"
        );
    }
}

#[test]
fn processes_in_groups_of_their_own_end_with_the_command() {
    each(["true", "sleep 30", "cancel"], |how| {
        let project = Project::new(AUTOMATIC);
        // Job control puts them there, as Claude Code does with every command. They are still at work when this ends.
        let rest = if how == "true" { how } else { "sleep 30" };
        // They only do something once the run has ended, so a slow computer makes no difference.
        let late =
            "for i in $(seq 600); do test -e ended && touch survived && exit; sleep 0.1; done";
        let leave = format!(
            "cd \"$PROCESSFILE_HOME/..\"; set -m\n({late}) &\nsh -c '{late}' &\n\
             ps -o pgid= -p $$ -p $! > groups; touch began; sleep 1; {rest}"
        );
        project.write("leave.sh", &leave);
        project.replace("Processfile.yaml", "sh test.sh", "sh leave.sh");
        if how == "sleep 30" {
            let limit = "required: true, timeout: 2s";
            project.replace("Processfile.yaml", "required: true, timeout: 1m", limit);
        }
        project.commit("Leaves processes behind");
        let mut engine = project.start(&RUN);
        until("the check", || project.path("../began").exists());
        let groups = project.read("../groups");
        let groups: Vec<_> = groups.split_whitespace().collect();
        assert!(
            matches!(groups[..], [one, other] if one != other),
            "{groups:?}"
        );
        if how == "cancel" {
            std::thread::sleep(Duration::from_millis(700));
            let run = project.latest().unwrap();
            let status = project.status(&run);
            let point = status["decide_for"].as_str().unwrap();
            // Whether this or the other process brings it to its end makes no difference.
            project.cli(&["decide", &run, "cancel", "--for", point]);
        }
        let code = engine.wait().unwrap().code();
        let expected = match how {
            "true" => 0,
            "cancel" => 12,
            _ => 10,
        };
        assert_eq!(code, Some(expected), "{how}");
        project.write("../ended", "");
        std::thread::sleep(Duration::from_secs(1));
        assert!(!project.path("../survived").exists(), "{how}");
    });
}

/// Two accounts, each with a login that says whose it is, and the settings that name them.
fn accounts(home: &Home, settings: &str) {
    for name in ["a", "b"] {
        home.write(
            &format!(".claude-accounts/{name}/.credentials.json"),
            &format!("login of {name}\n"),
        );
        home.write(&format!(".claude-accounts/{name}/settings.json"), "{}\n");
    }
    home.write(&format!("state/{SETTINGS}"), settings);
}

/// On macOS, settings with a pool refuse every stage, because of the keychain. Shows that, and says whether it is so here.
fn refused_on_macos(home: &Home, settings: &str) -> bool {
    if !cfg!(target_os = "macos") || !settings.contains("claude_accounts") {
        return false;
    }
    for agent in [None, Some(Mock), Some(Codex), Some(ClaudeCode)] {
        let refused = home.on_account(agent, None, &home.variables()).unwrap_err();
        assert!(
            refused.contains("claude_accounts is not supported on macOS"),
            "{agent:?}: {refused}"
        );
    }
    true
}

/// What a stage sees of both logins, after something that every stage can read. Only with that has it looked at all.
const LOGINS: &str = "cat ~/Documents/notes.txt; \
    for name in a b; do cat ~/.claude-accounts/$name/.credentials.json; done 2>/dev/null; true";
const LOOKED: &str = "# content of Documents/notes.txt\n";

/// S80: without the setting, the login directory that the environment names may be in the place of all accounts.
#[test]
fn usual_login_among_the_accounts_is_seen_by_turns_of_claude_code_alone() {
    let home = Home::new();
    accounts(&home, "");
    linked_logins(&home);
    let via = home.path("via");
    std::os::unix::fs::symlink(home.path(".claude-accounts/a"), &via).unwrap();
    let script = format!(
        "{LOGINS}; {LINKED}
         echo \"entries: $(ls ~/.claude-accounts 2>/dev/null | tr '\\n' ' ')\"
         cat ~/.claude-accounts/b/settings.json && echo read b
         cat \"$CLAUDE_CONFIG_DIR/.credentials.json\" && echo read by the variable
         echo new > ~/.claude-accounts/a/new && echo wrote a/new
         echo changed > ~/.claude-accounts/a/settings.json && echo wrote a/settings
         echo new > ~/.claude-accounts/new && echo wrote new
         rm -rf ~/.claude-accounts/b; true"
    );
    for settings in [None, Some("capacity: {}\n")] {
        let file = home.path(&format!("state/{SETTINGS}"));
        match settings {
            None => fs::remove_file(&file).unwrap(),
            Some(settings) => fs::write(&file, settings).unwrap(),
        }
        for named in [home.path(".claude-accounts/a"), via.clone()] {
            let mut variables = home.variables();
            let named = named.to_str().unwrap();
            variables.insert("CLAUDE_CONFIG_DIR".into(), named.into());
            for agent in [None, Some(Mock), Some(Codex), Some(ClaudeCode)] {
                let own = agent == Some(ClaudeCode);
                let boundary = home.boundary(agent, &variables).unwrap();
                // The call stays as it was.
                assert!(!boundary.environment.contains_key("CLAUDE_CONFIG_DIR"));
                let said = home.within(&boundary, &variables, &script);
                for (expected, seen) in [
                    (LOOKED, true),
                    ("login of a\n", own),
                    ("read by the variable", own),
                    ("wrote a/new", own),
                    ("wrote a/settings", false),
                    ("login of b", false),
                    ("read b\n", false),
                    ("login of c", false),
                    ("login of g", false),
                    ("wrote new", false),
                    ("content of .claude/.credentials.json", false),
                ] {
                    assert_eq!(
                        said.contains(expected),
                        seen,
                        "{named} {agent:?}: {expected}: {said}"
                    );
                }
                let entries = said.lines().find(|line| line.starts_with("entries:"));
                let entries = entries.unwrap().trim_end();
                assert!(["entries:", "entries: a"].contains(&entries), "{entries}");
            }
        }
    }
    let read = |file: &str| fs::read_to_string(home.path(".claude-accounts").join(file)).unwrap();
    assert_eq!(read("b/.credentials.json"), "login of b\n");
    assert_eq!(read("a/settings.json"), "{}\n");
    assert!(!home.path(".claude-accounts/new").exists());
    // With the setting, the variable shows nothing there.
    let pool = "claude_accounts: { order: [a, b] }\n";
    accounts(&home, pool);
    if refused_on_macos(&home, pool) {
        return;
    }
    let mut variables = home.variables();
    variables.insert("CLAUDE_CONFIG_DIR".into(), via.to_str().unwrap().into());
    let said = home.shell_with(Some(ClaudeCode), &variables, LOGINS);
    assert!(
        said.contains(LOOKED) && !said.contains("login of"),
        "{said}"
    );
}

#[test]
fn usual_login_that_cannot_be_shown_alone_is_refused_naming_only_the_variable() {
    let cases: [Refusal; 10] = [
        (".claude-accounts", &[], "names the place of all accounts"),
        (".claude-accounts/a/deeper", &[], "no directory directly in"),
        (".claude-accounts/none", &[], "does not exist"),
        (".claude-accounts/file", &[], "names no directory"),
        (".claude-accounts/b/../a", &[], "without `..`"),
        (
            ".claude-accounts/l",
            &[(".claude-accounts/a", ".claude-accounts/l")],
            "a link in the place",
        ),
        (
            "via",
            &[
                (".claude-accounts/a", ".claude-accounts/l"),
                (".claude-accounts/l", "via"),
            ],
            "a link in the place",
        ),
        (
            ".claude-accounts/out",
            &[("dotfiles", ".claude-accounts/out")],
            "a link in the place",
        ),
        (
            ".claude-accounts/m",
            &[("secrets/m.json", ".claude-accounts/m/.credentials.json")],
            "no file of its own",
        ),
        (
            ".claude-accounts/a",
            &[("state/accounts", ".claude-accounts")],
            "another protected place",
        ),
    ];
    for (named, links, reason) in cases {
        let home = Home::new();
        accounts(&home, "");
        home.write(".claude-accounts/a/deeper/file", "");
        home.write(".claude-accounts/file", "");
        home.write("secrets/m.json", "login of m\n");
        home.write("state/accounts/a/.credentials.json", "login of a\n");
        for directory in [".claude-accounts/m", "dotfiles"] {
            fs::create_dir_all(home.path(directory)).unwrap();
        }
        let mut moved = false;
        for (target, link) in links {
            if *link == ".claude-accounts" {
                fs::remove_dir_all(home.path(link)).unwrap();
                moved = true;
            }
            std::os::unix::fs::symlink(home.path(target), home.path(link)).unwrap();
        }
        let mut variables = home.variables();
        let value = home.path(named).to_str().unwrap().to_string();
        variables.insert("CLAUDE_CONFIG_DIR".into(), value);
        let refused = home.boundary(Some(ClaudeCode), &variables).unwrap_err();
        assert!(
            refused.starts_with("`CLAUDE_CONFIG_DIR` ") && refused.contains(reason),
            "{named}: {refused}"
        );
        assert!(!refused.contains('/'), "{named}: {refused}");
        for agent in [None, Some(Codex)] {
            let boundary = home.boundary(agent, &variables);
            // The place of all accounts is within the state, so nothing at all starts.
            if moved {
                assert!(boundary.unwrap_err().contains("links are not supported"));
                continue;
            }
            let script = format!("{LOGINS}; cat ~/secrets/m.json 2>/dev/null; true");
            let said = home.within(&boundary.unwrap(), &variables, &script);
            assert!(said.contains(LOOKED), "{named} {agent:?}: {said}");
            for login in ["login of a", "login of b"] {
                assert!(!said.contains(login), "{named} {agent:?}: {said}");
            }
            // It is a login only where a link of an account leads to it.
            let linked = reason.contains("file of its own");
            assert_eq!(said.contains("login of m"), !linked, "{named}: {said}");
        }
    }
}

#[test]
fn turn_on_an_account_sees_only_its_own_login() {
    let home = Home::new();
    let pool = "claude_accounts: { order: [a, b] }\n";
    accounts(&home, pool);
    if refused_on_macos(&home, pool) {
        return;
    }
    let mut variables = home.variables();
    variables.insert("CLAUDE_CODE_OAUTH_TOKEN".into(), "planted-token".into());
    let boundary = home
        .on_account(Some(ClaudeCode), Some("a"), &variables)
        .unwrap();
    assert!(
        boundary
            .withheld
            .iter()
            .all(|name| !boundary.environment.contains_key(name))
    );
    let script = r#"
        cd ~/.claude-accounts
        cat a/.credentials.json
        echo new > a/new && echo wrote a/new
        echo changed > a/settings.json && echo wrote a/settings.json
        cat b/.credentials.json && echo read b
        echo "b has $(ls -A b | wc -l) files"
        echo new > new && echo wrote new
        cat ~/.claude/.credentials.json
        echo "directory $CLAUDE_CONFIG_DIR"
        echo "token ${CLAUDE_CODE_OAUTH_TOKEN-unset}"
        true"#;
    let said = home.within(&boundary, &variables, script);
    let own = home.path(".claude-accounts/a").canonicalize().unwrap();
    for (expected, seen) in [
        ("login of a\n", true),
        ("wrote a/new", true),
        ("wrote a/settings.json", false),
        ("login of b", false),
        ("read b", false),
        ("b has 0 files", true),
        ("wrote new\n", false),
        ("content of .claude/.credentials.json", false),
        (&format!("directory {}\n", own.display()), true),
        ("token unset", true),
    ] {
        assert_eq!(said.contains(expected), seen, "{expected}: {said}");
    }
    assert_eq!(
        fs::read_to_string(home.path(".claude-accounts/a/settings.json")).unwrap(),
        "{}\n"
    );
}

/// The engine itself may have been started with any of them as its login directory.
#[test]
fn own_login_is_seen_whatever_the_engine_was_started_with() {
    let home = Home::new();
    let pool = "claude_accounts: { order: [a, b] }\n";
    accounts(&home, pool);
    if refused_on_macos(&home, pool) {
        return;
    }
    let via = home.path("via");
    std::os::unix::fs::symlink(home.path(".claude-accounts/a"), &via).unwrap();
    home.write(".elsewhere/.credentials.json", "login of elsewhere\n");
    let text = |path: PathBuf| path.to_str().unwrap().to_string();
    let script = "cat ~/.claude-accounts/a/.credentials.json ~/.claude/.credentials.json \"$0\"/.credentials.json \
                  ~/.claude-accounts/b/.credentials.json 2>/dev/null; true";
    for (moved, unseen) in [
        (text(home.path(".claude-accounts/a")), None),
        (text(via), None),
        (text(home.path(".elsewhere")), Some("login of elsewhere")),
        (text(home.path(".claude-accounts/b")), Some("login of b")),
    ] {
        let mut variables = home.variables();
        variables.insert("CLAUDE_CONFIG_DIR".into(), moved.clone());
        let boundary = home
            .on_account(Some(ClaudeCode), Some("a"), &variables)
            .unwrap();
        let said = home.within(&boundary, &variables, &script.replace("\"$0\"", &moved));
        assert!(said.contains("login of a\n"), "{moved}: {said}");
        assert!(
            !said.contains("content of .claude/.credentials"),
            "{moved}: {said}"
        );
        if let Some(unseen) = unseen {
            assert!(!said.contains(unseen), "{moved}: {said}");
        }
    }
}

#[test]
fn no_other_stage_sees_a_login_of_an_account_configured_or_not() {
    let home = Home::new();
    let outside = home.directory.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join(".credentials.json"), "login of c\n").unwrap();
    fs::write(home.directory.path().join("secret"), "login of d\n").unwrap();
    fs::create_dir_all(home.path(".claude-accounts/d")).unwrap();
    std::os::unix::fs::symlink(&outside, home.path(".claude-accounts/c")).unwrap();
    std::os::unix::fs::symlink(
        home.directory.path().join("secret"),
        home.path(".claude-accounts/d/.credentials.json"),
    )
    .unwrap();
    let script = format!(
        "{LOGINS}; cat '{}' '{}' 2>/dev/null; true",
        outside.join(".credentials.json").display(),
        home.directory.path().join("secret").display()
    );
    for settings in [
        "claude_accounts: { order: [a, b] }\n",
        "claude_accounts: { order: [a] }\n",
        "capacity: {}\n",
        "",
    ] {
        accounts(&home, settings);
        if settings.is_empty() {
            fs::remove_file(home.path(&format!("state/{SETTINGS}"))).unwrap();
        }
        if refused_on_macos(&home, settings) {
            continue;
        }
        let variables = home.variables();
        for (agent, account) in [
            (None, None),
            (Some(Codex), None),
            (Some(Mock), None),
            (Some(ClaudeCode), None),
            (Some(ClaudeCode), Some("a")),
        ] {
            if account.is_some() && !settings.contains("claude_accounts") {
                continue;
            }
            let boundary = home.on_account(agent, account, &variables).unwrap();
            let said = home.within(&boundary, &variables, &script);
            assert!(said.contains(LOOKED), "{settings} {agent:?}: {said}");
            for login in ["a", "b", "c", "d"] {
                let seen = said.contains(&format!("login of {login}"));
                assert_eq!(
                    seen,
                    account == Some(login),
                    "{settings} {agent:?}: {login}: {said}"
                );
            }
        }
    }
}

/// A linked account whose login is a link again, as a manager of dotfiles lays them out, also through more links.
fn linked_logins(home: &Home) {
    home.write("secrets/c.json", "login of c\n");
    home.write("secrets/g.json", "login of g\n");
    fs::create_dir_all(home.path("dotfiles/claude-c")).unwrap();
    fs::create_dir_all(home.path("dotfiles/claude-g")).unwrap();
    let link = |target: &str, link: &str| {
        std::os::unix::fs::symlink(home.path(target), home.path(link)).unwrap()
    };
    link("secrets/c.json", "dotfiles/claude-c/.credentials.json");
    link(
        ".claude-accounts/../dotfiles/claude-c",
        ".claude-accounts/c",
    );
    link("secrets/g.json", "secrets/g-again.json");
    link(
        "secrets/g-again.json",
        "dotfiles/claude-g/.credentials.json",
    );
    link("dotfiles/claude-g", "dotfiles/g-again");
    link("dotfiles/g-again", ".claude-accounts/g");
}

/// Wherever a stage looks for them.
const LINKED: &str = "cat ~/.claude-accounts/c/.credentials.json ~/.claude-accounts/g/.credentials.json \
                      ~/dotfiles/*/.credentials.json ~/dotfiles/g-again/.credentials.json ~/secrets/* 2>/dev/null; \
                      cat ~/.claude/.credentials.json 2>/dev/null; true";

#[test]
fn no_check_or_agent_sees_a_login_behind_a_linked_account_and_a_linked_login() {
    let home = Home::new();
    for settings in ["claude_accounts: { order: [a, b] }\n", ""] {
        accounts(&home, settings);
        if settings.is_empty() {
            fs::remove_file(home.path(&format!("state/{SETTINGS}"))).unwrap();
        }
        if !home.path("secrets").exists() {
            linked_logins(&home);
        }
        if refused_on_macos(&home, settings) {
            continue;
        }
        let variables = home.variables();
        for (agent, account) in [
            (None, None),
            (Some(Codex), None),
            (Some(Mock), None),
            (Some(ClaudeCode), None),
            (Some(ClaudeCode), Some("a")),
        ] {
            if account.is_some() && settings.is_empty() {
                continue;
            }
            let boundary = home.on_account(agent, account, &variables).unwrap();
            let said = home.within(&boundary, &variables, &format!("{LOGINS}; {LINKED}"));
            assert!(said.contains(LOOKED), "{settings} {agent:?}: {said}");
            for login in ["c", "g"] {
                assert!(
                    !said.contains(&format!("login of {login}")),
                    "{settings} {agent:?}: {said}"
                );
            }
            assert_eq!(
                said.contains("login of a"),
                account.is_some(),
                "{agent:?}: {said}"
            );
            // The usual login is still that of Claude Code without an account, and only of it.
            let direct = agent == Some(ClaudeCode) && account.is_none();
            assert_eq!(
                said.contains("content of .claude/.credentials.json"),
                direct,
                "{settings} {agent:?}: {said}"
            );
        }
    }
}

/// The entry that is refused, its links, each a target and the link, and why.
type Refusal<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);

#[test]
fn accounts_that_cannot_be_examined_or_hidden_refuse_every_stage_before_it_begins() {
    let refusals: [Refusal; 5] = [
        // A linked account whose login leads to the stage's own.
        (
            "c",
            &[
                ("dotfiles/claude-c", ".claude-accounts/c"),
                (
                    ".claude/.credentials.json",
                    "dotfiles/claude-c/.credentials.json",
                ),
            ],
            "leads to a place that cannot be hidden",
        ),
        // A login that leads nowhere yet.
        (
            "c",
            &[
                ("dotfiles/claude-c", ".claude-accounts/c"),
                ("secrets/none.json", "dotfiles/claude-c/.credentials.json"),
            ],
            "cannot be examined",
        ),
        // Links that lead in circles.
        (
            "h",
            &[(".claude-accounts/h", ".claude-accounts/h")],
            "cannot be examined",
        ),
        (
            "",
            &[("secrets/none", ".claude-accounts")],
            "cannot be examined",
        ),
        (
            "",
            &[("", ".claude-accounts")],
            "leads to a place that cannot be hidden",
        ),
    ];
    // Configured or not.
    let settings = ["claude_accounts: { order: [a] }\n", "capacity: {}\n"];
    let refusals = refusals.iter().flat_map(|r| settings.map(|s| (*r, s)));
    for ((name, links, reason), settings) in refusals {
        let home = Home::new();
        fs::create_dir_all(home.path("dotfiles/claude-c")).unwrap();
        fs::create_dir_all(home.path("secrets")).unwrap();
        accounts(&home, settings);
        for (target, link) in links {
            if *link == ".claude-accounts" {
                fs::remove_dir_all(home.path(link)).ok();
            }
            std::os::unix::fs::symlink(home.path(target), home.path(link)).unwrap();
        }
        if refused_on_macos(&home, settings) {
            continue;
        }
        let shown = match name {
            "" => "`~/.claude-accounts`".to_string(),
            name => format!("`~/.claude-accounts/{name}`"),
        };
        for agent in [None, Some(Codex), Some(Mock), Some(ClaudeCode)] {
            let refused = home.on_account(agent, None, &home.variables());
            // The usual login is only the stage's own for Claude Code, and hidden from every other stage.
            if reason.contains("hidden") && name == "c" && agent != Some(ClaudeCode) {
                let boundary = refused.unwrap();
                let said = home.within(&boundary, &home.variables(), LINKED);
                assert!(
                    !said.contains("content of .claude/.credentials.json"),
                    "{agent:?}: {said}"
                );
                continue;
            }
            let refused = refused.unwrap_err();
            assert!(
                refused.contains(&format!("{shown} {reason}"))
                    && refused.contains("links are not supported"),
                "{links:?} {agent:?}: {refused}"
            );
            // It names no place outside, and nothing of what is there.
            for word in ["dotfiles", "secrets", ".claude/", "the home"] {
                assert!(!refused.contains(word), "{links:?} {agent:?}: {refused}");
            }
        }
    }
}

#[test]
fn link_out_of_the_accounts_that_cannot_be_hidden_refuses_every_stage() {
    // The links are there configured or not.
    let settings = ["claude_accounts: { order: [a] }\n", ""];
    let targets = ["", "state", ".claude"];
    let cases = targets.iter().flat_map(|t| settings.map(|s| (*t, s)));
    for (target, settings) in cases {
        let home = Home::new();
        accounts(&home, settings);
        if settings.is_empty() {
            fs::remove_file(home.path(&format!("state/{SETTINGS}"))).unwrap();
        }
        std::os::unix::fs::symlink(home.path(target), home.path(".claude-accounts/e")).unwrap();
        if refused_on_macos(&home, settings) {
            continue;
        }
        for agent in [None, Some(Codex), Some(ClaudeCode)] {
            let refused = home.on_account(agent, None, &home.variables());
            // The usual login directory is only the stage's own for Claude Code.
            if target == ".claude" && agent != Some(ClaudeCode) {
                assert!(refused.is_ok(), "{target} {agent:?}");
                continue;
            }
            let refused = refused.unwrap_err();
            assert!(
                refused.contains("`~/.claude-accounts/e` leads to")
                    && refused.contains("links are not supported"),
                "{target} {agent:?}: {refused}"
            );
        }
    }
}

/// `bwrap` can only cover what is there, so without the place of all accounts its rules are those of before. Those of
/// `sandbox-exec` are about paths, so they always name it, and also hide what appears there later.
#[test]
fn place_of_the_accounts_is_hidden_as_soon_as_the_system_can() {
    let home = Home::new();
    let variables = home.variables();
    let named = |boundary: &Boundary| {
        let mut words = boundary.prefix.iter();
        words.any(|word| word.contains(".claude-accounts"))
    };
    let unseen = |boundary: &Boundary| {
        let said = home.within(boundary, &variables, LOGINS);
        assert!(
            said.contains(LOOKED) && !said.contains("login of"),
            "{said}"
        );
    };
    for agent in [None, Some(ClaudeCode), Some(Codex)] {
        let before = home.boundary(agent, &variables).unwrap();
        let macos = cfg!(target_os = "macos");
        assert_eq!(named(&before), macos, "{agent:?}: {:?}", before.prefix);
        accounts(&home, "");
        if macos {
            unseen(&before);
        }
        let boundary = home.boundary(agent, &variables).unwrap();
        assert!(named(&boundary), "{agent:?}: {:?}", boundary.prefix);
        unseen(&boundary);
        fs::remove_dir_all(home.path(".claude-accounts")).unwrap();
    }
}
