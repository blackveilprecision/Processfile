<!-- Attempt 1, by Claude Code (claude-sonnet-5-6, 2.1.352). The text of the plan is unaltered. The headings around it were added for this package. -->

# Plan: keep the merge tree that `inspect` compares with (part of #19)

## 1. Problem

For a resolved conflict, `inspect` prints `git --git-dir=<clone> diff <merged> <candidate>`. `<merged>` must stay in the engine's clone and must be the automatic merge that the implementer was given.

**The premise of the issue is only partly true on this base.** The tree that the implementer gets *is* kept, by `refs/processfile/<run>/conflict-<base>` (since ff0129c). I ran a resolved conflict through the CLI, then `git gc --prune=now`: the printed command gave identical output, and that reference's tree equals `<merged>`.

What remains: `<merged>` is not read from that reference. The engine merges the two commits **again** when it prepares the review and records the tree of that second merge. The two can differ, for example if Git is upgraded between the implementer's turn and the review (a run can pause in between). Then:

- `inspect` shows a tree that is not the original one, and
- nothing refers to it, so `git gc --prune=now` removes it and the command fails with `fatal: bad object`.

I reproduced this on the base by setting `merge.conflictStyle=diff3` in the engine's clone between the two merges, as a stand-in for a Git that writes the merge differently.

## 2. Acceptance criteria

1. The comparison command supplied by `inspect` works immediately after conflict resolution.
2. It continues to work after `git gc --prune=now` in a disposable engine repository.
3. The comparison represents the same original automatic merge tree, including the original conflict content.
4. If reconstruction is chosen, it satisfies the issue's requirements on supported Git versions and uncertainty. (Not chosen here: the tree is retained.)
5. Existing conflict-resolution behavior and reporting of changes lost from either side remain correct.
6. Ordinary runs without conflicts remain unaffected.
7. Interrupted operations keep their recovery guarantees. Completed work is not repeated unnecessarily.
8. A regression test demonstrates the original failure on the base revision and passes on the corrected implementation. **See §1: the failure only shows when the second merge differs from the first. In the ordinary path there is no failure on the base to demonstrate.** Say this in the summary of the change.
9. No new dependencies, and no change to the user's repository ownership model.
10. The required verification suite passes, and any necessary user documentation is updated.

## 3. Facts (lines of the base)

- `src/workspace.rs:214-219` `merge()`: checks out the candidate in `check` and runs `Git::merge_trees` against the base.
- `src/workspace.rs:487-495` `repair_work`: if `last` does not contain the base, it commits the merged tree with parents `[last, base]` and keeps it under `conflict-<base>`. This happens before `work` is made (498) and recorded (506). So after a crash in between, both the reference and `work` are made again from the same merge.
- `src/workspace.rs:646-650` `conflict(earlier)`: merges again. It serves `candidate()` (541-548, marker check) and `resolution()` (652-655).
- `src/resolution.rs:41-58, 235-240`: `Conflict::of` takes `(tree, conflicting paths)`. `Resolution.merged` is that tree.
- `src/executor.rs:803-806`: the resolution is computed when the review is prepared. It is read into the artifact at 741-743.
- `src/report.rs:785-795`: `inspect` prints `diff {merged} {now}`.
- `src/workspace.rs:388-407`: cleanup removes only `work` and `check`, not references of the clone.
- `src/git.rs:193-196`: `Git::tree` resolves `<rev>^{tree}` and fails if the revision is missing.
- Why `conflict-<base>` always belongs to the `earlier` that `conflict()` gets: the reference is written for the candidate that lacks the base. Every candidate made after it has that base as a parent (`workspace.rs:553-555`), and the base of a run only moves forward (`workspace.rs:185`). Both callers of `conflict()` run after `repair_work` has prepared an implementer for that candidate.

## 4. Changes

Only `src/workspace.rs`, in `Workspace::conflict`: take the tree from the reference that already keeps it. The second merge is still needed for the list of conflicting paths.

```rust
fn conflict<'a>(&'a self, earlier: &'a str) -> Result<Conflict<'a>, Failure> {
    let (_, conflicts) = self.merge(earlier)?;
    // What the implementer found. A newer Git may make another tree of the two, which nothing would keep.
    let kept = self.own(&format!("conflict-{}", self.base));
    let merged = (self.clone.tree(&kept)?, conflicts);
    Conflict::of(&self.clone, merged, earlier, &self.base)
}
```

- This reuses `Workspace::own` and `Git::tree`. There is no new reference, stored field or format version.
- If the reference is missing, this fails instead of falling back to a new merge, which would present a reconstruction as the original.
- The marker check in `candidate()` now also looks at the tree that the implementer really got.
- No documentation change: no command, output, configuration or guarantee in `README.md` or `docs/architecture.md` changes. The comment above is the record, as `AGENTS.md` asks for a correction of an implementation.
- In a commit message or summary, write only "part of #19".

## 5. Reach

- Callers: `candidate()` and `resolution()` only. `refresh()` and `repair_work()` are unchanged, so runs without conflicts and the crash points are unaffected.
- Stored data: no format change. Artifacts already recorded keep their `merged`. If one of them named a tree from a differing second merge, this does not repair it.
- The user's repository is not touched.

## 6. Validation

**a. Regression test**, at the end of `mod tests` in `src/workspace.rs`. It fails on the base with `git: fatal: bad object …` and passes with the change (both verified).

```rust
#[test]
fn comparison_of_a_resolution_survives_garbage_collection() {
    let place = Place::new(|user| write(user, "list.txt", "1\n"));
    place.write("list.txt", "ours\n");
    let last = place.made();
    write(&place.user, "list.txt", "theirs\n");
    let next = place.at(&commit(&place.user, "Theirs"));
    next.refresh(&place.user, &last, &place.base).unwrap().unwrap();
    next.repair_work(&last, "2-work", &mut Vec::new()).unwrap();
    let kept = next.clone.tree(&next.own(&format!("conflict-{}", next.base))).unwrap();
    // Stands for a Git that writes the merge differently than the one that the implementer's was made with.
    next.clone.run(&["config", "merge.conflictStyle", "diff3"]).unwrap();
    assert_ne!(next.merge(&last).unwrap().0, kept);
    place.write("list.txt", "both\n");
    let candidate = place.candidate(&next, Some(&last), None).unwrap().0.commit;
    let merged = next.resolution(&last, &candidate).unwrap().merged;
    next.clone.run(&["gc", "--quiet", "--prune=now"]).unwrap();
    next.clone.run(&["diff", &merged, &candidate]).unwrap();
    assert_eq!(merged, kept);
}
```

The `assert_ne!` makes sure the stand-in has an effect, so the test cannot pass without testing anything.

**b. End to end** (criteria 1-3), appended to `conflict_is_resolved_by_the_implementer_of_the_new_base` in `tests/refresh.rs`. It runs the command that `inspect` prints, collects garbage in the test's own temporary clone, and compares. It also passes on the base; it guards the ordinary path, which no test covers today.

```rust
// The command that is printed shows the same, also after the clone has thrown away what nothing keeps.
let command = text.split_once("what the implementer decided: ").unwrap().1;
let command = command.lines().next().unwrap();
let compare = || {
    let output = std::process::Command::new("sh").args(["-c", command]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
};
let before = compare();
assert!(before.contains("-<<<<<<< ") && before.contains("-Hello, you\n"), "{before}");
project.clone(&["gc", "--quiet", "--prune=now"]);
assert_eq!(compare(), before);
```

Run `cargo fmt` after adding both.

**c. Existing tests** cover the rest: losses and markers (unit tests in `src/workspace.rs`, `tests/refresh.rs`), runs without conflicts, and recovery, including `conflict_that_is_killed_at_any_point_is_resolved_once` and `resolution_that_was_cut_off_is_continued`.

**d. Required check:** `sh scripts/check.sh`.

In a trial of the change and both tests in a temporary copy (since removed), `cargo fmt --check` and both clippy runs passed, and every test suite passed except five tests in `tests/boundary.rs`. Those five fail the same way on the unchanged base there, most likely because the copy was under `/tmp`, which the boundary leaves writable. I did not run the demo or the word budget.

All garbage collection stays in temporary test repositories. Never run it on a real engine state or on the user's repository.

## 7. Risks

- **The reference is missing where it is expected** (someone deleted it, or a path I did not see): preparing the review or making the candidate fails with a Git error, and the run shows it. The conflict and recovery tests would show such a path.
- **A newer Git names other conflicting paths** in the second merge than the implementer's Git did: the marker check covers that newer list. This is as on the base.
- **A Git that ignores `merge.conflictStyle` in `merge-tree`**: the regression test would stop at `assert_ne!`, visibly. It takes effect with Git 2.56.1, which I used; older versions are untested.

---

# Assumptions recorded with the plan

The engine lists them as provisional decisions. The planner made them, not an arbiter.

**Criterion 8 asks for a test that shows the original failure on the base, but the ordinary path already keeps the tree there. What counts as the original failure?**

- Chosen: The one path where the printed command does fail on the base: the engine's second merge gives another tree than the implementer's, which nothing keeps. A test simulates this with merge.conflictStyle in the engine's clone. An end-to-end gc test for the ordinary path is added as well, and is stated to pass on the base.
- Instead of: Stop the run and ask a person to revise criterion 8 or to close the matter as already solved
- Instead of: Add only a gc test of the ordinary path, which cannot fail on the base
- Confidence: Medium. Lasting consequences: false
- Consequences: The change is small and fixes a narrow case. A person approving it has to accept that the failure described in the issue does not occur in the ordinary path on this base.
- Correction: Reject the plan or the merge; reverting the change costs one small commit.

**Should the tree be retained or reconstructed?**

- Chosen: Retained: read it from the existing conflict-<base> reference instead of using the tree of a second merge.
- Instead of: Add a second reference for the tree of the second merge, which would keep a tree that may not be the original one
- Instead of: Reconstruct at inspect time and report uncertainty about Git versions
- Confidence: High. Lasting consequences: false
- Consequences: No new stored data or format change.
- Correction: Change Workspace::conflict back.

**What happens if the reference that keeps the merge is missing?**

- Chosen: Fail with Git's error.
- Instead of: Fall back to the tree of a new merge, as today
- Confidence: Medium. Lasting consequences: false
- Consequences: A run whose reference was removed by hand stops at the review or the candidate instead of recording a reconstructed tree.
- Correction: Add the fallback in Workspace::conflict.

**Does user documentation need an update?**

- Chosen: No, because no command, output, configuration or documented guarantee changes. A source comment records the reason.
- Instead of: Add a sentence to §11 of docs/architecture.md that the compared tree is the one the implementer was given
- Confidence: Medium. Lasting consequences: false
- Correction: Add the sentence later, within the word budget.

# Notes of the planner

**Feedback** (task-criteria): The approved criteria require a regression test of the original failure, but the failure that the issue describes does not occur in the ordinary path on this base: a reference added in ff0129c already keeps the tree. Suggestion: Before criteria are approved for an older issue, reproduce its failure on the current base. Evidence: `src/workspace.rs` lines 487-495, commit `ff0129c`.

**Judgment that a check could replace** (reproduction): Does the failure described in the issue still occur on the base? Check: A scripted conflict run followed by `git gc --prune=now` in the engine's clone and the command that `inspect` prints.
