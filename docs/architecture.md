# Architecture for v0.1

Pending: 2.3, §9 setup-failure rules except preflight (#61).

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

`Processfile.yaml` sets format `version`, `target` branch, named `runtimes` (`type: codex` or `claude-code`, optionally `model`), `runtime` and `prompt` of all `roles` (`planner`, `plan_checker`, `implementer`, `reviewer`, `challenger`, `arbiter`), and `checks`, each with `command`, `run_on` (§9) and `required` status. Optional are `research`, `tests`, `review`, `approval`, `limits` (§4) and every `timeout` ([example](../examples/rust-project/Processfile.yaml)).

**Machine settings** (`settings.yaml` beside engine state) are operator-controlled, outside the repository. `writable` adds writable locations (§6). Only here may operators grant delegation (`delegates`) and select one independent delegate (§10). Independent local opt-ins enable 2.3 dispatch, recovery (§12), overlap (§9) and focused rechecks (§7, recorded per run; disabling affects later runs).

Unknown or repeated settings are errors. Without `allow_no_required_checks`, at least one check must be required. Limits go to 100 (`stage_attempts` 1000), timeouts to 24h (default 30m). `blocking_severity` defaults to `high`, `feedback` (items retained per attempt) to 3.

**Trusted resolution.** `Processfile.yaml` and every file it names come from the base commit, never a checkout, into an immutable snapshot. A person chooses the target by checkout or `--target`; its definition must name it too, validly for Git. A check's optional `trusted_files`, such as its script, replace the candidate's copies while it runs.

## 4. States and outcomes

A run is **`running`** while held for work or reserved (`run --reserve`, §10). Technical interruptions mean **`paused`** until `resume`, recording reason and known reset time. Required authorization means **`awaiting_human`** until `decide`, listing valid actions. **`completed`** (merged) and **`stopped`** (cancelled, with reason) are final. Pauses and waits retain no run lock. Only the dispatching engine, supervisor and delegate tree may remain (§10). **Disagreement alone never waits for a person** (§8), except unresolved holds (§7).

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

**Human decisions** are `approve`, `fix`, `replan`, `repeat` (a stage), `retry` (extend an exhausted limit, or re-examine an unclear merge), `merged` or `not-merged` (what became of one), and `cancel`. A `status` identifier binds each decision to run, revision, evidence and wait. Mismatches and commands from stages are refused with reasons. Only `approve` and `fix` are delegable (§10).

## 5. Runtimes and supervision

The CLIs are used as installed; their login reaches no other process, record or log. Agents never write to macOS's login keychain. The engine disables self-loaded hooks, MCP servers, skills, memories, personal instructions and shell settings. Without a switch, the prompt gives the role precedence. Attempts are new sessions unless continuing an interrupted or usage-limited turn of identical run, stage, role, inputs and account. Lost sessions make attempts incomplete; the next begins anew. Attempts record session, model, CLI version and own usage, each only if completely shown. Reported costs are estimates, not expenses. Pay-per-use logins are refused. Unrecognized CLI failures pause the run immediately.

**Accounts.** Machine settings may order Claude Code logins or pin one (Linux). Turns use the first unheld, or only the pin, else wait unlaunched. Usage limits hold accounts locally until reset or release, refusing pending launches.

Each agent and check has a **supervisor** outliving the engine. It holds a lock, records the command's process-group identity before launch, enforces timeout and cancellation, ends leftovers, and writes the exit record once none are known. Linux ends every boundary process (§6), even after supervisor loss. The macOS supervisor ends all seen descendants, in any group. Only what certainly belongs to the command is signalled.

After engine restart, an exit record means "collect the result", a held lock "wait", neither "interrupted"; survivors are ended. While any may remain or the computer's start is unidentifiable, the run pauses, workspace untouched, unless a person disowns them; only then may another attempt continue from `work`. Unobserved termination yields no result. Logs keep beginning and end; cuts never affect results.

## 6. Workspaces

The engine owns a bare clone. Every workspace is a separate repository, without a remote, files shared with the clone, or anything of another run. The implementer writes in **`work`**. Other stages use **`check`**, one per concurrent stage (§9). Before every stage and after every non-passing check, it is remade and compared with the commit, including ignored files, so no leftover passes a check. If that fails, nothing is examined.

**Candidates** are engine commits of files in `work`, whatever was committed there. Ignored files are build output, unless staged or listed by the implementer. For every candidate since the last completed review, the reviewer sees where the implementer's file list differs and what was ignored. Commits carry the engine's name unless an agent names an author. Attempts without candidates are incomplete; the next continues there.

**Git.** In its repositories and workspaces, the engine uses no user, agent or check configuration, nor attributes or ignore rules outside examined files. The user's repository uses user configuration. The engine runs hooks in neither.

Reviewers, challengers and arbiters may write in `check` to reproduce problems. Other `HEAD` or non-ignored file changes there make the stage incomplete, leaving a check without result. All remain evidence, reaching neither candidate nor other stages.

**Boundary.** Stage agents and checks run only within operating-system rules (`sandbox-exec`, `bwrap`). They can write only in their workspace, temporary directories, common tools' caches and packages, and, for agents, their CLI's files and login. Answers go to their attempt's place. Known settings among these and `PATH` programs are protected. Other runs, engine state, known key locations and secret-looking variables are hidden, except a CLI's own login. Known variables and settings that move build output are overridden. All else is readable, the network open.

After a run, what only `work` has (uncommitted files, staged content, stashes, commits) is kept in the clone, and all workspaces removed. If that fails, everything stays. Logs and records always do.

## 7. Review, tests and verdict

**Test inventory.** The engine lists additions, modifications, deletions and renames matching `tests.paths` or `tests.content` before or after the change. Reviewers must assess each as sound, replaced by a named passing check, or lost validation (blocking *validation finding*).

**Scope.** Initial, new-plan, new-base and person-requested reviews cover everything. Others cover changes since last review, affected behavior and dependencies, retaining unchanged items' assessments. Every review must answer, with evidence, each blocking finding open or settled without a fix, even after a replan.

**Identity.** Reviewers classify findings as new, continued or caused by an earlier fix. The engine checks feasibility alone, never meanings.

Focused rechecks require findings' follow-up timing and action. Repeating one settled without a fix, or escalating a minor one to blocking, counts only with value assessment and never-cited evidence, judging each review's answers together. Otherwise repetitions are **held** apart, keeping disposition and severity, needing a person until challenge, accepted fix or supported confirmation. Validation claims and lost relied-on checks are never held.

Unless held, continued findings retain number, descriptions and at least severity. Closed ones reopen, recording candidate, reason and previous standing.

**Evidence** refers to a file and lines, commit, check result, attempt or artifact. The engine marks references unresolvable for the examined candidate. Explanation alone supports nothing; the next participant judges the rest.

**Lasting evidence.** Test replacements require a named check passing on the current candidate. Closure requires every passing check cited for it to keep passing. Missing or lapsed passes trigger focused reconsideration of affected tests and findings. Failing required checks stop progress first. Other evidence only supports judgment and may change.

**Challenge.** Ignoring held repetitions, findings at or above `blocking_severity` go to a separate-session challenger: confirmed, refuted, pre-existing, nonblocking or uncertain. An evidenced conclusion settles the finding; uncertainty or missing evidence makes it **disputed**. A new base's severity can make earlier findings blocking, never nonblocking. A review or challenge omitting an answer, or a review both raising and closing a finding, is incomplete.

**Verdict.** `replan` if a decision calls for it, else `fix` if any blocking finding is confirmed or decided that way, else `pass`. Others become follow-ups.

## 8. Disputes, research and decisions

**Arbitration** settles all open disputes in one new-session turn, given both sides' evidence and the cheapest method.

- **Plan objections.** Arbiters refute with evidence, request specific reconciliation (checked again), or provisionally overrule mere preferences, never wrong facts, missing requirements or invalid assumptions. At the reconciliation limit, one new-session alternative based on requirements, verified facts and causes of failure counts as a replan. Failure or exhausted replans require a person.
- **Findings** use §7 conclusions. Confirmation mandates `fix` or `replan`. Under uncertainty the arbiter provisionally chooses `fix`, `proceed` or `replan`. One request covers all findings. A settled one reopens if a later review does not confirm its reasons, except held repetitions (§7).

**Provisional decisions** let work continue under uncertainty, favoring the most reversible option. They and planners' assumptions record question, options, choice, evidence, confidence, consequences and correction.

Decisions cannot replace evidence, pass failed checks or grant approval. A validation finding always leads to `fix`, unless challenger or arbiter shows nothing was lost.

**Research** is off by default, as queries cannot be inspected. With `research` on and runtime support, any role may consult external sources, primary first. Entries require a source and record question, conclusions, conflicts and uncertainty. External text cannot change policy.

## 9. Validation

Only exit 0 passes a required check. Missing command, timeout or skip is *no result*, with reason. Failures create a fix request naming only them. Once none remain, checks without result pause the run; `resume` repeats them. Advisory checks never block.

**Setup failures.** Require trusted signals candidates cannot produce or suppress, never output or candidate commands' exit codes. Recognized setup failures and inconclusive signals yield *no result* with cause and evidence, requesting neither repair nor replan. Other failures stand. After external repair, `resume` rechecks the same candidate without planning or implementation. Recognition permits no pass, skip or automatic retry.

`post_implementation` checks run at `test`, `pre_merge` between verdict and approval. Within a stage, checks see only the ignored output of those that passed.

**Overlap (2.3).** Only internal `review` and `test` may overlap, on identical frozen inputs in isolated workspaces. Checks remain serial. If dependencies, independence or isolation are uncertain, run serially. Both attempts count against limits and end before waiting or pausing. Exception: pause immediately under §5 for possible survivors or unidentified computer start. Stop the other attempt and leave uncertain workspaces untouched.

Apply results in obligation order regardless of timing. Review counts only after acceptable `test`. Required check failure supersedes review. Review may name pending checks, but only passing checks can replace tests or support closure (§7). Partial results permit no verdict, approval or merge. Stale or superseded results cannot satisfy obligations. Retain history and flags. Merge requires fresh review and all required checks passing on the final candidate and base.

**Shared files.** A check's `shared_files` are process and product. Changes to them require assessment as tests and personal approval.

## 10. Approval

Automatic approval requires **every** changed path to match `automatic_paths` and excludes:

- changes to trusted snapshot files, shared files or paths in `human_paths`;
- an unresolved hold, a validation finding settled without a fix, or a blocking one provisionally allowed;
- any role ever assigned a real runtime this run;
- no required check, or a provisional plan decision whose consequences outlast reverting the code;
- any agent's security, data loss or compatibility *authorization flag*, including failed attempts.

Otherwise a person or their **delegate** approves. Grants (§3) name `delegate`, grantor (`granted_by`), `repository` (main checkout or Git common directory) and `target`. Optional `may` lists `approve` (default), `fix` or both. Optional `allow_reasons` lists `broken_compatibility` (flag), `lasting_consequences` (plan decision) or both, defaulting to neither. Empty lists, empty or unknown entries and repeated reasons are errors. No self-grants. Repositories, stages and delegates cannot grant authority or select delegates.

Delegates act only while a reviewed candidate awaits approval. Permitted reasons are paths outside both lists, real runtimes and reasons covered by `allow_reasons` or advance authorization. Other reasons, waits and pauses require a person. Neither opt-in extends `may` or automation. Delegated `fix` requires a nonblank message and requests reimplementation (§4), approving nothing and raising no limit.

**Advance authorization** covers trusted-file reasons for one delegated `approve`, excluding `allow_reasons`. Before any attempt, `authorize` binds a reserved run to a unique settings `authorizations` entry specifying run, repository, target, base, delegate, `granted_by` and complete expected Git tree. Live target and run base must equal that base. Require an exact, well-formed candidate tree.

**Dispatch (2.3).** After all checks, launch only the selected delegate whose existing grant covers this approval wait. Dispatch adds no access, authority or approval. Persist selection, dispatch identity and ownership before launch under the grant-independent wait identifier. Reconcile on restart. Dispatch at most once per wait across grants, restarts and duplicates. Attempt limits bound corrections and dispatches.

The delegate remains outside the run and §6 boundary under §5 supervision. During dispatch, whoever decides, `decide` records and returns without continuing. Outside the delegate tree, the dispatching engine continues eligible work, or §12 recovery does after engine exit.

Continuation and further dispatch require proof the delegate and all descendants across process groups ended, even after supervisor loss. On uncertainty stop for a person without redispatch.

With dispatch enabled, only the selected delegate or a person decides approval waits, launched or not. First recorded decision wins. Missing authority before launch or at recording, failure, silence, uncertainty or material disagreement reserves the wait for a person without redispatch.

Delegates independently assess scope and evidence, then record decisions directly under their grant and identifier. Spending, scope or architecture changes, irreversible operations (including live migration) and material disagreements remain the owner's decisions. The engine cannot judge them.

At recording, verify reasons, permissions and identifier (§4, including grant and any authorization). Refuse changed, withdrawn, ambiguous or insufficient settings authority. Later withdrawal leaves decisions intact. Records retain authority and distinguish delegated, personal and automatic decisions, and corrections from approvals. Older programs refuse unknown grant fields, authorization settings and authorized runs. Trusted Local cannot verify declared command issuers or grant authors.

## 11. Base movement and merge

**Invariant:** the target commit is the candidate's ancestor, so merged and validated trees match.

**Refreshes are lazy.** Read the target only before final checks, before approval, during merge and for advance authorization (§10). Snapshot only the target. Merge it into the candidate (Git 2.38 required) without moving branches. Repeat interrupted refreshes. Repeat planning and implementation only on plan rejection, everything else always. Record process changes, what became stale and why. Accept preparation only if a reread target matches, else prepare again; later movement follows the refresh. Returning to the recorded base before acceptance consumes no refresh and preserves valid evidence and approval.

**Conflicts** go to the implementer, as marked merged files in `work`, once the plan is accepted on the new base. A resolved candidate's parents are previous candidate and new base. It may discard either side's changes. Reviewers see both commits, Git's automatic merges and where line counts show either side's changes partly or wholly missing. Loss alone neither blocks nor requires intervention. Assess lost validation. Conflict markers left there make it incomplete, except examples a file already contained, even under an earlier name, and no more often.

**An unusable target** pauses the run unchanged, consuming no limit, until `resume` finds it usable. Unusable means gone, rewritten, containing the whole change, moving during three consecutive preparations, using unsupported features (§12), or an invalid definition or one naming another target or unavailable runtime.

The **merge**:

1. In the clone, create the merge commit (parents: target, candidate; tree: the candidate's). Fetch it into the user's repository under a private reference.
2. Lock every target checkout's index with this merge's unique mark. If an update would touch local changes or untracked or ignored files, pause, changing nothing.
3. Record both commits, then move the branch, only if still at the base. This is the merge. The same transaction creates run references before and after the move.
4. For each checkout, hold `HEAD` and the branch. Update its files if it is the same worktree, on target at the merge, and step 2 still finds no obstacle. Otherwise report it pending; the merge stands.

**Interrupted merge.** Step 3's references show whether this merge moved the target. If Git died between updates, a person decides. Repeat if no merge occurred. Never repeat a completed merge, even if undone. Complete step 4 and report any reversal. Cancelling stops only unmerged runs. Remove only leftover locks with this merge's mark. Otherwise tell a person what to do.

## 12. Persistence and recovery

The database holds run state, snapshots, append-only event and decision history, and artifact records. Unknown versions of any format are refused.

**One event, one transaction.** An accepted event is recorded with decisions, artifact and new state, or not at all; its identifier makes redelivery harmless. An attempt is recorded before launch, one at a time per run except in overlap (§9). A later owner continues it, but relaunches none of its commands. Its outcome is accepted once; after a newer request, only a completed merge counts.

**Artifacts** are JSON files with complete result, inputs, executions, preparation time of workspaces and candidate, and optional notes (feedback, checkable judgments, research) that never reach the engine. Completed agent turns, check stages and merges need one; failed attempts, one without results. Each is digest-named and complete before any record refers to it. No decision depends on them; flaws are reported.

**Provenance.** Decisions keep evidence, outcome and reason; events, snapshot and engine rules version. Runs under other rules allow only inspection, if their format is readable. Post-merge **defects** record run and merge commit. Text or severity corrections are added, keeping the first. A person's **feedback** on a provisional decision adds to its record. Neither changes anything else.

**Recovery.** Ownership requires a lock shared with engine Git commands and an **epoch** raised per acquisition; older owners are refused. Personal and delegated decisions name their purpose instead.

**Continuation (2.3).** Continue eligible work exactly once per durable decision. After engine exit, recover on the next eligible invocation if enabled, otherwise via `resume`. Reacquire exclusive ownership, reread the run and recheck eligibility. Never repeat decisions or completed work. Pauses (including usage holds), waits, limits and lazy refresh (§11) still apply.

**Limitations.** The boundary prevents accidents, not tampering, and has [known gaps](isolation-research.md#8-limitations). On macOS, descendants (delegates included) can survive unseen detachment or, in another group, supervisor loss. Boundary survivors remain confined. Only instructions keep agents from using logins, as for `git push`. Checkout updates can lose concurrent edits. Unusual test layouts go unnoticed. Submodules, named filters (such as LFS) and nested repositories outside ignored output are refused.
