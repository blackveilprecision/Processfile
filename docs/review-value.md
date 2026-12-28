# Focused review and repeated objections

## Enabling and disabling

Everything below applies only to runs created while the machine settings enable it. Set `focused_rechecks: true` in `settings.yaml` in the Processfile home, beside the runs. It is off by default. `Processfile.yaml` cannot set it, no stage can write it, and it grants nothing. `processfile run` reads it once, prints `Focused rechecks: on (recorded for this run)` and records it with the run. `status` and `report` show the recorded value. Replay, refresh and restart never read the setting again.

To disable it, remove the key or set it to `false`. Runs created afterwards follow the earlier rules exactly: the reviewer briefing is unchanged, `follow_up` and `value` are accepted and ignored, a bare repetition reopens a settled finding or raises a minor one as before, and nothing is held. A run created with it on keeps these rules until it ends, and its unresolved holds still need a person.

After a correction, start with the diff from the last reviewed candidate. Follow effects into callers, dependencies and tests, and check open findings. Processfile supplies the range. The reviewer identifies dependencies. A first review, changed plan or base, or a person's request to repeat review requires full review. Lost supporting checks can trigger focused reassessment even without a code change. Required checks and fresh review still apply before merge.

## Reporting findings

Report every problem at its actual severity and kind. Include `follow_up.when` and `follow_up.action` on every raised finding, even if you think it blocks. For example, before the next release, add a test for spaces in names. Omitting either or leaving it blank costs a retry. A minor finding needs no round of its own. If challenge or arbitration makes a finding nonblocking, the reviewer's follow-up remains in the report.

Use `Continues` for the same problem. When continuing or answering `Reopened`, explain in `value` what changed and what acting now would achieve. Cite the new evidence. For example, a dependency now returns empty names in ordinary use. Cite the commit and explain which caller fails and how a correction would prevent it.

For a finding settled without a fix, or a minor one raised to blocking severity, Processfile looks for both a nonblank assessment and a followable reference never previously cited about that finding. If several answers concern one finding, any one answer supplying both suffices for the entire objection. All answers about one finding are judged together, in content order (validation first, then the more severe, then by content), so the order in which they are given changes nothing: a grounded objection reopens the finding once, with one reason that starts with the evidence of a `Reopened` answer and then lists every raised form, and the follow-up comes from the first grounded entry. A `Reopened` answer about a minor finding counts toward its escalation when the same review raises it at blocking severity; alone, it leaves the finding minor. Earlier citations include rechecks, held repetitions, challenges and arbitration. Adding a value later to the same evidence is insufficient. Without both, the engine records the repetition separately and leaves severity and disposition alone.

Report lost or weakened validation even with old evidence. Validation claims, failed or missing checks relied on for closure, reintroduced fixed defects and unresolved blockers keep their usual handling. Unsupported confirmation of a settlement still reopens it. Never both confirm closure and repeat a finding.

## Deciding

Read `processfile report <run>` for follow-ups and held repetitions. Check the evidence with `inspect`. While a hold remains unresolved, only a person may approve or request a correction. A hold is resolved when the finding goes to a challenge again, when a review's `Fixed` is accepted on a later candidate, or when a supported `Holds` confirms a settled finding. An ignored or unsupported answer resolves nothing. The report shows where each hold was resolved. The report retains the history. All other approval reasons and grant limits still apply. Use the identifier from `status` to approve if satisfied, or request a correction, for example:

```sh
processfile decide <run> fix --for <id> --message "Handle empty names in the caller and test that path."
processfile decide <run> approve --for <id>
```

These are alternatives. A fix leads back through checks and review. Material disagreements remain with the owner. Plan objections and corrections by people or delegates have no automatic value test. Before requesting another fix for the same problem, say what is new and why the correction is worth another round.

## Limits

The engine checks presence and reference novelty, not substance. A different line range, commit or attempt can count. It matches explicit continuations, then identical descriptions including evidence, then those differing only in severity, including held descriptions. It cannot compare meanings. A reworded repeat labelled `New` can start another round. Claiming `Validation` bypasses the repeat rule. Runs recorded under rules 11 are inspectable only. Older programs may not read the new approval reason, and they reject a `settings.yaml` that contains `focused_rechecks`. The opt-in is per installation, not per repository.

- A supported `Holds` withdraws a hold without new evidence. A reviewer who still holds the objection has to raise it again with what is new.
- A real defect that a reviewer repeats only without grounds is not corrected automatically. It waits for a person, who sees it held at approval (fixture H below).
- Holds can move cost from agent launches to personal approvals (fixture A below, with the opt-in).

## Measurements

`tests/review_value.rs` drives matched, disposable mock fixtures with the opt-in off and on. No agent, network or real launch is involved. The same responder answers every stage in both configurations. It is a pure function of the run and of which seeded defects each mock commit contains, and it cannot see the opt-in. A challenger upholds a finding that names a seeded defect present in the candidate, and a narrow objection once it is raised to blocking severity. It refutes everything else. Launches count every stage the engine started, including Test, PreMerge and Merge. A round is an `Implement` after the first. "Missed" means a seeded defect still present at the merge. Every count below is pinned in the test, so a change in behavior shows up as a test failure.

| Fixture | Off: launches / challenges / rounds | On: launches / challenges / rounds | On: held, personal approvals | Missed off / on |
|---|---|---|---|---|
| A. #43 replay (S26) | 45 / 7 / 9 | 23 / 3 / 3 | 4 held (2 before the refresh, 2 after), 1 | 0 / 0 |
| B. Bare repeat of a settled finding | 12 / 2 / 1 | 11 / 1 / 1 | 1, 1 | 0 / 0 |
| C. Distinct objection | 17 / 2 / 2 | the same | 0, 0 | 0 / 0 |
| D. Changed dependency, repeated with value and a new reference | 17 / 2 / 2 | the same | 0, 0 | 0 / 0 |
| E. Reintroduced defect | 21 / 3 / 3 | the same | 0, 0 | 0 / 0 |
| F. Missing and failing checks | 12 / 1 / 1 | the same | 0, 0 | 0 / 0 |
| G. Material disagreement (value, no new reference) | 12 / 2 / 1 | 11 / 1 / 1 | 1, 1 | 0 / 0 |
| H. Real defect repeated without grounds | 17 / 2 / 2 | 11 / 1 / 1 | 1, 1 | 0 / 1 |
| I. Nonblocking finding with follow-up | 7 / 0 / 0 | the same | 0, 0 | 0 / 0 |
| J. Lost validation repeated | 17 / 2 / 2 | the same | 0, 0 | 0 / 0 |

**Fixture A** replays the #43 pattern from the milestone brief (S26). D1 is seeded; its fix brings D2; the refresh brings D3. Two narrow objections are repeated bare at High severity, up to three times per base: F2 and F4 before the refresh, N1 and F2 after it. A has `review_rejections: 20` and `stage_attempts: 100`, kept across the refresh by its `Merges` entry, so neither configuration replans or runs out of attempts. No `Plan` is launched after the refresh in either.

- On, 23 launches. Before the refresh: Plan, CheckPlan; c1 Implement, Test, full Review, Challenge (F1 upheld, F4 refuted); round 1, Test, Review (F3, plus a Low F2 repeat that changes nothing), Challenge (F3 upheld); round 2, Test without `unit` (the expected pause, resumed), Test, focused Review. The repeats of F4 and F2 are held there, so there is no challenge and no round. After the refresh, 9: CheckPlan, Test, full Review (F4 continued with a value and the new reference `src/dep.rs:12`, which reopens it and resolves its hold; N1 recorded as minor), Challenge (F4 upheld), round 3, Test, focused Review (N1 and F2 held), PreMerge, Merge. Approval names `ReviewerDisagrees` for F2 and N1. The delegate is refused, and a person approves. It never passes #43's budget of 24 launches.
- Off, 45 launches, 19 of them after the refresh. The same up to the first passing Test on c3. Then three reviews each reopen F4, which a challenge refutes again, and escalate F2, which is upheld once and then stays blocking. Each review ends in a round that fixes nothing seeded (5 challenges before the refresh in all). After the refresh, the full review and the D3 round, then three reviews repeat N1 and F2, one challenge upholds both, and each review starts a round. The 25th launch, a Test, passes #43's budget of 24.
- Both find D1, D2 and D3, and neither misses anything. On saves 22 launches, 4 challenges and 6 rounds, and needs one personal approval that off does not.

**The others** use the default limits, so a second correction is a replan in C, D, E, J and H with the opt-in off (Plan launched twice). In B and G the opt-in saves the challenge of the held repeat, one launch, and costs one personal approval. In H it saves six launches (the challenge, the correction of D4 and the replan that came with it) and also costs one personal approval. H is the limitation: the repeat names a real defect, D4, without new grounds. With the opt-in it is held, shown to the person who approves, and merged unless that person asks for a fix. It is counted as missed, because nothing corrected it automatically. In C, D, E, F, I and J, off and on are identical: distinct objections, repeats with a value and a new reference, reintroduced defects, lost relied-on checks (F) and lost validation (J) keep the earlier handling.

**Baseline.** The off tallies were compared with `a9e8571`, the base of this change, in a temporary worktree outside the repository. It used `tests/review_value.rs` with a small patch that removes `value`, `follow_up` and the configuration with the opt-in, and the base's own `tests/common/mod.rs`. All ten off tallies were identical to the candidate's.

**Unknown.** These are scripted fixtures. Real reviewers may repeat more or less often, give grounds more or less readily, and word their repeats differently. Real usage, time and cost saved, and issues missed in practice are unknown. Activation is pending (milestone brief, Activation).
