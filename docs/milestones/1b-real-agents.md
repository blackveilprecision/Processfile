# Milestone 1b: real agent execution

## Objective

Take a useful, real task through the complete workflow with Claude Code and Codex. A person supplies the task, leaves, decides when asked, approves the result and uses the merged software. We want to learn whether that improves the outcome, saves time and is worth its cost.

**The scope is frozen.** What it contains, what was simplified, deferred or dropped, and which existing tools are used, is in the [reconciliation](1b-scope.md). Design changes go into the [architecture](../architecture.md) first.

**Human approval is required for every merge.** The engine enforces this before the first real runtime can run. Agents still settle disputes, and work goes on without a person wherever policy allows it.

**Trusted Local** is the only execution profile: the developer's own machine, trusted repositories, and the tools, logins, caches and network that are there. It protects against accidents: lost work, runs that disturb each other, misleading results, a process that is changed by those it governs, disclosed secrets. Hostile repositories, several users and arbitrary untrusted work are out of scope. If a rare situation cannot be handled reliably, the run pauses and says why.

## Increments

| Increment | Contents |
|---|---|
| **1b.1** Isolation research | Done. [Results](../isolation-research.md) |
| **1b.2** Trusted Local | Clones, candidates by the engine, retention (1b.2a). Then in one step: the boundary, the end of processes, mandatory approval |
| **1b.3** Real agents | Both adapters, answers by schema, new sessions, usage, limits. Prompts and evidence for the six roles. Fake CLIs for the essential paths. One complete run of the small example by real agents |
| **1b.4** First real task | Below. Started and configured by hand |
| **1b.5** Corrections | What the task showed. Interrupted turns continue in their session. Failures and diagnostics that were needed. All scenarios within the boundary |
| **1b.6** Acceptance | Below |

Nothing that is not listed for 1b.2 or 1b.3 delays the first task.

## The first real task

Small and useful, in an existing repository. Before the run, the owner agrees to the task, the acceptance criteria and the usage. Both CLIs take part. Afterwards, each criterion is checked by using the merged software.

Record every intervention, problem and workaround, what was difficult, expensive or unnecessary, mistakes that a deterministic check could catch, and the [measurements](1b-scope.md#4-path-to-the-first-real-task). A run that fails is a result, too.

## Acceptance

Another task, with some risk of regression. An agent that did not build Processfile operates it, using only the user documentation. If no dispute or no provisional decision occurs, use a further task with a prepared, ambiguous finding. Record which disputes were natural and which prepared.

## Exit criteria

- The operator finishes without help or edits to Processfile's state, and every acceptance criterion is demonstrated.
- A real arbiter resolves a dispute, and makes a provisional decision, without waiting for a person. Evidence, sources and uncertainty can be inspected.
- An interrupted real agent turn is resumed without losing completed results, and no two roles ever share a session.
- Usage, durations and reported costs, including those of feedback, are recorded.
- All [1a scenarios](1a-mock-workflow.md) pass on macOS and Linux. The approved design changes two: a reviewer may edit files in `check` too (13), and uncommitted files become part of the candidate without a follow-up turn (14). In both, everything is still kept.
