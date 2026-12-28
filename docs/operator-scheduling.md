# Superseded checks and stalled reviews

Use this guide across projects, including in existing review workflows. It describes how to choose what to start next within the controls and authority you already have. It adds no capabilities and gives no permission to cancel a whole run, approve a change, or skip a check or review.

## Correct in isolation

As soon as a correction is needed, start the work you are allowed to do in a separate checkout. You need not wait for an obsolete check to pass. Leave every running check's inputs unchanged, including its checkout, candidate, base and any other files it reads.

Keep the usual stage order and personal approval requirements. Preparing a correction gives you no authority to submit, approve or merge it.

## Retire an obsolete check

A check can be obsolete for your correction and still useful to someone else. Before requesting a stop, fill in the first seven fields. Keep the record with the work and update the last two fields as events occur.

```text
Job:
Candidate:
Base:
Why obsolete:
Failures seen:
Flags:
Partial evidence:
Stop requested (time):
Release confirmed (time):
```

Stop a check only when **all** of the following hold.

- You own the check.
- The workflow provides a supported control to stop just that check.
- The check is isolated and safe to restart.
- The check itself has definitely been superseded.
- No other work or investigation needs it.

If any answer is no or uncertain, leave it running. Use only the supported control. Record a cancelled check as **incomplete**, with neither a pass nor a fail verdict. Retain all observed failures, flags and partial evidence. A stop request alone tells you nothing about available capacity. Count resources as free only after confirmed release. If you cannot confirm release, record it as unknown.

## Choose the next slot when reviews stall

When repeated reviews stall one goal, reserve the next compatible free slot for a ready independent goal. Choose that goal when the slot opens. A compatible slot meets the goal's requirements. The goal must be able to start then without depending on the stalled goal's outcome, files or resources.

Leave current work running and keep concurrency limits unchanged. If no independent goal is ready, use the opening for eligible work, even if that is another review of the stalled goal. Reconsider at the next opening.

## Finish on the current candidate and base

Before seeking approval or merging, verify that all applicable checks passed and an independent review accepted the final candidate on the current base. Match the recorded inputs to that pair. Never credit stale, superseded or partial results.

## Walkthroughs

These examples are fictional.

**Shared check.** A check on candidate 1 against base X is still gathering evidence for an open investigation. Start the correction in a separate checkout and leave the check running. Record the investigation and the pair it examined. Any result applies only to candidate 1 on X. Candidate 2 needs its own checks.

**Superseded private check.** Candidate 2 has replaced candidate 1. You own an isolated check on 1 against X that can safely restart. Nobody needs it for other work or investigation. Complete the record above, including a failed assertion already seen, its log and any flags. This workflow has a supported stop control for that job alone. Use it and record the request time. Mark the cancellation incomplete and keep the failure. Keep the slot occupied until release is confirmed. If confirmation never arrives, report release as unknown. In a workflow without that control, let the check finish.

**Stall with independent work ready.** Goal A has gone through several reviews. Goal B can start independently and needs a slot with a particular tool. Record B's readiness and the reason for reserving the next suitable opening. Leave active work alone. When that slot opens, start B within the existing limit and record its start time.

**Stall without independent work ready.** A is still in review and B needs A's output. Record that dependency. Give the opening to A's eligible next review instead of holding it idle. Check readiness again at the next opening.

**Final validation.** Candidate 1 passed on X. Partway through checking the correction on candidate 2, the base advances to Y. Record why the old passes and partial results cannot count. Refresh the correction against Y. Run every applicable check and obtain independent review again on the resulting candidate and Y. Record that pair, the passes and the review verdict before proceeding to approval.

## Waits and savings

Record when work became ready, when suitable slots opened and when work started. Separate ordinary waits for busy slots or justified reservations from capability constraints. Keep both separate from avoidable rework, such as repeating a needed check because someone changed its inputs or stopped it early. Use the [queue measurement definitions](milestones/2-distributed-execution.md#measuring) for waits. Leave unexplained time unknown.

Report measured time saved separately from capacity waits and rework. If savings were not measured, report **unknown**. A cancelled job's remaining time alone cannot tell you how much sooner the goal finished.

## With Processfile

Processfile has no scheduler or control to stop one check. Let a superseded check finish. `decide … cancel` stops the whole run and this guide does not authorize it. Killing `processfile run` leaves the [check supervisor](architecture.md#5-runtimes-and-supervision) running. A shared check here means other work needs it, regardless of the `shared_files` setting.

Changes in your own checkout do not enter a run in progress. Request corrections only through actions offered by `processfile status` that you are authorized to take. The engine decides [which evidence counts](architecture.md#1-central-idea-obligations-and-evidence), including [when the base moves](architecture.md#11-base-movement-and-merge).

See [Measuring handoffs](measuring-handoffs.md) and [Measuring runs](../README.md#measuring-runs) for measurement instructions.
