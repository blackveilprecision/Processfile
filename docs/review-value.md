# Focused review and repeated objections

After a correction, start with the diff from the last reviewed candidate. Follow effects into callers, dependencies and tests, and check open findings. Processfile supplies the range. The reviewer identifies dependencies. A first review, changed plan or base, or a person's request to repeat review requires full review. Lost supporting checks can trigger focused reassessment even without a code change. Required checks and fresh review still apply before merge.

## Reporting findings

Report every problem at its actual severity and kind. Include `follow_up.when` and `follow_up.action` on every raised finding, even if you think it blocks. For example, before the next release, add a test for spaces in names. Omitting either or leaving it blank costs a retry. A minor finding needs no round of its own. If challenge or arbitration makes a finding nonblocking, the reviewer's follow-up remains in the report.

Use `Continues` for the same problem. When continuing or answering `Reopened`, explain in `value` what changed and what acting now would achieve. Cite the new evidence. For example, a dependency now returns empty names in ordinary use. Cite the commit and explain which caller fails and how a correction would prevent it.

For a finding settled without a fix, or a minor one raised to blocking severity, Processfile looks for both a nonblank assessment and a followable reference never previously cited about that finding. If several answers concern one finding, any one answer supplying both suffices for the entire objection, regardless of order. Earlier citations include rechecks, held repetitions, challenges and arbitration. Adding a value later to the same evidence is insufficient. Without both, the engine records the repetition separately and leaves severity and disposition alone.

Report lost or weakened validation even with old evidence. Validation claims, failed or missing checks relied on for closure, reintroduced fixed defects and unresolved blockers keep their usual handling. Unsupported confirmation of a settlement still reopens it. Never both confirm closure and repeat a finding.

## Deciding

Read `processfile report <run>` for follow-ups and held repetitions. Check the evidence with `inspect`. While a hold remains unresolved, only a person may approve or request a correction. A supported confirmation of the settlement, a verified fix or a definitive settlement after renewed challenge resolves the hold. The report retains the history. All other approval reasons and grant limits still apply. Use the identifier from `status` to approve if satisfied, or request a correction, for example:

```sh
processfile decide <run> fix --for <id> --message "Handle empty names in the caller and test that path."
processfile decide <run> approve --for <id>
```

These are alternatives. A fix leads back through checks and review. Material disagreements remain with the owner. Plan objections and corrections by people or delegates have no automatic value test. Before requesting another fix for the same problem, say what is new and why the correction is worth another round.

## Limits

The engine checks presence and reference novelty, not substance. A different line range, commit or attempt can count. It matches explicit continuations, then identical descriptions including evidence, then those differing only in severity, including held descriptions. It cannot compare meanings. A reworded repeat labelled `New` can start another round. Claiming `Validation` bypasses the repeat rule. Runs recorded under rules 11 are inspectable only. Older programs may not read the new approval reason.

## Disposable comparison

A temporary harness used the in-memory test simulator on base `86d0286` and rules 12. It scripted matching reviews and outcomes, supplying new fields where applicable. Counts include every agent stage attempt including retries, excluding checks and merge. Waits count approval decisions by a simulated person, including requests to fix. No real agents ran.

| Situation | Base attempts | New attempts | Base waits | New waits |
|---|---:|---:|---:|---:|
| A. Refuted objection repeated after refresh | 8 | 7 | 0 | 1 |
| B. Minor repeat after refresh, two narrow check repairs each followed by escalation | 12 | 10 | 0 | 1 |
| C. Distinct defect beside a settled one | 10 | 10 | 0 | 0 |
| D. Changed dependency with new commit evidence | 10 | 10 | 0 | 0 |
| E. Fixed defect reintroduced on refresh | 12 | 12 | 0 | 0 |
| F. Missing advisory check used for closure | 10 | 10 | 0 | 0 |
| G. Material disagreement provisionally allowed | 6 | 6 | 1 | 1 |
| H. Real defect repeated with only old evidence | 10 | 9 | 0 | 1 |
| I. Missing follow-up once | 4 | 5 | 0 | 0 |
| Total | 82 | 79 | 1 | 4 |

B models the pattern in #43, which consumed 23 of 24 launches. The fixture saved two challenges. Across all fixtures three attempts were saved. In C–F and H, a miss meant a seeded issue reaching simulated merge without a recorded fix. Both versions missed zero of five. Automated handling alone missed H under rules 12. The simulated owner noticed the held defect, requested a fix and the reviewer verified it. The resolved hold required no second personal decision. Approving immediately would have missed it. Scripted outcomes cannot measure actual reviewer behavior, CLI schema acceptance, usage, time saved or real missed issues.
