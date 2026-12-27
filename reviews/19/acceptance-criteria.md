# Task and acceptance criteria

## Clarification of criterion 8, after the run reached the approval

The criteria below are the ones that the owner approved before the run, and are unchanged. On 2026-12-26, the owner recorded after a preliminary independent review: **criterion 8 is acceptable in principle using the narrower failure that was demonstrated.** That is the second merge that differs from the one that the implementer was given. The failure in the ordinary path, which the issue describes, does not exist on the base any more, since ff0129c. This clarifies which failure the regression test shows. It does not replace the criterion.

## The task as the agents got it

### Keep the merge tree that `inspect` compares with

This is issue #19 of this repository.

#### Problem

For a resolved conflict, `inspect` prints a command that compares the candidate with the tree that Git made of both sides. No reference keeps that tree. The engine's clone never collects garbage now, but a cleanup, or `git gc` by hand, could remove the tree, and the command would fail. The recorded losses are not affected.

The objective is to preserve the ability to examine that original comparison reliably.

#### Acceptance criteria of the issue

- The tree is retained, or reconstructed reliably from the two commits, which are kept.
- The command works after `git gc --prune=now` in the engine's clone.
- Regression test.

A reconstruction has to give the same tree with every supported version of Git, or say that it does not.

#### Acceptance criteria approved for this task

1. The comparison command supplied by `inspect` works immediately after conflict resolution.
2. It continues to work after garbage collection using `git gc --prune=now` in a disposable engine repository.
3. The comparison represents the same original automatic merge tree, including the original conflict content.
4. If reconstruction is chosen, it must satisfy the original issue's requirements concerning supported Git versions and uncertainty about reconstruction.
5. Existing conflict-resolution behavior and reporting of changes lost from either side remain correct.
6. Ordinary runs without conflicts remain unaffected.
7. Interrupted operations retain their existing recovery guarantees. Completed work is not repeated unnecessarily.
8. A regression test demonstrates the original failure on the base revision and passes on the corrected implementation.
9. No new dependencies or changes to the user's repository ownership model are introduced.
10. The existing required verification suite passes, and any necessary user documentation is updated.

The implementation is open. Retaining the tree and reconstructing it are possible approaches.

All garbage collection experiments must use disposable test repositories. Do not perform destructive garbage collection on the user's actual repositories or existing run state.

Do not silently weaken or reinterpret these criteria.

#### For whoever works on this

`AGENTS.md` describes how people track this work on GitHub. Leave that out: read or change no issue, and push nothing. Tests and experiments start no real agent. Name an issue in a summary only as "part of #19", never with a word that would close it.
