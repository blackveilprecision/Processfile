//! Running one command outside the engine (§5).
//!
//! The supervisor is a separate process that outlives the engine. Everything that is known about an execution is in its
//! directory: `request.json` was written before the launch, `child` is created by the one supervisor that may start the
//! command, `lock` is held while it works, and `exit.json` is written last.

use crate::artifact::{Execution, Log};
use crate::git::{Failure, without_redirections};
use crate::model::Digest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io::{ErrorKind, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// The hidden command of this program that supervises.
pub const COMMAND: &str = "__supervise";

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
    NotStarted(String),
    Ended {
        code: Option<i32>,
        timed_out: bool,
        milliseconds: u64,
    },
}

/// What the directory of an execution shows, without knowing who launched it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Progress {
    NotLaunched,
    Executing,
    /// The exit record is there. The outcome can be collected.
    Ended,
    /// It was launched, or was about to be, and nobody watches it. Its processes may still run, so it must not be repeated.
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

/// Runs the command to its end. Only an execution whose directory does not exist yet can be launched.
///
/// The inner error means that the command was not started. After an outer one, it is unknown what became of it.
pub fn run(directory: &Path, request: &Request) -> Result<Result<Execution, String>, Failure> {
    fs::create_dir(directory)?;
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
    supervisor.wait()?;
    let exit = match fs::read(directory.join("exit.json")) {
        Ok(exit) => serde_json::from_slice(&exit)?,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let message = "the supervisor ended without a record, so it is unknown what still runs";
            return Err(format!("{}: {message}", directory.display()).into());
        }
        Err(e) => return Err(e.into()),
    };
    match exit {
        Exit::NotStarted(reason) => Ok(Err(reason)),
        Exit::Ended {
            code,
            timed_out,
            milliseconds,
        } => Ok(Ok(Execution {
            name: request.name.clone(),
            command: request.shown.clone(),
            code,
            timed_out,
            milliseconds,
            stdout: log(directory, "stdout")?,
            stderr: log(directory, "stderr")?,
        })),
    }
}

fn log(directory: &Path, name: &str) -> Result<Log, Failure> {
    let file = directory.join(name);
    let (bytes, digest) = Digest::of_reader(File::open(&file)?)?;
    Ok(Log {
        file: file.to_string_lossy().into(),
        bytes,
        digest,
    })
}

/// The supervising process itself.
pub fn supervise(directory: &Path) -> Result<(), Failure> {
    let lock = File::create(directory.join("lock"))?;
    lock.lock()?;
    // Fails if another supervisor was here before, whatever became of it.
    let mut claim = File::create_new(directory.join("child"))?;
    let request: Request = serde_json::from_slice(&fs::read(directory.join("request.json"))?)?;
    let begin = Instant::now();
    let child = without_redirections(&mut Command::new(&request.program))
        .args(&request.arguments)
        .current_dir(&request.directory)
        .envs(&request.environment)
        .stdin(Stdio::null())
        .stdout(File::create(directory.join("stdout"))?)
        .stderr(File::create(directory.join("stderr"))?)
        .process_group(0)
        .spawn();
    let exit = match child {
        Err(e) => Exit::NotStarted(format!("{}: {e}", request.program.display())),
        Ok(mut child) => {
            let group = child.id();
            write!(claim, "{group}")?;
            let (ended, wait) = mpsc::channel::<()>();
            let limit = Duration::from_secs(request.seconds.into());
            let timer = thread::spawn(move || {
                let timed_out = wait.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout);
                if timed_out {
                    kill(group);
                }
                timed_out
            });
            let status = child.wait()?;
            let _ = ended.send(());
            let timed_out = timer.join().unwrap_or(true);
            // Nothing that it left behind may write into the workspace any more.
            // shortcut: processes that left the group are not found; use the platform's own containment when real
            // agents run.
            kill(group);
            Exit::Ended {
                code: status.code(),
                timed_out,
                milliseconds: begin.elapsed().as_millis() as u64,
            }
        }
    };
    write_whole(&directory.join("exit.json"), &exit)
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

/// Writes a file that is either complete or not there at all.
pub fn write_whole<T: Serialize>(path: &Path, content: &T) -> Result<(), Failure> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("no directory")?)?;
    file.write_all(&serde_json::to_vec_pretty(content)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_is_never_repeated() {
        let directory = tempfile::tempdir().unwrap();
        let file = |name: &str| directory.path().join(name);
        assert_eq!(progress(directory.path()), Progress::NotLaunched);
        let request = Request {
            name: "check".into(),
            shown: "echo".into(),
            program: "sh".into(),
            arguments: vec!["-c".into(), "echo ran >> ran".into()],
            directory: directory.path().into(),
            environment: BTreeMap::new(),
            seconds: 10,
        };
        write_whole(&file("request.json"), &request).unwrap();
        assert_eq!(progress(directory.path()), Progress::Unclear);
        supervise(directory.path()).unwrap();
        // Another test may be starting a process, which shares the lock for a moment. A real supervisor runs no tests.
        for _ in 0..100 {
            if progress(directory.path()) == Progress::Executing {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(progress(directory.path()), Progress::Ended);
        // Even if the record of its end is lost, nobody knows that it is safe to repeat.
        fs::remove_file(file("exit.json")).unwrap();
        assert!(supervise(directory.path()).is_err());
        assert_eq!(progress(directory.path()), Progress::Unclear);
        assert!(run(directory.path(), &request).is_err());
        assert_eq!(fs::read_to_string(file("ran")).unwrap(), "ran\n");
    }
}
