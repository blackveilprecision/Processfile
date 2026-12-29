//! Carries out what the engine asks for, one step at a time, until the run waits for something.
//!
//! One process at a time works on a run. If it is cut off, the next one carries out the same attempt again, step by step:
//! whatever was launched is waited for and collected instead of launched a second time, and the workspace is only prepared
//! for something that was not launched yet. So nothing here may depend on what only this process remembers.

use crate::accounts::{self, Binding, Choice};
use crate::artifact::{Agent, Body, Ending, Execution, Files, Output, Timings, Usage};
use crate::boundary::{self, Boundary};
use crate::briefing::{self, Briefing};
use crate::cli;
use crate::config::{Config, Role, RunOn, RuntimeKind, Snapshot};
use crate::diagnostics;
use crate::engine::{
    AttemptState, Cause, End, Event, MergeFound, MergeResult, Next, Refresh, Run, StageResult,
    Status, Work,
};
use crate::evidence::Sources;
use crate::fault;
use crate::git::{self, Definition, Failure, Git, branch};
use crate::merge;
use crate::model::{CheckStatus, Digest, Process, Stage};
use crate::preflight::{Admission, Demand, Refusal};
use crate::runtime::{self, Failed};
use crate::settings::Settings;
use crate::store::{self, Delivery, Entry, Store};
use crate::supervisor::{self, Occupied, Outcome, Progress, Standing, write_whole};
use crate::workspace::{self, Claim, Combined, Workspace, clone_directory};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Tells every process that a run started which run and attempt it belongs to.
pub const RUN: &str = "PROCESSFILE_RUN";
pub const ATTEMPT: &str = "PROCESSFILE_ATTEMPT";

/// Tells a reviewer in which file it says what became of both sides, if the candidate resolves a conflict with the base.
pub const RESOLUTION: &str = "PROCESSFILE_RESOLUTION";

/// Tells a reviewer in which file it says how the changed files compare with what their implementers say about them: a list
/// of all candidates since the last review, the latest at the end.
pub const FILES: &str = "PROCESSFILE_FILES";

/// Keeps other processes from working on the same run (§12). It is given up when this program ends, however that happens,
/// and when the last command of Git that this program started has ended as well. So whoever holds a run knows that nothing
/// of an earlier owner is still at work on its files, except what a supervisor watches.
#[derive(Clone)]
pub struct Hold(Arc<File>);

const RESOLVED: &str = "resolution.json";
const COMPARED: &str = "files.json";
/// The only directory besides the workspace in which an agent finds a place for its answer.
const RETURNED: &str = "returned";
/// What the mock does.
const SCRIPT: &str = "script.yaml";
/// What the CLI said about its version before the turn.
const CLI_VERSION: &str = "cli-version";

/// What a reviewer learns about the files of one candidate.
#[derive(Debug, Serialize)]
struct Compared {
    attempt: u32,
    files: Files,
}

/// Returns `None` if another process works on the run.
pub fn hold(home: &Path, run: &str) -> Result<Option<Hold>, Failure> {
    let directory = run_directory(home, run);
    fs::create_dir_all(&directory)?;
    let lock = File::create(directory.join("lock"))?;
    // Whoever only looks holds it for a moment, and Git may have to finish something.
    for _ in 0..20 {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(Hold(Arc::new(lock)))),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Ok(None)
}

/// Whether some process works on the run now.
pub fn is_held(home: &Path, run: &str) -> bool {
    File::open(run_directory(home, run).join("lock"))
        .is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

pub fn run_directory(home: &Path, run: &str) -> PathBuf {
    home.join("runs").join(run)
}

fn attempt_directory(home: &Path, run: &str, attempt: u32) -> PathBuf {
    let attempts = run_directory(home, run).join("attempts");
    attempts.join(attempt.to_string())
}

/// What the outside knows about an attempt whose end is not recorded. Only a run without one is ready to start another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Outside {
    /// Durably issued, and nothing was launched.
    Issued,
    Executing,
    /// Everything that was launched has ended, but the outcome is not recorded.
    AwaitingOutcome,
    /// It cannot be told from here whether something still runs or what it did. `resume` finds out.
    NeedsReconciliation,
}

pub fn outside(home: &Path, run: &Run) -> Option<Outside> {
    let Some(work) = run.under_way() else {
        let unclear = matches!(run.next(), Next::CheckMerge { .. });
        return unclear.then_some(Outside::NeedsReconciliation);
    };
    debug_assert!(matches!(
        run.attempt(work.attempt),
        AttemptState::UnderWay { .. }
    ));
    let directory = attempt_directory(home, run.id(), work.attempt);
    let Ok(entries) = fs::read_dir(directory) else {
        return Some(Outside::Issued);
    };
    // A merge has no process of its own. Only the target shows what became of it.
    if work.stage == Stage::Merge {
        return Some(Outside::NeedsReconciliation);
    }
    let progress: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| supervisor::progress(&entry.path()))
        .collect();
    Some(if progress.contains(&Progress::Executing) {
        Outside::Executing
    } else if progress.contains(&Progress::Unclear) {
        Outside::NeedsReconciliation
    } else if progress.contains(&Progress::Ended) {
        Outside::AwaitingOutcome
    } else {
        Outside::Issued
    })
}

/// What keeps an attempt that nobody works on from being settled, if there is anything.
pub fn occupied(home: &Path, run: &Run) -> Option<Occupied> {
    let work = run.under_way()?;
    let directory = attempt_directory(home, run.id(), work.attempt);
    let mut entries = fs::read_dir(directory).ok()?.flatten();
    entries.find_map(|entry| supervisor::occupied(&entry.path()))
}

/// How one attempt went.
type Attempted = (End, Option<Output>);

struct Probe<'a> {
    name: String,
    checks: Vec<&'a String>,
    required: bool,
    command: &'a str,
    files: &'a BTreeSet<String>,
    seconds: u32,
}

struct Flight<'a> {
    admission: Admission<'a>,
    gaps: BTreeSet<String>,
    unready: BTreeMap<String, String>,
    probes: Vec<Execution>,
}

// Launches are serial in this fixed order. Never prepare the workspace for a gap:
// a later execution may still be using it.
fn passed_over(directory: &Path, order: &[(String, Demand)]) -> Result<BTreeSet<String>, Failure> {
    let mut gaps = BTreeSet::new();
    let mut later = false;
    for (name, _) in order.iter().rev() {
        if directory.join(name).try_exists()? {
            later = true
        } else if later {
            gaps.insert(name.clone());
        }
    }
    Ok(gaps)
}

struct Executor<'a> {
    store: &'a mut Store,
    home: &'a Path,
    user: Git,
    workspace: Workspace,
    snapshot: Snapshot,
    config: Config,
    run: Run,
    epoch: u32,
    /// A process group that has nothing to do with the run, according to a person.
    ignored: Option<u32>,
    /// The last event of the run that this process knows of, to give its own events new identifiers.
    sequence: u32,
    /// What had to be done for the current attempt because an earlier process was cut off.
    recovered: RefCell<Vec<String>>,
    /// Since the last attempt that was recorded.
    timings: RefCell<Timings>,
    refused: Cell<bool>,
}

/// Adds how long this takes.
fn timed<T>(timing: &mut Option<u64>, act: impl FnOnce() -> T) -> T {
    let begun = Instant::now();
    let result = act();
    *timing.get_or_insert_default() += begun.elapsed().as_millis() as u64;
    result
}

/// What came of one check, recorded as soon as it is known. The workspace that shows it is used for the next check.
#[derive(Serialize, Deserialize)]
struct Judged {
    status: CheckStatus,
    execution: Option<Execution>,
}

/// Works on a run until there is nothing left to do. The caller holds the run. A person can say that a process group has
/// nothing to do with it.
pub fn work(
    store: &mut Store,
    home: &Path,
    run: &str,
    report: &mut dyn FnMut(&str),
    hold: &Hold,
    ignored: Option<u32>,
) -> Result<Run, Failure> {
    let epoch = store.take_over(run)?;
    let (state, repository, sequence) = store.open_run(run)?;
    let ended = matches!(state.status(), Status::Completed | Status::Stopped);
    // A cancelled run may still have something to stop, and a finished one something to remove.
    if state.next() == Next::Wait && !ended {
        return Ok(state);
    }
    let repository = repository.ok_or("the run belongs to no repository")?;
    let user = Git::at(&repository).held_by(hold.0.clone());
    let snapshot = store.snapshot(&state.process().snapshot)?;
    let config = snapshot.config()?;
    let workspace = workspace(home, &user, run, &state.process().base);
    let mut timings = Timings::default();
    if !ended {
        timed(&mut timings.workspace, || workspace.prepare(&user))?;
    }
    let mut executor = Executor {
        store,
        home,
        user,
        workspace,
        snapshot,
        config,
        run: state,
        epoch,
        ignored,
        sequence,
        recovered: RefCell::default(),
        timings: timings.into(),
        refused: Cell::new(false),
    };
    match executor.drive(report) {
        Ok(()) => {}
        // Something of an earlier attempt may still be at work in the workspace. The attempt is still under way, so the next
        // process looks again.
        Err(e) if e.is::<Occupied>() => return Ok(executor.run),
        Err(e) => return Err(e),
    }
    if matches!(executor.run.status(), Status::Completed | Status::Stopped) {
        executor.clean_up(report);
    }
    Ok(executor.run)
}

fn workspace(home: &Path, user: &Git, run: &str, base: &str) -> Workspace {
    let clone = clone_directory(home, &user.directory().to_string_lossy());
    Workspace::of(user, &clone, &run_directory(home, run), run, base)
}

/// The process that a definition of the target stands for, or why a run cannot use it.
pub fn usable(user: &Git, definition: &Definition) -> Result<Process, String> {
    let base = definition.base.as_ref().ok_or("no base")?;
    workspace::check_supported(user, base).map_err(|e| e.to_string())?;
    let environment = Digest::of(&(std::env::consts::OS, std::env::consts::ARCH));
    let process = definition.snapshot.process(base, environment);
    process.map_err(|problem| problem.to_string())
}

/// Whether agents and checks can run on this machine, for the user's repository.
pub fn confinable(user: &Git, home: &Path) -> Result<(), String> {
    let place = tempfile::tempdir().map_err(|e| e.to_string())?;
    boundary(user, home, place.path(), place.path(), None, None)?.try_out()
}

/// Whether the CLI of every role can be started, with a login that is not paid for by use. No model is asked.
pub fn startable(user: &Git, home: &Path, config: &Config) -> Result<(), String> {
    let place = tempfile::tempdir().map_err(|e| e.to_string())?;
    // On Linux, what is writable within the boundary has to exist.
    fs::create_dir(place.path().join(RETURNED)).map_err(|e| e.to_string())?;
    let runtimes = config.runtimes.iter();
    let used =
        runtimes.filter(|(name, _)| config.roles.all().iter().any(|(_, r)| r.runtime == **name));
    let mut examined = Vec::new();
    for (name, runtime) in used {
        let kind = runtime.kind;
        if kind == RuntimeKind::Mock || examined.contains(&kind) {
            continue;
        }
        examined.push(kind);
        // With several accounts, the one that the first turn would use. If none can be used now, that turn waits.
        let accounts = Settings::read(home)?.claude_accounts;
        let account = match accounts.filter(|_| kind == RuntimeKind::ClaudeCode) {
            None => None,
            Some(accounts) => match accounts::peek(home, &accounts, accounts::now()) {
                Err(e) => return Err(format!("runtimes.{name}: {e}")),
                Ok(Choice::NoneEligible(_)) => continue,
                Ok(Choice::Eligible { alias, .. }) => {
                    let login = accounts::confined(&user_home()?, &alias);
                    Some((login.map_err(|e| format!("runtimes.{name}: {e}"))?, alias))
                }
            },
        };
        let login = account.as_ref().map(|(login, _)| login.as_path());
        let boundary = boundary(user, home, place.path(), place.path(), Some(kind), login)?;
        cli::examine(kind, &boundary).map_err(|reason| match &account {
            Some((_, alias)) => format!("runtimes.{name}: Claude account `{alias}`: {reason}"),
            None => format!("runtimes.{name}: {reason}"),
        })?;
    }
    Ok(())
}

/// The home directory of the user, where the logins of accounts are.
fn user_home() -> Result<PathBuf, String> {
    let variables = boundary::variables();
    let home = variables.get("HOME").filter(|home| !home.is_empty());
    let home = home.ok_or("`HOME` is not set, so no Claude account can be found")?;
    Ok(PathBuf::from(home))
}

/// The boundary for a command in this workspace. An agent can read the directory of its attempt, but only write its answer.
fn boundary(
    user: &Git,
    home: &Path,
    workspace: &Path,
    directory: &Path,
    agent: Option<RuntimeKind>,
    account: Option<&Path>,
) -> Result<Boundary, String> {
    let worktrees = merge::worktrees(user).map_err(|e| e.to_string())?;
    let worktrees = worktrees.iter().map(|git| git.directory());
    let checkouts = worktrees.chain([user.directory()]);
    let (mut writable, mut readable) = (vec![workspace.to_path_buf()], Vec::new());
    if agent.is_some() {
        writable.push(directory.join(RETURNED));
        readable.push(directory.to_path_buf());
    }
    let stage = boundary::Stage {
        state: home,
        checkouts: checkouts.map(Path::to_path_buf).collect(),
        workspace,
        writable,
        readable,
        agent,
        account,
    };
    Boundary::new(&stage, &boundary::variables())
}

/// How often a refresh is prepared if the target moves each time meanwhile.
const PREPARATIONS: u32 = 3;

/// What became of the target when a refresh was prepared. None of it counts yet.
enum Prepared {
    /// The target is at the base of the run again.
    Unchanged,
    /// The run cannot continue on it, for this reason.
    Unusable(String),
    Refreshed {
        process: Box<Process>,
        outcome: Refresh,
        /// What the run continues with.
        with: Box<(Workspace, Snapshot, Config)>,
    },
}

impl Executor<'_> {
    fn drive(&mut self, report: &mut dyn FnMut(&str)) -> Result<(), Failure> {
        loop {
            match self.run.next() {
                Next::Run(work) => {
                    let id = format!("{}/{}/started", self.run.id(), work.attempt);
                    if !self.deliver(id, Event::Started(work.clone()), None)? {
                        return Err("the attempt was started by another process".into());
                    }
                    fault::point("attempt-started");
                    report(&format!("{} {} ...", work.attempt, work.stage.name()));
                    self.conclude(&work, report)?;
                }
                Next::Await(work) => {
                    let name = work.stage.name();
                    report(&format!("{} {name}: continuing ...", work.attempt));
                    self.conclude(&work, report)?;
                }
                Next::Wait => match self.run.under_way().cloned() {
                    Some(work) => self.conclude(&work, report)?,
                    None => return Ok(()),
                },
                Next::ReadTarget { evidence } => {
                    let reference = branch(&self.config.target);
                    let event = match self.user.commit(&reference)? {
                        Some(now) => {
                            let moved = now != self.run.process().base;
                            Event::TargetRead { evidence, moved }
                        }
                        None => {
                            let problem = Some(self.no_target());
                            Event::NotRefreshed { evidence, problem }
                        }
                    };
                    self.observe(event)?;
                }
                Next::CheckMerge { .. } => self.check_merge(report)?,
                Next::Refresh { evidence } => self.refresh(evidence, report)?,
            }
        }
    }

    /// Continues on the latest target. Until that is recorded, nothing that counts has changed, so the next process begins
    /// again, with whatever the target is then.
    ///
    /// Preparing takes a while, and the target may move meanwhile, or back to where it was. So it is read once more at the
    /// end, and an answer about any other commit is dropped. That read decides: whatever happens to the target after it
    /// comes after the refresh, and is found when the target is read next, at the latest by the merge.
    fn refresh(&mut self, evidence: Digest, report: &mut dyn FnMut(&str)) -> Result<(), Failure> {
        fault::point("refresh-begun");
        let target = self.config.target.clone();
        let reference = branch(&target);
        for _ in 0..PREPARATIONS {
            let tip = self.user.commit(&reference)?;
            let prepared = self.prepare_refresh(&target, report)?;
            fault::point("refresh-prepared");
            let resolved = match &prepared {
                Prepared::Unchanged => Some(&self.run.process().base),
                Prepared::Refreshed { process, .. } => Some(&process.base),
                // It may not even have a commit.
                Prepared::Unusable(_) => tip.as_ref(),
            };
            if self.user.commit(&reference)?.as_ref() != resolved {
                report(&format!("`{target}` has moved meanwhile"));
                continue;
            }
            match prepared {
                Prepared::Unchanged => {
                    let base = &self.run.process().base;
                    report(&format!("`{target}` is at {base} again"));
                    let problem = None;
                    self.observe(Event::NotRefreshed { evidence, problem })?;
                }
                Prepared::Unusable(_) if tip.is_none() => {
                    let problem = Some(self.no_target());
                    self.observe(Event::NotRefreshed { evidence, problem })?;
                }
                Prepared::Unusable(reason) => self.cannot_refresh(evidence, &reason)?,
                Prepared::Refreshed {
                    process,
                    outcome,
                    with,
                } => {
                    let refreshed = Event::Refreshed {
                        evidence,
                        process,
                        outcome,
                    };
                    if self.observe(refreshed)? {
                        (self.workspace, self.snapshot, self.config) = *with;
                    }
                    fault::point("refresh-recorded");
                }
            }
            return Ok(());
        }
        // Nothing would ever end this, or be recorded about it, if it went on like that.
        let reason = format!("it moved {PREPARATIONS} times while that was prepared");
        self.cannot_refresh(evidence, &reason)
    }

    /// A merge finds that the target has moved even then, but that is no reason for a refresh.
    fn target_is_gone(&self) -> bool {
        matches!(self.user.commit(&branch(&self.config.target)), Ok(None))
    }

    /// No other branch takes its place, whatever is checked out now.
    fn no_target(&self) -> String {
        format!(
            "the target branch `{}` does not exist any more. `resume` looks for it again",
            self.config.target
        )
    }

    fn cannot_refresh(&mut self, evidence: Digest, reason: &str) -> Result<(), Failure> {
        let target = &self.config.target;
        let problem = Some(format!(
            "`{target}` has moved, and the run cannot continue on it: {reason}"
        ));
        self.observe(Event::NotRefreshed { evidence, problem })?;
        Ok(())
    }

    fn prepare_refresh(
        &self,
        target: &str,
        report: &mut dyn FnMut(&str),
    ) -> Result<Prepared, Failure> {
        let candidate = self.run.candidate().ok_or("there is no candidate")?;
        let earlier = &self.run.process().base;
        // The definition comes from the target alone, whatever the candidate has made of it.
        let definition = match git::definition(&self.user, Some(target)) {
            Ok(definition) => definition,
            Err(problems) => {
                let problems: Vec<_> = problems.iter().map(|p| p.to_string()).collect();
                return Ok(Prepared::Unusable(problems.join("; ")));
            }
        };
        if definition.base.as_ref() == Some(earlier) {
            return Ok(Prepared::Unchanged);
        }
        let process = match usable(&self.user, &definition) {
            Ok(process) => process,
            Err(reason) => return Ok(Prepared::Unusable(reason)),
        };
        if let Err(reason) = startable(&self.user, self.home, &definition.config) {
            return Ok(Prepared::Unusable(reason));
        }
        let base = &process.base;
        report(&format!("`{target}` has moved to {base}: refreshing ..."));
        self.store.save_snapshot(&definition.snapshot)?;
        fault::point("refresh-resolved");
        let workspace = workspace(self.home, &self.user, self.run.id(), base);
        let Definition {
            snapshot, config, ..
        } = definition;
        let refreshed = timed(&mut self.timings.borrow_mut().workspace, || {
            workspace.refresh(&self.user, &candidate.commit, earlier)
        });
        let outcome = match refreshed? {
            Ok(Combined::Merged(commit)) => {
                let described = workspace.describe(commit, &snapshot, &config)?;
                described.map(Refresh::Merged)
            }
            Ok(Combined::Conflicts(paths)) => Ok(Refresh::Conflicts(paths)),
            Err(refusal) => Err(refusal),
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(reason) => return Ok(Prepared::Unusable(reason)),
        };
        report(&match &outcome {
            Refresh::Merged(candidate) => format!("candidate {}", candidate.commit),
            Refresh::Conflicts(paths) => {
                let paths: Vec<_> = paths.iter().map(String::as_str).collect();
                format!("conflicts for the implementer: {}", paths.join(", "))
            }
        });
        Ok(Prepared::Refreshed {
            process: Box::new(process),
            outcome,
            with: Box::new((workspace, snapshot, config)),
        })
    }

    /// A failure changes nothing about the run. `resume` tries again.
    fn clean_up(&self, report: &mut dyn FnMut(&str)) {
        match self.workspace.clean_up() {
            Ok(None) => {}
            Ok(Some(kept)) => {
                report("removed the workspaces");
                for (name, commit) in kept {
                    report(&format!("kept {name} as commit {commit}"));
                }
            }
            Err(e) => report(&format!(
                "the workspaces were NOT removed, and `resume` tries again: {e}"
            )),
        }
    }

    /// Carries out an attempt whose start is recorded, and records its end.
    fn conclude(&mut self, work: &Work, report: &mut dyn FnMut(&str)) -> Result<(), Failure> {
        self.refused.set(false);
        let (end, output) = self.attempt(work)?;
        let kind = failure(&end);
        let name = work.stage.name();
        report(&format!("{} {name}: {}", work.attempt, summary(&end)));
        let id = format!("{}/{}/finished", self.run.id(), work.attempt);
        let finished = Event::Finished {
            attempt: work.attempt,
            end,
            flags: output.iter().flat_map(|o| o.flags.clone()).collect(),
        };
        fault::point("attempt-ended");
        let new = self.deliver(id, finished, output)?;
        fault::point("attempt-recorded");
        // An answer can be complete in its form, and still leave open what it had to say.
        let rejected = self.run.failures().contains_key(&work.attempt);
        if let Some(kind) = kind
            .or(rejected.then_some("unanswered"))
            .filter(|_| new && !self.refused.get())
        {
            self.note(work, kind);
        }
        Ok(())
    }

    /// Notes that a turn of an agent has failed, for whoever improves the program.
    fn note(&self, work: &Work, kind: &str) {
        if matches!(work.stage, Stage::Test | Stage::PreMerge | Stage::Merge) {
            return;
        }
        let (_, role) = self.role(work.stage);
        let version = attempt_directory(self.home, self.run.id(), work.attempt).join(CLI_VERSION);
        let failed = diagnostics::Turn {
            kind,
            runtime: self.config.runtimes[&role.runtime].kind,
            runtime_version: fs::read_to_string(version).ok(),
            stage: work.stage.name(),
        };
        diagnostics::failed(self.home, failed, self.run.id(), work.attempt);
    }

    /// Whether this process is still to go on. Fails if another one has taken over.
    fn standing(&self) -> Result<Standing, Failure> {
        let run = self.run.id();
        if self.store.epoch(run)? != self.epoch {
            return Err(crate::store::Error::NotOwner.into());
        }
        Ok(match self.store.load(run)?.is_cancelled() {
            true => Standing::Cancelled,
            false => Standing::Wanted,
        })
    }

    /// Returns whether the event is new.
    fn deliver(
        &mut self,
        id: String,
        event: Event,
        output: Option<Output>,
    ) -> Result<bool, Failure> {
        let applied = self.store.apply(&Delivery {
            run: self.run.id().into(),
            id,
            epoch: Some(self.epoch),
            event,
            output,
        })?;
        self.run = applied.run;
        self.sequence = self.sequence.max(applied.sequence);
        Ok(!applied.repeated)
    }

    /// Returns whether the event counts. It does not if a person has decided something meanwhile.
    fn observe(&mut self, event: Event) -> Result<bool, Failure> {
        let id = format!("{}/observed/{}", self.run.id(), self.sequence + 1);
        let refused = match self.deliver(id, event, None) {
            Ok(new) => return Ok(new),
            Err(e) => match e.downcast_ref() {
                Some(store::Error::Refused(_)) => e,
                _ => return Err(e),
            },
        };
        let run = self.store.load(self.run.id())?;
        if run == self.run {
            return Err(refused);
        }
        self.run = run;
        Ok(false)
    }

    /// Fails only if it is unknown what became of the attempt. Its end is then not reported, and the next process looks
    /// again.
    fn attempt(&self, work: &Work) -> Result<Attempted, Failure> {
        let directory = attempt_directory(self.home, self.run.id(), work.attempt);
        fs::create_dir_all(&directory)?;
        self.recovered.borrow_mut().clear();
        let (end, output) = self.carry_out(work, &directory)?;
        // What is kept was written down in the clone at once, so it includes what an earlier process found.
        let (kept, recovered) = (self.workspace.kept(work.attempt)?, self.recovered.take());
        let timings = self.timings.take();
        if output.is_none() && kept.is_empty() && recovered.is_empty() {
            return Ok((end, None));
        }
        let output = output.unwrap_or_else(|| self.output(work));
        Ok((
            end,
            Some(Output {
                kept,
                recovered,
                timings,
                ..output
            }),
        ))
    }

    fn refusal(&self, reason: Refusal) -> End {
        self.refused.set(true);
        reason.end()
    }

    fn carry_out(&self, work: &Work, directory: &Path) -> Result<Attempted, Failure> {
        let trigger = match work.stage {
            Stage::Test => Some(RunOn::PostImplementation),
            Stage::PreMerge => Some(RunOn::PreMerge),
            Stage::Merge => return self.merge(work, directory),
            Stage::Verdict | Stage::Approve => {
                return Err("the engine decides this by itself".into());
            }
            _ => None,
        };
        let mut required = Demand::default();
        let mut groups = Vec::<Probe>::new();
        let mut commands = Vec::new();
        for (name, check) in &self.config.checks {
            if !trigger.map_or(check.required, |t| check.run_on.contains(&t)) {
                continue;
            }
            if trigger.is_some() {
                commands.push((name.clone(), Demand::of(check)))
            }
            if check.required {
                required = required.peak(Demand::of(check))
            }
            let Some(command) = check.requires.as_ref().and_then(|r| r.command.as_deref()) else {
                continue;
            };
            if let Some(group) = groups.iter_mut().find(|g| {
                g.command == command
                    && g.files == &check.trusted_files
                    && g.seconds == check.timeout.seconds
            }) {
                group.required |= check.required;
                group.checks.push(name);
            } else {
                groups.push(Probe {
                    name: format!("ready.{name}"),
                    checks: vec![name],
                    required: check.required,
                    command,
                    files: &check.trusted_files,
                    seconds: check.timeout.seconds,
                });
            }
        }
        groups.sort_by_key(|g| !g.required);
        if trigger.is_none() {
            commands.push((self.role(work.stage).0.into(), Demand::default()))
        }
        let order = groups
            .iter()
            .map(|g| (g.name.clone(), Demand::default()))
            .chain(commands)
            .collect::<Vec<_>>();
        let mut flight = Flight {
            admission: Admission::new(self.home, self.run.id(), work.attempt, required),
            gaps: passed_over(directory, &order)?,
            unready: BTreeMap::new(),
            probes: Vec::new(),
        };
        for (name, demand) in &order {
            let place = directory.join(name);
            if supervisor::progress(&place) == Progress::Executing
                || supervisor::occupied(&place).is_some()
            {
                flight.admission.restore(*demand)?;
            }
        }
        let (end, mut output) =
            if let Some(end) = self.preflight(work, directory, &groups, &mut flight)? {
                self.refused.set(true);
                (end, None)
            } else if let Some(trigger) = trigger {
                self.checks(work, trigger, directory, &mut flight)?
            } else {
                self.agent(work, directory, &mut flight.admission)?
            };
        flight.admission.release()?;
        if !flight.probes.is_empty() {
            let out = output.get_or_insert_with(|| self.output(work));
            flight.probes.append(&mut out.executions);
            out.executions = flight.probes;
        }
        Ok((end, output))
    }

    fn shell(&self, work: &Work, name: &str, command: &str, seconds: u32) -> supervisor::Request {
        supervisor::Request {
            name: name.into(),
            shown: command.into(),
            program: "sh".into(),
            arguments: vec!["-c".into(), command.into()],
            directory: self.workspace.check.clone(),
            environment: self.environment(work),
            seconds,
            input: None,
            output: None,
            boundary: Vec::new(),
            withheld: BTreeSet::new(),
            observe_only: false,
        }
    }

    fn preflight(
        &self,
        work: &Work,
        directory: &Path,
        groups: &[Probe],
        flight: &mut Flight,
    ) -> Result<Option<End>, Failure> {
        let base = &self.run.process().base;
        for group in groups {
            let name = &group.name;
            let setup = |why: String| {
                Refusal::Setup(format!(
                    "check `{}` is not ready: `{}` {why}",
                    group.checks[0], group.command
                ))
            };
            let prepare = || -> Result<(), Failure> {
                self.show(base)?;
                let tree = self.workspace.overlaid(base, group.files)?;
                self.fill(&self.workspace.clone.tree(base)?, &tree)
            };
            let outcome = if flight.gaps.contains(name) {
                Some(Outcome::NotStarted(
                    "probe was not started before interruption".into(),
                ))
            } else {
                let request = self.shell(work, name, group.command, group.seconds);
                if directory.join(name).try_exists()? {
                    self.execute(directory, request, None, None)?
                } else {
                    if self.standing()? == Standing::Cancelled {
                        return Ok(Some(End::Interrupted));
                    }
                    if let Err(reason) = flight.admission.admit()? {
                        return Ok(Some(reason.end()));
                    }
                    match prepare() {
                        Ok(()) => self.execute(directory, request, None, None)?,
                        Err(e) => Some(Outcome::NotStarted(e.to_string())),
                    }
                }
            };
            let reason = match outcome {
                Some(Outcome::Forestalled) => Refusal::withdrawn(name),
                Some(Outcome::NeverBegan) | None => return Ok(Some(End::Interrupted)),
                Some(Outcome::NotStarted(why)) => setup(why),
                Some(Outcome::Ran(execution)) => {
                    let code = execution.code;
                    let ending = execution.ending;
                    flight.probes.push(execution);
                    match (ending, code) {
                        (Ending::Exited, Some(0)) => continue,
                        (Ending::Cancelled | Ending::Unseen, _) => {
                            return Ok(Some(End::Interrupted));
                        }
                        (Ending::Exited, Some(n)) => setup(format!("exited with code {n}")),
                        (Ending::Exited, None) => setup("ended by a signal".into()),
                        _ => setup("reached the time limit".into()),
                    }
                }
            };
            if group.required {
                return Ok(Some(reason.end()));
            }
            for check in &group.checks {
                flight.unready.insert((*check).clone(), reason.reason());
            }
        }
        Ok(None)
    }

    /// Runs a command within its boundary, or waits for it if it was launched before. `None` means that it is not wanted any
    /// more. A turn on an account has its login, and is launched only if the account is not held then.
    fn execute(
        &self,
        directory: &Path,
        mut request: supervisor::Request,
        agent: Option<RuntimeKind>,
        account: Option<(&Path, &Binding)>,
    ) -> Result<Option<Outcome>, Failure> {
        let place = &directory.join(&request.name);
        if !place.exists() {
            if self.standing()? == Standing::Cancelled {
                return Ok(None);
            }
            if fault::no_boundary(&request.name) {
                return Ok(Some(Outcome::NotStarted("no boundary".into())));
            }
            let workspace = &request.directory;
            let login = account.map(|(login, _)| login);
            match boundary(&self.user, self.home, workspace, directory, agent, login) {
                Ok(boundary) => request.confine(boundary),
                Err(reason) => return Ok(Some(Outcome::NotStarted(reason))),
            }
            if let Some((_, binding)) = account {
                let gate =
                    |place: &Path| accounts::board(self.home, binding, place, accounts::now());
                let mut recovered = self.recovered.borrow_mut();
                let standing = || self.standing();
                let ignored = self.ignored;
                let outcome = supervisor::run_gated(
                    place,
                    &request,
                    &standing,
                    ignored,
                    &mut recovered,
                    &gate,
                );
                return outcome.map(Some);
            }
        }
        let mut recovered = self.recovered.borrow_mut();
        supervisor::run(
            place,
            &request,
            &|| self.standing(),
            self.ignored,
            &mut recovered,
        )
        .map(Some)
    }

    /// The commit that a stage is about. Plans are made for the base.
    fn commit(&self, stage: Stage) -> &str {
        match self.run.candidate() {
            Some(candidate) if stage > Stage::Implement => &candidate.commit,
            _ => &self.run.process().base,
        }
    }

    fn output(&self, work: &Work) -> Output {
        Output {
            work: work.clone(),
            snapshot: self.run.process().snapshot.clone(),
            base: self.run.process().base.clone(),
            candidate: self.run.candidate().map(|c| c.commit.clone()),
            agent: None,
            result: None,
            flags: BTreeSet::new(),
            notes: Default::default(),
            summary: None,
            executions: Vec::new(),
            kept: BTreeMap::new(),
            files: None,
            timings: Timings::default(),
            resolution: None,
            recovered: Vec::new(),
            merge: None,
        }
    }

    // Agents

    fn role(&self, stage: Stage) -> (&'static str, &Role) {
        let roles = &self.config.roles;
        match stage {
            Stage::Plan => ("planner", &roles.planner),
            Stage::CheckPlan => ("plan_checker", &roles.plan_checker),
            Stage::Review => ("reviewer", &roles.reviewer),
            Stage::Challenge => ("challenger", &roles.challenger),
            Stage::ArbitratePlan | Stage::Arbitrate => ("arbiter", &roles.arbiter),
            _ => ("implementer", &roles.implementer),
        }
    }

    fn agent(
        &self,
        work: &Work,
        directory: &Path,
        admission: &mut Admission,
    ) -> Result<Attempted, Failure> {
        let mut output = self.output(work);
        let commit = self.commit(work.stage);
        let (name, _) = self.role(work.stage);
        if !directory.join(name).exists() {
            if self.standing()? == Standing::Cancelled {
                return Ok((End::Interrupted, None));
            }
            if let Err(reason) = admission.admit()? {
                return Ok((self.refusal(reason), None));
            }
            let prepared = timed(&mut self.timings.borrow_mut().workspace, || {
                self.prepare(work, commit, directory)
            });
            if let Err(e) = prepared {
                return Ok(not_started(e));
            }
            fault::point("workspace-prepared");
        }
        // The workspace may be in use already, so this is not found out again.
        if let Ok(resolution) = fs::read(directory.join(RESOLVED)) {
            output.resolution = Some(serde_json::from_slice(&resolution)?);
        }
        let tree = self.workspace.clone.tree(commit)?;
        let returned = self.launch(work, directory, &mut output)?;
        let mut returned = match returned {
            Ok(answer) if work.stage == Stage::Implement => {
                self.candidate(work, answer, &mut output)
            }
            Ok(answer) => Ok(answer.result),
            Err(end) => Err(end),
        };
        if work.stage != Stage::Implement {
            // Whatever became of the turn, the next one would remove these files.
            let disturbed = self.disturbed(work, commit, &tree, &output);
            if let (Some(reason), Ok(_)) = (disturbed, &returned) {
                let reason = format!("the {name} must not change the workspace, but it {reason}");
                returned = Err(End::Incomplete(reason));
            }
        }
        let sources = Sources {
            run: &self.run,
            clone: &self.workspace.clone,
            commit,
            artifact: &|digest| self.has_artifact(digest),
        };
        for feedback in &mut output.notes.feedback {
            sources.resolve(&mut feedback.evidence);
        }
        match returned {
            Ok(mut result) => {
                for evidence in result.iter_mut().flat_map(StageResult::evidence_mut) {
                    sources.resolve(evidence);
                }
                output.result = result;
                Ok(ended(output))
            }
            // What it did and what it warned of is kept.
            Err(end) => {
                let ran = !output.executions.is_empty();
                Ok((end, ran.then_some(output)))
            }
        }
    }

    /// The candidate that conflicted with the current base, and the paths recorded at refresh.
    fn conflicted(&self) -> Option<(&str, &BTreeSet<String>)> {
        let base = &self.run.process().base;
        let mut requests = self.run.requests().iter().rev();
        requests.find_map(|request| match &request.cause {
            Cause::BaseConflict {
                base: with,
                candidate,
                paths,
            } if with == base => Some((candidate.as_str(), paths)),
            _ => None,
        })
    }

    /// Prepares the workspace of a stage.
    fn prepare(&self, work: &Work, commit: &str, directory: &Path) -> Result<(), Failure> {
        if work.stage != Stage::Implement {
            if let Some((earlier, paths)) =
                self.conflicted().filter(|_| work.stage == Stage::Review)
            {
                let resolution = self.workspace.resolution(earlier, commit, Some(paths))?;
                write_whole(&directory.join(RESOLVED), &resolution)?;
            }
            if work.stage == Stage::Review {
                write_whole(&directory.join(COMPARED), &self.compared()?)?;
            }
            return self.workspace.show(commit);
        }
        let last = self.run.candidate().map(|c| c.commit.as_str());
        let name = format!("{}-work", work.attempt);
        let recovered = &mut self.recovered.borrow_mut();
        self.workspace
            .repair_work(last.unwrap_or(commit), &name, recovered)
    }

    /// What is known about the files of the candidates that were made since the last review, or about the latest one if there
    /// was a review since. A file that nobody has expected stays in the next candidates, whose implementers say nothing
    /// about it. An answer that the engine rejected was no review.
    fn compared(&self) -> Result<Vec<Compared>, Failure> {
        let history = self.store.history(self.run.id())?;
        let mut compared = Vec::new();
        for artifact in history.iter().rev().filter_map(|r| r.artifact.as_ref()) {
            let Body::Output(output) = self.store.artifact(artifact)?.body else {
                continue;
            };
            let mut accepted = self.run.evidence().iter();
            let reviewed = output.work.stage == Stage::Review
                && accepted.any(|evidence| evidence.attempt == output.work.attempt);
            if reviewed && !compared.is_empty() {
                break;
            }
            compared.extend(output.files.map(|files| Compared {
                attempt: output.work.attempt,
                files,
            }));
        }
        compared.reverse();
        Ok(compared)
    }

    /// Runs the agent, and adds whatever it returned to the output. The inner error says how the attempt ends if the turn was
    /// not complete.
    fn launch(
        &self,
        work: &Work,
        directory: &Path,
        output: &mut Output,
    ) -> Result<Result<runtime::Answer, End>, Failure> {
        let (name, role) = self.role(work.stage);
        let definition = &self.config.runtimes[&role.runtime];
        let kind = definition.kind;
        let workspace = match work.stage {
            Stage::Implement => &self.workspace.work,
            _ => &self.workspace.check,
        };
        let place = directory.join(name);
        // With several accounts, a turn uses the one that it is bound to, or else the first that may be used now.
        let mut account = None;
        let continues = if place.exists() {
            match accounts::binding(&place)? {
                Some(binding) => account.insert(binding).continues.clone(),
                None => self.cut_off(work, None)?,
            }
        } else {
            let accounts = match kind {
                RuntimeKind::ClaudeCode => match Settings::read(self.home) {
                    Ok(settings) => settings.claude_accounts,
                    Err(reason) => return Ok(Err(End::Blocked(reason))),
                },
                _ => None,
            };
            match accounts.map(|accounts| accounts::select(self.home, &accounts, accounts::now())) {
                None => self.cut_off(work, None)?,
                Some(Err(e)) => return Ok(Err(End::Blocked(e.to_string()))),
                Some(Ok(Choice::NoneEligible(reason))) => {
                    let reason = format!("no eligible Claude account: {reason}");
                    return Ok(Err(self.refusal(Refusal::Capacity(reason))));
                }
                Some(Ok(Choice::Eligible { alias, generation })) => {
                    let continues = self.cut_off(work, Some(&alias))?;
                    let state = self.home.to_path_buf();
                    let binding = Binding {
                        alias,
                        generation,
                        continues,
                        state,
                    };
                    account.insert(binding).continues.clone()
                }
            }
        };
        let mut login = None;
        if !place.exists() {
            if let Err(e) = self.instruct(work, directory, continues.is_some()) {
                return Ok(Err(End::FailedToStart(e.to_string())));
            }
            // The login can have changed since the run was started, and the CLI as well. Neither another account is tried,
            // nor is anything that the CLI said about the login shown.
            if kind != RuntimeKind::Mock {
                let named = |reason: String| match &account {
                    Some(binding) => {
                        let alias = &binding.alias;
                        format!(
                            "runtimes.{}: Claude account `{alias}`: {reason}",
                            role.runtime
                        )
                    }
                    None => reason,
                };
                if let Some(binding) = &account {
                    let confined =
                        user_home().and_then(|home| accounts::confined(&home, &binding.alias));
                    match confined {
                        Ok(confined) => login = Some(confined),
                        Err(reason) => {
                            let reason = format!("runtimes.{}: {reason}", role.runtime);
                            return Ok(Err(End::Blocked(reason)));
                        }
                    }
                }
                let account = login.as_deref();
                let boundary = boundary(
                    &self.user,
                    self.home,
                    workspace,
                    directory,
                    Some(kind),
                    account,
                );
                match boundary.and_then(|boundary| cli::examine(kind, &boundary)) {
                    Ok(version) => fs::write(directory.join(CLI_VERSION), version)?,
                    Err(reason) => return Ok(Err(End::Blocked(named(reason)))),
                }
            }
        }
        let output_file = match kind {
            RuntimeKind::Mock => "output.json",
            _ => "events.jsonl",
        };
        let returned = directory.join(RETURNED).join(output_file);
        let invocation = runtime::invocation(
            kind,
            &runtime::Turn {
                stage: work.stage,
                number: self.turn(work.stage)?,
                model: definition.model.as_deref(),
                research: self.config.research,
                continues: continues.as_deref(),
                prompt: &directory.join(briefing::PROMPT),
                schema: &directory.join(briefing::SCHEMA),
                script: &directory.join(SCRIPT),
                output: &returned,
            },
        )?;
        // What a reviewer is told besides.
        let told = [(RESOLUTION, RESOLVED), (FILES, COMPARED)];
        let told = told.map(|(name, file)| (name, directory.join(file)));
        let told = told.iter().filter(|(_, file)| file.exists());
        let told = told.map(|(name, file)| (name.to_string(), file.to_string_lossy().into()));
        let environment = self.environment(work).into_iter().chain(told);
        let request = supervisor::Request {
            name: name.into(),
            shown: role.runtime.clone(),
            program: invocation.program,
            arguments: invocation.arguments,
            directory: workspace.clone(),
            environment: environment.chain(invocation.environment).collect(),
            seconds: role.timeout.seconds,
            input: invocation.input,
            output: invocation.output,
            boundary: Vec::new(),
            withheld: BTreeSet::new(),
            observe_only: false,
        };
        let bound = login.as_deref().zip(account.as_ref());
        let execution = match self.execute(directory, request, Some(kind), bound)? {
            Some(Outcome::Forestalled) => {
                let refusal = match &account {
                    // The record does not say which of these it was.
                    Some(binding) => Refusal::Capacity(format!(
                        "the launch on Claude account `{}` was withdrawn before it began: the account may have been \
                         held or released since it was selected, its ledger may be unreadable, or the launch was given \
                         up while the run was interrupted",
                        binding.alias
                    )),
                    None => Refusal::withdrawn(name),
                };
                return Ok(Err(self.refusal(refusal)));
            }
            Some(Outcome::Ran(execution)) => execution,
            Some(Outcome::NotStarted(reason)) => return Ok(Err(End::FailedToStart(reason))),
            Some(Outcome::NeverBegan) | None => return Ok(Err(End::Interrupted)),
        };
        let read = runtime::read(kind, &returned, work.stage, execution.code);
        output.flags.extend(read.flags);
        output.notes.add(read.notes, self.config.limits.feedback);
        let session = read.session.or(continues.clone());
        output.agent = Some(Agent {
            runtime: role.runtime.clone(),
            model: read.model.or(definition.model.clone()),
            version: read
                .version
                .or_else(|| fs::read_to_string(directory.join(CLI_VERSION)).ok()),
            usage: match &session {
                Some(session) => self.unreported(session, read.usage)?,
                None => read.usage,
            },
            session,
        });
        let logs = [&execution.stdout.file, &execution.stderr.file].map(String::from);
        let ending = execution.ending;
        output.executions.push(execution);
        let lost = |reason: &String| {
            let complained = fs::read(&logs[1]).unwrap_or_default();
            continues.is_some()
                && (cli::lacks_session(reason)
                    || cli::lacks_session(&String::from_utf8_lossy(&complained)))
        };
        let answer = match (ending, read.answer) {
            (Ending::Cancelled | Ending::Unseen, _) => Err(End::Interrupted),
            (_, Err(Failed::UsageLimited { resets_at })) => Err(End::UsageLimited { resets_at }),
            (Ending::TimedOut, _) => Err(End::Incomplete("the time limit was reached".into())),
            (Ending::Exited, Err(Failed::Incomplete(reason))) => Err(End::Incomplete(reason)),
            (Ending::Exited, Err(Failed::Unknown(reason))) if lost(&reason) => Err(
                End::Incomplete("the session that was cut off could not be continued".into()),
            ),
            (Ending::Exited, Err(Failed::Unknown(reason))) => Err(End::Blocked(format!(
                "`{}` {reason}. Its output is in {} and {}",
                role.runtime, logs[0], logs[1]
            ))),
            (Ending::Exited, Ok(answer)) => Ok(answer),
        };
        output.summary = answer
            .as_ref()
            .ok()
            .and_then(|answer| answer.summary.clone());
        // Until this is recorded, the end is not, so whoever settles the turn again records it.
        if let (Some(binding), Err(End::UsageLimited { resets_at })) = (&account, &answer) {
            accounts::hold(self.home, binding, resets_at.as_deref(), accounts::now())?;
        }
        Ok(answer)
    }

    /// The outputs of ended attempts, the latest first. `None` if there is none, or if it is damaged.
    fn ended(&self) -> Result<Vec<(End, Option<Output>)>, Failure> {
        let history = self.store.history(self.run.id())?;
        let ended = history.into_iter().rev().filter_map(|recorded| {
            let Entry::Event(Event::Finished { end, .. }) = recorded.entry else {
                return None;
            };
            let artifact = recorded.artifact.and_then(|d| self.store.artifact(&d).ok());
            Some(match artifact.map(|artifact| artifact.body) {
                Some(Body::Output(output)) => (end, Some(*output)),
                _ => (end, None),
            })
        });
        Ok(ended.collect())
    }

    /// The session in which exactly this work was cut off, by whatever ended the turn from outside or by a usage limit. A turn
    /// that has failed by itself, or whose stage is asked for something else now, is not gone on with. Nor is one after which
    /// an agent ran on another Claude account than `alias`, or on none: it may have changed the workspace meanwhile.
    fn cut_off(&self, work: &Work, alias: Option<&str>) -> Result<Option<String>, Failure> {
        for (end, output) in self.ended()? {
            // No agent has begun.
            let Some((output, agent)) = output.and_then(|mut o| o.agent.take().map(|a| (o, a)))
            else {
                continue;
            };
            let same = Work {
                attempt: work.attempt,
                ..output.work
            };
            let cut_off = matches!(end, End::Interrupted | End::UsageLimited { .. });
            if !cut_off || same != *work || output.snapshot != self.run.process().snapshot {
                return Ok(None);
            }
            let (role, _) = self.role(output.work.stage);
            let attempt = attempt_directory(self.home, self.run.id(), output.work.attempt);
            // One that cannot be read may have been on another.
            match accounts::binding(&attempt.join(role)) {
                Ok(binding) if binding.as_ref().map(|b| b.alias.as_str()) == alias => {}
                _ => return Ok(None),
            }
            // If it was cut off before it had a session, there may be an earlier one.
            if agent.session.is_some() {
                return Ok(agent.session);
            }
        }
        Ok(None)
    }

    /// What a session has used beyond what earlier attempts have reported about it.
    fn unreported(&self, session: &str, mut total: Usage) -> Result<Usage, Failure> {
        for (_, output) in self.ended()? {
            if let Some(agent) = output.and_then(|output| output.agent)
                && agent.session.as_deref() == Some(session)
            {
                total = total.without(&agent.usage);
            }
        }
        Ok(total)
    }

    /// Writes down what the agent is told, and what the mock does.
    fn instruct(&self, work: &Work, directory: &Path, continues: bool) -> Result<(), Failure> {
        let (name, role) = self.role(work.stage);
        fs::create_dir_all(directory.join(RETURNED))?;
        let script = self.config.runtimes[&role.runtime].script.as_deref();
        let script = script.map_or("", |path| self.snapshot.file(path));
        fs::write(directory.join(SCRIPT), script)?;
        let prepared = [
            (
                RESOLVED,
                "what became of both sides when the conflict with the base was resolved",
            ),
            (
                COMPARED,
                "how the changed files compare with what the implementers say, by candidate, the latest at the end",
            ),
        ];
        let prepared = prepared.map(|(file, what)| (directory.join(file), what));
        let briefing = Briefing {
            store: self.store,
            run: &self.run,
            config: &self.config,
            clone: &self.workspace.clone,
            work,
            role: name,
            prompt: self.snapshot.file(&role.prompt),
            commit: match work.stage {
                // It continues from the latest candidate.
                Stage::Implement => self
                    .run
                    .candidate()
                    .map_or(self.commit(work.stage), |c| &c.commit),
                stage => self.commit(stage),
            },
            continues,
            prepared: prepared
                .into_iter()
                .filter(|(file, _)| file.exists())
                .collect(),
        };
        briefing.write(directory)
    }

    /// Makes the candidate from what the implementer left in the workspace.
    fn candidate(
        &self,
        work: &Work,
        answer: runtime::Answer,
        output: &mut Output,
    ) -> Result<Option<StageResult>, End> {
        let claim = Claim {
            attempt: work.attempt,
            summary: answer.summary.as_deref().unwrap_or_default(),
            files: answer.files.as_deref(),
        };
        let last = self.run.candidate().map(|c| c.commit.as_str());
        let made = timed(&mut self.timings.borrow_mut().candidate, || {
            let (snapshot, config) = (&self.snapshot, &self.config);
            let paths = self
                .conflicted()
                .filter(|(earlier, _)| Some(*earlier) == last)
                .map(|(_, paths)| paths);
            self.workspace
                .candidate(last, paths, claim, snapshot, config)
        });
        let (candidate, files) = made
            .unwrap_or_else(|e| Err(e.to_string()))
            .map_err(End::Incomplete)?;
        output.files = Some(files);
        Ok(Some(StageResult::Implement(candidate)))
    }

    /// Whether an artifact belongs to this run and can be read.
    fn has_artifact(&self, digest: &Digest) -> bool {
        let history = self.store.history(self.run.id()).unwrap_or_default();
        history.iter().any(|r| r.artifact.as_ref() == Some(digest))
            && self.store.artifact(digest).is_ok()
    }

    /// Why the result of the last execution does not count, although its processes ended well. Whoever examines the
    /// candidate may change files, to reproduce a problem. Every change is kept, and reaches nobody else.
    fn disturbed(&self, work: &Work, commit: &str, tree: &str, output: &Output) -> Option<String> {
        let last = &output.executions.last()?.name;
        let name = format!("{}-{last}", work.attempt);
        let examines = matches!(
            work.stage,
            Stage::Review | Stage::Challenge | Stage::ArbitratePlan | Stage::Arbitrate
        );
        match self.workspace.disturbed(commit, tree, &name) {
            Ok(None) => None,
            Ok(Some(found)) => (!(examines && found.only_files)).then_some(found.reason),
            Err(e) => Some(format!("left a workspace that cannot be examined: {e}")),
        }
    }

    /// How often this stage was started, including now.
    fn turn(&self, stage: Stage) -> Result<u32, Failure> {
        let history = self.store.history(self.run.id())?;
        let started = |entry: &Entry| matches!(entry, Entry::Event(Event::Started(work)) if work.stage == stage);
        Ok(history.iter().filter(|r| started(&r.entry)).count() as u32)
    }

    fn environment(&self, work: &Work) -> BTreeMap<String, String> {
        BTreeMap::from([
            (RUN.into(), self.run.id().into()),
            ("PROCESSFILE_BASE".into(), self.run.process().base.clone()),
            (ATTEMPT.into(), work.attempt.to_string()),
        ])
    }

    // Checks

    fn show(&self, commit: &str) -> Result<(), Failure> {
        let timing = &mut self.timings.borrow_mut().workspace;
        timed(timing, || self.workspace.show(commit))
    }

    fn fill(&self, present: &str, tree: &str) -> Result<(), Failure> {
        let timing = &mut self.timings.borrow_mut().workspace;
        timed(timing, || self.workspace.fill(present, tree))
    }

    fn checks(
        &self,
        work: &Work,
        trigger: RunOn,
        directory: &Path,
        flight: &mut Flight,
    ) -> Result<Attempted, Failure> {
        let commit = self.commit(work.stage);
        let checks = self.config.checks.iter();
        let checks: Vec<_> = checks
            .filter(|(_, c)| c.run_on.contains(&trigger))
            .collect();
        let launched = |name: &String| directory.join(name).exists();
        if !checks.iter().any(|(name, _)| launched(name)) {
            if self.standing()? == Standing::Cancelled {
                return Ok((End::Interrupted, None));
            }
            if let Err(reason) = flight.admission.admit()? {
                return Ok((self.refusal(reason), None));
            }
            if let Err(e) = self.show(commit) {
                return Ok(not_started(e));
            }
            fault::point("workspace-prepared");
        }
        let (mut results, mut output) = (BTreeMap::new(), self.output(work));
        // The check that may have left something behind, and why nothing can be examined after it.
        let (mut suspect, mut unusable) = (None::<&String>, None::<String>);
        // Which tree is in the workspace, apart from what Git ignores.
        let original = self.workspace.clone.tree(commit)?;
        let mut present = original.clone();
        let mut refused = None::<Refusal>;
        for (name, check) in checks {
            let place = directory.join(name);
            let record = place.join("judged.json");
            let trusted = self.workspace.overlaid(commit, &check.trusted_files);
            if let Ok(judged) = fs::read(&record) {
                // The workspace has been used for something else since, but everything about this check is known.
                let Judged { status, execution } = serde_json::from_slice(&judged)?;
                output.executions.extend(execution);
                suspect = (status != CheckStatus::Passed).then_some(name);
                present = trusted?;
                results.insert(name.clone(), status);
                continue;
            }
            if !launched(name) {
                let skip = if flight.gaps.contains(name) {
                    Some("not run: the attempt had gone past it before it was interrupted".into())
                } else if let Some(why) = flight.unready.get(name) {
                    Some(why.clone())
                } else if let Some(reason) = &refused {
                    Some(reason.reason())
                } else if check.required {
                    refused = flight.admission.admit()?.err();
                    refused.as_ref().map(Refusal::reason)
                } else {
                    flight
                        .admission
                        .extend(Demand::of(check))?
                        .err()
                        .map(|r| r.reason())
                };
                if let Some(why) = skip {
                    results.insert(name.clone(), CheckStatus::NoResult(why));
                    continue;
                }
                if let Some(suspect) = suspect.take().filter(|_| unusable.is_none()) {
                    present = original.clone();
                    if let Err(e) = self.show(commit) {
                        unusable = Some(format!(
                            "not run, because the workspace could not be restored after `{suspect}`: {e}"
                        ));
                    }
                }
                if let Some(reason) = &unusable {
                    results.insert(name.clone(), CheckStatus::NoResult(reason.clone()));
                    continue;
                }
                let filled = match &trusted {
                    Ok(tree) => self.fill(&present, tree).map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                match filled {
                    Ok(()) => {}
                    Err(e) if output.executions.is_empty() => {
                        return Ok((End::FailedToStart(e), None));
                    }
                    Err(e) => return Ok((End::Incomplete(e), Some(output))),
                }
            }
            let request = self.shell(work, name, &check.command, check.timeout.seconds);
            let judged = match self.execute(directory, request, None, None)? {
                Some(Outcome::NeverBegan) | None => return Ok((End::Interrupted, Some(output))),
                Some(Outcome::Forestalled) => {
                    present = trusted?;
                    let reason = Refusal::withdrawn(name);
                    results.insert(name.clone(), CheckStatus::NoResult(reason.reason()));
                    if check.required {
                        refused = Some(reason)
                    }
                    continue;
                }
                Some(Outcome::NotStarted(reason)) => Judged {
                    status: CheckStatus::NoResult(reason),
                    execution: None,
                },
                Some(Outcome::Ran(execution)) => {
                    let interrupted =
                        matches!(execution.ending, Ending::Cancelled | Ending::Unseen);
                    let status = check_status(&execution);
                    output.executions.push(execution.clone());
                    // A check that changes what it examines has examined something else.
                    present = trusted?;
                    let disturbed = self.disturbed(work, commit, &present, &output);
                    if interrupted {
                        return Ok((End::Interrupted, Some(output)));
                    }
                    let none = |reason| CheckStatus::NoResult(format!("it {reason}"));
                    Judged {
                        status: disturbed.map_or(status, none),
                        execution: Some(execution),
                    }
                }
            };
            // Without a boundary there may be no place for it. Nothing was launched then, so nothing can be repeated.
            if place.exists() {
                write_whole(&record, &judged)?;
            }
            fault::point("check-judged");
            // What a check left behind must not help the next one to pass. Only a check that passed and changed no file
            // may leave something: ordinary build output, which Git ignores.
            suspect = (judged.status != CheckStatus::Passed).then_some(name);
            results.insert(name.clone(), judged.status);
        }
        if let Some(reason) = refused
            && !results.iter().any(|(name, status)| {
                self.config.checks[name].required && *status == CheckStatus::Failed
            })
        {
            return Ok((self.refusal(reason), Some(output)));
        }
        output.result = Some(match trigger {
            RunOn::PostImplementation => StageResult::Test(results),
            RunOn::PreMerge => StageResult::PreMerge(results),
        });
        Ok(ended(output))
    }

    // Merge

    fn with_merge<T>(&self, directory: &Path, act: impl FnOnce(&merge::Request) -> T) -> T {
        act(&merge::Request {
            user: &self.user,
            clone: &self.workspace.clone,
            run: self.run.id(),
            target: &self.config.target,
            base: &self.run.process().base,
            candidate: self.commit(Stage::Merge),
            directory,
            wanted: &|| match self.standing()? {
                Standing::Wanted => Ok(()),
                Standing::Cancelled => Err("the run was cancelled".into()),
            },
        })
    }

    /// Finds out whether a merge happened that ended without showing it.
    fn check_merge(&mut self, report: &mut dyn FnMut(&str)) -> Result<(), Failure> {
        let work = self.run.unclear_merge().ok_or("no merge is unclear")?;
        let (work, told, mut recovered) = (work.clone(), self.run.told(), Vec::new());
        let directory = attempt_directory(self.home, self.run.id(), work.attempt);
        let outcome = self.with_merge(&directory, |request| {
            merge::inspect(request, told, &mut recovered)
        })?;
        let (found, output) = match outcome {
            merge::Outcome::Merged(merge) => {
                let new = merge.new.clone();
                let result = StageResult::Merge(MergeResult::Merged(new.clone()));
                let output = Output {
                    result: Some(result),
                    merge: Some(merge),
                    recovered,
                    ..self.output(&work)
                };
                (MergeFound::Merged(new), Some(output))
            }
            merge::Outcome::Blocked(_) => (MergeFound::NotMerged, None),
            // The next attempt to merge finds that out as well, and says so.
            merge::Outcome::TargetMoved if self.target_is_gone() => (MergeFound::NotMerged, None),
            merge::Outcome::TargetMoved => (MergeFound::TargetMoved, None),
            merge::Outcome::Unknown => (MergeFound::Unknown, None),
        };
        report(&format!("{} merge: {found:?}", work.attempt));
        let attempt = work.attempt;
        let id = format!("{}/observed/{}", self.run.id(), self.sequence + 1);
        self.deliver(id, Event::MergeChecked { attempt, found }, output)?;
        Ok(())
    }

    fn merge(&self, work: &Work, directory: &Path) -> Result<Attempted, Failure> {
        let mut recovered = self.recovered.borrow_mut();
        let outcome = self.with_merge(directory, |request| merge::merge(request, &mut recovered));
        let (result, merge) = match outcome {
            Ok(merge::Outcome::Merged(merge)) => {
                (MergeResult::Merged(merge.new.clone()), Some(merge))
            }
            Ok(merge::Outcome::TargetMoved) => {
                if self.target_is_gone() {
                    return Ok((End::Blocked(self.no_target()), None));
                }
                (MergeResult::TargetMoved, None)
            }
            Ok(merge::Outcome::Unknown) => (MergeResult::Unknown, None),
            Ok(merge::Outcome::Blocked(reason)) => return Ok((End::Blocked(reason), None)),
            // It only fails as long as the branch was not touched.
            Err(e) => return Ok((End::Blocked(e.to_string()), None)),
        };
        Ok(ended(Output {
            merge,
            result: Some(StageResult::Merge(result)),
            ..self.output(work)
        }))
    }
}

/// The end that belongs to an output.
fn ended(output: Output) -> Attempted {
    let end = match &output.result {
        Some(result) => End::Completed(result.clone()),
        None => End::Incomplete("there is no result".into()),
    };
    (end, Some(output))
}

fn not_started(error: Failure) -> Attempted {
    (End::FailedToStart(error.to_string()), None)
}

/// §9: only exit 0 passes, and only a failure of the check itself counts as one.
fn check_status(execution: &Execution) -> CheckStatus {
    let none = |reason: &str| CheckStatus::NoResult(reason.into());
    match execution.code {
        _ if execution.ending != Ending::Exited => none("the time limit was reached"),
        Some(0) => CheckStatus::Passed,
        // What a shell returns if it cannot execute or find a command.
        Some(126) => none("the command cannot be executed"),
        Some(127) => none("the command was not found"),
        Some(_) => CheckStatus::Failed,
        None => none("ended by a signal"),
    }
}

/// A short description of the recorded end of an attempt.
pub fn summary(end: &End) -> String {
    match end {
        End::Completed(result) => match result {
            StageResult::Test(checks) | StageResult::PreMerge(checks) => {
                let status = |(name, status): (&String, &CheckStatus)| match status {
                    CheckStatus::Passed => format!("{name} passed"),
                    CheckStatus::Failed => format!("{name} FAILED"),
                    CheckStatus::NoResult(reason) => format!("{name} has NO RESULT: {reason}"),
                };
                match checks.iter().map(status).collect::<Vec<_>>().join(", ") {
                    none if none.is_empty() => "no checks".into(),
                    checks => checks,
                }
            }
            StageResult::Merge(MergeResult::Merged(commit)) => format!("merged as {commit}"),
            StageResult::Merge(result) => format!("{result:?}"),
            StageResult::Implement(candidate) => format!("candidate {}", candidate.commit),
            _ => "completed".into(),
        },
        End::Incomplete(reason) => format!("incomplete: {reason}"),
        End::Interrupted => "interrupted".into(),
        End::FailedToStart(reason) => format!("not started: {reason}"),
        End::UsageLimited { .. } => "usage limit reached".into(),
        End::NoCapacity(reason) => format!("no capacity: {reason}"),
        End::Blocked(reason) => format!("blocked: {reason}"),
    }
}

/// The kind of a failure, without anything that somebody else has written.
pub fn failure(end: &End) -> Option<&'static str> {
    match end {
        End::Completed(_) => None,
        End::Incomplete(_) => Some("incomplete"),
        End::Interrupted => Some("interrupted"),
        End::FailedToStart(_) => Some("not_started"),
        End::UsageLimited { .. } => Some("usage_limited"),
        End::NoCapacity(_) => Some("no_capacity"),
        End::Blocked(_) => Some("blocked"),
    }
}

#[test]
fn only_gaps_before_a_later_launch_are_passed_over() {
    let dir = tempfile::tempdir().unwrap();
    let order = ["ready.a", "ready.b", "a", "b", "c"].map(|n| (n.to_string(), Demand::default()));
    assert!(passed_over(dir.path(), &order).unwrap().is_empty());
    for name in ["ready.b", "b"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    assert_eq!(
        passed_over(dir.path(), &order).unwrap(),
        BTreeSet::from(["ready.a".into(), "a".into()])
    );
}
