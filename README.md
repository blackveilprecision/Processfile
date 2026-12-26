# Processfile

**Development Process as Code.** A project describes in `Processfile.yaml` how changes are planned, implemented, checked, reviewed and merged. Processfile takes a task through that process: agents do the work, the project's own commands check it, and a deterministic engine decides what comes next. It says why, and nothing is merged that was not examined.

**Status:** Milestone 1b, in progress. The whole process works, from a task to a local merge, with Claude Code and Codex or with a *mock* that plays a script. With real agents it has made one useful change so far, its own command `report`. The [roadmap](https://github.com/blackveilprecision/Processfile/issues/1) shows the progress.

## Try it

You need macOS or Linux, [Rust](https://rustup.rs) 1.89 or later with a C compiler, and Git 2.38 or later. Linux also needs [bubblewrap](https://github.com/containers/bubblewrap) (the package `bubblewrap`), and a system that allows it unprivileged user namespaces. Only the first build needs the network, for the dependencies.

```sh
git clone https://github.com/blackveilprecision/Processfile
cd Processfile
sh examples/greeting/demo.sh
```

This builds the program and works on six tasks in temporary repositories, which are removed at the end. It prints every command, and ends with `All six runs went as expected.`

| Run | What happens |
|---|---|
| `automatic` | Everything succeeds. The policy allows this change to be merged automatically |
| `replanned` | The plan is rejected before it is implemented, and again because of the review. A person approves the merge |
| `dispute` | A check fails, then the review rejects the change. A last question cannot be settled, so it is decided provisionally, and only the merge waits for a person |
| `interrupted` | The program is killed while the implementer works, and again in the middle of the merge. Nothing is lost or done twice |
| `moved` | Somebody changes `main` while a person decides. The approval no longer counts, and the change is examined again on the new `main` |
| `disabled` | The candidate disables a required check. That has no effect, and a person is told |

The scripts of the agents are next to [demo.sh](examples/greeting/demo.sh), and the process is in [Processfile.yaml](examples/greeting/project/Processfile.yaml).

### Step by step

This is the second run by hand, in a repository of your own. Git must know your name and email address for its first commit (`git config --global user.name` and `user.email`):

```sh
cargo build
alias processfile="$PWD/target/debug/processfile"
export PROCESSFILE_HOME="$(mktemp -d)"
task="$PWD/examples/greeting/approval.md"
project="$(mktemp -d)"
cp -R examples/greeting/project/. "$project"
cp examples/greeting/replanned.yaml "$project/.processfile/mock.yaml"
cd "$project"
git init --initial-branch=main && git add --all && git commit -m Initial

processfile validate
processfile run --input "$task"
```

The run stops, says why, and lists the commands that are possible now. The identifiers are different each time:

```
Run 40a23930: awaiting_human
  Reason:    approval of the merge, because a changed path is not in `automatic_paths`
  …
  Possible now:
    processfile decide 40a23930 approve --for 946f58dba4a2
    processfile decide 40a23930 fix --for 946f58dba4a2 --message <text>
    …
```

Here, `40a23930` is the run, written `<run>` below, and `946f58dba4a2` stands for exactly what was examined, written `<id>`. If anything about that changes, the engine refuses the decision and `processfile status` shows a new one. Look at what happened, and approve it with the command that was printed:

```sh
processfile inspect <run>
processfile decide <run> approve --for <id>
sh greet.sh Ada
```

### With real agents

This uses Claude Code and Codex as they are installed, with your login, and **turns of your subscriptions**. A login that is paid for by use is refused. In the directory of Processfile, with `processfile` and `PROCESSFILE_HOME` as above:

```sh
task="$PWD/examples/greeting/approval.md"
project="$(mktemp -d)"
cp -R examples/greeting/project/. "$project"
cp examples/prompts/*.md "$project/.processfile"
cp examples/greeting/real.yaml "$project/Processfile.yaml"
cd "$project"
git init --initial-branch=main && git add --all && git commit -m Initial

processfile run --input "$task"
```

[real.yaml](examples/greeting/real.yaml) says which CLI has which role, and with which model. `processfile inspect` shows what every turn used, as far as the CLI says so. A person has to approve every merge in which real agents took part.

For a project of your own, start with this [Processfile.yaml](examples/rust-project/Processfile.yaml) and copy the [prompts](examples/prompts) to `.processfile/`. They say what matters in each role. Processfile itself adds the task, the evidence and the form of the answer.

## Commands

| Command | Purpose |
|---|---|
| `processfile validate` | Check the process definition on the target branch, or with `--worktree` the files on disk |
| `processfile run --input <file>` | Start a run, and work on it until it completes, pauses or needs a person |
| `processfile status [run]` | Where runs stand, why, and what is possible now |
| `processfile report <run>` | What one run achieved and took, including time, waiting, attempts, findings, decisions and usage. It only reads. |
| `processfile inspect <run>` | Everything that is recorded: evidence, findings, decisions, defects and events |
| `processfile resume <run>` | Continue a run that is paused, or whose process was killed |
| `processfile decide <run> <action> --for <id>` | Answer what a run waits for |
| `processfile defect add <run> --message <text>` | Record a defect that was found after the merge, with `--severity` low, medium, high or critical if it is known |

`report` marks unfinished durations as incomplete and unreported usage as unknown. Costs are runtime estimates, not charges.

`status` and `inspect` print JSON with `--json`. The exit code is 0 if the command succeeded or the run completed, 1 after an internal error, 2 if the usage or the configuration is wrong, 10 if the run is paused, 11 if it waits for a person, and 12 if it was stopped.

Runs are kept in `~/.local/state/processfile`, or in `PROCESSFILE_HOME`, and never in your repository.

Agents and checks run within rules of the operating system. They can write in their own copy of the repository, in temporary directories, and in the caches of common tools, but not in your checkout or in settings that exist. Known places of keys are hidden, and variables that look like secrets are not passed on. This prevents accidents. It is no protection against hostile code: the network is open, and [some gaps](docs/architecture.md#12-persistence-and-recovery) are known. Agents are told to publish nothing, such as with `git push`, but nothing stops one that does it anyway. If the rules cannot be set up, nothing starts.

If a tool has to write elsewhere, add the place to `settings.yaml` in the directory of the runs:

```yaml
writable:
  - ~/.cache/our-tool
```

`diagnostics.jsonl` in the same directory notes which commands and options were used, never their values. Nothing is sent anywhere.

## More

- [Vision](docs/vision.md): the purpose and the goals
- [Architecture](docs/architecture.md): how it behaves, and what is guaranteed
- [Milestone 1a](docs/milestones/1a-mock-workflow.md) and [1b](docs/milestones/1b-real-agents.md): what works, and what comes next
- [AGENTS.md](AGENTS.md): how to work on this repository. `sh scripts/check.sh` runs everything that has to pass
