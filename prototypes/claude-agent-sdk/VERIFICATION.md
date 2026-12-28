# Offline verification, 2026-12-28

Linux, Node 22.22.1, npm 10.9.4, official SDK 0.3.358. All provider messages,
usage, logins and executable identities were synthetic. No real provider CLI,
server, account, credential or model was used. Independent review: pending.

## Commands and results

Use the [guarded sequence](README.md#reproduce-on-linux). Below, G is the
absolute path of guarded.sh set there. npm commands ran in this directory,
Cargo and project checks at the repository root.

- `sh "$G" sh -c 'command -v claude codex'` resolved both temporary stubs.
- `sh "$G" npm ci` installed 104 packages. The optional native CLI was absent.
- `sh "$G" npm test` and `sh "$G" bwrap --unshare-net --dev-bind / / npm test`
  each passed 92 tests. Tests cover mismatched paths, sessions, IDs, counts
  and bytes, CRLF, ambiguous and duplicate results, restricted, partial and
  truncated reads, conflicting reads, reused IDs (use, result, use, result
  and use, use, result), a symlinked input read by its given path and by its
  resolved alias, late evidence, clean exit 3 seconds after the result,
  nonzero and self-signalled exits after the result, deadline and
  cancellation between result and exit, a child that ignores SIGTERM and one
  that never exits.
- `sh "$G" cargo build --locked` passed.
- `sh "$G" npm run compare` passed all assertions below, including rollback.
- `sh "$G" cargo test --locked --all-features --test agents --test approval --test disputes`
  passed 11 agents, 23 approval and 31 dispute tests. In particular,
  `approval_that_was_overtaken_does_not_count_any_more` refused a stale wait,
  `failed_reconciliation_leads_to_one_alternative_and_then_to_a_person`
  exercised repeated objections, and
  `repeated_rejection_leads_to_a_new_plan_that_keeps_what_was_done`
  checked engine policy. The SDK passes repeated objections through with
  distinct request IDs and makes no policy decision.
- `sh "$G" sh scripts/check.sh` passed on Linux, including the paired demos.
  The unchanged architecture document triggered its existing size warning
  at 3,499 words, within the 3,500-word limit.

## Read evidence

The review reported numbered display text in 31 complete reads with CLI
2.1.352. The synthetic fixture pairs that display format with a top-level
`tool_use_result` for `alpha\nbeta\n` (three lines including the final empty
line). The installed SDK's `sdk.d.ts` declares this field as unknown on
`SDKUserMessage`. Its `sdk-tools.d.ts` describes the text variant of
`FileReadOutput`, including the optional `truncatedByTokenCap` flag.
The offline tests exercise this shape through the SDK. Compatibility with
the pinned SDK's expected CLI 2.1.358 remains unverified.

## Mutation checks

Each mutation was made in a temporary copy of the prototype with the
repository's `tests/fakes/none.sh`, run with `node --test --test-timeout=20000`
under the guard:

| # | Mutation | Failing tests |
|---|---|---:|
| 1 | Gate always open | 1 |
| 2 | Evidence reduced to any successful Read of the path | 41 |
| 3 | Byte comparison against the display text | 12 |
| 4 | Read ID uniqueness check removed | 2 |
| 5 | Kill deferral and exit wait removed | 30 |
| 6 | Deadline not applied after the result | 2, then a hung test cancelled 16 more |

Removing only the kill deferral failed the delayed clean exit and the
never-exiting child. In mutation 4 the use, use, result case fails; the use,
result, use, result case is also caught by rule b.

## Matched cases

Each CLI run used the unchanged greeting real.yaml, prompts, task and the
repository fake agents. SDK calls reused the first successful plan prompt,
schema and task file. Each scripted CLI Read used the task path in that
call's prompt. Schema and task text were checked against the baseline and
fixture respectively. Session IDs change on retry and persist on resume.

Cells give **outcome · elapsed ms · plan starts · input/cached/output tokens**.
Times are rounded harness wall time. CLI timing includes engine work, status
and the boundary. SDK timing covers in-process turns. These are not comparable
provider latencies. A dash means unknown. The SDK fake exits 50 ms after the
result unless stated.

| # | Case | CLI | SDK |
|---|---|---|---|
| 1 | Answered, full read | completed · 506 · 1 · 1206/1000/52 | answered · 60 · 1 · 1206/1000/52 |
| 2 | Answered without reading | completed · 511 · 1 · 1206/1000/52 | unknown · 52 · 1 · 1206/1000/52 |
| 3 | No structured output | retries exhausted · 523 · 2 · 2412/2000/104 | incomplete · 52 · 1 · 1206/1000/52 |
| 4 | Rejected, then continued | usage limit, then completed · 699 · 2 · 1306/1000/72 | usage_limited, then answered · 109 · 2 · 1306/1000/72 |
| 5 | Overage | usage limit · 395 · 1 · 1206/1000/52 | usage_limited · 2 · 1 · — |
| 6 | Unknown failure | blocked · 391 · 1 · — | unknown · 54 · 1 · — |
| 7 | Missing executable | refused before run · 124 · 0 · — | infrastructure · 0 · 0 · — |
| 8 | Unwritable configuration | not run: unknown | infrastructure · 0 · 0 · — |
| 9 | Partial read (`limit: 1`) | completed · 543 · 1 · 1206/1000/52 | unknown · 52 · 1 · 1206/1000/52 |
| 10 | Clean exit 3 s after the result | not matched: unknown | answered · 3003 · 1 · 1206/1000/52 |

**Pauses and refusals**, kept apart from interventions:

| # | CLI (`status --json` state and reason, or refusal) | SDK |
|---|---|---|
| 1, 2, 4, 9 | paused: check_plan, `codex` ended without a result. Harness artifact: the turn after the completed plan is unscripted | not applicable (no engine) |
| 3 | paused: plan, no retries left | not applicable |
| 5 | paused: plan, usage limit with reset time | not applicable |
| 6 | paused: plan, `claude` failed with exit code 1 | not applicable |
| 7 | refused with exit 2: `claude` does not run, no run created | not applicable |
| 8, 10 | not run | not applicable |

The SDK side reports the returned status and reason instead, for example
`unknown: missing read evidence` in cases 2 and 9.

**Interventions by kind** (`required_gate`, `required_escalation`,
`routine_action`, `repeated_approval`, per `docs/measuring-handoffs.md`) count
only actual owner actions. The harness scripts none. CLI: 0 of each kind in
every run case, observed with mocks; the harness performed no owner action.
SDK: unknown for each kind, because no engine was present that could ask for
one. The script computes interventions without reference to pauses or
refusals and asserts that the CLI counts stay 0 where a pause occurred.

CLI starts exclude login/version probes and the unscripted check_plan turn
after plan completion. The greeting retry limit is one. CLI totals sum the
Claude output records from inspect. SDK totals use the last result per
session. The SDK stopped at overage before usage arrived. The fake CLI
ignores configuration, so case 8 has no CLI measurement, and the CLI fake
exits at once, so case 10 is not matched.

**Missed checks.** In started cases the CLI examines a synthetic
subscription and applies the engine boundary but misses input-read
verification and account launch accounting. The SDK verifies read evidence
before accepting an answer but misses login examination and the isolation
boundary. Its local ledger is only a stand-in for account-wide launch
accounting. In cases 7 and 8 no turn started on the side that refused, so no
check was performed there. Missing executable, missing helper, unreadable
input and unwritable configuration recorded zero SDK starts, slots and
answers, with no rework.

**Unknowns per case.** Tokens of cases 5 to 8 on the SDK side, and of cases
6 and 7 on the CLI side. CLI cases 8 and 10. All SDK interventions.

**Rollback passed.** In a fresh project the SDK returned unknown. HEAD,
working tree status including ignored files and the empty engine state
directory listing were unchanged. The CLI then completed the same plan in
one start without a switch, state transfer or migration.

## Limits and follow-up

Subscription eligibility, billing, actual allowance enforcement, real binary
compatibility, real latency and tokens, cumulative reporting on a real resume,
whether a real CLI emits `tool_use_result` in the observed shape, real exit
timing after the result, nested SDK isolation and real process-tree
termination remain unknown.
Cancellation used the SDK fake only. CLI cancellation was outside the matched
comparison. Resolve the [five blockers](README.md#first-party-support-and-billing)
and independently review before considering a real turn.

Before running the separate trusted check, the run owner should ensure that
its inherited PATH also resolves the refusal stubs. The unmodified
`scripts/check.sh` includes login probes with empty configuration directories
and runs neither this guard nor these npm tests. The reviewer should repeat
the guarded prototype checks before approval.
