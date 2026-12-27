# Working on Processfile

## Tracking progress

The documents in `docs/` define what is built. GitHub issues only record how far it is: one issue per milestone increment, and the pinned [roadmap](https://github.com/blackveilprecision/Processfile/issues/1), of which they are sub-issues. Link to requirements instead of copying them.

Issues are public. Never include machine names, local paths, accounts, private projects or the contents of jobs.

An open milestone issue has exactly one status label: `planned`, `in-progress`, `awaiting-review`, `changes-requested`, `blocked` or `deferred`. Completed work is closed and has none.

**Before starting**
- Read the tracking issue and its milestone brief. Check its dependencies and outstanding review findings.
- Set `in-progress`, and update the roadmap.

**While implementing**
- Tick acceptance criteria once they are met.
- Record significant deviations, decisions and new limitations in the issue.
- Open a separate, linked issue for a substantial defect or for deferred work that has no place yet.
- Skip routine comments that tell the reader nothing.

**After pushing the implementation**
- Add the commits, a summary of the changes, how they were verified, known limitations and open questions.
- Set `awaiting-review`, and update the current status in the roadmap.

**After an independent review**
- Record each finding with its severity, when it must be resolved, and its resolution.
- If corrections are required before the next step, set `changes-requested`. Add the corrective commits and regression tests, then set `awaiting-review` again. Other findings are recorded where they are due, and neither block the increment nor need another review of it.
- Close the issue only when its acceptance criteria are met and the required review is done. Then remove the status label, tick the issue in the roadmap, which GitHub does not do itself, and name the next milestone there.

Until the review is done, never use a commit message that closes the issue, such as "fixes" or "closes" with its number. Write "part of" and the number instead.

If GitHub is unavailable, keep working and update the issues later.

## Trying out the tests

To see whether the tests notice a broken rule, use `cargo mutants` before writing a script for it or changing the source by hand. It is optional. [How, and when a custom breakage is needed](docs/milestones/1b-scope.md#testing-processfile-itself).

## Reviewing

A review covers the changes and what depends on them. An area that was approved is not reviewed again because unrelated code changed.

Every finding has a **severity** (critical, high, medium, low) and, separately, says **when it must be resolved**: at once, before the first real task, before the milestone is complete, before v0.1, or deferred. It names a concrete scenario, whether that was observed or is theoretical, the consequence, how likely it is if known, the smallest reasonable correction, and whether deferring it prevents the next useful experiment.

At once: demonstrated loss of the user's work, wrong or unauthorized merges, skipped validation, wrong evidence that is accepted, and whatever prevents ordinary operation or makes the planned experiment worthless. Rare pauses that can be resolved, optional compatibility and speed are normally deferred.

### Exchanging a review

The development session and the independent reviewer work through GitHub, so the owner carries nothing between them.

1. **Publish.** The evidence goes to `reviews/<issue>/` on the branch `review/<issue>`: ordinary readable files, the complete patch, a `manifest.json` with run, base, candidate, tree and approval evidence, and `SHA256SUMS`. The branch has no history in common with `main` and is never merged. Make it in a separate clone, and leave the run, its workspace, the candidate and the target alone. [review/19](https://github.com/blackveilprecision/Processfile/tree/review/19/reviews/19) is an example.
2. **Check first.** Everything is public: no private paths, machine names, accounts, credentials or session identifiers, and no raw logs that nobody has read. Never alter the patch. If it contains something private, stop and say so. Applied to the base, the published patch has to give the candidate's tree.
3. **Ask.** Comment on the issue under the heading "Ready for independent review", with the commit of the package, a link to its README at that commit, base, candidate, tree, run, approval evidence, what was verified, limitations, questions and the decisions that a person has to make.
4. **Answer.** Read the findings in the issue, and say there what was accepted, disputed, corrected or deferred, with evidence and commits. If the candidate changes, add a commit with the new package to the same branch, and never rewrite its history.

A review is no approval. Only the owner approves a merge.

## Adding to the scope

The scope of 1b is [frozen](docs/milestones/1b-scope.md). A new requirement needs an answer to each of these, in its issue:
1. Which observed problem requires it?
2. Does it prevent a real task from beginning to end?
3. What happens if it waits until after five real changes?
4. Can an existing tool do it?
5. What can be removed or simplified in exchange?

Related ideas that wait are collected in the issue of their milestone, not in one issue each.

## Maintaining the documentation

Each kind of statement has one place:
- **Vision documents** explain the purpose and goals.
- **`docs/architecture.md`** defines system behavior, architectural invariants, component responsibilities, trust boundaries and contracts between components.
- **Milestone briefs** define implementation scope and acceptance scenarios.
- **Source code and comments** explain mechanisms and decisions that are not obvious.
- **Automated tests** exercise required behavior and edge cases.
- **GitHub issues** track progress, deviations, review findings and known limitations.

Rules:
- Update the architecture when intended behavior, a guarantee, a trust boundary, a component's responsibility or a contract between components changes.
- Document a correction to an implementation in source comments and regression tests, where appropriate. It belongs in the architecture only if it changes or clarifies a guarantee.
- Keep the architecture within 3,500 words, and preferably 2,800. `sh scripts/word-budget.sh` counts the whole Markdown source with `LC_ALL=C wc -w`, warns above 3,200 and fails above the maximum. `scripts/check.sh` runs it.
- The room up to the maximum is for necessary requirements, not for longer prose. A guarantee is never removed to meet this format. Above the warning, review whether new material belongs in the architecture. Only a person may decide to raise the budget.
- Condense what is there before adding to it, but never silently remove or weaken a requirement to fit.
- Define each requirement in one place, and link to it instead of repeating it.
- Keep section numbers and headings stable where practical, because code, briefs and issues refer to them. Update the references whenever sections change.
- If a necessary requirement does not fit, report the conflict and let a person decide.
- Before completing a milestone increment, reconcile its recorded behavioral decisions and deviations with the architecture. An issue is never the only place that defines intended behavior; decisions about the implementation may stay in comments, tests or the issue.
- Examples illustrate the configuration, define nothing, and must remain tested.
- Once published schemas exist, they may define the structure of fields. The architecture still defines what fields mean and how decisions are made.
