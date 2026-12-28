# Milestone 2: distributed execution and WD parity

**Planning only.** The owner chose native Processfile execution to replace Work Distributor (WD) ([#42](https://github.com/blackveilprecision/Processfile/issues/42)). This direction supersedes the open route choice, including in the [WD assessment](../work-distributor-assessment.md#migration) and [flexibility assessment](../workflow-flexibility.md#assessment-outcome-before-22). It approves no implementation, transport design, architecture, permission or behaviour change. Outside recorded facts and results, the work is proposed. WD stays in service through demonstrated parity and a separate retirement approval. No real work moves during planning or comparison.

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
| 2.2 Compare disposable routes. Done, see [results](#results-of-22) | 2.1 record definitions | S3–S9, S22–S23, effort table and recommendation for owner decision | Discard prototype and test instance |
| 2.3 Automatically dispatch independent reviewers and resume safely. Separately, overlap internal review with independent checks when safe | 2.1 baseline and approval of each change | S10–S11 for dispatch. S1 with actual overlap, separately | Restore manual dispatch and serial execution, retain recorded decisions |
| 2.4 Schedule from a durable queue across machines and gather open decisions for one later review | 2.1, native foundations F1–F3 and approved architecture | S12–S15, S16a, S17, S22 and the 2.4 rows below | Drain to local execution or WD |
| 2.5 Recover work and validate | 2.4 | S16b, S18–S20, S23 and remaining parity evidence for 1–6 | Drain as above, retain retrievable work |
| 2.6 Complete standalone tasks and operations | 2.4–2.5 | S21 rows 7–9 | Return disposable repository to WD |
| 2.7 Evaluate targets, quality and parity | 2.1–2.6 | S17 comparison and full S21 | Evaluation only |

Reviewer dispatch need not wait for native delivery. Compare each behaviour change alone against baseline before introducing another. Test state changes on isolated copies. Returning dispatch to WD cannot undo a state upgrade. Today's [decisions list](../../README.md#provisional-decisions) covers provisional decisions only.

### Planning stages

1. Reconcile this brief with [#41](https://github.com/blackveilprecision/Processfile/issues/41).
2. The operator prepares a narrow private architecture proposal for review and a separate backlog. The owner decides on each behaviour.
3. Once approved and with a 2.1 baseline, deliver reviewer dispatch and resumption, and compare it alone with the baseline.
4. Then evaluate overlap, under its own approval. Adopt it or stay serial.
5. Once approved, demonstrate the native foundations. This need not wait for 3 or 4.
6. Follow the dependencies above for 2.4–2.7. Consider WD retirement only at parity, under separate approval.

### Dispatch and overlap in 2.3

Everything here is a proposal for [#36](https://github.com/blackveilprecision/Processfile/issues/36) that needs specific approval.

**Dispatch.** While a reviewed candidate awaits approval, automatically dispatch one independent outside reviewer per wait, however many delegates qualify. Select one current grant that names the delegate and whose permissions and allowed reasons cover the wait ([§10](../architecture.md#10-approval)). Create or broaden no grant. Track the dispatch by the wait's identifier without a grant, across restarts and duplicate delivery. The reviewer independently assesses scope and evidence, then records `approve` or `fix` directly with `decide`, naming the delegate with `--as` and the grant-specific decision identifier with `--for`. Without an eligible grant or the needed permission, or on failure, silence or material disagreement, the run keeps waiting for a person, and no other delegate is dispatched for that wait. Silence never approves. Owner matters under §10 stay with the owner.

Today the engine accepts the first valid decision, including from any eligible delegate. It tracks neither dispatch nor reviewer disagreement. The architecture proposal must specify how the selection is made and retained, and whether recording must be restricted to the selected reviewer.

**Resumption.** Today `decide` records the decision and continues the run unless another process holds it and continues instead. `resume` can continue an unattended run. Show that duplicate dispatch or delivery and restarts yield one decision and no repeated work, and that stale identifiers, changed candidates and withdrawn grants are refused (S10–S11). Continuation must survive, or be recovered after, the end of the reviewer's process. The proposal must also specify what bounds repeated correction and dispatch. Usage holds stay manual until approved under 2.5.

**Overlap.** Evaluate it apart from dispatch. Today the internal reviewer receives check results and may accept a passing check as replacing a test ([§7](../architecture.md#7-review-tests-and-verdict)), one attempt runs per run ([§12](../architecture.md#12-persistence-and-recovery)), and checks may read earlier checks' output. Overlap therefore needs established independence, separate [workspaces](../architecture.md#6-workspaces), a rule for what a review may conclude before checks finish, and handling of a review made obsolete by a failed check. Fresh review and all required checks on the final candidate and base remain necessary before merge.

**Measurement.** Compare with the serial, manual baseline over the same scope, complexity, risk and capacity, using [Measuring](#measuring). Record the delegate's request, start and finish and each decision step. For dispatch report handoff gaps, owner interventions, repeated approvals, duplicate or misattributed decisions, refusals, defects and reverts. For overlap report combined review and check time, end-to-end time, discarded or repeated reviews, findings and defects.

**Rollback.** Stop dispatch and decide waits manually. Recorded decisions stand, and withdrawing a grant prevents further decisions under it. Stop overlap by returning to checks, then review. If a change alters stored formats or engine rules, finish affected runs before going back.

**Serial fallback.** If overlap is not approved, not shown safe or not worthwhile, stay serial. Dispatch can still be completed with S10–S11. Evidence of actual overlap for S1 remains pending. Neither the mock baseline nor serial runs satisfy it. Independent later work can proceed. Report S1 as pending in 2.7 unless the owner drops it.

### Native delivery dependencies

Conditional on approval and limited to disposable fixtures. Each foundation depends on the one before. No real task runs natively until all three pass on both platforms and pass independent review.

| Foundation | Gap from 2.2 | Exit evidence |
|---|---|---|
| F1 Isolation and termination | Neighbouring markers exposed, test write allowed | Separately reviewed boundary. Repeat S8 marker and termination checks |
| F2 Complete artifact return | Local transfer only | S3–S4 across separate stores. Verify every [required return](#disposable-comparison) by digest or commit, including retained commits and uncommitted work |
| F3 Ownership and recovery | No full coordinator recovery, replacement enforcement unknown, incomplete write blocked replay | S5–S7 and S23 across separate stores. Resolve ownership and termination before retry, and reconcile retained receipts and incomplete writes |

F3 covers single jobs. Queue recovery and the remaining recovery scenarios stay in 2.5. Disk admission, absent natively, stays in 2.4 (S22).

## Disposable comparison

The original 2.2 comparison called for the following. Run the same mock stage through WD's existing API and a disposable native worker prototype. Hold inputs, schema, observations and faults constant. Reuse the mock runtime, fake agents or shell commands and [fault points](../../src/fault.rs). Whether a WD shell turn sufficed was open then. Use no operational instance, credentials, subscription turns or real jobs. Merge no prototype code.

Require durable return of the schema-valid typed result, artifact with inputs and executions, candidate commit, §6 retained work, logs, flags and usage (null when unknown). Verify each by digest or commit. Test isolation explicitly because [WD agent turns](../work-distributor-assessment.md#decisions) bypass permission checks.

For each route and parity area record demonstrated support, gaps, estimated effort with uncertainty, required WD changes and rollback evidence. Record WD changes as costs only. Use the comparison to identify gaps, without making benchmark claims.

### Results of 2.2

Historical record of [#41](https://github.com/blackveilprecision/Processfile/issues/41), accepted with qualifications by [independent recheck](https://github.com/blackveilprecision/Processfile/issues/41#issuecomment-8132707818). It is disposable mock evidence, with no benchmark, adoption or parity claim. Neither route passed all operating requirements. Both options were left open then. The direction above came later.

- **Return (S3).** The native prototype returned the full record, a verified bundle and a dirty file locally. WD reported the candidate's identity but did not return its Git object. The large WD response stopped at 16,000 characters. Offline reconstruction verified all 65,910 characters locally only.
- **Recovery (S4–S7).** WD worker and coordinator restarts were tested separately. A pending report survived coordinator restart before acknowledgment. Natively only supervisor replacement and local consumer restart were shown. Actual replacement enforcement is unknown.
- **Isolation (S8).** Both routes exposed synthetic neighbouring markers and allowed a test write. High severity, resolve before any real task on either experimental path. Later observations from the affected executions were excluded.
- **Rollback (S9).** The native candidate, uncommitted bytes and decision were verified on both platforms, with harness-supplied decision storage and restoration on one filesystem. Full rollback is unverified.
- **Disk (S22).** On Linux WD queued below its floor, but admitted jobs whose modeled growth exceeds capacity. The native prototype has no admission.
- **Publication (S23).** On Linux WD yielded one verified report once space returned. Under a process-local file limit, failed native writes produced no accepted invalid result, but an empty staging file blocked replay. Medium, resolve before any real use of that prototype.
- **macOS.** Fresh WD completion remains unknown because the outer sandbox prevented process observation.

The effort ranges in #41 cover only the next demonstrations. Confidence is low and the ranges overlap, so they cannot be added.

## Acceptance scenarios

Use disposable work throughout. Record failures and gaps on both routes in 2.2.

| ID | Setup | Required observation | Increment |
|---|---|---|---|
| S1 | Overlap review and checks, delay decision, resume | Show all measures and records, count overlap once, explain missing intervals. Use mock overlap for the baseline. In 2.3 verify actual concurrency and require fresh review and all required checks passing on the final candidate and base before merge (§11). Serial execution leaves actual overlap pending. | 2.1, 2.3 |
| S2 | Unknown time spans threshold | Inconclusive with U and coverage | 2.1 |
| S3 | Return complete, partial and text-only evidence | Only a complete, verified return qualifies | 2.2 |
| S4 | Duplicate delivery and acknowledgment | One accepted result, no rerun | 2.2 |
| S5 | Late reply after new request or ownership change | Stale reply has no authority | 2.2 |
| S6 | Lose worker before delivery | No pass. Recover or retry within limits only after resolving ownership and termination. Silence proves nothing. | 2.2 |
| S7 | Lose worker after delivery before acknowledgment, restart coordinator | Redelivery has one effect | 2.2 |
| S8 | Probe isolation on each platform | Other runs, state and hidden secrets inaccessible, unauthorized writes refused or detected. Record differences. | 2.2 |
| S9 | Switch back mid-task | No lost or duplicated work or decisions | 2.2, 2.6 |
| S10 | Dispatch while several independent delegates have eligible grants. Restart or duplicate delivery during dispatch, decision and resumption | Only one reviewer receives the wait and records directly with the grant-specific decision identifier. One correctly attributed decision, no duplicate work. On failure, silence or material disagreement, leave the wait for a person without dispatching another delegate. | 2.3 |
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

Apply every [parity requirement](../work-distributor-assessment.md#parity-requirements) in full on both platforms. All proposed demonstrations remain open. The 2.2 observations establish no parity. Run the macOS suite outside a Processfile check.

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

Obtain owner approval before implementing any of the following. Record architectural changes first in `architecture.md` within its budget. The native direction grants none of these approvals. Each needs a separate owner decision. With little room left, the proposal must identify what to condense without losing guarantees or ask the owner to decide.

- Transport, dispatch, coordinator, queue or worker
- Concurrent attempts or overlapping review and checks
- Remote supervision, workspaces, boundaries, machine access, network exposure or login handling
- Distributed ownership, delivery, state or upgrades
- Outside reviewer dispatch, broader or new grants or delegable reasons
- Automatic usage resumption or retry changes
- WD changes, operational access or real [migration](../work-distributor-assessment.md#migration), and separately WD retirement

Spending, scope or architecture changes, irreversible operations and material disagreements remain the owner's decisions ([§10](../architecture.md#10-approval)).

## Open decisions

The owner chose native execution. These decisions remain open.

| Decision | Needed before |
|---|---|
| Routine eligibility rubric | Collecting a comparable baseline |
| Reviewer selection, dispatch and resumption | Implementing them |
| Overlap or serial execution | Implementing overlap and claiming actual S1 |
| Native boundary, transport, delivery and ownership | F1–F3, then 2.4 |
| Retry remedy, after S19 | Changing retries |
| Target adoption | Concluding 2.7 |
| WD retirement, only at parity | Any retirement |

Determine optional capabilities from anonymized usage records. Until clock alignment and missing observations are resolved, mark unreliable cross-machine intervals unknown.
