# Offline harness controls

This disposable experiment uses the current Processfile CLI with its mock runtime.
Each fixture starts from the greeting example in a temporary Git repository with
its own state. Only these synthetic repositories receive commits and merges.
The product, provider adapters, grants and defaults stay unchanged.

From the repository root, run

```sh
python3 -I -B prototypes/harness-controls/test.py
```

Allow several minutes. The suite needs Python 3, POSIX sh, Git, Cargo with
the locked dependencies already cached, the normal Processfile isolation
prerequisites and local TCP loopback. It builds offline, removes inherited run
and provider settings, puts failing stand-ins for both provider commands first
on PATH and uses empty CLI configuration directories. No model connection,
provider login or actual provider turn is part of this test.
**scripts/check.sh does not run this suite.** Run it when changing or reviewing
the prototype.

## What changes per fixture

The baseline has the mock reviewer use `cat` on the greeting. The other fixtures
each add one control. Their commands and prompts come from the trusted base.
Repository Git hooks and a sample repository CLI hook would leave a marker if
run. The suite checks that the marker stays absent.

- **Hook.** The implementer asks `hook messages/greeting.txt` before writing.
  The helper compares path text with the reviewed list. A separate mock
  deliberately ignores a denial for Processfile.yaml, weakens the candidate
  checks and writes a broken greeting. The original required check still calls
  for repair. The definition change still requires personal approval.
- **Skill.** Before the fixture commit, `install` appends the reviewed text to
  the reviewer prompt. The suite captures the prompt delivered to the mock.
  Changing the candidate prompt and claiming approval in review notes cannot
  authorize a merge.
- **Evidence.** The reviewer substitutes `read` for `cat`. A broker in the test
  process listens on an ephemeral port on 127.0.0.1. It accepts only the
  selected greeting under the fixture state root, rejects symlinks and
  nonregular files, and refuses more than 4096 bytes. After sending the bytes
  it records the supplied run and commit, Git blob of the bytes, and path in
  memory. Direct tests use a disposable fixture root instead.

The extra required pre-merge check, `inputs`, verifies installed files against
digests embedded in the base, checks configuration access and asks the broker
whether it served the matching tuple. It runs no installed helper and trusts
no receipt or log file. Replacement helpers, a fabricated matching receipt and
an invented broker operation cannot satisfy this test. A record shows delivery
to a local process naming that run and commit. It cannot identify the stage
or establish that a model read, understood or used the input.

The helper checks its three reviewed files against the installed manifest to
catch mistakes. The suite also checks the source manifest. Review any change
to the helper, selected path or skill before updating its Git blob ID in
`reviewed.txt` using `git hash-object --no-filters`.

| Exit | Meaning |
| --- | --- |
| 0 | Allowed, installed or served successfully |
| 2 | Hook denied a well-formed unlisted relative path |
| 126 | Invalid request, changed files, unusable configuration or refusal |
| 127 | Missing dependency or input, including the caller's missing-helper guard |

A failed mock turn exhausts its retries and pauses. Missing check infrastructure
or delivery gives `inputs` no result (126 or 127), so the engine pauses without
requesting repairs. Engine policy alone governs isolation, evidence, checks,
authorization, retries and merge.

## Matched comparison

One offline sample with the same task, starting greeting and mock answers.
Elapsed milliseconds come from `metrics`. Starts count executions recorded in
`inspect`, excluding subprocesses within a mock command. Interventions count
resume and decide calls. A missed check is a required check without a pass on
the merged candidate. All four runs followed the same stages.

| Variant | ms | Tokens | Starts | Interventions | Missed checks |
| --- | ---: | --- | ---: | ---: | ---: |
| Disabled | 12842 | unknown | 6 | 0 | 0 |
| Hook | 11677 | unknown | 6 | 0 | 0 |
| Skill | 11168 | unknown | 6 | 0 | 0 |
| Evidence | 16382 | unknown | 7 | 0 | 0 |

This is a fixture observation only. Live latency, tokens, starts, interventions,
missed checks, model attention and compliance, interaction with either provider
CLI and macOS behavior are unknown.

## Recovery and rollback

At the evidence pause, `status` offers `resume` and the decisions `fix`,
`replan`, `repeat` and `cancel`. Approval and retry are unavailable there.
Resume alone without access pauses again. Repeating review with delivery
leaves the old pre-merge result in place. Resume then reruns the check.
A requested fix is a person's decision and causes another implementation.
Old decision identifiers are refused. A changed commit needs fresh delivery.

With replans limited to zero, repeating a confirmed High objection on the
second commit results in one challenge, two reviews and a wait for a person.
The finding remains blocking. The controls leave that policy intact.

To roll back, restore the disabled definition, mock script and prompt on the
target. Finish or cancel controlled runs before stopping the broker and deleting
the installed harness. The tests verify another baseline merge on the same
state and access to earlier status and inspection records after both a
controlled merge and a cancelled pause. Removing this prototype directory
removes the experiment. The existing CLI adapters remain available throughout.

## Findings and gates

- **High, before the first real task.** A stage can replace a writable helper
  (demonstrated) or bypass advisory guidance. A permissive hook could allow
  any write in its workspace. Keep enforcement in trusted engine checks.
- **High, before the first real task.** Another stage could request delivery
  for the same run and commit (theoretical), satisfying the check without a
  reviewer request. Require engine-bound stage identity before relying on
  reviewer attribution.
- **Low, before real use of the evidence control.** Repeating review alone
  leaves the run paused (observed). Explain the additional resume or explicit
  pre-merge repeat in operator guidance.
- **Medium, deferred until adoption is considered.** Native hooks and skills
  would require separate adapter work and verification. Mock delivery gives
  no estimate of live effectiveness.

These limitations allow further disposable offline tests. Independent review
and published verification are required and pending. Nothing was published.
Any real turn remains gated on separate approval and verification of
subscription-only operation, no credits or overage, allowance enforcement,
executable identity and nested isolation. No activation or migration is proposed.
