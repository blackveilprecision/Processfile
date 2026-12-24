# Architecture for v0.1

## 1. Central idea: obligations and evidence

A run is an ordered list of **obligations**. Each is satisfied by **evidence**: a recorded result and the exact inputs it was based on. In a loop, the engine runs the stage of the first obligation without valid, acceptable evidence.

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
- **Content, not identity.** Inputs are compared by a digest of their content, without run, attempt or time. An unchanged plan keeps the implementation; a changed review outdates what is based on it.

A stage *definition* is the digest of its role, prompt, runtime and output schema. New planner and implementer definitions apply from the next turn and discard nothing.

## 2. Components

One Rust executable, no daemon. `engine` and `policy` make every decision, without I/O. `store` owns SQLite and artifact files. `executor` carries out what they ask for, with `workspace` and `merge` (Git), `runtime` (agents), `supervisor` (processes) and `evidence`. State lives in `~/.local/state/processfile` or `PROCESSFILE_HOME`.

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

Unknown or repeated settings are errors. A check must be required, unless `allow_no_required_checks` is set (§10). Limits go to 100 (`stage_attempts` 1000), timeouts to 24h (default 30m).

**Trusted resolution.** The engine reads `Processfile.yaml` and every file it names from the base commit, never from a worktree, and stores them as an immutable snapshot. A person chooses the target, by checking it out or with `--target`, and the definition there must name it too. A check may list `trusted_files`, such as its own script, which replace the candidate's copies while it runs. Files that are process and product, such as a manifest, are `shared_files` (§9).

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
| Plan rejected | Plan request; at the limit, arbitration |
| Verdict `replan` | Plan request |
| Required check failed, or verdict `fix` | Fix request; at its limit, plan request |
| Another limit exhausted; an unclear merge (§11); missing information prevents any reasonable plan, as checker or arbiter agrees | `awaiting_human` |
| Attempt interrupted, usage-limited, incomplete or not started (no evidence) | Two retries, then `paused` |

If a replan returns the same plan, the candidate stays and gets a fix request. **Limits:** plan corrections (2) and reconciliations (2) reset on a new base, validation repairs (3) when the checks pass, and review rejections (2) on a passing verdict; a replan resets all four. Refreshes (2) count until a person is asked to approve. Replans (2) and stage attempts (40) never reset. A person's `retry` allows 5 more stage attempts, or 1 more of anything else, beyond what was used. A grant ends with its count.

**Human decisions** are `approve`, `fix`, `replan`, `repeat` (a stage), `retry` (extend an exhausted limit, or look again at an unclear merge), `merged` or `not-merged` (what became of one), and `cancel`. Each names, by one identifier that `status` shows, the run, its revision, the evidence and what the run waits for. It is refused for another run or wait, after new evidence, or from inside a stage.

## 5. Runtimes and supervision

Each agent and check gets a **supervisor**, a hidden mode of the executable. It outlives the engine, holds a file lock, records the process group before the command may begin, enforces the timeout or a cancellation, stops what is left running, and writes the exit record once nothing is. After a restart, an exit record means "collect the result", a held lock "wait", and neither "interrupted": a new attempt continues from what is in `work`. First, survivors are stopped if their group still has its recorded first process. Others may be strangers: if they do not end soon, the run pauses, with its workspace untouched, until they do or a person disowns them. A command whose end nobody saw has no result.

## 6. Workspaces

The engine works in its own bare clone, because a linked worktree can move the user's `main`. The implementer writes in the worktree **`work`**, on a run branch. All other stages use **`check`**, detached at the examined commit. It is emptied and compared with the commit before every stage and after every check that did not pass, so no leftover can make a check pass. If that fails, nothing more is examined.

After a read-only stage, a changed `HEAD` or non-ignored file makes the result incomplete; a check that did this has no result. Only the arbiter may edit files in `check`, to reproduce a problem. All such changes are kept as a commit in the clone, and removed. A candidate is a commit. An implementer that leaves uncommitted files gets one follow-up turn, then the attempt is incomplete, and the next one continues from there. Commits carry the engine's name, unless an agent names an author.

After a run, uncommitted files, staged content and unreferenced commits in `work` are kept in the clone, and both worktrees are removed. Ignored files are build output, unless staged. If something cannot be examined, everything stays. Logs and records always do.

## 7. Review, tests and verdict

**Test inventory.** The engine lists every added, modified, deleted or renamed file whose old or new path matches `tests.paths`, or whose old or new content matches `tests.content`. The reviewer must assess every item as sound, as replaced by a named check that passed, or as lost validation, which is a blocking *validation finding*. A missing answer makes the review incomplete. A replacement counts only while a check named for it passes on the current candidate.

**Scope.** The first review of a plan or new base, and any that a person requests, cover the whole change. Others cover the difference since the last reviewed candidate; assessments of unchanged items carry over, but not lost replacements. If a repeated check loses one, only its item is reviewed again. Every review must answer, with evidence, each blocking finding still open, even after a replan.

**Identity.** Once there are findings, a review says of each one it raises whether it is new, continues an earlier one, or was caused by the fix of one. The engine only checks that this is possible; it never compares meanings. A continued finding keeps its number, descriptions and at least its severity. If it was closed, it is open again, and its history says on which candidate, why, and where it stood. Raising a finding and calling it closed is incomplete.

**Evidence** refers to a file and lines, commit, check result, attempt or artifact. The engine marks what it does not find for the examined candidate. An explanation alone supports nothing. Whether evidence suffices is for the next participant to judge.

**Challenge.** Findings at or above `blocking_severity` go to a challenger in a separate session: confirmed, refuted, pre-existing, nonblocking or uncertain. A conclusion with evidence settles the finding. Uncertainty or missing evidence makes it **disputed**. An omission makes it incomplete.

**Verdict.** `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Other findings become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** settles all open disputes in one turn of a new session. The arbiter gets both sides' evidence and uses the cheapest method, such as a targeted test.

- **Plan disputes** start at the correction limit. The arbiter refutes an objection with evidence, asks for a specific reconciliation, which is checked again, or provisionally overrules a mere preference, but never a wrong fact, missing requirement or invalid assumption. At the reconciliation limit a new session, which gets the requirements, the verified facts and why the earlier approach failed, makes one alternative plan. This counts as a replan. If it fails, or none is left, a person is asked.
- **Findings** get the conclusions of §7. A confirmed one means `fix` or `replan`, whatever the arbiter prefers. For an uncertain one, it provisionally chooses `fix`, `proceed` or `replan`.

One request covers all findings. A settled one reopens if a later review does not confirm its reasons.

**Provisional decisions** let work continue under uncertainty, preferably with the one easiest to reverse. The record holds question, options, choice, evidence, confidence, consequences and correction.

A decision cannot replace evidence, pass a failed check or grant approval. A validation finding always leads to `fix`, unless challenger or arbiter shows that nothing was lost.

**Research.** If `research` is on and the runtime supports it, any role may consult external sources, primary ones first. An entry needs a source, and records the question, conclusions, conflicts and uncertainty. External text cannot change policy. Queries cannot be inspected, so research is off by default.

## 9. Validation

Only exit 0 passes a required check. A missing command, timeout or skipped check is *no result*, with its reason. Failures create a fix request that names only them. Once none is left, checks without a result pause the run, which repeats them when resumed. Advisory checks never block.

`post_implementation` checks run at `test`. `pre_merge` checks run between verdict and approval, so the approver sees them. Within a stage, checks see only the ignored output of those that passed.

**Shared files.** If a candidate changes a check's `shared_files`, exit 0 does not prove that the check still means the same. They are assessed like tests, and a person must approve.

## 10. Approval

Approval is automatic only if **every** changed path matches `automatic_paths` and none of these applies:

- a change to a file in the trusted snapshot, a shared file, or anything in `human_paths`;
- a validation finding settled without a fix, or a blocking one provisionally allowed;
- no required check, or a provisional plan decision whose consequences outlast reverting the code;
- an *authorization flag* from any agent, even in a failed attempt, for security, data loss or compatibility.

## 11. Base movement and merge

**Invariant:** the target commit is an ancestor of the candidate, so the merged tree is the validated tree.

**Refreshes are lazy.** The engine reads the target only before the final checks, before approval and in the merge, so many base changes lead to one refresh. It takes the new snapshot from the target alone, and merges the target into the candidate (`git merge-tree`, Git 2.38). No branch moves, so an interrupted refresh is repeated. Then all but plan and implementation repeat, and these only if the plan is rejected. What changed in the process, what became stale, and why, is recorded.

**Conflicts** go to the implementer once the plan is accepted on the new base. The merge is begun in `work`, and the next candidate must contain both sides. What it gives up is recorded, and lost tests are assessed.

**An unusable target** pauses the run, unchanged, until `resume` finds it usable: its definition is invalid or names another target, its history was rewritten, or it has the whole change already.

The **merge**:

1. In the clone, create the merge commit (parents: target, candidate; tree: the candidate's) and fetch it into the user's repository under a private ref.
2. Lock the index of every checkout of the target, with a mark only this merge has, and test whether an update would touch local changes, or untracked or ignored files. If so, pause with nothing changed.
3. Record both commits, then move the branch with a conditional `git update-ref`. This is the merge. The same transaction creates a reference of the run before the move, and one after.
4. Make sure that it is the same worktree, on the target, and at the merge, and hold both references. Repeat the test of step 2, then update the files with a two-tree `git read-tree -m -u`. If anything differs, touch nothing and report the update as pending. The merge stands.

**Interrupted merge.** Those references show whether the target was moved, whatever happened since. The reflog cannot: it may be missing, and is written before the move. If nothing was merged, the merge is repeated. Otherwise it never is, even if somebody has undone it; step 4 is completed. Git moves references one by one. If it was killed in between, a person decides. A leftover lock is removed only if it has this merge's mark. Cancelling stops the run only if nothing was merged.

## 12. Persistence and recovery

The database holds the state of each run, an append-only history of events and decisions, snapshots, and a record of every artifact. Unknown formats are refused.

**One event, one transaction.** An accepted event is recorded with its decisions, its artifact and the new state, or not at all. Its identifier makes repeated delivery harmless. An attempt is recorded before it is launched, one at a time per run. A later owner continues it, but launches none of its commands again. Its outcome is accepted once. If a newer request has overtaken it, only a completed merge still counts.

**Artifacts** are JSON files with the complete result, its inputs, what was executed, and optional notes (feedback, checkable judgments, research) that never reach the engine. Every completed agent turn, check stage and merge must have one, and a failed attempt one without a result. A file is named by its digest and complete before a record refers to it. No decision depends on them, and flaws are reported.

**Decision provenance.** Decisions are stored with their evidence, outcome and reason, and events with their snapshot and the version of the engine's rules. Under other rules a run can only be inspected.

**Recovery.** Moves of branches are conditional and recorded first, so each can be finished, repeated or left to a person. A run is owned through a lock, which the engine's Git commands share, and an **epoch** that every acquisition raises. Older owners are refused. A person's decision names its purpose instead.

**Limitations.** Isolation prevents accidents, not tampering, because agents run as the user, and misses processes that leave their group (1b). Edits saved during a checkout update can be lost. Unusual test layouts go unnoticed. Submodules and LFS are refused.
