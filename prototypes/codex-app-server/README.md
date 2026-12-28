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

The run prohibited web access and running a provider to generate a schema.
Neither the [official guide][guide] nor the [upstream README][upstream] was
retrieved. Retrieval dates, revisions and compatibility are unknown. The
table lists assumptions exercised against the same fake and the references
still to check before relying on them.

[guide]: https://developers.openai.com/codex/app-server/
[upstream]: https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md

| Assumption in the fixture | Reference to check | Verified against source |
|---|---|---|
| `app-server`, local stdio, newline-delimited JSON-RPC without `jsonrpc` | [guide] | unknown |
| `initialize.clientInfo`, `userAgent`, `initialized` | [guide] | unknown |
| `account/read`, `refreshToken: false`, `account.type: chatgpt` | [guide] | unknown |
| `account/rateLimits/read` and `account/rateLimits/updated`, primary and secondary `usedPercent`, `resetsAt`, credits `hasCredits`, `unlimited`, `balance` | [guide] | unknown |
| `thread/start`, `thread/resume`, `threadId`, model, cwd, never approve, read-only sandbox | [guide] | unknown |
| `turn/start`, text input, `outputSchema`, `turn/interrupt`, response IDs and event order | [guide] | unknown |
| `item/started`, `item/completed`, agentMessage text and phase, commandExecution command, status, exitCode, aggregatedOutput and commandActions, sub-agent item types | [upstream] | unknown |
| `thread/tokenUsage/updated`, `tokenUsage.total` inputTokens, cachedInputTokens, outputTokens | [guide] | unknown |
| `turn/completed`, thread and turn IDs, completed, interrupted, failed, `error.codexErrorInfo`, usageLimitExceeded and reset fields | [upstream] | unknown |
| Command and file approval `decline`, legacy execCommandApproval and applyPatchApproval `denied`, unsupported requests including token refresh, permissions and tools get an error | [upstream] | unknown |

## What the tests enforce

Admission defaults closed. Every attempt checks the selected absolute executable
and listed helpers by mode and SHA-256. The selected digest must also match
Cargo's fake. It checks configuration by creating and removing a temporary file,
refuses secret-like names and OPENAI_BASE_URL, and clears the child environment.
Only the fixtures supply containment, no-charge and remaining-turn markers.
The server must report a subscription, both usable windows and no credits.
One turn is charged immediately before sending and never refunded.

Missing helpers, unusable configuration, malformed transport, preflight timeout
or unexplained failure yield Unknown, which the comparison maps to Blocked
without rework. A completed turn with a missing or malformed answer, a lost
session or a turn timeout is incomplete. Cancellation interrupts. Exhaustion
pauses for usage, including when a CLI limit precedes a timeout. Unsafe limit
updates interrupt an active turn. Once stopped, a late answer cannot count.
Without a turn ID the client can only end the child. Frames are limited to
16 MiB. Each preflight request and the whole turn have deadlines, with up to
100 ms more for an interrupt. The client kills and waits for its direct child.

Only events for the current thread and turn contribute. A successful answer
requires a completed exit-zero read of the named canonical file with identical
nonempty UTF-8 output. Accepted commands are exactly `cat PATH` or
`/bin/cat PATH`, optionally single-quoted after `sh`, `bash`, `/bin/sh`
or `/bin/bash` with `-c` or `-lc`. Text claims and commandActions cannot
substitute. A missing read makes an otherwise valid answer incomplete.
An unlaunchable read blocks. Both keep flags, notes and usage. The final
message goes through Processfile's parser. Missing totals stay unknown and
sub-agent activity invalidates totals. Identical objections pass through
unchanged. The engine retains authority over evidence, stale decisions,
isolation, retries, approvals, validation and merge.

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
none to subtract.

| Scenario | CLI | Server | CLI ms | Server ms | Tokens each | CLI starts | Server starts |
|---|---|---|---:|---:|---|---|---|
| ok | accepted | accepted | 6.3 + 5.2 | 7.3 | 12/2/4 | 3/1 | 1/1 |
| wrong | incomplete | incomplete | 6.3 + 7.2 | 15.3 | 12/2/4 | 3/1 | 1/1 |
| missing | incomplete | incomplete | 6.5 + 6.2 | 15.5 | 12/2/4 | 3/1 | 1/1 |
| flags | incomplete | incomplete | 7.7 + 4.9 | 71.3 | 12/2/4 | 3/1 | 1/1 |
| malformed | blocked | blocked | 5.7 + 4.8 | 4.0 | ? | 3/1 | 1/1 |
| failure | blocked | blocked | 6.7 + 4.0 | 3.4 | ? | 3/1 | 1/1 |
| crash | blocked | blocked | 9.6 + 8.9 | 4.3 | ? | 3/1 | 1/1 |
| limit | limited | limited | 6.7 + 5.8 | 24.4 | ? | 3/1 | 1/1 |
| limitHang | limited | limited | 9.2 + 301.0 | 4.3 | ? | 3/1 | 1/1 |
| timeout | incomplete | incomplete | 8.8 + 300.8 | 303.1 | ? | 3/1 | 1/1 |
| cancel | interrupted | interrupted | 7.7 + 150.6 | 153.3 | ? | 3/1 | 1/1 |
| logout | blocked | blocked | 6.8 + 0.0 | 1.6 | ? | 2/0 | 1/0 |
| key | blocked | blocked | 5.9 + 0.0 | 3.3 | ? | 2/0 | 1/0 |
| unread | accepted | incomplete | 7.2 + 6.1 | 24.1 | 12/2/4 | 3/1 | 1/1 |
| unrelated | accepted | incomplete | 6.9 + 6.6 | 9.9 | 12/2/4 | 3/1 | 1/1 |
| resume | accepted | accepted | 4.5 + 2.6 | 10.4 | 12/2/4 | 3/1 | 1/1 |
| lost | incomplete | incomplete | 6.3 + 8.0 | 2.0 | ? | 3/1 | 1/0 |
| fresh | accepted | accepted | 5.2 + 2.6 | 9.7 | 12/2/4 | 3/1 | 1/1 |

- **Interventions.** Each side would pause for a person on five blocked
  and two limited attempts. Cancel is a separate explicit human act.
  Incomplete results remain subject to engine retry limits. The fresh
  attempt was requested explicitly after a block.
- **Missed checks.** The current CLI parser drops tool results. It accepted
  both no read and an unrelated `printf ok` matching the entire input. The
  prototype refused both. The CLI subscription probes do not check credits
  or allowance. The prototype checks synthetic markers and reported limits.
  Neither route establishes actual billing or containment here.
- **Timing.** The 300 ms deadline dominates timeout and the CLI side of
  limitHang. The server interrupts on the limit update. Cancellation was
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
sandbox and approval switches. Process-tree cleanup remains unverified.
These gaps prevent real use. The exercise establishes no parity or adoption
recommendation.

## Verification and rollback

The three prototype checks passed on Linux with 16 tests, including 18
matched comparison cases. The read-only configuration test ran as an
unprivileged writer. A privileged writer that can still create files there
cannot establish that case.

The CLI remains active. Removing this directory is sufficient to discard
the experiment. The production diff was empty and status showed only this
directory. The rollback rehearsal used a disposable archive of the base
without the prototype. On Linux, `sh scripts/check.sh` passed in both the
workspace and that archive, including the fake CLI tests and demo comparison.
Both runs warned about the unchanged architecture word count (3,499 of 3,500).

```sh
git diff --exit-code 86d02868da70e91b1b166e13135854e7b655e330 -- src tests examples scripts Cargo.toml Cargo.lock Processfile.yaml
git status --short
sh scripts/check.sh
```

Independent review is pending. This record awaits ordinary reviewed
publication with the change.
