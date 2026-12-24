# Milestone 1a: complete deterministic workflow

[architecture.md](../architecture.md) defines the behavior, and §N refers to its sections. This brief defines what to build, in what order, and how to show that it works.

## Objective

Take a task from description to local merge with a deterministic mock runtime, and prove that the important failure, dispute and recovery paths behave as specified.

## Scope

The full obligation loop with every stage of §1, trusted snapshots, isolated worktrees, bounded remediation and replanning, base refresh, recovery, and basic recording of decisions and defects.

**Excluded:** real agents and real research; multiple machines, queues and parallel stages; a configurable stage graph; result reuse; GitHub, submodules, Git LFS and Windows. **Later:** `init`, `resume --wait` and manual checks (1b); reports, decision feedback and defect correction (1c); selective review after base movement (Milestone 3).

## User-visible outcome

| Command | Purpose |
|---|---|
| `processfile validate` | Check the process at the target, or the working copy with `--worktree` |
| `processfile run --input task.md` | Start a run and work until it completes, pauses or needs authorization |
| `processfile status [run]` | State, reason, counters, and the exact commands that are valid now |
| `processfile inspect <run>` | Attempts, evidence and its validity, findings, decisions, follow-ups, defects, events |
| `processfile resume <run>` | Continue a run that is paused, or `running` without an owner after a crash |
| `processfile decide <run> <action> --for <id>` | Record a human decision (§4); `--stage` and `--message` as needed |
| `processfile defect add <run> --message text` | Record a defect found after the merge |

`status` and `inspect` accept `--json`. Exit codes: 0 completed or successful, 1 internal error, 2 usage or configuration error, 10 paused, 11 awaiting a human, 12 stopped.

## Technical decisions

- **Crates:** `clap`, `serde`, `serde_json`, `schemars`, `jsonschema`, `rusqlite` with bundled SQLite, a SHA-256 crate, and a maintained YAML crate. `serde_yaml` is deprecated; `serde-saphyr` is the current candidate. Confirm that it rejects duplicate keys.
- **No async runtime** and no Git library. Use threads and the `git` command, with hooks disabled and prompts off.
- **SQLite:** WAL mode, one short transaction per outcome, numbered migrations from the first commit. Create each table of §12 in the increment that first uses it.
- **State directory:** the platform's per-user location, or `PROCESSFILE_HOME`, which tests always set.
- **Fault injection:** a Cargo feature, absent from release builds, aborts the engine at a named point.

## Interfaces

1. **Runtime adapter:** `capabilities()` (resume, structured output, research, usage, cost, read-only mode, limit reset time), `prepare(request)` (command, input files, environment) and `interpret(files)` (outcome, session, output, usage, cost, limit).
2. **Supervisor:** takes an attempt directory; leaves output files, a lock while alive, and an atomic exit record.
3. **Engine:** `Run::next()` returns an attempt to carry out, `ReadTarget`, `Refresh` or `Wait`. `Run::apply(event)` records what happened. Neither performs I/O or reads the clock.
4. **Artifacts:** an envelope (kind, schema version, run, stage, attempt, runtime, model, candidate, base, snapshot, inputs) around one of these bodies: `task`, `plan`, `plan_check`, `implementation_summary`, `test_inventory`, `check_report`, `review`, `challenge`, `arbitration`, `verdict`, `approval`, `merge_result`. Any agent may add `research` and `feedback` entries.

A `plan` holds the problem, acceptance criteria, cited facts with source paths, proposed changes, reuse considered, project rules, risks, test strategy, and assumptions. A `plan_check` reports on **facts** (where each is stored, owned, read and written, and whether the plan is right), **reach** (dependents, interfaces, invalidated assumptions) and **rules** (examples tried, observed and expected results, or why one could not be run).

**Mock runtime.** A hidden mode of the executable, started through the supervisor like any agent. A script maps a stage and attempt number to actions: write, delete, commit, leave files uncommitted, return a given or malformed artifact, exit with a code, report a usage limit, or wait for a file to appear. Research entries are fixed synthetic data. A script that lacks an entry for a requested attempt fails the test.

## Increments

Each is reviewed separately. Outcomes that are not yet handled pause the run and never pass.

| Increment | Contents | Show |
|---|---|---|
| **1a.1** Engine | Obligations, evidence, requests, limits, disputes, verdict and policy, without I/O | In-memory tests of §1, §4, §7, §8 and §10; replay |
| **1a.2** Storage | Database, artifacts (§12), configuration, trusted snapshots, `validate` | State survives a reload; invalid configuration is explained |
| **1a.3** Successful path | Mock runtime, supervisor, clone, worktrees, checks, approval, merge | 1, 2, 27 |
| **1a.4** Rejection and disputes | Remediation, replanning, test integrity, arbitration, decisions | 3 to 22, 29 |
| **1a.5** Recovery | Interruptions, usage limits, ownership, reconciliation | The recovery table |
| **1a.6** Base movement | Refresh, process changes, conflicts, refused merges | 23 to 26 |
| **1a.7** Completion | Defects, diagnostics, README, demonstration | 28, all others again |

## Acceptance scenarios

Each is an automated end-to-end test that runs the real executable against temporary Git repositories.

| # | Scenario | Expected |
|---|---|---|
| 1 | All stages succeed, every path eligible | Merged automatically; the tree equals the validated one |
| 2 | An unclassified path changes | Human approval required |
| 3 | Plan rejected, then corrected; or until the limit | No implementation before acceptance; arbiter can overrule a preference, not a fact |
| 4 | Required check fails, then passes | One repair; a new candidate is validated |
| 5 | Required check fails until its limit; replans reach theirs | Replan; `awaiting_human`, never merged, and another run still proceeds |
| 6 | Required command missing; check times out; advisory check fails | Paused with distinct reasons; the advisory failure does not block |
| 7 | One rejected review, then a pass; the second review omits an open finding | Counter resets, second review is focused; incomplete |
| 8 | Rejected reviews reach the limit | Replan; worktree, candidate and findings preserved |
| 9 | The replan returns the same plan | Implementation stays valid; open findings become a fix request |
| 10 | A person repeats a valid review | Full scope; if findings differ, dependent evidence is stale with the reason; `pre_merge` stays valid |
| 11 | Test deleted, weakened, renamed or disabled | All in the inventory; a missing assessment makes the review incomplete |
| 12 | Malformed review, challenge or arbitration; an omitted finding | Retried, then `paused`; never a pass |
| 13 | Reviewer modifies files; arbiter does | Result discarded; changes saved as evidence, candidate unchanged |
| 14 | Implementer leaves uncommitted files | One follow-up, then incomplete; files preserved |
| 15 | Decision for an old candidate, for the same candidate with changed evidence, or from inside a stage | Refused |
| 16 | Disputed finding, arbiter confirms it, beside a finding nobody disputes | One arbitration, then one fix request with both |
| 17 | Challenger refutes a finding with evidence; dismisses it without | Settled without arbitration; arbitrated |
| 18 | Arbiter cannot tell, and chooses `proceed` | Provisional decision with research attached; work continues; `inspect` shows it; the merge needs a person |
| 19 | Arbiter confirms a defect but recommends proceeding | Still blocking |
| 20 | Arbiter calls lost test coverage harmless; `pre_merge` check fails after a provisional `proceed`; provisional `proceed` on a path in `human_paths` | Fix request; fix request; approval still required |
| 21 | Later review confirms a settled finding with evidence; without; reopens it | Decision stands; challenged again; challenged again |
| 22 | Candidate edits (a) a trusted prompt, (b) a trusted script, (c) dependencies in a shared file, (d) a shared file so that required tests no longer run | (a, b) base versions used; (c) assessed and not rejected; (d) fix request although the check passes; all need human approval |
| 23 | Base moves; the repeated plan check accepts, or rejects | Checks and full review repeat, implementation kept; or replan |
| 24 | Base changes the reviewer prompt or approval policy | The new definition applies and old evidence is stale, with the reason |
| 25 | Base conflicts with the candidate; base moves on every attempt | Implementer resolves it with the new prompt; stops at the refresh limit |
| 26 | Base moves several times while a person decides | Approval no longer merges; one refresh, new approval, no limit used up |
| 27 | Target checked out with unrelated edits; overlapping edits; a colliding ignored file | Merged with edits intact; paused; paused |
| 28 | Defect recorded after the merge | Visible in `inspect` with its run and merge commit |
| 29 | Feedback absent, malformed, or asking to skip a check | Same decisions each time; valid items kept, even from failed attempts |

### Recovery

Kill the engine at each point, then `resume`:

| Point | Expected |
|---|---|
| Agent still running; agent finished meanwhile | The same attempt is awaited; its result is collected once |
| Agent and supervisor both killed after a commit | Survivors stopped; new attempt continues from that commit |
| Before or after an outcome is committed, including arbitration | Processed once from its files; a decision is kept and not made again |
| After the refresh commit is created, before the branch moves | Repeated safely |
| After a merge is intended, before or after the branch moves | Merged exactly once; checkout updated, or left pending on a collision |
| Branch at an unexpected commit | No action; stale base or human decision |

Also: a stale ignored build file cannot make a later candidate pass; no two roles share a session; of two `resume` commands at once, one is refused; a write from an old epoch is refused; and a usage limit pauses with and without a reset time.

## Demonstration

A script shows, in a temporary repository, with `status` and `inspect` after each part: (1) a successful run; (2) rejection, replanning and human approval; (3) a dispute that ends in a provisional decision without waiting for a person; (4) a kill during implementation and another during the merge; (5) a base change; (6) a candidate that tries to disable a required check. Two executions must produce the same sequence of events, ignoring identifiers and times.

## Exit criteria

- Every scenario and recovery case passes in CI on macOS or Linux, with formatting and lint checks and without network access. The other platform is required by the end of 1b.
- The demonstration works from a clean checkout by following a new README.
- Every pause and human decision names its reason and next command, and `inspect` explains the validity of all evidence.
- Deviations are written back into architecture.md before 1b starts.
