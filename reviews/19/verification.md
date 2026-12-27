# Verification

Everything here is about the **candidate**. The criteria are verified again with the merged software. No real agent was started for it. **E** engine check, **A** agent, **C** coordinating session, which developed Processfile.

## The patch gives the candidate

In a new clone, `git checkout eac6053`, `git apply --index candidate.patch` and `git write-tree` give `48cccde549c43e01f61e6a194285d8029cb1d312`, the tree of the candidate (C, repeated with the published file).

## The regression, on the base and with the candidate

| | Base | Candidate |
|---|---|---|
| Unit test `comparison_of_a_resolution_survives_garbage_collection`: the second merge differs | **Fails**: `fatal: bad object` (A, C) | Passes (E, C) |
| End-to-end test in `conflict_is_resolved_by_the_implementer_of_the_new_base`: ordinary path | Passes (A, C) | Passes (E, C) |
| Live run, ordinary path | Same output after `git gc --prune=now` (C) | Same output (C) |
| Live run, the second merge differs | **Fails** after `git gc --prune=now`: `fatal: bad object`. Before that, it shows a conflict that the implementer never had (C) | Same output, and the original conflict (C) |

- [unit-and-end-to-end-with-base-logic.txt](verification/unit-and-end-to-end-with-base-logic.txt): the candidate's tests, with the function put back to the logic of the base.
- [live-output.txt](verification/live-output.txt), made by [live.sh](verification/live.sh): the program with mock agents and a real conflict, in disposable repositories. To make the second merge differ, the script sets `merge.conflictStyle=diff3` in the engine's clone while the implementer works. That stands for another version of Git. **Nobody has observed two versions of Git that differ in this way.**

## The tree is the one that the implementer was given

In the live run, the implementer's first command writes down `HEAD^{tree}` of its workspace and copies the file with the conflict. Both become part of the candidate, so they can be compared with what `inspect` names:

- **Candidate:** the tree in the workspace, the tree that the reference keeps and the tree that `inspect` compares with are the same, also if the second merge differs. The file on disk is the one in that tree, byte for byte.
- **Base:** the same in the ordinary path. If the second merge differs, `inspect` names another tree.

In the code, `repair_work` creates one commit of the merge, points `refs/processfile/<run>/conflict-<base>` to it, and makes the workspace from it. The candidate reads the tree from that reference.

## Conflicts, losses and recovery

[conflict-and-recovery-tests.txt](verification/conflict-and-recovery-tests.txt) lists the tests of `tests/refresh.rs`, `tests/recovery.rs`, `src/workspace.rs` and `src/resolution.rs`. All pass. Some that matter here: `conflict_that_is_killed_at_any_point_is_resolved_once`, `resolution_that_was_cut_off_is_continued`, `resolution_cannot_drop_anything_silently`, `refresh_that_is_killed_at_any_point_happens_once`. No interruption of a real agent was tried in this run.

The list of conflicting paths still comes from the second merge, as on the base. Only the tree is taken from the reference.

## The whole suite

`sh scripts/check.sh` on the candidate: **348 tests on Linux** (E, attempt 4) and **350 on macOS** (C). Two tests exist only on macOS. The base has 347 and 349.

`cargo mutants` had nothing to test: its only mutation of the changed function does not compile. Putting the base's logic back by hand is caught by the unit test, and not by the end-to-end test.

## `diff.external`

The printed command is an ordinary `git diff`, and people run it with their own Git configuration.

- **Test:** with `diff.external=true`, the new end-to-end test fails at `tests/refresh.rs:362`, because it expects Git's own output (A, C). `sh scripts/check.sh` fails then on such a machine, although the program is right.
- **User-facing comparison:** with `diff.external` set, Git shows the comparison with that tool instead of its own output, as for every `git diff` of this person. The last lines of the ordinary runs in `live-output.txt` show it. It is **the same on the base and with the candidate**, and the trees that are compared are the right ones. A tool that prints nothing, such as `true`, shows nothing. `--no-ext-diff` in the command would prevent it. Nobody has asked for that, and it would take away a tool that somebody chose.

So the change affects only the test here. The smallest correction is to run the command in the test without the developer's configuration, as the other helpers do.

## Not verified

- The unit test needs `git merge-tree` to respect `merge.conflictStyle`. Tried with Git 2.55 and 2.56, not with 2.38, the oldest supported version. It would fail visibly at `assert_ne!`.
- A real upgrade of Git between implementer and review, and one that names other conflicting paths.
