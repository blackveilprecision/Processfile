mod report;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use processfile::accounts;
use processfile::config;
use processfile::diagnostics;
use processfile::engine::{Action, Event, Refused, Run, Status};
use processfile::executor;
use processfile::git::{self, Definition, Failure, Git};
use processfile::model::{Digest, Severity, Stage};
use processfile::runtime;
use processfile::settings::{SETTINGS, Settings};
use processfile::store::{Delivery, Error, FeedbackKind, Store};
use processfile::supervisor;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

/// Development Process as Code
#[derive(Parser)]
#[command(
    version,
    after_help = "Exit codes: 0 completed or successful, 1 internal error, 2 usage or configuration \
    error, 10 paused, 11 waiting for a person, 12 stopped"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the process definition of the repository in the current directory
    Validate {
        /// Check the files as they are on disk, instead of those that are committed at the target
        #[arg(long, conflicts_with = "target")]
        worktree: bool,
        /// The target branch, if it is not the one that is checked out
        #[arg(long)]
        target: Option<String>,
        /// Print the resolved definition with all defaults
        #[arg(long)]
        json: bool,
    },
    /// Start a run, and work on it until it completes, pauses or needs a person
    Run {
        /// The file that describes the task
        #[arg(long)]
        input: PathBuf,
        /// The target branch, if it is not the one that is checked out
        #[arg(long)]
        target: Option<String>,
        /// Stop before the first attempt to allow advance authorization
        #[arg(long)]
        reserve: bool,
    },
    /// Bind the machine settings entry before the first attempt
    Authorize { run: String },
    /// Show where runs stand, and which commands are possible now
    Status {
        /// Show only this run
        run: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show everything that is recorded about a run
    Inspect {
        run: String,
        #[arg(long)]
        json: bool,
    },
    /// Show what a run achieved, and what it took
    Report { run: String },
    /// Measure runs and compare groups of exports
    Metrics {
        #[arg(conflicts_with_all=["from","baseline"])]
        run: Option<String>,
        /// Read an export instead of local runs (repeatable)
        #[arg(long, value_name = "FILE")]
        from: Vec<PathBuf>,
        /// Compare against this export (repeatable)
        #[arg(long, value_name = "FILE")]
        baseline: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Continue a run that is paused, or that no process works on
    Resume {
        run: String,
        /// Take a person's word that this process group has nothing to do with the run. Nothing in it is stopped
        #[arg(long, value_name = "GROUP")]
        ignore_group: Option<u32>,
    },
    /// Decide what a run waits for, and continue it
    Decide {
        run: String,
        action: Choice,
        /// What the decision is about, as `status` shows it. It is refused if anything has changed since
        #[arg(long = "for")]
        point: String,
        /// Approve or ask for a correction (fix) in the user's place, as this delegate in the settings of the machine
        #[arg(long = "as", value_name = "DELEGATE")]
        delegate: Option<String>,
        /// The stage to repeat
        #[arg(long)]
        stage: Option<String>,
        /// What to do differently, for `fix`, `replan` and `repeat`
        #[arg(long)]
        message: Option<String>,
    },
    /// Review provisional decisions and record feedback
    Decisions {
        #[command(subcommand)]
        command: DecisionCommand,
    },
    /// Keep track of defects that were found after the merge
    Defect {
        #[command(subcommand)]
        command: DefectCommand,
    },
    /// Manage the Claude accounts that the settings of this machine name
    Accounts {
        #[command(subcommand)]
        command: AccountsCommand,
    },
    #[command(name = supervisor::COMMAND, hide = true)]
    Supervise { directory: PathBuf },
    #[command(name = supervisor::LAUNCH, hide = true)]
    Launch { directory: PathBuf },
    #[command(name = supervisor::WITHIN, hide = true)]
    Within {
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(trailing_var_arg = true)]
        command: Vec<String>,
    },
    /// The controller of the disposable fixture of F1 (`processfile::disposable`).
    #[cfg(feature = "faults")]
    #[command(name = "__disposable", hide = true)]
    Disposable {
        root: PathBuf,
        /// What sets up the boundary instead of the usual program. It has to be in the `bin` of the root.
        #[arg(long)]
        boundary: Option<PathBuf>,
        /// Collect the job that an earlier controller launched. Nothing is launched
        #[arg(long)]
        collect: bool,
    },
    #[command(name = runtime::COMMAND, hide = true)]
    Mock {
        script: PathBuf,
        output: PathBuf,
        stage: String,
        turn: usize,
    },
}

#[derive(Subcommand)]
enum DecisionCommand {
    /// Show provisional decisions of one run or all runs
    List {
        run: Option<String>,
        /// Include superseded, settled and routine decisions
        #[arg(long)]
        all: bool,
        /// Include every decision and its feedback
        #[arg(long)]
        json: bool,
    },
    /// Record a person's feedback without changing the run
    Feedback {
        run: String,
        number: u32,
        kind: FeedbackKind,
        #[arg(long)]
        message: Option<String>,
    },
}

#[derive(Subcommand)]
enum DefectCommand {
    /// Correct the message or severity of a recorded defect
    Update {
        run: String,
        number: u32,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        severity: Option<Severity>,
    },
    /// Show defects by run (newest first), then by defect number
    List {
        run: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Record a defect in what a run has merged. This changes nothing else
    Add {
        run: String,
        /// What is wrong
        #[arg(long)]
        message: String,
        /// How severe it is. Without this, it is recorded as unspecified
        #[arg(long)]
        severity: Option<Severity>,
    },
}

#[derive(Subcommand)]
enum AccountsCommand {
    /// Forget the usage hold of an account, so that the next turn may use it. No run continues by itself
    Release { alias: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Choice {
    Approve,
    Fix,
    Replan,
    Repeat,
    Retry,
    Merged,
    NotMerged,
    Cancel,
}

/// The exit codes of the brief. Internal errors have code 1, like a panic.
const FAILED: u8 = 1;
const INVALID: u8 = 2;
const PAUSED: u8 = 10;
const AWAITING: u8 = 11;
const STOPPED: u8 = 12;

/// Something the caller has to correct.
struct Invalid(String);

enum Trouble {
    Invalid(String),
    Internal(Failure),
}

impl From<Invalid> for Trouble {
    fn from(Invalid(message): Invalid) -> Self {
        Self::Invalid(message)
    }
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        Self::Internal(failure)
    }
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        match error {
            Error::NoSuchRun(_)
            | Error::NoSuchDecision(..)
            | Error::SameFeedback(..)
            | Error::NoSuchDefect(..)
            | Error::Unchanged(..)
            | Error::NotMerged(_)
            | Error::OtherRules { .. }
            | Error::Unsupported(_) => Self::Invalid(error.to_string()),
            error => Self::Internal(error.into()),
        }
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into())
        .collect();
    let command = match Cli::try_parse() {
        Ok(cli) => cli.command,
        Err(error) => {
            observe(&arguments, Some(format!("{:?}", error.kind())), None);
            error.exit()
        }
    };
    let internal = matches!(
        command,
        Command::Supervise { .. }
            | Command::Launch { .. }
            | Command::Within { .. }
            | Command::Mock { .. }
    ) || disposable(&command);
    let code = match execute(command) {
        Ok(code) => code,
        Err(Trouble::Invalid(message)) => {
            eprintln!("{message}");
            INVALID
        }
        Err(Trouble::Internal(failure)) => {
            eprintln!("error: {failure}");
            FAILED
        }
    };
    if !internal {
        observe(&arguments, None, Some(code));
    }
    ExitCode::from(code)
}

/// Whether it is the controller of the disposable fixture, which is internal as well.
fn disposable(command: &Command) -> bool {
    #[cfg(feature = "faults")]
    if let Command::Disposable { .. } = command {
        return true;
    }
    let _ = command;
    false
}

/// For later improvement of the command line. Whether it works makes no difference to the command.
fn observe(arguments: &[String], failure: Option<String>, code: Option<u8>) {
    if let Ok(home) = home() {
        let usage = diagnostics::usage(&Cli::command(), arguments);
        diagnostics::record(&home, usage, failure, code);
    }
}

fn execute(command: Command) -> Result<u8, Trouble> {
    match command {
        Command::Validate {
            worktree,
            target,
            json,
        } => validate(worktree, target.as_deref(), json),
        Command::Run {
            input,
            target,
            reserve,
        } => run(&input, target.as_deref(), reserve),
        Command::Authorize { run } => authorize(&run),
        Command::Status { run, json } => status(run.as_deref(), json),
        Command::Inspect { run, json } => {
            let home = home()?;
            let store = Store::open(&home)?;
            let mut out = report::stdout();
            report::inspect(&mut out, &store, &home, &run, json)?;
            out.flush()?;
            Ok(0)
        }
        Command::Metrics {
            run,
            from,
            baseline,
            json,
        } => report::metrics::execute(run.as_deref(), &from, &baseline, json),
        Command::Report { run } => {
            let home = home()?;
            let store = Store::open(&home)?;
            let mut out = report::stdout();
            report::one_run(&mut out, &store, &home, &run)?;
            out.flush()?;
            Ok(0)
        }
        Command::Resume { run, ignore_group } => resume(&run, ignore_group),
        Command::Decide {
            run,
            action,
            point,
            delegate,
            stage,
            message,
        } => decide(&run, choice(action, stage, message)?, &point, delegate),
        Command::Decisions { command } => match command {
            DecisionCommand::List { run, all, json } => {
                let (rows, unreadable) = list_runs(run, |store, state| {
                    let feedback = store.feedback(state.id())?;
                    Ok(report::decisions::rows(state, feedback))
                })?;
                let mut out = report::stdout();
                report::decisions::list(&mut out, rows, &unreadable, all, json)?;
                out.flush()?;
                Ok(0)
            }
            DecisionCommand::Feedback {
                run,
                number,
                kind,
                message,
            } => feedback(&run, number, kind, message.as_deref()),
        },
        Command::Defect { command } => match command {
            DefectCommand::Add {
                run,
                message,
                severity,
            } => add_defect(&run, &message, severity),
            DefectCommand::Update {
                run,
                number,
                message,
                severity,
            } => update_defect(&run, number, message.as_deref(), severity),
            DefectCommand::List { run, json } => list_defects(run, json),
        },
        Command::Accounts {
            command: AccountsCommand::Release { alias },
        } => release_account(&alias),
        Command::Supervise { directory } => {
            supervisor::supervise(&directory)?;
            Ok(0)
        }
        Command::Launch { directory } => {
            supervisor::become_command(&directory)?;
            Ok(FAILED)
        }
        Command::Within {
            input,
            output,
            command,
        } => {
            supervisor::within(&command, input.as_deref(), output.as_deref())?;
            Ok(0)
        }
        #[cfg(feature = "faults")]
        Command::Disposable {
            root,
            boundary,
            collect,
        } => {
            processfile::disposable::control(&root, boundary.as_deref(), collect)?;
            Ok(0)
        }
        Command::Mock {
            script,
            output,
            stage,
            turn,
        } => {
            let code = runtime::mock(&script, &output, &stage, turn)?;
            Ok(u8::try_from(code).unwrap_or(FAILED))
        }
    }
}

/// Where all state is, outside of every repository.
fn home() -> Result<PathBuf, Invalid> {
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    // The same place on every platform. Many build tools fail in the path that macOS recommends, because of its space.
    let home = variable("PROCESSFILE_HOME")
        .map(PathBuf::from)
        .or_else(|| variable("XDG_STATE_HOME").map(|p| PathBuf::from(p).join("processfile")))
        .or_else(|| variable("HOME").map(|p| PathBuf::from(p).join(".local/state/processfile")));
    let home = home.ok_or_else(|| Invalid("set PROCESSFILE_HOME to a directory".into()))?;
    std::path::absolute(home).map_err(|e| Invalid(e.to_string()))
}

/// Agents and checks may look, but not steer the process that they are part of.
fn outside_of_stages() -> Result<(), Invalid> {
    match std::env::var_os(executor::RUN) {
        Some(_) => Err(Invalid(
            "refused: this command was given from inside a stage of a run".into(),
        )),
        None => Ok(()),
    }
}

fn definition(target: Option<&str>) -> Result<(Git, Definition), Trouble> {
    let git = Git::at(".");
    let directory = git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    let directory = directory.map_err(|e| Invalid(e.to_string()))?;
    let found = git::definition(&git, target);
    Ok((Git::at(directory), found.map_err(explain)?))
}

fn explain(problems: Vec<config::Problem>) -> Invalid {
    let mut lines: Vec<_> = problems.iter().map(|p| p.to_string()).collect();
    lines.push(format!("{} is not valid.", config::FILE));
    Invalid(lines.join("\n"))
}

fn validate(worktree: bool, target: Option<&str>, json: bool) -> Result<u8, Trouble> {
    let found = if worktree {
        git::working_definition(Path::new(".")).map_err(explain)?
    } else {
        definition(target)?.1
    };
    let Definition {
        snapshot,
        config,
        base,
    } = found;
    if json {
        let files: Vec<_> = snapshot.files().keys().collect();
        let output = serde_json::json!({
            "snapshot": snapshot.id(),
            "commit": base,
            "files": files,
            "process": config,
        });
        println!("{output:#}");
        return Ok(0);
    }
    match &base {
        Some(_) => println!("{} on `{}` is valid.", config::FILE, config.target),
        None => println!("{} in the working copy is valid.", config::FILE),
    }
    if let Some(base) = &base {
        println!("Commit:   {base}");
    }
    println!("Snapshot: {}", snapshot.id().as_str());
    if !config.checks.values().any(|check| check.required) {
        println!("Note: no check is required, so a person has to approve every merge.");
    }
    Ok(0)
}

fn run(input: &Path, target: Option<&str>, reserve: bool) -> Result<u8, Trouble> {
    outside_of_stages()?;
    let mut task = String::new();
    let read = std::fs::File::open(input).and_then(|file| {
        let limit = config::MAX_BYTES as u64 + 1;
        file.take(limit).read_to_string(&mut task)
    });
    read.map_err(|e| Invalid(format!("{}: {e}", input.display())))?;
    if task.trim().is_empty() || task.len() > config::MAX_BYTES {
        let message = format!("{}: the task is empty or too large", input.display());
        return Err(Invalid(message).into());
    }
    let (git, definition) = definition(target)?;
    let process = executor::usable(&git, &definition).map_err(Invalid)?;
    let repository = git.directory().to_string_lossy();
    let home = home()?;
    executor::confinable(&git, &home).map_err(Invalid)?;
    executor::startable(&git, &home, &definition.config).map_err(Invalid)?;
    let focused_rechecks = processfile::settings::Settings::read(&home)
        .map_err(Invalid)?
        .focused_rechecks;
    let mut store = Store::open(&home)?;
    store.save_snapshot(&definition.snapshot)?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let unique = Digest::of(&(now.unwrap_or_default().as_nanos(), std::process::id()));
    let id = unique.as_str()[..8].to_string();
    let hold = executor::hold(&home, &id)?.ok_or_else(|| Error::RunExists(id.clone()))?;
    println!(
        "Run {id} on `{}` at {}",
        definition.config.target, process.base
    );
    store.create(&id, &task, process, Some(&repository), focused_rechecks)?;
    if focused_rechecks {
        println!("Focused rechecks: on (recorded for this run)");
    }
    if reserve {
        println!(
            "Reserved. Set authorizations in settings.yaml and use processfile authorize {id} before processfile resume {id}."
        );
        return Ok(0);
    }
    proceed(&mut store, &home, &id, hold, None)
}

/// Works on the run, and then says where it stands.
fn proceed(
    store: &mut Store,
    home: &Path,
    run: &str,
    hold: executor::Hold,
    ignored: Option<u32>,
) -> Result<u8, Trouble> {
    let mut report = |line: &str| println!("  {line}");
    let state = executor::work(store, home, run, &mut report, &hold, ignored)?;
    // From here on, others may work on it.
    drop(hold);
    let mut out = report::stdout();
    report::status(&mut out, store, home, &state)?;
    out.flush()?;
    Ok(code(&state))
}

fn code(run: &Run) -> u8 {
    match run.status() {
        Status::Completed => 0,
        Status::AwaitingHuman(_) => AWAITING,
        Status::Stopped => STOPPED,
        // A run that nobody can continue at the moment is as good as paused.
        Status::Paused { .. } | Status::Running => PAUSED,
    }
}

fn status(run: Option<&str>, json: bool) -> Result<u8, Trouble> {
    let home = home()?;
    let store = Store::open(&home)?;
    let mut runs = Vec::new();
    match run {
        Some(run) => runs.push(store.load(run)?),
        None => {
            for (id, _) in store.runs()? {
                match store.load(&id) {
                    Ok(run) => runs.push(run),
                    Err(e) => eprintln!("{id}: {e}"),
                }
            }
        }
    }
    let mut out = report::stdout();
    if json {
        let mut output = Vec::new();
        for run in &runs {
            output.push(report::status_json(&store, &home, run)?);
        }
        match run {
            Some(_) => writeln!(out, "{:#}", output.remove(0))?,
            None => writeln!(out, "{:#}", serde_json::Value::from(output))?,
        }
    } else {
        for run in &runs {
            report::status(&mut out, &store, &home, run)?;
        }
    }
    out.flush()?;
    Ok(0)
}

fn busy(run: &str) -> Invalid {
    Invalid(format!("another process works on run {run}"))
}

fn authorize(id: &str) -> Result<u8, Trouble> {
    outside_of_stages()?;
    let home = home()?;
    let mut store = Store::open(&home)?;
    store.load(id)?;
    let _hold = executor::hold(&home, id)?.ok_or_else(|| busy(id))?;
    let epoch = store.take_over(id)?;
    let settings = processfile::settings::Settings::read(&home).map_err(Invalid)?;
    let entry = settings.authorization(id).map_err(Invalid)?;
    store
        .apply(&Delivery {
            run: id.into(),
            id: format!("{id}/authorized/{}", Digest::of(entry).as_str()),
            epoch: Some(epoch),
            event: Event::Authorized(Box::new(entry.clone())),
            output: None,
        })
        .map_err(|error| match error {
            Error::Refused(_) => {
                Invalid("authorization must be bound once, before the first attempt".into()).into()
            }
            other => not_granted(other),
        })?;
    println!(
        "Bound tree {} for {}. See processfile status {id}.",
        entry.tree, entry.delegate
    );
    Ok(0)
}

fn resume(id: &str, ignored: Option<u32>) -> Result<u8, Trouble> {
    outside_of_stages()?;
    let home = home()?;
    let mut store = Store::open(&home)?;
    store.load(id)?;
    let hold = executor::hold(&home, id)?.ok_or_else(|| busy(id))?;
    // Another process may have brought it further until just now.
    let run = store.load(id)?;
    if matches!(run.status(), Status::Paused { .. }) {
        let at = run.decision_point();
        let epoch = store.take_over(id)?;
        store.apply(&Delivery {
            run: id.into(),
            id: format!("{id}/{}/resume", at.id()),
            epoch: Some(epoch),
            event: Event::Resumed { at },
            output: None,
        })?;
    }
    proceed(&mut store, &home, id, hold, ignored)
}

fn choice(
    action: Choice,
    stage: Option<String>,
    message: Option<String>,
) -> Result<Action, Invalid> {
    let invalid = |text: &str| Err(Invalid(text.into()));
    let message = message.filter(|m| !m.trim().is_empty());
    let stage = match stage {
        None => None,
        Some(name) => match Stage::ORDER.into_iter().find(|s| s.name() == name) {
            Some(stage) => Some(stage),
            None => return invalid("--stage: there is no such stage"),
        },
    };
    Ok(match (action, stage, message) {
        (Choice::Repeat, Some(stage), Some(message)) => Action::Repeat(stage, message),
        (Choice::Repeat, ..) => return invalid("`repeat` needs --stage and --message"),
        (_, Some(_), _) => return invalid("only `repeat` has a --stage"),
        (Choice::Fix, _, Some(message)) => Action::Fix(message),
        (Choice::Replan, _, Some(message)) => Action::Replan(message),
        (Choice::Fix | Choice::Replan, ..) => return invalid("this action needs a --message"),
        (_, _, Some(_)) => return invalid("only `fix`, `replan` and `repeat` have a --message"),
        (Choice::Approve, ..) => Action::Approve,
        (Choice::Retry, ..) => Action::Retry,
        (Choice::Merged, ..) => Action::Merged(true),
        (Choice::NotMerged, ..) => Action::Merged(false),
        (Choice::Cancel, ..) => Action::Cancel,
    })
}

/// It is up to the user what the settings say, so what is wrong with them is no internal error.
fn not_granted(error: Error) -> Trouble {
    match error {
        Error::NotAuthorized(_) | Error::NotGranted(..) | Error::Settings(_) => {
            Invalid(format!("refused: {error}")).into()
        }
        error => error.into(),
    }
}

fn decide(id: &str, action: Action, point: &str, delegate: Option<String>) -> Result<u8, Trouble> {
    outside_of_stages()?;
    let home = home()?;
    let mut store = Store::open(&home)?;
    let run = store.load(id)?;
    let at = run.decision_point();
    let key = Digest::of(&action);
    let (current, event) = match delegate {
        None => (at.id(), Event::Decided { at, action }),
        Some(name)
            if action == Action::Approve
                && run.awaits_trusted_approval()
                && run.authorization().is_some_and(|a| a.delegate == name) =>
        {
            store
                .authorized_approval(&run)
                .map_err(|error| match error {
                    Error::Refused(_) => {
                        Invalid("refused: only a person can approve this merge".into()).into()
                    }
                    other => not_granted(other),
                })?
        }
        Some(name) => {
            use processfile::settings::Permission;
            let permission = match action {
                Action::Approve => Permission::Approve,
                Action::Fix(_) => Permission::Fix,
                _ => return Err(Invalid("a delegate can only `approve` or `fix`".into()).into()),
            };
            let grants = store.grants(&run).map_err(not_granted)?;
            let grant = grants
                .into_iter()
                .find(|g| g.delegate == name && g.may.contains(&permission));
            let grant = grant
                .ok_or(Error::NotGranted(name, permission))
                .map_err(not_granted)?;
            let current = at.id_for(&grant);
            let event = match action {
                Action::Fix(message) => Event::DelegatedFix {
                    at: Box::new(at),
                    grant,
                    message,
                },
                Action::Approve => Event::Delegated {
                    at: Box::new(at),
                    grant,
                },
                _ => unreachable!(),
            };
            (current, event)
        }
    };
    // This says more than that no command for it is shown.
    if run.clone().apply(id, event.clone()) == Err(Refused::OnlyByPerson) {
        let message = if matches!(event, Event::DelegatedFix { .. }) {
            "refused: only a person can decide about this merge under this grant, because of what `status` says"
        } else {
            "refused: only a person can approve this merge under this grant, because of what `status` says"
        };
        return Err(Invalid(message.into()).into());
    }
    if current != point {
        let message = format!(
            "refused: `{point}` is not what run {id} waits for now. See `processfile status {id}`"
        );
        return Err(Invalid(message).into());
    }
    let delivery = Delivery {
        run: id.into(),
        id: format!("{id}/{point}/{}", &key.as_str()[..12]),
        epoch: None,
        event,
        output: None,
    };
    match store.apply(&delivery) {
        Ok(_) => {}
        Err(Error::Refused(Refused::NotApplicable))
            if matches!(delivery.event, Event::DelegatedFix { .. }) =>
        {
            return Err(Invalid(format!("refused: a delegate can ask for a correction only while run {id} waits for the approval of its merge")).into());
        }
        Err(Error::Refused(why)) => {
            return Err(Invalid(format!("refused: {why:?}. See `processfile status {id}`")).into());
        }
        Err(e) => return Err(not_granted(e)),
    }
    match executor::hold(&home, id)? {
        Some(hold) => proceed(&mut store, &home, id, hold, None),
        None => {
            println!("Recorded. The process that works on run {id} goes on from there.");
            Ok(0)
        }
    }
}

fn add_defect(run: &str, message: &str, severity: Option<Severity>) -> Result<u8, Trouble> {
    outside_of_stages()?;
    if message.trim().is_empty() {
        return Err(Invalid("--message: say what is wrong".into()).into());
    }
    let defect = Store::open(&home()?)?.add_defect(run, message, severity)?;
    println!(
        "Defect {} of run {run} is recorded, which was merged as {}. See `processfile inspect {run}`",
        defect.number, defect.merge_commit
    );
    Ok(0)
}

fn release_account(alias: &str) -> Result<u8, Trouble> {
    outside_of_stages()?;
    let home = home()?;
    let accounts = Settings::read(&home).map_err(Invalid)?.claude_accounts;
    if !accounts.is_some_and(|accounts| accounts.order.iter().any(|name| name == alias)) {
        let message = format!("`{alias}` is not among the claude_accounts in {SETTINGS}");
        return Err(Invalid(message).into());
    }
    accounts::release(&home, alias)?;
    println!(
        "Claude account `{alias}` may be used again. No run continues by itself: `processfile resume <run>` one that waits"
    );
    Ok(0)
}

fn update_defect(
    run: &str,
    number: u32,
    message: Option<&str>,
    severity: Option<Severity>,
) -> Result<u8, Trouble> {
    outside_of_stages()?;
    if message.is_some_and(|m| m.trim().is_empty()) {
        return Err(Invalid("--message: say what is wrong".into()).into());
    }
    if message.is_none() && severity.is_none() {
        return Err(Invalid("give --message, --severity or both".into()).into());
    }
    let home = home()?;
    Store::open_read_only(&home)?
        .ok_or_else(|| Error::NoSuchRun(run.into()))?
        .check_correction(run, number, message, severity)?;
    Store::open(&home)?.correct_defect(run, number, message, severity)?;
    println!("Defect {number} of run {run} is corrected. See `processfile defect list {run}`");
    Ok(0)
}

fn list_defects(run: Option<String>, json: bool) -> Result<u8, Trouble> {
    let (defects, unreadable) = list_runs(run, |store, state| store.defects(state.id()))?;
    let mut out = report::stdout();
    report::defect_list(&mut out, &defects, &unreadable, json)?;
    out.flush()?;
    Ok(0)
}

fn feedback(
    run: &str,
    number: u32,
    kind: FeedbackKind,
    message: Option<&str>,
) -> Result<u8, Trouble> {
    outside_of_stages()?;
    if message.is_some_and(|m| m.trim().is_empty()) {
        return Err(Invalid("--message cannot be blank".into()).into());
    }
    if message.is_none() && kind.needs_message() {
        return Err(Invalid("this kind of feedback requires --message".into()).into());
    }
    let home = home()?;
    Store::open_read_only(&home)?
        .ok_or_else(|| Error::NoSuchRun(run.into()))?
        .check_feedback(run, number, kind, message)?;
    Store::open(&home)?.add_feedback(run, number, kind, message)?;
    writeln!(
        report::stdout(),
        "Feedback recorded on decision {number} of run {run}."
    )?;
    Ok(0)
}

fn list_runs<T>(
    run: Option<String>,
    read: impl Fn(&Store, Run) -> Result<Vec<T>, Error>,
) -> Result<(Vec<T>, Vec<String>), Trouble> {
    let mut result = vec![];
    let mut unreadable = vec![];
    if let Some(store) = Store::open_read_only(&home()?)? {
        let ids = match &run {
            Some(id) => vec![id.clone()],
            None => store.run_ids()?,
        };
        for id in ids {
            match store.load(&id).and_then(|state| read(&store, state)) {
                Ok(rows) => result.extend(rows),
                Err(e) if run.is_none() => {
                    eprintln!("{id}: {e}");
                    unreadable.push(id)
                }
                Err(e @ Error::NoSuchRun(_)) => return Err(e.into()),
                Err(e @ Error::Unsupported(_)) => {
                    return Err(Trouble::Invalid(format!("{id}: {e}")));
                }
                Err(e) => return Err(Trouble::Internal(format!("{id}: {e}").into())),
            }
        }
    } else if let Some(id) = run {
        return Err(Error::NoSuchRun(id).into());
    }
    Ok((result, unreadable))
}
