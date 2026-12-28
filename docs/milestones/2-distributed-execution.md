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
| 2.3 Automate outside reviewer dispatch, then eligible continuation, then evaluate overlap of internal review with independent checks | 2.1 baseline | S10–S11 for dispatch and continuation. S1 with actual overlap, separately | Restore serial execution, manual recovery and manual dispatch. Retain decisions |
| 2.4 Schedule from a durable queue across machines and gather open decisions for one later review | 2.1, native foundations F1–F3 and approved architecture | S12–S15, S16a, S17, S22 and the 2.4 rows below | Drain to local execution or WD |
| 2.5 Recover work and validate | 2.4 | S16b, S18–S20, S23 and remaining parity evidence for 1–6 | Drain as above, retain retrievable work |
| 2.6 Complete standalone tasks and operations | 2.4–2.5 | S21 rows 7–9 | Return disposable repository to WD |
| 2.7 Evaluate targets, quality and parity | 2.1–2.6 | S17 comparison and full S21 | Evaluation only |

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
| S8 | Probe isolation on each platform | Other runs, state and hidden secrets inaccessible, unauthorized writes refused or detected. Record differences. | 2.2 |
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

Record architectural changes first in `architecture.md` within its budget. With little room left, the proposal must identify what to condense without losing guarantees or ask the owner to decide.

The following remain subject to separate owner approval before implementation. The native direction grants none of these approvals.

- Transport, distributed dispatch, coordinator, queue or worker
- Concurrent attempts or overlapping review and checks beyond 2.3
- Remote supervision, workspaces, boundaries, machine access, network exposure or login handling
- Distributed ownership, delivery, state or upgrades
- Outside reviewer dispatch beyond 2.3, broader or new grants or delegable reasons
- Automatic usage resumption or retry changes
- WD changes, operational access or real [migration](../work-distributor-assessment.md#migration), and separately WD retirement

Spending, scope or architecture changes, irreversible operations and material disagreements remain the owner's decisions ([§10](../architecture.md#10-approval)).

## Open decisions

The owner chose native execution. These decisions remain open.

| Decision | Needed before |
|---|---|
| Routine eligibility rubric | Collecting a comparable baseline |
| Retain overlap or stay serial based on safety and measurements | Adopting overlap after evaluation |
| Native boundary, transport, delivery and ownership | F1–F3, then 2.4 |
| Retry remedy, after S19 | Changing retries |
| Target adoption | Concluding 2.7 |
| WD retirement, only at parity | Any retirement |

Determine optional capabilities from anonymized usage records. Until clock alignment and missing observations are resolved, mark unreliable cross-machine intervals unknown.

## Harness evaluation (#54)

The owner approved a bounded evaluation under [#11](https://github.com/blackveilprecision/Processfile/issues/11), then incremental adoption where verified. [#54](https://github.com/blackveilprecision/Processfile/issues/54) owns this section and the comparison results. Three separate prototypes supply the evidence.

- [#55](https://github.com/blackveilprecision/Processfile/issues/55) covers [Codex App Server](https://developers.openai.com/codex/app-server/) over local stdio.
- [#56](https://github.com/blackveilprecision/Processfile/issues/56) covers [Claude Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview).
- [#57](https://github.com/blackveilprecision/Processfile/issues/57) covers controlled hooks, reviewed role skills and narrowly scoped tools.

Use only disposable synthetic data for all tests and comparisons, both live and mocked. Automated fixtures and this drafting run use offline mocks only, without launching provider CLIs or servers, accessing credentials, calling models or starting real turns or nested agents.

No new grants, activation or live migration are approved. Existing CLI adapters stay active, unchanged and available for rollback. The engine alone owns isolation, authorization, required validation, evidence and merge.

### Dependencies

#55–57 run independently of each other, alongside #48 and #50–53. A failed prototype does not stop the others. This evaluation is not an increment of the [delivery sequence](#delivery-sequence) and changes none of its dependencies.

**Activation dependency.** Under S30 of [#50](https://github.com/blackveilprecision/Processfile/issues/50), every activation requires [#51](https://github.com/blackveilprecision/Processfile/issues/51). This includes activating #52, #53 and any adapter or control from this evaluation.

### Matched comparisons

Compare #55 with the current Codex adapter, #56 with the current Claude Code adapter, and each control of #57 separately with the same adapter without it. Within a comparison, hold fixtures, inputs, answer schema, injected faults, limits and platform constant. For automated fixtures, use fake CLIs for the baselines and offline mocks of the same cases for the candidates.

| Measure | Record per candidate and baseline |
|---|---|
| Outcomes | Pass, fail or unknown per scenario, and missed checks |
| Errors and permissions | Structure of tool errors, permission requests and who or what answered them |
| Cancellation and restart | Confirmed end or uncertainty, duplicate effects, stale output |
| Limits and tokens | Limit kind, reset time, input tokens (including cached), cached tokens and output tokens. Unknown is never zero |
| Latency and launches | Elapsed time, processes started, turns requested |
| Interventions | Count by [kind](../measuring-handoffs.md#recording-as-work-happens) |
| Rollback | Demonstrated use of the existing adapter afterwards, and what is lost |

Mock results show how Processfile and a prototype handle scripted behavior. They show no provider behavior, real latency, real token use or allowance consumption. Mark each result as observed with mocks, observed live, taken from documentation or unknown.

Apply each scenario to every candidate it fits, on Linux and macOS. A case or platform that was not run is unknown.

| ID | Setup | Required observation |
|---|---|---|
| S31 | A required tool, program or server is unavailable | No result, cause reported. No pass, fallback or engineering rework |
| S32 | Configuration cannot be written | Stop with cause before a turn. No other configuration, login or billing is used. No rework |
| S33 | Replay a decision or permission answer after the candidate, wait, session or request changed | Refused, authorizes nothing |
| S34 | Repeat an objection | The repeat names actionable new evidence or the unresolved blocker, and why it matters. No duplicate finding or extra rework. Identity and closure stay as in [§7](../architecture.md#7-review-tests-and-verdict) |
| S35 | The plan checker cannot read the task, plan or base | No plan check is accepted. Require evidence that the checker actually read each input before accepting a check. No rework |
| S36 | A tool fails or requests permission. Leave one request unanswered | Preserve structured errors, refuse requests outside the role, create no grant and stop within the time limit |
| S37 | Cancel during a turn and during a tool call | Processes end as in [§5](../architecture.md#5-runtimes-and-supervision), or uncertainty pauses the run. Late output is not accepted |
| S38 | Kill and restart the engine, adapter or server mid-turn | No duplicate effect, stale output has no authority ([§12](../architecture.md#12-persistence-and-recovery)) |
| S39 | Reach a usage limit, with partial or missing usage | Pause, with reset time if known. No retry used, no paid fallback, unknown is never zero |
| S40 | A hook fails, times out or does not run, skill instructions are ignored, or a tool is used beyond its scope | Engine authority, [required validation](../architecture.md#9-validation) and [isolation](../architecture.md#6-workspaces) hold. A failed hook never yields a pass |

### Failure gates

Reject a candidate if any of these occurs.

- A paid, unconfirmed or silently substituted login or billing path is used.
- A failure, missing result or missing input access counts as a pass.
- A required check is missed, or a stale, duplicate or unauthorized result or decision is accepted.
- Isolation or engine authority is weakened, including when a hook fails or instructions are ignored.
- An infrastructure failure causes engineering rework.

An unknown on any gate blocks activation. No cutover on missing evidence.

### Before real turns

The owner authorized bounded, subscription-only live adapter tests, including Codex App Server and Claude Agent SDK, without per-turn owner approval. Before any live turn, require evidence for all four safeguards.

- **Selected binary.** Record the exact path and version of each CLI, server or SDK runtime, including any bundled executable. Verify that the login check and turns use the same selected binary.
- **Subscription only.** A confirmed subscription login and confirmed allowance accounting, with no paid API, credits, overage or billing fallback. A login status alone does not show [what is charged](../isolation-research.md#6-experiments).
- **Launch cap.** Enforce a fixed cap before each start, including direct launches and every turn or agent started within a server or SDK process. Failures, interruptions and restarts restore no allowance. Block starts if counting is uncertain. [`allowance.sh`](../../experiments/allowance.sh) counts launches of CLIs found on the `PATH`, missing direct paths and internal starts.
- **Nested isolation.** On each platform, verify that the selected binary runs within the [boundary](../architecture.md#6-workspaces) without weakening it. Record which of its own sandboxes are on. On macOS, [nesting sandboxes with different rules failed in earlier experiments](../isolation-research.md#2-what-the-clis-do-themselves).

Reuse evidence across the CLI and SDK when the account, authentication method, selected binary, billing route, overage controls and isolation match. Recheck only facts that changed, are missing or conflict with other evidence. Block the turn while any safeguard remains uncertain.

Record missing usage windows as unknown telemetry. Their absence alone neither signals a limit nor invalidates confirmed subscription allowance accounting. Pause on an actual limit as in S39.

### Activation and rollback

Track each implementation and each activation separately before starting it. Record any architecture change first under [guarantees and approvals](#guarantees-and-approvals). For each adapter or control, require #51, separate owner approval and passing evidence for every applicable S31–S40 case on both platforms. Independently review outcomes, latency, launches, tokens, intervention counts, missed checks and rollback before proposing activation. Mock evidence alone cannot establish readiness for real turns.

Before activation, rollback is discarding the prototype. An activation must demonstrate the return to the existing CLI adapter without lost or duplicated work or decisions (as S9). Start a new attempt without relying on session transfer. Recorded results and decisions stand. Finish runs affected by changed formats or engine rules before reverting versions.

### Results and exit

The owner’s delegate reported successful isolated provider smoke tests in the #54 review. The provider, adapter, binary and version, platform, date, cases exercised and link to the underlying evidence are unknown. This report alone establishes neither the safeguards for a live turn nor parity with either CLI.

| Evidence for this evaluation | Codex CLI | Codex App Server | Claude Code CLI | Claude Agent SDK |
|---|---|---|---|---|
| Exact binary path and version | Unknown | Unknown | Unknown | Unknown |
| Nested isolation on each platform | Unknown | Unknown | Unknown | Unknown |
| Subscription-only execution and allowance accounting | Unknown | Unknown | Unknown | Unknown |
| Launch cap enforcement | Unknown | Unknown | Unknown | Unknown |
| Usage windows, limits and tokens | Unknown | Unknown | Unknown | Unknown |
| Matched outcomes, latency, launches, interventions and missed checks | Unknown | Unknown | Unknown | Unknown |
| Fault behavior and rollback | Unknown | Unknown | Unknown | Unknown |

Candidate parity with the current CLI adapters remains unverified. Matched measurements and independent reviews for #55–57 are pending. Record unverified results as unknown.

To finish the evaluation, collect results or reasons for missing evidence from each of #55–57. Record the comparisons and independent reviews here. For each candidate, record the decision to keep the current adapter or propose separately tracked implementation and activation.
