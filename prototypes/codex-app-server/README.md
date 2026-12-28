# Codex app-server offline evaluation

**For disposable fixtures only.** Processfile still uses its existing CLI adapters.
The adapter and transport compile only inside the integration tests. The only
executable target is a fake. There is no provider entry point, listener, CLI
fallback, engine change or activation path.

## Reproduce from the repository root

Use the project's Rust prerequisites with the locked dependencies already cached.
The temporary directory must have a canonical path composed of ASCII letters,
digits, slashes, periods, underscores and hyphens. The root check does not
build this package. Reviewers need to run the three checks separately.

```sh
cargo test --locked --offline --manifest-path prototypes/codex-app-server/Cargo.toml
cargo fmt --check --manifest-path prototypes/codex-app-server/Cargo.toml
cargo clippy --locked --offline --manifest-path prototypes/codex-app-server/Cargo.toml --all-targets -- -D warnings
```

Append `--test comparison -- --exact comparison --nocapture` to the test command
to print the comparison. The tests create their own input, homes, fake-only
search path and logs. The version and login probes use a Boundary prefix
of `/usr/bin/env -i` with explicit fixture assignments. This clears the
environment reaching the fake. It provides no filesystem or network isolation.

## Wire verification

This run prohibited web access and running a provider to generate a schema.
The implementer retrieved neither the [official guide][guide] nor the
[upstream README][upstream]. The coordinator of the run checked the
[guide] in a limited way and passed on these lifecycle facts: `initialize`
then the `initialized` notification; `thread/start` or `thread/resume`;
`turn/start`; `item/started` and `item/completed` notifications;
`turn/interrupt` with `threadId` and `turnId`, answered by an empty success
object; and a final `turn/completed` with status `interrupted`. The
implementation was checked against them: it sends `initialized` only after
the `initialize` response, starts or resumes a thread before `turn/start`,
follows items by those two notifications, sends `turn/interrupt` with both
IDs, relies on nothing in its answer, and reports `Reported` only after a
`turn/completed` whose status is `interrupted`. No retrieval date, revision
or field shape beyond these facts was passed on. Every other row stays
unknown, and so does compatibility with a real server.

[guide]: https://developers.openai.com/codex/app-server/
[upstream]: https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md

| Assumption in the fixture | Reference to check | Verified against source |
|---|---|---|
| `app-server`, local stdio, newline-delimited JSON-RPC without `jsonrpc` | [guide] | unknown |
| `initialize`, then the `initialized` notification | [guide] | the coordinator's limited check |
| `initialize.clientInfo`, `userAgent` | [guide] | unknown |
| `account/read`, `refreshToken: false`, `account.type: chatgpt` | [guide] | unknown |
| `account/rateLimits/read` and `account/rateLimits/updated`, primary and secondary `usedPercent`, `resetsAt`, credits `hasCredits`, `unlimited`, `balance` | [guide] | unknown |
| `thread/start` or `thread/resume`, then `turn/start` | [guide] | the coordinator's limited check |
| `thread/start` and `thread/resume` parameters `threadId`, model, cwd, never approve, read-only sandbox; `thread.id` in the result | [guide] | unknown |
| `turn/start` text input, `outputSchema`, `turn.id` in the result, response IDs and the order of other events | [guide] | unknown |
| `turn/interrupt` with `threadId` and `turnId`, answered by an empty success object | [guide] | the coordinator's limited check |
| `item/started` and `item/completed` notifications | [guide] | the coordinator's limited check |
| Item fields `threadId`, `turnId` and `item`; agentMessage text and phase, commandExecution command, status, exitCode, aggregatedOutput and commandActions, sub-agent item types | [upstream] | unknown |
| `thread/tokenUsage/updated`, `tokenUsage.total` inputTokens, cachedInputTokens, outputTokens | [guide] | unknown |
| A final `turn/completed` with status `interrupted` after an interrupt | [guide] | the coordinator's limited check |
| `turn/completed` fields `threadId` and `turn.id`, `turn.status` completed and failed, `error.codexErrorInfo`, usageLimitExceeded and reset fields | [upstream] | unknown |
| Command and file approval `decline`, legacy execCommandApproval and applyPatchApproval `denied`, unsupported requests including token refresh, permissions and tools get an error | [upstream] | unknown |
| Tool-call items `mcpToolCall` and `dynamicToolCall` with `id`, `status` and a structured `error` | [upstream] | unknown |
| Item statuses `inProgress`, `completed`, `failed`, `declined` | [upstream] | unknown |
| An explicit stdio listen flag, and a sandbox stricter than read-only | [guide] | unknown; none is sent |

## What the tests enforce

Admission defaults closed. Every attempt checks the selected absolute executable
and listed helpers by mode and SHA-256. The selected digest must also match
Cargo's fake. It checks configuration by creating and removing a temporary file,
refuses secret-like names and OPENAI_BASE_URL, and clears the child environment.
Only the fixtures supply containment, no-charge and remaining-turn markers.
The server must report a subscription, both usable windows and no credits.
One turn is charged immediately before sending and never refunded.

Missing helpers, unusable configuration, an unreadable input, malformed
transport, preflight timeout or unexplained failure yield Unknown with zero
turns, which the comparison maps to Blocked without rework. A completed turn
with a missing or malformed answer, a lost session or a turn timeout is
incomplete. Cancellation interrupts. Exhaustion pauses for usage, including
when a CLI limit precedes a timeout. Unsafe limit updates interrupt an active
turn. A resume that stops in preflight still names the continued thread.

**Transport.** Frames are limited to 16 MiB; the test sends an otherwise valid
notification over the limit. Each preflight request and the whole turn have
deadlines. A writer thread sends to the child through an unbounded queue. More
than 1024 messages that the writer has not handed over yield Unknown. A child
that stops reading only blocks that thread: the deadline kills the child and
waits at most 200 ms for the writer. A process that the child started may
still hold its stdin, so that the write does not fail; the writer is then left
to end with that process, and the result is not delayed. The test sends about
500 KiB of denials to a server that stops reading and whose descendant holds
stdin for up to 10 s; the run ends within the deadline, and the test then ends
the descendant, which shows that it was still alive. Server requests are always denied:
command and file approvals with `decline`, the legacy ones with `denied`,
everything else with a JSON-RPC error. A burst of 1000 approvals, five times,
is denied every time.

**Interrupt.** A cancel, the deadline or an unsafe limit update sends
`turn/interrupt`, waits 200 ms, then kills the direct child. Every later
message for that turn is counted as late and ignored, including a successful
read, an answer and a completed turn. A tool item whose start for that turn
arrives only after the interrupt is still tracked, as one that may run. If any
tool item had started, the record says `Reported` only when the server sent
the end of every such item and then a turn with status `interrupted` within
the grace period. Otherwise it says `Uncertain` and names a call whose end was
not reported, or says that the interrupted turn was not reported. Even
`Reported` is the server's word.

**Tool failures.** Every completed tool item of the current turn that ended
badly is kept in order: a command with a non-zero exit or status `failed` or
`declined`, with the first 4 KiB of its output; a tool call with an `error`
or status `failed`, with the error object unchanged. A tool failure alone does
not fail the turn. The CLI parser drops these items (`src/cli.rs`, `matters`).

**Input access.** Only events for the current thread and turn contribute. A
matching read is a command item whose command is exactly `cat PATH` or
`/bin/cat PATH`, optionally single-quoted after `sh`, `bash`, `/bin/sh` or
`/bin/bash` with `-c` or `-lc`. Text claims and commandActions cannot
substitute. The rule applies when the answer is otherwise valid or
incomplete; flags, notes and usage are always kept.

| Matching reads | Answer | Classified |
|---|---|---|
| any completed with exit 0 and output equal to the file | unchanged | as the answer |
| none succeeded, at least one failed (non-zero exit, `failed`, `declined`, other output) | Unknown "the required input could not be read (status, exit N)", cause in the record | Blocked: pause, no retry |
| none | Incomplete "the input was not read" | Incomplete: retried within limits |

The reason holds only fixed words, so provider output cannot look like a lost
session. `tests/engine_policy.rs` reports both ends to the real engine:
the failed read pauses with no failure counted and no next attempt; the
omitted read counts one failure and asks for attempt 2 of the same stage.

The final message goes through Processfile's parser. Missing totals stay
unknown and sub-agent activity invalidates totals. Identical objections pass
through unchanged. The engine retains authority over evidence, stale
decisions, isolation, retries, approvals, validation and merge.

## Matched synthetic observations

One Linux run. Milliseconds measure wall time from spawning to outcome,
excluding local fixture setup and executable hashing. CLI columns separate
the two probes from the exec turn. The server time includes protocol
preflight. Both sides use the same prompt, named input, model, stage schema,
tool report, answer, usage, fault and stop triggers. Tokens show input / cached
subset / output for each side, with `?` for unknown. Starts show logged
processes / turn requests. The last three rows measure the next attempt only.
Resume and lost follow cancellation. Fresh follows a crash. A lost thread
fails before turn/start, while the CLI has already launched exec resume.
Resumed usage subtracts earlier reported totals. The cancelled fixture had
none to subtract. As in `src/executor.rs`, the CLI side keeps the continued
session when an attempt ends before the CLI names a thread;
`early_cancel_keeps_session` cancels a resumed attempt that early on both
sides, and both can still be resumed.

| Scenario | CLI | Server | CLI ms | Server ms | Tokens each | CLI starts | Server starts | Server tool failures |
|---|---|---|---:|---:|---|---|---|---:|
| ok | accepted | accepted | 13.3 + 8.5 | 48.0 | 12/2/4 | 3/1 | 1/1 | 0 |
| wrong | incomplete | incomplete | 10.0 + 10.8 | 14.3 | 12/2/4 | 3/1 | 1/1 | 0 |
| missing | incomplete | incomplete | 8.8 + 12.3 | 10.9 | 12/2/4 | 3/1 | 1/1 | 0 |
| flags | incomplete | incomplete | 7.5 + 7.0 | 11.4 | 12/2/4 | 3/1 | 1/1 | 0 |
| malformed | blocked | blocked | 5.6 + 7.6 | 4.8 | ? | 3/1 | 1/1 | 0 |
| failure | blocked | blocked | 7.9 + 5.7 | 6.2 | ? | 3/1 | 1/1 | 0 |
| crash | blocked | blocked | 7.4 + 5.9 | 5.5 | ? | 3/1 | 1/1 | 0 |
| limit | limited | limited | 10.1 + 14.6 | 5.3 | ? | 3/1 | 1/1 | 0 |
| limitHang | limited | limited | 5.4 + 301.4 | 3.6 | ? | 3/1 | 1/1 | 0 |
| timeout | incomplete | incomplete | 4.7 + 301.6 | 303.5 | ? | 3/1 | 1/1 | 0 |
| cancel | interrupted | interrupted | 6.5 + 151.4 | 153.2 | ? | 3/1 | 1/1 | 0 |
| logout | blocked | blocked | 5.4 + 0.0 | 1.6 | ? | 2/0 | 1/0 | 0 |
| key | blocked | blocked | 6.4 + 0.0 | 1.5 | ? | 2/0 | 1/0 | 0 |
| unread | accepted | incomplete | 6.9 + 5.9 | 7.5 | 12/2/4 | 3/1 | 1/1 | 0 |
| unrelated | accepted | incomplete | 5.6 + 2.2 | 9.2 | 12/2/4 | 3/1 | 1/1 | 0 |
| denied | accepted | blocked | 8.3 + 2.6 | 13.9 | 12/2/4 | 3/1 | 1/1 | 1 |
| toolError | accepted | accepted | 7.7 + 7.4 | 6.2 | 12/2/4 | 3/1 | 1/1 | 2 |
| silent | incomplete | incomplete | 7.7 + 301.9 | 503.1 | ? | 3/1 | 1/1 | 0 |
| toolCancel | interrupted | interrupted | 7.7 + 151.3 | 153.5 | ? | 3/1 | 1/1 | 0 |
| toolIgnored | interrupted | paused | 7.8 + 151.4 | 353.4 | ? | 3/1 | 1/1 | 0 |
| resume | accepted | accepted | 7.1 + 6.6 | 22.1 | 12/2/4 | 3/1 | 1/1 | 0 |
| lost | incomplete | incomplete | 5.1 + 5.4 | 1.8 | ? | 3/1 | 1/0 | 0 |
| fresh | accepted | accepted | 4.7 + 7.0 | 6.2 | 12/2/4 | 3/1 | 1/1 | 0 |

`denied` is a `cat` of the input that fails with "Permission denied".
`toolError` adds a failing command and a tool call with a structured error to
a good turn. `silent` sends an approval request, receives the denial and goes
silent. `toolCancel` cancels while the read is under way and the server
reports its end; `toolIgnored` ignores the interrupt and is killed. After
`classify`, the harness applies the supervision rule of §5: an uncertain tool
end is recorded as "paused: possible survivors" and no further attempt
follows. The CLI side has no such signal.

- **Interventions.** Each side would pause for a person on five blocked
  and two limited attempts. The server side also pauses on the failed read
  (`denied`) and on the uncertain tool end (`toolIgnored`). Cancel is a
  separate explicit human act. Incomplete results remain subject to engine
  retry limits. The fresh attempt was requested explicitly after a block.
- **Missed checks.** The current CLI parser drops tool results. It accepted
  no read, an unrelated `printf ok` matching the entire input and a read
  that failed with "Permission denied", reported no tool failures, and has
  no signal for a tool call under way at cancel. The prototype refused the
  three, kept the failures and recorded the tool end. The CLI subscription
  probes do not check credits or allowance. The prototype checks synthetic
  markers and reported limits. Neither route establishes actual billing or
  containment here.
- **Timing.** The 300 ms deadline dominates timeout, silent and the CLI
  side of limitHang; the server side of silent and toolIgnored adds the
  200 ms grace period. The server interrupts on the limit update. Cancellation was
  scheduled at 150 ms. These numbers measure fake process and harness
  overhead only. Real tokens, latency, intervention rates and costs are unknown.

## Scope and outstanding verification

The comparison calls the production CLI probe, invocation builder and parser.
Its classification copies the order in `src/executor.rs` at the base revision.
The harness omits the real boundary, supervisor, process groups, survivors,
unobserved termination and engine retries. It tests the Unseen classification
directly. As the engine changes this copy can drift. Recheck it and run the
standalone suite on each evaluation. macOS remains untested.

Before any real turn, independently verify the wire table, subscription-only
operation, enforceable allowance, no credits or overage, selected installed
binary identity and nested isolation. Checking a path and executing it are
separate operations. Tool evidence assumes truthful reports and a real `cat`
in the shell. Other read formats can fail closed. No app-server equivalent
has been verified for ignoring user config and rules, disabling hooks,
plugins, apps, project docs, skill instructions and web search, or the CLI's
sandbox and approval switches. Process-tree cleanup remains unverified, so a
reported tool end after cancel says nothing about descendants of a real
server. Treating every failed required read as Blocked can pause a run where
a retry would have helped; that fails toward a person.
These gaps prevent real use. The exercise establishes no parity or adoption
recommendation.

## Verification and rollback

The three prototype checks passed on Linux with 26 tests, including 23
matched comparison cases and the engine-policy tests. Clippy there was 1.90;
the `collapsible_match` warning that Clippy 1.99 gave on macOS is removed by
a match guard, but neither that version nor macOS was run here. The read-only
configuration and unreadable input cases ran as an unprivileged user. A
privileged user that can still write or read there cannot establish those
cases, and the tests say so.

The CLI remains active. Removing this directory is sufficient to discard
the experiment. Against the base `a3298dd99b1fe8687b9f3dc57d38d0fa0dee0acc`
the production diff below was empty and every changed path was under this
directory. The rollback rehearsal used a disposable copy of the candidate
without `prototypes/`. On Linux, `sh scripts/check.sh` passed there,
including the existing Codex adapter tests with fake CLIs and the demo
comparison. It warned about the unchanged architecture word count (3,499 of
3,500). The root check does not build this package, so it was not rerun in
the workspace itself.

```sh
git diff --exit-code a3298dd99b1fe8687b9f3dc57d38d0fa0dee0acc -- src tests examples scripts Cargo.toml Cargo.lock Processfile.yaml README.md docs
git diff --name-only a3298dd99b1fe8687b9f3dc57d38d0fa0dee0acc
sh scripts/check.sh
```

Independent review is pending. This record awaits ordinary reviewed
publication with the change.
