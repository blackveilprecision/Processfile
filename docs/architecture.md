# Architecture for v0.1

## 1. Central idea: obligations and evidence

A run is an ordered list of **obligations**. Each is satisfied by **evidence**: a recorded result together with the exact inputs it was based on. Evidence is valid only while those inputs are unchanged.

The engine repeats one loop: find the first obligation without valid, acceptable evidence, run its stage, and record the outcome in one transaction. A rejection adds a numbered *plan request* or *fix request*, which makes an earlier obligation unmet until new evidence answers that number. Remediation, base movement, process changes and recovery share this rule, and every stale obligation is satisfied before a merge.

| Obligation | Evidence | Inputs that must be unchanged |
|---|---|---|
| `plan` | plan | task, latest plan request, planner definition |
| `check_plan` | plan check | plan, base, checker definition |
| `implement` | candidate commit | accepted plan, latest fix request |
| `test` | check results | candidate, base, check definition, environment |
| `review` | findings and test assessments | candidate, plan, test inventory, reviewer definition |
| `challenge` | dispositions | findings, candidate, blocking severity, challenger definition |
| `verdict` | verdict | recomputed; replaced only if its result or inputs differ |
| `pre_merge` | check results | as for `test` |
| `approve` | approval | candidate, base, policy, digest of all evidence above |
| `merge` | merge commit | everything above, and the target still equals the base |

§10 says when evidence may be carried over to a new base. A stage *definition* is the digest of its role, prompt, runtime and output schema. A new implementer prompt applies from the next turn; it does not discard a candidate.

## 2. Components

One Rust crate and one executable. `cli` and `config` handle commands, human decisions and process definitions. `engine` and `policy` decide the next obligation, limits, verdict, review scope, risk and invalidation, and perform no I/O. `store` owns SQLite and artifact files, and `workspace` owns Git, through the `git` command. `runtime` describes an agent command; `supervisor` runs it and records its end.

`processfile run` works in the foreground; there is no daemon. State lives in a per-user directory outside every repository: one database, artifacts, and an engine-owned clone per project.

## 3. Configuration

```yaml
version: 1
target: main
runtimes: { codex: { type: codex }, claude: { type: claude-code } }
roles:
  planner:      { runtime: claude, prompt: .processfile/plan.md, timeout: 30m }
  plan_checker: { runtime: codex,  prompt: .processfile/check-plan.md }
  implementer:  { runtime: codex,  prompt: .processfile/implement.md, timeout: 2h }
  reviewer:     { runtime: claude, prompt: .processfile/review.md }
  challenger:   { runtime: codex,  prompt: .processfile/challenge.md }
checks:
  unit:   { command: cargo test, run_on: [post_implementation], required: true, timeout: 40m }
  format: { command: cargo fmt --check, run_on: [pre_merge], required: true }
tests: { paths: ["tests/**"], content: ['#\[(test|ignore)'] }
components:
  core: { paths: ["src/core/**"] }
  cli:  { paths: ["src/cli/**"], depends_on: [core] }
review:   { blocking_severity: high }
approval: { automatic_paths: ["docs/**"], human_paths: ["migrations/**"] }
limits:   { validation_repairs: 3, review_rejections: 2, replans: 2 }
```

The stage order of §1 is fixed in the engine until a second workflow is needed. Projects configure participants, checks, limits and policy.

**Trusted resolution.** The engine reads `Processfile.yaml` and every file it names from the base commit, never from a worktree. It stores them as an immutable snapshot. A missing file or unknown key is an error. A check may list `trusted_files`, such as its own script, which replace the candidate's copies while it runs. A file that is both process and product, such as a manifest that defines the test command, cannot be replaced and is listed as a `shared_file`. A candidate that changes one needs a reviewer's assessment that the check still tests what it did, and human approval. `processfile validate` warns about files a command names but the check does not list.

## 4. States and outcomes

| Run state | Meaning | Leaves by |
|---|---|---|
| `running` | A process holds the run and is working | any state below |
| `paused` | Temporary interruption, with reason, stage and any known reset time | `resume` |
| `awaiting_human` | A decision is required; valid actions are listed | `decide` |
| `completed`, `stopped` | Merged; or cancelled or rejected, with reason | final; a new run may reference it |

A stage attempt ends as `completed`, `incomplete`, `usage_limited`, `interrupted` or `failed_to_start`. Only `completed` yields evidence, which may still be negative:

| Result | Effect |
|---|---|
| Plan rejected | Plan request with the findings |
| Required check failed | Fix request |
| Verdict `fix` | Fix request; at the second consecutive rejection, a plan request |
| Verdict `unresolved`, or a limit exhausted | `awaiting_human` |
| Attempt not `completed` | Up to two retries for a transient failure, then `paused` |

**Counters** are stored per run. Plan corrections (2 by default) reset when a plan is accepted, validation repairs (3) when the same trigger passes, and review rejections (2) on a passing verdict; a replan resets all three. Replans (2) and base refreshes (2) never reset, and a lifetime cap of 40 stage attempts guarantees termination. A human may grant one more bounded allowance. Usage limits do not consume retries.

**Human decisions** are `approve`, `fix`, `replan`, `retry`, `refresh`, `resolved` (a conflict), `rule` (on a finding that needs judgment) and `cancel`. Each names the candidate it was made for (before one exists, the plan) and is refused if that is not current, the action does not apply, or it comes from inside a stage. None can stand in for missing evidence.

## 5. Runtimes and supervision

An adapter never starts processes or touches the database. It has three functions: `capabilities()` (resume, structured output, usage, cost, read-only mode, limit reset time), `prepare(request)` (command, input files and environment for one attempt) and `interpret(files)` (outcome, session, output, usage, cost, limit). Measurements carry their source (`reported`, `estimated` or `unknown`), and unknown is null.

For each attempt the engine starts a **supervisor**, a hidden mode of the same executable. It outlives the engine, holds a file lock while it lives, runs the child with a fixed environment, sends output to files, enforces the timeout, and writes the exit record last by atomic rename. After a restart, an exit record means "collect the result", a held lock means "wait", and neither means "interrupted": surviving processes are stopped, commits and leftovers in `work` are recorded, and a new attempt is told to continue from them. Interrupted work is neither discarded nor taken for a candidate.

## 6. Workspaces

The engine works in its own bare clone, because a process in a worktree linked to the user's repository can move the user's `main` (we confirmed this). Each run has two worktrees:

- **`work`**: writable by the implementer, on a run branch.
- **`check`**: detached at the commit being examined. Planning, checks, review and challenge run here.

After a read-only stage the engine verifies that `HEAD` and all non-ignored files are unchanged; otherwise the result is discarded as incomplete. `check` is emptied of untracked and ignored files before every stage, so neither leftovers nor an older candidate's build output can make a check pass. Only checks within one stage share build output.

A candidate is a commit, never a dirty tree. If the implementer leaves uncommitted files, it gets one follow-up turn to commit or remove them; after that the attempt is incomplete. Before any worktree is reset or removed, leftovers are saved to a private ref. Replanning keeps the worktree and candidate; starting fresh records the predecessor and the reason. The database's commit identifiers are authoritative; refs are compared with them before use.

## 7. Review, tests and verdict

**Test inventory.** The engine compares the candidate with its base and lists every added, modified, deleted or renamed file whose old or new path matches `tests.paths`, or whose old or new content matches `tests.content`. Defaults cover common test, fixture and snapshot locations. Every item needs an answer: justified, assertions weakened, coverage removed, disabling justified, expectations correct. A missing one makes the review incomplete. An adverse answer becomes a finding at blocking severity.

**Scope.** The first review of each plan covers the whole change. Later reviews receive the difference since the last reviewed candidate, and must answer every open blocking finding and changed inventory item. Answers for unchanged items are carried forward with their origin. The reviewer may widen the scope and must say why.

**Challenge.** Findings at or above `blocking_severity` go to a challenger in a separate session. With none, the stage is inapplicable. The challenger answers fixed questions with evidence, once per finding; a missing or unknown finding makes the challenge incomplete. `policy` maps the answers:

| First matching answer | Disposition |
|---|---|
| Any answer is "cannot tell" | requires human judgment |
| Evidence is not sufficient; the issue does not exist | insufficient evidence; rejected |
| Unrelated to this change; not harmful or realistic | pre-existing; accepted, nonblocking |
| Otherwise | accepted, blocking |

The challenger's view of the proposed fix is recorded separately for the implementer. The verdict is `fix` if any finding is accepted and blocking, `unresolved` if any requires human judgment, otherwise `pass`. Nonblocking and pre-existing findings become follow-ups.

## 8. Validation

A check is passed, failed, infrastructure error, timed out, cancelled, disabled, skipped, inapplicable or incomplete, always with a reason. Exit 0 passes. A missing command (exit 126 or 127) or a death by signal is an infrastructure error. Only `passed` satisfies a required check. `failed` creates a fix request, and anything else pauses the run. Advisory checks never block.

`post_implementation` checks run at `test`. `pre_merge` checks run between verdict and approval, so the approver sees them. A check listed under both runs once while its inputs are unchanged. `manual` checks run on request and cannot be required. Results are never reused across runs.

## 9. Approval

Approval is automatic only if **every** changed path matches `automatic_paths`, so unknown risk always needs a human. These need one whatever the configuration says:

- a change to `Processfile.yaml`, a file in the trusted snapshot, or a `shared_file`;
- a file added, changed, renamed or deleted in `human_paths`;
- an unresolved finding at blocking severity, including insufficient evidence.

Agents may add risk reasons but cannot remove any. The record holds the inputs of §1, the reasons, the approver and the time.

## 10. Base movement and merge

**Invariant:** the target commit is an ancestor of the candidate, so the merged tree is exactly the tree that was validated and reviewed.

After a passing verdict, and again before merging, the engine reads the target branch. If it moved, the engine merges it into the candidate, resolves a new snapshot and lets §1 decide what is stale:

- All required checks run again, because base and candidate changed.
- The plan check, review and challenge are **carried over**, with the reason, only if the movement is *unrelated*: every changed file is in a component the plan and candidate do not touch, neither side depends on the other, and the plan cites none of them. Otherwise, or if a file is in no component, they repeat in full. Only a rejected plan check leads to replanning.
- Process files are left out of that comparison: a changed stage definition or policy makes only its own evidence stale.
- Approval is always evaluated again. A conflict or an exhausted refresh limit asks a human.

**Merge sequence:**

1. Create the merge commit in the engine's clone, with the candidate's tree and the target as first parent, and fetch it into the user's repository under a private ref.
2. If the target branch is checked out, test whether that checkout can be updated without touching local changes or existing untracked or ignored files. If not, pause with nothing changed.
3. Record the intended old and new commits.
4. Move the branch with `git update-ref <ref> <new> <old>`, which fails if the branch moved. This is the merge.
5. Repeat the test of step 2, then update the checkout with a two-tree `git read-tree -m -u`. If the test now fails, leave the files alone and report the run as merged with the checkout update pending. Recovery does the same.

We tested this with Git 2.55. `git merge --ff-only` is no substitute: it accepts a target that was moved backwards. `read-tree` silently overwrites ignored files, so the test must look for those itself.

## 11. Persistence and recovery

The database holds `projects`, `snapshots`, `runs` (task, state, reason, counters, owner, epoch), `attempts` (stage, number, epoch, session, timing, usage, cost, outcome), `candidates` (commit, base, predecessor), `workspaces`, `artifacts` (digest, provenance), `evidence` (inputs, validity reason), `findings`, `approvals`, `operations` (intended and actual branch moves), `events` (append-only) and `defects`.

Artifacts are JSON files named by digest, in an envelope with kind, schema version, run, stage, attempt, runtime, model, candidate, base, snapshot and inputs. Rust types generate their JSON Schemas, which also constrain agent output.

An outcome with its evidence, counters, state change and event is one transaction. Moves of the run branch and target are conditional updates whose old and new values are recorded first. Recovery compares the ref with them: new, or a descendant of it, means done; old means safe to repeat; anything else is a stale base or a human decision.

A run is owned through a lock and an **epoch** that rises with every acquisition; writes from an older epoch are refused. Commits and artifacts fully describe an attempt, so remote workers can be added later.

**Defects** reference a run and its merge commit, with severity, description, evidence, discovery date, corrective run if any, and an attribution that is suspected, confirmed or withdrawn. Corrections are appended.

## 12. Tradeoffs and open questions

- **Isolation is limited.** Agents run as the user, so v0.1 prevents accidents, not deliberate tampering. Real isolation needs a separate account or sandbox.
- **To measure in 1c:** cold builds for every candidate, and whether the component map saves enough reviews.
- **Known gaps:** unusual test layouts, tool versions in evidence, and submodules or Git LFS (refused).
- **Later:** WD as a Milestone 2 backend; license and name conflicts before release.
