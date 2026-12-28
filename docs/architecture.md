# Architecture for v0.1

2.3 rules are approved, awaiting implementation.

## 1. Central idea: obligations and evidence

Runs have ordered **obligations**, each requiring **evidence** (recorded result and exact inputs). Except during overlap (§9), the engine runs the first lacking valid, acceptable evidence.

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

Content digests ignore run, attempt and time, so unchanged plans preserve implementation. Rejections and personal repeats of valid stages add numbered **requests** naming causes and superseding older evidence.

A stage's **definition** is the digest of its role, prompt, runtime and output schema. New planner and implementer definitions apply from the next turn and discard nothing.

## 2. Components

One Rust executable, no daemon. `engine` and `policy` make every decision, without I/O. `executor` carries them out with `workspace` and `merge` (Git), `runtime` (agents), `supervisor` (processes) and `evidence`. `store` owns SQLite and artifact files. State is in `~/.local/state/processfile` or `PROCESSFILE_HOME`.

## 3. Configuration

`Processfile.yaml` sets format `version`, the `target` branch, named `runtimes` (`type: codex` or `claude-code`, optionally its `model`), the `runtime` and `prompt` of all `roles` (`planner`, `plan_checker`, `implementer`, `reviewer`, `challenger`, `arbiter`), and the `checks`, each with its `command`, `run_on` (§9) and `required` status. Optional are `research`, `tests`, `review`, `approval`, `limits` (§4) and every `timeout` ([example](../examples/rust-project/Processfile.yaml)).

**Machine settings** (`settings.yaml` beside engine state) are operator-controlled, outside the repository. `writable` adds writable locations (§6). Only here may operators grant delegation (`delegates`) and select one independent delegate (§10). Independent local 2.3 opt-ins enable dispatch, recovery (§12) and overlap (§9).

Unknown or repeated settings are errors. Without `allow_no_required_checks`, at least one check must be required. Limits go to 100 (`stage_attempts` 1000), timeouts to 24h (default 30m). `blocking_severity` defaults to `high`, `feedback` (items retained per attempt) to 3.

**Trusted resolution.** `Processfile.yaml` and every file it names come from the base commit, never a checkout, into an immutable snapshot. A person chooses the target by checkout or `--target`; its definition must name it too, validly for Git. A check may list `trusted_files`, such as its script, which replace the candidate's copies while it runs.

## 4. States and outcomes

Runs are **`running`** while holders work, **`paused`** after technical interruption (record reason and known reset time) until `resume`, or **`awaiting_human`** for authorization until `decide`, listing valid actions. **`completed`** (merged) and **`stopped`** (cancelled, with reason) are final. Pauses and waits retain no run lock. Only the dispatching engine, supervisor and delegate tree may remain (§10). Disagreement alone never waits for a person except held repetitions at approval (§7).

| Result | Effect |
|---|---|
| Plan rejected | Plan request; at the correction limit, arbitration |
| Verdict `replan` | Plan request |
| Required check failed, or verdict `fix` | Fix request; at its limit, plan request |
| Replan returns the same plan | Candidate stays; open problems become a fix request |
| Another limit exhausted; unclear merge (§11); missing information prevents any reasonable plan, as checker or arbiter agrees | `awaiting_human` |
| Attempt incomplete or not started, or, counted separately, interrupted | No evidence; at most two retries, then `paused` |
| Usage limit | `paused`, no retry used |

**Limits.** A new base resets plan corrections (2) and reconciliations (2), passing checks reset validation repairs (3), a passing verdict resets review rejections (2), and a replan resets all four. Refreshes (2) count until a person is asked to approve. Replans (2) and stage attempts (40) never reset. `retry` allows, beyond use and until reset, 5 more stage attempts or 1 of anything else.

**Human decisions** are `approve`, `fix`, `replan`, `repeat` (a stage), `retry` (extend an exhausted limit, or re-examine an unclear merge), `merged` or `not-merged` (what became of one), and `cancel`. One identifier from `status` binds each decision to run, revision, evidence and wait. Mismatches and commands from stages are refused with reasons. Only `approve` and `fix` can be delegated (§10).

## 5. Runtimes and supervision

The CLIs are used as installed; their login reaches no other process, record or log. Agents never write to macOS's login keychain. The engine disables self-loaded hooks, MCP servers, skills, memories, personal instructions and shell settings. Without a switch, the prompt gives the role precedence. Every attempt is a new session, unless continuing an interrupted or usage-limited turn of the same run, stage, role and inputs. If the CLI lost the session, the attempt is incomplete and the next begins anew. Attempts record session, model, CLI version and own usage, each only if the CLI shows it completely. Reported costs are estimates, not expenses. Pay-per-use logins are refused. An unrecognized CLI failure pauses the run at once.

Each agent and check has a **supervisor** process outliving the engine. It holds a lock, records the command's process-group identity before launch, enforces timeout and cancellation, ends leftovers, and writes the exit record once none are known. Linux's kernel ends every boundary process (§6), even if the supervisor is killed. The macOS supervisor ends all seen descendants, in any group. Only what certainly belongs to the command is signalled.

After engine restart, an exit record means "collect the result", a held lock "wait", neither "interrupted". Survivors are then ended. While any may remain, or the computer's start cannot be identified, the run pauses, workspace untouched, unless a person disowns them. Only then may another attempt continue from `work`. Unobserved command termination yields no result. Logs keep beginning and end; cuts never affect results.

## 6. Workspaces

The engine owns a bare clone. Every workspace is a separate repository, without a remote, files shared with the clone, or anything of another run. The implementer writes in **`work`**. Other stages use **`check`**, one per concurrent stage (§9). Before every stage and after every non-passing check, it is remade and compared with the commit, including ignored files, so no leftover can pass a check. If that fails, nothing is examined.

**Candidates** are engine commits of files in `work`, whatever was committed there. Ignored files are build output, unless staged or listed by the implementer. The reviewer sees where the implementer's list of changed files differs, and what was ignored, for every candidate since the last completed review. Commits carry the engine's name unless an agent names an author. Without a candidate, the attempt is incomplete. The next continues there.

**Git.** In its repositories and workspaces, the engine uses no user, agent or check configuration, nor attributes or ignore rules outside examined files. The user's repository uses user configuration. The engine runs hooks in neither.

Reviewers, challengers and arbiters may write in `check`, to reproduce problems. Any other change of `HEAD` or a non-ignored file there makes the stage incomplete, and leaves a check without a result. All are kept as evidence and reach neither candidate nor other stages.

**Boundary.** Stage agents and checks run within operating-system rules (`sandbox-exec`, `bwrap`). Without them, no stage starts. They can write only in their workspace, temporary directories, caches and packages of common tools, and, for agents, their CLI's files and login. An answer goes to a place of its attempt. Known settings among these, and programs on the `PATH`, are protected. Other runs, engine state, known key locations and secret-looking variables are hidden, except a CLI's own login. Known variables and settings that move build output are overridden. All else is readable, the network open.

After a run, what only `work` has (uncommitted files, staged content, stashes, commits) is kept in the engine's clone, and all workspaces removed. If that fails, everything stays. Logs and records always do.

## 7. Review, tests and verdict

**Test inventory.** The engine lists additions, modifications, deletions and renames matching `tests.paths` or `tests.content` before or after the change. Reviewers must assess each as sound, replaced by a named passing check, or lost validation (blocking *validation finding*).

**Scope.** Initial, new-plan, new-base and person-requested reviews cover everything. Others cover changes since last review, affected behavior and dependencies, retaining unchanged items' assessments. Every review must answer, with evidence, each blocking finding that is open or was settled without a fix, even after a replan.

**Identity.** Reviewers classify findings as new, continued or caused by an earlier fix, recording when and how to follow up each. The engine checks feasibility alone, never meanings.

Repeating a finding settled without a fix or escalating a minor one to blocking requires a value assessment and followable evidence never previously cited about it. Otherwise the repetition is **held**, recorded separately without changing disposition or severity, requiring personal approval. Validation claims and findings losing supporting checks are never held.

Except when held, continued findings retain number, descriptions and at least their severity. Closed ones reopen, recording candidate, reason and previous standing.

**Evidence** refers to a file and lines, commit, check result, attempt or artifact. The engine marks references it cannot resolve for the examined candidate. Explanation alone supports nothing; the next participant judges the rest.

**Lasting evidence.** Test replacements require a named check passing on the current candidate. Closure requires every passing check cited for it to keep passing. Missing or lapsed passes trigger focused reconsideration of affected tests and findings. Failing required checks stop progress first. Other evidence only supports judgment and may change.

**Challenge.** Ignoring held repetitions, findings at or above `blocking_severity` go to a separate-session challenger: confirmed, refuted, pre-existing, nonblocking or uncertain. An evidenced conclusion settles the finding; uncertainty or missing evidence makes it **disputed**. A new base changing that severity can make earlier findings blocking, never nonblocking. A review or challenge omitting an answer, or a review both raising and closing a finding, is incomplete.

**Verdict.** `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Other findings become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** settles all open disputes in one new-session turn, with both sides' evidence and the cheapest method.

- **Plan objections.** Arbiters refute with evidence, request specific reconciliation (checked again), or provisionally overrule mere preferences, never wrong facts, missing requirements or invalid assumptions. At the reconciliation limit, one new-session alternative based on requirements, verified facts and causes of failure counts as a replan. Failure or exhausted replans require a person.
- **Findings** use §7 conclusions. Confirmation mandates `fix` or `replan`. Under uncertainty the arbiter provisionally chooses `fix`, `proceed` or `replan`. One request covers all findings. A settled one reopens if a later review does not confirm its reasons, except held repetitions awaiting personal approval (§7).

**Provisional decisions** let work continue under uncertainty, favoring the most reversible option. They and planners' assumptions record question, options, choice, evidence, confidence, consequences and correction.

Decisions cannot replace evidence, pass failed checks or grant approval. A validation finding always leads to `fix`, unless challenger or arbiter shows nothing was lost.

**Research** is off by default, as queries cannot be inspected. With `research` on and runtime support, any role may consult external sources, primary first. Entries require a source and record question, conclusions, conflicts and uncertainty. External text cannot change policy.

## 9. Validation

Only exit 0 passes a required check. Missing command, timeout or skip is *no result*, with reason. Failures create a fix request naming only them. Once none remain, checks without result pause the run; `resume` repeats them. Advisory checks never block.

`post_implementation` checks run at `test`, `pre_merge` checks between verdict and approval. Within a stage, checks see only the ignored output of those that passed.

**Overlap (2.3).** Only internal `review` and `test` may overlap, on identical frozen inputs in isolated workspaces. Checks remain serial. If dependencies, independence or isolation are uncertain, run serially. Both attempts count against limits and end before waiting or pausing. Exception: pause immediately under §5 for possible survivors or unidentified computer start. Stop the other attempt and leave uncertain workspaces untouched.

Apply results in obligation order regardless of completion order. Review counts only after acceptable `test`. Required check failure supersedes review. Review may name pending checks, but only passing checks can replace tests or support closure (§7). Partial results permit no verdict, approval or merge. Stale or superseded results cannot satisfy obligations. Retain history and flags. Merge requires fresh review and all required checks passing on the final candidate and base.

**Shared files.** A check's `shared_files` are process and product. Changes to them require assessment as tests and personal approval.

## 10. Approval

Approval is automatic only if **every** changed path matches `automatic_paths` and none of these applies:

- changes to trusted snapshot files, shared files or paths in `human_paths`;
- a held repetition, a validation finding settled without a fix, or a blocking one provisionally allowed;
- any role ever had a real runtime this run;
- no required check, or a provisional plan decision whose consequences outlast reverting the code;
- an *authorization flag* from any agent, even in a failed attempt, for security, data loss or compatibility.

Otherwise a person or their **delegate** approves. Grants (§3) name the `delegate`, the granting person (`granted_by`), `repository` (main checkout or Git common directory) and `target`. Optional `may` lists `approve` (default), `fix` or both. Optional `allow_reasons` lists `broken_compatibility` (flag), `lasting_consequences` (plan decision) or both. Omission adds none. Empty lists, empty or unknown entries and repeated reasons are errors. Nobody grants to themselves. Repositories, stages and delegates cannot grant authority or select delegates.

Delegates act only while a reviewed candidate awaits approval and every reason is a path outside both lists, a real runtime or allowed by their grant. Allowed reasons extend neither `may` nor automation. Other reasons, waits and pauses require a person. Delegated `fix` requires a nonblank message and requests reimplementation (§4), approving nothing and raising no limit.

**Dispatch (2.3).** After all checks, launch only the selected delegate whose existing grant covers this approval wait. Dispatch adds no access, authority or approval. Persist selection, dispatch identity and ownership before launch under the grant-independent wait identifier. Reconcile on restart. Dispatch at most once per wait across grants, restarts and duplicates. Attempt limits bound corrections and dispatches.

The delegate remains outside the run and §6 boundary under §5 supervision. During dispatch, whoever decides, `decide` records and returns without continuing. Outside the delegate tree, the dispatching engine continues eligible work, or §12 recovery does after engine exit.

On Linux and macOS, continuation and further dispatch require proof the delegate and all descendants across process groups ended, even after supervisor loss. On uncertainty stop for a person without redispatch.

With dispatch enabled, only the selected delegate or a person decides approval waits, launched or not. First recorded decision wins. Missing authority before launch or at recording, failure, silence, uncertainty or material disagreement reserves the wait for a person without redispatch.

Delegates independently assess scope and evidence, then record decisions directly under their grant and identifier. Spending, scope or architecture changes, irreversible operations (including live migration) and material disagreements remain the owner's decisions. The engine cannot judge them.

At recording the engine checks settings, reasons, permissions and grant-specific identifier (§4), refusing changed, withdrawn, ambiguous or insufficient grants. Later withdrawal leaves decisions intact. Until merge, `cancel` stops the run. Records retain the grant and distinguish delegated from personal decisions, delegated from automatic approvals and corrections from approvals. Older programs refuse unknown grant fields. Under Trusted Local, names are declarations. The engine cannot verify command issuers or grant authors.

## 11. Base movement and merge

**Invariant:** the target commit is the candidate's ancestor, so merged and validated trees match.

**Refreshes are lazy.** The engine reads the target only before the final checks, again before approval, and in the merge. It snapshots the target alone, and merges the target into the candidate (needs Git 2.38) without moving a branch, so an interrupted refresh is repeated. Then all but plan and implementation repeat, those only if the plan is rejected. The run records process changes, what became stale, and why. Reread the target after preparation. Accept only a match, treating later movement as subsequent to refresh. Otherwise prepare again. Returning to the recorded base before acceptance consumes no refresh and preserves valid evidence and approval.

**Conflicts** go to the implementer, as merged files with markers in `work`, once the plan is accepted on the new base. The resolved candidate's parents are always the previous candidate and new base. It may discard either side's changes. Reviewers see both commits, Git's automatic merges and where line counts show either side's changes partly or wholly missing. A loss alone neither blocks nor needs a person, but lost validation must be assessed. Conflict markers left there make it incomplete, except examples a file already contained, even under an earlier name, and no more often.

**An unusable target** pauses the run unchanged, consuming no limit, until `resume` finds it usable. It is unusable if gone, rewritten, already containing the whole change, moving during three consecutive preparations, using unsupported repository features (§12), or its definition is invalid or names another target or an unavailable runtime.

The **merge**:

1. In the clone, create the merge commit (parents: target, candidate; tree: the candidate's). Fetch it into the user's repository under a private reference.
2. Lock the index of every checkout of the target, with this merge's unique mark. If an update would touch local changes or untracked or ignored files, pause, changing nothing.
3. Record both commits, then move the branch, only if it is still at the base. This is the merge. The same transaction creates one reference of the run before the move, and another after it.
4. For each checkout, hold `HEAD` and the branch. If it is the same worktree, on the target and at the merge, and step 2 still finds nothing in the way, update its files. Otherwise report the update pending. The merge stands.

**Interrupted merge.** Both run references (step 3) show whether this merge moved the target. If Git died between updates, a person decides. Repeat if no merge occurred. Never repeat a completed merge, even if undone. Complete step 4 and report any reversal. Cancelling stops the run only if nothing was merged. Remove only leftover locks bearing this merge's mark. Otherwise tell a person what to do.

## 12. Persistence and recovery

The database holds run state, snapshots, append-only event and decision history, and artifact records. Unknown versions of any format are refused.

**One event, one transaction.** An accepted event is recorded with decisions, artifact and new state, or not at all; its identifier makes redelivery harmless. An attempt is recorded before its launch, one at a time per run except in overlap (§9). A later owner continues it, but launches none of its commands again. Its outcome is accepted once; after a newer request, only a completed merge still counts.

**Artifacts** are JSON files with complete result, inputs, executions, preparation time of workspaces and candidate, and optional notes (feedback, checkable judgments, research) that never reach the engine. Each completed agent turn, check stage and merge needs one. Failed attempts need one without results. Each is digest-named and complete before any record refers to it. No decision depends on them; flaws are reported.

**Provenance.** Decisions are stored with evidence, outcome and reason, events with snapshot and engine rules version. A run recorded under other rules can only be inspected, if its stored format is readable. Post-merge **defects** are recorded with run and merge commit; corrections to text or severity are added, never losing the first. A person's **feedback** on a provisional decision adds to its record. None of these changes anything else.

**Recovery.** Ownership requires a lock shared with engine Git commands and an **epoch** raised per acquisition; older owners are refused. Personal and delegated decisions name their purpose instead.

**Continuation (2.3).** Continue eligible work exactly once per durable decision. After engine exit, recover on the next eligible invocation if enabled, otherwise via `resume`. Reacquire exclusive ownership, reread the run and recheck eligibility. Never repeat decisions or completed work. Pauses (including usage holds), waits, limits and lazy refresh (§11) still apply.

**Limitations.** The boundary prevents accidents, not tampering, and has [known gaps](isolation-research.md#8-limitations). On macOS, descendants (delegates included) can survive unseen detachment or, in another group, supervisor loss. Boundary survivors remain confined. Only instructions keep agents from using logins, as for `git push`. Checkout updates can lose concurrent edits. Unusual test layouts go unnoticed. Submodules, named filters (such as LFS) and nested repositories outside ignored output are refused.
