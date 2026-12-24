//! Carries out what the engine asks for, one step at a time, until the run waits for something.
//!
//! An attempt is only launched right after its start was newly recorded, and never because a record of it is found. One
//! process at a time works on a run. What an earlier process left under way is not touched; reconciling it is part of
//! milestone 1a.5, and refreshing the base part of 1a.6.

use crate::artifact::{Execution, Output};
use crate::config::{Config, Role, RunOn, Snapshot};
use crate::engine::{AttemptState, End, Event, MergeResult, Next, Run, StageResult, Work};
use crate::git::{Failure, Git, branch};
use crate::merge;
use crate::model::{CheckStatus, Stage};
use crate::runtime;
use crate::store::{Delivery, Entry, Store};
use crate::supervisor::{self, Progress};
use crate::workspace::{Disturbance, Workspace, clone_directory};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};

/// Tells every process that a run started which run and attempt it belongs to.
pub const RUN: &str = "PROCESSFILE_RUN";
pub const ATTEMPT: &str = "PROCESSFILE_ATTEMPT";

/// Keeps other processes from working on the same run while it exists.
pub struct Hold(#[allow(dead_code)] File);

/// Returns `None` if another process works on the run.
pub fn hold(home: &Path, run: &str) -> Result<Option<Hold>, Failure> {
    let directory = run_directory(home, run);
    fs::create_dir_all(&directory)?;
    let lock = File::create(directory.join("lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(Hold(lock))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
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
    /// It cannot be told whether something still runs or what it did.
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

/// Why the executor returned.
#[derive(Debug)]
pub enum Stop {
    /// The run is finished, paused or waits for a person.
    Waiting,
    /// The next step belongs to a later milestone. Nothing was done.
    NotSupported(String),
}

/// How one attempt went.
type Attempted = (End, Option<Output>);

struct Executor<'a> {
    store: &'a mut Store,
    home: &'a Path,
    user: Git,
    workspace: Workspace,
    snapshot: Snapshot,
    config: Config,
    run: Run,
    /// The last event of the run that this process knows of, to give its own events new identifiers.
    sequence: u32,
}

/// Works on a run until there is nothing left to do. The caller holds the run.
pub fn work(
    store: &mut Store,
    home: &Path,
    run: &str,
    report: &mut dyn FnMut(&str),
    _hold: &Hold,
) -> Result<(Run, Stop), Failure> {
    let (state, repository, sequence) = store.open_run(run)?;
    if state.next() == Next::Wait {
        return Ok((state, Stop::Waiting));
    }
    if let Some(stop) = unsupported(&state) {
        return Ok((state, stop));
    }
    let repository = repository.ok_or("the run belongs to no repository")?;
    let user = Git::at(&repository);
    let snapshot = store.snapshot(&state.process().snapshot)?;
    let config = snapshot.config()?;
    let workspace = Workspace::prepare(
        &user,
        &clone_directory(home, &repository),
        &run_directory(home, run),
        run,
        &state.process().base,
    )?;
    let mut executor = Executor {
        store,
        home,
        user,
        workspace,
        snapshot,
        config,
        run: state,
        sequence,
    };
    let stop = executor.drive(report)?;
    Ok((executor.run, stop))
}

fn unsupported(run: &Run) -> Option<Stop> {
    let message = match run.next() {
        Next::Await(work) => format!(
            "attempt {} ({}) was started by an earlier process, and its outcome is not recorded. It is not started \
             again. Collecting it follows in milestone 1a.5; until then, the run can only be cancelled",
            work.attempt,
            work.stage.name()
        ),
        Next::CheckMerge { attempt } => format!(
            "it is unknown whether merge attempt {attempt} moved the target. Finding out follows in milestone 1a.5"
        ),
        Next::Refresh { .. } => {
            "the target has moved since the run started. Continuing on the new base follows in \
                                 milestone 1a.6"
                .into()
        }
        _ => return None,
    };
    Some(Stop::NotSupported(message))
}

impl Executor<'_> {
    fn drive(&mut self, report: &mut dyn FnMut(&str)) -> Result<Stop, Failure> {
        loop {
            match self.run.next() {
                Next::Wait => return Ok(Stop::Waiting),
                Next::Run(work) => {
                    let id = format!("{}/{}/started", self.run.id(), work.attempt);
                    if !self.deliver(id, Event::Started(work.clone()), None)? {
                        return Err("the attempt was started by another process".into());
                    }
                    report(&format!("{} {} ...", work.attempt, work.stage.name()));
                    let (end, output) = self.attempt(&work)?;
                    report(&format!(
                        "{} {}: {}",
                        work.attempt,
                        work.stage.name(),
                        summary(&end)
                    ));
                    let id = format!("{}/{}/finished", self.run.id(), work.attempt);
                    let attempt = work.attempt;
                    self.deliver(id, Event::Finished { attempt, end }, output)?;
                }
                Next::ReadTarget { evidence } => {
                    let reference = branch(&self.config.target);
                    let now = self.user.commit(&reference)?;
                    let now = now.ok_or("the target branch no longer exists")?;
                    let moved = now != self.run.process().base;
                    self.observe(Event::TargetRead { evidence, moved })?;
                }
                Next::Await(_) | Next::CheckMerge { .. } | Next::Refresh { .. } => {
                    return Ok(unsupported(&self.run).unwrap_or(Stop::Waiting));
                }
            }
        }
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
            event,
            output,
        })?;
        self.run = applied.run;
        self.sequence = self.sequence.max(applied.sequence);
        Ok(!applied.repeated)
    }

    fn observe(&mut self, event: Event) -> Result<bool, Failure> {
        let id = format!("{}/observed/{}", self.run.id(), self.sequence + 1);
        self.deliver(id, event, None)
    }

    /// Fails only if it is unknown what became of the attempt. Its end is then not reported, so nothing repeats it.
    fn attempt(&self, work: &Work) -> Result<Attempted, Failure> {
        let directory = attempt_directory(self.home, self.run.id(), work.attempt);
        let attempts = directory.parent().ok_or("no directory")?;
        fs::create_dir_all(attempts)?;
        // There is one only if this attempt was launched before.
        fs::create_dir(&directory)?;
        match work.stage {
            Stage::Test => self.checks(work, RunOn::PostImplementation, &directory),
            Stage::PreMerge => self.checks(work, RunOn::PreMerge, &directory),
            Stage::Merge => self.merge(work, &directory),
            Stage::Verdict | Stage::Approve => Err("the engine decides this by itself".into()),
            _ => self.agent(work, &directory),
        }
    }

    /// The commit that a stage is about. Plans are made for the base.
    fn commit(&self, stage: Stage) -> &str {
        match self.run.candidate() {
            Some(candidate) if stage > Stage::Implement => &candidate.commit,
            _ => &self.run.process().base,
        }
    }

    fn output(&self, work: &Work, result: StageResult) -> Output {
        Output {
            work: work.clone(),
            snapshot: self.run.process().snapshot.clone(),
            base: self.run.process().base.clone(),
            candidate: self.run.candidate().map(|c| c.commit.clone()),
            agent: None,
            result,
            flags: BTreeSet::new(),
            notes: Default::default(),
            summary: None,
            executions: Vec::new(),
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

    fn agent(&self, work: &Work, directory: &Path) -> Result<Attempted, Failure> {
        let implements = work.stage == Stage::Implement;
        let (name, role) = self.role(work.stage);
        let kind = &self.config.runtimes[&role.runtime];
        let commit = self.commit(work.stage);
        let tree = match self.show(work.stage, commit) {
            Ok(tree) => tree,
            Err(e) => return Ok(not_started(e)),
        };
        let (script, output) = (directory.join("script.yaml"), directory.join("output.json"));
        fs::write(
            &script,
            runtime::mock_script(&self.snapshot, kind.script.as_deref()),
        )?;
        let turn = self.turn(work.stage)?;
        let request = supervisor::Request {
            name: name.into(),
            shown: role.runtime.clone(),
            program: std::env::current_exe()?,
            arguments: runtime::mock_arguments(&script, &output, work.stage, turn),
            directory: if implements {
                self.workspace.work.directory().into()
            } else {
                self.workspace.check.directory().into()
            },
            environment: self.environment(work),
            seconds: role.timeout.seconds,
        };
        let mut execution = match supervisor::run(&directory.join(name), &request)? {
            Ok(execution) => execution,
            Err(reason) => return Ok((End::FailedToStart(reason), None)),
        };
        if let Some(reason) = failure(&execution) {
            return Ok(incomplete(reason));
        }
        let feedback = self.config.limits.feedback;
        let answer = match runtime::read(&output, &role.runtime, work.stage, feedback) {
            Ok(answer) => answer,
            Err(reason) => return Ok(incomplete(reason)),
        };
        let result = match answer.result {
            Some(result) => {
                if let Some(reason) = self.disturbed(work, commit, &tree, &mut execution) {
                    let message =
                        format!("the {name} must not change the workspace, but it {reason}");
                    return Ok(incomplete(message));
                }
                result
            }
            None => match self.workspace.candidate(&self.snapshot, &self.config) {
                Ok(Ok(candidate)) => StageResult::Implement(candidate),
                Ok(Err(reason)) => return Ok(incomplete(reason)),
                Err(e) => return Ok(incomplete(e.to_string())),
            },
        };
        let end = End::Completed {
            result: result.clone(),
            flags: answer.flags.clone(),
        };
        let output = Output {
            agent: Some(answer.agent),
            flags: answer.flags,
            notes: answer.notes,
            summary: answer.summary,
            executions: vec![execution],
            ..self.output(work, result)
        };
        Ok((end, Some(output)))
    }

    /// Prepares `check` for a stage that uses it, and returns the tree that has to be there afterwards.
    fn show(&self, stage: Stage, commit: &str) -> Result<String, Failure> {
        if stage != Stage::Implement {
            self.workspace.show(commit)?;
        }
        self.workspace.clone.tree(commit)
    }

    /// Why the result of an execution does not count, although its processes ended well.
    fn disturbed(
        &self,
        work: &Work,
        commit: &str,
        tree: &str,
        execution: &mut Execution,
    ) -> Option<String> {
        let name = format!("{}-{}", work.attempt, execution.name);
        match self.workspace.disturbed(commit, tree, &name) {
            Ok(None) => None,
            Ok(Some(Disturbance { reason, kept })) => {
                execution.kept = Some(kept);
                Some(reason)
            }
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
            (ATTEMPT.into(), work.attempt.to_string()),
        ])
    }

    // Checks

    fn checks(&self, work: &Work, trigger: RunOn, directory: &Path) -> Result<Attempted, Failure> {
        let commit = self.commit(work.stage);
        if let Err(e) = self.workspace.show(commit) {
            return Ok(not_started(e));
        }
        let (mut results, mut executions) = (BTreeMap::new(), Vec::new());
        // The check that may have left something behind, and why nothing can be examined after it.
        let (mut suspect, mut unusable) = (None::<&String>, None::<String>);
        for (name, check) in &self.config.checks {
            if !check.run_on.contains(&trigger) {
                continue;
            }
            if let Some(suspect) = suspect.take().filter(|_| unusable.is_none())
                && let Err(e) = self.workspace.show(commit)
            {
                unusable = Some(format!(
                    "not run, because the workspace could not be restored after `{suspect}`: {e}"
                ));
            }
            if let Some(reason) = &unusable {
                results.insert(name.clone(), CheckStatus::NoResult(reason.clone()));
                continue;
            }
            let tree = match self.workspace.overlay(commit, &check.trusted_files) {
                Ok(tree) => tree,
                Err(e) if executions.is_empty() => return Ok(not_started(e)),
                Err(e) => return Ok(incomplete(e.to_string())),
            };
            let request = supervisor::Request {
                name: name.clone(),
                shown: check.command.clone(),
                program: "sh".into(),
                arguments: vec!["-c".into(), check.command.clone()],
                directory: self.workspace.check.directory().into(),
                environment: self.environment(work),
                seconds: check.timeout.seconds,
            };
            let status = match supervisor::run(&directory.join(name), &request)? {
                Err(reason) => CheckStatus::NoResult(reason),
                Ok(mut execution) => {
                    // A check that changes what it examines has examined something else.
                    let status = match self.disturbed(work, commit, &tree, &mut execution) {
                        Some(reason) => CheckStatus::NoResult(format!("it {reason}")),
                        None => check_status(&execution),
                    };
                    executions.push(execution);
                    status
                }
            };
            // What a check left behind must not help the next one to pass. Only a check that passed and changed no file
            // may leave something: ordinary build output, which Git ignores.
            suspect = (status != CheckStatus::Passed).then_some(name);
            results.insert(name.clone(), status);
        }
        let result = match trigger {
            RunOn::PostImplementation => StageResult::Test(results),
            RunOn::PreMerge => StageResult::PreMerge(results),
        };
        let output = Output {
            executions,
            ..self.output(work, result)
        };
        Ok(completed(output))
    }

    // Merge

    fn merge(&self, work: &Work, directory: &Path) -> Result<Attempted, Failure> {
        let outcome = merge::merge(&merge::Request {
            user: &self.user,
            clone: &self.workspace.clone,
            run: self.run.id(),
            target: &self.config.target,
            base: &self.run.process().base,
            candidate: self.commit(work.stage),
            record: &directory.join("merge.json"),
        });
        let (result, merge) = match outcome {
            Ok(merge::Outcome::Merged(merge)) => {
                (MergeResult::Merged(merge.new.clone()), Some(merge))
            }
            Ok(merge::Outcome::TargetMoved) => (MergeResult::TargetMoved, None),
            Ok(merge::Outcome::Unknown) => (MergeResult::Unknown, None),
            Ok(merge::Outcome::Blocked(reason)) => return Ok((End::Blocked(reason), None)),
            // It only fails as long as the branch was not touched.
            Err(e) => return Ok((End::Blocked(e.to_string()), None)),
        };
        Ok(completed(Output {
            merge,
            ..self.output(work, StageResult::Merge(result))
        }))
    }
}

fn completed(output: Output) -> Attempted {
    let end = End::Completed {
        result: output.result.clone(),
        flags: output.flags.clone(),
    };
    (end, Some(output))
}

fn incomplete(reason: String) -> Attempted {
    (End::Incomplete(reason), None)
}

fn not_started(error: Failure) -> Attempted {
    (End::FailedToStart(error.to_string()), None)
}

/// Why an agent's execution was no complete turn.
fn failure(execution: &Execution) -> Option<String> {
    match execution.code {
        _ if execution.timed_out => Some("the time limit was reached".into()),
        Some(0) => None,
        Some(code) => Some(format!("exit code {code}")),
        None => Some("ended by a signal".into()),
    }
}

/// §9: only exit 0 passes, and only a failure of the check itself counts as one.
fn check_status(execution: &Execution) -> CheckStatus {
    let none = |reason: &str| CheckStatus::NoResult(reason.into());
    match execution.code {
        _ if execution.timed_out => none("the time limit was reached"),
        Some(0) => CheckStatus::Passed,
        // What a shell returns if it cannot execute or find a command.
        Some(126) => none("the command cannot be executed"),
        Some(127) => none("the command was not found"),
        Some(_) => CheckStatus::Failed,
        None => none("ended by a signal"),
    }
}

fn summary(end: &End) -> String {
    match end {
        End::Completed { result, .. } => match result {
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
        End::Blocked(reason) => format!("blocked: {reason}"),
    }
}
