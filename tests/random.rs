//! Runs with random outcomes, requests and misdelivered events. What must hold is judged by a separate model of the
//! facts (`World`), which knows what was issued, checked, approved and really merged, and not by the engine itself.

mod common;
use common::*;
use processfile::config::Snapshot;
use processfile::engine::*;
use processfile::model::*;
use processfile::policy::{ApprovalReason, Disposition};
use processfile::settings::{Grant, Permission};
use processfile::store::Store;
use std::collections::{BTreeMap, BTreeSet};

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

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Clone>(&mut self, options: &[T]) -> T {
        options[self.below(options.len() as u64) as usize].clone()
    }

    fn snapshot(&mut self) -> Snapshot {
        let limits = Limits {
            plan_corrections: self.pick(&[0, 1, 2]),
            reconciliations: self.pick(&[0, 1, 2]),
            validation_repairs: self.pick(&[0, 1, 3]),
            review_rejections: self.pick(&[0, 1, 2]),
            replans: self.pick(&[0, 1, 2]),
            refreshes: self.pick(&[0, 1, 2]),
            stage_attempts: self.pick(&[0, 3, 20, 40, 40, 40]),
            retries: self.pick(&[0, 1, 2]),
        };
        let extra = self.one_in(3);
        let reviewer = format!("Review {}.", self.below(2));
        let mut files = files(&limits, extra, &reviewer);
        let blocking = self.pick(&["low", "medium", "high", "high"]);
        let review = format!("review: {{ blocking_severity: {blocking} }}\n");
        let definition = files.0.get_mut("Processfile.yaml").unwrap();
        definition.extend(review.into_bytes());
        Snapshot::resolve(&files).unwrap()
    }

    fn answer(&mut self, run: &Run) -> Answer {
        use Conclusion::*;
        Answer {
            conclusion: self.pick(&[Confirmed, Refuted, PreExisting, Nonblocking, Uncertain]),
            evidence: match self.one_in(4) {
                true => vec![],
                false => self.evidence(run),
            },
        }
    }

    /// Sometimes a check, whether or not it passed, by itself or among other evidence.
    fn evidence(&mut self, run: &Run) -> Vec<Reference> {
        let tested = run.evidence().iter().rev().find(|e| e.stage == Stage::Test);
        let check = Reference::Check {
            name: self.pick(&["advice", "advice", "unit"]).into(),
            attempt: tested.unwrap().attempt,
        };
        match self.below(6) {
            0 | 1 => vec![check],
            2 => [evidence(), vec![check]].concat(),
            _ => evidence(),
        }
    }

    fn repeat_evidence(&mut self, run: &Run, tracked: &TrackedFinding) -> Vec<Reference> {
        if let Some(held) = tracked.held.last()
            && self.one_in(2)
        {
            return held.evidence.clone();
        }
        if self.one_in(2) {
            vec![Reference::Commit(run.candidate().unwrap().commit.clone())]
        } else {
            self.evidence(run)
        }
    }

    fn check_results(&mut self, process: &Process, trigger: Trigger) -> Results {
        let mut results = Results::new();
        for (name, check) in &process.checks {
            if check.run_on.contains(&trigger) {
                let status = match self.below(24) {
                    0 => continue,
                    1 => CheckStatus::NoResult("no device".into()),
                    2..6 => CheckStatus::Failed,
                    _ => CheckStatus::Passed,
                };
                results.insert(name.clone(), status);
            }
        }
        results
    }

    /// The end of any attempt except a merge.
    fn end(&mut self, run: &Run, process: &Process, stage: Stage) -> End {
        match self.below(50) {
            0 => return End::Interrupted,
            1 => return End::Incomplete("malformed".into()),
            2 => return End::UsageLimited { resets_at: None },
            3 => return End::Blocked("no login".into()),
            _ => {}
        }
        let result = match stage {
            Stage::Plan => {
                let n = self.below(6);
                StageResult::Plan(Plan {
                    content: format!("plan {n}"),
                    missing_information: self.one_in(25).then(|| "the format".into()),
                    assumptions: if n == 0 { vec![judgment(true)] } else { vec![] },
                })
            }
            Stage::CheckPlan => {
                use ObjectionKind::*;
                let objection = Objection {
                    kind: self.pick(&[WrongFact, MissingRequirement, Preference]),
                    summary: "no".into(),
                };
                StageResult::CheckPlan(vec![objection; self.below(2) as usize])
            }
            Stage::ArbitratePlan => {
                let ruling = match self.below(4) {
                    0 => PlanRuling::Refuted {
                        evidence: evidence(),
                    },
                    1 => PlanRuling::Proceed(judgment(self.one_in(2))),
                    _ => PlanRuling::Reconcile {
                        instruction: "merge both".into(),
                    },
                };
                StageResult::ArbitratePlan(PlanArbitration {
                    rulings: vec![ruling],
                    missing_information: None,
                })
            }
            Stage::Implement => {
                let n = self.below(12);
                let mut candidate = candidate(&format!("commit {n}"));
                if n >= 6 {
                    let change = Digest::of(&(n % 2));
                    candidate.inventory.insert("item".into(), change);
                }
                if n < 2 {
                    candidate.path_reasons.insert(PathReason::Unclassified);
                }
                StageResult::Implement(candidate)
            }
            Stage::Test => {
                StageResult::Test(self.check_results(process, Trigger::PostImplementation))
            }
            Stage::PreMerge => {
                StageResult::PreMerge(self.check_results(process, Trigger::PreMerge))
            }
            Stage::Review => {
                let commit = &run.candidate().unwrap().commit;
                let rechecks = run
                    .findings()
                    .iter()
                    .filter_map(|(id, t)| {
                        let choice = self.below(6);
                        // Sometimes one that is fixed is confirmed too, although nobody has to.
                        if !t.disposition.needs_recheck() && choice > 1 {
                            return None;
                        }
                        let evidence = self.evidence(run);
                        // Sometimes a held disagreement is withdrawn with a supported confirmation.
                        if t.disagrees() && self.one_in(3) {
                            let evidence = common::evidence();
                            return Some((id.0, Recheck::Holds { evidence }));
                        }
                        let recheck = match choice {
                            0 => Recheck::Holds { evidence },
                            1 => Recheck::Reopened {
                                evidence: self.repeat_evidence(run, t),
                                value: self.one_in(2).then(|| "changed caller".into()),
                            },
                            _ if t.seen_in == *commit => Recheck::Holds { evidence },
                            _ => Recheck::Fixed { evidence },
                        };
                        Some((id.0, recheck))
                    })
                    .collect();
                let raised = (0..self.below(3)).map(|_| {
                    let n = self.below(6);
                    let kind = if n == 0 {
                        FindingKind::Validation
                    } else {
                        FindingKind::Ordinary
                    };
                    let finding = Finding {
                        kind,
                        severity: self.pick(&[Severity::Low, Severity::Medium, Severity::High]),
                        ..finding(&format!("f{n}"))
                    };
                    // Mostly an earlier one, and sometimes one that does not exist.
                    let known = run.findings().len() as u64;
                    let id = FindingId(self.below(known + 1) as u32 + u32::from(!self.one_in(20)));
                    let relation = match self.below(6) {
                        0 | 1 => Relation::Continues(id),
                        2 => Relation::CausedByFixOf(id),
                        _ => Relation::New,
                    };
                    (finding, relation)
                });
                let StageResult::Review(mut review) = review_of(raised.collect(), rechecks) else {
                    unreachable!()
                };
                for raised in &mut review.findings {
                    if self.one_in(30) {
                        raised.follow_up = None;
                    }
                    if let Some(Relation::Continues(id)) = raised.relation
                        && let Some(t) = run.findings().get(&id)
                    {
                        raised.finding.evidence = self.repeat_evidence(run, t);
                        raised.value = self.one_in(2).then(|| "changed caller".into());
                    }
                }
                // Sometimes several answers are about one finding, such as a `Reopened` with an escalation.
                let reopened = review
                    .rechecks
                    .iter()
                    .find_map(|(id, r)| matches!(r, Recheck::Reopened { .. }).then_some(*id));
                if let Some(id) = reopened.filter(|_| self.one_in(3)) {
                    let t = &run.findings()[&id];
                    for raised in &mut review.findings {
                        if matches!(raised.relation, Some(Relation::Continues(_))) {
                            raised.relation = Some(Relation::Continues(id));
                            raised.finding.evidence = self.repeat_evidence(run, t);
                        }
                    }
                }
                // Mostly the item is assessed, whether or not that is necessary.
                if self.below(4) > 0 {
                    review.assessments = self.assessments(run);
                }
                StageResult::Review(review)
            }
            Stage::Challenge => {
                let ids = run.findings().keys();
                StageResult::Challenge(ids.map(|id| (*id, self.answer(run))).collect())
            }
            Stage::Arbitrate => {
                let ids = run.findings().keys();
                StageResult::Arbitrate(
                    ids.map(|id| {
                        let ruling = Ruling {
                            answer: self.answer(run),
                            choice: self.pick(&[Choice::Fix, Choice::Proceed, Choice::Replan]),
                            judgment: judgment(false),
                        };
                        (*id, ruling)
                    })
                    .collect(),
                )
            }
            Stage::Merge | Stage::Verdict | Stage::Approve => unreachable!("not made here"),
        };
        End::Completed(result)
    }

    fn flags(&mut self) -> BTreeSet<Flag> {
        self.one_in(60)
            .then_some(Flag::DataLoss)
            .into_iter()
            .collect()
    }

    fn assessments(&mut self, run: &Run) -> BTreeMap<String, Assessment> {
        let assessment = match self.below(8) {
            0 => Assessment::Sound,
            1 => Assessment::ValidationLost(format!("loss {}", self.below(2))),
            _ => {
                let tested = run.evidence().iter().rev().find(|e| e.stage == Stage::Test);
                let named = Reference::Check {
                    name: self.pick(&["advice", "advice", "unit"]).into(),
                    attempt: tested.unwrap().attempt,
                };
                Assessment::Equivalent(vec![named])
            }
        };
        let items = run.candidate().unwrap().inventory.keys().cloned();
        // Sometimes also what has disappeared.
        let gone = (self.below(3) > 0).then(|| "item".to_string());
        let items = items.chain(gone);
        items.map(|item| (item, assessment.clone())).collect()
    }

    fn unclear_end(&mut self) -> End {
        self.pick(&[
            done(StageResult::Merge(MergeResult::Unknown)),
            End::Interrupted,
            End::Incomplete("no output".into()),
            End::UsageLimited { resets_at: None },
        ])
    }

    fn action(&mut self) -> Action {
        let why = || "a person says so".to_string();
        match self.below(13) {
            12 => Action::Merged(self.below(2) == 0),
            0 => Action::Cancel,
            1 => Action::Approve,
            2..4 => Action::Retry,
            4..7 => Action::Fix(why()),
            7..9 => Action::Replan(why()),
            _ => {
                use Stage::*;
                Action::Repeat(
                    self.pick(&[CheckPlan, Test, Review, Challenge, PreMerge, Merge]),
                    why(),
                )
            }
        }
    }
}

type Results = BTreeMap<String, CheckStatus>;

/// Which checks ran, on which commit and base.
type Checked = (Stage, String, String, Digest);

struct Flight {
    attempt: u32,
    stage: Stage,
    /// A person asked for something else, so the result does not count.
    superseded: bool,
}

/// The facts outside the engine, and what was reported to it.
struct World {
    process: Process,
    /// The run has focused rechecks (#53). Otherwise the rules before them apply.
    focused: bool,
    target: String,
    /// The one merge that really happened.
    landed: Option<String>,
    /// That merge, or its absence, is not known to the engine.
    unclear: bool,
    issued: u32,
    flight: Option<Flight>,
    candidate: Option<Candidate>,
    lasting: bool,
    flags: BTreeSet<Flag>,
    results: BTreeMap<Checked, Results>,
    reviewed: BTreeSet<(String, String)>,
    /// What the last complete review that says something about an item says, and about which change.
    assessed: BTreeMap<String, (Digest, Assessment)>,
    /// What was lost with an earlier base, or is replaced since, even if it came back.
    gone: BTreeSet<String>,
    /// What it says replaces an item that is not changed any more.
    replaced: BTreeMap<String, Assessment>,
    /// The checks that passed among the evidence that closed a finding, or confirmed later that it is closed.
    relied: BTreeMap<FindingId, BTreeSet<String>>,
    cited: BTreeMap<FindingId, Vec<Reference>>,
    /// The findings that a challenger had to look at, at some time.
    serious: BTreeSet<FindingId>,
    approved: BTreeSet<Digest>,
    /// The base that is in the candidate.
    contains: String,
    /// The changed items that the last review saw, and the base that it was made for.
    seen: (String, BTreeSet<String>),
}

impl World {
    fn new(process: Process, focused: bool) -> Self {
        World {
            focused,
            target: process.base.clone(),
            process,
            landed: None,
            unclear: false,
            issued: 0,
            flight: None,
            candidate: None,
            lasting: false,
            flags: BTreeSet::new(),
            results: BTreeMap::new(),
            reviewed: BTreeSet::new(),
            assessed: BTreeMap::new(),
            gone: BTreeSet::new(),
            replaced: BTreeMap::new(),
            relied: BTreeMap::new(),
            cited: BTreeMap::new(),
            serious: BTreeSet::new(),
            approved: BTreeSet::new(),
            contains: String::new(),
            seen: Default::default(),
        }
    }

    /// Whether this review says nothing about a change that has disappeared since the base moved.
    fn overlooks_what_is_gone(&self, review: &Review) -> bool {
        let inventory = &self.candidate.as_ref().unwrap().inventory;
        let (base, items) = &self.seen;
        let mut gone = items.iter().filter(|item| !inventory.contains_key(*item));
        let moved = *base != self.process.base;
        gone.any(|item| {
            (moved || self.gone.contains(item)) && !review.assessments.contains_key(item)
        })
    }

    fn merging(&self) -> bool {
        let flight = self.flight.as_ref();
        flight.is_some_and(|flight| flight.stage == Stage::Merge)
    }

    fn commit(&self) -> String {
        self.candidate.as_ref().unwrap().commit.clone()
    }

    fn required(&self, trigger: Trigger) -> Vec<(&String, &Check)> {
        let checks = self.process.checks.iter();
        checks
            .filter(|(_, c)| c.required && c.run_on.contains(&trigger))
            .collect()
    }

    fn checked(&self, stage: Stage) -> Checked {
        let trigger = match stage {
            Stage::PreMerge => Trigger::PreMerge,
            _ => Trigger::PostImplementation,
        };
        let definition = Digest::of(&self.required(trigger));
        (stage, self.commit(), self.process.base.clone(), definition)
    }

    /// What a person has to approve, if anything.
    fn needs_approval(&self) -> Option<Digest> {
        let candidate = self.candidate.as_ref().unwrap();
        let reasons = (&self.flags, &candidate.path_reasons, self.lasting);
        let needed = self.lasting || !self.flags.is_empty() || !candidate.path_reasons.is_empty();
        needed.then(|| Digest::of(&(&candidate.commit, &self.process.base, reasons)))
    }

    /// A replacement counts only as long as one of the checks that were named passes on the current candidate.
    fn still_holds(&self, assessment: &Assessment) -> bool {
        let Assessment::Equivalent(checks) = assessment else {
            return true;
        };
        let results = &self.results[&self.checked(Stage::Test)];
        checks.iter().any(|reference| {
            let Reference::Check { name, .. } = reference else {
                return false;
            };
            results.get(name) == Some(&CheckStatus::Passed)
        })
    }

    /// Whether this review says nothing about a change that was replaced by a check that no longer passes.
    fn overlooks_lost_replacement(&self, review: &Review) -> bool {
        let inventory = &self.candidate.as_ref().unwrap().inventory;
        inventory.iter().any(|(item, change)| {
            let assessed = self.assessed.get(item).filter(|(last, _)| last == change);
            !review.assessments.contains_key(item)
                && assessed.is_some_and(|(_, assessment)| !self.still_holds(assessment))
        })
    }

    /// The same for something that disappeared with an earlier base. After another move of the base, it always has to be said
    /// again.
    fn overlooks_what_replaces_the_gone(&self, review: &Review) -> bool {
        let inventory = &self.candidate.as_ref().unwrap().inventory;
        self.replaced.iter().any(|(item, assessment)| {
            !inventory.contains_key(item)
                && !review.assessments.contains_key(item)
                && (self.seen.0 != self.process.base || !self.still_holds(assessment))
        })
    }

    fn passes(&self, name: &str) -> bool {
        let results = self.results.get(&self.checked(Stage::Test));
        results.is_some_and(|results| results.get(name) == Some(&CheckStatus::Passed))
    }

    /// Whether a finding was closed because of an advisory check that does not pass any more.
    fn basis_lost(&self, id: &FindingId) -> bool {
        let mut relied = self.relied.get(id).into_iter().flatten();
        relied.any(|name| name == "advice" && !self.passes(name))
    }

    /// Follows what answers say about findings, if they count.
    fn rely(&mut self, before: &Run, result: &StageResult, after: &Run) {
        use Disposition::*;
        let was = |id: &FindingId| before.findings().get(id).map(|t| t.disposition);
        let answers: Vec<(FindingId, &Vec<Reference>)> = match result {
            StageResult::Review(review) => {
                let rechecks = review.rechecks.iter();
                let closing = rechecks.filter_map(|(id, recheck)| match recheck {
                    // Nobody has asked whether it is still fixed, so this changes nothing.
                    Recheck::Holds { .. } if was(id) == Some(Fixed) && !self.basis_lost(id) => None,
                    Recheck::Fixed { evidence } | Recheck::Holds { evidence } => {
                        Some((*id, evidence))
                    }
                    Recheck::Reopened { .. } => None,
                });
                closing.collect()
            }
            StageResult::Challenge(answers) => {
                let open = answers.iter().filter(|(id, _)| was(id) == Some(Open));
                open.map(|(id, answer)| (*id, &answer.evidence)).collect()
            }
            StageResult::Arbitrate(rulings) => {
                let disputed = rulings.iter().filter(|(id, _)| was(id) == Some(Disputed));
                let evidence = disputed.map(|(id, ruling)| (*id, &ruling.answer.evidence));
                evidence.collect()
            }
            _ => return,
        };
        for (id, tracked) in after.findings() {
            let cited = self.cited.entry(*id).or_default();
            let refs = match result {
                StageResult::Review(r) => r.rechecks.get(id).map(|answer| match answer {
                    Recheck::Fixed { evidence }
                    | Recheck::Holds { evidence }
                    | Recheck::Reopened { evidence, .. } => evidence,
                }),
                StageResult::Challenge(a) if was(id) == Some(Open) => {
                    a.get(id).map(|a| &a.evidence)
                }
                StageResult::Arbitrate(a) if was(id) == Some(Disputed) => {
                    a.get(id).map(|a| &a.answer.evidence)
                }
                _ => None,
            };
            // What was raised about it, explicitly or with the same content.
            let mut remember = |r: &Reference| {
                if !cited.contains(r) {
                    cited.push(r.clone());
                }
            };
            if let StageResult::Review(review) = result {
                for raised in &review.findings {
                    let held = tracked.held.iter().filter_map(|h| h.raised.as_ref());
                    let mut forms = [&tracked.finding]
                        .into_iter()
                        .chain(&tracked.restated)
                        .chain(held);
                    if raised.relation == Some(Relation::Continues(*id))
                        || forms.any(|form| *form == raised.finding)
                    {
                        raised.finding.evidence.iter().for_each(&mut remember);
                    }
                }
            }
            refs.into_iter().flatten().for_each(remember);
            if self.focused {
                assert!(cited.iter().all(|r| tracked.cited.contains(r)));
            } else {
                // Without focused rechecks, nothing of #53 is recorded.
                assert!(tracked.cited.is_empty() && tracked.held.is_empty());
                assert!(tracked.follow_up.is_none());
            }
            let earlier = before.findings().get(id);
            if !closed(tracked) || earlier.is_none_or(|t| t.reopened != tracked.reopened) {
                self.relied.remove(id);
            }
        }
        for (id, evidence) in answers {
            if !closed(&after.findings()[&id]) {
                continue;
            }
            let named = evidence.iter().filter_map(|reference| match reference {
                Reference::Check { name, .. } => Some(name.clone()),
                _ => None,
            });
            let earlier = self.relied.remove(&id).unwrap_or_default();
            let all = earlier.into_iter().chain(named);
            let passing = all.filter(|name| self.passes(name)).collect();
            self.relied.insert(id, passing);
        }
    }

    /// A finding is only minor as long as it always was below the blocking severity.
    fn weigh(&mut self, run: &Run) {
        for (id, tracked) in run.findings() {
            match tracked.disposition {
                Disposition::Minor => {
                    assert!(!self.serious.contains(id), "{id:?} was released");
                    assert!(
                        tracked.severity() < self.process.blocking_severity,
                        "{id:?}"
                    );
                    assert_eq!(tracked.kind(), FindingKind::Ordinary);
                }
                Disposition::Fixed => {}
                _ => {
                    self.serious.insert(*id);
                }
            }
        }
    }

    fn may_start(&self, work: &Work) {
        assert!(self.flight.is_none(), "two attempts at once");
        assert!(!self.unclear, "{:?} before the merge is clear", work.stage);
        assert_eq!(self.landed, None, "{:?} after the merge", work.stage);
        assert_eq!(work.attempt, self.issued + 1);
        if work.stage > Stage::Implement {
            assert_eq!(self.contains, self.process.base, "the base is missing");
        }
        if work.stage != Stage::Merge {
            return;
        }
        let commit = self.commit();
        assert_eq!(work.inputs[&Input::Candidate], Digest::of(&commit));
        for (stage, trigger) in [
            (Stage::Test, Trigger::PostImplementation),
            (Stage::PreMerge, Trigger::PreMerge),
        ] {
            let results = &self.results[&self.checked(stage)];
            for (name, _) in self.required(trigger) {
                assert_eq!(results.get(name), Some(&CheckStatus::Passed), "{name}");
            }
        }
        let version = (commit, self.process.base.clone());
        assert!(self.reviewed.contains(&version), "not reviewed");
        for (item, change) in &self.candidate.as_ref().unwrap().inventory {
            let (assessed, assessment) = &self.assessed[item];
            assert_eq!(assessed, change, "another change was assessed");
            assert!(self.still_holds(assessment), "no replacement passes");
        }
        for (item, assessment) in &self.replaced {
            let holds = self.still_holds(assessment);
            assert!(holds, "nothing replaces {item}, which disappeared");
        }
        for id in self.relied.keys() {
            assert!(!self.basis_lost(id), "{id:?} relies on a check that fails");
        }
        if let Some(needed) = self.needs_approval() {
            assert!(self.approved.contains(&needed), "not approved");
        }
    }

    /// Carries out a merge like Git would: it succeeds only if the target still is the base. The report may be lost.
    fn merge(&mut self, random: &mut Random, attempt: u32) -> End {
        let moved = self.target != self.process.base;
        if moved || random.one_in(3) {
            return match random.below(4) {
                0 => End::FailedToStart("no git".into()),
                1 => End::Blocked("locked".into()),
                2 if moved => done(StageResult::Merge(MergeResult::TargetMoved)),
                _ => random.unclear_end(),
            };
        }
        assert_eq!(self.landed, None, "merged twice");
        let merge = format!("{} by {attempt}", self.commit());
        self.landed = Some(merge.clone());
        self.target = merge.clone();
        if random.one_in(2) {
            random.unclear_end()
        } else {
            done(StageResult::Merge(MergeResult::Merged(merge)))
        }
    }

    fn look(&self) -> MergeFound {
        match &self.landed {
            Some(merge) => MergeFound::Merged(merge.clone()),
            None if self.target != self.process.base => MergeFound::TargetMoved,
            None => MergeFound::NotMerged,
        }
    }

    /// Follows an event that the engine accepted.
    /// `usable` says whether the result refers only to what exists.
    fn follow(&mut self, event: &Event, usable: bool) {
        match event {
            Event::Started(work) => {
                self.issued = work.attempt;
                self.flight = Some(Flight {
                    attempt: work.attempt,
                    stage: work.stage,
                    superseded: false,
                });
            }
            Event::Finished {
                attempt,
                end,
                flags,
            } => {
                // Nobody has to complete anything for a warning to count.
                self.flags.extend(flags);
                let flight = self.flight.take().expect("accepted without being issued");
                assert_eq!(flight.attempt, *attempt);
                if flight.stage == Stage::Merge {
                    let known = matches!(end, End::FailedToStart(_) | End::Blocked(_))
                        || matches!(end, End::Completed(result)
                            if *result != StageResult::Merge(MergeResult::Unknown));
                    self.unclear = !known;
                }
                if let End::Completed(result) = end {
                    assert_eq!(result.stage(), flight.stage);
                    self.follow_result(result, flight.superseded, usable);
                }
            }
            Event::Refreshed {
                process, outcome, ..
            } => {
                self.process = (**process).clone();
                match outcome {
                    Refresh::Merged(candidate) => {
                        self.contains = process.base.clone();
                        self.candidate = Some(candidate.clone());
                    }
                    Refresh::Conflicts(_) => {}
                }
            }
            Event::NotRefreshed { .. } => {}
            Event::MergeChecked { found, .. } => self.unclear = *found == MergeFound::Unknown,
            Event::Authorized(_) | Event::DelegatedAuthorized { .. } => {
                unreachable!("no advance authorization")
            }
            Event::Delegated { .. } => unreachable!("only stale approvals are sent"),
            Event::DelegatedFix { .. } => self.approved.clear(),
            Event::Decided { action, .. } => {
                if *action == Action::Approve {
                    self.approved.extend(self.needs_approval());
                }
                if let Some(flight) = &mut self.flight {
                    flight.superseded |= matches!(
                        (action, flight.stage),
                        (Action::Fix(_), Stage::Implement) | (Action::Replan(_), Stage::Plan)
                    );
                }
            }
            Event::TargetRead { .. } | Event::Resumed { .. } => {}
        }
    }

    fn follow_result(&mut self, result: &StageResult, superseded: bool, usable: bool) {
        match result {
            StageResult::Plan(plan) if !superseded => {
                self.lasting = plan.assumptions.iter().any(|a| a.lasting_consequences);
            }
            StageResult::Implement(candidate) if !superseded => {
                self.contains = self.process.base.clone();
                self.candidate = Some(candidate.clone());
            }
            StageResult::Test(results) | StageResult::PreMerge(results) => {
                let checked = self.checked(result.stage());
                self.results.insert(checked, results.clone());
            }
            StageResult::Review(review) if usable => {
                let version = (self.commit(), self.process.base.clone());
                self.reviewed.insert(version);
                let inventory = &self.candidate.as_ref().unwrap().inventory;
                if self.seen.0 != self.process.base {
                    let seen = self.seen.1.iter();
                    let gone = seen.filter(|item| !inventory.contains_key(*item));
                    self.gone.extend(gone.cloned());
                }
                self.seen = (
                    self.process.base.clone(),
                    inventory.keys().cloned().collect(),
                );
                self.replaced
                    .retain(|item, _| !inventory.contains_key(item));
                for (item, assessment) in &review.assessments {
                    if let Some(change) = inventory.get(item) {
                        let assessed = (change.clone(), assessment.clone());
                        self.assessed.insert(item.clone(), assessed);
                    } else if matches!(assessment, Assessment::Equivalent(_)) {
                        self.replaced.insert(item.clone(), assessment.clone());
                    } else {
                        self.replaced.remove(item);
                    }
                }
            }
            _ => {}
        }
    }

    /// The run is completed if and only if a merge happened and the engine could know it.
    fn compare(&self, run: &Run) {
        if let Status::AwaitingHuman(Wait::Approval(reasons)) = run.status() {
            for (id, t) in run.findings() {
                assert_eq!(
                    reasons.contains(&ApprovalReason::ReviewerDisagrees(*id)),
                    t.disagrees()
                );
            }
        }
        let known = self.landed.is_some() && !self.unclear && !self.merging();
        assert_eq!(run.status() == &Status::Completed, known);
        if run.status() == &Status::Stopped {
            assert!(self.landed.is_none() && !self.unclear && !self.merging());
        }
        assert_eq!(run.candidate(), self.candidate.as_ref());
        // Whatever is outstanding comes first. No limit or request hides it.
        let asked = run.status() == &Status::AwaitingHuman(Wait::UnknownMergeOutcome);
        if self.unclear && !asked {
            assert!(matches!(run.next(), Next::CheckMerge { .. }));
        }
        if self.flight.is_some() && run.status() != &Status::Stopped {
            assert!(matches!(run.next(), Next::Await(_)));
        }
    }
}

/// How often each interesting situation occurred. The walk is only meaningful if it reaches all of them.
type Tally = BTreeMap<&'static str, u32>;

fn grants() -> [Grant; 2] {
    let approver = Grant {
        delegate: "approver".into(),
        granted_by: "Ada".into(),
        repository: "/project".into(),
        target: "main".into(),
        may: [Permission::Approve].into(),
        allow_reasons: Default::default(),
    };
    [
        Grant {
            delegate: "fixer".into(),
            may: [Permission::Approve, Permission::Fix].into(),
            ..approver.clone()
        },
        approver,
    ]
}

#[derive(Debug, PartialEq)]
enum Correction {
    Allowed,
    Finding,
    Other,
}

struct Walk {
    random: Random,
    run: Run,
    world: World,
    events: Vec<Event>,
    /// How many more times a person intervenes.
    patience: u64,
    tally: Tally,
    mirror: Option<Mirror>,
}

impl Walk {
    fn new(seed: u64) -> (Self, Process) {
        let mut random = Random(seed);
        let snapshot = random.snapshot();
        let process = snapshot.process("base", environment()).unwrap();
        // Some runs are stored too, and loaded again for every event. Each thread gets its share of them.
        let stored = (seed / THREADS).is_multiple_of(40);
        // Two in three runs have focused rechecks (#53), the others the rules before them.
        let focused = !seed.is_multiple_of(3);
        let open = Store::open_without_flush;
        let mirror =
            stored.then(|| Mirror::created("run", &snapshot, "base", open, &grants(), focused).0);
        let walk = Walk {
            patience: random.below(8),
            random,
            mirror,
            run: Run::created("run", "task", process.clone(), focused),
            world: World::new(process.clone(), focused),
            events: Vec::new(),
            tally: Tally::new(),
        };
        (walk, process)
    }

    fn count(&mut self, what: &'static str) {
        *self.tally.entry(what).or_default() += 1;
    }

    fn correction(&self, grant: &Grant, message: &str) -> Correction {
        use Disposition::*;
        if !matches!(self.run.status(), Status::AwaitingHuman(Wait::Approval(_)))
            || !grant.may.contains(&Permission::Fix)
            || message.trim().is_empty()
            || !self.world.flags.is_empty()
            || self
                .world
                .candidate
                .as_ref()
                .unwrap()
                .path_reasons
                .iter()
                .any(|p| *p != PathReason::Unclassified)
            || !self.world.process.checks.values().any(|c| c.required)
            || self.run.decisions().iter().any(|d| {
                d.judgment.lasting_consequences
                    && d.subject == Subject::Plan(Digest::of(&self.run.plan()))
            })
        {
            return Correction::Other;
        }
        if self.run.findings().values().any(|t| {
            t.disagrees()
                || t.disposition == Allowed
                || (t.finding.kind == FindingKind::Validation
                    && matches!(
                        t.disposition,
                        Rejected | PreExisting | Nonblocking | Allowed
                    ))
        }) {
            return Correction::Finding;
        }
        Correction::Allowed
    }

    /// Applies an event. A refused one must change nothing.
    fn apply(&mut self, event: Event) -> Result<(), Refused> {
        let before = self.run.clone();
        let expected = match &event {
            Event::DelegatedFix { at, grant, message } if **at == before.decision_point() => {
                self.correction(grant, message)
            }
            _ => Correction::Other,
        };
        let result = self.run.apply("run", event.clone());
        if let Event::DelegatedFix { grant, message, .. } = &event {
            assert_eq!(
                result.is_ok(),
                expected == Correction::Allowed,
                "{event:?}: {result:?}"
            );
            if result.is_ok() {
                self.count("delegated correction");
                assert_eq!(self.run.requests().len(), before.requests().len() + 1);
                let request = self.run.requests().last().unwrap();
                assert_eq!(request.stage, Stage::Implement);
                assert_eq!(
                    request.cause,
                    Cause::Delegated {
                        grant: grant.clone(),
                        message: message.clone()
                    }
                );
                assert_eq!(self.run.evidence(), before.evidence());
                for limit in [
                    Limit::StageAttempts,
                    Limit::Reconciliations,
                    Limit::Replans,
                    Limit::Refreshes,
                ] {
                    assert_eq!(self.run.allowance(limit), before.allowance(limit));
                }
                assert!(matches!(
                    self.run.status(),
                    Status::Running | Status::AwaitingHuman(Wait::Limit(Limit::StageAttempts))
                ));
            } else {
                self.count("delegated correction refused");
                if expected == Correction::Finding {
                    self.count("refused only because of a finding");
                }
            }
        }
        if let Some(mirror) = &mut self.mirror {
            mirror.follow(&before, &event, result, &self.run);
        }
        if result.is_ok() {
            let usable = names_known_findings(&before, &event);
            let failed = |attempt| self.run.failures().contains_key(attempt);
            let failed = matches!(&event, Event::Finished { attempt, .. } if failed(attempt));
            let review = match &event {
                Event::Finished {
                    end: End::Completed(StageResult::Review(review)),
                    ..
                } => Some(review),
                _ => None,
            };
            // A person asked for another review meanwhile, so this one is only kept as history.
            let superseded = review.is_some()
                && before.under_way().is_some_and(|work| {
                    before.attempt(work.attempt) == AttemptState::UnderWay { superseded: true }
                });
            let counts = usable && !failed && !superseded;
            if let Some(review) = review
                && !superseded
                && self.world.overlooks_lost_replacement(review)
            {
                assert!(
                    !counts,
                    "a replacement that no longer passes was overlooked"
                );
                self.count("replacement lost");
            }
            if let Some(review) = review
                && !superseded
                && self.world.overlooks_what_is_gone(review)
            {
                assert!(!counts, "a change that disappeared was overlooked");
                self.count("disappeared change");
            }
            if let Some(review) = review
                && !superseded
                && self.world.overlooks_what_replaces_the_gone(review)
            {
                assert!(
                    !counts,
                    "what replaces something that is gone was overlooked"
                );
                self.count("replacement of what is gone lost");
            }
            // If the checks are to be repeated, their next result decides.
            let tested = before.validity(Stage::Test) == Validity::Valid;
            if let Some(review) = review.filter(|_| counts && tested) {
                for (id, tracked) in before.findings() {
                    if !closed(tracked) || !self.world.basis_lost(id) {
                        continue;
                    }
                    self.count("closed finding lost its evidence");
                    let now = &self.run.findings()[id];
                    let reopened = now.reopened.len() > tracked.reopened.len();
                    let answered = review.rechecks.contains_key(id) || reopened;
                    assert!(answered, "{id:?} was overlooked");
                }
            }
            self.follow_review(&before, &event, counts);
            self.world.follow(&event, counts);
            if let Event::Finished {
                end: End::Completed(result),
                attempt,
                ..
            } = &event
                && !failed
                && usable
                && self.run.attempt(*attempt) == AttemptState::Completed(Validity::Valid)
            {
                self.world.rely(&before, result, &self.run);
            }
            self.world.weigh(&self.run);
            let minor = |run: &Run| {
                let findings = run.findings().values();
                findings
                    .filter(|t| t.disposition == Disposition::Minor)
                    .count()
            };
            if matches!(event, Event::Refreshed { .. }) && minor(&self.run) < minor(&before) {
                self.count("weighed again");
            }
            if let Event::Finished { flags, .. } = &event
                && failed
                && !flags.is_empty()
            {
                self.count("flag from a failed attempt");
            }
            check_identity(&before, &self.run, usable);
            if !usable {
                self.count("wrong reference");
            }
            let caused = |(_, t): &(_, &TrackedFinding)| t.caused_by.is_some();
            if self.run.findings().iter().filter(caused).count()
                > before.findings().iter().filter(caused).count()
            {
                self.count("caused by a fix");
            }
            let restated = |run: &Run| {
                run.findings()
                    .values()
                    .map(|t| t.restated.len())
                    .sum::<usize>()
            };
            if restated(&self.run) > restated(&before) {
                self.count("restated");
            }
            if matches!(
                event,
                Event::Decided {
                    action: Action::Approve,
                    ..
                }
            ) && before
                .requests()
                .iter()
                .any(|r| matches!(r.cause, Cause::Delegated { .. }))
            {
                self.count("approval after a correction");
            }
            self.events.push(event);
        } else {
            assert_eq!(self.run, before, "a refused event changed the run");
        }
        self.world.compare(&self.run);
        result
    }

    /// What a review does with repetitions: with focused rechecks (#53), an independent prediction of the gate.
    fn follow_review(&mut self, before: &Run, event: &Event, counts: bool) {
        let Event::Finished {
            end: End::Completed(StageResult::Review(review)),
            ..
        } = event
        else {
            return;
        };
        if counts && self.world.focused {
            self.shuffled(before, event);
            let blocking = self.world.process.blocking_severity;
            let commit = self.world.commit();
            for (id, old) in before.findings() {
                // Entries that match it by content are judged by the engine alone; this predicts the others.
                let alike = |a: &Finding, b: &Finding| {
                    Finding {
                        severity: b.severity,
                        ..a.clone()
                    } == *b
                };
                let entries: Vec<&Raised> = review
                    .findings
                    .iter()
                    .filter(|r| r.relation == Some(Relation::Continues(*id)))
                    .collect();
                let held_forms = old.held.iter().filter_map(|h| h.raised.as_ref());
                let forms: Vec<_> = [&old.finding]
                    .into_iter()
                    .chain(&old.restated)
                    .chain(held_forms)
                    .collect();
                let ambiguous = review.findings.iter().any(|r| {
                    !matches!(r.relation, Some(Relation::Continues(_)))
                        && (forms.iter().any(|form| alike(&r.finding, form))
                            || entries.iter().any(|e| alike(&r.finding, &e.finding)))
                });
                if ambiguous {
                    continue;
                }
                let escalated = old.disposition == Disposition::Minor
                    && entries.iter().any(|r| r.finding.severity >= blocking);
                let settled = matches!(
                    old.disposition,
                    Disposition::Rejected
                        | Disposition::Allowed
                        | Disposition::Nonblocking
                        | Disposition::PreExisting
                );
                let reopened = match review.rechecks.get(id) {
                    Some(Recheck::Reopened { evidence, value }) if settled || escalated => {
                        Some((evidence, value))
                    }
                    _ => None,
                };
                let repetitions = entries.len() + usize::from(reopened.is_some());
                let now = &self.run.findings()[id];
                if !(settled && repetitions > 0 || escalated) {
                    assert_eq!(now.held.len(), old.held.len(), "{id:?}");
                    continue;
                }
                let validation = old.kind() == FindingKind::Validation
                    || entries
                        .iter()
                        .any(|r| r.finding.kind == FindingKind::Validation);
                let lost = review.assessments.iter().any(|(item, assessment)| {
                    matches!(assessment, Assessment::ValidationLost(_))
                        && old.item.as_ref() == Some(item)
                });
                let cited = self.world.cited.get(id);
                let grounded = |evidence: &[Reference], value: &Option<String>| {
                    value.as_ref().is_some_and(|v| !v.trim().is_empty())
                        && evidence.iter().any(|r| {
                            !matches!(r, Reference::Text(_) | Reference::Unresolved { .. })
                                && !cited.is_some_and(|refs| refs.contains(r))
                        })
                };
                let grounds = reopened.is_some_and(|(e, v)| grounded(e, v))
                    || entries
                        .iter()
                        .any(|r| grounded(&r.finding.evidence, &r.value));
                if validation || lost || self.world.basis_lost(id) {
                    assert_eq!(now.held.len(), old.held.len(), "{id:?}");
                    continue;
                }
                if grounds {
                    assert!(now.held.len() == old.held.len(), "{id:?}");
                    assert_ne!(now.disposition, old.disposition);
                    // One reopening, however many answers gave grounds, seen on this commit.
                    assert_eq!(now.reopened.len(), old.reopened.len() + 1, "{id:?}");
                    assert_eq!(now.reopened.last().unwrap().seen_in, commit);
                    assert_eq!(now.seen_in, commit);
                    self.count("grounded repeat");
                } else {
                    assert_eq!(now.disposition, old.disposition);
                    assert_eq!(now.severity(), old.severity());
                    assert_eq!(now.reopened, old.reopened);
                    assert_eq!(now.held.len(), old.held.len() + repetitions, "{id:?}");
                    assert!(
                        now.held[old.held.len()..]
                            .iter()
                            .all(|h| h.commit == commit)
                    );
                    if let Some((evidence, value)) = reopened {
                        let first = &now.held[old.held.len()];
                        assert!(first.raised.is_none() && first.evidence == *evidence);
                        assert_eq!(first.value, *value);
                    }
                    assert_eq!(now.seen_in, commit);
                    self.count("held repeat");
                }
            }
            for (id, old) in before.findings() {
                let now = &self.run.findings()[id];
                let resolved =
                    |t: &TrackedFinding| t.held.iter().filter(|h| h.resolved_in.is_some()).count();
                // A hold, once resolved, stays so.
                assert!(resolved(now) >= resolved(old));
                for _ in resolved(old)..resolved(now) {
                    self.count("hold resolved");
                }
            }
        }
        for raised in &review.findings {
            let Some(Relation::Continues(id)) = raised.relation else {
                continue;
            };
            let Some(old) = before.findings().get(&id).filter(|old| closed(old)) else {
                continue;
            };
            if counts {
                let tracked = &self.run.findings()[&id];
                assert!(
                    self.world.focused || !closed(tracked),
                    "{id:?} was raised and stays closed"
                );
                if closed(tracked) {
                    assert!(
                        tracked
                            .held
                            .iter()
                            .any(|h| h.raised.as_ref() == Some(&raised.finding)
                                && h.commit == self.world.commit())
                    );
                    continue;
                }
                let reopening = tracked.reopened.last().unwrap();
                assert_eq!(reopening.disposition, old.disposition);
                assert_eq!(reopening.seen_in, self.world.commit());
                self.count("closed finding raised again");
            } else if matches!(review.rechecks.get(&id), Some(Recheck::Holds { .. })) {
                self.count("raised and confirmed as closed");
            }
        }
    }

    /// The same review with its findings in another order leaves the findings in the same state, and asks the same.
    fn shuffled(&mut self, before: &Run, event: &Event) {
        let Event::Finished {
            attempt,
            end: End::Completed(StageResult::Review(review)),
            flags,
        } = event
        else {
            return;
        };
        if review.findings.len() < 2 {
            return;
        }
        let mut other = review.clone();
        other.findings.reverse();
        let mut again = before.clone();
        let shuffled = Event::Finished {
            attempt: *attempt,
            end: End::Completed(StageResult::Review(other)),
            flags: flags.clone(),
        };
        again.apply("run", shuffled).unwrap();
        assert_eq!(again.findings(), self.run.findings());
        // The questions for a challenge are the same. Evidence digests include the review as it was given.
        match (again.next(), self.run.next()) {
            (Next::Run(a), Next::Run(b)) => assert_eq!(a, b),
            (a, b) => assert_eq!(std::mem::discriminant(&a), std::mem::discriminant(&b)),
        }
        self.count("shuffled review");
    }

    fn decide(&mut self, action: Action) -> Result<(), Refused> {
        let at = self.run.decision_point();
        self.apply(Event::Decided { at, action })
    }

    /// Delivers an event that must be refused.
    fn disturb(&mut self) {
        if self.random.one_in(3)
            && let Some(Event::DelegatedFix { at, grant, .. }) = self
                .events
                .iter()
                .rev()
                .find(|e| matches!(e, Event::DelegatedFix { .. }))
        {
            let (at, grant) = (at.clone(), grant.clone());
            let stale = if self.random.one_in(2) {
                Event::Delegated { at, grant }
            } else {
                Event::DelegatedFix {
                    at,
                    grant,
                    message: "again".into(),
                }
            };
            assert!(self.apply(stale).is_err());
            return;
        }
        let merged = || done(StageResult::Merge(MergeResult::Merged("not real".into())));
        let found = || MergeFound::Merged("not real".into());
        let evidence = self.run.evidence_id();
        let next = self.run.next();
        let attempt = self.world.issued;
        let (what, event) = match self.random.below(7) {
            0 => {
                let attempt = self.random.below(attempt as u64 + 2) as u32;
                let end = merged();
                let event = finished(attempt, end);
                let before = self.run.clone();
                assert_eq!(self.run.apply("other", event), Err(Refused::WrongRun));
                assert_eq!(self.run, before);
                return self.count("misrouted");
            }
            1 => {
                let attempt = attempt + 1 + self.random.below(3) as u32;
                let end = merged();
                ("never issued", finished(attempt, end))
            }
            2 => match &self.world.flight {
                Some(flight) if flight.stage != Stage::Merge => {
                    let end = merged();
                    ("wrong stage", finished(attempt, end))
                }
                _ => return,
            },
            3 if !matches!(next, Next::CheckMerge { .. }) => {
                let found = found();
                ("unasked check", Event::MergeChecked { attempt, found })
            }
            4 if !matches!(next, Next::ReadTarget { .. }) => {
                let moved = true;
                ("unasked read", Event::TargetRead { evidence, moved })
            }
            5 => {
                let evidence = Digest::of("earlier evidence");
                // Something else than what the run waits for now, or another run that waits for the same.
                let mut at = self.run.decision_point();
                match self.random.below(4) {
                    0 => at.evidence = evidence,
                    1 => at.revision += 1,
                    2 => at.status = Status::Stopped,
                    _ => at.run = "other".into(),
                }
                let action = self.random.action();
                ("outdated decision", Event::Decided { at, action })
            }
            _ => {
                if self.events.is_empty() {
                    return;
                }
                let event = self.random.pick(&self.events);
                match &event {
                    // The question is asked again after a retry or `resume`, and this is still an answer to it. Nothing
                    // comes of it but the same wait. Only the store knows that it was delivered before.
                    Event::MergeChecked { found, .. } if *found == MergeFound::Unknown => return,
                    Event::NotRefreshed { problem, .. } if problem.is_some() => return,
                    _ => ("delivered twice", event),
                }
            }
        };
        let result = self.apply(event.clone());
        assert!(result.is_err(), "{what} was accepted: {event:?}");
        self.count(what);
    }

    /// A person asks for something, whether or not work is under way.
    fn intervene(&mut self) {
        if self.random.one_in(4) {
            let grant = self.random.pick(&grants());
            let message = self.random.pick(&["fix", " "]).into();
            if self
                .apply(Event::DelegatedFix {
                    at: Box::new(self.run.decision_point()),
                    grant,
                    message,
                })
                .is_ok()
            {
                self.patience -= 1;
            }
            return;
        }
        let action = self.random.action();
        let busy = self.world.flight.is_some();
        if self.decide(action.clone()).is_ok() {
            self.patience -= 1;
            if busy {
                self.count("request during work");
            }
            if action == Action::Cancel && self.run.status() == &Status::Running {
                self.count("cancelled during a merge");
            }
        }
    }

    /// Either the retry gets the run past what it was waiting for, or it is refused.
    fn retry(&mut self) {
        let Status::AwaitingHuman(wait) = self.run.status().clone() else {
            panic!("not waiting");
        };
        let result = self.decide(Action::Retry);
        match wait {
            Wait::Approval(_) | Wait::MissingInformation(_) => {
                assert_eq!(result, Err(Refused::NothingToRetry));
            }
            _ => {
                assert_eq!(result, Ok(()));
                assert_ne!(self.run.status(), &Status::AwaitingHuman(wait));
                self.count("retried");
            }
        }
    }

    fn refreshed_process(&mut self) -> Process {
        let snapshot = self.random.snapshot();
        if let Some(mirror) = &self.mirror {
            mirror.store.save_snapshot(&snapshot).unwrap();
        }
        let process = snapshot.process(&self.world.target, environment());
        process.unwrap()
    }

    fn refresh(&mut self, evidence: Digest, step: u32) -> Event {
        let problem = if self.world.target == self.world.process.base {
            self.count("target at the base again");
            None
        } else if self.random.one_in(8) {
            self.count("unusable target");
            Some("no process".into())
        } else {
            let outcome = if self.random.one_in(3) {
                self.count("conflict");
                Refresh::Conflicts(["file".into()].into())
            } else {
                self.count("refreshed");
                let mut candidate = self.world.candidate.clone().unwrap();
                candidate.commit = format!("refreshed {step}");
                // The target may contain the same change.
                if self.random.one_in(2) {
                    candidate.inventory.clear();
                }
                Refresh::Merged(candidate)
            };
            return Event::Refreshed {
                evidence,
                process: Box::new(self.refreshed_process()),
                outcome,
            };
        };
        Event::NotRefreshed { evidence, problem }
    }

    /// The next regular event, or `None` at the end.
    fn regular(&mut self, step: u32) -> Option<Event> {
        Some(match self.run.next() {
            Next::Run(work) => {
                self.world.may_start(&work);
                if work.stage == Stage::Merge {
                    check_findings(&self.run);
                }
                Event::Started(work)
            }
            Next::Await(work) => {
                let attempt = work.attempt;
                let end = if work.stage == Stage::Merge {
                    self.world.merge(&mut self.random, attempt)
                } else {
                    self.random.end(&self.run, &self.world.process, work.stage)
                };
                Event::Finished {
                    attempt,
                    end,
                    flags: self.random.flags(),
                }
            }
            Next::CheckMerge { attempt } => {
                assert!(self.world.unclear);
                let found = if self.random.one_in(3) {
                    MergeFound::Unknown
                } else {
                    self.count(match self.world.landed {
                        Some(_) => "unclear merge happened",
                        None => "unclear merge did not happen",
                    });
                    self.world.look()
                };
                Event::MergeChecked { attempt, found }
            }
            Next::ReadTarget { evidence } if self.random.one_in(12) => {
                self.count("missing target");
                let problem = Some("it is gone".into());
                Event::NotRefreshed { evidence, problem }
            }
            Next::ReadTarget { evidence } => Event::TargetRead {
                evidence,
                moved: self.world.target != self.world.process.base,
            },
            Next::Refresh { evidence } => self.refresh(evidence, step),
            Next::Wait => match self.run.status().clone() {
                Status::Paused { .. } => {
                    self.count("paused");
                    let at = self.run.decision_point();
                    Event::Resumed { at }
                }
                Status::AwaitingHuman(wait) => {
                    self.count(match wait {
                        Wait::Approval(_) => "approval",
                        Wait::MissingInformation(_) => "missing information",
                        Wait::PlanDeadlock(_) => "plan deadlock",
                        Wait::Limit(_) => "limit",
                        Wait::UnknownMergeOutcome => "unknown outcome",
                    });
                    if self.patience > 0 && !matches!(wait, Wait::MissingInformation(_)) {
                        self.patience -= 1;
                        self.retry();
                    }
                    if self.run.status() != &Status::AwaitingHuman(wait.clone()) {
                        return self.regular(step);
                    }
                    if !matches!(wait, Wait::Approval(_)) {
                        return None;
                    }
                    let [grant, _] = grants();
                    let fix = Event::DelegatedFix {
                        at: Box::new(self.run.decision_point()),
                        grant: grant.clone(),
                        message: "fix".into(),
                    };
                    if self.correction(&grant, "fix") != Correction::Allowed {
                        assert!(self.apply(fix).is_err());
                    } else if !self
                        .run
                        .requests()
                        .iter()
                        .any(|r| matches!(r.cause, Cause::Delegated { .. }))
                        && !self.random.one_in(6)
                    {
                        return Some(fix);
                    }
                    Event::Decided {
                        at: self.run.decision_point(),
                        action: Action::Approve,
                    }
                }
                Status::Completed => {
                    self.count("completed");
                    let merge = self.world.landed.clone().unwrap();
                    let last = &self.run.evidence().last().unwrap().result;
                    assert_eq!(last, &StageResult::Merge(MergeResult::Merged(merge)));
                    return None;
                }
                Status::Stopped => {
                    self.count("stopped");
                    let attempt = self.world.flight.as_ref()?.attempt;
                    let end = End::Interrupted;
                    finished(attempt, end)
                }
                Status::Running => panic!("nothing to do"),
            },
        })
    }

    fn walk(mut self, process: Process) -> Tally {
        for step in 0..3000 {
            if self.random.one_in(4) {
                self.disturb();
            }
            if self.random.one_in(30) {
                self.world.target = format!("base {step}");
            } else if self.world.landed.is_none() && self.random.one_in(60) {
                self.world.target = self.world.process.base.clone();
            }
            let merging = self.world.merging() || self.world.unclear;
            if self.patience > 0 && self.random.one_in(if merging { 3 } else { 12 }) {
                self.intervene();
            }
            let Some(event) = self.regular(step) else {
                for _ in 0..5 {
                    self.disturb();
                }
                check_requests(&self.run);
                let mut requests = self.run.requests().iter();
                if requests.any(|r| r.cause == Cause::Alternative) {
                    self.count("alternative plan");
                }
                if let Some(mirror) = &self.mirror {
                    assert_eq!(mirror.store.replay("run").unwrap(), self.run);
                    let history = mirror.store.history("run").unwrap();
                    assert_eq!(history.len(), self.events.len() + 1);
                    let report = mirror.store.inspect_artifacts().unwrap();
                    assert!(report.flawed.is_empty());
                    self.count("stored");
                }
                // The same recorded events lead to the same decisions.
                let mut replay = Run::created("run", "task", process, self.world.focused);
                for event in self.events {
                    replay.apply("run", event).unwrap();
                }
                assert_eq!(replay, self.run);
                return self.tally;
            };
            self.apply(event).expect("the engine asked for this event");
            // The state survives storage at every step.
            if step % 7 == 0 {
                let stored = serde_json::to_string(&self.run).unwrap();
                assert_eq!(serde_json::from_str::<Run>(&stored).unwrap(), self.run);
            }
        }
        panic!("no end");
    }
}

const THREADS: u64 = 8;

#[test]
fn random_runs_never_break_the_rules() {
    let total = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..THREADS)
            .map(|n| {
                scope.spawn(move || {
                    let mut total = Tally::new();
                    for seed in (n..6000).step_by(THREADS as usize) {
                        let (walk, process) = Walk::new(seed);
                        let walk = std::panic::AssertUnwindSafe(|| walk.walk(process));
                        let tally = std::panic::catch_unwind(walk)
                            .unwrap_or_else(|_| panic!("seed {seed}"));
                        for (what, count) in tally {
                            *total.entry(what).or_default() += count;
                        }
                    }
                    total
                })
            })
            .collect();
        let mut total = Tally::new();
        for worker in workers {
            for (what, count) in worker.join().expect("a walk failed") {
                *total.entry(what).or_default() += count;
            }
        }
        total
    });
    println!("{total:#?}");
    for what in [
        "delegated correction",
        "delegated correction refused",
        "refused only because of a finding",
        "approval after a correction",
        "alternative plan",
        "approval",
        "cancelled during a merge",
        "caused by a fix",
        "closed finding lost its evidence",
        "closed finding raised again",
        "held repeat",
        "grounded repeat",
        "hold resolved",
        "shuffled review",
        "completed",
        "conflict",
        "delivered twice",
        "disappeared change",
        "flag from a failed attempt",
        "limit",
        "misrouted",
        "missing information",
        "missing target",
        "never issued",
        "outdated decision",
        "paused",
        "plan deadlock",
        "raised and confirmed as closed",
        "replacement lost",
        "replacement of what is gone lost",
        "request during work",
        "restated",
        "retried",
        "stopped",
        "refreshed",
        "stored",
        "target at the base again",
        "unasked check",
        "unasked read",
        "unclear merge did not happen",
        "unclear merge happened",
        "unknown outcome",
        "unusable target",
        "weighed again",
        "wrong reference",
        "wrong stage",
    ] {
        let count = total.get(what).copied().unwrap_or(0);
        assert!(count >= 20, "{what}: {count}");
    }
}

fn names_known_findings(run: &Run, event: &Event) -> bool {
    let Event::Finished {
        end: End::Completed(StageResult::Review(review)),
        ..
    } = event
    else {
        return true;
    };
    review.findings.iter().all(|raised| match raised.relation {
        Some(Relation::Continues(id)) => run.findings().contains_key(&id),
        Some(Relation::CausedByFixOf(id)) => {
            let commit = &run.candidate().unwrap().commit;
            let earlier = run.findings().get(&id);
            earlier.is_some_and(|earlier| earlier.raised_in != *commit)
        }
        Some(Relation::New) => true,
        None => run.findings().is_empty(),
    })
}

fn closed(tracked: &TrackedFinding) -> bool {
    tracked.disposition.settled() || tracked.disposition == Disposition::Fixed
}

/// Nothing is ever forgotten about a finding, and what refers to nothing changes none.
fn check_identity(before: &Run, after: &Run, usable: bool) {
    let reviewed = before
        .under_way()
        .is_some_and(|work| work.stage == Stage::Review);
    if !usable {
        assert_eq!(before.findings(), after.findings());
    }
    for (id, old) in before.findings() {
        let new = &after.findings()[id];
        assert_eq!(
            (&new.finding, &new.caused_by, &new.raised_in),
            (&old.finding, &old.caused_by, &old.raised_in)
        );
        assert!(new.restated.starts_with(&old.restated));
        assert!(new.reopened.starts_with(&old.reopened));
        assert!(new.severity() >= old.severity());
        // Only a reason lets a review open a closed finding again. A repeated challenge can end differently.
        let open = |t: &TrackedFinding| !closed(t);
        assert!(!(reviewed && closed(old) && open(new)) || new.reopened.len() > old.reopened.len());
    }
}

/// Before a merge no finding is open, and a person approved what policy never lets pass alone.
fn check_findings(run: &Run) {
    use Disposition::*;
    for (id, tracked) in run.findings() {
        let open = matches!(tracked.disposition, Open | Disputed | Blocking { .. });
        assert!(!open, "{id:?} is open");
        if tracked.disposition == Allowed || tracked.disagrees() {
            let approval = run.evidence().iter().rev().find_map(|e| match &e.result {
                StageResult::Approve(approval) => Some(approval),
                _ => None,
            });
            assert_eq!(approval.unwrap().by, ApprovedBy::ByPerson(true));
        }
    }
}

/// The implementer is only ever asked to fix checks that failed.
fn check_requests(run: &Run) {
    for request in run.requests() {
        if let Cause::ChecksFailed { stage, checks } = &request.cause {
            let source = &run.evidence()[request.evidence.unwrap()];
            assert_eq!(source.stage, *stage);
            let (StageResult::Test(results) | StageResult::PreMerge(results)) = &source.result
            else {
                panic!("not a check result");
            };
            assert!(!checks.is_empty());
            for name in checks {
                assert_eq!(results[name], CheckStatus::Failed);
            }
        }
    }
}
