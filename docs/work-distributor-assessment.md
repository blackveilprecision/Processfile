# Work Distributor assessment

- **Repository:** <https://github.com/blackveilprecision/work-distributor> (MIT)
- **Revision:** `1733415d8e47768a76d626bc9d59d263d5cf2298` (2026-12-23, version 0.4.90)
- **Method:** read the coordinator, agent and shared source and the design document, and ran the test suite on macOS: 419 passed, 3 skipped as Linux-only, 0 failed. The public CI run for this revision, on Linux, succeeded. The tests use fake agent CLIs, so they verify WD's logic and not the behavior of real agents.

Paths below are relative to WD's `src/`.

## What WD is

A TypeScript program of about 5,300 lines. One coordinator owns a SQLite queue. An agent on each host prepares worktrees, runs turns as detached processes and reports back. A *thread* is one session or command on one branch, and a *turn* is one process of it. WD has no workflow, plan, review loop or merge: its contributor rules assign those to the caller. Its value to us is in execution and recovery.

## Decisions

| Area | Verified behavior and location | Decision and reason |
|---|---|---|
| Queue | Durable rows ordered by priority, then age; the oldest thread that fits nowhere holds a host so that small work cannot starve it (`coord/scheduler.ts:1047-1099`) | **Retain** the semantics in Milestone 2. v0.1 has no queue |
| Ownership | An epoch increases on every placement; events and results with an old epoch are refused (`coord/scheduler.ts:580-588`, `642-646`); starts are claimed with a conditional update (`841-851`) | **Retain now.** It makes late results harmless on one machine or many |
| Machine capability | Labels, runner readiness and a per-repository doctor command decide eligibility, and every refusal has a stated reason (`agent/probe.ts:128-164`, `coord/scheduler.ts:961-1042`) | **Retain** in Milestone 2, including the reasons |
| Concurrency | Optional turn cap; otherwise memory and CPU requests learned from history, with overload pausing (`coord/scheduler.ts:548-577`, `796-814`) | **Modify.** Start with a fixed cap and declared needs; add learned estimates if measurements call for them |
| Runtimes | Claude Code, Codex, pi and shell; each has an argument builder and a result parser (`agent/launch.ts:73-102`, `shared/result.ts`) | **Retain** the narrow adapter shape. **Defer** pi until a project needs it |
| Permissions | Every agent turn bypasses permission checks, reviews included (`agent/launch.ts:74`, `87`); the source calls its credential handling "hygiene, not isolation" (`30-32`) | **Replace.** Read-only stages need enforcement and a check afterwards |
| Detached turns | Output goes to files, and an exit file is written last and atomically, so turns survive an agent restart (`agent/launch.ts:126-137`, `agent/server.ts:167-170`) | **Retain** the design, replacing generated shell with a supervisor process |
| Worktrees | An engine-owned mirror per repository and a worktree per thread (`agent/workspace.ts:43-90`) | **Retain.** It keeps agents away from the user's checkout |
| Uncommitted work | Never pushed; saved to a private ref before a worktree is removed, except caches, untracked files over 50 MB and work inside nested repositories (`agent/workspace.ts:114-166`, `245-287`) | **Retain**, and report what was not saved |
| Integration | The thread branch only fast-forwards, a diverged result is force-pushed beside it, and the default branch is never pushed (`agent/workspace.ts:184-243`) | **Replace** with a conditional local merge. The rule that agents never write the target stays |
| Trusted rules | Push rules are read from the default branch, not from the worktree, and unknown rules fail closed (`agent/recipe.ts:18-31`) | **Retain** and extend to the whole process definition |
| Follow-up turns | Resume the session in the same worktree. A message can also enter a running turn, once per turn; unacknowledged ones become follow-ups (`coord/scheduler.ts:207-243`, `agent/server.ts:76-85`) | **Retain** resume. **Defer** mid-turn delivery to Milestone 2 |
| Usage limits | A limit holds new starts until reset, per Claude account and for one shared Codex login (`coord/scheduler.ts:619-637`, `711-734`). The stopped turn is reported, and its caller must send a message to continue it | **Modify.** Keep detection and holds; Processfile resumes the run itself |
| Lost work | "Never started", "lost" and "no answer" are distinct. A lost turn resumes once on its host; a second loss in a row, or any loss of a run-once job, ends it (`coord/scheduler.ts:329-384`) | **Retain** the distinctions and the bound |
| Progress | Ordered events with a committed byte offset, applied once; long lines are cut and command output is bounded (`agent/tail.ts:47-85`, `182-200`) | **Retain** in Milestone 2. v0.1 reads local files |
| Reports | A report is stored until its caller acknowledges it, with webhook, stream and CLI delivery (`coord/reports.ts`) | **Modify.** Run state replaces per-turn reports; one notification hook may follow |
| Cost | The per-turn cost is the difference in the session's cumulative cost (`coord/scheduler.ts:647-656`). Codex cost is stored as 0 although it is unknown (`shared/result.ts:21-34`) | **Modify.** Unknown must be null, never zero |
| History | Turns keep kind, exit code, commit, cost, peak memory and result (`coord/db.ts:18-32`); `wd usage` explains idle capacity (`coord/usage.ts`) | **Retain** the fields, tied to runs and stages |
| Verdicts | One JSON schema is given to both CLIs; the answer must match it and name the commit reviewed (`shared/verdict.ts`) | **Retain** the pattern for every structured stage. Its two-value verdict is too coarse for us |
| Installation | Single binaries for macOS and Linux, checksums, a Homebrew formula, service installers, and host-by-host update with a way back (`cli/install.ts`, `agent/update.ts`) | **Retain** the approach when workers exist |
| Operations | Drain, reserve, off-hours, freeze, per-repository pause and an off-host database copy (`coord/scheduler.ts:294-327`, `coord/backup.ts`) | **Retain** drain, pause and backup in Milestone 2. **Drop** the rest unless parity use shows a need |
| Agent defaults | Built-in prompt text, compaction size, subagent model and workflow mode (`agent/launch.ts:33-89`) | **Drop** from code. These belong in version-controlled prompts and configuration |

## Lessons

1. **Exactly one authority for state.** WD's single database writer and its transactional turn end remove a class of partial failures.
2. **"No answer" is not "gone".** A process query that fails proves nothing. WD keeps the last known state and reports the blindness.
3. **Write the result down before announcing it.** A turn's end is stored on disk and resent, never recomputed (`agent/tail.ts:293-325`).
4. **Stopping an agent is harder than killing its process group.** Claude Code starts commands in groups of their own, so the process tree must be read first (`agent/launch.ts:228-240`, `380-399`).
5. **Fake CLIs make rare failures testable.** Our mock runtime extends the idea.
6. **Put policy apart from input and output.** Placement, recovery, accounts and reporting share one 1,200-line file.
7. **Version the schema and protocol explicitly.** Columns are added by attempting `ALTER TABLE` and ignoring errors (`coord/db.ts:84-99`), and version comparisons are spread through the scheduler.
8. **Size targets drift.** The documented target of about 2,800 lines has nearly doubled. Expect the same.

## Migration

- In v0.1 the two run side by side. They share no database or history, and Processfile does not call WD.
- Milestone 2 starts with a choice: dispatch stage attempts through WD's existing API, or build a worker. The first is quicker, but WD would need to return artifacts and accept arbitrary output schemas. Decide after 1c.
- Work moves one repository at a time and can move back. WD is retired only after parity has been demonstrated.

## Parity requirements

Before WD can be retired, Processfile must demonstrate:

1. A durable queue across machines with priority, no starvation, and a reason for every wait.
2. Capability matching and per-machine limits, including memory-heavy builds.
3. Recovery from a restarted coordinator, a restarted worker, a sleeping or lost machine and a lost reply, without duplicate effects.
4. Follow-up turns that resume the session and worktree.
5. Usage-limit holds per account, with automatic resumption.
6. No lost commits or uncommitted work on any cleanup path.
7. Agent sessions and plain commands on macOS and Linux, with progress, history and cost.
8. Install, update, rollback and database backup.

## Unverified

- **Real usage limits.** The source says its Codex limit detection was never checked against a real limit (`agent/tail.ts:157-159`). Claude detection was tested only with fakes here.
- **Linux process control.** systemd limits and memory kills were not exercised by us, only by WD's CI.
- **Real multi-machine operation, installers and updates** were read, not run.
- **Documentation accuracy.** It says report messages are cut at 4,000 characters, but the code uses 16,000 (`shared/types.ts:17`). We follow the code.
- **The parity list** is our proposal and needs confirmation from actual use.
