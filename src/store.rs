//! Durable runs (§12): one SQLite database, and one file per artifact.
//!
//! Every accepted event is one transaction that adds the event and the decisions it led to, and replaces the state of
//! the run. What `Store::apply` returned as recorded therefore survives a crash, and nothing else exists. Work may only
//! be launched after its `Event::Started` was recorded.

use crate::artifact::{self, Artifact, Body, Output};
use crate::config::{Problem, Snapshot};
use crate::engine::{self, End, Event, MergeFound, MergeResult, Refused, Run, StageResult};
use crate::git::{self, Git};
use crate::model::{Digest, Process, Severity};
use crate::provenance::{self, Decision};
use crate::settings::{Authorization, Grant, Permission, Settings};
use crate::workspace;
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{collections::BTreeSet, fmt};

/// Marks the database as ours ("PrFi").
const APPLICATION: i32 = 0x5072_4669;
/// The version of the stored form of `Run`. Raise it with every change that older state cannot be read with.
const STATE_VERSION: u32 = 8;
const AUTHORIZED_VERSION: u32 = 9;

fn state_version(run: &Run) -> u32 {
    if run.authorization().is_some() {
        AUTHORIZED_VERSION
    } else {
        STATE_VERSION
    }
}

/// How long to wait for other programs that write.
const BUSY: Duration = Duration::from_secs(10);
/// The schema, one step per version. Steps are only ever added.
const MIGRATIONS: [&str; 7] = [
    include_str!("schema.sql"),
    // The Git repository that the run works for. Simulated runs have none.
    "ALTER TABLE runs ADD COLUMN repository TEXT;",
    // Rises whenever a process takes over the run.
    "ALTER TABLE runs ADD COLUMN epoch INTEGER NOT NULL DEFAULT 0;",
    // What people found out after the merge. A run that has ended does not change by that, so these are no events.
    "CREATE TABLE defects (
        run TEXT NOT NULL REFERENCES runs,
        number INTEGER NOT NULL,
        merge_commit TEXT NOT NULL,
        message TEXT NOT NULL,
        recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ')),
        PRIMARY KEY (run, number)
    ) STRICT;
    CREATE TRIGGER defects_keep BEFORE UPDATE ON defects BEGIN SELECT RAISE(ABORT, 'defects never change'); END;
    CREATE TRIGGER defects_stay BEFORE DELETE ON defects BEGIN SELECT RAISE(ABORT, 'defects never change'); END;",
    // Nothing for those that were recorded without one, before or since.
    "ALTER TABLE defects ADD COLUMN severity TEXT CHECK (severity IN ('Low', 'Medium', 'High', 'Critical'));",
    "CREATE TABLE corrections (
        run TEXT NOT NULL,
        number INTEGER NOT NULL,
        defect INTEGER NOT NULL,
        after_defects INTEGER NOT NULL,
        message TEXT,
        severity TEXT CHECK (severity IN ('Low', 'Medium', 'High', 'Critical')),
        recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ')),
        PRIMARY KEY (run, number),
        FOREIGN KEY (run, defect) REFERENCES defects,
        CHECK (message IS NOT NULL OR severity IS NOT NULL),
        CHECK (defect <= after_defects)
    ) STRICT, WITHOUT ROWID;
    CREATE TRIGGER corrections_keep BEFORE UPDATE ON corrections
        BEGIN SELECT RAISE(ABORT, 'corrections never change'); END;
    CREATE TRIGGER corrections_stay BEFORE DELETE ON corrections
        BEGIN SELECT RAISE(ABORT, 'corrections never change'); END;
    -- A replace runs no delete trigger.
    CREATE TRIGGER corrections_once BEFORE INSERT ON corrections
        WHEN EXISTS (SELECT 1 FROM corrections WHERE run = NEW.run AND number = NEW.number)
        BEGIN SELECT RAISE(ABORT, 'corrections never change'); END;
    -- The same for the first record, which has a rowid.
    CREATE TRIGGER defects_once BEFORE INSERT ON defects
        WHEN EXISTS (SELECT 1 FROM defects
                     WHERE (run = NEW.run AND number = NEW.number) OR rowid = NEW.rowid)
        BEGIN SELECT RAISE(ABORT, 'defects never change'); END;",
    "CREATE TABLE feedback (
        run TEXT NOT NULL REFERENCES runs,
        number INTEGER NOT NULL,
        decision INTEGER NOT NULL CHECK (decision > 0),
        kind TEXT NOT NULL CHECK (kind IN
            ('agree','disagree','accept-anyway','supersede','defer','context','preference')),
        message TEXT,
        recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ')),
        PRIMARY KEY (run, number),
        CHECK (kind IN ('agree','defer') OR message IS NOT NULL)
    ) STRICT, WITHOUT ROWID;
    CREATE TRIGGER feedback_keep BEFORE UPDATE ON feedback
        BEGIN SELECT RAISE(ABORT, 'feedback never changes'); END;
    CREATE TRIGGER feedback_stay BEFORE DELETE ON feedback
        BEGIN SELECT RAISE(ABORT, 'feedback never changes'); END;
    CREATE TRIGGER feedback_once BEFORE INSERT ON feedback
        WHEN EXISTS (SELECT 1 FROM feedback WHERE run = NEW.run AND number = NEW.number)
        BEGIN SELECT RAISE(ABORT, 'feedback never changes'); END;",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum FeedbackKind {
    Agree,
    Disagree,
    AcceptAnyway,
    Supersede,
    Defer,
    Context,
    Preference,
}

impl FeedbackKind {
    pub fn needs_message(self) -> bool {
        !matches!(self, Self::Agree | Self::Defer)
    }

    pub fn settles(self) -> Option<bool> {
        match self {
            Self::Agree | Self::Disagree | Self::AcceptAnyway | Self::Supersede => Some(true),
            Self::Defer => Some(false),
            Self::Context | Self::Preference => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Feedback {
    pub number: u32,
    pub decision: u32,
    pub kind: FeedbackKind,
    pub message: Option<String>,
    pub recorded_at: String,
}

pub struct Store {
    db: Connection,
    /// Where the settings are too.
    directory: PathBuf,
    artifacts: PathBuf,
    /// Whether everything is flushed to the device.
    flush: bool,
}

/// One event on its way to a run.
#[derive(Clone, Debug)]
pub struct Delivery {
    pub run: String,
    /// Chosen by the sender, and never used for anything else. Repeating a delivery with the same identifier is safe.
    pub id: String,
    /// The epoch in which the sender took over the run (§12). Only a decision of a person or a delegate needs none.
    pub epoch: Option<u32>,
    pub event: Event,
    /// The complete result. Every completed attempt has one, whether an agent, a check or a merge, even if its success was
    /// only found out later. An attempt that did not
    /// complete can have one without a result, which shows what it did. Nothing else has any: what the engine or a person
    /// decides is in the event and its decisions.
    pub output: Option<Output>,
}

#[derive(Debug)]
pub struct Applied {
    pub run: Run,
    pub sequence: u32,
    /// The event had been recorded before. Nothing was changed.
    pub repeated: bool,
}

/// An event with its recording time in milliseconds since the Unix epoch.
pub type Timed = (Recorded, i64);

/// An entry of a run's history.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Recorded {
    pub sequence: u32,
    pub id: String,
    pub recorded_at: String,
    /// The version of the rules that accepted it.
    pub rules: u32,
    /// The process definition that applied afterwards.
    pub snapshot: Digest,
    pub entry: Entry,
    pub artifact: Option<Digest>,
    pub decisions: Vec<Decision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    /// Always the first one.
    Created {
        task: Digest,
        process: Box<Process>,
        /// Whether the machine settings enabled focused rechecks (#53) when the run was created. Absent means off.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focused_rechecks: bool,
    },
    Event(Event),
}

/// Something that is wrong with what a run has merged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Defect {
    pub number: u32,
    pub run: String,
    pub merge_commit: String,
    pub message: String,
    /// Nothing if nobody said how severe it is. That is never guessed.
    pub severity: Option<Severity>,
    pub recorded_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<Wording>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub corrections: Vec<Correction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Wording {
    pub message: String,
    pub severity: Option<Severity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Correction {
    pub number: u32,
    /// Number of defects already recorded for the run when this correction was made.
    pub after_defects: u32,
    pub recorded_at: String,
    pub message: Option<String>,
    pub severity: Option<Severity>,
}

/// The state of the artifact files.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ArtifactReport {
    /// Recorded, but not readable as recorded.
    pub flawed: Vec<(Digest, Flaw)>,
    /// Not recorded. These are left over from deliveries that were refused or cut off, and harmless.
    pub unused: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum Error {
    /// The engine did not accept the event.
    Refused(Refused),
    /// The sender does not own the run, or no longer.
    NotOwner,
    /// The settings of the machine do not let this delegate do that.
    NotGranted(String, Permission),
    NotAuthorized(String),
    /// The settings of the machine are not valid.
    Settings(String),
    /// Another event has this identifier.
    IdReused(String),
    RunExists(String),
    NoSuchRun(String),
    NotMerged(String),
    NoSuchDecision(String, u32),
    SameFeedback(String, u32),
    NoSuchDefect(String, u32),
    Unchanged(String, u32),
    NoSuchSnapshot(Digest),
    /// The process does not follow from its snapshot.
    OtherProcess,
    /// The output does not belong to the event.
    OtherOutput,
    /// An attempt was reported as completed, or raised a flag, without its output.
    NoOutput,
    Artifact(Digest, Flaw),
    /// Recorded by other rules, so that this program cannot repeat the decisions.
    OtherRules {
        sequence: u32,
        rules: u32,
    },
    /// Repeating the recorded events led to another state.
    Diverged,
    /// Written by another version of the program, or not by it at all.
    Unsupported(String),
    Damaged(String),
    Config(Problem),
    Database(rusqlite::Error),
    Io(io::Error),
}

/// What is wrong with an artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Flaw {
    /// The file that a record refers to does not exist.
    Missing,
    /// The content of the file is not what was recorded.
    Damaged,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "the event was refused: {why:?}"),
            Self::NotAuthorized(reason) => write!(f, "advance authorization: {reason}"),
            Self::NotGranted(delegate, Permission::Fix) => write!(
                f,
                "the settings of this machine do not let `{delegate}` ask for a correction of this run"
            ),
            Self::NotGranted(delegate, Permission::Approve) => write!(
                f,
                "the settings of this machine do not let `{delegate}` approve the merge of this run"
            ),
            Self::Settings(problem) => f.write_str(problem),
            Self::NotOwner => write!(f, "another process has taken over the run"),
            Self::IdReused(id) => write!(f, "another event has the identifier `{id}`"),
            Self::RunExists(id) => write!(f, "run `{id}` exists already"),
            Self::NoSuchRun(id) => write!(f, "there is no run `{id}`"),
            Self::NoSuchDecision(id, n) => write!(f, "run `{id}` has no decision {n}"),
            Self::SameFeedback(id, n) => write!(
                f,
                "this is already the last feedback on decision {n} of run `{id}`; nothing recorded"
            ),
            Self::NoSuchDefect(id, n) => write!(f, "run `{id}` has no defect {n}"),
            Self::Unchanged(id, n) => write!(
                f,
                "defect {n} of run `{id}` has these values already; there is nothing to change"
            ),
            Self::NotMerged(id) => write!(f, "run `{id}` has not merged anything"),
            Self::NoSuchSnapshot(id) => write!(f, "there is no snapshot {}", id.as_str()),
            Self::OtherProcess => write!(f, "the process does not follow from its snapshot"),
            Self::NoOutput => write!(
                f,
                "an attempt that completed or raised a flag needs its output"
            ),
            Self::OtherOutput => write!(f, "the output does not belong to the event"),
            Self::Artifact(id, flaw) => write!(f, "artifact {} is {flaw:?}", id.as_str()),
            Self::OtherRules { sequence, rules } => write!(
                f,
                "event {sequence} was decided by rules {rules}, but this program has rules {}",
                engine::RULES
            ),
            Self::Diverged => write!(f, "the recorded events lead to another state"),
            Self::Unsupported(what) => write!(f, "{what} is not supported by this program"),
            Self::Damaged(what) => write!(f, "damaged record: {what}"),
            Self::Config(problem) => write!(f, "{problem}"),
            Self::Database(e) => write!(f, "database: {e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<Refused> for Error {
    fn from(why: Refused) -> Self {
        Self::Refused(why)
    }
}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        Self::Config(problem)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl Store {
    /// Opens the state in this directory, and creates or updates it if necessary.
    pub fn open(directory: &Path) -> Result<Self, Error> {
        Self::open_with(directory, true)
    }

    /// For simulations with thousands of events. What was recorded survives the program, but not a power failure.
    pub fn open_without_flush(directory: &Path) -> Result<Self, Error> {
        Self::open_with(directory, false)
    }

    /// Read existing runs without initialising or migrating a state directory.
    pub fn open_read_only(directory: &Path) -> Result<Option<Self>, Error> {
        use rusqlite::OpenFlags;
        let path = directory.join("processfile.db");
        if !path.try_exists()? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(BUSY)?;
        if schema_version(&db, MIGRATIONS.len())? == 0 {
            return Ok(None);
        }
        Ok(Some(Store {
            db,
            directory: directory.into(),
            artifacts: directory.join("artifacts"),
            flush: false,
        }))
    }

    /// Earlier schemas lack repository. Their state versions fail load before
    /// newer tables (defects) are needed. Keep readable runs working across migrations.
    pub fn run_ids(&self) -> Result<Vec<String>, Error> {
        let mut query = self.db.prepare("SELECT id FROM runs ORDER BY rowid DESC")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Hash the stored values so changes to event deserialization have no effect.
    pub fn event_digests(&self, run: &str) -> Result<Vec<Digest>, Error> {
        let mut query=self.db.prepare("SELECT sequence,id,recorded_at,rules,snapshot,body,artifact FROM events WHERE run=?1 ORDER BY sequence")?;
        let rows = query.query_map([run], |r| {
            Ok(Digest::of(&(
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u32>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
            )))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn open_with(directory: &Path, flush: bool) -> Result<Self, Error> {
        let artifacts = directory.join("artifacts");
        create_private(&artifacts)?;
        let mut db = Connection::open(directory.join("processfile.db"))?;
        db.busy_timeout(BUSY)?;
        migrate(&mut db, &MIGRATIONS)?;
        // If several programs do this first at the same time, SQLite refuses at once, without waiting as it does elsewhere.
        let begin = Instant::now();
        while let Err(e) = db.pragma_update(None, "journal_mode", "wal") {
            if e.sqlite_error_code() != Some(ErrorCode::DatabaseBusy) || begin.elapsed() > BUSY {
                return Err(e.into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // A commit must survive a power failure, because work outside is started right after it.
        db.pragma_update(None, "synchronous", if flush { "full" } else { "off" })?;
        db.pragma_update(None, "fullfsync", flush)?;
        db.pragma_update(None, "foreign_keys", true)?;
        Ok(Store {
            db,
            directory: directory.into(),
            artifacts,
            flush,
        })
    }

    // Snapshots

    pub fn save_snapshot(&self, snapshot: &Snapshot) -> Result<Digest, Error> {
        let id = snapshot.id();
        self.db.execute(
            "INSERT INTO snapshots (id, content) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            params![id.as_str(), json(snapshot)],
        )?;
        Ok(id)
    }

    pub fn snapshot(&self, id: &Digest) -> Result<Snapshot, Error> {
        read_snapshot(&self.db, id)
    }

    // Runs

    pub fn create(
        &mut self,
        run: &str,
        task: &str,
        process: Process,
        repository: Option<&str>,
        focused_rechecks: bool,
    ) -> Result<Run, Error> {
        let artifact = Artifact {
            version: artifact::VERSION,
            run: run.into(),
            body: Body::Task(task.into()),
        };
        let artifact = self.write(&artifact)?;
        let state = Run::created(run, task, process.clone(), focused_rechecks);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists = "SELECT 1 FROM runs WHERE id = ?1";
        if tx
            .query_row(exists, [run], |_| Ok(()))
            .optional()?
            .is_some()
        {
            return Err(Error::RunExists(run.into()));
        }
        check_process(&tx, &process)?;
        tx.execute(
            "INSERT INTO runs (id, state_version, sequence, state, repository)
             VALUES (?1, ?2, 1, ?3, ?4)",
            params![run, STATE_VERSION, json(&state), repository],
        )?;
        let entry = Entry::Created {
            task: artifact.0.clone(),
            process: Box::new(process),
            focused_rechecks,
        };
        let id = format!("{run}/created");
        record(&tx, 1, &id, &entry, Some(&artifact), None, &state)?;
        tx.commit()?;
        Ok(state)
    }

    /// All runs, the latest first, with the repository of each.
    pub fn runs(&self) -> Result<Vec<(String, Option<String>)>, Error> {
        let mut query = self
            .db
            .prepare("SELECT id, repository FROM runs ORDER BY rowid DESC")?;
        let runs = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(runs.collect::<Result<_, _>>()?)
    }

    /// A run with its repository, and the number of its last event.
    pub fn open_run(&self, run: &str) -> Result<(Run, Option<String>, u32), Error> {
        let (state, sequence) = read_run(&self.db, run)?;
        Ok((state, read_repository(&self.db, run)?, sequence))
    }

    /// Check the binding even when there is no candidate to compare yet.
    pub fn authorization_grant(&self, run: &Run) -> Result<Grant, Error> {
        current(&self.db, &self.directory, run, bound(run)?)
    }

    /// Preview only. Recording repeats both the object and the current authority checks.
    pub fn authorized_approval(&self, run: &Run) -> Result<(String, Event), Error> {
        let entry = bound(run)?;
        let grant = self.authorization_grant(run)?;
        let at = run.decision_point();
        let id = at.id_for_authorized(&grant, entry);
        let event = Event::DelegatedAuthorized {
            at: Box::new(at),
            grant,
            tree: entry.tree.clone(),
        };
        run.clone().apply(run.id(), event.clone())?;
        self.verify_objects(run, &event)?;
        Ok((id, event))
    }

    /// Return the candidate checked, so the transaction can reject a concurrent replacement.
    fn verify_objects(&self, run: &Run, event: &Event) -> Result<Option<String>, Error> {
        let repository = repository_for(&self.db, run)?;
        let verification =
            |error: git::Failure| Error::NotAuthorized(format!("Git verification failed: {error}"));
        match event {
            Event::Authorized(entry) => {
                if entry.base != run.process().base {
                    return Err(Error::NotAuthorized("base differs".into()));
                }
                let (_dir, git) =
                    workspace::checked(Path::new(&repository), &entry.base, Some(&entry.tree))
                        .map_err(verification)?;
                let snapshot = self.snapshot(&run.process().snapshot)?;
                let changes = git
                    .changes(&entry.base, &entry.tree)
                    .map_err(verification)?;
                if !changes
                    .iter()
                    .any(|c| snapshot.files().contains_key(&c.path))
                {
                    return Err(Error::NotAuthorized("no trusted file changes".into()));
                }
                Ok(None)
            }
            Event::DelegatedAuthorized { tree, .. } => {
                let entry = bound(run)?;
                let commit = &run.candidate().ok_or(Refused::NotApplicable)?.commit;
                let clone = workspace::clone_directory(&self.directory, &repository);
                let (_dir, git) = workspace::checked(&clone, commit, None).map_err(verification)?;
                if *tree != entry.tree || git.tree(commit).map_err(verification)? != entry.tree {
                    return Err(Error::NotAuthorized("candidate tree differs".into()));
                }
                Ok(Some(commit.clone()))
            }
            _ => unreachable!(),
        }
    }

    /// What the settings of the machine say now about who may approve the merge of this run in the user's place.
    pub fn grants(&self, run: &Run) -> Result<Vec<Grant>, Error> {
        grants(&self.db, &self.directory, run)
    }

    pub fn load(&self, run: &str) -> Result<Run, Error> {
        Ok(read_run(&self.db, run)?.0)
    }

    /// Makes the caller the owner of the run, which nobody else must be at work on. Whatever an earlier owner still sends
    /// is refused from now on.
    pub fn take_over(&mut self, run: &str) -> Result<u32, Error> {
        let raise = "UPDATE runs SET epoch = epoch + 1 WHERE id = ?1 RETURNING epoch";
        let epoch = self
            .db
            .query_row(raise, [run], |row| row.get(0))
            .optional()?;
        epoch.ok_or_else(|| Error::NoSuchRun(run.into()))
    }

    pub fn epoch(&self, run: &str) -> Result<u32, Error> {
        read_epoch(&self.db, run)
    }

    /// Applies an event to the stored run, whatever the caller remembers of it.
    pub fn apply(&mut self, delivery: &Delivery) -> Result<Applied, Error> {
        let run = delivery.run.as_str();
        // Copying a tree must not hold up other writers. Defer errors until after deduplication.
        let checked = match &delivery.event {
            event @ (Event::Authorized(_) | Event::DelegatedAuthorized { .. }) => self
                .load(run)
                .and_then(|before| self.verify_objects(&before, event)),
            _ => Ok(None),
        };
        let artifact = match &delivery.output {
            Some(output) => Some(self.write(&Artifact {
                version: artifact::VERSION,
                run: run.into(),
                body: Body::Output(Box::new(output.clone())),
            })?),
            None => None,
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let decision = matches!(
            delivery.event,
            Event::Decided { .. }
                | Event::DelegatedAuthorized { .. }
                | Event::Delegated { .. }
                | Event::DelegatedFix { .. }
        );
        match delivery.epoch {
            Some(epoch) if epoch != read_epoch(&tx, run)? => return Err(Error::NotOwner),
            None if !decision => return Err(Error::NotOwner),
            _ => {}
        }
        let entry = Entry::Event(delivery.event.clone());
        let digest = artifact.as_ref().map(|(digest, _)| digest.as_str());
        let earlier = tx
            .query_row(
                "SELECT sequence, run = ?2 AND body = ?3 AND artifact IS ?4 FROM events WHERE id = ?1",
                params![delivery.id, run, json(&entry), digest],
                |row| Ok((row.get(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?;
        let (before, last) = read_run(&tx, run)?;
        match earlier {
            Some((sequence, true)) => {
                return Ok(Applied {
                    run: before,
                    sequence,
                    repeated: true,
                });
            }
            Some((_, false)) => return Err(Error::IdReused(delivery.id.clone())),
            None => {}
        }
        // A run is only continued by the rules that it was decided by so far. It can still be read.
        check_rules(&tx, run, last)?;
        if let Some(commit) = checked?
            && before.candidate().map(|c| &c.commit) != Some(&commit)
        {
            return Err(Refused::Stale.into());
        }
        let delegated = match &delivery.event {
            Event::Authorized(entry) => {
                current(&tx, &self.directory, &before, entry)?;
                None
            }
            Event::DelegatedAuthorized { grant, .. } => {
                if current(&tx, &self.directory, &before, bound(&before)?)? != *grant {
                    return Err(Error::NotAuthorized("grant changed".into()));
                }
                None
            }
            Event::Delegated { grant, .. } => Some((grant, Permission::Approve)),
            Event::DelegatedFix { grant, .. } => Some((grant, Permission::Fix)),
            _ => None,
        };
        if let Some((grant, permission)) = delegated
            && !grants(&tx, &self.directory, &before)?.contains(grant)
        {
            return Err(Error::NotGranted(grant.delegate.clone(), permission));
        }
        let mut after = before.clone();
        after.apply(run, delivery.event.clone())?;
        check_output(&before, &delivery.event, delivery.output.as_ref())?;
        if let Event::Refreshed { process, .. } = &delivery.event {
            check_process(&tx, process)?;
        }
        let sequence = last + 1;
        tx.execute(
            "UPDATE runs SET sequence = ?2, state_version = ?3, state = ?4 WHERE id = ?1",
            params![run, sequence, state_version(&after), json(&after)],
        )?;
        record(
            &tx,
            sequence,
            &delivery.id,
            &entry,
            artifact.as_ref(),
            Some(&before),
            &after,
        )?;
        tx.commit()?;
        Ok(Applied {
            run: after,
            sequence,
            repeated: false,
        })
    }

    /// Everything that was recorded about a run, in order.
    pub fn history(&self, run: &str) -> Result<Vec<Recorded>, Error> {
        let mut query = self.db.prepare(
            "SELECT sequence, id, recorded_at, rules, snapshot, body, artifact FROM events
             WHERE run = ?1 ORDER BY sequence",
        )?;
        let mut rows = query.query([run])?;
        let mut history = Vec::new();
        while let Some(row) = rows.next()? {
            let sequence = row.get(0)?;
            history.push(Recorded {
                sequence,
                id: row.get(1)?,
                recorded_at: row.get(2)?,
                rules: row.get(3)?,
                snapshot: Digest::parse(&row.get::<_, String>(4)?),
                entry: parse("event", &row.get::<_, String>(5)?)?,
                artifact: row
                    .get::<_, Option<String>>(6)?
                    .map(|digest| Digest::parse(&digest)),
                decisions: self.decisions(run, sequence)?,
            });
        }
        if history.is_empty() {
            return Err(Error::NoSuchRun(run.into()));
        }
        Ok(history)
    }

    /// Read the state and event times from one snapshot, even during a run.
    pub fn timed_history(&self, run: &str) -> Result<(Run, Vec<Timed>), Error> {
        let _snapshot = self.db.unchecked_transaction()?;
        let state = self.load(run)?;
        let history = self.history(run)?;
        let mut query = self.db.prepare(
            "SELECT CAST(round(unixepoch(recorded_at,'subsec') * 1000) AS INTEGER)
             FROM events WHERE run = ?1 ORDER BY sequence",
        )?;
        let times = query.query_map([run], |row| row.get(0))?;
        let timed = history
            .into_iter()
            .zip(times)
            .map(|(event, time)| Ok((event, time?)))
            .collect::<Result<_, Error>>()?;
        Ok((state, timed))
    }

    fn decisions(&self, run: &str, sequence: u32) -> Result<Vec<Decision>, Error> {
        let mut query = self.db.prepare_cached(
            "SELECT json_object('kind', kind, 'outcome', json(outcome), 'reason', json(reason),
                 'evidence', json(evidence))
             FROM decisions WHERE run = ?1 AND sequence = ?2 ORDER BY position",
        )?;
        let rows = query.query_map(params![run, sequence], |row| row.get::<_, String>(0))?;
        rows.map(|row| parse("decision", &row?)).collect()
    }

    /// Repeats all decisions of a run and compares the result with the stored state. This is only possible with the
    /// rules that made them. What other rules would have decided is a different question, which this does not answer.
    pub fn replay(&self, run: &str) -> Result<Run, Error> {
        // Events that others add meanwhile are not seen, neither in the history nor in the state.
        let _snapshot = self.db.unchecked_transaction()?;
        let mut replayed: Option<Run> = None;
        for recorded in self.history(run)? {
            if recorded.rules != engine::RULES {
                return Err(Error::OtherRules {
                    sequence: recorded.sequence,
                    rules: recorded.rules,
                });
            }
            match (recorded.entry, &mut replayed) {
                (
                    Entry::Created {
                        task,
                        process,
                        focused_rechecks,
                    },
                    None,
                ) => {
                    let task = self.read_task(&task)?;
                    replayed = Some(Run::created(run, &task, *process, focused_rechecks));
                }
                (Entry::Event(event), Some(replayed)) => {
                    replayed.apply(run, event).map_err(|_| Error::Diverged)?;
                }
                _ => return Err(Error::Damaged("the history has no beginning".into())),
            }
        }
        let replayed = replayed.ok_or_else(|| Error::NoSuchRun(run.into()))?;
        if replayed != self.load(run)? {
            return Err(Error::Diverged);
        }
        Ok(replayed)
    }

    /// The task as it was given.
    pub fn task(&self, run: &str) -> Result<String, Error> {
        match self.history(run)?.into_iter().next().map(|r| r.entry) {
            Some(Entry::Created { task, .. }) => self.read_task(&task),
            _ => Err(Error::Damaged("the history has no beginning".into())),
        }
    }

    fn read_task(&self, digest: &Digest) -> Result<String, Error> {
        match self.artifact(digest)?.body {
            Body::Task(text) => Ok(text),
            Body::Output(_) => Err(Error::Damaged("the task is something else".into())),
        }
    }

    // Defects

    /// Records a defect together with the commit that brought it into the target.
    pub fn add_defect(
        &mut self,
        run: &str,
        message: &str,
        severity: Option<Severity>,
    ) -> Result<Defect, Error> {
        let merged = merge_commit(&self.db, run)?;
        let number = self.db.query_row(
            "INSERT INTO defects (run, number, merge_commit, message, severity)
             SELECT ?1, count(*) + 1, ?2, ?3, ?4 FROM defects WHERE run = ?1 RETURNING number",
            params![run, merged, message, serde_json::json!(severity).as_str()],
            |row| row.get::<_, u32>(0),
        )?;
        let mut defects = self.defects(run)?;
        Ok(defects.swap_remove(number as usize - 1))
    }

    pub fn defects(&self, run: &str) -> Result<Vec<Defect>, Error> {
        let tx = self.db.unchecked_transaction()?;
        read_defects(&tx, run)
    }

    /// Check before opening a possibly older state for writing.
    pub fn check_correction(
        &self,
        run: &str,
        number: u32,
        message: Option<&str>,
        severity: Option<Severity>,
    ) -> Result<(), Error> {
        let tx = self.db.unchecked_transaction()?;
        changes(&tx, run, number, message, severity)?;
        Ok(())
    }

    pub fn correct_defect(
        &mut self,
        run: &str,
        number: u32,
        message: Option<&str>,
        severity: Option<Severity>,
    ) -> Result<(), Error> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (message, severity) = changes(&tx, run, number, message, severity)?;
        tx.execute(
            "INSERT INTO corrections (run, number, defect, after_defects, message, severity)
            SELECT ?1, count(*) + 1, ?2, (SELECT count(*) FROM defects WHERE run = ?1), ?3, ?4
            FROM corrections WHERE run = ?1",
            params![run, number, message, serde_json::json!(severity).as_str()],
        )?;
        crate::fault::point("correction-recorded");
        Ok(tx.commit()?)
    }

    pub fn feedback(&self, run: &str) -> Result<Vec<Feedback>, Error> {
        let tx = self.db.unchecked_transaction()?;
        read_feedback(&tx, run)
    }

    /// Check before opening a possibly older state for writing.
    pub fn check_feedback(
        &self,
        run: &str,
        decision: u32,
        kind: FeedbackKind,
        message: Option<&str>,
    ) -> Result<(), Error> {
        let tx = self.db.unchecked_transaction()?;
        admissible(&tx, run, decision, kind, message)
    }

    pub fn add_feedback(
        &mut self,
        run: &str,
        decision: u32,
        kind: FeedbackKind,
        message: Option<&str>,
    ) -> Result<(), Error> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        admissible(&tx, run, decision, kind, message)?;
        tx.execute(
            "INSERT INTO feedback (run, number, decision, kind, message)
             SELECT ?1, count(*) + 1, ?2, ?3, ?4 FROM feedback WHERE run = ?1",
            params![run, decision, serde_json::json!(kind).as_str(), message],
        )?;
        crate::fault::point("feedback-recorded");
        Ok(tx.commit()?)
    }

    // Artifacts

    pub fn artifact(&self, digest: &Digest) -> Result<Artifact, Error> {
        #[derive(Deserialize)]
        struct Head {
            version: u32,
        }
        let content = read_checked(&self.file(digest))
            .map_err(Error::Io)?
            .map_err(|flaw| Error::Artifact(digest.clone(), flaw))?;
        let Head { version } = parse("artifact", &content)?;
        if version != artifact::VERSION {
            return Err(Error::Unsupported(format!("artifact version {version}")));
        }
        parse("artifact", &content)
    }

    pub fn inspect_artifacts(&self) -> Result<ArtifactReport, Error> {
        let mut query = self.db.prepare("SELECT digest FROM artifacts")?;
        let digests = query.query_map([], |row| row.get::<_, String>(0))?;
        let (mut flawed, mut recorded) = (Vec::new(), BTreeSet::new());
        for digest in digests {
            let digest = Digest::parse(&digest?);
            let file = self.file(&digest);
            if let Err(flaw) = read_checked(&file)? {
                flawed.push((digest, flaw));
            }
            recorded.insert(file);
        }
        let mut unused = Vec::new();
        for entry in fs::read_dir(&self.artifacts)? {
            let path = entry?.path();
            if !recorded.contains(&path) {
                unused.push(path);
            }
        }
        Ok(ArtifactReport { flawed, unused })
    }

    fn file(&self, digest: &Digest) -> PathBuf {
        self.artifacts.join(format!("{}.json", digest.as_str()))
    }

    /// Writes the file before any record can refer to it. It gets its name only when it is complete and on disk, and
    /// the name says what it must contain.
    fn write(&self, artifact: &Artifact) -> Result<(Digest, i64), Error> {
        let content = json(artifact);
        let digest = Digest::of_bytes(content.as_bytes());
        let file = self.file(&digest);
        // The same content may be there already. A damaged file is replaced.
        if read_checked(&file)?.is_err() {
            let mut temporary = tempfile::NamedTempFile::new_in(&self.artifacts)?;
            temporary.write_all(content.as_bytes())?;
            if self.flush {
                temporary.as_file().sync_all()?;
            }
            temporary.persist(&file).map_err(|e| e.error)?;
            if self.flush {
                File::open(&self.artifacts)?.sync_all()?;
            }
        }
        Ok((digest, content.len() as i64))
    }
}

/// Reads an artifact file and compares its content with its name.
fn read_checked(file: &Path) -> io::Result<Result<String, Flaw>> {
    let content = match fs::read(file) {
        Ok(content) => content,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Err(Flaw::Missing)),
        Err(e) => return Err(e),
    };
    let named = file.file_stem().and_then(|name| name.to_str());
    if named != Some(Digest::of_bytes(&content).as_str()) {
        return Ok(Err(Flaw::Damaged));
    }
    Ok(String::from_utf8(content).map_err(|_| Flaw::Damaged))
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("stored values are plain data")
}

fn parse<T: DeserializeOwned>(what: &str, text: &str) -> Result<T, Error> {
    serde_json::from_str(text).map_err(|e| Error::Damaged(format!("{what}: {e}")))
}

fn merge_commit(db: &Connection, run: &str) -> Result<String, Error> {
    let (state, _) = read_run(db, run)?;
    let merged = state.evidence().iter().find_map(|e| match &e.result {
        StageResult::Merge(MergeResult::Merged(commit)) => Some(commit.clone()),
        _ => None,
    });
    merged.ok_or_else(|| Error::NotMerged(run.into()))
}

fn read_feedback(db: &Connection, run: &str) -> Result<Vec<Feedback>, Error> {
    let mut feedback = vec![];
    if !db.table_exists(None, "feedback")? {
        return Ok(feedback);
    }
    let mut query = db.prepare(
        "SELECT number, decision, kind, message, recorded_at FROM feedback WHERE run = ?1 ORDER BY number",
    )?;
    let mut rows = query.query([run])?;
    while let Some(row) = rows.next()? {
        let kind = serde_json::json!(row.get::<_, String>(2)?);
        feedback.push(Feedback {
            number: row.get(0)?,
            decision: row.get(1)?,
            kind: serde_json::from_value(kind)
                .map_err(|e| Error::Damaged(format!("kind of feedback: {e}")))?,
            message: row.get(3)?,
            recorded_at: row.get(4)?,
        });
    }
    Ok(feedback)
}

fn admissible(
    db: &Connection,
    run: &str,
    decision: u32,
    kind: FeedbackKind,
    message: Option<&str>,
) -> Result<(), Error> {
    let (state, _) = read_run(db, run)?;
    if !(1..=state.decisions().len()).contains(&(decision as usize)) {
        return Err(Error::NoSuchDecision(run.into(), decision));
    }
    let last = read_feedback(db, run)?
        .into_iter()
        .rfind(|entry| entry.decision == decision);
    if last.is_some_and(|entry| entry.kind == kind && entry.message.as_deref() == message) {
        return Err(Error::SameFeedback(run.into(), decision));
    }
    Ok(())
}

fn changes<'a>(
    db: &Connection,
    run: &str,
    number: u32,
    message: Option<&'a str>,
    severity: Option<Severity>,
) -> Result<(Option<&'a str>, Option<Severity>), Error> {
    merge_commit(db, run)?;
    let d = read_defects(db, run)?
        .into_iter()
        .find(|d| d.number == number)
        .ok_or_else(|| Error::NoSuchDefect(run.into(), number))?;
    let message = message.filter(|m| *m != d.message);
    let severity = severity.filter(|s| Some(*s) != d.severity);
    if message.is_none() && severity.is_none() {
        return Err(Error::Unchanged(run.into(), number));
    }
    Ok((message, severity))
}

fn read_defects(db: &Connection, run: &str) -> Result<Vec<Defect>, Error> {
    let mut query = db.prepare(
        "SELECT number, run, merge_commit, message, severity, recorded_at FROM defects
             WHERE run = ?1 ORDER BY number",
    )?;
    let (mut rows, mut defects) = (query.query([run])?, Vec::new());
    while let Some(row) = rows.next()? {
        let severity = serde_json::json!(row.get::<_, Option<String>>(4)?);
        defects.push(Defect {
            number: row.get(0)?,
            first: None,
            corrections: vec![],
            run: row.get(1)?,
            merge_commit: row.get(2)?,
            message: row.get(3)?,
            severity: serde_json::from_value(severity)
                .map_err(|e| Error::Damaged(format!("severity of a defect: {e}")))?,
            recorded_at: row.get(5)?,
        });
    }

    if !db.table_exists(None, "corrections")? {
        return Ok(defects);
    }
    let mut query = db.prepare(
        "SELECT defect, number, after_defects, recorded_at, message, severity
        FROM corrections WHERE run = ?1 ORDER BY number",
    )?;
    let mut rows = query.query([run])?;
    while let Some(row) = rows.next()? {
        let n: u32 = row.get(0)?;
        let d = defects
            .get_mut(n.saturating_sub(1) as usize)
            .filter(|d| d.number == n)
            .ok_or_else(|| Error::Damaged(format!("correction of missing defect {n}")))?;
        let c = Correction {
            number: row.get(1)?,
            after_defects: row.get(2)?,
            recorded_at: row.get(3)?,
            message: row.get(4)?,
            severity: serde_json::from_value(serde_json::json!(row.get::<_, Option<String>>(5)?))
                .map_err(|e| Error::Damaged(format!("severity of a correction: {e}")))?,
        };
        d.first.get_or_insert_with(|| Wording {
            message: d.message.clone(),
            severity: d.severity,
        });
        if let Some(message) = &c.message {
            d.message.clone_from(message)
        }
        d.severity = c.severity.or(d.severity);
        d.corrections.push(c);
    }
    Ok(defects)
}

fn read_run(db: &Connection, run: &str) -> Result<(Run, u32), Error> {
    let row = db
        .prepare_cached("SELECT state_version, sequence, state FROM runs WHERE id = ?1")?
        .query_row([run], |row| {
            Ok((row.get::<_, u32>(0)?, row.get(1)?, row.get::<_, String>(2)?))
        })
        .optional()?;
    let (version, sequence, state) = row.ok_or_else(|| Error::NoSuchRun(run.into()))?;
    if !matches!(version, STATE_VERSION | AUTHORIZED_VERSION) {
        return Err(Error::Unsupported(format!("state version {version}")));
    }
    let run: Run = parse("state", &state)?;
    if version != state_version(&run) {
        return Err(Error::Damaged(
            "authorization and state version disagree".into(),
        ));
    }
    Ok((run, sequence))
}

fn read_epoch(db: &Connection, run: &str) -> Result<u32, Error> {
    let epoch = "SELECT epoch FROM runs WHERE id = ?1";
    let epoch = db.query_row(epoch, [run], |row| row.get(0)).optional()?;
    epoch.ok_or_else(|| Error::NoSuchRun(run.into()))
}

fn read_snapshot(db: &Connection, id: &Digest) -> Result<Snapshot, Error> {
    let content = db
        .prepare_cached("SELECT content FROM snapshots WHERE id = ?1")?
        .query_row([id.as_str()], |row| row.get::<_, String>(0))
        .optional()?
        .ok_or_else(|| Error::NoSuchSnapshot(id.clone()))?;
    let snapshot: Snapshot = parse("snapshot", &content)?;
    if snapshot.id() != *id {
        return Err(Error::Damaged("snapshot: other content".into()));
    }
    Ok(snapshot)
}

/// A run only ever follows a stored snapshot.
fn read_repository(db: &Connection, run: &str) -> Result<Option<String>, Error> {
    let repository = "SELECT repository FROM runs WHERE id = ?1";
    Ok(db.query_row(repository, [run], |row| row.get(0))?)
}

fn repository_for(db: &Connection, run: &Run) -> Result<String, Error> {
    read_repository(db, run.id())?.ok_or_else(|| Error::NotAuthorized("missing repository".into()))
}

fn bound(run: &Run) -> Result<&Authorization, Error> {
    if run.authorization_used() {
        return Err(Error::NotAuthorized("already used".into()));
    }
    run.authorization()
        .ok_or_else(|| Error::NotAuthorized("none bound".into()))
}

fn current(
    db: &Connection,
    state: &Path,
    run: &Run,
    entry: &Authorization,
) -> Result<Grant, Error> {
    if run.process().base != entry.base {
        return Err(Error::NotAuthorized("base changed".into()));
    }
    let repository = repository_for(db, run)?;
    let target = read_snapshot(db, &run.process().snapshot)?.config()?.target;
    if !entry.covers(&repository, &target) {
        return Err(Error::NotAuthorized("repository or target differs".into()));
    }
    let live = Git::at(&repository)
        .commit(&git::branch(&target))
        .map_err(|e| Error::NotAuthorized(e.to_string()))?;
    if live.as_ref() != Some(&entry.base) {
        return Err(Error::NotAuthorized("target moved or missing".into()));
    }
    let settings = Settings::read(state).map_err(Error::Settings)?;
    if settings
        .authorization(run.id())
        .map_err(Error::NotAuthorized)?
        != entry
    {
        return Err(Error::NotAuthorized("entry changed".into()));
    }
    settings
        .grants(&repository, &target)
        .map_err(Error::Settings)?
        .into_iter()
        .find(|g| {
            g.delegate == entry.delegate
                && g.granted_by == entry.granted_by
                && g.may.contains(&Permission::Approve)
        })
        .ok_or_else(|| Error::NotAuthorized("matching approve grant missing".into()))
}

fn grants(db: &Connection, state: &Path, run: &Run) -> Result<Vec<Grant>, Error> {
    let Some(repository) = read_repository(db, run.id())? else {
        return Ok(Vec::new());
    };
    let target = read_snapshot(db, &run.process().snapshot)?.config()?.target;
    let settings = Settings::read(state).map_err(Error::Settings)?;
    settings
        .grants(&repository, &target)
        .map_err(Error::Settings)
}

fn check_process(db: &Connection, process: &Process) -> Result<(), Error> {
    let snapshot = read_snapshot(db, &process.snapshot)?;
    if snapshot.process(&process.base, process.environment.clone())? != *process {
        return Err(Error::OtherProcess);
    }
    Ok(())
}

fn check_rules(db: &Connection, run: &str, sequence: u32) -> Result<(), Error> {
    let rules = "SELECT rules FROM events WHERE run = ?1 AND sequence = ?2";
    let rules = db.query_row(rules, params![run, sequence], |row| row.get(0))?;
    if rules != engine::RULES {
        return Err(Error::OtherRules { sequence, rules });
    }
    Ok(())
}

/// A completed attempt has an output that says what the event says. Any other attempt may have one that claims no result,
/// and needs it if it raises a flag.
fn check_output(run: &Run, event: &Event, output: Option<&Output>) -> Result<(), Error> {
    let (none, merged);
    let (work, result, flags) = match event {
        Event::Finished {
            end: End::Completed(result),
            flags,
            ..
        } => (run.under_way(), Some(result), flags),
        Event::Finished { flags, .. } => (run.under_way(), None, flags),
        // The result of the attempt that ended without one.
        Event::MergeChecked {
            found: MergeFound::Merged(commit),
            ..
        } => {
            none = BTreeSet::new();
            merged = StageResult::Merge(MergeResult::Merged(commit.clone()));
            (run.unclear_merge(), Some(&merged), &none)
        }
        _ => return output.map_or(Ok(()), |_| Err(Error::OtherOutput)),
    };
    let Some(output) = output else {
        let needed = result.is_some() || !flags.is_empty();
        return (!needed).then_some(()).ok_or(Error::NoOutput);
    };
    let process = run.process();
    let same = work == Some(&output.work)
        && output.snapshot == process.snapshot
        && output.base == process.base
        && output.candidate.as_ref() == run.candidate().map(|c| &c.commit)
        && output.result.as_ref() == result
        && output.flags == *flags;
    same.then_some(()).ok_or(Error::OtherOutput)
}

fn record(
    tx: &Transaction,
    sequence: u32,
    id: &str,
    entry: &Entry,
    artifact: Option<&(Digest, i64)>,
    before: Option<&Run>,
    after: &Run,
) -> Result<(), Error> {
    if let Some((digest, size)) = artifact {
        tx.execute(
            "INSERT INTO artifacts (digest, size) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            params![digest.as_str(), size],
        )?;
    }
    tx.execute(
        "INSERT INTO events (run, sequence, id, rules, snapshot, body, artifact)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            after.id(),
            sequence,
            id,
            engine::RULES,
            after.process().snapshot.as_str(),
            json(entry),
            artifact.map(|(digest, _)| digest.as_str()),
        ],
    )?;
    let mut insert = tx.prepare_cached(
        "INSERT INTO decisions (run, sequence, position, kind, outcome, reason, evidence)
         VALUES (?1, ?2, ?3, json_extract(?4, '$'), ?5, ?6, ?7)",
    )?;
    let decisions = provenance::decisions(before, after);
    for (position, decision) in (0u32..).zip(&decisions) {
        insert.execute(params![
            after.id(),
            sequence,
            position,
            json(&decision.kind),
            json(&decision.outcome),
            json(&decision.reason),
            json(&decision.evidence),
        ])?;
    }
    Ok(())
}

fn schema_version(tx: &Connection, steps: usize) -> Result<usize, Error> {
    let number = |name| tx.pragma_query_value(None, name, |row| row.get::<_, i32>(0));
    let (application, version) = (number("application_id")?, number("user_version")?);
    let tables: u32 = tx.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if application != APPLICATION && (application, version, tables) != (0, 0, 0) {
        return Err(Error::Unsupported("this database".into()));
    }
    let done = version as usize;
    if done > steps {
        return Err(Error::Unsupported(format!("database version {version}")));
    }
    Ok(done)
}

/// Brings the schema up to date in one transaction, so that it is never half updated.
fn migrate(db: &mut Connection, migrations: &[&str]) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let done = schema_version(&tx, migrations.len())?;
    if done == migrations.len() {
        return Ok(());
    }
    for migration in &migrations[done..] {
        tx.execute_batch(migration)?;
    }
    tx.pragma_update(None, "application_id", APPLICATION)?;
    tx.pragma_update(None, "user_version", migrations.len() as i32)?;
    if done > 0 {
        crate::fault::point("upgrade-made")
    }
    tx.commit()?;
    if done > 0 {
        crate::fault::point("upgrade-committed")
    }
    Ok(())
}

/// Tasks, prompts and results can be confidential.
fn create_private(directory: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "CREATE TABLE a (x INTEGER); INSERT INTO a VALUES (1);";

    fn version(db: &Connection) -> i32 {
        db.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn published_reader_refuses_upgrade() {
        for version_count in [5, 6] {
            let mut db = Connection::open_in_memory().unwrap();
            let published = &MIGRATIONS[..version_count];
            migrate(&mut db, published).unwrap();
            migrate(&mut db, published).unwrap();
            migrate(&mut db, &MIGRATIONS).unwrap();
            let before = db.total_changes();
            let error = migrate(&mut db, published).unwrap_err();
            assert!(matches!(error, Error::Unsupported(_)));
            assert_eq!(
                error.to_string(),
                "database version 7 is not supported by this program"
            );
            assert_eq!(version(&db), 7);
            assert_eq!(db.total_changes(), before);
        }
    }

    #[test]
    fn migrations_run_once_and_in_order() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db, &[FIRST]).unwrap();
        migrate(&mut db, &[FIRST]).unwrap();
        assert_eq!(version(&db), 1);
        let second = "ALTER TABLE a ADD COLUMN y INTEGER NOT NULL DEFAULT 7;";
        migrate(&mut db, &[FIRST, second]).unwrap();
        assert_eq!(version(&db), 2);
        let row = db.query_row("SELECT x, y FROM a", [], |row| {
            Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?))
        });
        assert_eq!(row.unwrap(), (1, 7));
    }

    #[test]
    fn failed_migration_changes_nothing() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db, &[FIRST]).unwrap();
        let broken = "DELETE FROM a; CREATE TABLE b (x INTEGER); CREATE TABLE b (x INTEGER);";
        assert!(migrate(&mut db, &[FIRST, broken]).is_err());
        assert_eq!(version(&db), 1);
        let count = db.query_row("SELECT count(*) FROM a", [], |row| row.get::<_, i32>(0));
        assert_eq!(count.unwrap(), 1);
    }

    #[test]
    fn newer_and_foreign_databases_are_refused() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db, &[FIRST, "CREATE TABLE b (x INTEGER);"]).unwrap();
        assert!(matches!(
            migrate(&mut db, &[FIRST]),
            Err(Error::Unsupported(_))
        ));
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE theirs (x INTEGER);")
            .unwrap();
        assert!(matches!(
            migrate(&mut db, &[FIRST]),
            Err(Error::Unsupported(_))
        ));
    }
}
