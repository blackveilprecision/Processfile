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
[test/fake-cli.mjs](test/fake-cli.mjs) for a complete request. `timeoutMs`
defaults to 600,000. The result adds `inputs` (`path` as given, `read`,
`reason`, the first evidence rule that failed or null) and `exit` (`code`,
`signal`, `confirmed`, the signals the adapter `sent` and the SDK kill calls
it `deferred`). Each launch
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

A terminal result remains provisional until the child exits by itself with
code zero and no signal, before the deadline and any cancellation. Deadline
first gives incomplete, cancellation first gives cancelled, a nonzero exit or
a signal the adapter did not send gives unknown, all without an answer.

In the pinned SDK 0.3.358 (`sdk.mjs`, `ProcessTransport.shutDown`), leaving
the iterator or aborting ends the child's stdin. If the child is still
running 2,000 ms later, the SDK sends SIGTERM, then SIGKILL 5,000 ms after
that. Its iterator `return()` also waits for the child. The adapter therefore
stops waiting on the iterator at the terminal result and waits for the
child's own exit. From then on it records the SDK's kill calls as deferred
and does not forward them, so that a child that exits cleanly later than
the SDK's grace keeps its answer. Before the terminal result the SDK's kill
calls pass through. At the deadline or on cancellation the adapter itself
sends SIGTERM, waits 1,000 ms, sends SIGKILL and waits 1,000 ms again. If no
exit is seen, the status is unknown with reason `termination unresolved`,
whatever the cause.

Only messages before the terminal result count as evidence. An input at
path `P`, the exact string given in `inputs`, is verified only if every Read
naming it passes all of these rules, and there is at least one:

- a. A `Read` tool_use with an ID used by no other tool_use in the turn, and
  input whose only key is `file_path`, equal to `P`. A present `offset`,
  `limit` or `pages`, even null, makes it restricted.
- b. Exactly one `tool_result` refers to that ID, in a user message with no
  other `tool_result`, with `is_error` absent or false, with content, and
  with no recorded denial.
- c. The tool_use and the user message carry the init and result session.
- d. The user message's top-level `tool_use_result` is the complete text
  result described below.
- e. No conflict: any other Read naming `P`, or a path that resolves to the
  same file, that fails a–d makes `P` unverified. A partial read followed by
  a full one therefore fails closed.

The bytes of `P` are captured in preflight, through the path as given. An
input given through a symlinked directory is matched as that string, so the
prompt and `inputs` must name the same path string. A Read of the resolved
alias does not count. The CLI's `tool_result` text is numbered display text
(`     1\talpha`). The adapter never strips the numbers or uses that text as
proof of the file's bytes.

The SDK types the user event's top-level `tool_use_result` as `unknown`.
The prototype accepts only a complete text result with the same file path,
`startLine` 1 and positive `numLines` and `totalLines` equal to the number
of elements after splitting `file.content` on LF, including a final empty
element. The UTF-8 bytes must match the preflight snapshot exactly. A token
cap flag indicating truncation, unexpected fields or missing evidence leave
the read unverified. This checks that the tool returned the whole file. It
cannot authenticate the transcript or prove the model used the file. Whether
a real CLI emits `tool_use_result` in this shape is unverified, and a
different shape fails closed as unknown.

The current CLI adapter discards these events. Both paths sum model tokens including cache
writes and reads in input. Unknown totals stay null. Estimated cost is in
millionths of a dollar. The SDK passes through session totals, while the
engine subtracts prior usage of the same CLI session.
