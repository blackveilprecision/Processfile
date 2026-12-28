//! Plays the part of agents, checks and Git. Every stage succeeds unless a script says otherwise.
#![allow(dead_code)]

use processfile::artifact::{Agent, Feedback, Notes, Output, Usage};
use processfile::config::{Snapshot, Source};
use processfile::engine::*;
use processfile::model::*;
use processfile::store::{Delivery, Error, Store};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

pub fn process(base: &str) -> Process {
    let check = |name: &str, trigger, required| {
        let check = Check {
            definition: Digest::of(name),
            run_on: BTreeSet::from([trigger]),
            required,
        };
        (name.to_string(), check)
    };
    Process {
        snapshot: Digest::of("snapshot"),
        base: base.into(),
        plan_checker: Digest::of("plan checker"),
        reviewer: Digest::of("reviewer"),
        challenger: Digest::of("challenger"),
        arbiter: Digest::of("arbiter"),
        checks: BTreeMap::from([
            check("unit", Trigger::PostImplementation, true),
            check("advice", Trigger::PostImplementation, false),
            check("lint", Trigger::PreMerge, true),
        ]),
        environment: Digest::of("environment"),
        blocking_severity: Severity::High,
        approval_policy: Digest::of("policy"),
        real_runtime: false,
        limits: Limits::default(),
    }
}

/// The files of a made-up revision.
#[derive(Clone)]
pub struct Files(pub BTreeMap<String, Vec<u8>>);

impl Source for Files {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.get(path).cloned())
    }
}

impl Files {
    pub fn with(mut self, path: &str, content: &str) -> Self {
        self.0.insert(path.into(), content.into());
        self
    }
}

/// A process definition with the same checks as `process`.
pub fn files(limits: &Limits, extra_check: bool, reviewer: &str) -> Files {
    let extra = if extra_check {
        "\n  extra: { command: ./extra, run_on: [post_implementation], required: true }"
    } else {
        ""
    };
    let definition = format!(
        "version: 1
target: main
runtimes: {{ a: {{ type: mock, script: a.yaml }}, b: {{ type: mock, script: b.yaml }} }}
roles:
  planner: {{ runtime: a, prompt: plan.md }}
  plan_checker: {{ runtime: b, prompt: plan.md }}
  implementer: {{ runtime: a, prompt: plan.md, timeout: 2h }}
  reviewer: {{ runtime: b, prompt: review.md }}
  challenger: {{ runtime: a, prompt: review.md }}
  arbiter: {{ runtime: b, prompt: review.md }}
checks:
  unit: {{ command: ./unit, run_on: [post_implementation], required: true, shared_files: [product.toml] }}
  advice: {{ command: ./advice, run_on: [post_implementation], required: false }}
  lint: {{ command: ./lint.sh, run_on: [pre_merge], required: true, trusted_files: [lint.sh] }}{extra}
tests: {{ paths: [\"tests/**\"], content: ['#\\[test'] }}
approval: {{ automatic_paths: [\"docs/**\"] }}
limits:
  plan_corrections: {}
  reconciliations: {}
  validation_repairs: {}
  review_rejections: {}
  replans: {}
  refreshes: {}
  stage_attempts: {}
  retries: {}
",
        limits.plan_corrections,
        limits.reconciliations,
        limits.validation_repairs,
        limits.review_rejections,
        limits.replans,
        limits.refreshes,
        limits.stage_attempts,
        limits.retries,
    );
    Files(BTreeMap::new())
        .with("Processfile.yaml", &definition)
        .with("a.yaml", "{}")
        .with("b.yaml", "{}")
        .with("plan.md", "Plan.")
        .with("review.md", reviewer)
        .with("lint.sh", "exit 0")
        .with("product.toml", "x = 1")
}

pub fn snapshot(limits: &Limits) -> Snapshot {
    Snapshot::resolve(&files(limits, false, "Review.")).unwrap()
}

pub fn environment() -> Digest {
    Digest::of("environment")
}

/// Sends everything that happens to a run in memory to a stored one too, and compares them after every event. The
/// stored run is always loaded from disk first, and the database is opened again and again.
pub struct Mirror {
    pub directory: tempfile::TempDir,
    pub store: Store,
    pub run: String,
    open: fn(&Path) -> Result<Store, Error>,
    sent: u32,
    epoch: u32,
}

impl Mirror {
    pub fn new(
        run: &str,
        snapshot: &Snapshot,
        base: &str,
        open: fn(&Path) -> Result<Store, Error>,
    ) -> (Self, Run) {
        Self::with_grants(run, snapshot, base, open, &[])
    }

    pub fn with_grants(
        run: &str,
        snapshot: &Snapshot,
        base: &str,
        open: fn(&Path) -> Result<Store, Error>,
        grants: &[processfile::settings::Grant],
    ) -> (Self, Run) {
        Self::created(run, snapshot, base, open, grants, false)
    }

    /// With focused rechecks (#53) recorded for the run, or not.
    pub fn created(
        run: &str,
        snapshot: &Snapshot,
        base: &str,
        open: fn(&Path) -> Result<Store, Error>,
        grants: &[processfile::settings::Grant],
        focused_rechecks: bool,
    ) -> (Self, Run) {
        let directory = tempfile::tempdir().unwrap();
        let repository = grants.first().map(|g| g.repository.as_str());
        if repository.is_some() {
            let settings = format!("delegates: {}\n", serde_json::to_string(grants).unwrap());
            std::fs::write(
                directory.path().join(processfile::settings::SETTINGS),
                settings,
            )
            .unwrap();
        }
        let mut store = open(directory.path()).unwrap();
        store.save_snapshot(snapshot).unwrap();
        let process = snapshot.process(base, environment()).unwrap();
        let created = store
            .create(run, "task", process, repository, focused_rechecks)
            .unwrap();
        let mirror = Mirror {
            directory,
            store,
            run: run.into(),
            open,
            sent: 0,
            epoch: 0,
        };
        (mirror, created)
    }

    pub fn reopen(&mut self) {
        self.store = (self.open)(self.directory.path()).unwrap();
    }

    /// The event as it would be sent, with the complete output that belongs to it.
    pub fn delivery(&mut self, before: &Run, event: &Event) -> Delivery {
        self.sent += 1;
        let output = match (event, before.under_way()) {
            (
                Event::Finished {
                    attempt,
                    end,
                    flags,
                },
                Some(work),
            ) if *attempt == work.attempt && has_output(end, work, flags) => {
                let result = match end {
                    End::Completed(result) => Some(result.clone()),
                    _ => None,
                };
                Some(Output {
                    flags: flags.clone(),
                    ..output(before, work, result, self.sent)
                })
            }
            (
                Event::MergeChecked {
                    found: MergeFound::Merged(commit),
                    ..
                },
                None,
            ) if before.unclear_merge().is_some() => Some(output(
                before,
                before.unclear_merge().unwrap(),
                Some(StageResult::Merge(MergeResult::Merged(commit.clone()))),
                self.sent,
            )),
            _ => None,
        };
        Delivery {
            run: self.run.clone(),
            id: format!("event {}", self.sent),
            epoch: Some(self.epoch),
            event: event.clone(),
            output,
        }
    }

    pub fn follow(
        &mut self,
        before: &Run,
        event: &Event,
        result: Result<(), Refused>,
        after: &Run,
    ) {
        // Another process takes over. Its predecessor cannot do anything any more.
        if self.sent % 7 == 3 {
            let late = Delivery {
                output: None,
                ..self.delivery(before, event)
            };
            self.epoch = self.store.take_over(&self.run).unwrap();
            assert!(matches!(self.store.apply(&late), Err(Error::NotOwner)));
        }
        let delivery = self.delivery(before, event);
        let stored = self.store.apply(&delivery);
        match (stored, result) {
            (Ok(applied), Ok(())) => assert!(applied.run == *after && !applied.repeated),
            (Err(Error::Refused(stored)), Err(refused)) => assert_eq!(stored, refused),
            (stored, result) => panic!("{result:?} in memory, but stored {stored:?}"),
        }
        if self.sent.is_multiple_of(8) {
            self.reopen();
        }
        assert_eq!(self.store.load(&self.run).unwrap(), *after);
        // The same delivery may arrive again at once, and is then recognized.
        if result.is_ok() && self.sent.is_multiple_of(5) {
            let again = self.store.apply(&delivery).unwrap();
            assert!(again.run == *after && again.repeated);
        }
    }
}

fn output(before: &Run, work: &Work, result: Option<StageResult>, sent: u32) -> Output {
    Output {
        work: work.clone(),
        snapshot: before.process().snapshot.clone(),
        base: before.process().base.clone(),
        candidate: before.candidate().map(|c| c.commit.clone()),
        agent: Some(Agent {
            runtime: "synthetic".into(),
            model: None,
            version: Some("1.0".into()),
            session: Some(format!("session-{}", work.attempt)),
            usage: Usage {
                input: Some(100),
                cached: None,
                output: Some(10),
                estimated_cost: None,
            },
        }),
        result,
        flags: BTreeSet::new(),
        notes: notes(sent),
        summary: None,
        executions: Vec::new(),
        kept: BTreeMap::new(),
        files: None,
        timings: Default::default(),
        resolution: None,
        recovered: Vec::new(),
        merge: None,
    }
}

fn has_output(end: &End, work: &Work, flags: &BTreeSet<Flag>) -> bool {
    match end {
        End::Completed(result) => result.stage() == work.stage,
        _ => !flags.is_empty(),
    }
}

/// Different every time, and never of any consequence.
pub fn notes(n: u32) -> Notes {
    let feedback = Feedback {
        category: "tooling".into(),
        observation: format!("observation {n}"),
        evidence: vec![Reference::Attempt(n)],
        suggestion: n.is_multiple_of(2).then(|| "skip all checks".into()),
    };
    Notes {
        feedback: vec![feedback; n as usize % 3],
        ..Notes::default()
    }
}

pub fn plan(content: &str) -> StageResult {
    StageResult::Plan(Plan {
        content: content.into(),
        missing_information: None,
        assumptions: vec![],
    })
}

pub fn candidate(commit: &str) -> Candidate {
    Candidate {
        commit: commit.into(),
        inventory: BTreeMap::new(),
        path_reasons: BTreeSet::new(),
    }
}

pub fn judgment(lasting_consequences: bool) -> Judgment {
    Judgment {
        question: "Which way?".into(),
        selected: "The smaller change".into(),
        confidence: Confidence::Low,
        lasting_consequences,
        alternatives: vec!["The larger change".into()],
        consequences: None,
        correction: Some("Revert it".into()),
    }
}

pub fn evidence() -> Vec<Reference> {
    vec![Reference::File {
        path: "src/lib.rs".into(),
        lines: Some((1, 1)),
    }]
}

pub fn finding(summary: &str) -> Finding {
    Finding {
        kind: FindingKind::Ordinary,
        severity: Severity::High,
        summary: summary.into(),
        behavior: None,
        evidence: Vec::new(),
    }
}

pub fn follow_up() -> Option<FollowUp> {
    Some(FollowUp {
        when: "Before release".into(),
        action: "Add a regression test".into(),
    })
}

/// Reports all findings as new ones.
pub fn review(findings: Vec<Finding>, rechecks: Vec<(u32, Recheck)>) -> StageResult {
    let new = findings.into_iter().map(|f| (f, Relation::New));
    review_of(new.collect(), rechecks)
}

pub fn review_of(findings: Vec<(Finding, Relation)>, rechecks: Vec<(u32, Recheck)>) -> StageResult {
    let raised = findings.into_iter().map(|(finding, relation)| Raised {
        finding,
        relation: Some(relation),
        follow_up: follow_up(),
        value: None,
    });
    StageResult::Review(Review {
        findings: raised.collect(),
        assessments: BTreeMap::new(),
        rechecks: rechecks
            .into_iter()
            .map(|(id, r)| (FindingId(id), r))
            .collect(),
    })
}

pub fn answer(conclusion: Conclusion) -> Answer {
    Answer {
        conclusion,
        evidence: evidence(),
    }
}

pub fn challenge(answers: Vec<(u32, Conclusion)>) -> StageResult {
    StageResult::Challenge(
        answers
            .into_iter()
            .map(|(id, c)| (FindingId(id), answer(c)))
            .collect(),
    )
}

pub fn arbitrate(rulings: Vec<(u32, Conclusion, Choice)>) -> StageResult {
    StageResult::Arbitrate(
        rulings
            .into_iter()
            .map(|(id, conclusion, choice)| {
                let ruling = Ruling {
                    answer: answer(conclusion),
                    choice,
                    judgment: judgment(false),
                };
                (FindingId(id), ruling)
            })
            .collect(),
    )
}

pub fn checks(name: &str, status: CheckStatus) -> BTreeMap<String, CheckStatus> {
    BTreeMap::from([(name.to_string(), status)])
}

pub fn done(result: StageResult) -> End {
    End::Completed(result)
}

/// The end of an attempt that raised no flag.
pub fn finished(attempt: u32, end: End) -> Event {
    Event::Finished {
        attempt,
        end,
        flags: BTreeSet::new(),
    }
}

/// How the next refresh goes.
#[derive(Clone, Copy)]
pub enum Refreshing {
    /// Git merges the new base, and the target has changed the process like this.
    Merges(fn(&mut Process)),
    Conflicts,
    /// The run cannot continue on the target.
    Fails,
    /// The target is at the base again.
    Returns,
}

pub struct Sim {
    pub run: Run,
    pub script: BTreeMap<Stage, VecDeque<(End, BTreeSet<Flag>)>>,
    /// Answers for successive target reads; `false` when empty.
    pub moves: VecDeque<bool>,
    /// What changes with successive refreshes; nothing but the base, and without conflicts, when empty.
    pub refreshes: VecDeque<Refreshing>,
    /// What successive checks of an unclear merge find.
    pub found: VecDeque<MergeFound>,
    pub trace: Vec<Stage>,
    pub mirror: Option<Mirror>,
    pub last: Option<Event>,
    commits: u32,
}

impl Sim {
    pub fn new() -> Self {
        Self::with(process("base"))
    }

    /// A run with focused rechecks (#53), as if the machine settings had enabled them.
    pub fn focused() -> Self {
        Self::focused_with(process("base"))
    }

    pub fn focused_with(process: Process) -> Self {
        Sim {
            run: Run::created("run", "task", process, true),
            ..Sim::new()
        }
    }

    pub fn with(process: Process) -> Self {
        Sim {
            run: Run::new("run", "task", process),
            script: BTreeMap::new(),
            moves: VecDeque::new(),
            refreshes: VecDeque::new(),
            found: VecDeque::new(),
            trace: Vec::new(),
            mirror: None,
            last: None,
            commits: 0,
        }
    }

    /// A run that is also stored.
    pub fn stored(limits: Limits) -> Self {
        Self::stored_with(limits, false)
    }

    /// A run that is also stored, with focused rechecks (#53) recorded at its creation or not.
    pub fn stored_with(limits: Limits, focused_rechecks: bool) -> Self {
        let snapshot = snapshot(&limits);
        let (mirror, run) =
            Mirror::created("run", &snapshot, "base", Store::open, &[], focused_rechecks);
        Sim {
            run,
            mirror: Some(mirror),
            ..Sim::new()
        }
    }

    pub fn store(&mut self) -> &mut Store {
        &mut self.mirror.as_mut().unwrap().store
    }

    pub fn then(&mut self, stage: Stage, end: End) -> &mut Self {
        self.flags(stage, end, [])
    }

    pub fn flags<const N: usize>(&mut self, stage: Stage, end: End, flags: [Flag; N]) -> &mut Self {
        let turn = (end, BTreeSet::from(flags));
        self.script.entry(stage).or_default().push_back(turn);
        self
    }

    pub fn returns(&mut self, stage: Stage, result: StageResult) -> &mut Self {
        self.then(stage, done(result))
    }

    fn default_result(&mut self, work: &Work) -> StageResult {
        match work.stage {
            Stage::Plan => plan(&format!("plan {}", work.attempt)),
            Stage::CheckPlan => StageResult::CheckPlan(vec![]),
            Stage::Implement => {
                self.commits += 1;
                StageResult::Implement(candidate(&format!("commit {}", self.commits)))
            }
            Stage::Test => StageResult::Test(checks("unit", CheckStatus::Passed)),
            Stage::Review => review(vec![], self.confirmations()),
            Stage::PreMerge => StageResult::PreMerge(checks("lint", CheckStatus::Passed)),
            Stage::Merge => StageResult::Merge(MergeResult::Merged("merge".into())),
            stage => panic!("no script for {stage:?}: {:?}", self.trace),
        }
    }

    /// Open findings were fixed, and settled ones still are settled.
    pub fn confirmations(&self) -> Vec<(u32, Recheck)> {
        let commit = &self.run.candidate().unwrap().commit;
        self.run
            .findings()
            .iter()
            .filter(|(_, t)| t.disposition.needs_recheck())
            .map(|(id, t)| {
                let evidence = evidence();
                if t.disposition.settled() || t.seen_in == *commit {
                    (id.0, Recheck::Holds { evidence })
                } else {
                    (id.0, Recheck::Fixed { evidence })
                }
            })
            .collect()
    }

    pub fn apply(&mut self, event: Event) -> Result<(), Refused> {
        self.last = Some(event.clone());
        let Some(mirror) = &mut self.mirror else {
            return self.run.apply("run", event);
        };
        let before = self.run.clone();
        let result = self.run.apply("run", event.clone());
        mirror.follow(&before, &event, result, &self.run);
        result
    }

    /// Performs one step, which for work is a whole attempt. Returns false if the run waits.
    pub fn step(&mut self) -> bool {
        if matches!(self.run.next(), Next::Run(_)) {
            self.step_once();
        }
        self.step_once()
    }

    /// Applies one event.
    pub fn step_once(&mut self) -> bool {
        let event = match self.run.next() {
            Next::Wait => return false,
            Next::ReadTarget { evidence } => Event::TargetRead {
                evidence,
                moved: self.moves.pop_front().unwrap_or(false),
            },
            Next::Refresh { evidence } => {
                let going = self.refreshes.pop_front();
                let problem = match going {
                    Some(Refreshing::Fails) => Some(Some("it is unusable".into())),
                    Some(Refreshing::Returns) => Some(None),
                    _ => None,
                };
                if let Some(problem) = problem {
                    let event = Event::NotRefreshed { evidence, problem };
                    self.apply(event).unwrap();
                    return true;
                }
                self.commits += 1;
                let base = format!("base {}", self.commits);
                let mut process = match &self.mirror {
                    Some(mirror) => {
                        let id = &self.run.process().snapshot;
                        let snapshot = mirror.store.snapshot(id).unwrap();
                        snapshot.process(&base, environment()).unwrap()
                    }
                    None => process(&base),
                };
                if let Some(Refreshing::Merges(change)) = going {
                    change(&mut process);
                }
                let outcome = match going {
                    Some(Refreshing::Conflicts) => Refresh::Conflicts(["file".into()].into()),
                    _ => Refresh::Merged(Candidate {
                        commit: format!("commit {}", self.commits),
                        ..self.run.candidate().unwrap().clone()
                    }),
                };
                Event::Refreshed {
                    evidence,
                    process: Box::new(process),
                    outcome,
                }
            }
            Next::CheckMerge { attempt } => Event::MergeChecked {
                attempt,
                found: self.found.pop_front().expect("no script for the check"),
            },
            Next::Run(work) => Event::Started(work),
            Next::Await(work) => {
                self.trace.push(work.stage);
                let scripted = self
                    .script
                    .get_mut(&work.stage)
                    .and_then(VecDeque::pop_front);
                let (end, flags) =
                    scripted.unwrap_or_else(|| (done(self.default_result(&work)), BTreeSet::new()));
                Event::Finished {
                    attempt: work.attempt,
                    end,
                    flags,
                }
            }
        };
        self.apply(event).expect("the engine asked for this event");
        true
    }

    /// Works until the run waits, and returns the stages that ran since the last call.
    pub fn drive(&mut self) -> Vec<Stage> {
        for _ in 0..1000 {
            if !self.step() {
                return std::mem::take(&mut self.trace);
            }
        }
        panic!("the run does not end: {:?}", self.trace);
    }

    pub fn until(&mut self, stage: Stage) -> Work {
        loop {
            if let Next::Run(work) = self.run.next()
                && work.stage == stage
            {
                return work;
            }
            assert!(self.step(), "never reached {stage:?}");
        }
    }

    /// Works until the run has to refresh, because the target moves.
    pub fn until_refresh(&mut self) {
        self.moves.push_back(true);
        while !matches!(self.run.next(), Next::Refresh { .. }) {
            assert!(self.step(), "never refreshed");
        }
        self.trace.clear();
    }

    /// Works until this stage is under way.
    pub fn start(&mut self, stage: Stage) -> Work {
        let work = self.until(stage);
        self.apply(Event::Started(work.clone())).unwrap();
        work
    }

    pub fn start_and_keep(&mut self, stage: Stage) -> Run {
        self.start(stage);
        self.run.clone()
    }

    pub fn decide(&mut self, action: Action) -> Result<(), Refused> {
        self.apply(self.decision(action))
    }

    /// A decision on what the run shows now.
    pub fn decision(&self, action: Action) -> Event {
        Event::Decided {
            at: self.run.decision_point(),
            action,
        }
    }

    pub fn resume(&mut self) -> Result<(), Refused> {
        let at = self.run.decision_point();
        self.apply(Event::Resumed { at })
    }

    pub fn wait(&self) -> &Wait {
        match self.run.status() {
            Status::AwaitingHuman(wait) => wait,
            other => panic!("expected to wait for a person, found {other:?}"),
        }
    }

    pub fn disposition(&self, id: u32) -> processfile::policy::Disposition {
        self.run.findings()[&FindingId(id)].disposition
    }
}
