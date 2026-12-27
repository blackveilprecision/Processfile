# Milestone 2: distributed execution and WD parity

**Planning only.** Outside the facts below, the work is proposed. This brief approves no transport, architecture, permission or behaviour change. Work Distributor (WD) stays in service. No real work moves during planning or comparison.

The [goal](../vision.md#milestones) is to maximize verified throughput within available capacity. Independent work proceeds wherever eligible resources are free, even while another run awaits a person. A queue at full utilization can be healthy.

Revisit [#11](https://github.com/blackveilprecision/Processfile/issues/11) and this brief if the open overnight exercise changes the evidence behind the [accepted retrospective](https://github.com/blackveilprecision/Processfile/issues/10#issuecomment-8127827411). The retrospective records owner action in five of seven merged runs across risk classes. The eligible routine subset is unknown.

## Known facts

Processfile has one local [executable](../architecture.md#2-components), ordered [obligations](../architecture.md#1-central-idea-obligations-and-evidence) and one attempt per run at a time. Waiting and paused runs release processes and locks. There is no scheduler. The engine runs internal review, but does not dispatch outside delegates. Usage holds require manual resumption.

Local recovery uses locks, epochs and exit records. Repeated delivery is harmless. A digest identifies the complete attempt artifact. Separate logs retain their beginning and end. Moving the target can invalidate checks, review and approval.

From the code and [reports](../../README.md#measuring-runs):

| Observation | Available today |
|---|---|
| Readiness | Infer from implementation completion or refresh |
| Review | Internal attempt start/end, no separate request. Delegate wait and decision only |
| Checks | Whole attempt start/end, individual durations |
| Decision and resumption | Wait, record, resume or decision event and next start. No receipt time |
| Actors and holds | Approval type, declared names, pause and wait reasons |
| Capacity and outcomes | No host or reservation history. Summary measures cover merged runs only |

The [WD assessment](../work-distributor-assessment.md#unverified) leaves real limits and multi-machine operation unverified locally. A separate [coordinator test linked in #11](https://github.com/blackveilprecision/Processfile/issues/11#issuecomment-8128530429) exercised whole-turn retrieval via `GET /threads/:id?full=1` on WD 0.4.90. That alone establishes neither durable typed results nor complete artifact return.

## Measuring

Use the [offline measurement guide and synthetic baseline](../measuring-handoffs.md) for S1 and S2.

Apply the [retrospective measures](https://github.com/blackveilprecision/Processfile/issues/10#issuecomment-8127654693). Timestamp candidate and revision readiness, reviewer request/start/finish, each check start/end, decision request/receipt/record and resumption. Record actor type and holds.

Examine host availability first. Record work readiness, qualifying hosts, requested resources, free capacity, reservations and purpose, dispatch, actual use and release. Include follow-ups. Split waits whenever conditions change. Count overlapping reasons once per run. Overlaps, missing follow-ups or unknown alternatives can make host loss impossible to attribute to scheduling.

| Queue class | Evidence |
|---|---|
| Expected | All eligible hosts full or justified policy reservation, including starvation prevention. Verify timely release when justification ends. |
| Capacity or capability constraint | No suitable host available beyond ordinary contention. Report separately for capacity planning. |
| Avoidable | Missed suitable opening without policy constraint, or excess reservation or late release demonstrably blocking work. Compare actual demand plus required headroom before judging excess. |
| Unknown | Evidence insufficient. Identify the gap and leave it unclassified. |

Show total queue and end-to-end times. Divide confirmed avoidable idle time C, including avoidable handoffs, by aggregate elapsed run time E. Exclude legitimate contention, required holds, active work (including review and checks) and unknown time U from C. Report U, missing observations and coverage `(E-U)/E`.

For positive E, apply the proposed **below 10%** target as follows. If `C/E ≥ 10%`, it fails. If `(C+U)/E < 10%`, it passes. Otherwise it is inconclusive. For illustration only, 6 confirmed and 5 unknown minutes in 100 elapsed could mean 6% to 11%.

Count each independently accepted, verified change once for **verified changes per day**. Compare similar complexity, risk, process versions, capacity and quality safeguards. Report failed starts, retries, skipped checks, regressions and reverts alongside throughput. Report incomplete runs separately. Count owner interventions separately for eligible routine work (proposed target zero) and required personal gates. Investigate repeated approvals separately.

## Delivery sequence

| Increment | Depends on | Exit evidence | Rollback |
|---|---|---|---|
| 2.1 Instrument handoffs before changing them | Accepted retrospective | S1–S2, baseline for idle time, interventions and throughput with gaps | Stop recording |
| 2.2 Compare disposable routes | 2.1 record definitions | S3–S9, S22–S23, effort table and recommendation for owner decision | Discard prototype and test instance |
| 2.3 Automatically dispatch independent reviewers, overlap review with independent checks when safe, resume eligible work after decisions | 2.1 and architecture approval below | S1 with actual overlap, S10–S11 | Restore serial execution and manual decisions, retain recorded decisions |
| 2.4 Schedule from a durable queue across machines and gather open decisions for one later review | 2.1 and transport decision | S12–S15, S16a, S17, S22 and the 2.4 rows below | Drain to local execution or WD |
| 2.5 Recover work and validate | 2.4 | S16b, S18–S20, S23 and remaining parity evidence for 1–6 | Drain as above, retain retrievable work |
| 2.6 Complete standalone tasks and operations | 2.4–2.5 | S21 rows 7–9 | Return disposable repository to WD |
| 2.7 Evaluate targets, quality and parity | 2.1–2.6 | S17 comparison and full S21 | Evaluation only |

Start 2.2 once definitions exist. Reviewer dispatch need not wait for transport selection. Compare each behaviour change alone against baseline before introducing another. Test state changes on isolated copies. Returning dispatch to WD cannot undo a state upgrade. Today's [decisions list](../../README.md#provisional-decisions) covers provisional decisions only.

## Disposable comparison

Run the same mock stage through WD's existing API and a disposable native worker prototype. Hold inputs, schema, observations and faults constant. Reuse the mock runtime, fake agents or shell commands and [fault points](../../src/fault.rs). Whether a WD shell turn suffices is open. Use no operational instance, credentials, subscription turns or real jobs. Merge no prototype code.

Require durable return of the schema-valid typed result, artifact with inputs and executions, candidate commit, §6 retained work, logs, flags and usage (null when unknown). Verify each by digest or commit. Test isolation explicitly because [WD agent turns](../work-distributor-assessment.md#decisions) bypass permission checks.

For each route and parity area record demonstrated support, gaps, estimated effort with uncertainty, required WD changes and rollback evidence. Record WD changes as costs only. Use the comparison to identify gaps, without making benchmark claims.

## Acceptance scenarios

Use disposable work throughout. Record failures and gaps on both routes in 2.2.

| ID | Setup | Required observation | Increment |
|---|---|---|---|
| S1 | Overlap review and checks, delay decision, resume | Show all measures and records, count overlap once, explain missing intervals. Use mock overlap for the baseline. In 2.3 verify actual concurrency and require fresh review and all required checks passing on the final candidate and base before merge (§11). | 2.1, 2.3 |
| S2 | Unknown time spans threshold | Inconclusive with U and coverage | 2.1 |
| S3 | Return complete, partial and text-only evidence | Only a complete, verified return qualifies | 2.2 |
| S4 | Duplicate delivery and acknowledgment | One accepted result, no rerun | 2.2 |
| S5 | Late reply after new request or ownership change | Stale reply has no authority | 2.2 |
| S6 | Lose worker before delivery | No pass. Recover or retry within limits only after resolving ownership and termination. Silence proves nothing. | 2.2 |
| S7 | Lose worker after delivery before acknowledgment, restart coordinator | Redelivery has one effect | 2.2 |
| S8 | Probe isolation on each platform | Other runs, state and hidden secrets inaccessible, unauthorized writes refused or detected. Record differences. | 2.2 |
| S9 | Switch back mid-task | No lost or duplicated work or decisions | 2.2, 2.6 |
| S10 | Dispatch independent delegate under existing grant, restart or duplicate delivery during decision and resumption | Reviewer records directly, one correctly attributed decision, no duplicate work | 2.3 |
| S11 | Change candidate, fail check, withdraw grant before recording or require person | Each blocks unauthorized progress | 2.3 |
| S12 | Fill eligible hosts | Queue without overcommit, dispatch on release, expected wait | 2.4 |
| S13 | Repeat with justified reservation | Same outcome, release when need ends | 2.4 |
| S14 | Lose host | Skipping an eligible idle host without policy cause is avoidable. No suitable alternative means a constraint. Missing evidence means unknown. | 2.4 |
| S15 | Miss dispatch, overreserve, retain resource past completion | Detect each and show blocked work | 2.4 |
| S16a | Complete or cancel | Verify resource release after confirmed termination. Report uncertain release as unknown. | 2.4 |
| S16b | Repeat S16a through recovery | Same release and uncertainty checks | 2.5 |
| S17 | One run awaits person | Another eligible run completes elsewhere. Compare throughput and interventions against baseline, record regressions and moved-base rework. | 2.4, 2.7 |
| S18 | Apply memory pressure | Recover without duplicate effects or false pass | 2.5 |
| S19 | Remove validation prerequisite | Report cause and futile unchanged retries, preserve required gate | 2.5 |
| S20 | Move target during nested checks | Trace selected base through every worker check, refresh stale evidence under §11 | 2.5 |
| S21 | Exercise full matrix | Pass every referenced requirement on both platforms | 2.6–2.7 |
| S22 | Disk admission and cleanup. Concurrent jobs fit separately but exceed available disk together. | Queue or reroute the second job. Recheck after release, cancellation or worker loss. Classify justified waits as expected. Measure peak incremental and retained bytes by filesystem. Allow for remaining growth of concurrent jobs without counting bytes already written twice. Preserve headroom for completion records and recovery. Record free space before and after automatic cache cleanup, credit only measured reclamation and report persistent pressure. Preserve active builds, source changes, required outputs and review evidence. | 2.2, 2.4 |
| S23 | Exhaust disk during completion | Require durable, atomic publication of results. Missing, empty, truncated or invalid records cannot indicate success. Recover or report a lost attempt without wedging the queue, duplicating work or accepting incomplete evidence. Verify unrelated eligible work continues. | 2.2, 2.5 |

In 2.2 exercise S22 and S23 on both routes, the WD API and the native prototype.

## Retrying a broken setup

From code inspection, exit 126/127, signal or timeout yields no result. `resume` repeats unresolved required checks. Other nonzero exits, even from broken setup, trigger implementation repairs against limits. Checks receive run and attempt identifiers. Nested base selection remains unverified.

Better diagnostics alone leave misclassification possible. Pair them with eligibility checks for declared prerequisites and explain waits, as with WD's doctor command. This misses undeclared needs. Suppressing unchanged retries could save attempts but requires reliable identification of unchanged cause and setup. Decide after S19. Never infer a pass, raise limits or weaken a gate.

## Parity evidence

Apply every [parity requirement](../work-distributor-assessment.md#parity-requirements) in full on both platforms. These are proposed demonstrations, none completed here. Run the macOS suite outside a Processfile check.

| Requirement | Increment | Linux | macOS |
|---|---|---|---|
| 1 Queue | 2.4 | S12–S13, S15, S17, persisted priorities, wait reasons, no starvation | Same |
| 1 Queue recovery | 2.5 | Restart and verify queue, priorities and wait reasons survive | Same |
| 2 Limits | 2.4 | S14, match capabilities and enforce per-machine limits | Same |
| 2 Memory pressure | 2.5 | S18, memory-heavy builds and memory kills | S18, memory-heavy builds |
| 3 Recovery | 2.2, 2.5 | S4–S7, worker restart, kernel ends bubblewrap processes | S4–S7, restart, sleep, detached survivors under sandbox-exec |
| 4 Follow-ups | 2.5 | Resume session and worktree, cancel (S16b) | Same, report uncertain survivors |
| 5 Usage | 2.5 | Hold one account, auto-resume on release | Repeat across sleep |
| 6 Retention | 2.5 | Recover commits and dirty work after every cleanup path | Repeat including interrupted cleanup |
| 7 Standalone | 2.6 | Agent and shell progress, history and cost | Repeat without workflow |
| 8 Completion | 2.2, 2.6 | Replay durable record until acknowledged | Repeat through restart |
| 9 Operations | 2.6 | Drain, pause, install, update, verify backup, migrate and reverse (S9) | Repeat full sequence |

Also require S10–S11 for delegated review and S20 for validation.

## Guarantees and approvals

Preserve independent [review](../architecture.md#7-review-tests-and-verdict), authorization and required checks. Keep these guarantees:

- [§4](../architecture.md#4-states-and-outcomes) Personal decisions and limits
- [§5](../architecture.md#5-runtimes-and-supervision) Supervision
- [§6](../architecture.md#6-workspaces) Isolation and retention
- [§9](../architecture.md#9-validation) Validation
- [§10](../architecture.md#10-approval) Approval and [delegation](../../README.md#let-somebody-else-approve)
- [§11](../architecture.md#11-base-movement-and-merge) Base and merge
- [§12](../architecture.md#12-persistence-and-recovery) Ownership and evidence

Obtain owner approval before implementing any of the following. Record architectural changes first in `architecture.md` within its budget.

- Transport, dispatch, coordinator, queue or worker
- Concurrent attempts or overlapping review and checks
- Remote supervision, workspaces, boundaries, machine access, network exposure or login handling
- Distributed ownership, delivery, state or upgrades
- Outside reviewer dispatch, broader or new grants or delegable reasons
- Automatic usage resumption or retry changes
- WD changes, operational access or real [migration](../work-distributor-assessment.md#migration)

## Open decisions

After 2.2, choose WD API or native worker. Determine optional capabilities from anonymized usage records. Decide whether and how to overlap review and checks, define routine eligibility, assess target adoption and select the retry remedy. Until clock alignment and missing observations are resolved, mark unreliable cross-machine intervals unknown. Consider WD retirement separately only at parity.
