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

## With real agents

This uses Claude Code and Codex as they are installed, with your login, and **turns of your subscriptions**. You need the CLIs that your process names, each logged in with a subscription. One that is paid for by use is refused, and variables such as `ANTHROPIC_API_KEY` are not passed on.

| CLI | Log in with | See the login with |
|---|---|---|
| [Claude Code](https://code.claude.com/docs/en/setup) | `claude auth login`, or for a machine without a browser a token of `claude setup-token` in the variable `CLAUDE_CODE_OAUTH_TOKEN` | `claude auth status` |
| [Codex](https://learn.chatgpt.com/docs/codex/cli) | `codex login` | `codex login status` |

In the directory of Processfile, with `processfile` and `PROCESSFILE_HOME` as in the steps above:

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

[real.yaml](examples/greeting/real.yaml) says which CLI has which role, and with which model. `processfile inspect` shows what every turn used, as far as the CLI says so. No merge in which real agents took part is automatic: you approve it, or [a delegate](#let-somebody-else-approve) that you named.

### Your own project

1. Install the program with `cargo install --locked --path .` in the directory of Processfile, and remove the alias and `PROCESSFILE_HOME` from above.
2. In your repository, start with this [Processfile.yaml](examples/rust-project/Processfile.yaml). Name the `target` branch, a runtime for each role, and the `checks`: the commands that must pass before a merge, with the files that decide what they examine.
3. Copy the [prompts](examples/prompts) to `.processfile/`. They say what matters in each role. Processfile itself adds the task, the evidence and the form of the answer.
4. `processfile validate --worktree` checks what is on disk. Commit it to the target: a run only ever uses what is committed there. `processfile validate` checks that.
5. Write the task into a file, with what has to be true afterwards, and give it to `processfile run --input`.

[Configuration](docs/architecture.md#3-configuration) describes the core settings and their defaults, such as `limits`, `timeout` and `blocking_severity`.

### Check prerequisites

A check in the base revision can declare what it needs. Each field under `requires` is optional.

```yaml
checks:
  unit:
    command: sh test.sh
    run_on: [post_implementation]
    required: true
    trusted_files: [test.sh]
    requires:
      command: command -v cargo && test -w "$HOME/.cargo"
      cpus: 2
      memory: 2GiB
      disk: 5GiB
```

Keep probes cheap and use trusted locations. They run on the recorded base inside the check boundary with the check's trusted files and timeout. Probes with identical commands, trusted files and timeouts run once per attempt. A nested command can use `git rev-parse "$PROCESSFILE_BASE^{commit}"` to select that base, even if the target moves.

Before each agent turn, Processfile checks all required prerequisites. Before testing or checking for merge it checks those for that trigger. An advisory check that cannot run gets no result and blocks nothing. A successful probe never counts as validation.

Use positive whole CPU counts and whole sizes in MiB or GiB. Declare peak additional disk space on the filesystem holding the state directory. For each resource the attempt reserves the largest requirement among the relevant required checks. Advisory checks can increase that reservation. Processfile samples available resources, accounts for other reservations and keeps 256 MiB of disk headroom. To restrict the combined claims further, set e.g. `capacity: { cpus: 4, memory: 8GiB, disk: 20GiB }` in `settings.yaml`. CPU and memory already in use may also count as reserved.

For integration, #59 owns the architecture and milestone brief. #60 can use the engine's `setup:` blocks and `ready.*` executions. A setup change after a passing probe can still cause a product failure in the check. The next attempt probes again. Same-candidate revalidation after such failures belongs to #62. For S22, reservations cover one state directory. Queuing, automatic wake-up, measuring peak and retained bytes by filesystem and cache cleanup remain for 2.4.

### While it runs

`run` works in the foreground, for minutes or hours. It can be killed at any time, and so can the computer: `processfile status` says where the run stands, and `processfile resume <run>` goes on. Completed results are never repeated. An agent that is still at work then is waited for.

| What happened | What the run does |
|---|---|
| A required probe fails, a resource cannot be measured or a demand can never fit | The run pauses for setup. Inspect the reason and logs, repair the environment and use `resume` |
| Capacity is temporarily short | The run pauses until you use `resume`. Another run can withdraw a pending launch after an interruption to reclaim its reservation. This also pauses the affected run once for capacity without spending a retry |
| An agent's turn was cut off, by a crash or by whoever killed it | The turn continues in its session, or in a new one if the CLI cannot do that. It may repeat its last command. After two repetitions in a row, the run pauses |
| An agent gave no usable answer, or reached its time limit | A new session tries again. After two repetitions in a row, the run pauses |
| The subscription has no usage left | The run pauses and shows the reset time, if the CLI names it. `resume` after that continues the session |
| A CLI failed in a way that Processfile does not know, or has no login | The run pauses at once and says where the output is. Look at it before you use `resume` |
| Work needs your approval, or a limit is used up | The run waits, and lists what you can decide |

An implementer that is started again finds its files as they were, in the same session or a new one. Every other role starts with a fresh copy of the repository, so do not count on anything that it had changed there.

`limits.retries` changes the number of repetitions. Being cut off never uses up the retries of failures, or the other way round, but every start of a CLI uses your subscription.

With `focused_rechecks: true` in `settings.yaml`, which is off by default, new runs get focused rechecks: after a correction, review focuses on changed behavior, dependencies and open findings, and a repetition without new grounds is held for your decision (`ReviewerDisagrees`, never delegable) instead of starting a round. `processfile report <run>` shows follow-ups and held repetitions. Remove the key to disable it for later runs. [How it works](docs/review-value.md).

### Several Claude accounts (Linux)

Claude Code turns can use one of several logins of yours, in an order that you give, or always the same one. Only `settings.yaml` in the directory of the runs can say so. No repository, process definition or stage can.

**Before you list an account**, make sure yourself that its turns are charged to its subscription allowance, and that overage, usage credits and any paid API or billing fallback are disabled for it. Do not list an account for which you cannot confirm this. The login check cannot establish any of it: it only refuses logins that are paid for by use. Processfile notices overage only after a turn, which may then already have been charged.

Log in to each account in a directory of its own below `~/.claude-accounts`, and name the directories:

```sh
CLAUDE_CONFIG_DIR=~/.claude-accounts/main claude auth login
CLAUDE_CONFIG_DIR=~/.claude-accounts/spare claude auth login
```

```yaml
claude_accounts:
  order: [main, spare]   # each is the login in ~/.claude-accounts/<name>
  pin: main              # optional: only this one, and never another
```

Neither a directory there nor its `.credentials.json` may be a link, and an account with one is refused. Do not copy one login into two directories: that cannot be noticed. The variable `CLAUDE_CODE_OAUTH_TOKEN` is not passed to a turn on an account. macOS is refused, because Claude Code may take its login from the keychain there.

- Each turn uses the first account in `order` that is not held, or only the pinned one. If none can be used, the run waits, and nothing is launched.
- An account that reaches its usage limit is held on this machine until its reset time, also after a restart. The run pauses as usual, and `resume` continues on the next account. If the reset time cannot be read, the account is held until you release it with `processfile accounts release <name>`. No run continues by itself after that either.
- A launch that has not begun yet is refused when its account is held or released meanwhile, or when the ledger cannot be read. The run pauses without using a retry. The reason lists what may have happened, because which of these it was is not recorded.
- If the login check refuses an account, the run is not started, or pauses, and names the account. No other account is tried and nothing is held. That it passes says nothing about how a turn is charged.
- A session continues only if every agent launch for this work since then used the same account. After a launch on another account, or after a change between one account and none, a new session begins.

To retire an account, remove it from `order`, or remove `claude_accounts` to use only your usual login again. Everything below `~/.claude-accounts` stays hidden from the stages as long as it is there, with one exception: a Claude Code turn sees the one login directory that it uses. That is the account selected for it or, without `claude_accounts`, the usual login if `CLAUDE_CONFIG_DIR` names one there, as described below. The other directories there stay hidden from that turn, and all of them from every other stage. What a link there leads to is hidden as well, also through a linked directory to a linked login. If that cannot be hidden from a stage or examined, for example a link that leads nowhere, nothing starts, configured or not, and the error names only the entry. To retire a login completely, log out there or delete its directory, but never move it elsewhere. If `accounts/ledger.json` in the directory of the runs is damaged, for example with a time that is none, only turns on accounts stop, with an error that names the file.

Without `claude_accounts`, also after you removed it, `CLAUDE_CONFIG_DIR` may name an existing directory directly in `~/.claude-accounts` as your usual login. Only Claude Code turns see that directory, and nothing else there. No hold is recorded or respected for it. It has to be the full path without `..`. A link elsewhere may lead to it, but neither the directory nor its `.credentials.json` may be a link. If it cannot be shown alone, no turn starts, and the error names only the variable and the reason. Only the variable counts: if `~/.claude` is a link to such a directory, set the variable. On macOS this is about files, not about logins in the keychain.

### Let somebody else approve

You can let somebody else, such as an agent that reviews the result, approve merges in your place. Say so in `settings.yaml` in the directory of the runs, which no repository and no stage can change:

```yaml
delegates:
  - delegate: reviewer
    granted_by: Ada
    repository: /home/ada/project
    target: main
    may: [approve, fix]
```

`repository` is the full path of the main checkout, also if you work in another worktree. `processfile status` then also shows the command for the delegate, `processfile decide <run> approve --for <id> --as reviewer`, with an identifier of its own. What was approved this way is recorded as the delegate's decision, not as yours. Whoever acts for you must use `--as`: Processfile cannot see who gives a command.

Without `may`, a delegate can only approve. Use `may: [fix]` for corrections alone. With both permissions, `status` offers both commands while a reviewed candidate awaits approval and every reason allows delegation. To request a correction, give a nonblank message.

```sh
processfile decide <run> fix --for <id> --as reviewer --message "Cover empty names in the test."
```

The implementer gets the message and the new candidate goes through checks, review and approval again. This grants no extra attempts.

By default, broken compatibility and lasting consequences of plan decisions [stay with you](docs/architecture.md#10-approval). To delegate either, list its name alone. To delegate both, use this grant in place of the first one.

```yaml
delegates:
  - delegate: reviewer
    granted_by: Ada
    repository: /home/ada/project
    target: main
    may: [approve, fix]
    allow_reasons: [broken_compatibility, lasting_consequences]
```

Every reason must be covered. Unclassified paths and real runtimes need no opt-in. Security, data loss, `human_paths`, shared files, disputed validation, unresolved held repetitions, provisionally allowed findings and missing required checks always stay with you. Trusted files have one exception below. `may` still limits the actions. Nothing becomes automatic.

Before acting, the delegate must independently check the agreed scope, diff, checks and reviews. Read the reasons in `status` and examine flags and lasting decisions with `report` and `inspect`. Each opt-in covers every such flag or decision for the reviewed candidate, including flags from failed attempts. The engine cannot tell a small compatibility break from a large one. Leave spending, changes of scope or architecture, irreversible operations such as live migration and material disagreements to the owner. Neither `approve` nor `fix` authorizes them. Publishing a change gives no permission to apply it to irreplaceable data.

The engine checks the identifier, current grant, action and reasons when recording a decision. Remove the grant to stop future decisions. Recorded decisions stand. Under Trusted Local, names are declarations. These checks guard against mistakes and cannot prevent tampering.

Earlier versions refuse settings containing `may` and runs with decisions under grants that allow `fix`. Versions without `allow_reasons` also refuse settings containing it and runs with decisions under such grants.

#### Authorize one trusted-file change in advance

For example, to change only a model in `Processfile.yaml`, prepare the exact patch yourself and include it in the task. From the main checkout, reserve a run. This prints the run ID and base commit and starts nothing. Use that base and a separate Git index to compute the entire expected tree independently.

```sh
processfile run --input ../task.md --reserve
base=0123456789abcdef0123456789abcdef01234567  # replace with the printed base
(
  set -e
  scratch=$(mktemp -d)
  export GIT_INDEX_FILE="$scratch/index"
  git read-tree "$base"
  git apply --cached ../change.patch
  git write-tree
)
```

Keep the first `delegates` grant above. In the same machine settings file, add this entry with your actual values. Use the full output of `git write-tree` and exactly one entry per run.

```yaml
authorizations:
  - run: '1a2b3c4d'
    repository: /home/ada/project
    target: main
    base: '0123456789abcdef0123456789abcdef01234567'
    tree: '89abcdef0123456789abcdef0123456789abcdef'
    delegate: reviewer
    granted_by: Ada
```

Bind it **before** resuming. Substitute your run ID throughout.

```sh
processfile authorize 1a2b3c4d
processfile resume 1a2b3c4d
processfile status 1a2b3c4d
processfile inspect 1a2b3c4d
processfile report 1a2b3c4d
```

At approval, `status` checks the candidate and shows the delegate command if eligible. After independent review of scope, diff, checks and reviews, the delegate uses that command, for example `processfile decide 1a2b3c4d approve --for 946f58dba4a2 --as reviewer`. Inspect the events and approval evidence with `inspect` and the attribution with `report`.

This covers only the trusted-file reason for one approval. It never covers `fix`, flags or other exceptional reasons, even with `allow_reasons`. Unclassified paths and real runtimes still need no opt-in. Required checks must pass. Git must be able to copy and strictly validate the trees, including unchanged files. Even an irregular old file mode can prevent delegation. A moved target, different content, extra path or different mode means you must decide yourself or reserve anew.

To withdraw, remove the entry or grant before recording. Restoring identical settings restores unused authority. Recorded decisions stand. Use `cancel` before merge to stop the run. After interruption, repeating an identical binding or delivering the same decision again has no additional effect. Check `status` and use `resume` to continue. Once any attempt starts, even planning, you cannot add authorization. To replace a binding, cancel and reserve again. If fresh approval is needed after use, decide personally.

Older programs refuse settings containing `authorizations` and cannot start stages with that file. They also refuse bound runs even after you remove the key.

## Commands

| Command | Purpose |
|---|---|
| `processfile validate` | Check the process definition on the target branch, or with `--worktree` the files on disk |
| `processfile run --input <file>` | Start a run, and work on it until it completes, pauses or needs a person |
| `processfile run --input <file> --reserve` | Reserve a run before any attempt |
| `processfile authorize <run>` | Bind advance authorization from machine settings before resuming |
| `processfile status [run]` | Where runs stand, why, and what is possible now |
| `processfile report <run>` | What one run achieved and took, including time, waiting, attempts, findings, decisions and usage. It only reads. |
| `processfile metrics [run]` | [Measure runs](#measuring-runs), combine exports and compare with a baseline |
| `processfile inspect <run>` | Everything that is recorded: evidence, findings, decisions, defects and events |
| `processfile resume <run>` | Continue a run that is paused, or whose process was killed |
| `processfile decide <run> <action> --for <id>` | Answer what a run waits for, with `--as <delegate>` to approve or ask for a correction in the user's place |
| `processfile decisions list [run] [--all] [--json]` | List provisional decisions of one run or all runs |
| `processfile decisions feedback <run> <number> <kind> [--message <text>]` | Record a person's feedback on one decision |
| `processfile defect add <run> --message <text>` | Record a defect that was found after the merge, with `--severity` low, medium, high or critical if it is known |
| `processfile defect update <run> <number>` | Correct a defect with `--message <text>`, `--severity <level>` or both |
| `processfile defect list [run]` | List defects of one run or all runs, optionally with `--json` |
| `processfile accounts release <name>` | Let turns use a [Claude account](#several-claude-accounts-linux) again that is held after a usage limit. No run continues by itself |

`report` marks unfinished durations as incomplete and unreported usage as unknown. Costs are runtime estimates, not charges. It shows whether each completed plan check accepted or rejected the plan and how many objections a rejecting check raised. `report` and the text of `inspect` label each provisional decision about a plan as applying to the latest plan or a superseded one. The latest plan need not have been accepted.

`status` and `inspect` print JSON with `--json`. The exit code is 0 if the command succeeded or the run completed, 1 after an internal error, 2 if the usage or the configuration is wrong, 10 if the run is paused, 11 if it waits for a person, and 12 if it was stopped.

Runs are kept in `~/.local/state/processfile`, or in `PROCESSFILE_HOME`, and never in your repository.

Agents and checks run within rules of the operating system. They can write in their own copy of the repository, in temporary directories, and in the caches of common tools, but not in your checkout or in settings that exist. Known places of keys are hidden, and variables that look like secrets are not passed on. This prevents accidents. It is no protection against hostile code: the network is open, and [some gaps](docs/architecture.md#12-persistence-and-recovery) are known. Agents are told to publish nothing, such as with `git push`, but nothing stops one that does it anyway. If the rules cannot be set up, nothing starts.

If a tool has to write elsewhere, add the place to `settings.yaml` in the directory of the runs:

```yaml
writable:
  - ~/.cache/our-tool
```

`diagnostics.jsonl` in the same directory notes which commands and options were used, never their values. For a turn of an agent that failed, it notes the kind of failure, the stage, and the CLI with its version, but not what was said. Nothing is sent anywhere.

**Upgrading a state cannot be undone.** Feedback needs a change of the database. Once a state has been upgraded, `6282d23` and every earlier version refuse to open it. Until this is published and accepted, use the new program only with isolated states made for it and with disposable copies, never with a state that is still needed.

Finish or stop runs of the earlier version first. Opening a state for writing upgrades it, including with `status`, `inspect` or `report`. The commands `validate`, `metrics`, `defect list`, `decisions list` and a refused `defect update` or `decisions feedback` leave its version alone.

### Provisional decisions

`processfile decisions list [run]` reads one run or all runs in the state, including those still under way. A decision keeps its number, starting at 1 in the order recorded within its run. Decisions with consequences that last after reverting the code come first. Within each group the order is by confidence (unknown, low, medium, high), then newer run first, then ascending number. The consequences themselves are shown but their text is never compared.

By default the list counts each omitted decision once, under the first applicable mark.

- **Superseded** means the decision concerns a plan whose digest differs from the latest plan's. Decisions about findings never get this mark.
- **Settled** means the person's feedback settles the decision.
- **Routine** means a decision about a plan with high confidence and no lasting consequences.

Use `--all` for every decision with all its marks. A count is no review. Neither marks nor missing feedback imply agreement or correctness. With `--json`, `decisions` includes every decision and its feedback, and `unreadable` lists run IDs. Listing all runs names unreadable ones on stderr and continues. Asking for an unknown or unreadable run fails.

`processfile decisions feedback <run> <number> <kind> [--message <text>]` appends dated feedback from a person. Delegates cannot give it. As with other commands, the program cannot verify who uses it. Use `inspect` to see the record too.

- `agree`, `disagree`, `accept-anyway` (you would have chosen differently but it stays) and `supersede` (something else replaced it) settle a decision. `defer` leaves it open or reopens it. The last of these five counts.
- `context` and `preference` add text without changing whether the decision is settled. A preference takes effect only when a person writes it into a task or the repository's instructions.

Only `agree` and `defer` may omit the message. Blank messages, unknown runs, numbers or kinds, commands from inside a stage and an exact repeat of the last kind and message for that decision are refused. Feedback changes no run, starts nothing and reaches no agent. To correct the work, start a new run.

### Defects

For a merged run, `defect update` appends a dated correction. Fields you omit keep their values. You can set or change severity using the levels for `add`, but cannot clear it. A blank message, an unknown run or defect, a command from a stage and a correction that changes nothing are refused. Use `inspect` to see the first record and all corrections.

`defect list` reads runs newest first, then defects in ascending number order. It shows the run, number, current severity and message, merge commit and original time, plus the count and times of any corrections. With `--json` the object contains `defects` and `unreadable` (run IDs). Corrected defects include `first` (original message and severity) and `corrections` in order, with null for unchanged fields. Listing all runs names unreadable ones on stderr and continues. Asking for an unknown or unreadable run fails.

### Measuring runs

Use [offline handoff measurement](docs/measuring-handoffs.md) to combine a metrics export with private observations of activity, queueing and decisions.

`processfile metrics <run>` shows one run. Omit the identifier to see all local runs and a summary. The command reads the state without initializing or upgrading it. SQLite may create its own WAL and shared memory files. The usual command diagnostics still apply.

```sh
processfile metrics --json > here.json
processfile metrics --from here.json --from elsewhere.json --baseline earlier.json
```

Each `--from` adds an export to the current group. With any such option only exports are read. Repeat `--baseline` to build a second group for comparison with local runs or exports. Both options require omitting the run identifier. The groups must have no run in common, even among unreadable runs.

**JSON versions 1 and 2.** An export uses version 2 if any exported run has corrections and version 1 otherwise. Readers that predate corrections refuse version 2. Add `--json` to any form. The object contains `version`, `unreadable` (run IDs), `runs` (ordered by start time and ID) and `summary`. A comparison adds `baseline` with its own `summary` and `differences` (current minus baseline for each median and P90). Import reads only the current group's records and unreadable IDs and recomputes the summaries and usage totals. An unknown or mismatched version is an error.

Each run has the following fields. A null value means missing, open or inapplicable.

- `run`, `base`, `merge_commit`, process `snapshot` digest, `rules` version and ordered `events` digests. The `state` is `running`, `paused`, `awaiting_human`, `completed` or `stopped`. Look at `cancelled` and `why` for cancellation, waits and failures. Only `merge: "merged"` counts as merged. Other values are `not_merged` and `unknown`.
- `time` gives the first and last recorded events (`from`, `to` in UTC), elapsed milliseconds (`ms`) and whether the run `ended`. Each entry in `waits` and `pauses` has the same times and a fixed `why` category. Open intervals have null end and duration. Subtracting waits and pauses still includes time when no process worked on the run.
- `attempts` gives number, stage, start (`from`), `ms`, `result`, objection count and agent `turn`. The engine's `counters` include corrections, reconciliations, test and pre-merge repairs, review rejections, replans, refreshes and interruptions.
- `findings` counts each severity and disposition. Each defect in `defects` has a number, original severity (possibly `unspecified`) and `recorded_at`. A run with corrections also has `corrections` in recorded order. Each gives the defect number, the number of defects already recorded (`after_defects`), the resulting severity and the correction time. Measures count each defect once at its current severity. Approval gives `by` (`person`, `delegate` or `policy`) and whether it still `counts` (unknown under other rules).
- A turn gives `model`, `cli` (`codex`, `claude-code` or `mock`), `cli_version`, `input` tokens including `cached`, `output` tokens, `estimated_cost` in millionths of a dollar and a `missing` category for absent records. For each usage field, `usage_total` gives the reported `total` (null if none) and the number of `missing` attempts.

These are all the non-null words for attempts, run and interval reasons, absent turns and findings. Within a turn, `missing` is null when the agent record is available.

| Field | Values |
| --- | --- |
| `result` | `under_way`, `succeeded`, `rejected_plan`, `refused`, `checks_not_passed`, `target_moved`, `not_merged`, `unknown`, `incomplete`, `interrupted`, `not_started`, `usage_limited`, `blocked`, `no_capacity` |
| `why` | `blocked`, `usage_limited`, `retries_exhausted`, `approval`, `missing_information`, `plan_deadlock`, `limit`, `unknown_merge`, `no_capacity` |
| `missing` | `under_way`, `nothing_recorded`, `record_unreadable` |
| `severity` | `low`, `medium`, `high`, `critical` |
| `disposition` | `open`, `disputed`, `blocking`, `blocking_replan`, `rejected`, `pre_existing`, `nonblocking`, `allowed`, `minor`, `fixed` |

The export omits contents and sessions. Only a version word is kept from CLI version text. Unrecognized versions and invalid model names become `unrecognized`. So do models starting with `/`, `.` or `file:` (any case), containing `:/` or `//`, or having a `..` path segment. A relative name like `models/x` is indistinguishable from `provider/model` and is exported.

A readable copy supersedes an unreadable one. For each run ID the longest event history and longest defect history win independently. Defects and corrections form one history ordered by `after_defects`, even when times coincide. Every shorter history must be a prefix of the longest and equal lengths must agree. Only exported facts are compared. Histories differing only in message text are indistinguishable because neither text nor anything derived from it is exported. Records with equal event counts must otherwise agree, except that known approval validity fills in unknown validity. Contradictions fail the command.

The summary counts readable runs, unreadable IDs, merges, remaining runs by state, cancellations and runs per snapshot and rules version. Its `measures` cover merged runs only. They include elapsed and adjusted time, attempts, repeats beyond the first per stage, rejected plans, repairs, review rejections, replans, findings and defects by severity and overall, tokens and cost. Each row gives contributing `runs`, the median (mean of the middle pair for even counts) and nearest-rank `p90` from ten values on. Usage rows include only complete totals for that field and count `missing_attempts` across all merged runs.

The JSON keys and measure names are listed below.

| Object | Names |
| --- | --- |
| `counters` | `plan_corrections`, `reconciliations`, `test_repairs`, `pre_merge_repairs`, `review_rejections`, `replans`, `refreshes`, `interruptions` |
| `summary` | `runs`, `unreadable`, `merged`, `states`, `cancelled`, `versions`, `measures` |
| `correction` | `defect`, `after_defects`, `severity`, `recorded_at` |
| `measure` | `time_to_merge_ms`, `time_without_waits_and_pauses_ms`, `attempts`, `repeated_attempts`, `rejected_plans`, `repairs`, `review_rejections`, `replans`, `findings`, `defects`, `findings_low`, `defects_low`, `findings_medium`, `defects_medium`, `findings_high`, `defects_high`, `findings_critical`, `defects_critical`, `defects_unspecified`, `input_tokens`, `cached_tokens`, `output_tokens`, `estimated_cost` |

## More

- [Vision](docs/vision.md): the purpose and the goals
- [Architecture](docs/architecture.md): how it behaves, and what is guaranteed
- [Operator scheduling](docs/operator-scheduling.md): superseded checks and stalled reviews
- [Milestone 1a](docs/milestones/1a-mock-workflow.md) and [1b](docs/milestones/1b-real-agents.md): what works, and what comes next
- [AGENTS.md](AGENTS.md): how to work on this repository. `sh scripts/check.sh` runs everything that has to pass
