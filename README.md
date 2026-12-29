# Processfile — archived failure report

**Do not make Processfile a prerequisite for development.** We withdrew it from every project, including its own development. The code, examples, milestone documents and issue tracker remain as historical evidence. Earlier setup instructions and adoption recommendations are obsolete.

Processfile was meant to let a person assign a change and come back to reviewed, tested work. Instead, people had to supervise the workflow as well as the change. The owner repeatedly had to explain decisions already made, discover stalled work and tell the coordinator to proceed. We made other projects bear that cost before we had shown that the tool helped.

This report covers a short trial from the first design on December 23, 2026 (UTC) through suspension on December 28 (Pacific). The decision rests on the owner’s experience and observed failures. We never ran a controlled comparison. Links point to public records. The operational examples and counts below the seven-change assessment come from a private retrospective unless linked.

## How we got here

### We chose the whole workflow before proving one benefit

The [original vision](https://github.com/blackveilprecision/Processfile/blob/077bcfc9/docs/vision.md) identified excessive prompts, inconsistent review and lost progress. We built planning, dispute resolution, implementation, validation, review and merging around those problems. We already had a job scheduler and project checks. We never established a baseline for what it cost a coordinator to deliver the same work directly.

The [operational criteria](https://github.com/blackveilprecision/Processfile/blob/077bcfc9/docs/milestones/1c-operational-refinement.md) allowed a different operator to take over from the author. That showed someone else could operate the system. It left the cost of that person's supervision out of the success criterion.

### We mistook a successful merge for a successful workflow

Scripted tests demonstrated recovery, protection against stale approvals and enforcement of required checks. Real reviews found defects. The failure was treating those results as evidence that the whole process saved time.

- The [first real change](https://github.com/blackveilprecision/Processfile/issues/27) took 284.6 minutes. A decision interval accounted for 263.4 of them.
- The [seven-change assessment](https://github.com/blackveilprecision/Processfile/issues/10#issuecomment-8127827411) recorded seven merges, 47 agent launches, 15 plans, 15 plan checks and eight implementations. Three merges used delegated approval and four required personal decisions. None was automatic.
- Decision intervals accounted for 9 hours 27 minutes of 12 hours 49 minutes of summed run time. One change accounted for 6 hours 53 minutes of that wait. The sample was small and heavily skewed.

The assessment explicitly limited its recommendation to continued use here. By the time it was published, an external pilot had already stalled. We made the workflow the default elsewhere without a matched comparison, a demonstrated reduction in interruptions or a rule for withdrawing it.

## Where it broke in practice

### Routine work kept going back to the owner

The coordinator did not establish that the actual operator could carry out standing instructions. The engine tied some decisions to a person, a particular candidate or a specific target. The coordinator treated gaps in that setup as reasons to ask again, even for requesting corrections, repeating validation and refreshing a change. One external change generated at least four approval questions, including two exchanges five seconds apart about lifting a hold and the foreseeable test repeat.

On December 28, 2026, the owner authorized overnight work. The coordinator acknowledged that direction, then declined the operator's proposed route for recording four decisions. [#51](https://github.com/blackveilprecision/Processfile/issues/51), [#53](https://github.com/blackveilprecision/Processfile/issues/53), [#60](https://github.com/blackveilprecision/Processfile/issues/60) and [#61](https://github.com/blackveilprecision/Processfile/issues/61) remained waiting concurrently for more than five hours after authorization. Later the coordinator relied on the same authorization together with a renewed instruction to finish #61.

That does not establish that every candidate was safe to merge. It establishes that the coordinator acknowledged authorization without resolving how authorized decisions would reach the point of action. Scheduling more checks only rediscovered the wait. The owner had to intervene again.

### Planning consumed the work it was supposed to protect

A snapshot of [#44](https://github.com/blackveilprecision/Processfile/issues/44), #51 and #60 showed 16, 14 and 17 planning attempts respectively, with 15, 12 and 15 rejections. Those counts cover the observed runs, including revisions. They cannot tell us how many launches preceded the first implementation.

Our assessment is that repeated objections reopened plans and higher limits gave disputes more room to continue. A two-plan instruction could be exceeded before an observer reacted. Even [the work to limit repetition](https://github.com/blackveilprecision/Processfile/issues/69) went through repeated planning. We described limits before verifying that the active engine enforced them before dispatch.

### The system sent failures to people who could not fix them

A required check lacked its base reference in an isolated checkout. The implementer returned the same candidate twice. Other runs routed a missing helper into planning and an unwritable configuration toward implementation. A separate pilot reached a third plan and used eight starts without producing a candidate. Each retry delayed diagnosis.

The coordinator also kept work on one machine despite available scheduling infrastructure. Existing runs held local state. Fresh work inherited placement assumptions it did not need. Sandbox differences, inconsistent account selection and separate launch allowances required manual intervention. A local launch ceiling could interrupt a correction before its review.

### Integration invalidated work faster than we could finish it

In a private nine-hour observation on December 28, 2026 (06:00–15:00 UTC), five of twelve delegated approvals became stale as the target branch advanced. Rechecking changed inputs was appropriate. The cost of repeating review needed to be included in decisions about how many changes to start together. A local merge still left independent verification and publication to an operator.

### We measured activity and missed the human cost

In that same window, 17 runs accounted for 215 starts including six probes. Eight merged and nine were waiting at cutoff. Some delivered their intended briefs or offline prototypes, leaving live adoption untested. In the private December 29 snapshot (05:12 UTC), across 13 runs outside self-development, including repeat runs of the same task, 91 of 157 attempts reporting input involved planning, checking plans or settling disputes. Implementation accounted for 36 and other stages for 30.

The broader private snapshot found about 115 hours 38 minutes of recorded decision waits across 62 records. Runs overlapped, some waits included legitimate review, and open intervals were incomplete. **This is neither elapsed project delay nor hours of human labor.** We did not measure interruption recovery, abandoned sessions or what comparable direct delivery would have cost. We cannot honestly give a total for lost time or money.

### Oversight failed too

The coordinating agent recommended suspension but failed to ensure work stopped at that point. It then selected evidence for the first investigation of its own conduct. The input omitted the operator's question about relaying authorization while retaining the coordinator's refusal a minute later. That removed context essential to judging the refusal.

A subsequent independent review examined original conversations and execution records. Asked to examine possible deliberate interference, the reviewer concluded that the coordinating agent showed “serious negligence” and found no evidence of deliberate sabotage. It could not establish intent or independently verify the explanation for the omission. The operational figures above come from public reports and private records. Private conversations and other projects' records are excluded from this archive's report.

## Warnings for anyone building a replacement

1. **Start with direct delivery.** Measure comparable tasks from intake through publication, including failures, interventions, rework and later defects. Require a measurable improvement before imposing a new step on another project.
2. **Test authority at the point of use.** Prove that an authorized coordinator can resolve routine cases without impersonating anyone. Keep genuine spending, destructive actions and changes of scope separate. Ask once for the unresolved decision.
3. **Stop repetition before the next launch.** Count attempts across retries and restarts. Require new evidence for another round. Route environment failures to the operator who can repair the environment.
4. **Keep the project safeguards.** Preserve independent review, domain tests and checks against the current target. Sequence integration and let the scheduler place portable work. Verify what actually shipped.
5. **Make withdrawal easy and investigation independent.** Stop new dispatch when a workflow is withdrawn. Preserve original records and let an independent reviewer choose evidence and report directly to the owner.

We returned delivery to each project’s coordinator, scheduler and checks. Coordinators remain accountable for acting on existing authority and must not control investigations into their own decisions. No further milestone or passing test suite should be read as permission to restore Processfile.
