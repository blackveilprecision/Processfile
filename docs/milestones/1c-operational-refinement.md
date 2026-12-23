# Milestone 1c: operational refinement

## Objective

Use Processfile for about five real changes, fix what gets in the way, and decide whether v0.1 is ready for ordinary use.

## The changes

Choose a mix: at least two small, low-risk changes, one bug fix, and one change that touches several components. Write acceptance criteria first, and exercise each merged result.

Fix problems in this order: lost or wrong results, failed recovery, unclear diagnostics, confusing configuration, unnecessary turns, speed. Add no unrelated capability.

## Reporting

`processfile report <run>` shows the outcome, time and cost per stage, waiting time, rounds, replans, refreshes, human decisions, findings by disposition, follow-ups and later defects. `processfile report` without a run summarizes all of them. Unknown and estimated values are labelled, and small samples are listed, not averaged.

Record defects found after a merge against the run that introduced them.

## Questions to answer

**Is the full workflow worth its cost on small changes?** For each run, compare implementation effort with planning, checking, review, challenge and validation, and list what each stage found that mattered. Introduce a lighter workflow only if several small runs show stages that cost much and found nothing. It must keep trusted configuration, required validation and approval rules.

**Can some merges be automatic?** Consider only paths a project lists as eligible. Enable it if the controls pass their deterministic tests, no real run was approved that should have been refused, and the engine's risk decision agreed with the person's on every eligible change. Otherwise keep human approval and record why.

**Which architecture choices hold?** Review the open questions in the [architecture](../architecture.md), especially cold builds and the component map.

## Exit criteria

- About five real changes have been merged and exercised, with reports.
- The last two ran without the implementation author operating or repairing anything.
- Every defect in Processfile that lost work, skipped a check or misreported a result is fixed and has a test.
- Each item of the v0.1 definition of done links to a test or a run.
- The three questions above have written answers, and Milestone 2 is revised to match.
- A known-good version and a recovery procedure are documented, so that Processfile can be used on itself.
