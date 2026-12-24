# Milestone 1b: real agent execution

## Objective

Run the 1a workflow with Claude Code and Codex on a real task in an existing repository, and show that the merged software does what was asked. Design changes go into the [architecture](../architecture.md) first.

## Scope

- **Adapters** for both CLIs: start, resume, structured output, research, usage and cost where reported, limits, cancellation of the whole process tree.
- **Prompts** for the six roles, with an optional request for feedback, and **fake CLIs** that replay output.
- **Commands:** `init`, `doctor` (CLI versions, login, capabilities), `resume --wait`, `test` (manual checks).

**Human approval is required for every merge.** The engine enforces this for real runtimes.

## Verify first

Find out by experiment, and record the CLI versions:

1. **Isolation.** With each CLI's permission modes, a read-only role cannot write, an implementer can write only in its worktree and still commit, and neither can change the user's checkout or the engine's state. Never use unrestricted permissions. Where a CLI cannot enforce this, document it and use only trusted repositories in a controlled environment.
2. Read-only roles can still run examples, and the arbiter can reproduce a problem.
3. Both CLIs accept our schemas, including empty optional parts, and a resumed session accepts a new one.
4. Which research tools each CLI has, whether they can be switched off, and what they send.
5. How a real usage limit appears. Until one is seen, any unrecognized failure pauses the run.

## The real task

Choose a small, useful change with some risk of regression, and write acceptance criteria before the run. An agent that did not build Processfile operates it, using only the user documentation. A person approves the merge. Then check each criterion by using the merged software.

If this produces no dispute or no provisional decision, use a second task with a prepared, ambiguous finding.

## Exit criteria

- The operator finishes without help or edits to Processfile's state, and every acceptance criterion is demonstrated.
- A real arbiter resolves a dispute, and makes a provisional decision, without waiting for a person. Evidence, sources and uncertainty can be inspected.
- An interrupted real agent turn is resumed without losing completed results, and no two roles ever share a session.
- Usage, durations and reported costs, including those of feedback, are recorded.
- All 1a scenarios pass on macOS and Linux.
