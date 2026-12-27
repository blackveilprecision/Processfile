# Review package for #19

Evidence only. **This branch is never merged into `main`**, and has no history in common with it. Everything is made public after removing paths of the machine and identifiers of agents' sessions. [candidate.patch](candidate.patch) is unaltered. The coordinating session, which developed Processfile, put it together.

| | |
|---|---|
| Issue | [#19](https://github.com/blackveilprecision/Processfile/issues/19), the acceptance task of [#25](https://github.com/blackveilprecision/Processfile/issues/25) |
| Run | `e2a4e09d`, waits for the owner's approval. **Nothing is merged** |
| Base | `eac605319538624c0a46b7d6202323c32da752a8` |
| Candidate | `42d5b766390edc0a82b818cbb4ce5cd78e22b108`, tree `48cccde549c43e01f61e6a194285d8029cb1d312` |
| Approval evidence | `4fb530335c97` |
| Package version | 1. [manifest.json](manifest.json), [SHA256SUMS](SHA256SUMS) |

The candidate is only in the engine's repository. To get it: `git checkout eac6053`, then `git apply --index candidate.patch`.

## In short

- `inspect` prints a command that compares a resolved conflict with the merge that Git made. The issue says that nothing keeps that merge. **On the base, this is not true any more**: since ff0129c, a reference keeps the merge that the implementer is given, and in the ordinary path the command survives garbage collection.
- **A narrower failure is real.** Before the review, the engine merges again and records the tree of that second merge. If it differs, `inspect` shows a conflict that the implementer never had, and garbage collection removes the tree.
- **The candidate** takes the tree from the reference: 54 lines added, 1 removed, most of them tests. It retains, and reconstructs nothing.
- **One finding, low:** the new end-to-end test depends on the developer's Git configuration.

## Contents

| | |
|---|---|
| [acceptance-criteria.md](acceptance-criteria.md) | The original task and criteria, and the clarification of criterion 8 |
| [candidate.patch](candidate.patch) | The complete change |
| [plan.md](plan.md), [plan-check.md](plan-check.md) | Plan with its assumptions, and its check |
| [implementation.md](implementation.md), [review.md](review.md) | Summary of the implementer, and the review with its finding |
| [report.txt](report.txt) | Output of `processfile report` |
| [verification.md](verification.md) | Regression on base and candidate, the original tree, garbage collection, recovery, `diff.external` |
| [operator-observations.md](operator-observations.md) | Independence, usage, and the operator's report |
| [proposed-arbitration-scenario.md](proposed-arbitration-scenario.md) | For review before it runs with real agents |

## Criteria before the merge

| Criterion | State | Evidence |
|---|---|---|
| 1. The command works immediately | Shown | Test, live run |
| 2. Also after `git gc --prune=now` | Shown | Tests, live run |
| 3. The original tree and conflict | Shown | Live run, compared with what the implementer had |
| 4. Reconstruction | Not applicable, nothing is reconstructed | Plan |
| 5. Resolution and losses as before | Shown by tests | Existing tests |
| 6. Runs without conflicts | Shown by tests | The changed function is only used after a conflict |
| 7. Recovery | Shown by tests | No real agent was interrupted |
| 8. Regression test fails on the base | Shown for the narrower failure, see the clarification | Unit test |
| 9. No dependency, same ownership | Shown | Patch |
| 10. Suite and documentation | Shown. No documentation was changed | Required check, macOS |

## Limitations and deviations

- The task was proposed without checking whether its failure still existed. The planner found out, and recorded it openly.
- Two versions of Git that merge differently were not observed. The difference is provoked by a setting.
- Comparisons recorded before the change stay as they are. If somebody removes the reference by hand, the review cannot be prepared, and Git's error is shown.
- No challenge, arbitration, correction or interruption occurred. The provisional decisions in the report are assumptions of the planner.

## Questions for the reviewer

1. Is the narrower failure enough for criterion 8, now that the candidate and its tests are here?
2. Is it right to take the tree from the reference, but the list of conflicting paths still from the second merge?
3. Can the finding about the test wait until after the merge?
4. Is the proposed scenario for the arbiter fair? Its document has three questions.
