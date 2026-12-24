# Milestone 1c: operational refinement

## Objective

Use Processfile for about five real changes, fix what gets in the way, and decide whether v0.1 is ready for ordinary and unattended use.

## The changes

Include two small, low-risk changes, a bug fix, and a change to several components. Write acceptance criteria first, exercise each merged result, and let some runs work overnight.

Fix problems in this order: lost or wrong results, failed recovery, unnecessary waiting, unclear diagnostics, speed.

## Commands

- **`processfile report [run]`**: outcome; time, waiting and cost per stage; rounds, replans and refreshes with their cause; findings, decisions, follow-ups and defects.
- **`processfile decisions`**: provisional decisions from all runs, finished ones included, ordered by consequence, confidence and reversibility. Routine ones are only counted. Feedback can agree, disagree, accept anyway, add context, set a preference, defer or supersede. A correction starts a new run; nothing is reverted automatically.
- **`processfile defect update|list`**: corrects and lists defects.

## Questions to answer

**Do autonomous decisions work?** For each one, record whether the person agreed and, separately, whether it proved correct. List every human wait and whether it was necessary, and what arbitration and research cost and changed.

**Is the full workflow worth its cost on small changes?** List what each stage cost and what it found that mattered. Introduce a lighter workflow only if several small runs show costly stages that found nothing.

**Can some merges be automatic?** Only on paths a project lists, and only if the engine's risk decision agreed with the person's on every eligible change.

**What do cold builds and repeated reviews cost?** Use the recorded causes and durations to order Milestone 3.

Five changes reveal problems; they do not support statistical conclusions.

## Exit criteria

- The changes have been merged and exercised, with reports, and every provisional decision was reviewed.
- The last two ran without the implementation author operating or repairing anything.
- Every Processfile defect that lost work, skipped a check or misreported a result is fixed and has a test.
- The questions have written answers, and Milestone 2 is revised to match.
- A known-good version and a recovery procedure allow Processfile to be used on itself.
