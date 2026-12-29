//! Running one command outside the engine (§5).
//!
//! The supervisor is a separate process that outlives the engine. Everything that is known about an execution is in its
//! directory, so that any later engine can continue where an earlier one was cut off:
//!
//! - `request.json` was written before anything was launched.
//! - `lock` is held by the supervisor as long as it lives.
//! - `child` is created by the one supervisor that may start the command, or by an engine that rules out that one still
//!   does. It then says which process group the command has.
//! - `stop` asks the supervisor to end the command.
//! - `within` says how far the command came: that its boundary (§6) stands, and then how it ended. The process that writes it
//!   is inside, where the file cannot be opened, and has it as its input.
//! - `exit.json` is written last, when nothing of the command is left.

use crate::accounts;
use crate::artifact::{Ending, Execution, Log};
use crate::boundary::{self, Boundary};
use crate::fault;
use crate::git::{Failure, without_redirections};
use crate::model::Digest;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// The hidden command of this program that supervises.
pub const COMMAND: &str = "__supervise";
/// The hidden command that becomes the supervised one.
pub const LAUNCH: &str = "__launch";
/// The hidden command that starts the supervised one within its boundary.
pub const WITHIN: &str = "__within";

/// How much of a log is kept from its beginning, and as much again from its end.
const LOG_PART: usize = 4 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(50);
/// How often to ask whether the outcome is still wanted.
const QUESTION: Duration = Duration::from_millis(250);
/// How often to look for new processes of the command, where the kernel does not keep them together.
const LOOK: Duration = Duration::from_millis(200);
/// How long to wait for processes that were killed, or that nobody can identify.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    /// The role or the check, and what to show for the command.
    pub name: String,
    pub shown: String,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub directory: PathBuf,
    pub environment: BTreeMap<String, String>,
    pub seconds: u32,
    /// The file that is the input of the command. Otherwise it has none.
    #[serde(default)]
    pub input: Option<PathBuf>,
    /// The file that gets everything the command prints. It is written from within the boundary. Otherwise a log does, which
    /// may leave out the middle.
    #[serde(default)]
    pub output: Option<PathBuf>,
    /// What sets up the boundary. Without it, nothing starts.
    #[serde(default)]
    pub boundary: Vec<String>,
    /// Variables that the command does not get.
    #[serde(default)]
    pub withheld: BTreeSet<String>,
    /// Only for disposable fixtures: this program itself signals nothing (see `observing`). A supervisor that exits at the
    /// limit can still end a job whose boundary dies with its parent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub observe_only: bool,
}

impl Request {
    /// Whether this execution is only observed. Without the feature `faults`, the field has no effect.
    fn observing(&self) -> bool {
        cfg!(feature = "faults") && self.observe_only
    }

    pub fn confine(&mut self, boundary: Boundary) {
        self.boundary = boundary.prefix;
        self.withheld = boundary.withheld;
        self.environment.extend(boundary.environment);
    }
}

/// How far a command came.
#[derive(Debug, Serialize, Deserialize)]
enum Within {
    /// The boundary stands. Nothing is known about the command yet.
    Began,
    /// There is no such command, or no boundary.
    NotStarted(String),
    /// Its exit code, unless a signal ended it.
    Ended(Option<i32>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Exit {
    Forestalled,
    NeverBegan,
    NotStarted(String),
    Ended {
        code: Option<i32>,
        ending: Ending,
        milliseconds: u64,
        stdout: Captured,
        stderr: Captured,
    },
}

/// What the file of a log does not show.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Captured {
    omitted: u64,
    open: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Launched {
    supervisor: u32,
    group: u32,
    /// When the first process of the group was started. Together with its number, that identifies it.
    started: Option<String>,
    /// Which start of the computer that was.
    boot: Option<String>,
}

/// Something may still run that belongs to an execution, and cannot be stopped or identified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Occupied {
    pub group: u32,
}

impl fmt::Display for Occupied {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let group = self.group;
        write!(
            f,
            "process group {group} still has processes. Either they cannot be stopped, or it cannot be shown that they \
             belong to this attempt, and they were left alone. Until they have ended, the workspace is not used or \
             removed. Look at them with `ps -A -o pgid,pid,lstart,command`. `resume` continues when they are gone, or \
             with `--ignore-group {group}` if they have nothing to do with the run"
        )
    }
}

impl std::error::Error for Occupied {}

/// What came of an execution.
#[derive(Debug)]
pub enum Outcome {
    Forestalled,
    /// An engine or a supervisor was cut off before the command began. Now it never will.
    NeverBegan,
    /// The command cannot be started, for this reason.
    NotStarted(String),
    Ran(Execution),
}

/// Whether the engine that waits still has a reason to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Wanted,
    /// A person has cancelled the run.
    Cancelled,
}

/// What the directory of an execution shows, without knowing who launched it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Progress {
    NotLaunched,
    Executing,
    /// The exit record is there. The outcome can be collected.
    Ended,
    /// It was launched, or was about to be, and nobody watches it. Its processes may still run.
    Unclear,
}

pub fn progress(directory: &Path) -> Progress {
    if !directory.join("request.json").exists() {
        return Progress::NotLaunched;
    }
    let locked = File::open(directory.join("lock"))
        .is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)));
    if locked {
        Progress::Executing
    } else if directory.join("exit.json").exists() {
        Progress::Ended
    } else {
        Progress::Unclear
    }
}

/// Whether the place of a launch was created, by a gate that decides at that moment (§5).
#[derive(Debug)]
pub enum Gated {
    /// Nothing was created, and nothing is launched.
    Refused,
    /// It was, and the request is written before this lock is given up.
    Created(File),
    /// An earlier process created it.
    Exists,
}

/// Runs the command to its end, or waits for the end of what an earlier engine launched for it. A command is only ever
/// launched once: by whoever creates its directory.
///
/// A failure means that something may still run, and `Occupied` that this is all that is known. `standing` is asked again and
/// again, and its failure is passed on without touching the command. `ignored` is a process group that has nothing to do with
/// the run, according to a person.
pub fn run(
    directory: &Path,
    request: &Request,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    ignored: Option<u32>,
    recovered: &mut Vec<String>,
) -> Result<Outcome, Failure> {
    match fs::create_dir(directory) {
        Ok(()) => begin(directory, request, standing, None)?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => collected(request, recovered),
        Err(e) => return Err(e.into()),
    }
    collect(directory, request, standing, ignored, recovered)
}

/// The same, but the gate creates the directory, or refuses to.
pub fn run_gated(
    directory: &Path,
    request: &Request,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    ignored: Option<u32>,
    recovered: &mut Vec<String>,
    gate: &dyn Fn(&Path) -> Result<Gated, Failure>,
) -> Result<Outcome, Failure> {
    match gate(directory)? {
        Gated::Refused => return Ok(Outcome::Forestalled),
        Gated::Created(lock) => begin(directory, request, standing, Some(lock))?,
        Gated::Exists => collected(request, recovered),
    }
    collect(directory, request, standing, ignored, recovered)
}

fn collected(request: &Request, recovered: &mut Vec<String>) {
    recovered.push(format!(
        "collected `{}`, which an earlier process had launched",
        request.name
    ));
}

/// Launches the supervisor in the new directory, and waits for it. A lock that the creator holds is given up once the request
/// is written.
fn begin(
    directory: &Path,
    request: &Request,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    lock: Option<File>,
) -> Result<(), Failure> {
    fault::point("execution-created");
    write_whole(&directory.join("request.json"), request)?;
    drop(lock);
    let mut supervisor = Command::new(std::env::current_exe()?)
        .arg(COMMAND)
        .arg(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(directory.join("supervisor.log"))?)
        // Interrupting the engine from the terminal does not reach it.
        .process_group(0)
        .spawn()?;
    fault::point("execution-launched");
    wait(directory, standing, || Ok(supervisor.try_wait()?.is_some()))
}

/// Waits until nothing of the command runs any more, and says what came of it.
fn collect(
    directory: &Path,
    request: &Request,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    ignored: Option<u32>,
    recovered: &mut Vec<String>,
) -> Result<Outcome, Failure> {
    let exit = settle(directory, standing, ignored, request.observing(), recovered)?;
    fault::point("execution-ended");
    let log = |name: &str, captured: Captured| -> Result<Log, Failure> {
        let file = match &request.output {
            Some(output) if name == "stdout" => output.clone(),
            _ => directory.join(name),
        };
        // There is none if the command did not get that far.
        let (bytes, digest) = match File::open(&file) {
            Ok(file) => Digest::of_reader(file)?,
            Err(e) if e.kind() == ErrorKind::NotFound => Digest::of_reader(io::empty())?,
            Err(e) => return Err(e.into()),
        };
        Ok(Log {
            file: file.to_string_lossy().into(),
            bytes,
            omitted: captured.omitted,
            open: captured.open,
            digest,
        })
    };
    Ok(match exit {
        Exit::Forestalled => Outcome::Forestalled,
        Exit::NeverBegan => Outcome::NeverBegan,
        Exit::NotStarted(reason) => Outcome::NotStarted(reason),
        Exit::Ended {
            code,
            ending,
            milliseconds,
            stdout,
            stderr,
        } => Outcome::Ran(Execution {
            name: request.name.clone(),
            command: request.shown.clone(),
            code,
            ending,
            milliseconds,
            stdout: log("stdout", stdout)?,
            stderr: log("stderr", stderr)?,
        }),
    })
}

/// How long to sleep before looking again. Short commands are not kept waiting.
fn pace(begin: Instant) -> Duration {
    TICK.min(begin.elapsed() / 8 + Duration::from_millis(1))
}

fn wait(
    directory: &Path,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    mut over: impl FnMut() -> Result<bool, Failure>,
) -> Result<(), Failure> {
    let begin = Instant::now();
    let mut asked = begin;
    while !over()? {
        if asked.elapsed() > QUESTION {
            if standing()? == Standing::Cancelled {
                File::create(directory.join("stop"))?;
            }
            asked = Instant::now();
        }
        thread::sleep(pace(begin));
    }
    Ok(())
}

/// Waits until no supervisor is left, and says how the command ended. Afterwards nothing of it runs any more.
fn settle(
    directory: &Path,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    ignored: Option<u32>,
    observing: bool,
    recovered: &mut Vec<String>,
) -> Result<Exit, Failure> {
    let lock = File::create(directory.join("lock"))?;
    wait(directory, standing, || match lock.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(e.into()),
    })?;
    let record = directory.join("exit.json");
    match fs::read(&record) {
        Ok(exit) => return Ok(serde_json::from_slice(&exit)?),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if directory.join("forestalled").try_exists()? {
        write_whole(&record, &Exit::Forestalled)?;
        return Ok(Exit::Forestalled);
    }
    // Nobody saw the end. A supervisor that has yet to begin finds that its place is taken.
    let exit = match File::create_new(directory.join("child")) {
        Ok(_) => Exit::NeverBegan,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            recovered.extend(clear(
                observing,
                || observe_survivors(directory, PATIENCE),
                || stop_survivors(directory, ignored),
            )?);
            Exit::Ended {
                code: None,
                ending: Ending::Unseen,
                milliseconds: 0,
                stdout: Captured::default(),
                stderr: Captured::default(),
            }
        }
        Err(e) => return Err(e.into()),
    };
    fault::point("execution-settled");
    write_whole(&record, &exit)?;
    Ok(exit)
}

/// The supervising process itself.
pub fn supervise(directory: &Path) -> Result<(), Failure> {
    fault::pause(directory);
    let lock = File::create(directory.join("lock"))?;
    lock.lock()?;
    fault::point("supervisor-locked");
    let withdrawn = directory.join("forestalled");
    if withdrawn.try_exists()? {
        return Err("reservation withdrawn".into());
    }
    // A launch bound to an account begins only if that is not held now. Whatever cannot be read keeps it from beginning.
    let ledger = match directory.join(accounts::BINDING).try_exists()? {
        false => None,
        true => match admitted(directory) {
            Ok(Some(ledger)) => Some(ledger),
            Ok(None) | Err(_) => {
                write_whole(&withdrawn, &true)?;
                return Err("reservation withdrawn".into());
            }
        },
    };
    // Fails if another supervisor was here before, whatever became of it.
    let claim = File::create_new(directory.join("child"))?;
    drop(ledger);
    fault::point("supervisor-claimed");
    let request: Request = serde_json::from_slice(&fs::read(directory.join("request.json"))?)?;
    let exit = match launch(directory, &request, claim) {
        Err(e) => Exit::NotStarted(format!("{}: {e}", request.program.display())),
        Ok((child, logs)) => watch(directory, &request, child, logs)?,
    };
    fault::point("supervisor-ended");
    write_whole(&directory.join("exit.json"), &exit)
}

/// The lock of the ledger, if the account of the launch may be used now.
fn admitted(directory: &Path) -> Result<Option<File>, Failure> {
    let binding = accounts::binding(directory)?.ok_or("the binding is gone")?;
    let ledger = accounts::locked(&binding.state)?;
    Ok(accounts::claimable(&binding, accounts::now())?.then_some(ledger))
}

type Logs = [(Arc<Mutex<Capture>>, mpsc::Receiver<()>); 2];

/// Starts the command. It does not begin before it is recorded which process group it has, so no crash can leave a command
/// behind that nobody can find.
fn launch(directory: &Path, request: &Request, mut claim: File) -> Result<(Child, Logs), Failure> {
    let mut command = Command::new(std::env::current_exe()?);
    for name in &request.withheld {
        command.env_remove(name);
    }
    let mut child = without_redirections(&mut command)
        .arg(LAUNCH)
        .arg(directory)
        .current_dir(&request.directory)
        .envs(&request.environment)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let launched = Launched {
        supervisor: std::process::id(),
        group: child.id(),
        started: started(child.id())?,
        boot: boot(),
    };
    claim.write_all(&serde_json::to_vec(&launched)?)?;
    fault::point("supervisor-recorded");
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let logs = [
        capture(stdout.ok_or("no output")?, &directory.join("stdout"))?,
        capture(stderr.ok_or("no output")?, &directory.join("stderr"))?,
    ];
    let mut go = child.stdin.take().ok_or("no input")?;
    go.write_all(b"go")?;
    drop(go);
    fault::point("supervisor-launched");
    Ok((child, logs))
}

/// The process that becomes the boundary with the command, as soon as its supervisor says so. If that is gone, nothing
/// happens.
pub fn become_command(directory: &Path) -> Result<(), Failure> {
    let mut go = Vec::new();
    io::stdin().read_to_end(&mut go)?;
    if go != b"go" {
        return Ok(());
    }
    let request: Request = serde_json::from_slice(&fs::read(directory.join("request.json"))?)?;
    let [program, rules @ ..] = &request.boundary[..] else {
        return Err("there is no boundary".into());
    };
    let record = File::create(directory.join("within"))?;
    let mut command = Command::new(program);
    command
        .args(rules)
        .arg(std::env::current_exe()?)
        .arg(WITHIN);
    for (name, file) in [("--input", &request.input), ("--output", &request.output)] {
        if let Some(file) = file {
            command.arg(name).arg(file);
        }
    }
    let error = command
        .arg("--")
        .arg(&request.program)
        .args(&request.arguments)
        .stdin(record.try_clone()?)
        .exec();
    let reason = boundary::unavailable(&error.to_string());
    note(&record, &Within::NotStarted(reason))
}

/// The process within the boundary that runs the command, and notes what came of it. It is asked about the exit code and not
/// the boundary, because that one may hide which signal ended the command, or that it has failed itself.
pub fn within(
    command: &[String],
    input: Option<&Path>,
    output: Option<&Path>,
) -> Result<(), Failure> {
    let record = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    note(&record, &Within::Began)?;
    let [program, arguments @ ..] = command else {
        return Err("no command".into());
    };
    let mut command = Command::new(program);
    command.args(arguments);
    let run = || {
        command.stdin(input.map_or(Ok(Stdio::null()), |file| File::open(file).map(Stdio::from))?);
        if let Some(file) = output {
            command.stdout(File::create(file)?);
        }
        command.status()
    };
    let ended = match { run }() {
        Ok(status) => Within::Ended(status.code()),
        Err(e) => Within::NotStarted(format!("{program}: {e}")),
    };
    note(&record, &ended)
}

fn note(mut record: &File, within: &Within) -> Result<(), Failure> {
    Ok(record.write_all((serde_json::to_string(within)? + "\n").as_bytes())?)
}

fn watch(
    directory: &Path,
    request: &Request,
    mut child: Child,
    logs: Logs,
) -> Result<Exit, Failure> {
    let begin = Instant::now();
    let limit = Duration::from_secs(request.seconds.into());
    let group = child.id();
    let (mut family, mut looked) = (Family::of(group), begin);
    let ending = loop {
        if child.try_wait()?.is_some() {
            break Ending::Exited;
        }
        let ending = if directory.join("stop").exists() {
            Ending::Cancelled
        } else if begin.elapsed() >= limit {
            Ending::TimedOut
        } else {
            if looked.elapsed() > LOOK {
                // One look that fails is made up for by the next. The last one counts.
                let _ = family.look();
                looked = Instant::now();
            }
            thread::sleep(pace(begin));
            continue;
        };
        // Observing only, as for a disposable fixture, signals nothing at the limit or for a cancellation, and says nothing
        // about the lifecycle: this supervisor exits without a result. That can end a job whose boundary dies with it.
        break clear(
            request.observing(),
            || Err(Occupied { group }.into()),
            || -> Result<Ending, Failure> {
                // As long as the processes have their parents, they show whose they are.
                family.look()?;
                signal(group, "KILL")?;
                child.wait()?;
                Ok(ending)
            },
        )?;
    };
    // Nothing that it left behind may write into the workspace any more. Until that is shown, it has not ended.
    let family = std::cell::RefCell::new(family);
    clear(
        request.observing(),
        || linger(group, &mut family.borrow_mut(), PATIENCE),
        || {
            family.borrow_mut().stop()?;
            stop(group)
        },
    )?;
    let milliseconds = begin.elapsed().as_millis() as u64;
    let record = fs::read_to_string(directory.join("within")).unwrap_or_default();
    let mut notes = record.lines().rev();
    let [stdout, stderr] = finish(logs)?;
    let code = match notes.find_map(|note| serde_json::from_str(note).ok()) {
        Some(Within::NotStarted(reason)) => return Ok(Exit::NotStarted(reason)),
        Some(Within::Ended(code)) if ending == Ending::Exited => code,
        None if ending == Ending::Exited => {
            let said = fs::read(directory.join("stderr"))?;
            let reason = boundary::unavailable(&String::from_utf8_lossy(&said));
            return Ok(Exit::NotStarted(reason));
        }
        _ => None,
    };
    Ok(Exit::Ended {
        code,
        ending,
        milliseconds,
        stdout,
        stderr,
    })
}

fn finish(logs: Logs) -> Result<[Captured; 2], Failure> {
    let deadline = Instant::now() + PATIENCE / 2;
    let [stdout, stderr] = logs.map(|(log, end)| {
        let left = deadline.saturating_duration_since(Instant::now());
        let open = end.recv_timeout(left) == Err(mpsc::RecvTimeoutError::Timeout);
        log.lock().map_err(|_| "a log failed")?.finish(open)
    });
    Ok([stdout?, stderr?])
}

/// A log on its way to a file. Its beginning is written at once, and its end is kept until nothing more comes.
struct Capture {
    file: File,
    written: usize,
    end: VecDeque<u8>,
    omitted: u64,
    part: usize,
    finished: bool,
}

impl Capture {
    fn new(file: File, part: usize) -> Self {
        Capture {
            file,
            written: 0,
            end: VecDeque::new(),
            omitted: 0,
            part,
            finished: false,
        }
    }

    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        let (first, rest) = bytes.split_at(bytes.len().min(self.part - self.written));
        self.file.write_all(first)?;
        self.written += first.len();
        self.end.extend(rest);
        let excess = self.end.len().saturating_sub(self.part);
        self.end.drain(..excess);
        self.omitted += excess as u64;
        Ok(())
    }

    /// `open` means that something still writes, which is not waited for.
    fn finish(&mut self, open: bool) -> Result<Captured, Failure> {
        self.finished = true;
        if self.omitted > 0 {
            write!(self.file, "\n[{} bytes were left out here]\n", self.omitted)?;
        }
        self.file.write_all(self.end.make_contiguous())?;
        Ok(Captured {
            omitted: self.omitted,
            open,
        })
    }
}

fn capture(
    mut from: impl Read + Send + 'static,
    to: &Path,
) -> Result<(Arc<Mutex<Capture>>, mpsc::Receiver<()>), Failure> {
    let log = Arc::new(Mutex::new(Capture::new(File::create(to)?, LOG_PART)));
    let (ended, end) = mpsc::channel();
    let writer = log.clone();
    thread::spawn(move || {
        let mut buffer = vec![0; 64 * 1024];
        while let Ok(count) = from.read(&mut buffer) {
            let written = writer.lock().map(|mut log| log.add(&buffer[..count]));
            if count == 0 || !matches!(written, Ok(Ok(()))) {
                break;
            }
        }
        let _ = ended.send(());
    });
    Ok((log, end))
}

/// Either only observes or stops. In observe-only mode this program itself signals nothing.
fn clear<T>(observing: bool, observe: impl FnOnce() -> T, stop: impl FnOnce() -> T) -> T {
    if observing { observe() } else { stop() }
}

/// Whether any process of a group still lives, without sending it anything.
fn present(group: u32) -> Result<bool, Failure> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pgid=,stat="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(NO_PS.into());
    }
    let output = String::from_utf8_lossy(&output.stdout);
    Ok(output
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .filter(|(of, _)| *of == group.to_string())
        .any(|(_, state)| !state.trim().starts_with('Z')))
}

/// Waits until nothing of a group, and on macOS of its family, is left. Nothing is signalled.
fn linger(group: u32, family: &mut Family, patience: Duration) -> Result<(), Failure> {
    let begin = Instant::now();
    while present(group)? || !family.look()?.is_empty() {
        if begin.elapsed() > patience {
            return Err(Occupied { group }.into());
        }
        thread::sleep(pace(begin));
    }
    Ok(())
}

/// What `stop_survivors` does for an execution that is only observed: it waits, and signals nothing.
fn observe_survivors(directory: &Path, patience: Duration) -> Result<Option<String>, Failure> {
    let Some(launched) = launched(directory)? else {
        return Ok(None);
    };
    let group = launched.group;
    let begin = Instant::now();
    while present(group)? {
        if begin.elapsed() > patience {
            return Err(Occupied { group }.into());
        }
        thread::sleep(pace(begin));
    }
    Ok(Some(format!(
        "observed that process group {group} had ended; nothing was signalled"
    )))
}

/// Kills a process group and waits until it is gone. The caller knows that it is ours.
///
/// The number stays ours meanwhile. Numbers are given out in turn, so it cannot come up again between two looks.
fn stop(group: u32) -> Result<(), Failure> {
    let begin = Instant::now();
    while signal(group, "KILL")? {
        if begin.elapsed() > PATIENCE {
            return Err(Occupied { group }.into());
        }
        thread::sleep(pace(begin));
    }
    Ok(())
}

/// All processes of a command that were seen, also those that have left its group. Claude Code, for example, starts every
/// command of an agent in a group of its own.
///
/// On Linux there is nothing to look for: the boundary has its own processes, and the first of them is in the group of the
/// command. It only ends when the kernel has ended all others.
///
/// shortcut: a process that leaves its group and its parent between two looks is not found; if that happens in practice,
/// mark the processes of a run through the rules of the boundary (`docs/isolation-research.md`, §6).
struct Family {
    /// With the time when each was started, because a number can be used again.
    members: BTreeMap<u32, String>,
    /// Those that a member has begun.
    groups: BTreeSet<u32>,
    first: u32,
}

struct Seen {
    process: u32,
    parent: u32,
    group: u32,
    ended: bool,
    started: String,
}

impl Family {
    fn of(first: u32) -> Self {
        Family {
            members: BTreeMap::new(),
            groups: BTreeSet::from([first]),
            first,
        }
    }

    /// Finds out who belongs to it now, and says who of them still lives.
    fn look(&mut self) -> Result<Vec<u32>, Failure> {
        if !cfg!(target_os = "macos") {
            return Ok(Vec::new());
        }
        let output = Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,pgid=,stat=,lstart="])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(NO_PS.into());
        }
        let read = |line: &str| {
            let mut fields = line.split_whitespace();
            let mut number = || fields.next()?.parse::<u32>().ok();
            let (process, parent, group) = (number()?, number()?, number()?);
            Some(Seen {
                process,
                parent,
                group,
                ended: fields.next()?.starts_with('Z'),
                started: fields.collect::<Vec<_>>().join(" "),
            })
        };
        let output = String::from_utf8_lossy(&output.stdout);
        let all: Vec<_> = output.lines().filter_map(read).collect();
        // A number is not given to a new group as long as somebody is in the old one.
        self.groups
            .retain(|group| all.iter().any(|seen| seen.group == *group));
        let mut members = BTreeMap::new();
        loop {
            let before = members.len();
            for seen in &all {
                let known = self.members.get(&seen.process) == Some(&seen.started)
                    || self.groups.contains(&seen.group)
                    || members.contains_key(&seen.parent);
                if known && members.insert(seen.process, seen.started.clone()).is_none() {
                    self.groups
                        .extend((seen.process == seen.group).then_some(seen.group));
                }
            }
            if members.len() == before {
                break;
            }
        }
        self.members = members;
        let alive = all.iter().filter(|seen| !seen.ended);
        let alive = alive.map(|seen| seen.process);
        Ok(alive
            .filter(|process| self.members.contains_key(process))
            .collect())
    }

    /// Kills all of them, and waits until they are gone.
    fn stop(&mut self) -> Result<(), Failure> {
        let begin = Instant::now();
        loop {
            let alive = self.look()?;
            if alive.is_empty() {
                return Ok(());
            }
            if begin.elapsed() > PATIENCE {
                return Err(Occupied { group: self.first }.into());
            }
            let alive = alive.iter().map(|process| process.to_string());
            Command::new("sh")
                .args(["-c", "kill -s KILL \"$@\" 2>/dev/null", "sh"])
                .args(alive)
                .stdin(Stdio::null())
                .status()?;
            thread::sleep(pace(begin));
        }
    }
}

/// Sends a signal to all processes of a group, and says whether any of them still lives. The signal `0` does nothing.
fn signal(group: u32, signal: &str) -> Result<bool, Failure> {
    let script = "kill -s \"$1\" -- \"-$0\" 2>/dev/null; echo $?; exec ps -A -o pgid=,stat=";
    let output = Command::new("sh")
        .args(["-c", script, &group.to_string(), signal])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(NO_PS.into());
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let mut lines = output.lines();
    let reached = lines.next() == Some("0");
    let states: Vec<_> = lines
        .filter_map(|line| line.trim().split_once(' '))
        .filter(|(of, _)| *of == group.to_string())
        .map(|(_, state)| state.trim())
        .collect();
    // While `ps` looks at one process after the other, one that was not there yet can take the place of one that it has
    // seen. So if the signal reached something that is not listed, somebody has to look again.
    Ok(states.iter().any(|state| !state.starts_with('Z')) || reached && states.is_empty())
}

const NO_PS: &str = "`ps` is needed to look for processes, and it failed";

/// When a process was started, as exactly as the system says. `None` if there is no such process.
fn started(process: u32) -> Result<Option<String>, Failure> {
    // On Linux, the 22nd field, in ticks since the computer was started. The name before it can contain anything.
    if let Ok(stat) = fs::read_to_string(format!("/proc/{process}/stat")) {
        let fields = stat.rsplit_once(')').map_or("", |(_, fields)| fields);
        return Ok(fields.split_whitespace().nth(19).map(String::from));
    }
    let output = Command::new("ps")
        .args(["-o", "lstart=", "-p", &process.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{NO_PS}: {e}"))?;
    let started = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(Some(started).filter(|started| !started.is_empty()))
}

/// Tells one start of the computer from another, if the system does.
fn boot() -> Option<String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").or_else(|_| {
        let mut sysctl = Command::new("sysctl");
        let output = sysctl.args(["-n", "kern.bootsessionuuid"]).output()?;
        Ok::<_, io::Error>(String::from_utf8_lossy(&output.stdout).into_owned())
    });
    let id = id.ok()?.trim().to_string();
    (!id.is_empty()).then_some(id)
}

/// Makes sure that nothing is left of a command whose supervisor is gone, and says what it did.
///
/// The number of a process group is not enough to know whose it is, because it can be used again. It is ours if its first
/// process still is the one that the supervisor has started. If that one has ended, nobody can tell a process that it
/// started late from somebody else's. Such processes are not touched, only waited for.
fn stop_survivors(directory: &Path, ignored: Option<u32>) -> Result<Option<String>, Failure> {
    // Without a record, the command was never told to begin.
    let Some(launched) = launched(directory)? else {
        return Ok(None);
    };
    let group = launched.group;
    if !signal(group, "0")? {
        return Ok(None);
    }
    let now = boot();
    if restarted(launched.boot.as_deref(), now.as_deref()) {
        let done = format!("left process group {group} alone, because the computer was restarted");
        return Ok(Some(done));
    }
    // If it is not known whether the computer was restarted, the time says nothing: on Linux it begins again with that.
    let same_start = launched.boot.is_some() && launched.boot == now;
    if same_start && launched.started.is_some() && launched.started == started(group)? {
        stop(group)?;
        return Ok(Some("stopped processes that were left running".into()));
    }
    if ignored == Some(group) {
        return Ok(Some(format!(
            "left process group {group} alone, because a person said that it has nothing to do with the run"
        )));
    }
    let begin = Instant::now();
    while signal(group, "0")? {
        if begin.elapsed() > PATIENCE {
            return Err(Occupied { group }.into());
        }
        thread::sleep(TICK);
    }
    Ok(Some(format!(
        "waited for the last process of group {group}"
    )))
}

fn restarted(recorded: Option<&str>, now: Option<&str>) -> bool {
    matches!((recorded,now),(Some(a),Some(b)) if a!=b)
}

/// True only when no command runs or can still start. The caller holds the run.
pub(crate) fn forestall(directory: &Path) -> Result<bool, Failure> {
    let lock = File::create(directory.join("lock"))?;
    if lock.try_lock().is_err() {
        return Ok(false);
    }
    let marker = directory.join("forestalled");
    if marker.try_exists()? || directory.join("exit.json").try_exists()? {
        return Ok(true);
    }
    if !directory.join("child").try_exists()? {
        // A late supervisor must see the withdrawal before it can claim the command.
        write_whole(&marker, &true)?;
        return Ok(true);
    }
    let Some(child) = launched(directory)? else {
        return Ok(true);
    };
    Ok(!signal(child.group, "0")? || restarted(child.boot.as_deref(), boot().as_deref()))
}

fn launched(directory: &Path) -> Result<Option<Launched>, Failure> {
    match fs::read(directory.join("child")) {
        Ok(record) => Ok(serde_json::from_slice(&record).ok()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// What keeps an execution from being settled now, as far as that can be seen without changing anything.
pub fn occupied(directory: &Path) -> Option<Occupied> {
    let Launched { group, .. } = launched(directory).ok()??;
    let unclear = progress(directory) == Progress::Unclear;
    (unclear && signal(group, "0").ok()?).then_some(Occupied { group })
}

/// Writes a file that is either complete or not there at all, and stays there.
pub fn write_whole<T: Serialize>(path: &Path, content: &T) -> Result<(), Failure> {
    let parent = path.parent().ok_or("no directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&serde_json::to_vec_pretty(content)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted() -> Result<Standing, Failure> {
        Ok(Standing::Wanted)
    }

    fn request(directory: &Path) -> Request {
        Request {
            name: "check".into(),
            shown: "echo".into(),
            program: "sh".into(),
            arguments: vec!["-c".into(), "echo ran >> ran".into()],
            directory: directory.into(),
            environment: BTreeMap::new(),
            seconds: 10,
            input: None,
            output: None,
            boundary: Vec::new(),
            withheld: BTreeSet::new(),
            observe_only: false,
        }
    }

    #[test]
    fn execution_that_was_not_seen_to_begin_never_does() {
        let directory = tempfile::tempdir().unwrap();
        let place = directory.path().join("check");
        assert_eq!(progress(&place), Progress::NotLaunched);
        fs::create_dir(&place).unwrap();
        // The engine was cut off before it launched the supervisor, or before that got anywhere.
        let request = request(directory.path());
        write_whole(&place.join("request.json"), &request).unwrap();
        assert_eq!(progress(&place), Progress::Unclear);
        for _ in 0..2 {
            let outcome = run(&place, &request, &wanted, None, &mut Vec::new()).unwrap();
            assert!(matches!(outcome, Outcome::NeverBegan), "{outcome:?}");
        }
        // What other tests start holds a copy of the lock until it is executed.
        let begin = Instant::now();
        while progress(&place) == Progress::Executing && begin.elapsed().as_secs() < 5 {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(progress(&place), Progress::Ended);
        // It may be on its way nevertheless, and must not begin any more.
        assert!(supervise(&place).is_err());
        assert!(!directory.path().join("ran").exists());
    }

    #[test]
    fn only_processes_that_can_be_shown_to_belong_to_a_lost_execution_are_stopped() {
        let sleep = |seconds: &str| {
            let mut process = Command::new("sleep");
            process.arg(seconds).process_group(0).spawn().unwrap()
        };
        let boot = super::boot();
        // Both systems give every start a UUID.
        let identity = boot.as_ref().is_some_and(|id| id.len() == 36);
        assert!(
            identity,
            "the start of the computer has no identity: {boot:?}"
        );
        let earlier = || Some("earlier".to_string());
        for (started, boot, ignore, expected) in [
            // The very process that was launched.
            (None, boot.clone(), false, "were left running"),
            // It is the same, but nobody can tell.
            (None, None, false, "still has processes"),
            // Nor can anybody tell here, but it ends soon.
            (None, None, false, "waited for the last process"),
            // Another one, although it may be seconds old or have been started at almost the same time.
            (earlier(), boot.clone(), false, "still has processes"),
            (earlier(), None, false, "still has processes"),
            (earlier(), boot, true, "a person said"),
            (None, earlier(), false, "restarted"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let place = directory.path();
            let ends = expected.starts_with("waited");
            let mut process = sleep(if ends { "1" } else { "30" });
            let group = process.id();
            let started = started.or_else(|| super::started(group).unwrap());
            let launched = Launched {
                supervisor: 0,
                group,
                started,
                boot,
            };
            let launched = serde_json::to_vec(&launched).unwrap();
            fs::write(place.join("child"), launched).unwrap();
            fs::write(place.join("stdout"), "half").unwrap();
            let (mut recovered, ignored) = (Vec::new(), ignore.then_some(group));
            // The process is a child of the test, which has to see its end before it is gone.
            let outcome = run(place, &request(place), &wanted, ignored, &mut recovered);
            let text = match &outcome {
                Ok(_) => recovered[1].clone(),
                Err(e) => e.to_string(),
            };
            assert!(text.contains(expected), "{text}");
            assert_eq!(
                process.try_wait().unwrap().is_some(),
                ends || expected == "were left running",
                "{text}"
            );
            if let Ok(Outcome::Ran(execution)) = &outcome {
                // An end that nobody saw is no result.
                assert_eq!((execution.code, execution.ending), (None, Ending::Unseen));
                assert_eq!(execution.stdout.bytes, 4);
            } else {
                assert!(outcome.unwrap_err().is::<Occupied>());
                assert!(!place.join("exit.json").exists());
            }
            let _ = process.kill();
            process.wait().unwrap();
        }
    }

    #[test]
    fn clear_runs_only_the_chosen_action() {
        use std::cell::Cell;
        for observing in [true, false] {
            let (observed, stopped) = (Cell::new(0u32), Cell::new(0u32));
            let came = clear(
                observing,
                || {
                    observed.set(observed.get() + 1);
                    "observed"
                },
                || {
                    stopped.set(stopped.get() + 1);
                    "stopped"
                },
            );
            let expected = if observing {
                (1, 0, "observed")
            } else {
                (0, 1, "stopped")
            };
            assert_eq!((observed.get(), stopped.get(), came), expected);
        }
    }

    // Neither of the next two signals anything, not even after a failed assertion: their processes end by themselves.
    #[cfg(feature = "faults")]
    #[test]
    fn observing_leaves_a_lingering_group_alone() {
        let mut process = Command::new("sleep")
            .arg("1")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = process.id();
        let lingering = linger(group, &mut Family::of(group), Duration::from_millis(300));
        assert!(lingering.unwrap_err().is::<Occupied>());
        assert!(process.try_wait().unwrap().is_none());
        process.wait().unwrap();
        linger(group, &mut Family::of(group), Duration::from_millis(300)).unwrap();
    }

    #[cfg(feature = "faults")]
    #[test]
    fn observed_recovery_never_signals() {
        // It has to outlast the first `run`, which observes for up to `PATIENCE`. A zombie does not count as present, so a
        // shorter one would count as gone during that wait, and that `run` would then give `Ran` instead of `Occupied`.
        let mut process = Command::new("sleep")
            .arg("10")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = process.id();
        let directory = tempfile::tempdir().unwrap();
        let place = directory.path();
        let launched = Launched {
            supervisor: 0,
            group,
            started: super::started(group).unwrap(),
            boot: super::boot(),
        };
        fs::write(place.join("child"), serde_json::to_vec(&launched).unwrap()).unwrap();
        fs::write(place.join("stdout"), "half").unwrap();
        let request = Request {
            observe_only: true,
            ..request(place)
        };
        let mut recovered = Vec::new();
        let outcome = run(place, &request, &wanted, None, &mut recovered);
        assert!(outcome.unwrap_err().is::<Occupied>());
        assert!(process.try_wait().unwrap().is_none());
        assert!(!place.join("exit.json").exists());
        process.wait().unwrap();
        let outcome = run(place, &request, &wanted, None, &mut recovered).unwrap();
        let Outcome::Ran(execution) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!((execution.code, execution.ending), (None, Ending::Unseen));
        assert!(
            recovered
                .iter()
                .any(|done| done.contains("nothing was signalled")),
            "{recovered:?}"
        );
    }

    #[test]
    fn observe_only_is_not_written_by_default() {
        let directory = tempfile::tempdir().unwrap();
        let written = serde_json::to_value(request(directory.path())).unwrap();
        assert!(written.get("observe_only").is_none(), "{written}");
        let read: Request = serde_json::from_value(written.clone()).unwrap();
        assert!(!read.observe_only);
        assert_eq!(serde_json::to_value(&read).unwrap(), written);
    }

    #[test]
    fn what_cannot_be_read_is_not_taken_for_missing() {
        let directory = tempfile::tempdir().unwrap();
        let place = directory.path();
        let exit = Exit::Ended {
            code: Some(0),
            ending: Ending::Exited,
            milliseconds: 1,
            stdout: Captured::default(),
            stderr: Captured::default(),
        };
        write_whole(&place.join("exit.json"), &exit).unwrap();
        let collect = || run(place, &request(place), &wanted, None, &mut Vec::new());
        assert!(matches!(collect(), Ok(Outcome::Ran(_))));
        // The log leads to itself. Then so does the record of what may still run.
        for name in ["stdout", "child"] {
            std::os::unix::fs::symlink(name, place.join(name)).unwrap();
            assert!(collect().is_err(), "{name}");
            fs::remove_file(place.join(name)).unwrap();
            let _ = fs::remove_file(place.join("exit.json"));
        }
    }

    #[test]
    fn log_keeps_its_beginning_and_its_end() {
        for (text, omitted, kept) in [
            ("", 0, "".to_string()),
            ("12345678", 0, "12345678".into()),
            (
                "123456789",
                1,
                "1234\n[1 bytes were left out here]\n6789".into(),
            ),
            (
                "1234xxxxxxxx5678",
                8,
                "1234\n[8 bytes were left out here]\n5678".into(),
            ),
        ] {
            for step in 1..=text.len().max(1) {
                let file = tempfile::NamedTempFile::new().unwrap();
                let mut log = Capture::new(file.reopen().unwrap(), 4);
                for bytes in text.as_bytes().chunks(step) {
                    log.add(bytes).unwrap();
                }
                let captured = log.finish(false).unwrap();
                log.add(b"too late").unwrap();
                assert_eq!(captured.omitted, omitted);
                assert_eq!(fs::read_to_string(file.path()).unwrap(), kept);
            }
        }
    }

    #[test]
    fn forestalled_launch_cannot_start_or_cost_a_retry() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let request = request(dir);
        write_whole(&dir.join("request.json"), &request).unwrap();
        let lock = File::create(dir.join("lock")).unwrap();
        lock.lock().unwrap();
        assert!(!forestall(dir).unwrap());
        assert!(!dir.join("forestalled").exists());
        drop(lock);
        assert!(forestall(dir).unwrap());
        assert!(supervise(dir).is_err());
        for _ in 0..2 {
            assert!(matches!(
                run(dir, &request, &wanted, None, &mut Vec::new()).unwrap(),
                Outcome::Forestalled
            ));
        }
        assert!(!dir.join("child").exists());
        assert!(!dir.join("ran").exists());
    }

    #[test]
    fn gate_that_refuses_creates_nothing_and_one_that_finds_the_place_collects() {
        let temp = tempfile::tempdir().unwrap();
        let place = temp.path().join("check");
        let request = request(temp.path());
        let run = |gated: fn() -> Gated, recovered: &mut Vec<String>| {
            run_gated(&place, &request, &wanted, None, recovered, &|_| Ok(gated()))
        };
        let outcome = run(|| Gated::Refused, &mut Vec::new()).unwrap();
        assert!(matches!(outcome, Outcome::Forestalled), "{outcome:?}");
        assert!(!place.exists());
        fs::create_dir(&place).unwrap();
        write_whole(&place.join("request.json"), &request).unwrap();
        let mut recovered = Vec::new();
        let outcome = run(|| Gated::Exists, &mut recovered).unwrap();
        assert!(matches!(outcome, Outcome::NeverBegan), "{outcome:?}");
        assert!(recovered[0].starts_with("collected"), "{recovered:?}");
        assert!(!temp.path().join("ran").exists());
    }

    #[test]
    fn launch_on_a_held_account_does_not_begin() {
        let state = tempfile::tempdir().unwrap();
        let binding = accounts::Binding {
            alias: "a".into(),
            generation: 0,
            continues: None,
            state: state.path().into(),
        };
        for damage in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let place = temp.path().join("check");
            fs::create_dir(&place).unwrap();
            write_whole(&place.join(accounts::BINDING), &binding).unwrap();
            let request = request(temp.path());
            write_whole(&place.join("request.json"), &request).unwrap();
            match damage {
                false => accounts::hold(state.path(), &binding, None, 0).unwrap(),
                true => fs::write(state.path().join("accounts/ledger.json"), "{").unwrap(),
            }
            assert!(supervise(&place).is_err());
            assert!(place.join("forestalled").exists());
            assert!(!place.join("child").exists());
            let outcome = run(&place, &request, &wanted, None, &mut Vec::new()).unwrap();
            assert!(matches!(outcome, Outcome::Forestalled), "{outcome:?}");
            assert!(!temp.path().join("ran").exists());
        }
        // Without a binding, nobody looks at the ledger.
        let temp = tempfile::tempdir().unwrap();
        let place = temp.path().join("check");
        let request = Request {
            directory: temp.path().into(),
            ..request(temp.path())
        };
        let outcome = run(&place, &request, &wanted, None, &mut Vec::new()).unwrap();
        assert!(!matches!(outcome, Outcome::Forestalled), "{outcome:?}");
        assert!(!place.join("forestalled").exists());
        assert!(!temp.path().join("accounts").exists());
    }

    #[test]
    fn forestall_leaves_live_groups_alone() {
        for (a, b) in [
            (None, None),
            (Some("a"), None),
            (None, Some("b")),
            (Some("a"), Some("a")),
        ] {
            assert!(!restarted(a, b));
        }
        assert!(restarted(Some("a"), Some("b")));
        let temp = tempfile::tempdir().unwrap();
        let mut child = Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        for (boot, dead) in [
            (None, false),
            (boot(), false),
            (Some("earlier".into()), true),
        ] {
            let record = Launched {
                supervisor: 0,
                group: child.id(),
                started: None,
                boot,
            };
            write_whole(&temp.path().join("child"), &record).unwrap();
            assert_eq!(forestall(temp.path()).unwrap(), dead);
            assert!(child.try_wait().unwrap().is_none());
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
