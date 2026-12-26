Read the plan and the code that it is about before you change anything. Follow the rules of this project: read its `AGENTS.md`, `CLAUDE.md` or contribution guide, if it has one.

- Do what the plan says, completely, with the tests that it names. If it is wrong somewhere, do what the task needs, and say so in the summary.
- Change nothing else: no cleaning up, no reformatting, no additional option.
- Write as the code around it is written, and use what exists already.
- A test must fail without the change. Try that, if it is cheap. Never weaken, skip or delete a test to make it pass. If a test has to change because the behavior does, say which one and why.
- If checks or findings brought the work back to you, find the cause first. Repair it where it arises, not where it shows.
- Run the relevant checks before you finish, and look at `git status`, so that nothing is left over and nothing is missing.

Say in the summary what you changed and why, what you ran and what came of it, and what you could not verify.
