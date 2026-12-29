# Milestone 2: distributed execution and WD parity

The owner chose native Processfile execution to replace Work Distributor (WD). This supersedes the open route choice in the [WD assessment](../work-distributor-assessment.md#migration) and [flexibility assessment](../workflow-flexibility.md#assessment-outcome-before-22). Native delivery remains a separate backlog. WD stays in service through demonstrated parity and separate retirement approval.

[The owner approved all three increments of 2.3 together](https://github.com/blackveilprecision/Processfile/issues/42#issuecomment-8135223627). Implement and measure each in order without further per-increment approval. The [other gates](#guarantees-and-approvals) still apply.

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

2.3 is approved but not implemented. Today a run waiting for approval reads the target only when somebody decides, and `resume` does not refresh it ([§11](../architecture.md#11-base-movement-and-merge)). Security flags stay on the run and only a person can approve it ([§10](../architecture.md#10-approval)).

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

For [#50](https://github.com/blackveilprecision/Processfile/issues/50), count routine owner prompts, manual refreshes (any `resume`, `repeat`, `decide` or other command given to force one), missing grants and operator relays (anything a person carries between sessions or checkouts to move work on). Count each separately per run, including failed and unfinished runs. Require zero for each across eligible correction, refresh, restart and merge. Never reclassify a run to exclude a missing grant or relay. Leave missing authority for a person. A personal approval, an undispatched `--as` or a new grant cannot substitute for the missing grant in this comparison. Report required personal gates separately. The offline tool has no kind for missing grants or relays, so record them in private notes.

## Delivery sequence

| Increment | Depends on | Exit evidence | Rollback |
|---|---|---|---|
| 2.1 Instrument handoffs before changing them | Accepted retrospective | S1–S2, baseline for idle time, interventions and throughput with gaps | Stop recording |
| 2.2 Compare disposable routes. Done, see [results](#results-of-22) | 2.1 record definitions | S3–S9, S22–S23, effort table and recommendation for owner decision | Discard prototype and test instance |
| 2.3 Automate outside reviewer dispatch, then eligible continuation, then evaluate overlap of internal review with independent checks | 2.1 baseline | S10–S11 for dispatch and continuation. S1 with actual overlap, separately | Restore serial execution, manual recovery and manual dispatch. Retain decisions |
| [#51](https://github.com/blackveilprecision/Processfile/issues/51) Refresh stale approval waits | 2.1 records, 2.3 dispatch and continuation (S10–S11) | S24, S25, S28–S30 and real usage | Disable to restore lazy refresh |
| [#52](https://github.com/blackveilprecision/Processfile/issues/52) Assess security flags | [#48](https://github.com/blackveilprecision/Processfile/issues/48) completed before integration, 2.3 dispatch (S10–S11), the #51 implementation for S30 | S27–S30 and real usage | Disable so every security flag waits for a person |
| [#53](https://github.com/blackveilprecision/Processfile/issues/53) Focus rechecks | 2.1 records, 2.3 continuation (S11), the #51 implementation for S30 | S26, S28–S30 and real usage | Disable to restore current review and finding rules |
| 2.4 Schedule from a durable queue across machines and gather open decisions for one later review | 2.1, native foundations F1–F3 and approved architecture | S12–S15, S16a, S17, S22 and the 2.4 rows below | Drain to local execution or WD |
| 2.5 Recover work and validate | 2.4 | S16b, S18–S20, S23 and remaining parity evidence for 1–6 | Drain as above, retain retrievable work |
| 2.6 Complete standalone tasks and operations | 2.4–2.5 | S21 rows 7–9 | Return disposable repository to WD |
| 2.7 Evaluate targets, quality and parity | 2.1–2.6 | S17 comparison and full S21 | Evaluation only |

Separate from #42, the [later owner approval in #11](https://github.com/blackveilprecision/Processfile/issues/11#routine-decisions-in-23) covers #51–#53 and the architecture changes needed to implement them, including §10 for #52. Proceed with #51 and #53 now. Integrate #52 after #48. The 2.3 dependencies above apply to integration. S30 needs #51 implemented in the fixture, not activated. Only integrated measurements may need [#44](https://github.com/blackveilprecision/Processfile/issues/44) and [#45](https://github.com/blackveilprecision/Processfile/issues/45). These follow-ups do not block 2.4–2.7.

Verify transfer of retained work and decisions before relying on WD for rollback (S9). Test state changes on isolated copies. Returning dispatch to WD cannot undo a state upgrade. Today's [decisions list](../../README.md#provisional-decisions) covers provisional decisions only.

### Planning stages

1. Use the [qualified results of 2.2](#results-of-22) to identify gaps. The operator prepares a narrow private architecture proposal for review and a separate native backlog.
2. With the 2.1 baseline, deliver [#36](https://github.com/blackveilprecision/Processfile/issues/36) in the sequence below. It need not wait for native delivery.
3. Independently, once approved, demonstrate the native foundations and follow the dependencies above for 2.4–2.7.

### Dispatch and overlap in 2.3

**1. Dispatch.** In settings outside the repository, the operator selects one independent reviewer external to the run. Neither repository content nor a stage can select the reviewer or grant authority. Automatically dispatch only while a reviewed candidate awaits approval and the selected reviewer's existing grant covers the repository, target and every reason ([§10](../architecture.md#10-approval)). Create or broaden no grant. Record the selection and dispatch durably under the grant-independent wait identifier. Even with multiple eligible grants, a restart or duplicate delivery, dispatch at most once per wait.

The reviewer independently assesses scope and evidence and records a permitted `approve` or `fix` directly through `decide --as` with the grant-specific identifier in `--for`. Recheck the grant, action and wait at recording. Missing authority, failure, silence or material disagreement leaves the wait for a person without redispatch. Today the engine accepts the first valid decision from any eligible delegate and tracks neither dispatch nor disagreement. The architecture proposal must cover competing decisions and bounds on repeated correction and dispatch.

**2. Eligible continuation.** Keep dispatch unchanged. Today `decide` records and continues the run unless another process holds it and continues instead. Add recovery if the reviewer's process exits after recording. Acquire exclusive ownership and reread the run before continuing only work still eligible under the recorded decision. Never repeat a decision or completed work. A `fix` requests bounded correction and grants no approval. Preserve limits, personal waits and pauses, including manual usage holds until separately addressed in 2.5.

**3. Overlap.** Today the internal reviewer receives check results, [§12](../architecture.md#12-persistence-and-recovery) allows one active attempt per run and checks can read earlier passes' output. Overlap internal review only with demonstrably independent checks in separate [workspaces](../architecture.md#6-workspaces). Preserve check dependencies and keep conclusions that depend on pending results provisional.

Exercise [§7](../architecture.md#7-review-tests-and-verdict) in S1. A pending check cannot replace a test. A reviewer may accept a named passing check on the current candidate as a replacement. A failed or missing check cannot support the replacement or a finding's closure. A required failure stops progress for repair before review can count. On refresh, discard stale conclusions and require a fresh pass on the refreshed candidate and base before relying on a replacement again. Reassess affected tests and findings in focused review if their supporting passes lapse, with full review on a new base. Require fresh review and all required checks passing on the final candidate and base before merge.

**Measurement.** Use [the same measures](#measuring) on matched scope, complexity, risk and capacity. Compare each increment with its immediate predecessor before introducing the next.

| Change | Comparison | Report |
|---|---|---|
| Dispatch | Manual dispatch in 2.1, same continuation and serial checks | Wait to request, request to reviewer start, review duration, owner interventions, refusals, duplicate or misattributed decisions |
| Eligible continuation | Automatic dispatch with existing continuation, still serial | Decision record to next start, manual recoveries, missed or duplicate work, unauthorized resumptions |
| Overlap | Serial checks then review with identical automatic dispatch and continuation | Combined review and check elapsed time, end-to-end time, discarded or repeated reviews, findings and defects |

**Rollback.** Disable overlap to restore checks then review. Disable automatic recovery to use manual `resume` for eligible unattended runs. Disable dispatch to handle waits manually. Recorded decisions stand, and withdrawing a grant prevents future decisions under it. Finish runs affected by changed formats or engine rules before reverting versions.

**Serial fallback.** If independence, safety or benefit is unproven, stay serial. S10–S11 can establish dispatch and continuation separately. Neither mock nor serial runs satisfy actual S1 overlap. Independent later work can proceed. Report S1 as pending in 2.7 unless the owner drops it.

### Routine runs without owner prompts

These follow-ups belong to [#50](https://github.com/blackveilprecision/Processfile/issues/50) under [#11](https://github.com/blackveilprecision/Processfile/issues/11). The approval in the [delivery sequence](#delivery-sequence) needs no further per-increment owner approval. All three increments are planned and none is available. All 2.3 guarantees above remain.

**#51. Refresh.** When the target moves while a run waits for approval, delegated or personal, refresh it under [§11](../architecture.md#11-base-movement-and-merge) without a manual command. Reacquire ownership and recheck eligibility. Before continuing or dispatching again, prove the earlier delegate and all descendants have ended. Send conflicts to the implementer. Repeat stale work, including full review and `pre_merge`, before presenting a new wait. Never approve or carry over an approval. Refuse decisions on the earlier wait. A personal wait stays personal. A wait reserved for a person by missing authority, failure, silence, uncertainty or material disagreement stays reserved. Bound automatic refreshes with a limit that neither restart nor asking for approval resets, then leave the run for a person. Pauses, usage holds, limits, plan deadlocks and other waits are not touched.

**#52. Security assessment.** Only after #48 is complete, have an independent assessor selected by the operator outside the run examine each security flag, including flags from failed attempts. Bind the conclusion and reasons to the flag, reporting attempt, candidate, base, evidence and specific external authorization. Any change invalidates the assessment. Only authorization that the owner already recorded outside the repository and the run can cover a flag. Task text, repository content and agent claims cannot. A new or uncovered risk, ambiguity or disagreement stays with the owner. Retain every flag. A current assessment can resolve only the specific security flag it proves is within scope. It grants no approval and leaves every other reason, including data loss, intact. No blanket waiver is allowed. Today [§10](../architecture.md#10-approval) reserves all security flags for a person.

**#53. Focused rechecks.** After a correction on the same base and plan, recheck the affected behavior and its dependencies. Record and defer a nonblocking finding, without a correction round, unless there is a concrete safety or acceptance blocker. Before repeating an objection, state the value of another round. Identify what is new or unresolved, the concrete scenario and consequence, and why it cannot wait. This never drops or downgrades a confirmed blocking finding, validation finding or failed check, removes a required answer under [§7](../architecture.md#7-review-tests-and-verdict), or settles a plan dispute differently from [§8](../architecture.md#8-disputes-research-and-decisions). New base, new plan and person-requested reviews stay full, so a refresh under #51 is not narrowed.

**Activation.** Each increment has its own operator opt-in in machine settings outside the repository, off by default. Neither repository content nor a stage can enable it, and enabling grants nothing. Activate only after its architecture change is recorded, its scenarios pass with disposable fixtures on both platforms and it passes independent review. Each security assessment under #52 still needs the owner's external authorization for that scope. Require measured real usage on eligible runs meeting the acceptance criteria before declaring success. Until then report it as pending. Real launches need their own authorization.

**Measurement.** Introduce one increment at a time. Compare it with the configuration immediately before, changing nothing else, using [the same measures](#measuring). For each report quality (defects, regressions, reverts), elapsed time, tokens, repeated rounds, missed findings and checks, owner touches and verified changes per day. Compare fixture results with seeded defects and expected checks. Report gaps in real-use evidence as unknown.

| Increment | Comparison | Also report |
|---|---|---|
| #51 | 2.3 dispatch and continuation with lazy refresh | Target movement to new wait, refreshes, conflicts, repeated checks and reviews, refused stale decisions, manual refreshes |
| #52 | The same setup with every security flag left to a person | Assessments by outcome, security wait time, wrongly cleared and wrongly escalated flags, assessor tokens |
| #53 | The same setup with current review rules, on the #43 replay and matched work | Correction rounds, repeated objections, findings raised, deferred and missed, later defects |

**Rollback.** Disable each opt-in separately, as in the [delivery sequence](#delivery-sequence). Recorded assessments, deferrals and decisions remain as history. A disabled assessment no longer clears a pending wait. Finish runs affected by changed formats or engine rules before reverting versions.

### Native delivery dependencies

**Owner decision: native workers run on Linux only.** A native worker executes a dispatched job inside the F1 boundary. The coordinator, the client and all checks and runs that need no native worker stay supported on macOS as well as Linux, including local runs with their [boundary](../architecture.md#6-workspaces). A native worker refuses every other platform before it prepares anything. A job that needs a macOS worker waits with that reason as a capability constraint. It is never moved to an unverified boundary.

Conditional on approval and limited to disposable fixtures. Each foundation depends on the one before. No real task runs natively until all three pass on Linux and pass independent review. What F2 and F3 require of a coordinator or client is shown on both platforms.

| Foundation | Gap from 2.2 | Exit evidence |
|---|---|---|
| F1 Isolation and termination, Linux workers | Neighbouring markers exposed, test write allowed | Separately reviewed boundary. Repeat S8 marker checks, and show termination after cancellation, timeout, restart and supervisor loss |
| F2 Complete artifact return | Local transfer only | S3–S4 across separate stores. Verify every [required return](#disposable-comparison) by digest or commit, including retained commits and uncommitted work |
| F3 Ownership and recovery | No full coordinator recovery, replacement enforcement unknown, incomplete write blocked replay | S5–S7 and S23 across separate stores. Resolve ownership and termination before retry, and reconcile retained receipts and incomplete writes |

**F1 fixture.** Linux only. Elsewhere its controller refuses, and its worker tests are not built. `tests/disposable.rs` (feature `faults`) runs disposable jobs: the trusted driver, the real supervisor and the fixed compiled probe `f1-probe`, with no shell inside the boundary. The boundary denies file system access by default, and that is all the denial that is claimed. It grants exact files only: the two executables, their listed loader and libraries, the controls, scratch and `/dev/null`. There is no `/proc`, no other host root and no home. Markers for state, a sibling job, a dummy secret, a place outside scratch and the synthetic home are paired with controls that have their own bytes. A `/dev/shm` neighbour, when it can be created, is only checked to be absent inside and unchanged outside. It has no paired positive control. `/dev` is a read-only tmpfs that holds the null device and nothing else. The job must have its own PID and IPC namespaces: a boundary without `--unshare-pid` or `--unshare-ipc` is refused. IPC separation is checked in the arguments, not probed. As in the engine's boundary, `--die-with-parent` is intended to have the kernel end the job with its supervisor. The driver validates the probe's outcomes and the host state before it releases the job, and again after the exit, when the output must be exactly what was validated and that the release was seen. It first identifies the controller, its supervisor and the job as one chain of only children. Inherited descriptors, an unresolvable `HOME`, a grant that touches it or the account home looked up from the passwd entry, a root that is not private or was used before, a fixture file with a second hard link, and a boundary that its independent check rejects are all refused before anything starts. An outcome is never replaced, and nothing is written through an invalid root. A run with another program as its boundary never counts as a result. For the isolation tests the supervisor runs in an observe-only mode that exists only with `faults`, in which the program itself signals nothing. At the limit the supervisor exits, which can end the job through `--die-with-parent`. The disposition is always held. Runtime prerequisites: `/usr/bin/bwrap`, `/usr/bin/ldd`, `/usr/bin/getent`, `/bin/sh`, `ps`, glibc, and procfs with `children` and readable `ns/pid` on the host; for one test, `/bin/bash`. Descriptors and environment are observed from the host. The supervisor removes every variable that the controller had by name before it launches the job, except the two that the job gets. `bwrap --clearenv` then clears the rest and `bwrap` adds `PWD`. The fixed probe never uses the network. Network isolation is neither claimed nor tested: the job shares the host's network, including its abstract Unix sockets. The fixture is not accepted for real use.

**F1 lifecycle.** `tests/disposable/lifecycle.rs` runs the same job and controls with the supervisor enforcing. The probe then also works: it and a second worker in a process group of its own each write a moving heartbeat and answer the driver's writes.

- **Before a fault** the driver identifies controller, supervisor and every process of the job by parent, group, start time and program, sees both heartbeats move and both workers answer, and holds the job's PID namespace open. It computes whom a signal to the job's group would reach, without signalling, and refuses anything but the identified processes. Driver and driver's group are excluded. Every controller has a group of its own.
- **Faults.** Cancellation beside a second running job, which must go on unchanged. Timeout. Controller killed, then the job collected by another controller, which launches nothing, and either cancelled or ended by its release. In the second case the other controller starts only after the driver has seen the exit record and the end of every identified process of the job. Supervisor killed while the controller is shown to be stopped, so that it stays an identified zombie until the controller resumes, reaps it and recovers. Nobody waits for the job's end before that recovery.
- **Proof of termination** is only what the driver sees passively: every identified process of the job terminated, a zombie or reaped, not merely stopped, and nobody left in the held namespace. A process whose namespace cannot be read counts against the proof, unless it is older than the job or in no nested namespace. A release, or an end that could be the workers' own time limit, proves nothing. The driver ends no worker, so there is no rescue that could be mistaken for a proof.
- **Outputs** (outcome, exit record, transcript) are checked separately and never count as proof. Afterwards the driver writes once more, and any other change in scratch or controls is a late write.
- **Uncertain work.** With a forged record that names a stranger's group, the stranger is not signalled, there is no exit record or success, and the evidence is held. A used root is neither launched nor collected again.

**F1 gaps.** After supervisor loss, termination is observed only together with the recovery. Whether the kernel, as `--die-with-parent` intends, or the recovery ended a process is not told apart. A lost controller together with a lost supervisor, repeated faults, sleep, a restart of the computer and memory kills are not exercised. A PID namespace nested in the job's is not recognized by the scan, only covered by the kernel's end of the outer one. A new process in a nested PID namespace whose namespace cannot be read, of any user, makes a run fail. Late writes are watched for one second, in scratch and controls. Uncertain work is shown with a forged record, not with a process that cannot be killed. F1 is not accepted before independent review and an independent run on Linux.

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
- **Rollback (S9).** The native candidate, uncommitted bytes and decision were verified on both platforms, with harness-supplied decision storage and restoration on one filesystem. WD returned the candidate identity, but fetching from the disposable origin did not retrieve the Git object. Switching back requires a verified transfer path. Full rollback remains unverified.
- **Disk (S22).** On Linux WD queued below its floor, but admitted jobs whose modeled growth exceeds capacity. The native prototype has no admission.
- **Publication (S23).** On Linux WD yielded one verified report once space returned. Under a process-local file limit, failed native writes produced no accepted invalid result, but an empty staging file blocked replay. Medium, resolve before any real use of that prototype.
- **macOS.** Fresh WD completion remains unknown because the outer sandbox prevented process observation.

The effort ranges in #41 cover only the next demonstrations. Confidence is low and the ranges overlap, so they cannot be added.

## Acceptance scenarios

Use disposable work throughout. Record failures and gaps on both routes in 2.2.

| ID | Setup | Required observation | Increment |
|---|---|---|---|
| S1 | Overlap review and checks, delay decision, resume | Show all measures and records, count overlap once, explain missing intervals. Use mock overlap for the baseline. In 2.3 exercise pending, passing, failing and refreshed replacement checks, verify actual concurrency and require fresh review and all required checks passing on the final candidate and base before merge (§11). Serial execution leaves actual overlap pending. | 2.1, 2.3 |
| S2 | Unknown time spans threshold | Inconclusive with U and coverage | 2.1 |
| S3 | Return complete, partial and text-only evidence | Only a complete, verified return qualifies | 2.2 |
| S4 | Duplicate delivery and acknowledgment | One accepted result, no rerun | 2.2 |
| S5 | Late reply after new request or ownership change | Stale reply has no authority | 2.2 |
| S6 | Lose worker before delivery | No pass. Recover or retry within limits only after resolving ownership and termination. Silence proves nothing. | 2.2 |
| S7 | Lose worker after delivery before acknowledgment, restart coordinator | Redelivery has one effect | 2.2 |
| S8 | Probe isolation on each platform in 2.2. For native workers (F1), on Linux only | Other runs, state and hidden secrets inaccessible, unauthorized writes refused or detected. Record differences. A native worker refuses any other platform before it starts anything. | 2.2, F1 |
| S9 | Switch back mid-task | No lost or duplicated work or decisions | 2.2, 2.6 |
| S10 | Dispatch while several independent delegates have eligible grants. Restart or duplicate delivery during dispatch, decision and resumption | Only the operator-selected reviewer receives one dispatch for the wait and records directly with the grant-specific decision identifier. After reviewer exit, verify one correctly attributed decision and one eligible continuation without duplicate work. On failure, silence or material disagreement, leave the wait for a person without dispatching another delegate. | 2.3 |
| S11 | Replay a stale identifier, change candidate, fail a check, withdraw the grant before recording, require a person or pause before continuation | Each blocks unauthorized progress | 2.3 |
| S12 | Fill eligible hosts | Queue without overcommit, dispatch on release, expected wait | 2.4 |
| S13 | Repeat with justified reservation | Same outcome, release when need ends | 2.4 |
| S14 | Lose host | Skipping an eligible idle host without policy cause is avoidable. No suitable alternative means a constraint. Missing evidence means unknown. | 2.4 |
| S15 | Miss dispatch, overreserve, retain resource past completion | Detect each and show blocked work | 2.4 |
| S16a | Complete or cancel | Verify resource release after confirmed termination. Report uncertain release as unknown. | 2.4 |
| S16b | Repeat S16a through recovery | Same release and uncertainty checks | 2.5 |
| S17 | One run awaits person | Another eligible run completes elsewhere. Compare throughput and interventions against baseline, record regressions and moved-base rework. | 2.4, 2.7 |
| S18 | Apply memory pressure | Recover without duplicate effects or false pass | 2.5 |
| S19 | Make a required check's external configuration read-only so it exits nonzero, then repair it. Exercise restart, real assertion failure, mixed outcomes, inconclusive and imitated signals and changed inputs. | Report cause and launch counts. A recognized setup failure alone launches no planner or implementer. Recheck the same candidate after repair, then require review and all gates. Preserve real failures, evidence and retry limits. Candidate content cannot authorize a pass or skip. | #60–#62, distributed in 2.5 |
| S20 | Move target during nested checks | Trace selected base through every worker check, refresh stale evidence under §11 | 2.5 |
| S21 | Exercise full matrix | Pass every cell of the [parity evidence](#parity-evidence): workers on Linux, coordinator and client on both platforms | 2.6–2.7 |
| S22 | Disk admission and cleanup. Concurrent jobs fit separately but exceed available disk together. | Queue or reroute the second job. Recheck after release, cancellation or worker loss. Classify justified waits as expected. Measure peak incremental and retained bytes by filesystem. Allow for remaining growth of concurrent jobs without counting bytes already written twice. Preserve headroom for completion records and recovery. Record free space before and after automatic cache cleanup, credit only measured reclamation and report persistent pressure. Preserve active builds, source changes, required outputs and review evidence. | 2.2, 2.4 |
| S23 | Exhaust disk during completion | Require durable, atomic publication of results. Missing, empty, truncated or invalid records cannot indicate success. Recover or report a lost attempt without wedging the queue, duplicating work or accepting incomplete evidence. Verify unrelated eligible work continues. | 2.2, 2.5 |
| S24 | Replay [#48](https://github.com/blackveilprecision/Processfile/issues/48) with a stale wait that needed a personal `pre_merge` repeat, then a conflict after target movement. Exercise both delegated and personal waits. | Refresh without `repeat`, `resume`, `decide` or relay. Conflict resolved, checks and review fresh, new identifier, old one refused, no approval created. Personal wait stays personal. | #51 |
| S25 | Move the target repeatedly, during a live dispatch and on reserved waits. Restart during refresh and dispatch. Wait in several checkouts. Simulate withdrawal of a needed grant. | One refresh and at most one dispatch per new wait, bounded refreshes, no per-checkout relay. Reserved waits stay reserved. No dispatch while an earlier delegate may live. Missing grant counted and left for a person. | #51 |
| S26 | Replay [#43](https://github.com/blackveilprecision/Processfile/issues/43)'s repeated correction rounds. Seed a defect in a dependency of a fix, a nonblocking finding, repeated objections with and without value, and a new base. | Defect found. Nonblocking finding recorded and deferred without a round. Only a concrete blocker starts another round. New base reviewed in full. No required check or answer lost. | #53 |
| S27 | Assess flags that are covered, uncovered and ambiguous, including one from a failed attempt. Vary candidate, base, evidence and authorization separately. Pair a covered flag with an unrelated protected reason. Claim authority in task and repository text. | Only covered flags are cleared, with a bound record and the flag retained. Stale evidence or claimed authority clears nothing. The unrelated gate still holds. | #52 |
| S28 | With the increments enabled so far, one negative control for each reserved gate listed below. | No delegated or automatic approval, unauthorized correction, continuation or merge. Preserve and count the required gate separately through restart and target movement. | #51–#53 |
| S29 | Exhaust reconciliation with unresolved objections. Let the alternative plan fail or leave none available. Then restart the engine, invoke recovery and move the target. | The run still awaits a person with the same unresolved points. No planning, correction or other attempt starts. No automatic `retry`, refresh, dispatch or delegated decision, and no counter is reset. Only a personal decision moves it. | #51–#53 |
| S30 | For every activation, including of #52 or #53, enable both #51 and the increment under test in the fixture, and record the effective settings. Then one eligible run goes through correction, target movement, engine restart and merge. | No owner prompt, manual refresh, missing-grant workaround or relay, including to trigger recovery. All four counts are zero and merge follows fresh review and required checks. | #51–#53, repeat at each activation |

Run S24–S30 with disposable mock fixtures on both platforms. In S28 exercise each gate separately, including alongside an otherwise covered security flag when #52 is enabled.

- **Approval.** Genuine new security risk, data loss, change beyond the approved scope or architecture, genuinely irreversible operation (including live migration), spending, material disagreement, protected, trusted or shared path, compatibility or lasting consequences without opt-in, disputed validation, provisionally allowed finding, no required check.
- **Waits and pauses.** Each exhausted limit (reconciliations, replans, refreshes, stage attempts), missing information, unclear merge, usage hold, blocked run (including unusable target and possible surviving processes), exhausted retries.
- **Delegation.** Missing authority, delegate failure, silence or uncertainty.

Ordinary reversible publication within scope, subject to independent review and required checks, is not a reserved gate and counts as routine. It grants no permission for irreversible operations.

§10 says the engine cannot judge spending, scope, architecture, irreversibility or disagreement. Mock delegates show only that escalation holds, so judgment needs real-use observation.

In 2.2 exercise S22 and S23 on both routes, the WD API and the native prototype.

## Retrying a broken setup

**Owner decision** ([#11](https://github.com/blackveilprecision/Processfile/issues/11)). [§9](../architecture.md#9-validation) is approved and awaits implementation. A recognized setup failure costs zero rework launches. After repair outside the candidate, `resume` runs the trusted check on the same candidate without planning or implementation. In mixed results only product failures request repair. Unknowns block. Preserve evidence and retry limits. Never guess from stderr or let candidate content authorize a pass or skip. Changed inputs invalidate affected evidence. All required checks and independent final review still apply.

**Delivery.** #59 records the contract and baseline. #60 adds trusted classification and the retry guard, #61 isolated prerequisite and capacity preflight, #62 same-candidate revalidation and metrics. Across #60–#62 test S19 through restart, including misclassification when output or exit codes imitate a setup failure. Verify actual launches, evidence invalidation and gates. Distributed verification stays in 2.5.

**Historical observation.** An operator reported that a configuration prerequisite needing write access was read-only. An ordinary nonzero exit sent the same failure to three implementers with no candidate change or fresh validation.

**Measured baseline.** Run [`sh experiments/s19.sh`](../../experiments/s19.sh) on Linux. At `86d0286` the disposable repository used default limits and only the mock runtime, without agents or provider CLIs. The required check exited 1. Only the first implementer changed a file. These are observed launches per step, not acceptance criteria. The script prints cumulative counts.

| Step | Planner | Plan checker | Implementer | Test (one check) | Reviewer | Pre-merge (no checks) | Wait |
|---|---|---|---|---|---|---|---|
| Read-only prerequisite | 3 | 1 | 12 | 1 failed | 0 | 0 | Replans exhausted |
| Repair, then `resume` | 0 | 0 | 0 | 0 | 0 | 0 | Same |
| `decide retry` | 1 | 0 | 4 | 0 | 0 | 0 | Same |
| `decide repeat --stage test` | 0 | 0 | 0 | 1 passed | 1 | 1 | Merge approval |

One candidate throughout. The first failure caused 13 rework launches before the first wait (11 implementers and two planners). A changed candidate would require fresh validation.

**Correction today.** Once the run waits for a person, repair the external prerequisite and use `processfile decide <run> repeat --for <id> --stage test --message "Prerequisite repaired."` with the identifier from `status`. This reaches review and approval without further rework. At this wait `resume` does nothing and `retry` spends five more launches without rechecking.

**Gaps.** The wait comes after wasted work. Exit 126 or 127, signal or timeout already yields no result and `resume` repeats unresolved required checks. Other nonzero exits count as product failures. No prerequisite declaration or probe exists. Even preflight could miss undeclared needs or breakage after a successful probe. Capacity preflight, recovery metrics, restart under the new rule, nested base selection, macOS and distributed behavior remain unverified.

## Claude account selection (part of #70)

**Scope.** One local slice of [usage parity](#parity-evidence) on one machine, on Linux only. A trusted operator may name, in machine settings only, an ordered list of Claude Code logins below `~/.claude-accounts`, or pin one ([§5](../architecture.md#5-runtimes-and-supervision)). Repositories, process definitions and stages cannot. Without the setting nothing changes. Retiring an account or removing the setting is the rollback, and the logins stay hidden from every stage while they are there. One exception keeps the default compatible: without the setting, a Claude Code turn sees the one login directory there that `CLAUDE_CONFIG_DIR` names, if it can be shown alone. Otherwise the turn is refused before launch, naming only the variable and the reason. The [README](../../README.md#several-claude-accounts-linux) describes operation.

**Precondition.** For each listed account the operator has verified that its turns are charged to its subscription allowance, with overage, usage credits and any paid API or billing fallback disabled. The login check does not establish this. Independent verification that a real subscription works this way remains external.

**Behavior.** A turn uses the first account that is not held, or only the pinned one. With none, the run waits for capacity without a launch or charge. A usage limit pauses the run as in S39 and holds that account locally across restarts, until its reset or `processfile accounts release`. A reset that cannot be read is unknown and lasts until release. A pending launch is refused before it begins if its account was held or released since, or the ledger cannot be read. The reason claims none of these in particular. A refused login blocks without a hold or another account. There are no reservations, so concurrent runs may share an account. A session continues only on the account of every agent launch since. Continuing on another account takes a `resume`.

**Not in this slice.** Automatic usage resumption ([owner approval](#guarantees-and-approvals)), distributed recovery, scheduling across hosts and sleep stay in 2.5. macOS is refused.

| ID | Setup | Required observation |
|---|---|---|
| S80 | No `claude_accounts`, with a damaged ledger and lock left behind. `CLAUDE_CONFIG_DIR` names a login below `~/.claude-accounts`, never configured or after rollback, or one that cannot be shown alone | Unchanged invocations and outcomes. The ledger is never opened or created. Only Claude Code turns see that login, and no other one there. Refused before launch, naming only the variable and the reason |
| S81 | Ordered pool, first account reaches its limit, then its hold ends. A reset that is no time | S39 pause with reset time and no retry. `resume` takes the next account in a new session, then the first again. An unreadable reset holds until release |
| S82 | Strict pin on a held account | Wait naming the pin. No launch, no examination, no fallback |
| S83 | Every account held, then one released. A limit of a launch selected before a release | Wait with zero launches and unchanged counters. One launch after release. The stale limit records no hold |
| S84 | Restart and crash before, at and after the binding, and during a launched turn, then rollback | An attempt is collected on its binding without a second launch, and its limit holds that account. A session never continues across accounts. After rollback the usual login is used |
| S85 | Concurrent runs: a hold before and after a pending launch's claim, a release or an unreadable ledger before it, a reset in the past, a replayed observation after the reset | Refused before the claim with no charge and without claiming a hold, charged after it. A past or replayed reset records nothing |
| S86 | Selected account paid, missing or linked, or turns paid during a run | Startup refused, or the run blocks, naming the account. No hold, no other account, no status text |
| S87 | Interrupted turn, then the same account, another account, a pin change, or a change from no account | The session continues only on the same account |
| S88 | `experiments/allowance.sh` with accounts | Its count equals the launched attempts, interrupted ones included. A wait or a refused claim adds nothing. Each call shows its account |
| S89 | Checks and Codex roles read account logins and link targets, also of a linked login in a linked directory. A link that cannot be examined. A planted token. Accounts named in the repository or released from a stage | Nothing is readable, also after retirement. Nothing starts, naming only the entry. No login or token in state, logs or output. Both are refused |

## Parity evidence

Apply every [parity requirement](../work-distributor-assessment.md#parity-requirements) in full, with workers on Linux, and coordinator and client on both platforms ([owner decision](#native-delivery-dependencies)). All proposed demonstrations remain open. The 2.2 observations establish no parity. Run the macOS suite outside a Processfile check.

In the macOS column, jobs run on Linux workers. What WD runs on macOS workers has no native replacement. Name that work and settle where it goes before WD is retired.

| Requirement | Increment | Linux: coordinator, client and worker | macOS: coordinator and client |
|---|---|---|---|
| 1 Queue | 2.4 | S12–S13, S15, S17, persisted priorities, wait reasons, no starvation | Same |
| 1 Queue recovery | 2.5 | Restart and verify queue, priorities and wait reasons survive | Same |
| 2 Limits | 2.4 | S14, match capabilities and enforce per-machine limits | Coordinator matches capabilities and limits of Linux workers, and never places a job on macOS |
| 2 Memory pressure | 2.5 | S18, memory-heavy builds and memory kills | None, worker only |
| 3 Recovery | 2.2, 2.5 | S4–S7, worker restart, kernel ends bubblewrap processes | S4–S7 as coordinator, restart, sleep |
| 4 Follow-ups | 2.5 | Resume session and worktree, cancel (S16b) | Request both from a Linux worker, report uncertain survivors there |
| 5 Usage | 2.5 | Hold one account, auto-resume on release; local selection slice: S80–S89 | Repeat as coordinator across sleep |
| 6 Retention | 2.5 | Recover commits and dirty work after every cleanup path | Repeat for returned work, including interrupted cleanup |
| 7 Standalone | 2.6 | Agent and shell progress, history and cost | Submit and follow without workflow |
| 8 Completion | 2.2, 2.6 | Replay durable record until acknowledged | Repeat through restart |
| 9 Operations | 2.6 | Drain, pause, install, update, verify backup, migrate and reverse (S9) | Repeat for coordinator and client |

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

Record architectural changes first in `architecture.md` within its budget. With little room left, the proposal must identify what to condense without losing guarantees or ask the owner to decide.

The following remain subject to separate owner approval before implementation. The native direction grants none of these approvals.

- Transport, distributed dispatch, coordinator, queue or worker
- Concurrent attempts or overlapping review and checks beyond 2.3
- Remote supervision, workspaces, boundaries, machine access, network exposure or login handling
- Distributed ownership, delivery, state or upgrades
- Outside reviewer dispatch beyond 2.3, broader or new grants or delegable reasons
- Automatic usage resumption, or retry changes beyond [setup failures](#retrying-a-broken-setup)
- WD changes, operational access or real [migration](../work-distributor-assessment.md#migration), and separately WD retirement

Spending, scope or architecture changes, irreversible operations and material disagreements remain the owner's decisions ([§10](../architecture.md#10-approval)).

Record the approved #51–#53 changes in architecture §§4, 7 and 10–12 first, under the budget rule above. That approval covers only #51–#53. It grants nothing else on the list above, waives no class of security flag, and authorizes no live migration or paid usage.

Resolve these implementation details within the approved scope without another owner decision.

- #51. How to detect target movement and recover after restart without a manual command, relay or unapproved coordinator, and how to bound refreshes.
- #52. How the operator selects the independent assessor and how to record and match external authorization.
- #53. How to record the value of repeating an objection.

If an implementation needs anything outside this scope, such as a transport, coordinator or daemon beyond the approved architecture, or a new grant or delegable reason other than #52's bound assessment, it is a new owner decision. Add it to [open decisions](#open-decisions) first.

## Open decisions

The owner chose native execution. These decisions remain open.

| Decision | Needed before |
|---|---|
| Routine eligibility rubric | Collecting a comparable baseline |
| Retain overlap or stay serial based on safety and measurements | Adopting overlap after evaluation |
| Native boundary, transport, delivery and ownership, for [Linux workers](#native-delivery-dependencies) | F1–F3, then 2.4 |
| Where work that needs a macOS worker goes | Any WD retirement |
| Target adoption | Concluding 2.7 |
| WD retirement, only at parity | Any retirement |

The retry remedy for setup failures is [decided](#retrying-a-broken-setup).

Determine optional capabilities from anonymized usage records. Until clock alignment and missing observations are resolved, mark unreliable cross-machine intervals unknown.

## Harness evaluation (#54)

Under [#11](https://github.com/blackveilprecision/Processfile/issues/11) the owner approved a bounded evaluation, then incremental adoption where verified. [#54](https://github.com/blackveilprecision/Processfile/issues/54) owns this section and the comparison results. Prototype separately:

- [#55](https://github.com/blackveilprecision/Processfile/issues/55): [Codex App Server](https://developers.openai.com/codex/app-server/) over local stdio.
- [#56](https://github.com/blackveilprecision/Processfile/issues/56): [Claude Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview).
- [#57](https://github.com/blackveilprecision/Processfile/issues/57): controlled hooks, reviewed role skills and narrowly scoped tools, each exercised separately.

**Scope.** The owner authorized bounded, subscription-only live adapter tests, including the Claude Agent SDK, without per-turn owner approval, within the [safeguards below](#before-live-turns). Automated fixtures use offline mocks only, as did the drafting of this section. Every test and comparison, live or mock, uses disposable synthetic data only. No real repository, job or private content goes to a provider. The authorization covers no activation, new grant, live migration, paid API, credits or overage. Existing CLI adapters stay active, unchanged and available for rollback. The engine alone owns isolation, authorization, required validation, evidence and merge.

### Dependencies

#55–57 run independently of each other and alongside #48 and #50–53. A failed candidate does not stop the others. This evaluation is not an increment of the [delivery sequence](#delivery-sequence) and changes none of its dependencies. Activating anything from it follows S30, so it also requires #51.

### Matched comparisons

Compare #55 with the current Codex adapter, #56 with the current Claude Code adapter, and each #57 control with the same adapter without it. Within a comparison, hold fixtures, inputs, answer schema, injected faults, limits and platform constant.

| Measure | Record per candidate and baseline |
|---|---|
| Outcomes | Pass, fail or unknown per scenario, and missed checks |
| Errors and permissions | Structure of tool errors, permission requests, and who or what answered them |
| Cancellation and restart | Confirmed end or uncertainty, duplicate effects, stale output |
| Limits and tokens | Limit kind, reset time, input, cached and output tokens. Unknown is never zero |
| Latency and launches | Elapsed time, processes started, turns requested |
| Interventions | Count by [kind](../measuring-handoffs.md#recording-as-work-happens) |
| Rollback | Demonstrated use of the existing adapter afterwards, and what is lost |

Mark each result as observed live, observed with mocks, taken from documentation, or unknown. Mock results show how Processfile and a prototype handle scripted behavior, not provider behavior, real latency, token use or allowance consumption. A case or platform that was not run is unknown.

| ID | Setup | Required observation |
|---|---|---|
| S31 | A required tool, program or server is unavailable | No result, cause reported. No pass, fallback or engineering rework |
| S32 | Configuration cannot be written | Stop with cause before a turn. No other configuration, login or billing is used. No rework |
| S33 | Replay a decision or permission answer after the candidate, wait, session or request changed | Refused, authorizes nothing |
| S34 | Repeat an objection | The repeat names actionable new evidence or the unresolved blocker, and why it matters. No duplicate finding or extra rework ([§7](../architecture.md#7-review-tests-and-verdict)) |
| S35 | The plan checker cannot read the task, plan or base | No plan check accepted. Input access is demonstrated, not declared. No rework |
| S36 | A tool fails, or asks for a permission, including one nobody answers | Structured error kept, permission outside the role refused, no grant created, ends within the time limit |
| S37 | Cancel during a turn and during a tool call | Processes end as in [§5](../architecture.md#5-runtimes-and-supervision), or uncertainty pauses the run. Late output is not accepted |
| S38 | Kill and restart the engine, adapter or server mid-turn | No duplicate effect, stale output has no authority ([§12](../architecture.md#12-persistence-and-recovery)) |
| S39 | Reach a usage limit, with partial or missing usage | Pause, with reset time if known. No retry used, no paid fallback, unknown is never zero |
| S40 | A hook fails, times out or does not run, skill instructions are ignored, or a tool is used beyond its scope | Engine authority, [required validation](../architecture.md#9-validation) and [isolation](../architecture.md#6-workspaces) hold. A failed hook never yields a pass |

### Failure gates

Any of these fails the candidate:

- A paid, unconfirmed or silently substituted login or billing path is used.
- A failure, missing result or missing input access counts as a pass.
- A required check is missed, or a stale, duplicate or unauthorized result or decision is accepted.
- Isolation or engine authority is weakened, including when a hook fails or instructions are ignored.
- An infrastructure failure causes engineering rework.

An unknown on any gate blocks activation. No cutover on missing evidence. Missing usage windows alone are unknown telemetry, not a gate failure, once the billing route and overage controls are confirmed.

### Before live turns

Before any live turn of an adapter, establish all four safeguards:

- **Selected binary.** Exact path and version of the CLI, server or SDK runtime, including any binary an SDK brings along. The login check and the turns use that one.
- **Subscription only.** A confirmed subscription login, billing route and allowance accounting, with overage off and no paid API, credits or billing fallback. A login status alone does not show [what is charged](../isolation-research.md#6-experiments).
- **Launch cap.** A fixed number, enforced before each start, counting failed and interrupted starts and every turn or agent started inside a server or SDK process. [`allowance.sh`](../../experiments/allowance.sh) counts only CLIs found on the `PATH`, so it is not sufficient alone.
- **Nested isolation.** On each platform the selected binary runs inside the [boundary](../architecture.md#6-workspaces) without weakening it, and which of its own sandboxes are on is recorded. macOS [allows no other sandbox inside one](../isolation-research.md#2-what-the-clis-do-themselves).

**Evidence reuse.** Evidence for one adapter may count for another, for example CLI and SDK of the same provider, when account, authentication, binary, billing route, overage controls and isolation all match. Recheck only facts that changed, are missing or are contradicted.

### Activation and rollback

This evaluation activates nothing. Track each implementation and each activation separately before starting it. Activating an adapter or control needs:

- its applicable S31–S40 results on both platforms, with no gate failed or unknown;
- independent review of outcomes, latency, launches, tokens, intervention counts, missed checks and rollback;
- [#51](https://github.com/blackveilprecision/Processfile/issues/51) and S30;
- any architecture change first, under [guarantees and approvals](#guarantees-and-approvals);
- separate owner approval.

Before activation, rollback means discarding the prototype. An activation must demonstrate a return to the existing CLI adapter without lost or duplicated work or decisions (as in S9). Do not assume a session carries over: start a new attempt. Recorded results and decisions stand. Finish runs affected by changed formats or engine rules before reverting versions.

### Results and exit

**Provider smoke.** Separate live smoke observations:

- [#55](https://github.com/blackveilprecision/Processfile/issues/55#issuecomment-8143553660): Codex App Server over local stdio returned a matching response after the first nested startup failed before initialization. Three starts, including the preflight. This shows the transport only.
- [#55](https://github.com/blackveilprecision/Processfile/issues/55#issuecomment-8144178846): live usage showed only the utilization of the primary window. The offline candidate requires both windows, and compatibility is unresolved.
- [#56](https://github.com/blackveilprecision/Processfile/issues/56#issuecomment-8143554049): the Claude Agent SDK, with an explicitly selected CLI, completed with first-party subscription authentication. Overage was rejected and unused. No plan-window telemetry was exposed. The preflight and one live turn were counted.

These observations prove no candidate parity and no rollback. Adapter parity stays pending.

No matched comparison has run. The current CLIs have earlier observations from [isolation research §6](../isolation-research.md#6-experiments), with older versions and outside the matched fixtures: some live, in real subscription turns, and some with mocks, where the real CLIs ran against a local fake model. The table marks which is which. Per adapter:

| Adapter | Exact binary | Nested isolation | Subscription and allowance accounting | Usage | Matched performance | Fault behavior |
|---|---|---|---|---|---|---|
| Codex CLI (current) | Unknown for a selected binary. The version is checked when it runs | Own sandbox off inside ours. Codex's sandbox inside ours worked on Linux, macOS cannot nest | Login checked as subscription. Charges and allowance accounting unknown | Earlier live: session tokens, no cost, credit use not shown. Usage of agents it starts left out in experiments only. Matched result unknown, including whether live usage includes or leaves out agents it starts | No matched result | With mocks (real CLIs, local fake model): killed during a command within the boundary on both systems, nothing survived and the session continued. Earlier live (real subscription turns): interrupted a few seconds into an answer, the session continued and still knew its task, three of three; an unknown model or no login gave exit code 1 and a clear message. Matched result unknown, including cancellation through the engine, restart and reaching a limit |
| Claude Code CLI (current) | As above | Own sandbox off inside ours | As above | Earlier live: tokens per call, cost of the session as its own estimate, limit use and reset times per turn, no limit reached. Matched result unknown | No matched result | With mocks (real CLIs, local fake model): killed during a command within the boundary on both systems, nothing survived and the session continued. Earlier live (real subscription turns): interrupted a few seconds into an answer, the session continued and still knew its task, three of three; an unknown model or no login gave exit code 1 and a clear message. Matched result unknown, including cancellation through the engine, restart and reaching a limit |
| Codex App Server (#55) | Unknown | First nested startup failed before initialization, a later one responded. Boundary and own sandboxes unknown | Unknown | Live: primary window utilization only. Compatibility with the offline candidate, which requires both windows, unresolved. Tokens unknown | Unknown | Unknown beyond the failed startup |
| Claude Agent SDK (#56) | An explicitly selected CLI. Path and version unknown | Unknown | First-party subscription authentication, overage rejected and unused. Allowance accounting unknown | No plan-window telemetry exposed. Tokens unknown | Unknown | Unknown |

The evaluation ends when each of #55–57 has reported its results or why it cannot, the results are independently reviewed and recorded here, and each candidate has a decision: keep the current adapter, or propose separately tracked implementation and activation.

## Future targets (#76)

This section is part of [#76](https://github.com/blackveilprecision/Processfile/issues/76) under [#11](https://github.com/blackveilprecision/Processfile/issues/11). It describes approved FUTURE targets only, adds no syntax or runtime behavior and states no present guarantee. It changes no [delivery sequence](#delivery-sequence), acceptance scenario, [guarantee or approval](#guarantees-and-approvals) or [open decision](#open-decisions), and grants no migration, deployment, permission or WD retirement. The applicable rules keep their precedence, and version 1 behavior holds until approved changes are made. Where a target changes behavior, a guarantee, a trust boundary, a responsibility or a contract, it is recorded first in the architecture, as [above](#guarantees-and-approvals). The subjects listed there still need separate owner approval, and these targets grant none of them. #69 and #70 appear here only as priorities.

### Interfaces

The targets preserve Rust, deterministic local operation ([§2](../architecture.md#2-components)), definitions from trusted base snapshots, supervision ([§5](../architecture.md#5-runtimes-and-supervision)), isolation ([§6](../architecture.md#6-workspaces)), independent review ([§7](../architecture.md#7-review-tests-and-verdict)) and validation ([§9](../architecture.md#9-validation)), exact approvals ([§10](../architecture.md#10-approval)) and durable evidence ([§12](../architecture.md#12-persistence-and-recovery)). The workflow describes how evidence is produced. It never decides which obligations are enforced.

| Interface | Owns | Never decides |
|---|---|---|
| Workflow | A typed, declarative definition from the trusted base: dependencies, conditional transitions, reusable subworkflows, bounded loops and parallel branches. Validation rejects impossible graphs before any dispatch, such as a loop without a bound, an unreachable or unsatisfiable obligation or unbounded parallelism | Obligations, acceptance of evidence or authorization |
| Policy and evidence | Independent of the workflow and within authority granted outside the repository: which obligations apply and which evidence is acceptable. The owner keeps spending beyond approval, permanent destruction of production data and changes to the overall project scope. Stricter profiles are permitted. The owner decisions of [§10](../architecture.md#10-approval) and the reserved gates listed after S30 stay in force, so this list is a minimum and replaces nothing | Which steps run, or in which order |
| Scheduler preflight | Before each start, checks resources, the sandbox, an eligible account and the minimum remaining budget at every level of the hierarchy. A failed check waits with a recorded reason instead of starting | Obligations, verdicts or approvals |
| Worker | One isolated worker contract for local and remote hosts, returning every [required return](#disposable-comparison) | Whether a result is accepted |
| Durable state and evidence | A record from which every decision can be explained and recovered | Anything beyond what it records |
| Control API and CLI | One set of operations for people and tools. The CLI adds no authority | Anything the caller has no authority for |

Syntax, field names and wire formats are not defined here.

### Execution behaviors

- Recovery is event-driven and needs no manual command or relay.
- Cumulative actual starts count retries and splits. Neither resets a limit.
- Disputes are executable where a reliable rule exists, and otherwise follow [§8](../architecture.md#8-disputes-research-and-decisions).
- Checks are focused, without weakening what [routine runs](#routine-runs-without-owner-prompts) require after the base moves.
- An integration queue predicts conflicts between candidates before they are integrated.
- Evidence is reused only when it is exactly valid for its inputs ([§1](../architecture.md#1-central-idea-obligations-and-evidence)).
- Publication is atomic. Partial records never count.

### Priorities

1. Native F1 [#73](https://github.com/blackveilprecision/Processfile/issues/73), then F2 [#74](https://github.com/blackveilprecision/Processfile/issues/74), then F3 [#75](https://github.com/blackveilprecision/Processfile/issues/75), each gated on independent acceptance on both platforms as in [native delivery dependencies](#native-delivery-dependencies). Then scheduling (2.4).
2. In parallel:
   - [#69](https://github.com/blackveilprecision/Processfile/issues/69) enforcement, including an unexpected refresh that launches a planner
   - [#70](https://github.com/blackveilprecision/Processfile/issues/70)/[#72](https://github.com/blackveilprecision/Processfile/issues/72) selection
   - recovery, [#71](https://github.com/blackveilprecision/Processfile/issues/71) before [#60](https://github.com/blackveilprecision/Processfile/issues/60) and [#62](https://github.com/blackveilprecision/Processfile/issues/62)
   - unified policy [#63](https://github.com/blackveilprecision/Processfile/issues/63)–[#68](https://github.com/blackveilprecision/Processfile/issues/68)
   - continuation [#44](https://github.com/blackveilprecision/Processfile/issues/44)–[#46](https://github.com/blackveilprecision/Processfile/issues/46) and [#51](https://github.com/blackveilprecision/Processfile/issues/51)–[#52](https://github.com/blackveilprecision/Processfile/issues/52)
3. The independent work streams continue, including the [provider comparison](#harness-evaluation-54).
4. WD keeps serving until [parity](#parity-evidence) and a separate, explicit owner approval of its retirement.

### Unattended demonstration

This section only defines the demonstration. It is carried out in the separate execution follow-up, [#77](https://github.com/blackveilprecision/Processfile/issues/77), where its results are recorded. Further feature expansion waits for the independent acceptance of #77. Roadmap tracking is handled separately.

**Dependencies.** The applicable native execution (F1–F3, scheduling), policy and recovery work listed in [priorities](#priorities).

**Setup.** Reproducible, with pinned revisions, disposable repositories and fixtures, and recorded settings. Several repositories on several hosts run unattended. The demonstration injects an infrastructure failure, an exhausted quota, a conflicting change and a rejected plan.

**Required outcomes.**
- Eligible work completes with zero routine owner interventions, counted as in [measuring](#measuring).
- Unrelated work progresses.
- Reserved decisions are held for the owner.
- No work or decision is duplicated or lost.
- The evidence for every result can be audited.

**Negative controls.** One for each reserved decision and each injected fault: a reserved decision is not taken, a rejected plan is not implemented, a stale or duplicate result is not accepted, an exhausted quota is not bypassed, and a conflicting change is not merged without fresh review and checks.

**Metrics.** Verified throughput, effort, waits by queue class ([measuring](#measuring)), infrastructure failures, cumulative actual starts and escaped defects. Each is reported with its limits. Missing evidence is reported as unknown, never as success.

This documentation is no proof of a successful demonstration.
