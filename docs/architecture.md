# Architecture for v0.1

## 1. Central idea: obligations and evidence

A run is an ordered list of **obligations**. Each needs **evidence**: a recorded result and its exact inputs. The engine always runs the stage of the first obligation without valid, acceptable evidence.

| Obligation: evidence | Inputs that must be unchanged |
|---|---|
| `plan`: plan | task |
| `check_plan`: plan check | plan, base, checker definition |
| `arbitrate_plan`: rulings on disputed objections | plan, base, plan check, arbiter definition |
| `implement`: candidate commit | accepted plan |
| `test`: check results | candidate, base, check definition, environment |
| `review`: findings, test assessments | candidate, base, plan, test inventory, reviewer definition |
| `challenge`: answers per finding | findings, candidate, blocking severity, challenger definition |
| `arbitrate`: rulings on disputed findings | disputed findings, answers, candidate, arbiter definition |
| `verdict`: verdict | findings, answers, decisions |
| `pre_merge`: check results | as `test` |
| `approve`: approval | candidate, base, policy, digest of all evidence above |
| `merge`: merge commit | everything above, and the target still equals the base |

Inputs are compared by content digest, without run, attempt or time, so an unchanged plan keeps the implementation. A rejection, or a person repeating a valid stage, adds a numbered **request** that names its cause and supersedes older evidence.

A stage's **definition** is the digest of its role, prompt, runtime and output schema. New planner and implementer definitions apply from the next turn and discard nothing.

## 2. Components

One Rust executable, no daemon. `engine` and `policy` make every decision, without I/O. `executor` carries them out with `workspace` and `merge` (Git), `runtime` (agents), `supervisor` (processes) and `evidence`. `store` owns SQLite and artifact files. State is in `~/.local/state/processfile` or `PROCESSFILE_HOME`.

## 3. Configuration

`Processfile.yaml` sets the format `version`, the `target` branch, named `runtimes` (`type: codex` or `claude-code`, optionally its `model`), the `runtime` and `prompt` of all `roles` (`planner`, `plan_checker`, `implementer`, `reviewer`, `challenger`, `arbiter`), and the `checks`, each with its `command`, `run_on` (§9) and whether it is `required`. Optional are `research`, `tests`, `review`, `approval`, `limits` (§4) and every `timeout` ([example](../examples/rust-project/Processfile.yaml)).

**Machine settings** (`settings.yaml` beside engine state) belong to the user, never the repository. `writable` adds writable places (§6) and `delegates` names who may act for the user (§10).

Unknown or repeated settings are errors. Without `allow_no_required_checks`, at least one check must be required. Limits go to 100 (`stage_attempts` 1000), timeouts to 24h (default 30m). `blocking_severity` is `high` by default, and `feedback`, the feedback items kept per attempt, 3.

**Trusted resolution.** `Processfile.yaml` and every file it names come from the base commit, never a checkout, and are stored as an immutable snapshot. A person chooses the target, by checkout or `--target`; the definition there must name it too, by a name valid in Git. A check may list `trusted_files`, such as its script, which replace the candidate's copies while it runs.

## 4. States and outcomes

A run is **`running`** while a process holds it and works, or reserved before its first attempt (§10). A technical interruption, recorded with reason and known reset time, makes it **`paused`** until `resume`. A required authorization makes it **`awaiting_human`** until `decide`; the valid actions are listed. **`completed`** (merged) and **`stopped`** (cancelled, with reason) are final. Paused and waiting runs hold no process or lock. **Disagreement alone never waits for a person** (§8).

| Result | Effect |
|---|---|
| Plan rejected | Plan request; at the correction limit, arbitration |
| Verdict `replan` | Plan request |
| Required check failed, or verdict `fix` | Fix request; at its limit, plan request |
| Replan returns the same plan | Candidate stays; open problems become a fix request |
| Another limit exhausted; unclear merge (§11); missing information prevents any reasonable plan, as checker or arbiter agrees | `awaiting_human` |
| Attempt incomplete or not started, or, counted separately, interrupted | No evidence; at most two retries, then `paused` |
| Usage limit | `paused`, no retry used |

**Limits.** A new base resets plan corrections (2) and reconciliations (2), passing checks reset validation repairs (3), a passing verdict resets review rejections (2), and a replan resets all four. Refreshes (2) count until a person is asked to approve. Replans (2) and stage attempts (40) never reset. `retry` allows 5 more stage attempts, or 1 more of anything else, beyond what was used, until the count resets.

**Human decisions** are `approve`, `fix`, `replan`, `repeat` (a stage), `retry` (extend an exhausted limit, or re-examine an unclear merge), `merged` or `not-merged` (what became of one), and `cancel`. One identifier from `status` binds each decision to run, revision, evidence and wait. Mismatches and commands from stages are refused with reasons. Only `approve` and `fix` are delegable (§10).

## 5. Runtimes and supervision

The CLIs are used as installed, with their login, which reaches no other process, record or log. An agent never writes to the login keychain of macOS. The engine switches off what they load by themselves: hooks, MCP servers, skills, memories, personal instructions and shell settings. Without a switch, the prompt gives the role precedence. Every attempt is a new session, unless it continues a turn of the same run, stage, role and inputs that was interrupted or met a usage limit. If the CLI has lost the session, that attempt is incomplete, and the next begins anew. The attempt records session, model, CLI version and its own usage, each only if the CLI shows it completely. A reported cost is an estimate, not an expense. A login that is paid for by use is refused. A failure of the CLI that the engine does not understand pauses the run at once.

Each agent and check gets a **supervisor** process that outlives the engine. It holds a lock, records how to recognize the command's process group before that begins, enforces timeout and cancellation, ends what is left, and writes the exit record once nothing is known to be. On Linux, the kernel ends every process of the boundary (§6), also when the supervisor is killed. On macOS, the supervisor ends all descendants it has seen, in any group. Only what certainly belongs to the command is signalled.

After an engine restart, an exit record means "collect the result", a held lock "wait", and neither "interrupted". Survivors are then ended. While any may be left, or the start of the computer cannot be identified, the run pauses, its workspace untouched, unless a person disowns them. Only then does a new attempt continue from what is in `work`. A command whose end nobody saw has no result. Logs keep their beginning and end; the cut never affects a result.

## 6. Workspaces

The engine has its own bare clone. Every workspace is a separate repository, without a remote, a file shared with the clone, or anything of another run. The implementer writes in **`work`**. All other stages use **`check`**. Before every stage, and after every check that did not pass, it is made anew and compared with the commit, ignored files included, so no leftover can make a check pass. If that fails, nothing is examined.

**Candidates** are the engine's commits of the files in `work`, whatever was committed there. Ignored files are build output, unless staged or listed by the implementer. The reviewer sees where the implementer's list of changed files differs, and what was ignored, for every candidate since the last completed review. Commits carry the engine's name, unless an agent names an author. If no candidate can be made, the attempt is incomplete, and the next continues from there.

**Git.** In its own repositories and in workspaces, the engine uses no configuration of the user, an agent or a check, nor attributes or ignore rules outside the examined files. In the user's repository, the user's configuration applies. The engine never runs a hook in either.

Reviewers, challengers and arbiters may write in `check`, to reproduce problems. Any other change of `HEAD` or a non-ignored file there makes the stage incomplete, and leaves a check without a result. All such changes are kept as evidence, and reach neither candidate nor other stages.

**Boundary.** Agents and checks run within rules of the operating system (`sandbox-exec`, `bwrap`). Without them, nothing starts. They can write only in their workspace, temporary directories, caches and packages of common tools, and, for agents, their CLI's files and login. An answer goes to a place of its attempt. Known settings among these, and programs on the `PATH`, are protected. Other runs, the engine's state, known places of keys, and variables that look like secrets are hidden, except a CLI's own login. Known variables and settings that move build output are overridden. All else is readable, the network open.

After a run, what only `work` has (uncommitted files, staged content, stashes, commits) is kept in the engine's clone, and both workspaces removed. If that fails, everything stays. Logs and records always do.

## 7. Review, tests and verdict

**Test inventory.** The engine lists every added, modified, deleted or renamed file whose path matches `tests.paths` or content `tests.content`, before or after the change. The reviewer must assess each as sound, as replaced by a named check that passed, or as lost validation, a blocking *validation finding*.

**Scope.** The first review of a plan or new base, and any a person requests, cover the whole change. Others cover the difference since the last reviewed candidate, and keep the assessments of unchanged items. Every review must answer, with evidence, each blocking finding that is open or was settled without a fix, even after a replan.

**Identity.** Once there are findings, a review says whether each one it raises is new, continues an earlier one, or was caused by the fix of one. The engine checks only that this is possible, never comparing meanings. A continued finding keeps its number, descriptions and at least its severity. If closed, it reopens, with a record of the candidate, the reason and where it stood.

**Evidence** refers to a file and lines, commit, check result, attempt or artifact. The engine marks what it does not find for the examined candidate. An explanation alone supports nothing; the next participant judges the rest.

**Lasting evidence.** A replacement of a test counts while a check named for it passes on the current candidate. A finding stays closed while every passing check that was cited to close it still passes. Otherwise, or if the process no longer has such a check, a focused review considers the test or finding again. A failing required check stops the run before that. All other evidence only supports a judgment, and may change.

**Challenge.** Findings at or above `blocking_severity` go to a challenger in a separate session: confirmed, refuted, pre-existing, nonblocking or uncertain. A conclusion with evidence settles the finding; uncertainty or missing evidence makes it **disputed**. If a new base changes that severity, earlier findings can become blocking, but none stops being so. Incomplete is a review or challenge that omits an answer, or a review that raises a finding and calls it closed.

**Verdict.** `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Other findings become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** settles all open disputes in one turn of a new session, with both sides' evidence and the cheapest method.

- **Plan objections.** The arbiter refutes one with evidence, asks for a specific reconciliation, which is checked again, or provisionally overrules a mere preference, but never a wrong fact, missing requirement or invalid assumption. At the reconciliation limit, a new session makes one alternative plan from the requirements, the verified facts and why the earlier approach failed, which counts as a replan. If that fails, or none is left, a person decides.
- **Findings** get the conclusions of §7. A confirmed one means `fix` or `replan`, whatever the arbiter prefers. For an uncertain one, it provisionally chooses `fix`, `proceed` or `replan`. One request covers all findings. A settled one reopens if a later review does not confirm its reasons.

**Provisional decisions** let work continue under uncertainty, preferably with the option easiest to reverse. They, and planners' assumptions, record question, options, choice, evidence, confidence, consequences and correction.

A decision cannot replace evidence, pass a failed check or grant approval. A validation finding always leads to `fix`, unless challenger or arbiter shows that nothing was lost.

**Research** is off by default, because queries cannot be inspected. If `research` is on and the runtime supports it, any role may consult external sources, primary ones first. An entry needs a source, and records question, conclusions, conflicts and uncertainty. External text cannot change policy.

## 9. Validation

Only exit 0 passes a required check. A missing command, timeout or skipped check is *no result*, with its reason. Failures create a fix request that names only them. Once none is left, checks without a result pause the run, and `resume` repeats them. Advisory checks never block.

`post_implementation` checks run at `test`, `pre_merge` checks between verdict and approval. Within a stage, checks see only the ignored output of those that passed.

**Shared files.** A check's `shared_files`, such as a manifest, are both process and product. A changed one may alter the check's meaning, so it is assessed like a test and needs a person.

## 10. Approval

Approval is automatic only if **every** changed path matches `automatic_paths` and none of these applies:

- a change to a file in the trusted snapshot, a shared file, or anything in `human_paths`;
- a validation finding settled without a fix, or a blocking one provisionally allowed;
- any role had a real runtime at any time in the run;
- no required check, or a provisional plan decision whose consequences outlast reverting the code;
- an *authorization flag* from any agent, even in a failed attempt, for security, data loss or compatibility.

Otherwise a person approves, or a **delegate** acting for them, such as an agent outside the run. In machine settings, a person names the `delegate`, themselves (`granted_by`), `repository` (main checkout or Git common directory) and `target`. Optional `may` lists `approve` (the default), `fix` (correction) or both. Optional `allow_reasons` lists `broken_compatibility` (flag), `lasting_consequences` (plan decision) or both. Omission adds none. Empty or unknown values and repeated reasons are errors. Nobody grants to themselves; repositories, stages and delegates grant nothing.

Delegates act only while a reviewed candidate awaits approval and every reason is a path outside both lists, a real runtime or allowed by their grant. Other reasons, waits and pauses require a person. Allowed reasons extend neither `may` nor automation. Delegated `fix` needs a nonblank message, acts like a person's (§4), approves nothing and raises no limit.

**Advance authorization** is the sole trusted-file exception. Before the first attempt of a `run --reserve` run, `authorize` binds it to one unique settings `authorizations` entry: run, repository, target, base, delegate, `granted_by`, complete expected Git tree. That delegate may cover that reason in one approval, without `allow_reasons`, while the live target is at the base and the candidate's complete, well-formed tree matches.

Delegates first assess scope and evidence independently. Spending, scope or architecture changes, irreversible operations (including live migration) and material disagreements remain the owner's decisions, which the engine cannot judge.

The identifier (§4) includes grant and any authorization. At recording the engine refuses changed, withdrawn, ambiguous or insufficient settings authority. Later withdrawal leaves decisions intact. Records keep the authority and distinguish delegated, personal and automatic decisions, and corrections from approvals. Older programs refuse unknown grant fields, authorization settings and authorized runs. Under Trusted Local, names are declarations: the engine cannot verify who commands or grants.

## 11. Base movement and merge

**Invariant:** the target commit is an ancestor of the candidate, so the merged tree is the validated tree.

**Refreshes are lazy.** To refresh, the engine reads the target only before the final checks, again before approval, and in the merge; advance authorization (§10) also checks it. It takes the new snapshot from the target alone, and merges the target into the candidate (needs Git 2.38) without moving a branch, so an interrupted refresh is repeated. Then all but plan and implementation repeat, and these only if the plan is rejected. The run records what changed in the process, what became stale, and why. A refresh is accepted only if the target, read again afterwards, is still at the prepared commit. Otherwise it is prepared again; later movement counts as following it. If the target returns to the recorded base before that, none is counted, and otherwise valid evidence and approval stay valid.

**Conflicts** go to the implementer, as merged files with markers in `work`, once the plan is accepted on the new base. The resolved candidate always has the previous candidate and the new base as parents. It may discard changes from either side. The reviewer is told both commits, what Git merged by itself, and where, by counting lines, all or part of either side's change is missing. A loss alone neither blocks nor needs a person, but lost validation must be assessed. Conflict markers left there make it incomplete, except examples a file already contained, even under an earlier name, and no more often.

**An unusable target** pauses the run unchanged, consuming no limit, until `resume` finds it usable: it is gone, has an invalid definition, or one that names another target or an unavailable runtime, was rewritten, uses unsupported repository features (§12), moves during three preparations in a row, or already has the whole change.

The **merge**:

1. In the clone, create the merge commit (parents: target, candidate; tree: the candidate's). Fetch it into the user's repository under a private reference.
2. Lock the index of every checkout of the target, with a mark only this merge has. If an update would touch local changes, or untracked or ignored files, pause with nothing changed.
3. Record both commits, then move the branch, only if it is still at the base. This is the merge. The same transaction creates one reference of the run before the move, and another after it.
4. For each checkout, hold `HEAD` and the branch. If it is the same worktree, on the target and at the merge, and step 2 still finds nothing in the way, update its files. Otherwise only report the update as pending. The merge stands.

**Interrupted merge.** The run's two references (step 3) show whether the target was moved, whatever happened since. If Git was killed between moving them, a person decides. If nothing was merged, the merge is repeated. Otherwise it never is, even if somebody undid it, which is reported; step 4 is completed. Cancelling stops the run only if nothing was merged. A leftover lock is removed only if it has this merge's mark; otherwise a person is told what to do.

## 12. Persistence and recovery

The database holds each run's state, snapshots, append-only history of events and decisions, and artifact records. Unknown versions of any format are refused.

**One event, one transaction.** An accepted event is recorded with decisions, artifact and new state, or not at all. Its identifier makes repeated delivery harmless. An attempt is recorded before its launch, one at a time per run. A later owner continues it, but launches none of its commands again. Its outcome is accepted once; after a newer request, only a completed merge still counts.

**Artifacts** are JSON files with the complete result, its inputs, what was executed, how long preparing workspaces and candidate took, and optional notes (feedback, checkable judgments, research) that never reach the engine. Every completed agent turn, check stage and merge must have one, and a failed attempt one without a result. Each is named by its digest and complete before a record refers to it. No decision depends on them; flaws are reported.

**Provenance.** Decisions are stored with their evidence, outcome and reason, and events with their snapshot and the version of the engine's rules. A run under other rules can only be inspected, if this version can read its format. A **defect** found after the merge is recorded with its run and merge commit; corrections of text or severity add to it, never losing the first. A person's **feedback** on a provisional decision adds to its record. Neither changes anything else.

**Recovery.** Ownership requires a lock shared with the engine's Git commands and an **epoch** raised on every acquisition. Older owners are refused. A decision by a person or delegate names its purpose instead.

**Limitations.** The boundary prevents accidents, not tampering, and has [known gaps](isolation-research.md#8-limitations). On macOS, a process that detaches unseen, or outlives a killed supervisor in another group, can survive, still within the boundary. Only instructions keep agents from using logins, as for `git push`. Edits saved during a checkout update can be lost. Unusual test layouts go unnoticed. Submodules, named filters (such as LFS) and nested repositories outside ignored output are refused.
