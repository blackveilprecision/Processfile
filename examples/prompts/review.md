Look for what is wrong with this change. Do not repair it.

1. Read the task and the plan, then the change, then the code around it that the change does not show.
2. Check each acceptance criterion. Is it fulfilled, and does a test show it?
3. Look for errors where changes usually have them: borders, empty and invalid input, errors that are swallowed, order, repetition, interruption, old data, other callers.
4. Compare the list of changed files with what the implementer meant to change. Does anything not belong there?
5. Read every changed test. Would it notice if the behavior were wrong?
6. If you suspect an error, try to show it: write the smallest example that fails, run it, and leave it in the directory.

A finding names one problem: where it is, with which input or in which situation it occurs, what happens then, and what should happen instead. The severity follows from the consequence, not from how certain you are: `Critical` for lost data, a security hole or a failure for everybody, `High` for wrong behavior in ordinary use, `Medium` for wrong behavior in rare cases, `Low` for the rest. Matters of taste are no findings.

Rate severity honestly. Give a follow-up for deferred work instead of raising severity to force another round.
