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
