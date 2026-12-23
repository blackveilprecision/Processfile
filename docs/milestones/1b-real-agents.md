# Milestone 1b: real agent execution

## Objective

Run the 1a workflow with Claude Code and Codex on a real task in an existing repository, and show that the merged software does what was asked. If a real agent requires a design change, update the [architecture](../architecture.md) first.

## Scope

- **Adapters** for both CLIs using the 1a interface: start, resume, structured output, usage and cost where reported, limits, cancellation.
- **Prompts** for the five roles, and **fake CLIs** that replay captured output for tests.
- **Process control** that stops an agent's whole process tree.
- **`processfile doctor`** to check CLI versions, login and capabilities.

**Human approval is required for every merge.** The engine enforces this whenever a role uses a real runtime.

## Verify first

Before writing the adapters, find out by experiment:

1. Both CLIs accept our schemas. WD found that Codex needs every field required and no extra fields.
2. Each CLI's read-only mode lets the plan checker run examples.
3. A sandboxed implementer can commit, although a worktree's Git data lies outside its directory.
4. A resumed session keeps its context and accepts a new schema.
5. How a real usage limit appears. Until one is seen, any unrecognized failure pauses the run.

Record the CLI versions.

## The real task

Choose a small, useful change with some risk of regression, and write testable acceptance criteria before the run.

An agent that did not build Processfile operates it from task to merge, using only the user documentation. A person approves. Record where the operator needed help.

After the merge, exercise the resulting software from the target branch. Check each criterion by using it, and attach the evidence.

## Exit criteria

- The operator finishes without help from Processfile's author or edits to its state.
- Every acceptance criterion is demonstrated on the merged revision.
- An interrupted real agent turn is resumed without losing completed results.
- All five roles used separate sessions.
- Usage, durations and any reported costs are recorded, and all 1a scenarios still pass.
- Problems found are ranked for 1c.
