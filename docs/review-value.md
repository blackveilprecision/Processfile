# Focused review and repeated objections

## Enabling and disabling

Everything below applies only to runs created while the machine settings enable it. Set `focused_rechecks: true` in `settings.yaml` in the Processfile home, beside the runs. It is off by default. `Processfile.yaml` cannot set it, no stage can write it, and it grants nothing. `processfile run` reads it once, prints `Focused rechecks: on (recorded for this run)` and records it with the run. `status` and `report` show the recorded value. Replay, refresh and restart never read the setting again.

To disable it, remove the key or set it to `false`. Runs created afterwards follow the earlier rules exactly: the reviewer briefing is unchanged, `follow_up` and `value` are accepted and ignored, a bare repetition reopens a settled finding or raises a minor one as before, and nothing is held. A run created with it on keeps these rules until it ends, and its unresolved holds still need a person.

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

The engine checks presence and reference novelty, not substance. A different line range, commit or attempt can count. It matches explicit continuations, then identical descriptions including evidence, then those differing only in severity, including held descriptions. It cannot compare meanings. A reworded repeat labelled `New` can start another round. Claiming `Validation` bypasses the repeat rule. Runs recorded under rules 11 are inspectable only. Older programs may not read the new approval reason, and they reject a `settings.yaml` that contains `focused_rechecks`. The opt-in is per installation, not per repository.

## Disposable comparison

A temporary harness, not committed, drove the in-memory test simulator with the same scripted reviews, challenges and rulings three times: on base `9f500d0`, and on this change with the opt-in off and on. Reviews were written as JSON, so the base read them without `follow_up` and `value`. Attempts count every agent stage attempt including retries, excluding checks and merge. Waits count approval decisions by a simulated person. A miss means a seeded issue reaching the simulated merge without a recorded fix. No real agents ran.

| Situation | 9f500d0 | Off | On | Waits 9f500d0 / off / on |
|---|---:|---:|---:|---|
| A. Refuted objection repeated with only old evidence | 8 | 8 | 7 | 0 / 0 / 1 |
| B. Minor finding continued as blocking with only old evidence | 8 | 8 | 7 | 0 / 0 / 1 |
| C. Distinct defect beside a settled one | 12 | 12 | 12 | 0 / 0 / 0 |
| D. Changed dependency with new commit evidence and a value | 12 | 12 | 12 | 0 / 0 / 0 |
| E. Fixed defect reintroduced | 15 | 15 | 15 | 0 / 0 / 0 |
| G. Material disagreement provisionally allowed | 6 | 6 | 6 | 1 / 1 / 1 |
| H. Real defect repeated with only old evidence | 12 | 12 | 9 | 0 / 0 / 1 |
| I. A review without follow-up once | 5 | 5 | 6 | 0 / 0 / 0 |
| Total | 78 | 78 | 74 | 1 / 1 / 4 |

Off equals `9f500d0` in every fixture. On saved four attempts and cost three personal decisions; I cost one retry. B models the pattern in #43, which consumed 23 of 24 launches; here it saved one challenge. No version missed any of the four seeded issues (C, D, E, H). With the opt-in, H was caught only because the simulated owner requested a fix for the held repetition; approving at once would have missed it. The scripted owner's choices and outcomes cannot measure actual reviewer behavior, CLI schema acceptance, usage, time saved or real missed issues, which remain unknown. A missing check relied on for closure was not scripted again; its handling does not depend on the opt-in.
