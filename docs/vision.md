# Processfile vision

## The problem

AI-assisted development works, but the process around it lives in people's heads and in chat histories. People repeat instructions and coordinate agents by hand. Agents skip steps, weaken tests to make a change pass, and introduce new defects while fixing old ones. Review quality varies, and progress can be lost when a session ends or a question waits overnight.

Even a well-designed process has limited value if participants follow it inconsistently. Without a reliable record of which steps they followed and what the work cost, it is difficult to tell whether a change to the process improved the outcome.

## The product

Processfile implements Development Process as Code. **Its primary purpose is to define and consistently enforce a development process.**

A repository describes how it is developed in a version-controlled `Processfile.yaml`. A local engine executes that description, from plan to merge.

Coding agents, scripts, compilers, test runners and people supply work and judgment. The engine owns state, policy, verdicts, limits and authorization, in ordinary code. It enforces the same rules even when participants change. Individual engineering decisions and outcomes may vary.

## Continuous improvement

A consistently enforced process gives us a baseline for comparing alternatives. From the first run, we record the work, the reasons for decisions, the results and any reported costs.

Once we can reliably follow the process, we can experiment with different workflows, agents, models, prompts and validation strategies. We can version, review, test and improve the process itself like the software it produces.

## Working while the owner is away

With the process in place, the goal is to complete as much useful, verified work as possible without a person present. **The owner should return to completed work, a concise account of important decisions, and a small number of genuine authorization requests, not a queue of ordinary engineering questions.**

- **Authorization** can be mandatory. Policy says when. A person can let somebody else, such as a reviewing agent, approve merges in their place, as far as their grant allows. No agent can give itself that right, and the record says who decided.
- **Engineering judgment** is automated. Agents settle disagreements through evidence, reproduction, research and independent arbitration. If uncertainty remains, they choose the best-supported option, record it as provisional and continue.
- **Feedback and preferences** arrive later, attached to the recorded decision. They guide future work and never hold up current work.

We accept occasional rework in exchange for progress, but never failed validation or skipped approval.

## Guiding principles

- **Consistency before optimization.** Establish that the prescribed process is followed reliably before evaluating alternatives.
- **Measure before changing.** Preserve enough evidence to judge whether a change improved the outcome and what it cost.
- **Explicit and deterministic.** The same recorded inputs lead to the same decision, and the engine can explain it.
- **Software checks what software can.** Prefer deterministic verification wherever a reliable executable rule exists. Use agent judgment for interpretation, investigation and tradeoffs, and never trade correctness for determinism.
- **Evidence over assertion.** A finished stage is not a passing one. Missing or malformed evidence never counts as success.
- **The candidate never writes its own rules.** Definitions come from the trusted base revision.
- **Protect the user's work.** Nothing uncommitted is discarded, and no work is lost by replanning or interruption.
- **Recoverable.** Every run can stop at any moment and continue from a known state.
- **Local first.** No hosted service or permanent server is required.
- **Automatic merging is earned.** Approval by a person, or by a delegate they named, is the default.
- **Measure outcomes and overhead.** The process must justify its cost, especially for small changes.

## Relationship to Work Distributor

[Work Distributor](https://github.com/blackveilprecision/work-distributor) (WD) queues agent sessions and commands, runs them on several machines and reports back. It leaves planning, review, retries and merging to its caller. Processfile is that caller: it decides what should run next and whether the result is good enough. Processfile will replace WD with native execution. WD stays in service until Processfile demonstrates parity for the work we rely on and the owner separately approves retirement. The [assessment](work-distributor-assessment.md) records what we keep and why.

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

## Approved future direction

This section describes an approved, incremental FUTURE target. It is no syntax, runtime feature or present guarantee. The [architecture](architecture.md), the applicable rules in their present order of precedence and version 1 behavior apply until approved changes are made.

**What stays.** Processfile remains written in Rust and keeps deterministic local operation, definitions from trusted base snapshots, supervision, durable evidence, independent review and validation, and exact approvals, as in the [guiding principles](#guiding-principles).

**Workflow apart from obligations.** A workflow describes how evidence is produced: which steps run, in which order and with which participants. Policy decides, within authority granted from outside the repository, which obligations apply and which evidence is acceptable. A lighter workflow waives nothing. The owner keeps at least decisions on spending beyond approval, permanent destruction of production data and changes to the overall project scope. Stricter profiles, such as the Restricted and Isolated profiles above, are permitted.

**Small interfaces.** Workflow, policy and evidence, scheduling, workers, durable state, and control through an API and the CLI are separate, each with a narrow responsibility, so that each can change without weakening the others.

**Aim.** Unattended, verified progress across several repositories and hosts, with reserved decisions held for the owner and unrelated work moving on. A reproducible demonstration has to show this; documentation cannot assert it. The [milestone 2 brief](milestones/2-distributed-execution.md#future-targets-76) defines the interfaces, the order of delivery and the demonstration.

**Work Distributor** keeps serving as described in [Relationship to Work Distributor](#relationship-to-work-distributor).

## Milestones

**1a, 1b and 1c: v0.1.** A complete local workflow, first with a [deterministic mock runtime](milestones/1a-mock-workflow.md), then with [real agents](milestones/1b-real-agents.md), then [refined over about five real changes](milestones/1c-operational-refinement.md).

**2: Distributed execution and WD parity.** The goal is to replace WD with native Processfile execution. Runs use several machines according to capability and load. Independent work continues while other runs are paused or await a person, and open decisions are gathered for one later review. Only at [parity](work-distributor-assessment.md) is retiring WD considered, and retirement needs the owner's separate approval.

**3: Efficient validation.** Measured bottlenecks decide what comes first: test profiles, affected-test selection, result and build reuse, parallel checks, or selective review after the base moves. Selection is compared with full runs before it gates a merge.

**4: Composition and integrations.** After about 20 real changes, we evaluate shared process packages, GitHub, CI, merge queues and release workflows.

**5 and 6: Experimentation, then optimization.** Controlled comparisons and retrospectives come first, then reversible recommendations.
