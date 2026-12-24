//! Runs with random outcomes always end, only complete when every obligation is met, and can be replayed.

mod common;
use common::*;
use processfile::engine::*;
use processfile::model::*;
use processfile::policy::Disposition;
use std::collections::BTreeSet;

/// A small deterministic generator (SplitMix64), so that a failing seed can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }

    fn pick<T: Copy>(&mut self, options: &[T]) -> T {
        options[self.below(options.len() as u64) as usize]
    }

    fn answer(&mut self) -> Answer {
        use Conclusion::*;
        Answer {
            conclusion: self.pick(&[Confirmed, Refuted, PreExisting, Nonblocking, Uncertain]),
            evidence: if self.below(4) == 0 {
                vec![]
            } else {
                evidence()
            },
        }
    }

    fn end(&mut self, run: &Run, work: &Work) -> End {
        match self.below(40) {
            0 => return End::Interrupted,
            1 => return End::Incomplete("malformed".into()),
            2 => return End::UsageLimited { resets_at: None },
            _ => {}
        }
        let status = |fails: bool| {
            if fails {
                CheckStatus::Failed
            } else {
                CheckStatus::Passed
            }
        };
        let result = match work.stage {
            Stage::Plan => plan(&format!("plan {}", self.below(3))),
            Stage::CheckPlan => {
                use ObjectionKind::*;
                let kind = self.pick(&[WrongFact, MissingRequirement, Preference]);
                let objection = Objection {
                    kind,
                    summary: "no".into(),
                };
                StageResult::CheckPlan(vec![objection; self.below(2) as usize])
            }
            Stage::ArbitratePlan => {
                let ruling = match self.below(3) {
                    0 => PlanRuling::Refuted {
                        evidence: evidence(),
                    },
                    1 => PlanRuling::Reconcile {
                        instruction: "merge both".into(),
                    },
                    _ => PlanRuling::Proceed(judgment(self.below(2) == 0)),
                };
                StageResult::ArbitratePlan(PlanArbitration {
                    rulings: vec![ruling],
                    missing_information: None,
                })
            }
            Stage::Implement => {
                StageResult::Implement(candidate(&format!("commit {}", self.below(12))))
            }
            Stage::Test => StageResult::Test(checks("unit", status(self.below(4) == 0))),
            Stage::PreMerge => StageResult::PreMerge(checks("lint", status(self.below(5) == 0))),
            Stage::Review => {
                let commit = &run.candidate().unwrap().commit;
                let rechecks = run
                    .findings()
                    .iter()
                    .filter(|(_, t)| t.disposition.needs_recheck())
                    .map(|(id, t)| {
                        let evidence = evidence();
                        let recheck = match self.below(4) {
                            0 => Recheck::Holds { evidence },
                            1 => Recheck::Reopened { evidence },
                            _ if t.seen_in == *commit => Recheck::Holds { evidence },
                            _ => Recheck::Fixed { evidence },
                        };
                        (id.0, recheck)
                    })
                    .collect();
                let raised = (0..self.below(3)).map(|_| finding(&format!("f{}", self.below(5))));
                review(raised.collect(), rechecks)
            }
            Stage::Challenge => StageResult::Challenge(
                run.findings()
                    .keys()
                    .map(|id| (*id, self.answer()))
                    .collect(),
            ),
            Stage::Arbitrate => StageResult::Arbitrate(
                run.findings()
                    .keys()
                    .map(|id| {
                        let ruling = Ruling {
                            answer: self.answer(),
                            choice: self.pick(&[Choice::Fix, Choice::Proceed, Choice::Replan]),
                            judgment: judgment(false),
                        };
                        (*id, ruling)
                    })
                    .collect(),
            ),
            Stage::Merge => StageResult::Merge(if self.below(3) == 0 {
                MergeResult::TargetMoved
            } else {
                MergeResult::Merged("merge".into())
            }),
            Stage::Verdict | Stage::Approve => unreachable!("computed by the engine"),
        };
        done(result)
    }
}

#[test]
fn random_runs_end_and_complete_only_with_valid_evidence() {
    const THREADS: u64 = 8;
    let (completed, waited, approved) = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..THREADS)
            .map(|n| scope.spawn(move || walk((n..3000).step_by(THREADS as usize))))
            .collect();
        workers.into_iter().fold((0, 0, 0), |sum, worker| {
            let part = worker.join().expect("a walk failed");
            (sum.0 + part.0, sum.1 + part.1, sum.2 + part.2)
        })
    });
    // The walk is only meaningful if it reaches all of these.
    assert!(
        completed > 300 && waited > 300 && approved > 100,
        "{completed} {waited} {approved}"
    );
}

/// Returns how many runs completed, how many ended at a limit, and how many approvals were given.
fn walk(seeds: impl Iterator<Item = u64>) -> (u32, u32, u32) {
    let (mut completed, mut waited, mut approved) = (0, 0, 0);
    for seed in seeds {
        let mut random = Random(seed);
        let mut run = Run::new("task", process("base"));
        let mut finished = false;
        let mut events = Vec::new();
        for step in 0..2000 {
            let event = match run.next() {
                Next::ReadTarget => Event::TargetRead {
                    moved: random.below(8) == 0,
                },
                Next::Refresh => Event::Refreshed {
                    process: process(&format!("base {step}")),
                    candidate: candidate(&format!("refreshed {step}")),
                },
                Next::Run(work) => {
                    let end = random.end(&run, &work);
                    Event::Finished { work, end }
                }
                Next::Wait => match run.status() {
                    Status::Paused { .. } => Event::Resumed,
                    Status::AwaitingHuman(Wait::Approval(_)) => {
                        approved += 1;
                        Event::Decided {
                            evidence: run.evidence_id(),
                            action: Action::Approve,
                        }
                    }
                    Status::AwaitingHuman(wait) => {
                        assert!(matches!(wait, Wait::Limit(_)), "seed {seed}: {wait:?}");
                        waited += 1;
                        finished = true;
                        break;
                    }
                    Status::Completed => {
                        completed += 1;
                        check_completed(seed, &run);
                        finished = true;
                        break;
                    }
                    other => panic!("seed {seed}: stuck in {other:?}"),
                },
            };
            events.push(event.clone());
            run.apply(event)
                .unwrap_or_else(|e| panic!("seed {seed}: {e:?}"));
            // The state survives storage at every step.
            if step % 7 == 0 {
                let stored = serde_json::to_string(&run).unwrap();
                assert_eq!(serde_json::from_str::<Run>(&stored).unwrap(), run);
            }
        }
        assert!(finished, "seed {seed}: no end");
        // The same recorded outcomes lead to the same decisions.
        let mut replay = Run::new("task", process("base"));
        for event in events {
            replay.apply(event).unwrap();
        }
        assert_eq!(replay, run, "seed {seed}");
    }
    (completed, waited, approved)
}

fn check_completed(seed: u64, run: &Run) {
    let commit = &run.candidate().unwrap().commit;
    use Stage::*;
    for stage in [
        Plan, CheckPlan, Implement, Test, Review, Verdict, PreMerge, Approve, Merge,
    ] {
        assert_eq!(
            run.validity(stage),
            Validity::Valid,
            "seed {seed}: {stage:?}"
        );
    }
    let mut open = BTreeSet::new();
    for (id, tracked) in run.findings() {
        use Disposition::*;
        if matches!(tracked.disposition, Open | Disputed | Blocking { .. }) {
            open.insert(id);
        }
        if tracked.disposition == Allowed {
            let approval = run
                .evidence()
                .iter()
                .rev()
                .find(|e| e.stage == Approve)
                .unwrap();
            assert!(matches!(&approval.result, StageResult::Approve(a) if a.by_person));
        }
    }
    assert!(open.is_empty(), "seed {seed}: {open:?} open in {commit}");
}
