# Workflow flexibility before distributed execution

The [architecture](architecture.md) remains authoritative for version 1. This assessment changes no syntax, behavior or permissions.

## Owner-approved direction

**Processfile should enforce the guarantees of a development process independently of the particular workflow used to satisfy them.**

- **Workflow** describes how to produce evidence. Future repository definitions could specify typed stages, roles, dependencies, branches, parallel work and bounded correction loops. Validate definitions before dispatch and reassess eligibility against the actual candidate. A lighter workflow cannot waive applicable requirements.
- **Policy and engine** determine [obligations and acceptable evidence](architecture.md#1-central-idea-obligations-and-evidence). Preserve trusted definitions, [independent review](architecture.md#7-review-tests-and-verdict), [required checks](architecture.md#9-validation), invalidation on changed inputs, [exact approval scope and owner-only decisions](architecture.md#10-approval), [isolation and retention](architecture.md#6-workspaces), bounded retries and [durable recovery](architecture.md#12-persistence-and-recovery). Neither graph completion nor worker success authorizes a [merge](architecture.md#11-base-movement-and-merge).
- **Execution** schedules and supervises attempts and returns typed results and retained work. The engine decides stage order, evidence acceptance and authorization.

## Version 1 choices and limits

[Project tests](../tests/reference_39.rs) verify resolution, defaults and validation of [Processfile.yaml](../examples/reference/Processfile.yaml). [Machine settings tests](../tests/reference_40.rs) cover parsing [settings.yaml](../examples/reference/settings.yaml), matching grants and writable locations.

| Configurable choice | Fixed behavior |
|---|---|
| Role runtime, model through the runtime, prompt and timeout | [Configuration](../src/config.rs) accepts exactly planner, plan checker, implementer, reviewer, challenger and arbiter. |
| Named commands, timeout, required or advisory status, trusted and shared files | Only `post_implementation` and `pre_merge` are available, separately or together. YAML order schedules nothing. |
| Test paths or content and blocking severity | The engine determines review scope, challenges, arbitration and verdict. |
| Correction, retry, replan, refresh and attempt limits | The engine classifies failures and applies [recovery rules](architecture.md#4-states-and-outcomes). |
| Repository approval paths | Paths alone cannot guarantee automatic approval. |
| Owner settings for writable places and grants by repository, target, delegate, action and permitted reasons | Repositories cannot grant authority. The engine checks the current grant against the entire approval wait at recording. |

A project can require a packaging command. It cannot add a packaging specialist with a separate verdict, route failures to that role or join concurrent reviews.

## Assumptions that could constrain dispatch

Local facts come from the [engine](../src/engine.rs), [executor](../src/executor.rs) and [store](../src/store.rs). The [Work Distributor (WD) assessment](work-distributor-assessment.md) documents WD behavior. Native risks are hypothetical. Neither route was exercised here.

| Assumption | Local behavior | WD risk | Native design risk | Avoidance on both routes |
|---|---|---|---|---|
| Six roles | Roles are fixed. | WD has no workflow, but its two-value verdict is too narrow. | Hard-coded role handlers | Treat role names as labels. Supply runtime, prompt, timeout and output schema separately. |
| Fixed sequence | The engine scans twelve stages in [Stage::ORDER](../src/model.rs) for the first unmet applicable obligation. | Chaining follow-up turns | Embedding a stage pipeline | Return control after each attempt. |
| One commit per attempt | The engine commits files in `work`. [Artifacts](../src/artifact.rs) can retain several other commits. | Thread branches fast-forward and verdicts name a reviewed commit. | Requiring a new head | Treat the reviewed commit as input. Return zero or more retained Git objects separately from any new candidate. |
| One process per attempt | A check stage can run several commands. | A turn is one process. | Mapping each command to an attempt | Supervise checks and restore workspaces inside one job, or durably collect multiple jobs into one result. |
| Arrival determines order | One attempt runs at a time per run. | Following report order | Taking the first reply | Match run, attempt, request and input digests. |
| Attempt identifies worker | `Work` names no worker. The epoch identifies the engine owner. | Binding placement epochs to attempts is unproven. | Replacement replies could collide. | Identify placements separately and resolve ownership and termination before retry. |
| Checks are independent | Checks run serially in name order and can see ignored output from earlier passes. | Reusing a thread workspace | Splitting dependent commands | Preserve serial semantics. Establish independence and isolation before considering overlap. |

## Proposed probes for both routes

Use identical disposable fixtures and faults within the [acceptance scenarios](milestones/2-distributed-execution.md#acceptance-scenarios). The following exchange illustrates a possibility without defining a schema or comparison contract.

A request could identify run, attempt, stage, request answered, input digests, base and any candidate. A reply could echo that identity and report how execution ended, the typed result if complete, executions, logs, retained work, flags and usage (null if unknown).

- **Review without a commit (S3).** Return findings and test assessments bound to the examined candidate without creating a commit. For implementation, verify the candidate and retained work.
- **Repeated stage (S4–S7, S9).** Give each attempt a new number. Delay the earlier reply, lose the worker before delivery, restart after delivery before acknowledgment and switch back mid-task. Recover recorded replies without rerunning work or duplicating decisions. Silence proves neither success nor termination.
- **Independent checks (S1, S11, S20).** Simulate A then B and B then A for isolated checks on identical inputs. Collect statuses by name into one `Test` or `PreMerge` result as today. Accepting individual completions would change engine behavior.

### Why obligations stay open

See the local [workflow](../tests/workflow.rs) and [store](../tests/store.rs) tests.

| Case | Demonstrated locally | Probe |
|---|---|---|
| Skipped check | Only `Passed` satisfies a required check. Missing results and `NoResult` stay unresolved during repairs. Advisory checks neither block nor substitute. See `failure_is_repaired_while_another_check_stays_unresolved`. | Fail a check (S11) or remove a prerequisite (S19). Preserve the gate. |
| Partial return | Incomplete attempts provide no result evidence. Completed output must match its event (`output_must_belong_to_its_event`). | Verify artifacts by digest and commits by identity. Reject text alone or missing bytes (S3, S23). |
| Stale evidence | Changed input digests or newer requests invalidate reviews. The engine keeps superseded reviews as history (`outcome_of_outdated_work_is_kept_but_decides_nothing`). In [src/engine.rs](../src/engine.rs), `finish` collects flags before calling `is_current`, so `approval_reasons` includes flags even from superseded work. | Reject obsolete replies after ownership or request changes (S5). Block stale approval after a candidate change or grant withdrawal before recording (S11). Trace the base through nested checks and refresh stale evidence (S20). |
| Duplicate delivery | Identical redelivery has one effect. The engine accepts one end per attempt. The store rejects conflicting identifier reuse (`repeated_delivery_is_recognized_and_changes_nothing`). | Replay across acknowledgment loss and restart (S4, S7). Verify one attributed delegate decision and resumption (S10). |

In **2.2**, exercise S3–S9, S22 and S23. WD agent turns bypass permission checks. Probe isolation on each platform (S8), including hidden secrets, state, other runs and unauthorized writes. Repeat rollback (S9) in 2.6.

- **S22 (also 2.4).** Queue or reroute work when combined disk demand exceeds capacity. Waiting supplies no result. Reserve recovery space, measure actual cleanup and preserve active work and evidence.
- **S23 (also 2.5).** Exhaust disk during completion. Only valid, atomically published durable records count. Recover or report loss without duplicate work or blocking unrelated jobs.

S1 measures mock overlap between review and checks in 2.1 and actual overlap in 2.3, requiring fresh review and passing required checks on the final candidate and base. S10–S11 cover delegated review and safeguards in 2.3. S19–S20 cover validation in 2.5.

## Assessment outcome before 2.2

From inspection, both routes appear compatible with the current limit of one active attempt per run. WD leaves sequencing to its caller. Artifact return, schema support, branch coupling, isolation and placement identity remain unproven. Native dispatch could avoid these constraints by design, but has no implementation here.

The lead should resolve check grouping, replacement identity and independent check completion. Concurrent checks or reviews require separate architecture decisions and owner approval. No route is selected. Independent review and approval belong to [#38](https://github.com/blackveilprecision/Processfile/issues/38). Record implications in [#11](https://github.com/blackveilprecision/Processfile/issues/11) before settling the contract. [Prior research](https://github.com/blackveilprecision/Processfile/issues/11#issuecomment-8129123202) was not reverified here.

## Later milestones (proposed)

Keep [#37](https://github.com/blackveilprecision/Processfile/issues/37) independent. In milestone 2 compare both routes against one contract and retain WD through parity assessment. In 3 evaluate validation dependencies and safe evidence reuse. In 4 evaluate typed stages, reusable pinned workflows, policy inheritance and static validation. Before any migration demonstrate version 1 behavioral equivalence with regression tests. In 5 compare workflow versions on matched tasks. In 6 consider reversible improvements based on those measurements.
