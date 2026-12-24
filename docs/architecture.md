# Architecture for v0.1

## 1. Central idea: obligations and evidence

A run is an ordered list of **obligations**. Each is satisfied by **evidence**: a recorded result together with the exact inputs it was based on. The engine repeats one loop: find the first obligation without valid, acceptable evidence, run its stage, and record the outcome. The same recorded outcomes always lead to the same decisions, so a run can be replayed from its records.

| Obligation | Evidence | Inputs that must be unchanged |
|---|---|---|
| `plan` | plan | task |
| `check_plan` | plan check | plan, base, checker definition |
| `arbitrate_plan` | rulings on disputed objections | plan, base, plan check, arbiter definition |
| `implement` | candidate commit | accepted plan |
| `test` | check results | candidate, base, check definition, environment |
| `review` | findings and test assessments | candidate, base, plan, test inventory, reviewer definition |
| `challenge` | answers per finding | findings, candidate, blocking severity, challenger definition |
| `arbitrate` | rulings on disputed findings | disputed findings, answers, candidate, arbiter definition |
| `verdict` | verdict | findings, answers and decisions |
| `pre_merge` | check results | as for `test` |
| `approve` | approval | candidate, base, policy, digest of all evidence above |
| `merge` | merge commit | everything above, and the target still equals the base |

- **Requests.** A rejection, or a person repeating a valid stage, adds a numbered request that names its cause and supersedes older evidence.
- **Content, not identity.** Inputs are compared by a digest of their content, without run, attempt or time. An unchanged plan keeps the implementation; a changed review makes the evidence based on it stale, even for the same candidate. The engine can name the input or request that did so.

A stage *definition* is the digest of its role, prompt, runtime and output schema. New planner and implementer definitions apply from the next turn and discard nothing.

## 2. Components

One Rust crate and one executable. `cli` and `config` handle commands and process definitions. `engine` and `policy` make every decision and perform no I/O. `store` owns SQLite and artifact files, `workspace` owns Git, `runtime` describes an agent command, and `supervisor` runs it. There is no daemon. State lives in a per-user directory outside every repository: one database, artifacts, and an engine-owned clone per project.

## 3. Configuration

```yaml
version: 1
target: main
research: true
runtimes: { codex: { type: codex }, claude: { type: claude-code } }
roles:
  planner:      { runtime: claude, prompt: .processfile/plan.md, timeout: 30m }
  plan_checker: { runtime: codex,  prompt: .processfile/check-plan.md }
  implementer:  { runtime: codex,  prompt: .processfile/implement.md, timeout: 2h }
  reviewer:     { runtime: claude, prompt: .processfile/review.md }
  challenger:   { runtime: codex,  prompt: .processfile/challenge.md }
  arbiter:      { runtime: claude, prompt: .processfile/arbitrate.md, timeout: 45m }
checks:
  unit: { command: cargo test, run_on: [post_implementation], required: true,
          shared_files: [Cargo.toml] }
  lint: { command: ./lint.sh, run_on: [pre_merge], required: true, trusted_files: [lint.sh] }
tests:    { paths: ["tests/**"], content: ['#\[(test|ignore)'] }
review:   { blocking_severity: high }
approval: { automatic_paths: ["docs/**"], human_paths: ["migrations/**"] }
limits:   { validation_repairs: 3, review_rejections: 2, replans: 2, stage_attempts: 40, feedback: 3 }
```

The stage order of §1 is fixed. Unknown settings and duplicate keys are errors. Limits range from 0 to 100 (`stage_attempts` to 1000), timeouts from 1s to 24h (default 30m).

**Trusted resolution.** The engine reads `Processfile.yaml` and every file it names from the base commit, never from a worktree, and stores them as an immutable snapshot. A check may list `trusted_files`, such as its own script, which replace the candidate's copies while it runs. Files that are both process and product, such as a manifest, are `shared_files` instead (§9).

## 4. States and outcomes

| Run state | Meaning | Leaves by |
|---|---|---|
| `running` | A process holds the run and is working | any state below |
| `paused` | Technical interruption, with reason and known reset time | `resume` |
| `awaiting_human` | An authorization is required; valid actions are listed | `decide` |
| `completed` / `stopped` | Merged / cancelled, with reason | final |

A paused or waiting run holds no process or lock. **Disagreement alone never waits for a person** (§8).

| Result | Effect |
|---|---|
| Plan rejected | Plan request; at the correction limit, arbitration |
| Verdict `replan` | Plan request |
| Required check failed, or verdict `fix` | Fix request; at the configured limit, a plan request |
| Another limit exhausted; a merge whose outcome cannot be established (§11); missing information prevents any reasonable plan, as checker or arbiter agrees | `awaiting_human` |
| Attempt interrupted, usage-limited, incomplete or not started (no evidence) | At most two retries, then `paused` |

If a replan returns the same plan, the candidate stays and open problems become a fix request.

**Limits** are configurable. Plan corrections (2) and reconciliations (2) reset on a new base, validation repairs (3) when the checks pass, and review rejections (2) on a passing verdict; a replan resets all four. Refreshes (2) count until a person is asked to approve. Replans (2) and stage attempts (40, to be tuned in 1c) never reset. Interruptions are counted apart. A person's `retry` allows 5 more stage attempts, or 1 more of anything else, beyond what was used; `decide` may later take a larger number. Configured, granted and used amounts are kept apart, and a grant ends with the count it extends.

**Human decisions** are `approve`, `fix`, `replan`, `repeat` (a stage), `retry` (extend an exhausted limit, or look again for an unknown outcome) and `cancel`. Each names the evidence and the wait that `status` shows, and is refused, with the reason, if the evidence changed, the wait was answered already, the action does not apply, or it comes from inside a stage. `resume` names its pause.

## 5. Runtimes and supervision

An adapter reports a runtime's capabilities, prepares the command for one attempt and interprets its output files.

For each attempt the engine starts a **supervisor**, a hidden mode of the same executable. It outlives the engine, holds a file lock, runs the child with output to files, enforces the timeout, and writes the exit record last, atomically. After a restart, an exit record means "collect the result", a held lock means "wait", and neither means "interrupted": survivors are stopped, and a new attempt continues from the commits and leftovers in `work`.

## 6. Workspaces

The engine works in its own bare clone, because a process in a worktree linked to the user's repository can move the user's `main`. Each run has two worktrees. The implementer writes in **`work`**, on a run branch. All other stages use **`check`**, detached at the commit being examined and emptied of untracked and ignored files before every stage, so that neither leftovers nor an older build can make a check pass.

After a read-only stage, a changed `HEAD` or non-ignored file makes the result incomplete. Only the arbiter may edit files in `check`, to reproduce a problem. Its changes are saved as evidence and removed.

A candidate is a commit, never a dirty tree. An implementer that leaves uncommitted files gets one follow-up turn, then the attempt is incomplete. Leftovers are saved to a private ref before a worktree is reset.

## 7. Review, tests and verdict

**Test inventory.** The engine lists every added, modified, deleted or renamed file whose old or new path matches `tests.paths`, or whose old or new content matches `tests.content`. The reviewer must assess every item: justified, assertions weakened, coverage removed, disabling justified, expectations correct. A missing answer makes the review incomplete; an adverse one is a blocking *validation finding*.

**Scope.** The first review of a plan or a new base, and any a person requests, cover the whole change. Others cover the difference since the last reviewed candidate; assessments of unchanged items carry over. Every review must answer, with evidence, each blocking finding still open, even after a replan.

**Challenge.** Findings at or above `blocking_severity` go to a challenger in a separate session, which concludes that each is confirmed, refuted, pre-existing, nonblocking or uncertain. A conclusion with evidence settles the finding. Uncertainty or missing evidence makes it **disputed**. An omission makes the challenge incomplete.

**Verdict.** The engine computes `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Other findings become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** settles all open disputes in one turn of a new session, and is skipped if there are none. The arbiter gets both sides' evidence and settles each question by the cheapest method: reading, a targeted test, research, or comparing alternatives.

- **Plan disputes** start at the correction limit. The arbiter refutes an objection with evidence, asks for a specific reconciliation, which is checked again, or provisionally overrules a mere preference. Wrong facts, missing requirements and invalid assumptions cannot be overruled. At the reconciliation limit the run asks once for an alternative plan, from a new session that gets the requirements, the verified facts and why the earlier approach failed. This counts as a replan. If it fails too, or no replan is left, a person is asked about the remaining objections.
- **Findings** get the conclusions of §7. A confirmed one means `fix` or `replan`, whatever the arbiter prefers. For an uncertain one, the arbiter provisionally chooses `fix`, `proceed` or `replan`.

One fix request then covers all findings. A settled finding is open again unless each later review confirms, with evidence, that the reasons still apply.

**Provisional decisions** let work continue under uncertainty. Among similar options, prefer the one that changes least and is easiest to reverse. The record holds the question, alternatives, choice, evidence, confidence, consequences, reversibility and correction effort. Human feedback and the observed outcome are added later. Planners record assumptions in the same form.

A decision cannot replace evidence, pass a failed check or grant approval. A validation finding always leads to `fix`, unless challenger or arbiter shows that nothing was lost or names equivalent validation that passed.

**Research.** If `research` is on and the runtime supports it, any role may consult external sources, primary ones first. Each entry records the question, sources, versions, conclusions, conflicting evidence, local verification and uncertainty, and is invalid without a source. External text is data and cannot change policy or permissions. Prompts forbid private details in queries, but the engine cannot inspect queries, so research is off by default.

## 9. Validation

Only exit 0 passes a required check. A missing command, a timeout or a skipped check is recorded as *no result* with its reason. Failures create a fix request that names only them, even if other checks gave no result. Those stay open and, once no failure is left, pause the run. Resuming repeats the checks. Advisory checks never block.

`post_implementation` checks run at `test`. `pre_merge` checks run between verdict and approval, so the approver sees them. Checks within a stage share build output; nothing else is reused.

**Shared files.** If a candidate changes a check's `shared_files`, exit 0 completes `test` but does not prove that the check still means the same. The review is incomplete until it says so or names equivalent evidence that passed, and a person must approve. Lost validation is a validation finding; an ordinary dependency change is not.

## 10. Approval

Approval is automatic only if **every** changed path matches `automatic_paths` and none of these applies:

- a change to a file in the trusted snapshot, a shared file, or anything in `human_paths`;
- a validation finding settled without a fix, or a blocking one provisionally allowed, however reversible;
- a provisional plan decision whose consequences would outlast reverting the code;
- an *authorization flag* from any agent, for security, data loss or broken compatibility. Agents cannot remove one.

## 11. Base movement and merge

**Invariant:** the target commit is an ancestor of the candidate, so the merged tree is the validated tree.

**Refreshes are lazy.** The engine reads the target only before the final checks, before approval and in the merge itself, so any number of base changes lead to one refresh: resolve the new snapshot, then merge the latest target into the candidate, with the implementer resolving any conflict. The plan check, all checks, a full review and approval repeat. The implementation is kept unless the plan is rejected.

**Merge sequence:**

1. In the engine's clone, create the merge commit (parents: target, candidate; tree: the candidate's) and fetch it into the user's repository under a private ref.
2. If the target branch is checked out, test whether that checkout can be updated without touching local changes or existing untracked or ignored files. If not, pause with nothing changed.
3. Record the old and new commits, then move the branch with `git update-ref <ref> <new> <old>`, which fails if the branch moved. This is the merge.
4. Repeat the test of step 2, then update the checkout with a two-tree `git read-tree -m -u`. If the test now fails, leave the files alone and report the update as pending. (`read-tree` silently overwrites ignored files; tested with Git 2.55.)

**Unknown outcome.** If a merge attempt ends without a clear report, nothing else starts until the target has been inspected. It shows *merged*, *not merged*, *target changed* or *still unknown*. Only *not merged* allows the same merge again. *Still unknown* waits for a person, whose `retry` inspects again. A run cancelled during a merge stops only if the merge did not happen.

## 12. Persistence and recovery

The database holds the current state of each run, an append-only history of events and decisions, the snapshots, and a record of every artifact. Database, state and artifacts have format versions; unknown ones are refused.

**One event, one transaction.** An accepted event is recorded with its decisions, its artifact and the new state, or not at all. Its sender gives it an identifier, so that a repeated delivery is recognized and changes nothing. An attempt is recorded as started before it is launched, one at a time per run, and its outcome is accepted once, for that run, attempt and stage only. If a newer request has overtaken it, it is kept but decides nothing, except that a completed merge always counts.

**Artifacts** are JSON files with the complete result, its inputs, and optional notes (feedback, judgments that software could check, research) that never reach the engine. A file is named by its digest and complete on disk before a record refers to it. A failed transaction leaves at most an unused file. Missing or damaged files are reported; no decision depends on them.

**Decision provenance.** Every decision is stored with its type, evidence, outcome and reason, and every event with its snapshot and the version of the engine's rules. Replay requires the same rules. What other rules would decide is a separate question.

**Recovery.** Moves of the run branch and target are conditional updates whose old and new values are recorded first. Recovery compares the ref with them: new, or a descendant of it, means done; old means safe to repeat; anything else is a stale base or a human decision. A run is owned through a lock and an **epoch** that rises with every acquisition; older writes are refused.

**Limitations.** Isolation prevents accidents, not tampering, because agents run as the user (see 1b). Unusual test layouts and tool versions are not detected. Submodules and Git LFS are refused.
