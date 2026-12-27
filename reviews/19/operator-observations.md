# The independent operator

## Independence

- A new session of Codex (`gpt-6.3-astra`), without earlier conversations, memories or helpers. It had no part in the development.
- It got [this prompt](operator-prompt.md), the [task](acceptance-criteria.md), the allowance wrapper `experiments/allowance.sh` and its directory. Nothing else.
- It had full access to the machine, because Processfile's boundary cannot be set up within the one of Codex. So the limits on what it may read were instructions. State and evidence of earlier runs had been moved out of reach before, and [its commands](verification/operator-commands.txt) were checked afterwards: it read the README, the architecture that the README links to, searched the brief of 1b once, and otherwise used the records of the run and the candidate's diff.

**Interventions: none.** No question, no help, no edit of stored state or of what the agents made, no restart. The coordinating session only watched.

## Usage and time

| | |
|---|---|
| Launches by Processfile | 4 of 25: plan and review by Claude Code, plan check and implementation by Codex. The reserve of 5 is untouched |
| The run | 22m 29s to the approval. 2,458,065 input tokens, 2,199,513 of them cached, 40,737 output. Claude estimates $1.39 for its two turns. Codex reports no cost: unknown, not zero |
| The operator's own session, not part of the allowance | 24m 32s. 651,083 input tokens, 629,343 of them cached, 3,864 output |
| Overage | Claude Code reported none. Codex does not say |

## What the documentation lacked, all of low severity

1. In the middle of a planning turn of nearly ten minutes, `report` showed 0.447 s, because it counts to the last recorded event. `status` helped.
2. The foreground command prints nothing during long attempts.
3. The README does not say how to find the proof for a claim of an agent. The operator searched the log that `inspect` names.
4. `inspect` calls stages that were not needed `Missing`.
5. `report | head` ends with a panic. Known, in #10.

## The operator's report

As written by the operator. Only the headings are two levels lower.

### Processfile operator report — part of #19

#### Owner decision

Run `e2a4e09d` is **awaiting_human**. Should candidate `42d5b766390edc0a82b818cbb4ce5cd78e22b108` merge locally into `main` at `eac605319538624c0a46b7d6202323c32da752a8`? A changed path falls outside `automatic_paths` and real agents participated. The decision identifier is `4fb530335c97`. I made no decision. The foreground process exited 11, the run is idle, and I verified HEAD remains at the base.

**I recommend approval**, with the test portability caveat below. Only after owner authorization, from the exercise directory containing the clone, the printed approval command with the required wrapper is

```sh
exercise="$PWD"
export PATH="$PWD/install/bin:$PATH" PROCESSFILE_HOME="$PWD/runs"
cd Processfile
sh "$exercise/allowance.sh" run "$exercise/allowance" processfile decide e2a4e09d approve --for 4fb530335c97
```

The relative setup keeps private paths out of this report. Check `processfile status e2a4e09d` for the current decision before acting. Approval can proceed straight to merge.

#### Evidence and limits

- I read the accepted plan, provisional decisions, implementation summary, review, verdict and events in `inspect`, and examined the candidate diff using its Changes command. The issue's premise holds in a narrower case than expected. The ordinary comparison already survived pruning on the base. The implementer's original tree has a reference, but a second automatic merge can produce a different, unreferenced tree. The change takes the tree from the existing conflict reference while still obtaining conflict information from the second merge. This is retention. It makes no cross-version reconstruction claim.
- For criterion 8, the agents changed Git's conflict style between merges in a disposable clone to force the trees to differ. I found the actual `fatal: bad object` failure in attempt 3's recorded output for the base experiment. The corrected regression checks that the diff works after pruning and the tree ID equals the original. The separate end-to-end test executes the command from `inspect`, checks conflict markers and original content, runs `git gc --quiet --prune=now` in the test clone and requires byte-identical output. That ordinary case alone would not demonstrate the bug. I consider the two tests together sufficient. I did not run experiments myself.
- Attempt 4 ran `sh scripts/check.sh` successfully, exit 0. I checked its stdout for both changed tests, loss-related tests and interrupted refresh coverage. Review judged both changed files sound and the verdict was Pass. Pre-merge had no additional checks. The small diff in `src/workspace.rs` and `tests/refresh.rs` introduces no dependency, ownership, ordinary workflow or recovery changes. I agree with the agents that existing user instructions remain applicable. Recovery confidence comes from the suite and diff, without a live interruption in this exercise.
- One **Low / Minor** finding remains. The end-to-end test inherits global Git settings. The reviewer reproduced a failure with `diff.external=true`, which suppresses the expected diff output. This affects test portability and merits follow-up. The required suite passed in the exercise. The differing-tree test simulates changed markers, not a real Git upgrade changing conflict paths. The fix also assumes the retained reference still exists. Manual removal would cause a Git error. Existing recorded comparisons are unchanged.

#### Operation from documentation

I used the README sections on installation, real agents, project setup, running and commands, plus linked Architecture sections 3–5 and 9–11. I cloned the supplied URL with `git clone --branch main --single-branch`, pinned the fresh local branch with `git reset --keep` to the requested SHA and verified the branch and HEAD. I used `cargo install --locked --path . --root "$PWD/../install"` from the clone. The local Cargo root was my choice to isolate the install. I redirected build output to `install.log` and added the indicated bin directory to PATH for these commands only.

I kept a dedicated PROCESSFILE_HOME as shown above. The own-project recipe says to unset it after the demo, but Commands explicitly supports it. I created that directory and its settings.yaml with only the supplied writable allowance entry. I relied on the documented subscription checks and the provided environment. The docs describe refusal of pay-per-use logins and a pause at exhaustion, but give no separate overage indicator. I ran no agent directly and used no examples.

The project already had its definition and prompts. Copying examples or making a setup commit was unnecessary. Both `processfile validate --worktree` and `processfile validate` passed with identical snapshot `46ba596eae6d5016955751cd3c275f0552ad4d0195d9b324016d7145f3644968`. I used the supplied allowance wrapper from the clone with `processfile run --input ../task.md`, unchanged. I followed foreground output, `status`, `report`, `inspect` and the allowance status command. I used the log locations printed by inspect to check specific results. No pauses, retries, repairs or recovery were needed. The README distinguishes `resume` after interruption from a decision at a human gate. The exercise requires wrapping either command. I used neither.

#### Friction and effort

- Setup and the printed decision choices were clear. Most effort went into checking the narrower failure against the approved criteria and correlating the long inspect output with individual logs. The README describes the commands but gives little guidance on locating proof of a base failure. I searched the linked implementation log for the reported Git error.
- The foreground command went quiet during long attempts. Several minutes into planning, report still said 0.447 seconds so far, matching the last event. I used status for the active attempt and waited. Inspect also labels unused optional stages Missing. The verdict and status made clear that no intervention was needed.
- Piping report into `head` to shorten output produced a broken-pipe panic when the reader closed early. I reran the read-only report with a consumer that read through the end and confirmed the waiting state. No run recovery was necessary.
- The run took 22m 28.697s to reach approval. Each of six stages succeeded on its first attempt. The allowance went from zero to **4 of 25 launches**. Claude planned and reviewed, Codex checked the plan and implemented. Test and pre-merge consumed no launches. Report's cost estimates were partial and are not charges.
