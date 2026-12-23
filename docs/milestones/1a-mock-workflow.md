# Milestone 1a: complete deterministic workflow

Read [architecture.md](../architecture.md) first. It defines the behavior; this brief defines what to build, in what order, and how to show that it works. Section references (§) point there.

## Objective

Take a task from description to local merge on one repository and one machine, using a deterministic mock runtime, and prove that the important failure and recovery paths behave as specified. No model is called.

## Scope

The full obligation loop, configuration and trusted snapshots, plan checking, isolated worktrees, generic checks, test inventory, challenged review, engine verdicts, bounded remediation and replanning, risk-based approval, base refresh, conditional merge, recovery, and recording of events, outcomes and defects.

**Excluded:** real agents, automatic approval with real agents, multiple machines, queues, parallel stages, a configurable stage graph, mid-turn messages, result reuse across runs, reports beyond `status` and `inspect`, GitHub, submodules and Git LFS, retention and export tools, Windows.

## User-visible outcome

| Command | Purpose |
|---|---|
| `processfile init` | Write a starter `Processfile.yaml` and prompts |
| `processfile validate` | Validate the process at the target commit, or the working copy with `--worktree` |
| `processfile run --input task.md` | Start a run and work until it completes, pauses or needs a decision |
| `processfile status [run]` | State, reason, counters, and the exact commands that are valid now |
| `processfile inspect <run>` | Attempts, evidence and its validity, findings, follow-ups, events |
| `processfile resume <run> [--wait]` | Continue; `--wait` sleeps until a known usage-limit reset |
| `processfile decide <run> <action> --for <candidate or plan> [--finding id] [--message text]` | Record a human decision (§4) |
| `processfile test <run> [--check name]` | Run manual checks on the current candidate |
| `processfile defect add\|update\|list` | Record and correct post-merge defects |

`status`, `inspect` and `defect list` accept `--json`. Exit codes: 0 completed or successful, 1 internal error, 2 usage or configuration error, 10 paused, 11 awaiting a human, 12 stopped.

## Technical decisions

- **Crates:** `clap`, `serde`, `serde_json`, `schemars`, `jsonschema`, `rusqlite` with bundled SQLite, a SHA-256 crate, and a maintained YAML crate. `serde_yaml` is deprecated; `serde-saphyr` is the current candidate. Confirm that it rejects duplicate keys and reports line numbers.
- **No async runtime** and no Git library. Use threads and the `git` command, with hooks disabled and prompts off.
- **Engine purity:** `engine` and `policy` take state, outcome and time as values and return changes. The clock is passed in.
- **SQLite:** WAL mode, one short transaction per outcome, numbered migrations through `user_version` from the first commit.
- **State directory:** the platform's per-user state location, overridden by `PROCESSFILE_HOME`. Tests always override it.
- **Fault injection:** a Cargo feature, absent from release builds, aborts the engine at a named point.

**States and transitions** are those of §4. **Persistent data** is the table list of §11; create each table in the step that first uses it.

## Interfaces

1. **Runtime adapter:** `capabilities`, `prepare`, `interpret` (§5).
2. **Supervisor:** takes an attempt directory; leaves output files, a lock while alive, and an atomic exit record.
3. **Engine:** `next(state) -> obligation | wait | finish` and `apply(state, outcome) -> changes`.
4. **Artifacts:** the envelope of §11 with these bodies: `task`, `plan`, `plan_check`, `implementation_summary`, `test_inventory`, `check_report`, `review`, `challenge`, `verdict`, `approval`, `merge_result`.

A `plan` holds the problem, acceptance criteria, cited facts with source paths, proposed changes, affected components, reuse considered, project rules and invariants, risks, test strategy and open assumptions. A `plan_check` reports on **facts** (where each is stored, owned, read and written, and whether the plan states it correctly), **reach** (dependents, interfaces, invalidated assumptions) and **rules** (examples tried now, observed result, expected result, boundaries, or why an example could not be run). The other bodies follow §7 to §10.

**Mock runtime.** A hidden mode of the executable, started through the supervisor like any agent. A script maps a stage and attempt number to actions: write, delete, commit, leave files uncommitted, return a given or malformed artifact, exit with a code, report a usage limit with a reset time, or wait for a file to appear. A script that lacks an entry for a requested attempt fails the test.

## Implementation steps

Each step is a separate review and leaves all tests passing.

**Step 1: successful path.**
Configuration, snapshot, state store, supervisor, mock runtime, engine clone and both worktrees; every stage with a positive result; automatic and human approval; the merge sequence of §10, including a checked-out target. Outcomes that are not yet handled pause the run and never pass.
*Show:* one run merged automatically and one after `decide approve`.

**Step 2: rejection and replanning.**
Fix and replan requests, counters and limits, dispositions, follow-ups, focused review, test inventory and assessments, human `fix`, `replan`, `rule` and `cancel`.
*Show:* a change that is rejected twice, replanned in the same worktree and then merged; and one that exhausts its limit and stops at a human.

**Step 3: recovery.**
Interrupted and incomplete attempts, usage limits, run ownership and epochs, leftover preservation, and reconciliation of branch moves and merges.
*Show:* the fault matrix below.

**Step 4: base movement and process integrity.**
Refresh, snapshot comparison, carry-over of review evidence, re-check of plans, approval invalidation, conflicts and refresh limits.
*Show:* a candidate that edits its own process gains nothing from it.

**Step 5: completion.**
Defect commands, manual checks, clear diagnostics for every pause and decision, remaining scenarios, and the demonstration script.

## Acceptance scenarios

Each is an automated end-to-end test that runs the real executable against temporary Git repositories.

| # | Scenario | Expected |
|---|---|---|
| 1 | All stages succeed, every path eligible | Merged automatically; merged tree equals the validated tree |
| 2 | An unclassified path changes | Human approval required |
| 3 | Plan rejected, then corrected | No implementation before acceptance |
| 4 | Required check fails, then passes | One repair; a new candidate is validated |
| 5 | Required check, or plan check, fails until the limit | `awaiting_human`; never merged; `cancel` works without a candidate |
| 6 | Required command missing; check times out | `paused` with distinct reasons |
| 7 | Advisory check fails | Visible, not blocking |
| 8 | One rejected review, then a pass | Counter resets; second review is focused |
| 9 | Two consecutive rejected reviews | Replan; worktree, candidate and findings preserved |
| 10 | One finding for each disposition in §7 | Verdict matches the table; follow-ups recorded; a human can rule on the unresolved one |
| 11 | Test deleted, weakened, renamed or disabled | All in the inventory; a missing assessment makes the review incomplete; unchanged ones carry forward |
| 12 | Malformed review or challenge; a challenge that omits a finding | Retried, then `paused`; never a pass |
| 13 | Reviewer modifies files | Result discarded; candidate unchanged |
| 14 | Implementer leaves uncommitted files | One follow-up, then incomplete; files preserved |
| 15 | Human requests a fix, a replan, or cancels | Correct stage or final state; reason recorded |
| 16 | Decision for an old candidate, or from inside a stage | Refused |
| 17 | Candidate edits the process, a prompt, a trusted script or a shared file | Old rules judge it; assessment for the shared file; human approval required |
| 18 | Unrelated clean base movement | Checks repeat; no new implementation or review |
| 19 | Base overlaps, or touches an unmapped file or a file the plan cites | Plan check and full review repeat |
| 20 | The repeated plan check rejects the plan | Replan; candidate preserved |
| 21 | Base changes only the reviewer prompt; only the approval policy | Checks repeat; then review repeats; review is kept and approval repeats |
| 22 | Several of these at once | Every stale obligation satisfied, earliest first |
| 23 | Base conflicts with the candidate | `awaiting_human`; `resolved` continues at validation |
| 24 | Base moves on every attempt | Stops at the refresh limit with its history |
| 25 | Base moves after approval, and between final check and merge | Merge refused; approval repeated |
| 26 | Target checked out with unrelated edits; with overlapping edits; with a colliding ignored file | Merged with edits intact; paused; paused |
| 27 | Defect added, then attribution corrected | Both visible in history |

### Failure and recovery

Kill the engine at each point, then `resume`:

| Point | Expected |
|---|---|
| Agent still running | The same attempt is awaited, not restarted |
| Agent finished while the engine was down | Result collected once |
| Agent and supervisor both killed after a commit | Survivors stopped; new attempt continues from that commit |
| Before or after an outcome is committed | Stage reprocessed from its files, or not repeated |
| After the refresh commit is created, before the branch moves | Repeated safely |
| After a merge is intended, before the branch moves | Merged once |
| After the branch moves, before the checkout is updated | Recognized as merged; checkout updated, or left pending if a new file collides |
| After the merge, before it is recorded | Recognized as merged; no second commit |
| Branch at an unexpected commit | No action; stale base or human decision |

Also: a stale ignored build file cannot make a later candidate pass; planner and checker, and reviewer and challenger, never share a session; two `resume` commands at once, where one is refused; a write from an old epoch, refused; and a usage limit with and without a reset time.

## Demonstration

A script creates a temporary repository and shows, with `status` and `inspect` after each part: (1) a successful run; (2) rejection, replanning and human approval; (3) a kill during implementation and another during the merge, each followed by `resume`; (4) an unrelated base change, then a reviewer prompt change; (5) a candidate that tries to disable a required check; (6) recording a defect. Two executions must produce the same sequence of events, ignoring identifiers and times.

## Exit criteria

- Every scenario and recovery case passes on macOS and Linux in CI, along with formatting and lint checks.
- The whole suite runs without network access or model calls.
- The demonstration works from a clean checkout by following the README, which this milestone adds.
- Every pause and human decision names its reason and next command.
- `inspect` explains why each piece of evidence is valid or stale.
- Attempt durations and stage counts are recorded, and unknown costs are null.
- Deviations from architecture.md are written back into it before 1b starts.
