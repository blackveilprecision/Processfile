# Milestone 1c: operational refinement

## Objective

Use Processfile for about five real changes, fix what gets in the way, and decide whether v0.1 is ready for ordinary and unattended use.

## The changes

Include two small, low-risk changes, a bug fix, and a change to several components. Write acceptance criteria first, exercise each merged result, and let some runs work overnight. Fix wrong results and failed recovery first, then unnecessary waiting.

## Commands

- **`processfile decide`** lets a [delegate](../architecture.md#10-approval) with explicit permission ask for corrections. One run waited about 40 minutes for a person to relay corrections both reviews agreed on.
- A [grant](../architecture.md#10-approval) can name broken compatibility and lasting consequences (#35). In #33 and #34 the reviewer had both permissions but could use neither. Publishing a change and applying it to irreplaceable data remain separate decisions.
- **`processfile report`** stays about one run and gets only what the changes show to be missing.
- **`processfile metrics`** gives the measures of runs, summaries over several, also from other machines, and a comparison with a baseline, as text and as an export without contents. The first four changes showed the need: separate states, waits that hide the working time, and partial costs.
- A person can [list provisional decisions and give feedback](../../README.md#provisional-decisions) across all runs without changing any run.
- Defects can be [corrected and listed](../../README.md#defects) without losing the first record.

## Deferred to this milestone

Each is built only if real runs show that it is needed. The [reconciliation of 1b](1b-scope.md) says why it could wait.

- **Convenience:** `init`, `doctor`, `resume --wait`, `test` for manual checks, missing permissions found by trying, selected resources, settings for hidden places and for variables to keep.
- **Review:** the reviewer accounts for every loss that a resolved conflict reports.
- **Robustness:** detached processes on macOS that nobody finds.
- **Speed:** large histories, build caches, dividing the slowest tests.

## Questions to answer

**Do autonomous decisions work?** For each one, record whether the person agreed and, separately, whether it proved correct. List every human wait and whether it was necessary, and what arbitration and research cost.

**Is the full workflow worth its cost on small changes?** List what each stage cost and what it found that mattered. Introduce a lighter workflow only if several small runs show stages that found nothing. Set the attempt limit from the attempts recorded.

**Can some merges be automatic?** Only if the engine's risk decision agreed with the person's on every eligible change. What a [delegate](../architecture.md#10-approval) decided is counted separately, and is no substitute for the person's assessment.

**What do cold builds and repeated reviews cost?** Use the answers to order Milestone 3.

**Is feedback worth its cost?** Hold one retrospective over all runs, failed ones included. Compare feedback with measurements, and list recurring judgments that software could check. "Nothing to change" is a valid answer: five changes reveal problems, not statistics.

## Exit criteria

- The changes have been merged and exercised, with reports, and every provisional decision was reviewed.
- The last two ran without the author operating or repairing anything.
- Every defect that lost work, skipped a check or misreported a result is fixed and has a test.
- The questions have written answers, and Milestone 2 is revised to match.
- Processfile can be used on itself, with a recovery procedure, and with research on if 1b showed it safe.
