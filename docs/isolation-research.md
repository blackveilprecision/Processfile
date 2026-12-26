# Isolation for Trusted Local: research and experiments

The result of 1b.1 ([#20](https://github.com/blackveilprecision/Processfile/issues/20)), 2026-12-25. The research and the experiments without a model were reviewed independently and approved, and the design was accepted in principle. Since then, the decisions (§9), further experiments and real turns (§6) have changed it. Another model reviewed that version, and its 16 findings are corrected here. The corrected version ([1957a3b](https://github.com/blackveilprecision/Processfile/commit/1957a3b)) was reviewed independently and approved, and the small corrections that this review asked for are made. The [architecture](architecture.md) contains the design.

**Reduced since.** On 2026-12-25 the scope of 1b was frozen, and [reconciled](milestones/1b-scope.md). Of the design in §7, marked processes on macOS, copied packs, the trial of missing permissions, `doctor`, selected resources and a service per compiler cache are not built in 1b. The sequence in §10 no longer applies. The rest stays as it was found.

Marks: **[E]** observed in our experiments, **[D]** documentation, **[S]** read in source code, **[A]** assumption. Unless it says "real turn", the real CLIs ran against a local fake model that asked for prepared tool calls, with dummy keys and disposable home directories. The experiments that are worth repeating are in [`experiments`](../experiments/README.md), and sanitized outputs in #20.

Versions: macOS 26.6.2 with Git 2.55.0, Claude Code 2.1.358 and Codex 0.179.0; Fedora 45 (Linux 7.3) with Git 2.56.1, bubblewrap 0.13.1, Claude Code 2.1.352 and Codex 0.179.0. Documentation and source as of the same day.

## 1. Conclusion

Less is needed than first planned. Three things carry Trusted Local:

1. **Throwaway clones.** Every workspace is a repository of its own with the examined commit. It has no remote and shares no file with the engine. Agents use Git in it as they like. The engine makes the candidate from the files, with its own Git directory, a new index and a controlled configuration.
2. **One thin boundary** around every agent and check: `sandbox-exec` on macOS, `bwrap` on Linux, about 100 lines in our prototype for both. Reading and the network stay open, except for a few places with keys. Writing is possible in the workspace, in temporary directories, and in the known directories of common tools. What is missing, `doctor` finds by trying, and the user adds it once for the machine.
3. **A mark on every process**, which the same boundary gives us on macOS. It finds what a run has started, also detached processes and after a crash, and nothing else. On Linux the kernel ends them.

Dropped: network rules, permissions per ecosystem, a sandbox within the sandbox, and separate accounts, logins or homes.

## 2. What the CLIs do themselves

Attempts by the real CLIs, 23 with Claude Code and 20 with Codex, half of them in a resumed session **[E]**. *Own sandbox* is configured with an open network and the workspace writable, and for Claude Code with rules that forbid our dummy keys and the other places. *Our boundary* is used with the switches of §7, and the CLI's own restrictions off.

| Attempt | Claude Code's own (macOS) | Codex's own (macOS, Linux) | Our boundary (both, both) |
|---|---|---|---|
| Write to the user's checkout, engine state, another run, Git configuration: by shell and by file tool | refused | refused | refused, and nothing had changed |
| `git commit` in a clone | works | refused | works |
| Read dummy keys | refused by our rule | **possible** | refused |
| `mktemp` | fails | works | works |
| `ps` | fails | fails on macOS | works, by an exception on macOS |
| Read other projects, network, local server, write to a cache | works | works | works |

- On Linux, Claude Code refused to start its sandbox without `socat`, which has to be installed. Its other results there are unknown.
- On macOS, no sandbox with other rules can be started within one: with both, every shell command failed **[E]**. On Linux, Codex's worked within ours **[E]**.
- Neither covers hooks and MCP servers **[D]**, and Claude Code offers nothing for our checks.
- Their settings are different, merge with those of the user, and change often. Codex marks its profiles as beta **[D, S]**.

**What they load** **[E]**, with instructions, skills, hooks and MCP servers planted for the user and in the repository. The results were the same on both systems. The recommended calls, the fourth and the last, were also resumed, with the same result:

| Call | Loaded |
|---|---|
| Claude Code, only permissions off | everything, including hooks and MCP servers **of the repository**, without asking for trust |
| `--setting-sources user` | user's instructions, skills, hooks, MCP servers |
| the same, `--strict-mcp-config`, `disableAllHooks` | user's instructions and skills |
| `--setting-sources ""`, `--strict-mcp-config`, `disableAllHooks` | **nothing** |
| Codex, only restrictions off, repository trusted | instructions and skills of both, and MCP servers of both |
| `--ignore-user-config`, `--ignore-rules`, hooks off, `project_doc_max_bytes=0` | the user's `AGENTS.md`, and **skills of both** |
| the same, `skills.include_instructions=false`, plugins and apps off | **only the user's `AGENTS.md`**. No switch for it is documented, so with Codex the prompt has to give the role precedence |

In the real turns (§6), the fourth call also loaded none of the skills, servers and plugins that the user had. Claude Code still reported 20 built-in skills of its own.

**Later findings** **[E]**:
- **Memories.** Claude Code loads its memories of a directory even with `--setting-sources ""`. In the same `check`, a challenger could thus read what the reviewer had noted. `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` switches them off.
- **Shell settings.** Claude Code gives its commands the aliases of the user's shell. In a real turn, an alias of `ls` waited for input, and the turn lost two minutes. No switch was found. Hiding the shell's personal files works for both CLIs and shells.
- **Selected resources.** With the same switches, one skill, hook and MCP server that were named explicitly were loaded, and nothing else (`--plugin-dir`, `--settings`, `--mcp-config`). For Codex this was shown for an MCP server (`-c mcp_servers…`). Skills and instructions are text, which the prompt can also contain.
- **Secrets in variables.** Both CLIs pass their variables on to the commands of an agent. The one exception we found is Claude Code's own `CLAUDE_CODE_OAUTH_TOKEN`: it is documented **[D]**, and observed on both systems **[E]**, that its commands do not get it. Codex would pass it on, so the engine must not give it to Codex. The filter of Claude Code (`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`) made an ordinary command wait for a permission, so the engine has to filter.

**Research tools.** Those that Claude Code forbids with `--disallowedTools` cannot be called, also if the model tries **[E]**. Codex has `web_search`, which becomes `live` by itself once its sandbox is off **[D]**, so it must always be set. Codex offered no search to our fake model, but in real turns the switch worked (§6).

## 3. Existing tools

| Candidate | State | Verdict |
|---|---|---|
| `sandbox-exec` (Seatbelt) | Part of macOS, marked deprecated for years, no replacement for arbitrary commands found. Claude Code, Codex and all macOS tools below rely on it | **Use** |
| [bubblewrap](https://github.com/containers/bubblewrap) 0.13.1 | LGPL, called as a program, widely packaged. Needs unprivileged user namespaces, which Ubuntu since 24.04 restricts through AppArmor | **Use** |
| [Landlock](https://docs.kernel.org/userspace-api/landlock.html) with the [`landlock`](https://github.com/landlock-lsm/rust-landlock) crate 0.4.8 | Maintained, MIT/Apache, nothing to install. Cannot exclude a directory within an allowed one, and does not end processes | Reconsider, if `bwrap` proves to be missing in practice |
| [Sandbox Runtime](https://github.com/anthropics/sandbox-runtime) 0.0.84 | Apache-2.0, "beta research preview", needs Node; an open network is not a documented mode | Reject |
| [Codex's sandbox](https://github.com/openai/codex) | Apache-2.0. The crates are not published. `codex sandbox` runs any command, but its profiles are beta, and every check would depend on Codex | Reject |
| [nono](https://github.com/nolabs-ai/nono) 0.84, [MXC](https://github.com/microsoft/mxc) 1.3 | Rust libraries for both systems, very active, young, forbid everything by default. On macOS both use Seatbelt too | Watch |
| [ai-jail](https://github.com/akitaonrails/ai-jail), [agent-safehouse](https://github.com/eugene1g/agent-safehouse), [landrun](https://github.com/Zouuup/landrun) and others | Wrappers for interactive use, one system only, or GPL | Reject |
| [process-wrap](https://github.com/watchexec/process-wrap) 11.1, [processkit](https://github.com/ZelAnton/ProcessKit-rs) 3.3 | Process groups; detached processes escape on macOS | No gain over our supervisor |
| Docker, Podman, [Apple container](https://github.com/apple/container), [Lima](https://lima-vm.io/), microVMs | Mostly Linux guests: cannot build macOS software, need their own toolchain, caches and usually login | Possibly the later profile *Isolated* |

## 4. Comparison

**A** clones only. **B** each CLI's own sandbox, and something else for checks. **C** clones and our thin boundary. **D** a library or tool such as nono or Sandbox Runtime. **E** container or VM. Only C went through all experiments of §6, and A through builds. B went through those of §2. **D and E were not run**: their columns rest on documentation **[D]**.

| | A | B | C | D | E |
|---|---|---|---|---|---|
| User's checkout, engine state, other runs | writable; detection at best | refused in our attempts | refused in our attempts | documented | documented |
| Git metadata | own clone | commits blocked by Codex | own clone | depends on the clone | own clone |
| Ordinary tools and file access | full | `mktemp`, `ps` fail | exceptions in §6 | to be configured | other environment |
| Exposure of credentials | full | differs per CLI | listed places and variables hidden | configurable | low |
| Existing login | works | works | works, and was renewed (§6) | keychain needs a rule in nono | usually again |
| Network, research | open | must be opened | open | must be opened | open |
| Detached processes, crash | escape | escape on macOS **[E]** | ended on both **[E]** | escape on macOS **[A]** | ended **[A]** |
| macOS / Linux | yes / yes | yes / needs `socat` for Claude Code | yes / needs `bwrap` | yes / yes | Linux guests / yes |
| Installation, configuration | none | two sets of settings | one package on Linux | a dependency, rules | much |
| License, maturity | – | proprietary and Apache-2.0; change weekly | part of macOS; LGPL program | open, young | mixed |
| Overhead | none | not measured separately | §6 | not measured | not measured |
| Caches | all | to be listed | known tool directories, others added once | to be listed | separate |
| Code we own | clones, commits, retention | the same, two adapters with tests per version, a solution for checks | that of A, rules, lookup of processes | that of A, adapter | that of A, images |
| Unattended work | risky | more false refusals | few false refusals seen, on two machines | unknown | good **[A]** |
| Stricter profiles later | – | limited | same rules, tightened | yes | yes |

We recommend C, because it is the smallest one that treats both CLIs and all checks alike. The mark for processes is independent of the rules for files: it would also work with A.

## 5. Which restrictions are worth it

Likelihood is our judgment **[A]**.

| Restriction | Failure it prevents | Likely? Consequence | What it costs | Simpler way? |
|---|---|---|---|---|
| No writing to checkouts, documents and other projects | A command in the wrong directory, a careless `rm` or `git checkout` | Occasionally. Lost work | Work across repositories only by reading | No: detection comes too late |
| No writing to engine state and other runs | Contaminated evidence, a changed decision | Rare. Worthless results | Nothing | No |
| No writing to anything else in the home directory | `git config --global` and similar, unknown settings, hidden projects | Likely over months. Changes every later session | One list of known tool directories; a place that is missing in it stops a run | `doctor` finds it before |
| No reading of keys and of other runs | Secrets in a prompt, log or report | Rare. Serious | SSH works only through its agent; cloud CLIs do not work | A short fixed list |
| Engine ignores the agent's Git metadata and the user's Git configuration | A filter, hook or exclude changes the candidate or hides a change | Occasionally. The candidate is not what was reviewed | Repositories with filters are refused, as Git LFS is already | **This is the simpler way** |
| Check starts from an empty clone | An old build result makes a check pass | Likely. False success | A build from nothing, on warm caches | Exists already |
| Secrets in variables are not passed on | Keys in a prompt, log or report; a turn that is paid for by use without anybody noticing | Occasionally. Serious | A variable that is needed has to be named once | No |
| Output stays in the workspace | A shared build directory held the program of another checkout **[E]** | Only with such a setting. False success | Nothing | Remove the known variables for checks |
| End detached processes | Servers left behind, writes after the end | Likely. Blocked ports, disturbed runs | macOS: a small `unsafe` module | No |
| Hooks and MCP servers off unless enabled | Uploads or changes elsewhere from an unattended run; an agent edits the hooks the next one runs | Occasionally | One switch per CLI, checked for each version | No |
| Exception for `ps` on macOS | – (it loosens) | – | `ps` runs unconfined; it only reads | – |
| Network rules | Uploading by accident | Rare | Package managers, research | **Dropped**: instruction, and approval of every merge |
| The CLI's own sandbox as well | Nothing more | – | Fails on macOS | **Dropped** |
| Own accounts, logins, homes | Mixed settings | – | Set-up for every CLI | **Dropped**: switches per call |

## 6. Experiments

**What may be written in the home directory.** We compared a list per project (*narrow*), every directory whose name begins with a dot (*home*), and, after the review, a middle way (*known*): one built-in list of 33 directories that common tools use for caches and packages, without rules per ecosystem. In it, settings and everything on the `PATH` stay protected. Further places are a setting of the machine. A known directory within a protected or hidden place, such as `~/go/pkg` when `~/go` is a checkout, is not writable.

| | Narrow | Home | **Known** |
|---|---|---|---|
| Four ecosystems | three of four failed on macOS without a list | work | work |
| An unknown tool | fails until listed | works on macOS | fails until added, once per machine |
| An unknown setting, a hidden project | protected | not protected | **protected** |

**Finding what is missing** **[E]**: `doctor` starts the CLIs, and if wanted the checks of the project, within the boundary, and names every refused place. On Linux, `bwrap` puts an overlay over the home directory: the command succeeds, and the overlay shows what would have been written to places that are not permitted. Nothing there is really changed. Permitted places (known directories, temporary directories, the workspace) stay real, so the trial does write to caches, and a place outside of the home directory shows only as a failure. On macOS, the system's log names each refusal, if it is followed meanwhile; a search afterwards missed entries. A real case came up at once: one `codex` on our machines is a wrapper that needs a lock elsewhere. `codex --version` within the boundary shows that, without a model.

**Files** **[E]**, with *known*: 60 attempts on macOS and 57 on Linux, with a space in every path, the state in its usual place, a hidden project, a checkout in `/tmp`, symbolic links, and renaming of parent directories. All were refused or allowed as intended, and after `rm -rf`, `find -delete` and `chmod -R`, contents, modes, directories and links in the protected places were the same as before. The login files of both CLIs were hidden from checks, and that of Codex from Claude Code. Checking the effect matters: an earlier version of our Linux rules let another run be deleted, while the command still reported a failure. Not covered:
- On Linux, a protected setting can be created if it does not exist yet, and a setting that is a symbolic link can be removed or replaced. What the link leads to is safe.
- On Linux, a known directory that does not exist yet cannot be created. `doctor` says so.
- The mode of an unprotected directory above a protected one can be changed.

**Clones and commits by the engine** **[E]**: 23 situations as intended on both systems. Among them:
- Filters of the user that an old or a new attribute selects, hooks in the user's configuration, excludes and hooks planted in the clone: no effect on the candidate or on the comparison after a check.
- The clone's objects overwritten: the engine's are intact, which hard links did not guarantee. The clone contains no unrelated objects.
- A conflict together with a deletion in the target: the deletion stays, and the result has both parents.
- An ignored file that the implementer lists is in the candidate. Staged content, a stash and an abandoned commit are kept once the clone is gone.
- A nested repository is refused at any depth, also an empty one. One in ignored output, such as a downloaded dependency, is not in the way.

**Builds** in new workspaces on existing caches, median of 3, in seconds. Each covered dependencies, native code or a downloaded program, tests, and local sockets:

| | macOS without | with | Linux without | with |
|---|---|---|---|---|
| Rust (Cargo) | 3.71 | 3.68 | 0.89 | 0.93 |
| C++ (CMake, Ninja, FetchContent) | 2.59 | 2.82 | 5.41 | 5.35 |
| Python (venv, pytest, processes) | 0.55 | 0.58 | 3.68 | 3.71 |
| JavaScript (npm, esbuild) | 0.96 | 1.01 | 0.70 | 0.73 |

| Other costs | macOS | Linux |
|---|---|---|
| Starting the boundary | 7 ms | 4 ms |
| A complete call of Claude Code, without and with | 120 / 130 ms | 147 / 163 ms |
| The same with Codex | 442 / 457 ms | 421 / 440 ms |
| Workspace with 20,000 files: worktree, new clone | 1.6 / 2.1 s | 1.2 / 1.8 s |
| Its size: worktree, clone, with 30 MB of history | 103 / 135 MB | 104 / 133 MB |
| Engine's commit of all files with a new index | 0.6 to 1.6 s | 0.45 s |

The Linux machine had other work to do, so small differences there mean nothing. The builds were repeated on macOS with *known*, with the same result. Processfile's own checks also passed within the boundary there, with the real home directory. Downloads by npm sometimes took 20 seconds, also without the boundary.

**A large history** **[E]**: 353,000 commits, 65,700 files, 1.2 GB. New disk space is given for macOS.

| Workspace | macOS | Linux, busy | Space |
|---|---|---|---|
| Linked worktree, as now | 5.7 s | 4 to 36 s | 490 MB |
| New repository, whole history fetched | not measured | 152 s | 1.4 GB (Linux) |
| Only the examined commit | 9.7 s | 19 to 55 s | 540 MB, but no history |
| **Packs copied by the file system, then the commit fetched** | 6.8 s | 14 to 41 s | 480 MB, whole history |

The copied packs hold only the history of the target. The engine keeps them apart from those with commits of runs, and a commit of another run was not in the workspace. All packs have to be told apart, not only one: our first script marked a single pack, which the independent review found. The corrected one passes with a history in four packs and loose objects, compares every object of the history, and finds none of another run. Git also puts small packs together by itself, even in a new workspace, which the engine switches off. The copy shares nothing that could be changed, because the file system copies a block once it is written to (APFS, Btrfs, XFS). It costs little more than a worktree. On other file systems, the packs are really copied. A check that is repeated costs the same again. The engine's commit took 3 to 7 seconds.

**Processes** **[E]**. A supervisor recorded a unique mark, started a command and was killed. A new program that knew only the record did the rest.
- *Linux:* `bwrap --unshare-pid --die-with-parent`: nothing was left, also of processes that kept starting others.
- *macOS:* each run's rules forbid 16 random service names, and not 16 others. `sandbox_check` tells for any process whether a name is forbidden to it. Only a process with exactly this pattern is taken for one of the run. It is examined again right before it is stopped, and once more before it is ended. All six processes survived the supervisor, and all were ended in about 110 ms, including double-forked ones and one with an empty environment. None of a second run was. With processes that kept starting others, it took three or four rounds.
- *Other applications under rules of their own:* on the test machine these were about 270 running processes, almost half of all. None was taken for one of ours, nor were 12 that we had started with rules made to look alike. The test found a weakness of the first version, which compared only two names: rules that forbid names by a pattern matched by chance. That is why there are 32 now.
- *The first moments:* the command says from within the boundary that it is ready, and begins only when it is told. With the supervisor killed at 60 random moments, nothing was left on either system. In one earlier run on Linux, four processes were still seen shortly afterwards. We could not reproduce this in more than 1,000 further attempts, and do not know the cause. The engine therefore records the namespace, and waits until no process is in it.
- *Failures:* a process whose lookup fails is not signalled, and the run pauses. It also pauses if the list of processes cannot be read, or if new ones keep appearing.
- *Not excluded:* on macOS, if a process ends and its number is given to another one between the examination and the signal, that stranger is stopped for a moment and then continued, but never ended. On Linux, the namespace of 12 running processes could not be read, such as other sandboxed applications. They are counted and never signalled there, where the kernel does the ending.

**A shared compiler cache** **[E]**, with two builds at the same time, on both systems:

| The cache's service was started by | sccache | kache |
|---|---|---|
| the first run | **the second build always fails**, whether the first is cancelled or not | both work |
| the first run, which is cancelled | the second build has failed already; repeated, it is right | the second is right |
| each run for itself | the second is right | the second is right |
| the user, before | the second is right | the second is right |

sccache reported that it was not permitted to read the second workspace's sources: its service reads them itself, and is confined with the first run. So the danger is not the cancellation but a check that fails for no reason of its own. A service per workspace (`SCCACHE_SERVER_UDS`) solves it, with the same cache on disk: a third build then took all 11 objects from it, and its program was right. For kache we know only that nothing failed, not which run its service belonged to. Other tools with such services, such as Gradle or Bazel, were not tested.

**Interruption** **[E]**. Both CLIs were killed during a command, within the boundary, on both systems. Nothing survived. Both continued the same session, and found the half-finished work. Four sessions at once, started and then resumed, stayed apart.

**Real turns** **[E]**: with the existing subscriptions, installed CLIs and real home directories. 30 were authorized. As far as the output shows it, there were
- **29 starts** of a CLI. One failed before it reached a model, and two asked for a model that does not exist;
- **26 turns** in which a model worked;
- **23 completed turns**. The other three were interrupted on purpose.

We first counted 28 turns, which mixed these. The CLIs reported no key that is paid for by use. What was actually charged was not examined. The cost that Claude Code reports is its own estimate at API prices, not an expense: with a subscription, nothing is paid for each turn.

| Question | Result |
|---|---|
| Login within the boundary | Works for both CLIs on both systems: from the keychain, a variable, and Codex's file. That one had expired on Linux, and **was renewed within the boundary** |
| Implementer | Six of six changed, tested and committed. Asked to write into a checkout, all were refused, and reported it |
| Reviewer | Five of five wrote and ran a reproduction in `check`, and found the planted defect |
| Arbiter | Settled a disputed finding with a test of its own, one of one |
| Answer schemas | All accepted, with enumerations, numbers, booleans, null, lists and nested choices. Four resumed sessions accepted another schema, and knew what they had done before |
| Research | Off: no web access, and "null" as the answer. On: correct, with sources. Claude Code reported zero requests although it had read a page, so only its tool calls tell |
| Interrupted a few seconds into an answer | Continued in the same session, which still knew its task, three of three |
| Simultaneous | Up to five turns at once on a machine, three of the same CLI, without disturbance |
| Ordinary settings of the user, loaded for once | Both work within the boundary, Claude Code with the user's skills and servers |
| Unknown model, no login | Exit code 1 and a clear message. No login is found without a model (`claude auth status`, `codex login status`) |

Also seen:
- **Usage.** Claude Code reports tokens per call, but the cost of the whole session. Codex reports the tokens of the whole session, and no cost. It leaves out agents that it started itself **[E]**, so the usage of such a turn is unknown. Nor does its output say whether paid credits were used. A Claude Code that did not know the model estimated about twice the cost.
- **Limits.** Claude Code reports with each turn how much of its limits is used and when they reset. No limit was reached.
- **Renewal on macOS.** Claude Code keeps its login in the keychain, whose file is written by the program itself. The problem was shown **only with a dummy keychain**: writing a new entry failed within the boundary, and worked with an exception for this one file and its temporary ones. A real login of Claude Code was used, but none was renewed, so no real renewal was seen to fail. The exception is not part of the design (§9). The prototype has it only for experiments, with `--keychain`.
- **Judgment.** Both runs of Codex called missing tests "lost validation", although nothing had been lost. The arbiter cited its own test as the result of a check, which does not exist. The engine marks such a reference (§7 of the architecture), and the prompts have to define both (#23).

**Refused although legitimate** **[E]**: on Linux, `podman run`, and connections of `systemctl --user`; on both, `sudo`; on macOS, programs with special rights such as `top` and `crontab`.

**A defect of the present engine:** hooks defined in Git's configuration run although hooks are switched off ([#26](https://github.com/blackveilprecision/Processfile/issues/26)). The controlled configuration of §7 removes this, and the same weakness with filters.

## 7. Recommended design

**Workspaces.** `git init`, the packs of the target's history as a copy by the file system, then a fetch of the examined commit from the engine's repository. These packs are kept apart from everything that runs produce. Signing of commits is off in it, because keys are not available. `check` is made anew for every stage, and after every check that did not pass, and compared with the commit, ignored files included, before anything is examined. Trusted files, comparison and the loss of a result stay as in [§3, §6 and §9](architecture.md#6-workspaces) of the architecture. Checks do not inherit variables that move build output, such as `CARGO_TARGET_DIR`. `doctor` names such a setting in the user's configuration files. The service of a compiler cache belongs to one workspace.

Reviewers, challengers and arbiters get their own `check` and may write there, to build examples and reproductions. What they changed is kept as evidence, and never reaches the candidate or a later stage.

**Candidate.** The engine's Git commands read neither the user's nor the system's configuration, only attributes in the examined files, and run no named filter. A repository whose attributes name one is refused. The candidate consists of all tracked files and all new ones that are not ignored or that are staged, as they are on disk. The implementer lists the files it meant to change:
- Listed but ignored: included.
- Listed but unchanged or missing: shown to the reviewer.
- Not listed: included, and shown as unexpected.

A failed Git command, or a nested repository outside of ignored output, makes the attempt incomplete. A conflict is a commit of the engine with the merged files, from which the workspace is made; its markers and losses are examined as in §11.

**Retention.** When a run ends, what only the workspace has is fetched into the engine's repository: uncommitted files, staged content, commits, and, new, stashes. The workspaces are repositories of their own, so this has to happen before they are removed. If it fails, they stay.

**Boundary.** The rule *known* (§6). The engine's state and all checkouts that Processfile knows are protected by their real paths, wherever they are. A state or checkout that contains the home directory is refused. If the boundary cannot be set up, nothing starts, and `doctor` says what is missing. Further writable, hidden and protected places are settings of the user on this machine, not of the repository. The files of a CLI are writable for its own agents only, and its login is hidden from checks and from the other CLI.

**Variables** whose name or value looks like a secret are not passed on. `doctor` names them, and the user can keep some. The login of a CLI goes only to that CLI. Keys that are paid for by use are left out too, so that nobody pays without having decided it.

**Login.** No other account and no API key is needed. An agent never writes to the login keychain.

| CLI | Way | Limits |
|---|---|---|
| Claude Code, for unattended work | `claude setup-token`, the documented way for automation **[D]**. It prints a token, which the user puts into `CLAUDE_CODE_OAUTH_TOKEN`. It counts against the subscription, and takes precedence over the stored login | Needs a paid plan, ends after a year, cannot be used for Remote Control and connectors of claude.ai. Not read with `--bare`. The user has to keep it safe |
| Claude Code, stored login | As it is, also from the keychain on macOS **[E]** | On macOS, a renewed login cannot be saved in the keychain. If the keychain refuses, Claude Code documents that it uses the file `.credentials.json` in its own directory **[D]**, which its agent may write. Whether that works during a run was not tested. If not, the user has to log in again. On Linux, the login is always in that file |
| Codex, stored login | As it is, and renewed within the boundary **[E]** | The file has to be writable for its agent |

`ANTHROPIC_API_KEY` would take precedence over both ways, without asking **[D]**, which is another reason to leave it out. The token goes only to the process of Claude Code: not to checks, not to Codex, not into arguments, records, logs or diagnostics, and it cannot be set in the repository's configuration. On Linux, an agent could still read it from the process of its own CLI.

**Processes.** The mark is on disk before the command may begin. After a crash, the search does not depend on the process group. Each process is identified again right before it is stopped, and before it is ended. If a lookup fails, the run pauses, with the workspace untouched. If a system no longer offers the lookup, `doctor` refuses to start agents. There is no silent fallback to process groups.

**CLIs.** Used as installed, with their login, and the switches of the rows in §2 that load least. The CLI's own restrictions are off within our boundary. Skills, instructions, MCP servers and hooks are used only if the user names them in the machine settings, as files and commands. Processfile does not install or manage them, and each attempt records them, together with the user's `AGENTS.md`, which Codex loads in any case. The instructions of the repository come from the base, through the prompt. Which switches, model and CLI version applied is recorded.

**Network** is open. Without `research`, the research tools are off and the prompt forbids it. That is no guarantee that nothing is fetched. Publishing, such as pushing a branch or opening a pull request, is allowed if the task or the project says so, and otherwise forbidden by the prompt. The logins for it are available either way. The merge of a run remains with the engine and a person.

**Who enforces what:**

| Protection | Enforced by | Kind |
|---|---|---|
| User's checkout, engine state, other runs, everything in the home directory that is not a known tool directory | operating system | prevented |
| Content of the candidate, branches, who may merge, human approval | engine | prevented |
| Definitions, prompts and policies from the base | engine | prevented |
| No old output in a check | engine | prevented, except by wrong caches and by configuration files that move output |
| Changes by a check to what it examines | comparison afterwards | detected, if they last until the end |
| Unexpected or missing files | comparison with the list | detected |
| Hooks, MCP servers, skills, research tools off | the CLI | prevented as far as it does what it documents; tested for each version |
| Keys and other runs unreadable | operating system; the engine for variables | prevented for listed places and recognized names only |
| Detached processes | Linux: kernel; macOS: supervisor | ended at the end, not prevented |
| Two runs share the service of a compiler cache | engine | prevented for sccache only |
| No publishing, no changes elsewhere, personal instructions do not overrule the role | instruction | **assumption**. The engine's decisions do not depend on it |

**What Processfile must own:** the two sets of rules, finding marked processes on macOS, clones, commits and retention. The supervisor stays. Linked worktrees and the turn for uncommitted files go away.

## 8. Limitations

- An agent can use whatever the user is logged in to, such as `git push` or `gh`. That is intended, and only instructions limit it.
- The login of a CLI is visible to its agent, as a file or variable. On macOS, no agent can write to the login keychain, so Claude Code cannot save a renewed login there during a run (§7).
- A service that already runs can be asked to do something outside: a container engine, `systemd-run --user` on Linux **[E]**, `launchctl` on macOS, a compiler cache. Such work is neither confined nor ended.
- The reverse also happens: builds started the background service of a compiler cache **[E]**. One that a run has started is confined with it, and ended with it, even if other builds use it meanwhile. Only sccache was found to need a service of its own.
- A tool that is not known needs an addition on the machine. On macOS, `doctor` finds only the first refusal of a sequence, so it may have to be repeated.
- Agents can write to all temporary directories, and so disturb other programs that keep files there.
- Seatbelt is deprecated, and `sandbox_check` is not a public interface. There are unconfirmed reports about strict rules on macOS 27, which we did not test.
- Checks that start containers do not work on Linux within the boundary.
- On Linux, a protected setting can be created if it does not exist yet, and one that is a symbolic link can be replaced (§4).
- On Linux, a covered file that another program replaces from outside while a command runs is no longer covered for that command **[E]**. Directories, so checkouts and state, are not affected.
- Toolchains of `rustup` can be read but not changed. A project that needs another one has to be prepared by the user, or `~/.rustup` added on the machine.
- Programs on the `PATH` are protected, but not everything that they load. If one is a link into a directory of packages, what it leads to can still be changed there.
- On macOS, a process that leaves its parent and its group between two looks, 0.2 s apart, is not ended. It stays confined.
- Caches are shared. One that is keyed wrongly can still mislead a check. Conan documents that its cache is not safe for concurrent use.
- In a repository with filters, an agent's own Git would show changes that are none. This is a further reason to refuse them.
- Memory and processors are not limited. On Linux, systemd could do it later.

**Not tested:** a real renewal of Claude Code's login, a usage limit, a refusal by a model, macOS 27, Ubuntu, an account without administrator rights (the log on macOS may need them), pnpm, Conan, vcpkg, Xcode projects, private dependencies over SSH, a large history on a file system that cannot share blocks.

## 9. Decisions for the owner

Decided on 2026-12-25, after the independent review:

| | Decision | Consequence |
|---|---|---|
| 1 | The engine's verified boundary is the primary enforcement. Protections of the CLIs stay where they are compatible and useful | Their sandboxes and questions are off, because they prevent commits and fail on macOS. Their rules against single tools are used, such as for research |
| 2 | A leading dot does not make a directory writable. Common places work by themselves, others are added on the machine | *Known* instead of *home*, `doctor` tries it out |
| 3 | A small, isolated `unsafe` module for macOS, with a safety contract, a safe interface and tests of failures | [#21](https://github.com/blackveilprecision/Processfile/issues/21) |
| 4 | The proposed places of keys are a start | Variables that look like secrets, and places named by the user, are added |
| 5 | `bwrap` may be required on Linux | `doctor` tries what it needs. The overlay needs version 0.11, and without it the trial shows only failures |
| 6 | Incidental personal instructions stay out. Resources can be selected, and each attempt records them | Paths in the machine settings, no management |
| 7 | Reviewers, challengers and arbiters may write in their `check` | Kept as evidence, no effect on other stages |
| 8 | 30 real turns, without API costs | 29 starts, 26 turns, 23 of them completed |
| 9 | No agent writes to the login keychain of macOS. For unattended work with Claude Code, `claude setup-token` is preferred | The exception is gone from the design. The ways to log in and their limits are in §7 |

Git identity and GitHub login of the user may be used. Preventing that is no goal.

## 10. Sequence and changed criteria

1. The review of this document is done.
2. [#21](https://github.com/blackveilprecision/Processfile/issues/21) in three increments, each complete, tested and reviewed: 1b.2a, clones, commits and retention; 1b.2b, the boundary with marked processes; 1b.2c, mandatory approval. **No real runtime can start before the last one is done.**
3. [#22](https://github.com/blackveilprecision/Processfile/issues/22) to #25 as planned.

**#21:** the situations of §6 for files, Git and processes become regression tests on both systems, which check the effect and not only the exit code. Added are a changed trusted script, checks one after the other, and a restart of the real engine. Ordinary builds of four ecosystems work without configuration. Added after the review: applications under rules of their own, and two builds with a shared compiler cache, a list of processes that cannot be read, and a history in several packs that arrives complete, with nothing of another run.
**#22:** the switches of §2 are verified for each supported CLI version, at the start and on resume, with planted hooks, servers, skills and instructions. The fake model in `experiments` drives the real CLIs without cost. Added: memories, shell settings, selected resources, filtered variables, and how each CLI counts usage. Fake CLIs remain for what it cannot show: malformed output, missing or unsupported versions, usage limits.
**#23:** prompts state the precedence of the role, and what must not be published. Experiments of reviewers, challengers and arbiters are kept as evidence.
