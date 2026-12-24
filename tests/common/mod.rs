//! Plays the part of agents, checks and Git. Every stage succeeds unless a script says otherwise.
#![allow(dead_code)]

use processfile::engine::*;
use processfile::model::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
        limits: Limits::default(),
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
    }
}

pub fn evidence() -> Vec<String> {
    vec!["src/lib.rs:1".into()]
}

pub fn finding(summary: &str) -> Finding {
    Finding {
        kind: FindingKind::Ordinary,
        severity: Severity::High,
        summary: summary.into(),
    }
}

pub fn review(findings: Vec<Finding>, rechecks: Vec<(u32, Recheck)>) -> StageResult {
    StageResult::Review(Review {
        findings,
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
    End::Completed {
        result,
        flags: BTreeSet::new(),
    }
}

pub struct Sim {
    pub run: Run,
    pub script: BTreeMap<Stage, VecDeque<End>>,
    /// Answers for successive target reads; `false` when empty.
    pub moves: VecDeque<bool>,
    /// What successive checks of an unclear merge find.
    pub found: VecDeque<MergeFound>,
    pub trace: Vec<Stage>,
    commits: u32,
}

impl Sim {
    pub fn new() -> Self {
        Self::with(process("base"))
    }

    pub fn with(process: Process) -> Self {
        Sim {
            run: Run::new("run", "task", process),
            script: BTreeMap::new(),
            moves: VecDeque::new(),
            found: VecDeque::new(),
            trace: Vec::new(),
            commits: 0,
        }
    }

    pub fn then(&mut self, stage: Stage, end: End) -> &mut Self {
        self.script.entry(stage).or_default().push_back(end);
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
        self.run.apply("run", event)
    }

    /// Performs one step, which for work is a whole attempt. Returns false if the run waits.
    pub fn step(&mut self) -> bool {
        let event = match self.run.next() {
            Next::Wait => return false,
            Next::ReadTarget { evidence } => Event::TargetRead {
                evidence,
                moved: self.moves.pop_front().unwrap_or(false),
            },
            Next::Refresh { evidence } => {
                self.commits += 1;
                let base = format!("base {}", self.commits);
                let candidate = Candidate {
                    commit: format!("commit {}", self.commits),
                    ..self.run.candidate().unwrap().clone()
                };
                Event::Refreshed {
                    evidence,
                    process: Box::new(process(&base)),
                    candidate,
                }
            }
            Next::CheckMerge { attempt } => Event::MergeChecked {
                attempt,
                found: self.found.pop_front().expect("no script for the check"),
            },
            Next::Run(work) => {
                self.apply(Event::Started(work)).unwrap();
                return self.step();
            }
            Next::Await(work) => {
                self.trace.push(work.stage);
                let scripted = self
                    .script
                    .get_mut(&work.stage)
                    .and_then(VecDeque::pop_front);
                let end = scripted.unwrap_or_else(|| done(self.default_result(&work)));
                Event::Finished {
                    attempt: work.attempt,
                    end,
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

    /// Works until this stage is under way.
    pub fn start(&mut self, stage: Stage) -> Work {
        let work = self.until(stage);
        self.apply(Event::Started(work.clone())).unwrap();
        work
    }

    pub fn decide(&mut self, action: Action) -> Result<(), Refused> {
        let evidence = self.run.evidence_id();
        self.apply(Event::Decided { evidence, action })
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
