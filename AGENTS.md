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
- Record each finding with its severity, if one was given, and its resolution.
- If corrections are required, set `changes-requested`. Add the corrective commits and regression tests, then set `awaiting-review` again.
- Close the issue only when its acceptance criteria are met and the required review is done. Then remove the status label, tick the issue in the roadmap, which GitHub does not do itself, and name the next milestone there.

Until the review is done, never use a commit message that closes the issue, such as "fixes" or "closes" with its number. Write "part of" and the number instead.

If GitHub is unavailable, keep working and update the issues later.
