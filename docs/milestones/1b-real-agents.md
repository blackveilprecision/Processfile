# Milestone 1b: real agent execution

## Objective

Run the 1a workflow with Claude Code and Codex on a real task in an existing repository, and show that the merged software does what was asked. Design changes go into the [architecture](../architecture.md) first.

**Human approval is required for every merge.** The engine enforces this for real runtimes, before the first one can run. Agents still settle disputes, and work goes on without a person wherever policy allows it.

**Trusted Local** is the only execution profile: the developer's own machine, trusted repositories, and the tools, logins, caches and network that are there. It protects against accidents: lost work, runs that disturb each other, misleading results, a process that is changed by those it governs, runaway processes, disclosed secrets. Hostile repositories, several users and arbitrary untrusted work are out of scope. Every protection says who enforces it, and what it does not guarantee.

## Increments

Each is reviewed separately. No product code before the review of 1b.1, except the severity of defects.

| Increment | Contents |
|---|---|
| **1b.1** Isolation research | a: existing tools. b: experiments without a model. c: a few real turns, once the owner has agreed to the usage. d: the design, its limits and the plan. [Results](../isolation-research.md) |
| **1b.2** Trusted Local | The approved design, shown with the mock. a: clones, commits by the engine, retention. b: the boundary, machine settings, the end of all processes, compiler caches. c: mandatory approval, all scenarios again |
| **1b.3** Adapters | Start, resume, structured output, research, usage and cost where reported, limits. An unrecognized failure pauses the run. `doctor` (CLI versions, login, capabilities, missing permissions). Selected resources. Fake CLIs that replay output |
| **1b.4** Prompts | Prompts and evidence for the six roles, with an optional request for feedback. A reviewer accounts for each reported loss (§11), alone or in groups, as intentional, equivalently preserved, defective or uncertain. The accounts are recorded and decide nothing. `init` never overwrites a file |
| **1b.5** Recovery | Interrupted turns continue. `resume --wait` waits for a known reset time without holding the run. `test` runs manual checks, which are no evidence. Diagnostics |
| **1b.6** Real task | Below |

## Verify first

Find out by experiment, and record the versions:

1. **Isolation.** The simplest way to keep agents and checks from changing the user's checkout, the engine's state and other runs, while ordinary builds, caches, logins and the network keep working. Never run without the engine's boundary; a CLI's own restrictions may be off only within it ([decisions](../isolation-research.md#9-decisions-for-the-owner)).
2. Reviewers and arbiters can build examples and reproduce problems without changing the candidate.
3. Both CLIs accept our schemas, including empty optional parts, and a resumed session accepts a new one.
4. Which research tools each CLI has, whether they can be switched off, and what they send.
5. How a real usage limit appears, if one occurs.

## The real task

Choose a small, useful change with some risk of regression, and write acceptance criteria before the run. An agent that did not build Processfile operates it, using only the user documentation. A person approves the merge. Then check each criterion by using the merged software.

If this produces no dispute or no provisional decision, use a second task with a prepared, ambiguous finding. Record which disputes were natural and which prepared.

## Exit criteria

- The operator finishes without help or edits to Processfile's state, and every acceptance criterion is demonstrated.
- A real arbiter resolves a dispute, and makes a provisional decision, without waiting for a person. Evidence, sources and uncertainty can be inspected.
- An interrupted real agent turn is resumed without losing completed results, and no two roles ever share a session.
- Usage, durations and reported costs, including those of feedback, are recorded.
- All [1a scenarios](1a-mock-workflow.md) pass on macOS and Linux. The approved design changes two: a reviewer may edit files in `check` too (13), and uncommitted files become part of the candidate without a follow-up turn (14). In both, everything is still kept.
