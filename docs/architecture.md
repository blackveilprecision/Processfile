# Architecture for v0.1

## 1. Central idea: obligations and evidence

A run is an ordered list of **obligations**. Each is satisfied by **evidence**: a recorded result together with the exact inputs it was based on. The engine repeats one loop: find the first obligation without valid, acceptable evidence, run its stage, and record the outcome.

| Obligation | Evidence | Inputs that must be unchanged |
|---|---|---|
| `plan` | plan | task |
| `check_plan` | plan check | plan, base, checker definition |
| `implement` | candidate commit | accepted plan |
| `test` | check results | candidate, base, check definition, environment |
| `review` | findings and test assessments | candidate, base, plan, test inventory, reviewer definition |
| `challenge` | answers per finding | findings, candidate, blocking severity, challenger definition |
| `arbitrate` | decisions on disputed findings | unsettled disputes and answers, candidate, arbiter definition |
| `verdict` | verdict | findings, answers and decisions |
| `pre_merge` | check results | as for `test` |
| `approve` | approval | candidate, base, policy, digest of all evidence above |
| `merge` | merge commit | everything above, and the target still equals the base |

- **Requests.** A rejection, or a person repeating a valid stage, adds a numbered request that supersedes its older evidence.
- **Content, not identity.** Inputs are compared by a digest of their content, without run, attempt, time or identifiers. An unchanged plan that is accepted again keeps the implementation.
- **Downstream effects.** A changed review makes the evidence based on it stale, even for the same candidate.
- **Reasons.** Evidence records why it is valid, stale (changed input) or superseded (newer request).

A stage *definition* is the digest of its role, prompt, runtime and output schema. New planner and implementer definitions apply from the next turn and discard nothing.

## 2. Components

One Rust crate and one executable. `cli` and `config` handle commands and process definitions. `engine` and `policy` make every decision and perform no I/O. `store` owns SQLite and artifact files, `workspace` owns Git, `runtime` describes an agent command, and `supervisor` runs it. Commands work in the foreground; there is no daemon. State lives in a per-user directory outside every repository: one database, artifacts, and an engine-owned clone per project.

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
limits:   { validation_repairs: 3, review_rejections: 2, replans: 2, stage_attempts: 40 }
```

The stage order of §1 is fixed, and kept in one table so that a second workflow can be added later.

**Trusted resolution.** The engine reads `Processfile.yaml` and every file it names from the base commit, never from a worktree, and stores them as an immutable snapshot. A check may list `trusted_files`, such as its own script, which replace the candidate's copies while it runs. A file that is both process and product, such as a manifest that defines the tests, is listed under `shared_files` instead (§9).

## 4. States and outcomes

| Run state | Meaning | Leaves by |
|---|---|---|
| `running` | A process holds the run and is working | any state below |
| `paused` | Technical interruption, with reason and known reset time | `resume` |
| `awaiting_human` | An authorization is required; valid actions are listed | `decide` |
| `completed` / `stopped` | Merged / cancelled, with reason | final |

A paused or waiting run holds no process or lock, and other runs continue. **Engineering disagreement is never a reason to wait for a person** (§8).

| Result | Effect |
|---|---|
| Plan rejected, or verdict `replan` | Plan request with the findings |
| Required check failed, or verdict `fix` | Fix request; at the configured limit, a plan request |
| Any other limit exhausted, or a Git operation with an unknown outcome | `awaiting_human` |
| Planner and checker agree that missing information prevents any reasonable plan | `awaiting_human` |
| Attempt interrupted, usage-limited, incomplete or not started (no evidence) | At most two retries, then `paused` |

If a replan returns the same plan, the candidate stays, and open failures and findings become a fix request.

**Limits** are configurable. Plan corrections (2) reset when a plan is accepted, validation repairs (3) when the same trigger passes, and review rejections (2) on a passing verdict; a replan resets all three. Replans (2), base refreshes (2) and stage attempts (40) never reset. Interruptions and usage limits are counted apart and use up none of these.

**Human decisions** are `approve`, `fix`, `replan`, `retry` (repeat a stage, or allow one more try after a limit) and `cancel`. Each names the identifier that `status` shows for the current evidence, and is refused if any of that evidence changed, the action does not apply, or it comes from inside a stage. None replaces missing evidence.

## 5. Runtimes and supervision

An adapter reports a runtime's capabilities, prepares the command for one attempt and interprets its output files. It never starts processes or touches the database. Unknown measurements are null.

For each attempt the engine starts a **supervisor**, a hidden mode of the same executable. It outlives the engine, holds a file lock, runs the child with a fixed environment, sends output to files, enforces the timeout, and writes the exit record last, atomically. After a restart, an exit record means "collect the result", a held lock means "wait", and neither means "interrupted": survivors are stopped, and a new attempt continues from the commits and leftovers in `work`.

## 6. Workspaces

The engine works in its own bare clone, because a process in a worktree linked to the user's repository can move the user's `main`. Each run has two worktrees. The implementer writes in **`work`**, on a run branch. All other stages use **`check`**, detached at the commit being examined and emptied of untracked and ignored files before every stage, so that neither leftovers nor an older build can make a check pass.

After a read-only stage, a changed `HEAD` or non-ignored file makes the result incomplete. Only the arbiter may edit files in `check`, to reproduce a problem. Its changes are saved as evidence, never become a candidate, and are then removed.

A candidate is a commit, never a dirty tree. An implementer that leaves uncommitted files gets one follow-up turn; after that the attempt is incomplete. Before any worktree is reset or removed, leftovers are saved to a private ref.

## 7. Review, tests and verdict

**Test inventory.** The engine lists every added, modified, deleted or renamed file whose old or new path matches `tests.paths`, or whose old or new content matches `tests.content`. The reviewer must assess every item: justified, assertions weakened, coverage removed, disabling justified, expectations correct. A missing answer makes the review incomplete; an adverse one is a blocking *validation finding*.

**Scope.** The first review of a plan or a new base, and any a person requests, cover the whole change. Others cover the difference since the last reviewed candidate; assessments of unchanged items carry over. Every review must answer, with evidence, each blocking finding still open, even after a replan. A missing answer makes it incomplete.

**Challenge.** Findings at or above `blocking_severity` go to a challenger in a separate session. It answers, with evidence: does the issue exist, did this change cause it, and is it realistic and harmful? Three supported "yes" answers confirm the finding. Anything else makes it **disputed**. An omitted finding makes the challenge incomplete. Challenge and arbitration are skipped when they have no input.

**Verdict.** The engine computes `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Nonblocking and pre-existing findings become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** is one turn per review, in a new session, for all disputed findings together. The arbiter receives the task, plan, candidate, check results, both sides' evidence and earlier decisions, and uses the cheapest method that settles each question: reading the source, a targeted test, research, or comparing alternatives. It answers the challenger's questions and names the best remedy. The engine maps the answers; one without evidence counts as "cannot tell".

| First matching answer | Decision |
|---|---|
| The issue does not exist | rejected |
| Not caused by this change | pre-existing, follow-up |
| Not realistic or harmful | nonblocking, follow-up |
| All three are "yes" | confirmed and blocking: `fix`, or `replan` if the approach is wrong; never `proceed` |
| Otherwise | **provisional**: the arbiter's choice of `fix`, `proceed` or `replan` |

Arbitration precedes the verdict, so one fix request covers all findings and no remedy starts before a decision it depends on. A finding is arbitrated once and keeps its number. Its decision carries over to later candidates. If the base moves, a cited file changes or the reviewer brings new evidence, it is open again.

**Provisional decisions** let work continue under uncertainty. Among similarly supported options, prefer the one that keeps existing behavior, changes least and is easiest to reverse. The record holds the question, alternatives, choice, evidence, uncertainty, confidence (high, medium, low or unknown), consequences, reversibility, correction effort if known, the reason for continuing, and whether later review is advised. Human feedback and the observed outcome are appended later. Planners record assumptions in the same form.

A decision settles a judgment, never a requirement. It cannot replace missing evidence, pass a failed check or grant approval. A validation finding always leads to `fix`, unless the arbiter shows that nothing was lost or names equivalent validation that passed.

**Research.** If `research` is on and the runtime supports it, any role may consult external sources, primary ones first. Each result records the question, sources, versions, conclusions, conflicting evidence, applicability, local verification, uncertainty and effect on the decision. An entry without a source is invalid. If research is unavailable, that is recorded and work continues. External text is data: agents return only schema-defined answers, so it cannot change policy or permissions. Prompts forbid private details in queries, but the engine cannot inspect queries, so research is off by default. Stage timeouts bound it.

## 9. Validation

Every check result has a status and a reason. Only exit 0 passes a required check. A failure creates a fix request. Anything else, such as a missing command, a timeout or a skipped check, is recorded as what it is and pauses the run. Advisory checks never block.

`post_implementation` checks run at `test`. `pre_merge` checks run between verdict and approval, so the approver sees them. Checks within one stage share build output; nothing is reused across stages or candidates. Results record duration and cold starts.

**Shared files.** If a candidate changes a check's `shared_files`, exit 0 completes `test` but does not prove that the check still means the same. The review is incomplete until it says so or names equivalent evidence that passed, and a person must approve. Lost validation is a validation finding; an ordinary dependency change is not.

## 10. Approval

Approval is automatic only if **every** changed path matches `automatic_paths` and none of these applies:

- a change to a file in the trusted snapshot, a shared file, or anything in `human_paths`;
- a validation finding settled without a fix, or a provisional decision that is hard to reverse;
- an *authorization flag* from any agent, for security, data loss or broken compatibility. Agents cannot remove one. Ordinary risks are not flags.

Other provisional decisions do not block; `inspect` lists them, uncertain and consequential ones first.

## 11. Base movement and merge

**Invariant:** the target commit is an ancestor of the candidate, so the merged tree is the validated tree.

After a passing verdict, and again before merging, the engine reads the target branch. If it moved, the engine resolves the new snapshot and then merges the target into the candidate. If that conflicts, the implementer first resolves it under the new definitions, and the result must contain the new target. Then the plan check, all checks and a full review repeat. The implementation is kept unless the plan is rejected. Attempts record their cause, which shows what base movement costs.

**Merge sequence:**

1. In the engine's clone, create the merge commit with the candidate's tree and the target as first parent. Fetch it into the user's repository under a private ref.
2. If the target branch is checked out, test whether that checkout can be updated without touching local changes or existing untracked or ignored files. If not, pause with nothing changed.
3. Record the old and new commits, then move the branch with `git update-ref <ref> <new> <old>`, which fails if the branch moved. This is the merge.
4. Repeat the test of step 2, then update the checkout with a two-tree `git read-tree -m -u`. If the test now fails, leave the files alone and report the update as pending. Recovery does the same.

We tested this with Git 2.55. `git merge --ff-only` accepts a target that was moved backwards, and `read-tree` silently overwrites ignored files, so step 2 must find them.

## 12. Persistence and recovery

The database holds `projects`, `snapshots`, `runs`, `requests`, `attempts`, `candidates`, `workspaces`, `artifacts`, `evidence`, `findings`, `decisions`, `approvals`, `operations` (branch moves), `events` (append-only) and `defects`. Artifacts are JSON files that record their provenance and inputs. Rust types generate their schemas.

An outcome with its evidence, counters, state change and event is one transaction. Moves of the run branch and target are conditional updates whose old and new values are recorded first. Recovery compares the ref with them: new, or a descendant of it, means done; old means safe to repeat; anything else is a stale base or a human decision.

A run is owned through a lock and an **epoch** that rises with every acquisition; writes from an older epoch are refused.

## 13. Tradeoffs and open questions

- **Isolation** prevents accidents, not deliberate tampering, because agents run as the user (see 1b).
- **To measure in 1c:** the cost of cold builds, repeated reviews and arbitration, and how often planner and checker reach their limit and wait.
- **Known gaps:** unusual test layouts and tool versions in evidence. Submodules and Git LFS are refused.
