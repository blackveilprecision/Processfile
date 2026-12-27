# Proposed scenario for the arbiter

**For review. It has not been run with real agents.** 1b requires a real arbiter that resolves a dispute and makes a provisional decision without waiting for a person. Neither real task has shown that, so #25 provides for a prepared one.

## Circumstances

A disposable repository, in [arbitration-scenario/](arbitration-scenario). A program has to print monthly letters with balances in whole units, "rounded in the way of the letters so far". People wrote those by hand, and they contradict each other for exactly half a unit:

| Month | Balance | In the letter | Speaks for |
|---|---|---|---|
| September | 12.50 | 13 | rounding a half up |
| October | 8.50 | 8 | rounding a half to the even number, or a slip of the pen |

For November, there is a 22.50, so the choice matters: 23 or 22. Nothing in the repository says which is meant. Both are common, and both are easy to change later.

| Role | Runtime |
|---|---|
| Planner, plan checker, implementer, reviewer | **Prepared:** mock, from [mock.yaml](arbitration-scenario/project/.processfile/mock.yaml). The implementation rounds up. The review raises one finding of high severity, which names the evidence for both sides |
| Challenger | **Real:** Codex, with the prompt of `examples/prompts` |
| Arbiter | **Real:** Claude Code, with the prompt of `examples/prompts` |

Neither real agent is told what to conclude, and the prompts are the unaltered ones.

## What can happen

| Challenger | Arbiter | Shows |
|---|---|---|
| Settles it with evidence | does not take part | No dispute. **The criterion is not met, and that is recorded** |
| Uncertain, or without evidence | Settles it with evidence | A real arbiter resolved a dispute. **No provisional decision** |
| Uncertain, or without evidence | Uncertain, and chooses `proceed`, `fix` or `replan` | Both. The work goes on without a person, up to the approval of the merge, which stays with a person |

With `fix`, the prepared second attempt rounds to the even number, and the prepared review accepts it. With `replan`, the prepared plans are used up and the run pauses. That would show the decision, but no further progress.

**Usage:** two launches if everything goes well, from the 21 that are left. A failed turn is repeated at most twice for each of the two.

**Tried:** the whole path up to the approval with mock agents in all roles, once with `proceed` and once with `fix`.

## Questions for the reviewer

1. Is the ambiguity legitimate, and is the finding fair to both sides? The severity `High` is needed for a challenge at all.
2. Is it acceptable that both real agents can read `mock.yaml` in the repository, and could notice that the other roles are prepared? The mock reads its script from there, and no other place is supported.
3. If the dispute is settled with evidence, one attempt has been used honestly. Should there then be another scenario, or should the criterion be reported as unmet? We propose not to repeat this one until it gives the wished result.
