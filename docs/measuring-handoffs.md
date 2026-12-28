# Measuring handoffs offline

For [Milestone 2, S1 and S2](milestones/2-distributed-execution.md#measuring), start with the [synthetic inputs](../examples/handoffs). Run from the repository root.

```sh
cargo run --locked --example processfile-handoffs -- \
  --metrics examples/handoffs/metrics.json \
  --observations examples/handoffs/observations.jsonl \
  --since 2026-01-01T00:00:00.000Z --until 2026-01-03T00:00:00.000Z --runs
```

Omit `--observations` to see what exports alone support. The example is opt-in. A default installation still installs only `processfile`. The example reads only the supplied files, uses an in-memory date parser and writes JSON to stdout.

## Private collection

Before starting, agree on the UTC period, scope of work, routine eligibility rubric, complexity and risk levels, capacity unit (for example concurrent slots), quality safeguards and follow-up window. Keep these fixed within comparisons. Capture every run, including unsuccessful and unfinished work. Keep files and diagnostics outside the repository in a private directory with restrictive permissions. For example, from that directory, after arranging access to the intended metrics collection:

```sh
umask 077
processfile metrics --json > local.json
processfile metrics --from local.json --from elsewhere.json --json > combined.json
```

The first command after umask reads local metrics. For offline work use existing copies. Combine overlapping exports with the second command if needed. Supply one version 1 or 2 export to `--metrics`. Repeated run IDs are rejected. Repeat `--observations` for separate files. Identical observations count once, including repeats across files. Inspect `duplicates` and `issues` before trusting any result. Input 0 is the export, observations and lines start at 1. Malformed input exits 2 without echoing values. An `unknown_run` is ignored, so check for typos.

**Keep --runs output private.** It includes run identifiers, candidate commits and the timeline in UTC epoch milliseconds. Match export attempts, waits and pauses to the observed entries by time, using input and line to locate the original. Segments are chronological. Share only reviewed default aggregates. Even a snapshot digest, small cohort, period or line reference may reveal activity. Never include job text, credentials, personal details or host names.

## Recording as work happens

Use one JSON object per line, blank lines allowed. Every record has `record` (one of the four types below) and `run` (export ID, 1–64 ASCII letters, digits, underscores or hyphens). Use UTC with exactly three fractional digits as in the example. Align clocks before collecting evidence. Leave uncertain time unknown.

* **point** — Include `candidate` (7–64 hex commit, same spelling throughout), `revision` (count candidates from 1), `what`, `event`, `at`, `actor`. Use positive `number` for each distinct check or request, including parallel work. Increment `try` for sequential retries of that number. Both default to 1 and must be 1 for readiness.
* **interval** — Include `from`, `to`, `class`, `basis` as below and `actor`. Include candidate and revision together when known. Use intervals for activity before a candidate exists, including plan decisions. Split waits and holds whenever conditions change.
* **run** — Once per run give `eligibility` (routine, not_routine, unknown), `complexity` and `risk` (low, medium, high, unknown), `capacity` (nonnegative integer or null), `quality` (accepted, reverted, regressed, unknown), `skipped_checks` (nonnegative count or null) and boolean `interventions_complete`. Use accepted only for an independently verified, accepted change with the agreed follow-up. Keep unavailable evidence unknown.
* **intervention** — Give `at` and `kind` for each actual owner action. Distinguish required personal gates (required_gate), required escalations (required_escalation), other routine actions (routine_action) and repeated approvals (repeated_approval). Choose one kind per action. Identical kind and millisecond within a run are indistinguishable. Set interventions_complete only if every action was captured. A wait or exported approval alone never establishes an intervention.

Actors are roles only — engine, agent, check, person, delegate, unknown. Record the following points as they happen.

| what | event in order |
|---|---|
| candidate | ready |
| review | requested, started, finished |
| check | started, finished |
| decision | requested, received, recorded, resumed |

Within a run, candidate and revision, ready precedes all other points. Events of one number and type follow the listed order, with all earlier tries first. Equal times are allowed. Missing intermediate events never excuse a reversal. Review and checks can overlap. Failed launches have no start. Even a succeeded attempt can contain downtime, and checks_not_passed can mean a check never ran. Never copy an attempt span as active.

For each uninterrupted stretch of a check or review, record both `started` and `finished`. On resumption keep the same `number` and `try`. Increment `stretch` (a positive integer defaulting to 1) on both endpoints. For example, for a review running 10:00–10:20 and 11:00–11:10, record the request once, the first pair with the default stretch and the second pair with `"stretch":2`. This gives 30 active minutes and one handoff. Only stretch 1 contributes handoff gaps. Later stretches must follow earlier ones and finish before any retry starts. Classify the interruption separately if known. Leave it uncovered otherwise.

| class | basis | Evidence |
|---|---|---|
| active | omit | Actual work outside review/check pairs |
| hold | required_decision, usage_limit, policy | Confirmed required wait |
| contention | full, reservation | All eligible hosts busy or justified reservation, including starvation prevention |
| capacity | no_suitable_host | No host can meet requirements |
| avoidable | missed_opening, excess_reservation, late_release | Confirmed dispatch delay |
| avoidable | handoff | Confirmed unnecessary delay transferring ready work, with no hold or competing work |
| unknown | queue, other | Queue with insufficient explanation, or other uncertainty |

Keep supporting host facts in separate private notes. Capture readiness, qualifying hosts, requested resources, free capacity, reservations and purpose, dispatch, actual and peak use, required headroom, release and follow-ups. Check timely release. A missed opening requires suitable space and no policy constraint. For excess reservations show blocked work and compare with actual demand plus headroom. For late release show what was blocked, when justification ended and when release occurred. Otherwise use unknown. The tool trusts classifications. Incorrect activity or holds can produce a false pass, and unrecorded work under avoidable time a false failure.

## Reading the report

* Count whole ended runs finishing in [since, until). Runs started before until and still open at that boundary contribute only incomplete counts and elapsed time through the earlier of the last observation in the export and until. Check outside_period and unreadable counts. The target covers only readable ended runs.
* Conflicting points or run records (`conflicting`), reversed order (`out_of_order`), a missing start or finish within a stretch (`unpaired_activity`), nonpositive intervals or observations outside inclusive run bounds dispute the whole run. Its elapsed time becomes unknown and observed gaps and queue measurements are withheld. Export facts remain. Conflicting run profiles become unavailable. Out-of-range interventions are excluded and remove intervention coverage. Other valid actions still count as a lower bound. Check covered and uncovered counts for both all and routine runs. Export approvals by person, delegate or policy are separate.
* Durations are milliseconds. At each instant in a run the first applicable class wins in table order except **unknown precedes avoidable**. Uncovered time is unknown. Active includes paired check and review work. E is elapsed_ms, C is classes.avoidable and U is classes.unknown. Coverage, confirmed_share and upper_share are (E−U)/E, C/E and (C+U)/E in parts per 10,000 rounded down. The [strict target](milestones/2-distributed-execution.md#measuring) uses exact integers. Zero E gives not_applicable with null shares.
* Queue is a separate union of contention, capacity, unknown/queue and avoidable dispatch delay, in that priority. Each part shows time beside active work. Never add it to elapsed classes. Null means no queue observed. Check with_queue and without_queue.
* Gaps measure readiness to first-try review request or check start, review request to start, and each successive decision step. Each kind reports complete pairs, union duration per run summed over runs and missing ends. A zero count cannot establish that a handoff never occurred. Different spellings of a commit split evidence. Export boundaries measure successful implementation end to the next review attempt record (including intervening checks, stopping at another plan or implementation), and closed wait or pause end to the next attempt record before another wait or pause. Missing successors count as not_found. Neither gaps nor boundaries classify elapsed time.
* Compare cohorts with matching snapshot, rules, complexity, risk, capacity and comparable safeguards. Inspect missing profiles, skipped-check coverage, missing turn evidence and current defects (last correction wins). Quality counts unique merged commits. For repeated commits within a group, reverted takes precedence over regressed, then accepted, then unknown. Daily rates divide accepted and accepted plus unknown by full period days. Avoid summing cohorts that share changes.
* Failed starts count not_started. Attempts beyond the first per stage are repeats. Immediately repeating a stage after not_started, interrupted, incomplete, usage_limited, blocked, no_capacity or refused counts as retry. Otherwise a plan or implementation following earlier success in that stage counts as rework. Other repeats are unattributed. These are proxies. Replans, refreshes and interruptions are cumulative export counters.

## Worked synthetic baseline

These two days demonstrate the arithmetic only. They establish no benchmark.

* **a1** runs 10:00–11:40 on January 1. Work before readiness takes 30 minutes. The check runs 10:30–10:40 and mock review 10:32–10:50. Their union is 10 + 18 − 8 = 20. Review queues for two minutes beside the check. The decision requested at 10:50 arrives at 11:20, is recorded at 11:30 and work resumes at 11:35 for five minutes. The six gaps in the order above are 0, 0, 2, 30, 10 and 5 minutes. Export boundaries are 10 and 5. Active totals 55, required hold 30, confirmed handoff delay 10 and unexplained resumption delay 5. Coverage is 95%. Exactly 10/100 fails.
* **c3** runs 09:00–09:50 on January 2. A failed plan start and retry leave one minute unknown. The 09:45–09:48 gap adds three. Active is 46, C is zero and even 4/50 passes. Implementation to review record is 10 minutes. **b2** has an open approval wait and is incomplete.
* **Together** E = 150, active = 101, hold = 30, C = 10, U = 9. Coverage is 9400. The range 666–1266 crosses 1000, hence inconclusive. Only a1 has observed queue time. Its low-complexity, low-risk, capacity-one routine cohort has one required gate, complete intervention coverage and zero skipped checks. The other ended run lacks this evidence. One accepted and one unknown merge yield 0.5–1 verified changes/day. Neither has recorded defects.
* **Exports alone** retain boundaries, approval, retry and merge facts. All 150 minutes are unknown, queue is null, coverage is zero and the result is inconclusive. No interventions are observed and neither ended run has coverage.
* **Threshold checks** in 100 minutes with 6 confirmed and 5 unknown, the range is 6–11%, inconclusive. Even 5 plus 5 is inconclusive because equality fails. With 9 confirmed and none unknown it passes. Duplicate observations change only the duplicate count.
