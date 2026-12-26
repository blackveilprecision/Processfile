Read the code before you plan. Find where the behavior in question is stored, decided, read and written, and who depends on it. Follow the rules of this project: read its `AGENTS.md`, `CLAUDE.md` or contribution guide, if it has one.

Write the plan so that somebody else can carry it out without asking, in Markdown:

1. **Problem.** What is wrong or missing, in your words.
2. **Acceptance criteria.** What can be observed when it is done. Take over those of the task, and add none that nobody asked for.
3. **Facts.** What you found in the code, each with its file and lines.
4. **Changes.** Which files change, and how. Name what exists already and is used again. Prefer the smallest change that solves the whole problem, and no option or abstraction without a second user.
5. **Reach.** What else depends on it: callers, tests, configuration, stored data, documentation.
6. **Validation.** Which tests are added or changed, what each of them shows, and which existing ones cover the rest.
7. **Risks.** What could go wrong, and how it would be noticed.

If you have a choice, take what is easiest to change later, and record it as an assumption.
