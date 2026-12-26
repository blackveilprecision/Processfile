# Scope of milestone 1b, reconciled

2026-12-25. The scope of [1b](1b-real-agents.md) is frozen, and the first real task comes before completeness. This document says what became of every requirement that was still open in the issues #9, #10, #19 and #21 to #26, and what we use instead of building it. It replaces the sequence, and the parts of the design named here, in the [isolation research](../isolation-research.md).

**Classes.** **A** before the first real task. **B** before 1b is complete. **C** 1c, after experience. **D** later milestone. **E** dropped, or replaced by something simpler.

## 1. Result

| | |
|---|---|
| **Stays essential** | Clones as workspaces, candidates by the engine, a boundary around agents and checks, a person approves every real merge, one new session per attempt, checks and evidence as in 1a |
| **Simpler** | Copying of Git packs → `git fetch`. Marked processes and an `unsafe` module on macOS → the process tree from `ps`. Four kinds of failure → "usage limit" and "anything else". `init` → an example to copy. `doctor` → a check when a run starts |
| **Later** | Continuing a cut-off turn in its session (B). Accounts of lost changes, manual checks, waiting for a reset, selected resources, finding missing permissions by trying (C) |
| **Dropped** | Four ecosystems as an acceptance criterion, a service per compiler cache, waiting for an empty namespace, published schemas with a comparison test, planted resources tested for every CLI version |
| **New dependency** | One: `schemars` |

After the review of 1b.2a, **two increments** (§4) come before the first real task. Before, there were five.

## 2. Requirements

**#21, Trusted Local.** 1b.2a (clones, candidates, retention) and #26 are approved.

| Requirement | Class | Decision |
|---|---|---|
| Boundary around agents and checks; without it nothing starts | A | The rules of the prototype, about 100 lines |
| Keys, other runs and state hidden; variables that look like secrets not passed on; a CLI's login only for that CLI | A | As in the prototype |
| No agent writes to the login keychain of macOS | A | The boundary refuses it already |
| Reviewers may write in `check` | A | In 1a, a change there makes the attempt incomplete. Real reviewers build reproductions |
| More places to write, set on the machine | A | One list in one file. One of our own CLIs needs it |
| Every real merge needs a person | A | |
| Processes ended after a normal end, timeout and cancellation | A | Linux: the kernel, through `bwrap`. macOS: all descendants that `ps` shows, not only the command's group, because Claude Code starts its commands in groups of their own |
| No process is stopped if the start of the computer cannot be identified | A | A small correction: the run pauses |
| Build output stays in the workspace | A | Set Cargo's build directory instead of only removing the variable: on our machine, a configuration file moves it |
| Regression tests of the boundary | A | About ten situations that matter, not all 60 |
| Aliases of the shell hidden from agents | A | In the prototype. One cost a real turn two minutes |
| All scenarios of 1a with the boundary | B | Before the first task, the existing tests pass, and the end-to-end tests run within it |
| Copying the packs of the target's history | E | §3. The guarantee stays: the whole history, nothing of another run |
| Marked processes, `unsafe` module, identity against other sandboxes, waiting for an empty namespace | E | A process on macOS that detaches itself unseen can survive, within the boundary. If that happens in practice, 1c reconsiders it |
| Builds in four ecosystems | E | Only what our projects use. Two of them passed (§5) |
| A service per compiler cache | E | Only sccache needed it, and we use another one, which worked |
| Settings for hidden places and variables to keep | C | |

**#22, adapters**

| Requirement | Class | Decision |
|---|---|---|
| Both CLIs through the path of the mock; prompt not in arguments; result read completely | A | |
| Schemas from the types that read the answers | A | `schemars`. Generated at run time, so there is nothing to compare |
| Every attempt is a new session, which is recorded | A | Then no two roles can share one |
| A usage limit pauses at once. Any other failure that is not understood pauses too, and says where its output is | A | |
| `model`, version, usage, duration and the CLI's estimate of cost recorded; unknown is never zero | A | |
| Hooks, servers, skills, instructions and memories of the user off; research tools explicitly on or off | A | The switches found in 1b.1, tested once with the CLI versions in use |
| Login: the stored one, or the token of `claude setup-token`. No key that is paid for by use | A | Before the first turn, each CLI's own status command says which login is used. If it is paid for by use, nothing starts. This also covers that `claude -p` is announced to ignore the subscription by default one day |
| Fake CLIs | A | Small scripts: success, malformed output, limit, unknown error. Others when one was seen |
| One real turn of each CLI is read correctly | A | As a part of a complete run of the small example |
| Kinds of failure told apart, starts and turns counted separately | B | Those that occurred |
| Selected resources in the machine settings | C | The prompt can contain text already |
| `doctor`, and finding refused places by trying | C | What it would check is checked when a run starts. The message of a refused tool names the place |
| Planted resources for every CLI version; schemas published | E | `experiments/clis.py` does the first by hand |

**#23, prompts**

| Requirement | Class | Decision |
|---|---|---|
| Instruction by the engine, prompt of the project, files with evidence, all stored | A | |
| Material marked as such; the role comes first; nothing published unless the task says so | A | |
| Lost validation, and what an experiment proves, defined in the prompts | A | Both were real mistakes. The engine marks a cited check that does not exist already |
| Six prompts to copy, in `examples/` | A | |
| All six roles in one run with fake CLIs | A | |
| Reproductions kept for the next participant | A | They are kept already. The next one is told where |
| A test that compares what a stage is given with what is demanded | B | |
| The reviewer accounts for every reported loss | C | The losses are shown to the reviewer already |
| `init` | C | |
| One real turn of each role | E | The first task and the acceptance show it |

**#24, interruption**

| Requirement | Class | Decision |
|---|---|---|
| After an interruption, a new attempt continues from the files | A | Exists since 1a |
| An interrupted turn continues in its session | B | Both CLIs can. An exit criterion |
| Whether a crash uses up a retry | B | |
| Diagnostics: CLI version, kind of failure | B | |
| `resume --wait` | C | The reset time is shown, and `resume` works afterwards |
| `test` for manual checks | C | |

**#25** stays (B), except its first task, which is now an issue of its own ([#27](https://github.com/blackveilprecision/Processfile/issues/27), A). **#19** and the points in **#10** are C, and block nothing.

## 3. Existing tools

| Area | Decision | Why |
|---|---|---|
| **Workspaces** | `git init` and `git fetch`, instead of our copying of packs | Measured in four of our repositories, up to 2,000 commits and 55 MB: at most 0.9 s for a complete history, usually 0.05 s. Git transfers exactly this history, so the second repository for packs goes away. It took minutes with 353,000 commits: a reason to look again when such a project is used, first at `git clone --no-hardlinks` (0.08 s for the 55 MB) |
| **Other Git work** | The `git` program, as now | `gix` 0.91 and `git2` 0.22 are maintained, but we would replace tested code. Transactions of references, `merge-tree` and conditional updates come from Git already |
| **Boundary** | `sandbox-exec` and `bwrap` | [Compared in 1b.1](../isolation-research.md#3-existing-tools). The CLIs' own sandboxes do not cover checks, and differ |
| **Processes** | Standard library, `ps`, `bwrap` | `process-wrap` 11.1 handles groups, which we have, and does not find what leaves them |
| **Runtimes** | `claude -p` and `codex exec` with their JSON output and schemas | The official SDKs are for Python and TypeScript, need that language, and start the same programs. Neither page lists one for Rust. Unofficial crates follow single CLI versions, and we read about five kinds of events |
| **Schemas** | `schemars` 1.2 | Maintained, MIT. `serde` keeps deciding whether an answer is valid, so `jsonschema` is not needed |
| **Login, retries within a turn, limits** | The CLIs | They do all three, and report it |
| **Storage, locks, migrations, diagnostics, times** | What exists | SQLite, locks of the standard library, `tempfile`. Events have times, and executions durations. Only usage is missing |
| **Tests** | Keep the current checks | See [Testing Processfile itself](#testing-processfile-itself) for measurements and optional tools |
| **Our other projects** | Lessons, no code | Work Distributor's adapters show the arguments and events of both CLIs. Its code is TypeScript. Our collection of reusable functions has nothing for this |

**Not built, therefore:** management of Git packs, an `unsafe` module and its tests, handling of compiler caches, a trial of permissions, `doctor`, `init`, settings for resources, a framework for fake CLIs, a scheduler for limits.

### Testing Processfile itself

Evidence through `e3030e4`. These choices concern our Rust development only. Managed projects choose their own commands. Nothing here changes 1b, conditions the first task or adds a required check.

[check.sh](../../scripts/check.sh) runs formatting, Clippy in two feature configurations, all-feature tests, two concurrent demos with matching event logs and the word budget. The script needs invoking. What the tests establish differs:

- **Examples and regressions.** A negative case rejects an unsupported ruling. A regression reproduces a known failure, such as a repeated retry granting extra attempts (`tests/store.rs`). `Sim`, `Mirror` and the CLI project helpers in `tests/common` exercise the engine, storage and real repositories.
- **Generated properties.** [random.rs](../../tests/random.rs) already runs 6,000 repeatable seeds with an independent `World`, disturbed deliveries, varying limits, replay and minimum counts for rare events. [#8](https://github.com/blackveilprecision/Processfile/issues/8) records a 40,000-run trial that exposed five failures in the model itself. Keep explicit examples as an independent check.
- **Fault injection.** The `faults` feature kills the program at named or numbered points. Recovery and refresh tests resume and compare outcomes. The isolation probes in `experiments/` run separately.
- **Mutation.** Deliberately changing an implementation rule tests whether the suite notices. [#5](https://github.com/blackveilprecision/Processfile/issues/5) records 51 + 30 breakages, [#6](https://github.com/blackveilprecision/Processfile/issues/6) 48 + 43, [#7](https://github.com/blackveilprecision/Processfile/issues/7) 44 + 35 and #8 another 36 (including #16 and #17). These are 287 trials across revisions, not a score. Of #6's first 48, nine initially escaped, leading to five new tests and two strengthened ones. In #7, follow-up exposed a missing Git diagnostic and one change had no effect. [#17](https://github.com/blackveilprecision/Processfile/issues/17) left extra file scanning undetected.

**How these rounds were done.** The session records settle it: an agent chose every breakage and wrote it as an exact replacement of text into a temporary Python script. The script copied the project, applied one replacement at a time, ran the test file named for it with up to four workers and restored the source. No recorded session ran cargo-mutants, although it was installed. #2 to #4 had such rounds too (32, 28 and 42 entries), which no issue mentions. For #21 we found none before the reviews of `e4cda73`. Some entries did not compile, no longer matched the source or ran into the time limit, and had to be repaired by hand.

| Tool | Recommendation | Benefit and cost |
|---|---|---|
| [cargo-mutants](https://mutants.rs/) (established CLI, MIT) | **Preferred for routine mutations, on demand** | Measured below. It chooses, applies, tests and restores by itself. Costs a build per mutation and the review of survivors. Omissions, order and faults involving Git, processes or storage still need custom breakages |
| [Proptest](https://github.com/proptest-rs/proptest) (established, MIT or Apache-2.0) | Investigate after 1b | Shrinking and failure persistence could save agent time reducing long traces. Adds strategies, compilation, cases and reruns during shrinking. |
| [proptest-state-machine](https://docs.rs/proptest-state-machine/) (younger 0.x, MIT or Apache-2.0) | Investigate after 1b | Can generate and shrink legal transitions if plain vectors produce too many invalid traces. Costs an adapter and precondition maintenance. Keep the independent model and deliberate invalid deliveries. |
| [cargo-nextest](https://nexte.st/) (established CLI, MIT or Apache-2.0) | Retain existing implementation | Linux trial, 302 tests in 169 s, one taking 112 s. No demonstrated agent savings or new coverage from changing runners. |
| [Insta](https://insta.rs/) (established, Apache-2.0) | Retain existing implementation | One exact `stored-v8.json` comparison with opt-in rewrite, event comparison and focused JSON assertions are cheap. Snapshot review and redactions add upkeep. Revisit if many stable report fixtures need manual diffs or formatting regressions escape. |

**Mutation trial, 2026-12-25.** cargo-mutants 27.1.0, macOS, in a disposable clone of `e3030e4` with warm compiler caches and one worker:

```sh
cargo mutants --list --diff -f src/policy.rs --re overrules
cargo mutants -f src/policy.rs --re overrules --all-features --jobs 1 --caught --unviable -- --test workflow
cargo mutants -f src/policy.rs -f src/engine.rs --re 'overrules|\|= with &= in Run::apply' \
  --all-features --jobs 1 --caught --unviable -C=--test=workflow
```

| Mutation | Result | Noticed by |
|---|---|---|
| `overrules` always true | Caught | `arbiter_cannot_waive_facts_requirements_or_assumptions` and four others |
| `overrules` always false | Caught | `arbiter_overrules_a_preference_provisionally`, `arbiter_refutes_a_plan_objection` |
| `==` → `!=` in `overrules` | Caught | `arbiter_overrules_a_preference_provisionally`, `arbiter_cannot_waive_facts_requirements_or_assumptions` |
| `\|=` → `&=` in `Run::apply`: a refresh may forget that a real runtime took part | Caught | `whatever_real_agents_had_a_part_in_needs_approval` |

Four attempted, four caught, none missed or unviable. So there is no gap to close here, but the tests that should notice the first three were named beforehand, and four mutations say nothing about the rest.

| | Selection after `--` (3 mutations) | Selection with `-C` (4 mutations) |
|---|---|---|
| Baseline, build + test | 32.6 + 1.5 s | 22.2 + 1.4 s |
| Each mutation, build + test | 6 to 25 + 1.5 s | 3 to 16 + 1.5 s |
| Total, elapsed and processor | 84 s, 437 s | 69 s, 267 s |
| Largest single process | 2.0 GB | 2.0 GB |

Building is the cost, not testing. After `--`, the selection only applies to the tests, and every test file is built for each mutation. `-C=--test=workflow` applies it to the build as well. The second run also found warmer caches, so the difference is not all due to that.

- **Filters.** `--re` selects a function. [`--in-diff`](https://mutants.rs/print.html) works on real changes: 147 of 1,955 mutations for `e4cda73`, of which 4 of 511 in `engine.rs` and 2 of 91 in `config.rs`. It includes the constant results of every function that was touched, but operators only on changed lines and right next to them. With only the first arm of `overrules` changed, `==` two lines below was missing. So use it for larger changes, and `--re` for the whole of a small function. The diff has to match the source exactly.
- **What it could have done before.** The surviving scripts contain 329 different edits, and the text of 224 still exists. For 13 of them, cargo-mutants offers the identical edit, for 111 another one in the same lines (often stronger, such as an inverted condition instead of one that is always false), for 98 only a constant result of the whole function, and for 2 nothing. So up to about half of the edits were routine. In `engine.rs` it was 48 of 70, and in `executor.rs`, `supervisor.rs`, `workspace.rs` and `merge.rs`, which deal with processes and Git, 38 of 90. The rounds about rules of the engine (#2, and the second of #5) fit best, those of #6 worst.
- **What still needs a custom breakage.** A step left out or moved, such as recording an intention before the target moves, or the order of references in one Git transaction. An error that is swallowed. The wrong commit as a parent. Weaker arguments for Git, file locks, triggers in the database, and crashes.
- **Effort.** *Measured:* 208 messages of agents that wrote, repaired, ran or read these scripts produced 257,000 tokens, 9 % of all output until then. Many of them did other work as well, so this is an upper limit. *Estimated, not measured:* where the tool fits, it saves most of the writing and all of the repairing, perhaps a quarter to a half of a round. Choosing and judging survivors remain.
- **Limits.** One selection of tests applies to all mutations of a call. Mutations of code that is only tested through real processes need `recovery` or `refresh`, which take minutes on macOS. The trial included no such code, nothing on Linux and no mutation that survived; the next one did.

**The code of #21, 2026-12-25.** After the reviews of `e4cda73`, all mutations of `boundary.rs`, and those of `supervisor.rs` without the search for processes on macOS (18, some of which could send a signal to somebody else's processes) and one that invents a record. On Linux, in disposable clones; the code for macOS there.

| | Run | Noticed | Do not compile | Missed | Real gaps |
|---|---|---|---|---|---|
| `boundary.rs`, against `boundary` | 56 | 54 | 0 | 2 | 2 |
| `supervisor.rs`, against the unit tests, `boundary`, `end_to_end` and `recovery` | 122 | 88 | 16 | 18 | 5 |

No mistake in the code was found, but seven things that no test would have noticed: settings, a log or a record of processes that cannot be read and are taken for missing; a computer whose restart cannot be told; a command that could not start and is taken for one that has ended; no patience with processes that are about to end; and settings behind a link. Each has a test now, which was tried against the same mutation. Of the other 13, twelve change nothing that matters (how often to look, `>` or `>=`, cases that are judged the same later). One would no longer wait for the rest of a log, which the log then says; it stays without a test.

The first file took 9 minutes with three clones, the second an hour with two. What we learned: a clone needs new time stamps (`touch`), or Cargo reuses a program from before; the baseline shows that. Tests of processes overload a computer if several clones run them at once, so `RUST_TEST_THREADS` has to be limited. Reviewers found what mutations cannot: rules that were missing altogether.

[.cargo/mutants.toml](../../.cargo/mutants.toml) has the settings that are always needed. Tests of the boundary need `--in-place` in a disposable clone, because a copy in a temporary directory would be writable. Always use it: on file systems with copy-on-write, version 27.1.0 makes copies of which no file is executable. The fake CLIs of the tests were then passed over, and the real ones answered. Now the tests make them executable, and nothing that a test starts has a login.

**Recommendation.** For routine mutations of our own code, use cargo-mutants before writing a script or changing the source by hand. List first, pick the few that matter, name the test file with `-C`, and work in a disposable clone. Write custom breakages only for what it cannot express. Rerun a plausible survivor against broader tests, then tell apart a missing assertion, a test that was not selected, equivalent behavior and irrelevant cost. Keep a focused regression for a real gap. It stays optional: no score, no gate, no dependency, no further step in the process.

**Two experiments to consider after 1b.** For a hard-to-reduce failure, generate short action lists around approval, base movement, a failed recheck, stale delivery and retry. Shrink actions, not seed numbers. Compare shortest reproductions and reduction effort against seeded replay. Require current candidate, base, policy and evidence for approval, passing required checks despite provisional findings, identical replay decisions, no duplicate completion and bounded retries and reconciliations per granted allowance. Retain real crash tests for external effects.

For slow feedback, time setup, Git operations and restart per crash point before splitting tests. The recovery sweep already uses eight workers and refresh sweeps six. Check contention and preserve every point and outcome. The 112 s were `conflict_that_is_killed_at_any_point_is_resolved_once`, and 96 s `refresh_that_is_killed_at_any_point_happens_once`, both in `refresh`.

## 4. Path to the first real task

| | Contents | Issue |
|---|---|---|
| **1b.2** | The rest of the As of #21, in one increment | #21 |
| **1b.3** | Adapters and prompts together, ending with one complete run of the greeting example by real agents | #22, #23 |
| **1b.4** | **The first real task**, started by hand, with a configuration written by hand | #27 |
| **1b.5** | What it showed, then the Bs | #24 |
| **1b.6** | Acceptance by an agent that did not build Processfile, on another task | #25 |

The first real task can begin when 1b.3 is reviewed. Nothing else has to be ready.

**What is recorded:** `inspect --json` already contains times, durations, attempts, findings, rulings, decisions, replans and feedback, and gets usage in 1b.3. Interventions outside of Processfile, workarounds, what was reused and whether the result satisfies the task are written down by hand in the issue. No other tool is built for it.

## 5. The first task

**Decided** on 2026-12-25: `processfile report <run>`, on Linux. It only reads, and shows only what the engine and the adapters have recorded already. No dashboards, reports over several runs, new measurements, dependencies or reporting framework. Its acceptance criteria are in [#27](https://github.com/blackveilprecision/Processfile/issues/27). The rest of this section is how it was chosen.

**Tried:** Processfile (Rust) and a TypeScript project build and test within the prototype of the boundary, on macOS and Linux, with the caches and compiler cache that are there. Processfile's unit and end-to-end tests passed. The tests of the other project start agents themselves and take longer than the 100 s we gave them; on Linux, five failed, and we did not examine why. It is not a candidate.

| Candidate | For | Against |
|---|---|---|
| **`processfile report <run>`**: time, waiting, attempts, usage, findings and decisions of one run, from what is stored (recommended) | We need it for 1b.5. Only reads, so an error costs little. It can be tried on the very run that made it. Public | Processfile works on itself. The program that runs is a copy built before |
| The tree that `inspect` compares with is kept (#19) | Small, with clear criteria and a real risk of regression | Little use now |
| A small correction in a project that the owner uses every day | The most honest evidence | The owner has to choose it. Its details stay private |

The first task runs on Linux if it is about Processfile: on macOS, no boundary can be started within another, so its own tests of the boundary would fail there.

### Using the task brief and report

Before implementation, write the owner's agreed criteria in the task brief as observable outcomes. Where useful, include an ordinary example, an edge or failure case and behavior to preserve. For example, if the owner chooses the report and wants attempt counts, one successful attempt counts as one, a failed attempt followed by success counts as two, and the existing `inspect` history stays unchanged. Use only examples implied by the chosen task.

Keep the original wording as the reference for planning, implementation, review and any arbitration. If a plan, test or ruling narrows a criterion, flag the difference in the existing review or decision record. Keep any agreed clarification alongside the original.

After the approved merge, the operator uses the merged software to check each criterion against the original expectation. For the report example, count attempts in the stored history independently of the new report. Record actual results and gaps in [#27's report](https://github.com/blackveilprecision/Processfile/issues/27#first-task-report). If no merge occurred, mark merged behavior unverified. This guidance adds no stage or gate.

## 6. Known costs of this reduction

- On macOS, a process that detaches itself unseen, or outlives a killed supervisor in a group of its own, is not found. It cannot write outside of the boundary, but could disturb a later stage of the same run. Checks are compared with the commit before and after, so a lasting change does not go unnoticed.
- A tool that needs an unusual place to write fails until the place is added by hand.
- An interrupted turn costs its usage again if its session cannot be continued.
- Only the CLI versions in use are tested.

## After 1b — considerations only

These are questions for later, outside the frozen scope. The possible milestone indicates where an experiment might fit if the observations warrant it. None is scheduled or required.

| Problem and idea | What exists | When to investigate | Smallest experiment and tools | Possible fit |
|---|---|---|---|---|
| Visible examples can encourage narrow fixes. Try independently authored, withheld tests. | Owner criteria and post-merge use | Checks pass but an agreed case fails | Derive two cases from one original brief before reading the patch. Keep them outside the working copy until replay with the project's test runner. | 1c |
| Tests may miss plausible regressions. Try targeted mutation testing. | Project checks and review of changed tests | A small logic error survives a green suite | Run `cargo-mutants` locally on one changed Rust function. Inspect meaningful survivors and elapsed time. | 3 |
| Review may omit a defect. Try an independent review. | Challenge examines reported findings | Acceptance or a later defect exposes an omission | Review one archived Git diff against its brief without the findings, then compare with the stored review for additional confirmed defects. | 5 |
| Author or incumbent labels may sway arbitration. Try blind arbitration. | Separate arbiter and recorded rulings | Decisions repeatedly favor one side despite contrary observations | Replay one archived dispute with neutral labels and the same evidence. Compare the reasoning and outcome with the original ruling and observed behavior. | 5 |
| Repeated judgments consume turns. Try a deterministic check. | Feedback and suggested checks in artifacts | The same factual question recurs with consistent answers | Replay one proposed rule on positive and negative cases from `inspect --json` with a short local script. Count wrong calls. | 1c |
| Dependency changes can leave stale evidence or cause unnecessary reruns. | Input digests, evidence invalidation and full validation | Repeated checks dominate time or a dependent change was missed | Use `git diff` and existing dependency metadata to predict which results go stale on past changes. Compare with full runs and record misses. | 3 |
| A cheap review may miss costly defects. Compare effectiveness with cost. | Findings, rulings, defects, durations and usage | Stages are expensive or defects escape | For a few runs, pair confirmed catches and escapes with stage time and reported usage using `inspect --json` and acceptance notes. Leave unknowns explicit. | 1c |
| Test scheduling may slow feedback. Revisit `cargo-nextest`. | Cargo tests and the timing trial in §3 | Measurements show time spread across runnable tests instead of one dominant test | Time the same suite with `cargo test` and `cargo nextest run` on the same machine and revision with comparable caches. Check equivalent coverage. | 3 |
