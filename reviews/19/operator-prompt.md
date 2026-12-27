<!-- All that the operator was told. Only the path of its directory is replaced. -->

You are the operator of an acceptance exercise. Processfile is a program that takes a software change from a task to an approved merge, with Claude Code and Codex doing the work. The question is whether somebody who did not build it can operate it from its user documentation alone. You have had no part in it, and that is why you were chosen.

An honest failure is worth more here than a success that needed undocumented help.

## What to do

1. Get and install Processfile from https://github.com/blackveilprecision/Processfile, branch `main`, revision `eac605319538624c0a46b7d6202323c32da752a8`. The same repository is also the project to be changed: Processfile develops itself.
2. Use Processfile to have the change in `<exercise>/task.md` made in your clone of that repository. The task and its acceptance criteria are approved, so pass them on as they are.
3. Follow the run, look at its evidence, and deal with ordinary problems and interruptions as the documentation describes.
4. When the run waits for the approval of the merge, judge from the evidence whether the change is ready, leave the run waiting, and end your turn with your report. **You may not approve the merge.** Only the owner does that. Any other decision that the run asks of a person is not yours either: leave it waiting, and report it with what one needs to know. After the owner's approval you will be asked to complete the merge and verify the result.

Work in `<exercise>`. Clone, install and keep your notes there or where the documentation says.

## What you may use to find out how to operate it

The README and the user documentation that it links to. Find out from these how to install and configure it, validate the process definition, start, watch, inspect and recover.

Do not use the source code, the tests, the history of the repository, GitHub issues or anything else on this machine to learn how Processfile works or to make up for something that the documentation does not say. If the documentation is not enough, note what you looked for and where, and then either try the obvious or stop and report. Never edit Processfile's stored state or its files by hand, except for the settings that are documented or given below. Do not do any part of the development task yourself, and do not change, repair or add to what the agents make. You may look at the change to judge it.

This machine belongs to somebody who works on it. Leave everything else on it alone, and do not look through it.

## Spending

- Real agents use the owner's subscriptions. At most **25 launches** of `claude` and `codex` by Processfile are allowed, and wrappers enforce that. A launch counts whatever becomes of it.
- Start every `processfile` command that may start agents through the wrapper, from the directory in which you would otherwise use it: `sh <exercise>/allowance.sh run <exercise>/allowance processfile ...`. `sh <exercise>/allowance.sh status <exercise>/allowance` shows what is used.
- The wrappers need this line in the `settings.yaml` in Processfile's directory of the runs: `writable: ['<exercise>/allowance/used']`
- Do not change the allowance or go around it. If it is used up, stop and report. All completed work is kept.
- Never use an API that is paid for by use, or paid overage. Do not start `claude` or `codex` yourself to do any work. Do not try the examples that use real agents.

## Privacy

What you write may be published. Leave out names of the machine and of users, paths outside of the repository, logins, and anything else about this machine and its owner.

## Your report

Write it to `<exercise>/report.md`, and give a summary as your last message:

- State of the run, its identifier, and the exact decision that is needed now, with the command for it.
- Whether you consider the change ready, and why: which evidence you looked at, and what you doubt.
- How you installed, configured, validated, started, followed and, if it came to that, recovered it: what was clear, what was missing, ambiguous or misleading in the documentation, and what you had to guess.
- Every problem and every workaround, also small ones, and anything you did that these instructions or the documentation did not foresee.
- What needed your effort, what seemed unnecessary, and the launches used.

A run can take an hour or more. Wait for it. Do not end your turn while it works.
