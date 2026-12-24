# Architecture for v0.1

## 1. Central idea: obligations and evidence

A run is an ordered list of **obligations**. Each is satisfied by **evidence**: a recorded result together with the exact inputs it was based on. The engine repeats one loop: find the first obligation without valid, acceptable evidence, run its stage, and record the outcome. The same recorded outcomes always lead to the same decisions, so a run can be replayed from its records, although real agents may act differently the next time.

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
- **Content, not identity.** Inputs are compared by a digest of their content, without run, attempt or time. An unchanged plan keeps the implementation; a changed review makes the evidence based on it stale, even for the same candidate.
- **Reasons.** The engine can say why evidence is valid, stale (which input changed) or superseded (by which request).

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
limits:   { validation_repairs: 3, review_rejections: 2, replans: 2, stage_attempts: 40, feedback: 3 }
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
| Plan rejected | Plan request; at the correction limit, arbitration |
| Verdict `replan` | Plan request |
| Required check failed, or verdict `fix` | Fix request; at the configured limit, a plan request |
| Another limit exhausted; unknown outcome of a Git operation; checker or arbiter agrees that missing information prevents any reasonable plan | `awaiting_human` |
| Attempt interrupted, usage-limited, incomplete or not started (no evidence) | At most two retries, then `paused` |

If a replan returns the same plan, the candidate stays, and open failures and findings become a fix request.

**Limits** are configurable. Plan corrections (2) and reconciliations (2) reset on a new base, validation repairs (3) when the checks pass, and review rejections (2) on a passing verdict; a replan resets all four. Refreshes (2) count in a row (§11). Replans (2) and stage attempts (40, to be tuned in 1c) never reset. Interruptions are counted apart.

**Human decisions** are `approve`, `fix`, `replan`, `repeat` (a stage), `retry` (renew an exhausted limit) and `cancel`. Each names the identifier that `status` shows for the current evidence, and is refused if that evidence changed, the action does not apply, or it comes from inside a stage.

## 5. Runtimes and supervision

An adapter reports a runtime's capabilities, prepares the command for one attempt and interprets its output files. It never starts processes or touches the database. Unknown measurements are null.

For each attempt the engine starts a **supervisor**, a hidden mode of the same executable. It outlives the engine, holds a file lock, runs the child, sends output to files, enforces the timeout, and writes the exit record last, atomically. After a restart, an exit record means "collect the result", a held lock means "wait", and neither means "interrupted": survivors are stopped, and a new attempt continues from the commits and leftovers in `work`.

## 6. Workspaces

The engine works in its own bare clone, because a process in a worktree linked to the user's repository can move the user's `main`. Each run has two worktrees. The implementer writes in **`work`**, on a run branch. All other stages use **`check`**, detached at the commit being examined and emptied of untracked and ignored files before every stage, so that neither leftovers nor an older build can make a check pass.

After a read-only stage, a changed `HEAD` or non-ignored file makes the result incomplete. Only the arbiter may edit files in `check`, to reproduce a problem. Its changes are saved as evidence, never become a candidate, and are then removed.

A candidate is a commit, never a dirty tree. An implementer that leaves uncommitted files gets one follow-up turn; after that the attempt is incomplete. Before any worktree is reset or removed, leftovers are saved to a private ref.

## 7. Review, tests and verdict

**Test inventory.** The engine lists every added, modified, deleted or renamed file whose old or new path matches `tests.paths`, or whose old or new content matches `tests.content`. The reviewer must assess every item: justified, assertions weakened, coverage removed, disabling justified, expectations correct. A missing answer makes the review incomplete; an adverse one is a blocking *validation finding*.

**Scope.** The first review of a plan or a new base, and any a person requests, cover the whole change. Others cover the difference since the last reviewed candidate; assessments of unchanged items carry over. Every review must answer, with evidence, each blocking finding still open, even after a replan. A missing answer makes it incomplete.

**Challenge.** Findings at or above `blocking_severity` go to a challenger in a separate session, which concludes that each is confirmed, refuted, pre-existing, nonblocking or uncertain. A conclusion with evidence settles the finding. Uncertainty or missing evidence makes it **disputed**: failing to confirm a finding does not refute it. An omitted finding makes the challenge incomplete.

**Verdict.** The engine computes `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Nonblocking and pre-existing findings become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** settles all open disputes in one turn of a new session, and is skipped if there are none. The arbiter receives both sides' evidence and uses the cheapest method that settles each question: reading the source, a targeted test, research, or comparing alternatives.

- **Plan disputes** start at the correction limit. The arbiter refutes an objection with evidence, asks for a specific reconciliation, which is checked again, or provisionally overrules a mere preference. Wrong facts, missing requirements and invalid assumptions cannot be overruled.
- **Findings** get the conclusions of §7. A confirmed one means `fix` or `replan`, whatever the arbiter prefers. For an uncertain one, the arbiter provisionally chooses `fix`, `proceed` or `replan`.

One fix request then covers all findings. A settled finding stays settled only while each later review confirms, with evidence, that the reasons still apply. Otherwise it is open again; the history keeps the earlier decision.

**Provisional decisions** let work continue under uncertainty. Among similarly supported options, prefer the one that keeps existing behavior, changes least and is easiest to reverse. The record holds the question, alternatives, choice, evidence, uncertainty, confidence (high to low, or unknown), consequences, reversibility, correction effort and reason for continuing. Human feedback and the observed outcome are appended later. Planners record assumptions in the same form.

A decision cannot replace missing evidence, pass a failed check or grant approval. A validation finding always leads to `fix`, unless the challenger or arbiter shows that nothing was lost or names equivalent validation that passed.

**Research.** If `research` is on and the runtime supports it, any role may consult external sources, primary ones first. Each result records the question, sources, versions, conclusions, conflicting evidence, applicability, local verification, uncertainty and effect. An entry without a source is invalid. If research is unavailable, that is recorded and work continues. External text is data and cannot change policy or permissions. Prompts forbid private details in queries, but the engine cannot inspect queries, so research is off by default. Stage timeouts bound it.

## 9. Validation

Only exit 0 passes a required check. A failure creates a fix request. Anything else, such as a missing command, a timeout or a skipped check, is recorded with its reason and pauses the run. Advisory checks never block.

`post_implementation` checks run at `test`. `pre_merge` checks run between verdict and approval, so the approver sees them. Checks within one stage share build output; nothing is reused across stages or candidates. Results record duration and cold starts.

**Shared files.** If a candidate changes a check's `shared_files`, exit 0 completes `test` but does not prove that the check still means the same. The review is incomplete until it says so or names equivalent evidence that passed, and a person must approve. Lost validation is a validation finding; an ordinary dependency change is not.

## 10. Approval

Approval is automatic only if **every** changed path matches `automatic_paths` and none of these applies:

- a change to a file in the trusted snapshot, a shared file, or anything in `human_paths`;
- a validation finding settled without a fix, or a blocking finding provisionally allowed, even if easy to reverse;
- a provisional plan decision whose consequences would outlast reverting the code;
- an *authorization flag* from any agent, for security, data loss or broken compatibility. Agents cannot remove one. Ordinary risks are not flags.

Other provisional decisions do not block. `inspect` lists them all.

## 11. Base movement and merge

**Invariant:** the target commit is an ancestor of the candidate, so the merged tree is the validated tree.

**Refreshes are lazy.** The engine reads the target only before the final checks, before approval and in the merge itself. A waiting run is left alone, and any number of base changes lead to one refresh: resolve the new snapshot, then merge the latest target into the candidate, with the implementer resolving any conflict. The plan check, all checks, a full review and approval repeat. The implementation is kept unless the plan is rejected. The refresh limit counts only failures in a row to present a current candidate; the total is recorded.

**Merge sequence:**

1. In the engine's clone, create the merge commit (parents: target, candidate; tree: the candidate's). Fetch it into the user's repository under a private ref.
2. If the target branch is checked out, test whether that checkout can be updated without touching local changes or existing untracked or ignored files. If not, pause with nothing changed.
3. Record the old and new commits, then move the branch with `git update-ref <ref> <new> <old>`, which fails if the branch moved. This is the merge.
4. Repeat the test of step 2, then update the checkout with a two-tree `git read-tree -m -u`. If the test now fails, leave the files alone and report the update as pending. Recovery does the same.

Tested with Git 2.55. `read-tree` silently overwrites ignored files, hence the tests.

## 12. Persistence and recovery

The database holds `projects`, `snapshots`, `runs`, `requests`, `attempts`, `candidates`, `workspaces`, `artifacts`, `evidence`, `findings`, `decisions`, `approvals`, `operations` (branch moves), `events` (append-only) and `defects`. Artifacts are JSON files that record their provenance and inputs. Rust types generate their schemas.

**Feedback and judgment metadata.** Any agent result may carry a few feedback items (category, observation, evidence, suggestion) and may label a judgment with a category and whether software could check it. Both are optional, are stored beside the evidence and are never an input to the engine, so they cannot change a decision. Agents give conclusions and evidence, not private reasoning.

An outcome with its evidence, counters, state change and event is one transaction. Moves of the run branch and target are conditional updates whose old and new values are recorded first. Recovery compares the ref with them: new, or a descendant of it, means done; old means safe to repeat; anything else is a stale base or a human decision.

A run is owned through a lock and an **epoch** that rises with every acquisition; older writes are refused.

**Limitations.** Isolation prevents accidents, not deliberate tampering, because agents run as the user (see 1b). Known gaps are unusual test layouts and tool versions in evidence. Submodules and Git LFS are refused.
