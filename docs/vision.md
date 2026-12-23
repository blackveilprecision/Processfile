# Processfile vision

## The problem

AI-assisted development works, but the process around it lives in people's heads and in chat histories. The same prompts are rewritten, worktrees and agents are coordinated by hand, expensive test suites run more often than needed, and progress is lost when a session ends or a usage limit is reached. Review quality varies. Agents rebuild code that already exists, weaken tests to make a change pass, and introduce new defects while fixing old ones. Nobody can say whether one way of working is better than another, because neither the work nor its cost is recorded.

## The product

Processfile implements Development Process as Code. A repository describes how it is developed in a version-controlled `Processfile.yaml`. A local engine executes that description: it plans, checks the plan, implements, validates, reviews, challenges the review, asks for approval and merges.

Coding agents, scripts, compilers, test runners and people are all participants. They supply work and judgment. The engine owns state, policy, verdicts, limits and authorization, and makes those decisions with ordinary code.

The process becomes an engineering artifact: it can be reviewed, reproduced, measured and improved like the software it produces.

## Guiding principles

- **Explicit and deterministic.** The same recorded inputs lead to the same decision, and the engine can explain it.
- **Evidence over assertion.** A finished stage is not a passing one. Missing or malformed evidence never counts as success.
- **The candidate never writes its own rules.** Process definitions come from the trusted base revision.
- **Protect the user's work.** Nothing uncommitted is discarded, and no work is lost by replanning or interruption.
- **Recoverable.** Every run can stop at any moment and continue from a known state.
- **Local first.** No hosted service, GitHub account or permanent server is required.
- **Automation is earned.** Human approval is the default until evidence supports relaxing it.
- **Measure outcomes and overhead.** The process must justify its own cost, especially for small changes.
- **Demonstrated need before abstraction.** One milestone at a time, revised from real use.

## Relationship to Work Distributor

[Work Distributor](https://github.com/blackveilprecision/work-distributor) (WD) queues agent sessions and commands, runs them on several machines and reports back. It deliberately leaves planning, review, retries and merging to its caller. Processfile is that caller: the layer that decides what should run next and whether the result is good enough.

Processfile may eventually replace WD. Until it matches the WD functionality we depend on, WD stays in service. The [assessment](work-distributor-assessment.md) records what we keep and why.

## Long-term capabilities

- **Whole lifecycle:** from task to plan, change, merge and release, with defects traced back to the run that introduced them.
- **Configurable workflows:** stages, conditions, bounded loops, approval and release policies that a project can read without learning a programming language.
- **Interchangeable participants:** any coding agent, local model, script or person can fill a role.
- **Reuse and consistency:** find existing functionality, recommend it, detect duplicates, and record why it was or was not reused. Reuse is not forced where the existing code is unsuitable.
- **Integrations:** issues, pull requests, CI, merge queues and release systems, always optional.
- **Distribution:** a native executable for the major platforms, with safe upgrades and rollback.

**Testing.** Any strategy, from unit and golden tests to fuzzing, mutation, contract and differential testing, runs through one configurable subsystem. Profiles set intensity. Change-aware selection and result reuse arrive only after they have been compared with full runs. Failing inputs and seeds are preserved and can become regression tests. Domain-specific acceptance criteria are never optimized away.

**Experimentation.** Workflows, agents, models, prompts and policies can be compared on the same tasks from the same revisions, with repeated trials, raw results and stated uncertainty. "No clear difference" is a valid result.

## Milestones

**1a, 1b and 1c: v0.1.** A complete local workflow, first with a [deterministic mock runtime](milestones/1a-mock-workflow.md), then with [real agents](milestones/1b-real-agents.md), then [refined over about five real changes](milestones/1c-operational-refinement.md).

**2: Distributed execution and WD parity.** Runs use several machines according to capability and load. Queues, ownership, follow-up turns, usage-limit recovery and lost-worker recovery reach the reliability we rely on in WD. Only then is retiring WD considered.

**3: Efficient validation.** Measured bottlenecks decide what comes first: test profiles, affected-test selection, exact-match result reuse, build artifact reuse, parallel and background checks, or time budgets. Selection runs in comparison mode before it gates a merge.

**4: Composition and integrations.** After about 20 real changes, we evaluate shared workflows and prompts, versioned process packages, repository overrides, GitHub, CI, merge queues and release workflows, and build the ones real projects needed.

**5: Measurement and experimentation.** Controlled comparisons of processes and participants, reported with variability, cost and engineering outcome.

**6: Evidence-driven optimization.** Recorded history is used to recommend changes to workflows, validation, resources and scheduling. Recommendations are tested, observable and reversible, and a project's explicit policy always wins.
