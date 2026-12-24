//! Running one command outside the engine (§5).
//!
//! The supervisor is a separate process that outlives the engine. Everything that is known about an execution is in its
//! directory, so that any later engine can continue where an earlier one was cut off:
//!
//! - `request.json` was written before anything was launched.
//! - `lock` is held by the supervisor as long as it lives.
//! - `child` is created by the one supervisor that may start the command, or by an engine that rules out that one still
//!   does. It then says which process group the command has.
//! - `alive` is touched as long as the supervisor watches.
//! - `stop` asks the supervisor to end the command.
//! - `exit.json` is written last.

use crate::artifact::{Ending, Execution, Log};
use crate::fault;
use crate::git::{Failure, without_redirections};
use crate::model::Digest;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// The hidden command of this program that supervises.
pub const COMMAND: &str = "__supervise";
/// The hidden command that becomes the supervised one.
pub const LAUNCH: &str = "__launch";

/// How much of a log is kept from its beginning, and as much again from its end.
const LOG_PART: usize = 4 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(50);
/// How often the supervisor shows that it is there.
const BEAT: Duration = Duration::from_secs(1);
/// How long to wait for what was killed.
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
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Exit {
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
}

/// What came of an execution.
#[derive(Debug)]
pub enum Outcome {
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

/// Runs the command to its end, or waits for the end of what an earlier engine launched for it. A command is only ever
/// launched once: by whoever creates its directory.
///
/// A failure means that something may still run. `standing` is asked again and again, and its failure is passed on without
/// touching the command.
pub fn run(
    directory: &Path,
    request: &Request,
    standing: &dyn Fn() -> Result<Standing, Failure>,
    recovered: &mut Vec<String>,
) -> Result<Outcome, Failure> {
    match fs::create_dir(directory) {
        Ok(()) => {
            fault::point("execution-created");
            write_whole(&directory.join("request.json"), request)?;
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
            wait(directory, standing, || Ok(supervisor.try_wait()?.is_some()))?;
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            recovered.push(format!(
                "collected `{}`, which an earlier process had launched",
                request.name
            ));
        }
        Err(e) => return Err(e.into()),
    }
    let exit = settle(directory, standing, recovered)?;
    fault::point("execution-ended");
    let log = |name: &str, captured: Captured| -> Result<Log, Failure> {
        let file = directory.join(name);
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
        if asked.elapsed() > BEAT / 4 {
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
    // Nobody saw the end. A supervisor that has yet to begin finds that its place is taken.
    let exit = match File::create_new(directory.join("child")) {
        Ok(_) => Exit::NeverBegan,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            recovered.extend(stop_survivors(directory)?);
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
    let lock = File::create(directory.join("lock"))?;
    lock.lock()?;
    fault::point("supervisor-locked");
    // Fails if another supervisor was here before, whatever became of it.
    let claim = File::create_new(directory.join("child"))?;
    fault::point("supervisor-claimed");
    let request: Request = serde_json::from_slice(&fs::read(directory.join("request.json"))?)?;
    let exit = match launch(directory, &request, claim) {
        Err(e) => Exit::NotStarted(format!("{}: {e}", request.program.display())),
        Ok((child, logs)) => watch(directory, &request, child, logs)?,
    };
    fault::point("supervisor-ended");
    write_whole(&directory.join("exit.json"), &exit)
}

type Logs = [(Arc<Mutex<Capture>>, mpsc::Receiver<()>); 2];

/// Starts the command. It does not begin before it is recorded which process group it has, so no crash can leave a command
/// behind that nobody can find.
fn launch(directory: &Path, request: &Request, mut claim: File) -> Result<(Child, Logs), Failure> {
    let mut child = without_redirections(&mut Command::new(std::env::current_exe()?))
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
    };
    claim.write_all(&serde_json::to_vec(&launched)?)?;
    fs::write(directory.join("alive"), "")?;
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

/// The process that becomes the command, as soon as its supervisor says so. If that is gone, nothing happens.
pub fn become_command(directory: &Path) -> Result<(), Failure> {
    let mut go = Vec::new();
    io::stdin().read_to_end(&mut go)?;
    if go != b"go" {
        return Ok(());
    }
    let request: Request = serde_json::from_slice(&fs::read(directory.join("request.json"))?)?;
    let error = Command::new(&request.program)
        .args(&request.arguments)
        .stdin(Stdio::null())
        .exec();
    write_whole(&directory.join("not-started.json"), &error.to_string())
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
    let mut beat = begin;
    let (status, ending): (ExitStatus, _) = loop {
        if let Some(status) = child.try_wait()? {
            break (status, Ending::Exited);
        }
        let ending = if directory.join("stop").exists() {
            Ending::Cancelled
        } else if begin.elapsed() >= limit {
            Ending::TimedOut
        } else {
            if beat.elapsed() >= BEAT {
                beat = Instant::now();
                fs::write(directory.join("alive"), "")?;
            }
            thread::sleep(pace(begin));
            continue;
        };
        kill(group);
        break (child.wait()?, ending);
    };
    // Nothing that it left behind may write into the workspace any more.
    // shortcut: processes that left the group are not found; use the platform's own containment when real agents run.
    kill(group);
    let milliseconds = begin.elapsed().as_millis() as u64;
    if let Ok(reason) = fs::read(directory.join("not-started.json")) {
        let reason: String = serde_json::from_slice(&reason)?;
        let reason = format!("{}: {reason}", request.program.display());
        return Ok(Exit::NotStarted(reason));
    }
    let deadline = Instant::now() + PATIENCE / 2;
    let [stdout, stderr] = logs.map(|(log, end)| {
        let left = deadline.saturating_duration_since(Instant::now());
        let open = end.recv_timeout(left) == Err(mpsc::RecvTimeoutError::Timeout);
        log.lock().map_err(|_| "a log failed")?.finish(open)
    });
    Ok(Exit::Ended {
        code: status.code(),
        ending,
        milliseconds,
        stdout: stdout?,
        stderr: stderr?,
    })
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

/// Kills a process group, if there still is one.
fn kill(group: u32) {
    let _ = Command::new("sh")
        .args(["-c", "kill -s KILL -- \"-$0\"", &group.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Ends what is left of a command whose supervisor is gone, and says what it did.
///
/// The number of a process group is not enough to know whose it is, because it can be used again. But as long as the
/// supervisor lived, the number belonged to the command. So a process that has it and is older than the last sign of the
/// supervisor belongs to the command, and with it all others of the group.
fn stop_survivors(directory: &Path) -> Result<Option<String>, Failure> {
    let child = directory.join("child");
    // Without a record, the command was never told to begin.
    let Ok(Launched { group, .. }) = serde_json::from_slice(&fs::read(&child)?) else {
        return Ok(None);
    };
    let sign = fs::metadata(directory.join("alive")).or_else(|_| fs::metadata(&child))?;
    // Ages are only known in whole seconds.
    let last_seen = sign.modified()? + Duration::from_secs(2);
    let (begin, mut ours) = (Instant::now(), false);
    loop {
        let ages = members(group)?;
        let Some(oldest) = ages.iter().max() else {
            break;
        };
        if begin.elapsed() > PATIENCE {
            return Err(format!("processes of group {group} cannot be stopped").into());
        }
        // Once shown to be ours, the group stays ours until it is empty.
        let started = SystemTime::now().checked_sub(*oldest);
        ours |= started.is_some_and(|started| started <= last_seen);
        if !ours {
            return Ok(Some(format!(
                "left process group {group} alone, because its processes are newer than the attempt's"
            )));
        }
        kill(group);
        thread::sleep(TICK);
    }
    Ok(ours.then(|| "stopped processes that were left running".into()))
}

/// How long ago each living process of a group was started.
fn members(group: u32) -> Result<Vec<Duration>, Failure> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pgid=,stat=,etime="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("`ps` is needed to look for processes: {e}"))?;
    if !output.status.success() {
        return Err("`ps` failed".into());
    }
    let mut ages = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if let [of, state, age] = fields[..]
            && of == group.to_string()
            && !state.starts_with('Z')
        {
            ages.push(elapsed(age).ok_or_else(|| format!("unexpected output of `ps`: {line}"))?);
        }
    }
    Ok(ages)
}

/// Reads `[[days-]hours:]minutes:seconds`.
fn elapsed(text: &str) -> Option<Duration> {
    let (days, time) = text.split_once('-').unwrap_or(("0", text));
    let mut seconds = 0;
    for part in time.split(':') {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(
        days.parse::<u64>().ok()? * 86_400 + seconds,
    ))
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
            let outcome = run(&place, &request, &wanted, &mut Vec::new()).unwrap();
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
        for ours in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let place = directory.path();
            write_whole(&place.join("request.json"), &request(place)).unwrap();
            let mut process = Command::new("sleep");
            let mut process = process.arg("30").process_group(0).spawn().unwrap();
            let launched = Launched {
                supervisor: 0,
                group: process.id(),
            };
            let launched = serde_json::to_vec(&launched).unwrap();
            fs::write(place.join("child"), launched).unwrap();
            fs::write(place.join("stdout"), "half").unwrap();
            // The number of the group was recorded long before this process got it, or the supervisor was there with it.
            let alive = File::create(place.join("alive")).unwrap();
            if !ours {
                alive.set_modified(SystemTime::UNIX_EPOCH).unwrap();
            }
            let mut recovered = Vec::new();
            let outcome = run(place, &request(place), &wanted, &mut recovered).unwrap();
            let Outcome::Ran(execution) = outcome else {
                panic!("{outcome:?}");
            };
            // An end that nobody saw is no result.
            assert_eq!((execution.code, execution.ending), (None, Ending::Unseen));
            assert_eq!(execution.stdout.bytes, 4);
            let expected = if ours { "stopped" } else { "alone" };
            assert!(recovered[1].contains(expected), "{recovered:?}");
            assert_eq!(process.try_wait().unwrap().is_some(), ours);
            let _ = process.kill();
            process.wait().unwrap();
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
    fn ages_of_processes_are_read() {
        for (text, seconds) in [
            ("00:07", 7),
            ("03:07", 187),
            ("02:03:07", 7387),
            ("31-02:03:07", 31 * 86_400 + 7387),
        ] {
            assert_eq!(elapsed(text), Some(Duration::from_secs(seconds)));
        }
        assert_eq!(elapsed("ELAPSED"), None);
    }
}
