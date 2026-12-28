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
  each passed 77 tests. Nine cases failed when the numbered fixtures were
  first run against the previous adapter, including a complete read rejected
  and a raw display accepted without structured evidence. Tests cover
  mismatched paths, sessions, IDs, counts and bytes, ambiguous results,
  restricted and truncated reads, clean exit 2.5 seconds after the result,
  delayed nonzero and signal exits, timeout, cancellation and failure to
  confirm termination.
  In the original suite, changing the refusal to an answer and disabling the
  evidence check locally failed six tests. Both changes were reverted.
  The empty input regression also failed before preflight rejected that case.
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

## Matched cases

Each CLI run used the unchanged greeting real.yaml, prompts, task and the
repository fake agents. SDK calls reused the first successful plan prompt,
schema and task file. Each scripted CLI Read used the task path in that
call's prompt. Schema and task text were checked against the baseline and
fixture respectively. Session IDs change on retry and persist on resume.

Cells give **outcome · elapsed ms · plan starts · input/cached/output tokens**.
Times are rounded harness wall time. CLI timing includes engine work, status
and the boundary. SDK timing covers in-process turns. These are not comparable
provider latencies. A dash means unknown. Interventions count plan pauses
requiring action, including a manual resume or fixing setup. All SDK
interventions are unknown because the SDK runs without an engine.

| Case | CLI | CLI interventions | SDK |
|---|---|---:|---|
| Answer | completed · 408 · 1 · 1206/1000/52 | 0 | answered · 11 · 1 · 1206/1000/52 |
| No read | completed · 405 · 1 · 1206/1000/52 | 0 | unknown · 3 · 1 · 1206/1000/52 |
| Prose only | retries exhausted · 432 · 2 · 2412/2000/104 | 1 | incomplete · 3 · 1 · 1206/1000/52 |
| Rejected, then resumed | usage limit then completed · 564 · 2 · 1306/1000/72 | 1 | usage_limited then answered · 9 · 2 · 1306/1000/72 |
| Overage | usage limit · 295 · 1 · 1206/1000/52 | 1 | usage_limited · 2 · 1 · — |
| Unknown failure | blocked · 290 · 1 · — | 1 | unknown · 3 · 1 · — |
| Missing executable | refused before run · 89 · 0 · — | 1 | infrastructure · 0 · 0 · — |
| Unwritable configuration | — | — | infrastructure · 0 · 0 · — |

CLI starts exclude login/version probes and the unscripted check_plan pause
after plan completion. The greeting retry limit is one. CLI totals sum the
Claude output records from inspect. SDK totals use the last result per
session. The SDK stopped at overage before usage arrived. The fake CLI
ignores configuration, so that case has no CLI measurement.

**Missed checks.** Across started cases the CLI examines a synthetic
subscription and applies the engine boundary but misses input-read verification
and account launch accounting. The SDK checks read evidence before accepting
an answer but misses login examination, engine isolation and account-wide
accounting. Its local slots only simulate an allowance. On setup failure no
turn or read occurs. Missing executable, missing helper and invalid config
preflight tests recorded zero SDK starts, slots and answers, with no rework.

**Rollback passed.** In a fresh project the SDK returned unknown. HEAD,
working tree status including ignored files and the empty engine state
directory listing were unchanged. The CLI then completed the same plan in
one start without a switch, state transfer or migration.

## Limits and follow-up

Subscription eligibility, billing, actual allowance enforcement, real binary
compatibility, real latency and tokens, cumulative reporting on a real resume,
nested SDK isolation and real process-tree termination remain unknown.
Cancellation used the SDK fake only. CLI cancellation was outside the matched
comparison. Resolve the [five blockers](README.md#first-party-support-and-billing)
and independently review before considering a real turn.

Before running the separate trusted check, the run owner should ensure that
its inherited PATH also resolves the refusal stubs. The unmodified
`scripts/check.sh` includes login probes with empty configuration directories
and runs neither this guard nor these npm tests. The reviewer should repeat
the guarded prototype checks before approval.
