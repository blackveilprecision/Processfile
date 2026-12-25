# Milestone 1a: complete deterministic workflow

[architecture.md](../architecture.md) defines the behavior, and §N refers to its sections. This brief defines what to build, in what order, and how to show that it works.

## Objective

Take a task from description to local merge with a deterministic mock runtime, and prove the important failure, dispute and recovery paths.

## Scope

The full obligation loop with every stage of §1, trusted snapshots, isolated worktrees, bounded remediation and replanning, base refresh, recovery, and basic recording of decisions and defects.

**Excluded:** real agents and real research; multiple machines, queues and parallel stages; a configurable stage graph; result reuse; GitHub, submodules, Git LFS and Windows. **Later:** `init`, `resume --wait` and manual checks (1b); reports, decision feedback and defect correction (1c); selective review after base movement (Milestone 3).

## User-visible outcome

| Command | Purpose |
|---|---|
| `processfile validate` | Check the process at the target (§3), or with `--worktree` in the working copy |
| `processfile run --input task.md` | Start a run and work until it completes, pauses or needs authorization |
| `processfile status [run]` | State, reason, counters, and the commands valid now |
| `processfile inspect <run>` | Attempts, evidence and its validity, findings, decisions, follow-ups, defects, events |
| `processfile resume <run>` | Continue a run that is paused, or has no owner after a crash |
| `processfile decide <run> <action> --for <id>` | Record a human decision (§4) and continue; also `--stage`, `--message` |
| `processfile defect add <run> --message text` | Record a defect found after the merge; optionally `--severity` |

`status` and `inspect` accept `--json`. Exit codes: 0 completed or successful, 1 internal error, 2 usage or configuration error, 10 paused, 11 awaiting a human, 12 stopped.

## Technical decisions

- **Crates:** `clap`, `serde`, `serde_json`, `schemars`, `jsonschema`, `rusqlite` with bundled SQLite, `sha2`, and `serde-saphyr`, which rejects duplicate YAML keys. Schemas come with the first real agent.
- **No async runtime** or Git library. Use threads and the `git` command, without hooks or prompts.
- **SQLite:** WAL mode, one short transaction per outcome, numbered migrations from the first commit.
- **State directory:** the same on every platform (§2). Spaces in macOS paths break build tools.
- **Diagnostics:** apart from all run data, the CLI notes which commands and option names were used or guessed, the kind of error, exit code, run and attempt, never values.
- **Fault injection:** a Cargo feature ends the engine or a supervisor at a named point, without cleanup. One test does so at every point of a run, and again during recovery.

## Interfaces

1. **Runtime adapter:** `capabilities()` (resume, structured output, research, usage, cost, read-only mode, limit reset time), `prepare(request)` (command, input files, environment) and `interpret(files)` (outcome, session, output, usage, cost, limit).
2. **Supervisor:** takes an attempt directory; leaves output files, a lock while alive, an atomic exit record.
3. **Engine:** `Run::next()` returns work to start, `Await` (work under way), `ReadTarget`, `Refresh`, `CheckMerge` or `Wait`. `Run::apply(run, event)` records what happened, or refuses it and changes nothing. The caller stores `Started` before it launches the work, and reports the end once all its processes are gone. The engine performs no I/O and reads no clock.
4. **Artifacts:** an envelope (kind, schema version, run, stage, attempt, runtime, model, candidate, base, snapshot, inputs) around one of these bodies: `task`, `plan`, `plan_check`, `implementation_summary`, `test_inventory`, `check_report`, `review`, `challenge`, `arbitration`, `merge_result`. Verdicts and approvals are decision records. Any agent may add notes. A review that follows a resolved conflict includes what became of both sides, which the reviewer reads from the file in `PROCESSFILE_RESOLUTION`. Findings and evidence use structured references, and a finding names the earlier one it continues (§7).

A `plan` holds the problem, acceptance criteria, cited facts with source paths, proposed changes, reuse considered, project rules, risks, test strategy, and assumptions. A `plan_check` reports on **facts** (where each is stored, owned, read and written, and whether the plan is right), **reach** (dependents, interfaces, invalidated assumptions) and **rules** (examples tried, with observed and expected results).

**Mock runtime.** A hidden mode of the executable, started through the supervisor like any agent. A script maps a stage and turn to actions: write, delete, commit, leave files uncommitted, return a given or malformed artifact, run a command, exit with a code, report a usage limit, or wait for a file.

## Increments

Each is reviewed separately. Outcomes that are not handled yet never pass.

| Increment | Contents | Show |
|---|---|---|
| **1a.1** Engine | Obligations, evidence, requests, limits, disputes, verdict and policy, without I/O | In-memory tests of §1, §4, §7, §8 and §10; replay |
| **1a.2** Storage | Database, artifacts, issued work, provenance (§12), configuration, snapshots, `validate --worktree` | State survives a reload; invalid configuration is explained |
| **1a.3** Successful path | Mock runtime, supervisor, clone, worktrees, target snapshots, checks, approval, merge | 1, 2, 27 |
| **1a.4** Rejection and disputes | Remediation, replanning, test integrity, arbitration, decisions, matching of reworded findings, resolvable evidence | 3 to 22, 29 |
| **1a.5** Recovery | Interruptions, usage limits, ownership, reconciliation | The rest of the recovery table |
| **1a.6** Base movement | Refresh, process changes, conflicts, refused merges | 23 to 26, interrupted refresh |
| **1a.7** Completion | Defects, diagnostics, README, demonstration | 28, all others again |

## Acceptance scenarios

Each is an automated end-to-end test that runs the real executable against temporary Git repositories.

| # | Scenario | Expected |
|---|---|---|
| 1 | All stages succeed, every path eligible | Merged automatically; the validated tree |
| 2 | An unclassified path changes | Human approval required |
| 3 | Plan rejected, then corrected; or until the limit; reconciliation fails too | No implementation before acceptance; arbiter can overrule a preference, not a fact; one alternative, then a person |
| 4 | Required check fails, then passes | One repair; a new candidate is validated |
| 5 | Required check fails until its limit; replans too | Replan; `awaiting_human`, never merged, and another run still proceeds |
| 6 | Required command missing; check times out, alone or beside a failure; advisory check fails | Paused with distinct reasons, after repairing the failure; advice does not block |
| 7 | One rejected review, then a pass; the second review omits an open finding | Counter resets, focused review; incomplete |
| 8 | Rejected reviews reach the limit | Replan; candidate and findings preserved |
| 9 | The replan returns the same plan | Implementation stays valid; fix request for open findings |
| 10 | A person repeats a valid review | Full scope; if findings differ, dependent evidence is stale with the reason; `pre_merge` stays valid |
| 11 | Test deleted, weakened, renamed or disabled; its replacement fails later | All in the inventory; a missing assessment makes the review incomplete; assessed again |
| 12 | Malformed review, challenge or arbitration; an omitted finding; a finding raised and called closed | Retried, then `paused`; never a pass; flags count |
| 13 | Reviewer modifies files; arbiter does | Review incomplete; ruling counts. Changes kept as evidence, candidate unchanged |
| 14 | Implementer leaves uncommitted files | One follow-up, then incomplete; files preserved |
| 15 | Decision for an old candidate, for the same candidate with changed evidence, or from inside a stage | Refused |
| 16 | Disputed finding, arbiter confirms it, beside a finding nobody disputes | One arbitration, then one fix request with both |
| 17 | Challenger refutes a finding with evidence; dismisses it without | Settled without arbitration; arbitrated |
| 18 | Arbiter cannot tell, and chooses `proceed` | Provisional decision, with research, in `inspect`; work continues; the merge needs a person |
| 19 | Arbiter confirms a defect but would proceed | Still blocking |
| 20 | Arbiter calls lost test coverage harmless; `pre_merge` check fails after a provisional `proceed`; provisional `proceed` on a path in `human_paths` | Fix request; fix request; approval still required |
| 21 | Later review confirms a settled finding with evidence; without; reopens it | Stands; challenged again; challenged again |
| 22 | Candidate edits (a) a trusted prompt, (b) a trusted script, (c) dependencies in a shared file, (d) a shared file so that required tests no longer run | (a, b) base versions used; (c) assessed and not rejected; (d) fix request although the check passes; all need human approval |
| 23 | Base moves; repeated plan check accepts, or rejects | Checks and full review repeat, implementation kept; or replan |
| 24 | Base changes the reviewer prompt or approval policy | The new definition applies and old evidence is stale, with the reason |
| 25 | Base conflicts with the candidate; base moves on every attempt; base cannot be used | Resolved with the new prompt, nothing lost unnoticed; stops at the limit; paused |
| 26 | Base moves several times while a person decides | Approval no longer merges; one refresh, new approval, no limit used up |
| 27 | Target checked out with unrelated edits; overlapping edits; a colliding ignored file | Merged with edits intact; paused; paused |
| 28 | Defect recorded after the merge | Visible in `inspect` with its run and merge commit |
| 29 | Feedback absent, malformed, or against a check | Same decisions each time; valid items kept, even from failed attempts |

### Recovery

Kill the engine at each point, then `resume`:

| Point | Expected |
|---|---|
| Agent still running, or finished meanwhile | The same attempt is awaited; its result is collected once |
| Agent and supervisor killed after a commit | Survivors stopped or waited for; continued from that commit |
| Before or after an outcome is committed, including arbitration | Processed once from its files; a decision is not made again |
| During a refresh; while a conflict is resolved | Repeated on the latest target, recorded once; continued |
| After a merge is intended, before or after the branch moves | Merged exactly once, even if undone since or without a reflog; checkout updated, or left pending on a collision |
| Branch at an unexpected commit | Refresh or human decision |

Also: every turn of an agent is a new process; of two `resume` commands at once, one is refused; an old epoch's write is refused; a usage limit pauses with or without a reset time; cancelling stops what runs; cleanup loses nothing.

## Demonstration

A script shows, in temporary repositories: (1) a successful run; (2) rejection, replanning and human approval; (3) a dispute that ends in a provisional decision, which only the merge waits for; (4) a kill during implementation and another during the merge; (5) a base change; (6) a candidate that tries to disable a required check. Two executions must produce the same sequence of events, ignoring identifiers and times.

## Exit criteria

- Every scenario and recovery case passes with `scripts/check.sh`, on our own macOS and Linux machines, with format and lint checks, and without network or hosted services.
- The demonstration works from a clean checkout by following a new README.
- Every pause and human decision names its reason and next command; `inspect` explains all evidence.
- Deviations are written back into architecture.md before 1b starts.
