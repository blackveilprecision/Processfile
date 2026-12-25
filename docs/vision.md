# Processfile vision

## The problem

AI-assisted development works, but the process around it lives in people's heads and in chat histories. Prompts are rewritten, worktrees and agents are coordinated by hand, and progress is lost when a session ends, a usage limit is reached or a question waits overnight. Review quality varies. Agents rebuild code that already exists, weaken tests to make a change pass, and introduce new defects while fixing old ones. Nobody can say which way of working is better, because neither the work nor its cost is recorded.

## The product

Processfile implements Development Process as Code. A repository describes how it is developed in a version-controlled `Processfile.yaml`, and a local engine executes that description, from plan to merge.

Coding agents, scripts, compilers, test runners and people are all participants. They supply work and judgment. The engine owns state, policy, verdicts, limits and authorization, in ordinary code. The process can then be reviewed, measured and improved like the software it produces.

## Working while the owner is away

The goal is to complete as much useful, verified work as possible without a person present. **The owner should return to completed work, a concise account of important decisions, and a small number of genuine authorization requests, not a queue of ordinary engineering questions.**

- **Authorization** can be mandatory. Policy says when, and no agent can grant it.
- **Engineering judgment** is automated. Agents settle disagreements through evidence, reproduction, research and independent arbitration. If uncertainty remains, they choose the best-supported option, record it as provisional and continue.
- **Feedback and preferences** arrive later, attached to the recorded decision. They guide future work and never hold up current work.

We accept occasional rework in exchange for progress, but never failed validation or skipped approval.

## Guiding principles

- **Explicit and deterministic.** The same recorded inputs lead to the same decision, and the engine can explain it.
- **Software checks what software can.** Prefer deterministic verification wherever a reliable executable rule exists. Use agent judgment for interpretation, investigation and tradeoffs, and never trade correctness for determinism.
- **Evidence over assertion.** A finished stage is not a passing one. Missing or malformed evidence never counts as success.
- **The candidate never writes its own rules.** Definitions come from the trusted base revision.
- **Protect the user's work.** Nothing uncommitted is discarded, and no work is lost by replanning or interruption.
- **Recoverable.** Every run can stop at any moment and continue from a known state.
- **Local first.** No hosted service or permanent server is required.
- **Automatic merging is earned.** Human approval is the default.
- **Measure outcomes and overhead.** The process must justify its cost, especially for small changes.

## Relationship to Work Distributor

[Work Distributor](https://github.com/blackveilprecision/work-distributor) (WD) queues agent sessions and commands, runs them on several machines and reports back. It leaves planning, review, retries and merging to its caller. Processfile is that caller: it decides what should run next and whether the result is good enough. It may eventually replace WD, which stays in service until Processfile matches the functionality we depend on. The [assessment](work-distributor-assessment.md) records what we keep and why.

## Long-term capabilities

- **Whole lifecycle:** from task to release, with defects traced back to the run that introduced them.
- **Configurable workflows** that need no programming language.
- **Interchangeable participants:** any agent, model, script or person can fill a role.
- **Research:** agents consult documentation, source code, issue trackers and standards when the repository does not hold the answer.
- **Reuse:** find existing functionality and record why it was or was not used.
- **Learning from every run:** agents may report what slowed them down or needed checking by hand. Wrong commands, repeated help requests and recurring corrections are implicit feedback. With measurements and outcomes, this shows which judgments recur, and whether to improve the CLI, documentation, prompts, repository instructions, context, adapters or functionality. Recurring judgments become reliable tests, static checks or scripts. The system proposes changes, never edits its own trusted policy, and adds no command just because an agent guessed at it.
- **Integrations:** issues, CI and releases, always optional.

**Execution profiles.** Processfile runs work in the *Trusted Local* profile: ordinary development on the owner's machine, in trusted repositories, with the tools, logins, caches and network that are already there. It protects against accidents. Two others may follow when there is a need: *Restricted*, with tighter control of resources, integrations, credentials and network, and *Isolated*, with stronger separation for untrusted or centrally managed work.

**Testing.** Unit, integration, snapshot/expect, golden, property-based, fuzz, mutation, model-based, contract and differential tests all run through one subsystem. Domain-specific acceptance criteria are never optimized away.

**Experimentation.** Workflows, agents, models and prompts can be compared on the same tasks from the same revisions, with repeated trials and stated uncertainty. "No clear difference" is a valid result.

## Milestones

**1a, 1b and 1c: v0.1.** A complete local workflow, first with a [deterministic mock runtime](milestones/1a-mock-workflow.md), then with [real agents](milestones/1b-real-agents.md), then [refined over about five real changes](milestones/1c-operational-refinement.md).

**2: Distributed execution and WD parity.** Runs use several machines according to capability and load. Independent work continues while other runs are paused or await a person, and open decisions are gathered for one later review. Only at [parity](work-distributor-assessment.md) is retiring WD considered.

**3: Efficient validation.** Measured bottlenecks decide what comes first: test profiles, affected-test selection, result and build reuse, parallel checks, or selective review after the base moves. Selection is compared with full runs before it gates a merge.

**4: Composition and integrations.** After about 20 real changes, we evaluate shared process packages, GitHub, CI, merge queues and release workflows.

**5 and 6: Experimentation, then optimization.** Controlled comparisons and retrospectives come first, then reversible recommendations.
