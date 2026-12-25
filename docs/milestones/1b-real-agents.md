# Milestone 1b: real agent execution

## Objective

Run the 1a workflow with Claude Code and Codex on a real task in an existing repository, and show that the merged software does what was asked. Design changes go into the [architecture](../architecture.md) first.

**Human approval is required for every merge.** The engine enforces this for real runtimes, before the first one can run. Agents still settle disputes, and work goes on without a person wherever policy allows it.

## Increments

Each is reviewed separately. No product code before the review of 1b.1, except the severity of defects.

| Increment | Contents |
|---|---|
| **1b.1** Experiments | The questions below, and the design of the isolation that follows from them |
| **1b.2** Isolation | A boundary around agents and checks, cancellation of the whole process tree, mandatory approval. Shown with the mock |
| **1b.3** Adapters | Start, resume, structured output, research, usage and cost where reported, limits. An unrecognized failure pauses the run. `doctor` (CLI versions, login, capabilities). Fake CLIs that replay output |
| **1b.4** Prompts | Prompts and evidence for the six roles, with an optional request for feedback. A reviewer accounts for each reported loss (§11), alone or in groups, as intentional, equivalently preserved, defective or uncertain. The accounts are recorded and decide nothing. `init` never overwrites a file |
| **1b.5** Recovery | Interrupted turns continue. `resume --wait` waits for a known reset time without holding the run. `test` runs manual checks, which are no evidence. Diagnostics |
| **1b.6** Real task | Below |

## Verify first

Find out by experiment, and record the CLI versions:

1. **Isolation.** With each CLI's permission modes, a read-only role cannot write, an implementer can write only in its worktree and still deliver a commit, and neither can change the user's checkout or the engine's state. Never use unrestricted permissions. Where this cannot be enforced, document it and use only trusted repositories in a controlled environment.
2. Read-only roles can still run examples, and the arbiter can reproduce a problem.
3. Both CLIs accept our schemas, including empty optional parts, and a resumed session accepts a new one.
4. Which research tools each CLI has, whether they can be switched off, and what they send.
5. How a real usage limit appears.

## The real task

Choose a small, useful change with some risk of regression, and write acceptance criteria before the run. An agent that did not build Processfile operates it, using only the user documentation. A person approves the merge. Then check each criterion by using the merged software.

If this produces no dispute or no provisional decision, use a second task with a prepared, ambiguous finding.

## Exit criteria

- The operator finishes without help or edits to Processfile's state, and every acceptance criterion is demonstrated.
- A real arbiter resolves a dispute, and makes a provisional decision, without waiting for a person. Evidence, sources and uncertainty can be inspected.
- An interrupted real agent turn is resumed without losing completed results, and no two roles ever share a session.
- Usage, durations and reported costs, including those of feedback, are recorded.
- All 1a scenarios pass on macOS and Linux.
