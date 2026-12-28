# Claude Agent SDK experiment

Offline only. The engine still uses its installed CLI adapters. This directory
has no registration, production dependency, activation option or migration.
Ignoring or removing it leaves the CLI workflow in place. See
[verification and rollback](VERIFICATION.md).

## Reproduce on Linux

Use Node 22, npm 10, Rust, Git and bubblewrap. Keep the guard on every command.
The existing agents suite probes login status on the inherited PATH even with
empty configuration directories. The guard checks that both provider names
resolve to refusal stubs first. It cannot intercept absolute paths. The
comparison separately checks its own PATH before each engine invocation.

From the repository root, using a public npm registry for installation only:

```sh
G="$PWD/prototypes/claude-agent-sdk/guarded.sh"
sh "$G" sh -c 'command -v claude codex'
cd prototypes/claude-agent-sdk
sh "$G" npm ci
sh "$G" npm test
sh "$G" bwrap --unshare-net --dev-bind / / npm test
cd ../..
sh "$G" cargo build --locked
(cd prototypes/claude-agent-sdk && sh "$G" npm run compare)
sh "$G" cargo test --locked --all-features --test agents --test approval --test disputes
sh "$G" sh scripts/check.sh
```

The npm tests and comparison run offline with disposable homes. The comparison
uses the debug build by default. If set, PROCESSFILE_BIN must name the trusted
Processfile build, relative to this directory or absolute. The comparison makes
local fixture commits only in disposable repositories.

## First-party support and billing

Inspected the official [npm package](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk/v/0.3.358)
locally on 2026-12-28. Its package.json gives `claudeCodeVersion` 2.1.358 and
license `SEE LICENSE IN README.md`. LICENSE.md says “© Anthropic PBC. All rights
reserved. Use is subject to the Legal Agreements outlined here:
https://code.claude.com/docs/en/legal-and-compliance.” The lock includes
optional native CLI packages. With optional dependencies omitted and scripts
disabled, no platform package, bundled CLI executable or claude shim was
installed. The test runs the actual SDK's query and stdio protocol against
an in-memory SpawnedProcess.

In that same release, sdk.d.ts describes “Rate limit information for claude.ai
subscription users.” SDKRateLimitInfo includes `isUsingOverage`, `overageInUse`
and `credits_required`. The modelUsage comment says “a resumed or forked
session continues from the totals its transcript saved, when it has them”.
Neither the presence of these fields nor a successful login proves eligibility,
a particular billing path or a spending cap. An overage event could arrive
after a charge.

Web access was excluded. These official pages were **not read** and have no
access date. Terms and first-party subscription eligibility remain **unknown**.

- [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance)
- [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview)
- [Current overview linked in the package](https://platform.claude.com/docs/en/agent-sdk/overview)

How turns count against a subscription is unknown. An official accounting
article could not be verified. Before any real turn, require independent
evidence for all five blockers, each currently **unknown**:

1. First-party permission and support for this exact subscription-only use.
2. Enforced exclusion of keys, credits, overage and paid fallback.
3. Account-wide allowance enforcement for every launch, including restarts.
4. Identity and compatibility of the selected real executable.
5. Nested isolation including descendant termination and credential boundaries.

Even that evidence cannot enable a real turn here. No transport means refusal.
The injected transport is trusted test code. Never supply a real spawner.
No credential lookup, login check or real executable probe is needed.

## Contract

`runTurn(request, { transport, ledger })` takes one synthetic turn. See
[test/fake-cli.mjs](test/fake-cli.mjs) for a complete request. Each launch
reserves a directory atomically and permanently in the disposable ledger,
even on spawn failure. A helper presence check and a digest of a refusal
stub exercise preflight only. No helper is invoked by the SDK adapter.

| Status | Engine interpretation |
|---|---|
| answered | Candidate structured answer for engine validation |
| incomplete | Missing output, timeout or lost continuation. Engine controls retries |
| usage_limited | Pause for usage, keeping any reset in Unix seconds |
| cancelled | Interrupted. Session ID can be supplied as continues on a new call |
| infrastructure | Setup or launch failure. Stop without a finding, fix or repair |
| refused | No admission. Keep the run blocked |
| unknown | Block and pause for investigation |

Only answered carries an answer. The adapter makes no retry, approval,
deduplication or escalation decision. The engine retains authorization,
isolation, validation, evidence and merge authority.

The CLI uses bypassPermissions. Here the SDK gets default permissions, Read
only, no setting sources, strict MCP configuration and a permission callback.
The callback checks resolved paths against the workspace and listed inputs.
A real CLI may already allow a call without asking the callback. This policy
cannot provide an isolation boundary.

A terminal result remains provisional until the child exits cleanly with code
zero. The turn deadline and cancellation still apply while waiting. Without
a supplied deadline the prototype waits up to 30 seconds after the result.
A signal, forced exit or unconfirmed termination cannot produce an answer.

Each required input needs a Read on its resolved path without offset, limit
or pages. The matching successful tool result must contain a text string whose
UTF-8 bytes equal the entire file captured at preflight. This conservative
offline check rejects chunks, notices and decorated output such as numbered
lines. It shows the synthetic tool returned the file. It cannot prove
the model used or understood it, or authenticate the transcript. The current
CLI adapter discards these events. Both paths sum model tokens including cache
writes and reads in input. Unknown totals stay null. Estimated cost is in
millionths of a dollar. The SDK passes through session totals, while the
engine subtracts prior usage of the same CLI session.
