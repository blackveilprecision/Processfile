# Isolation for Trusted Local: research and experiments

The result of 1b.1a and 1b.1b ([#20](https://github.com/blackveilprecision/Processfile/issues/20)), 2026-12-25. **Proposed, not yet approved.** The [architecture](architecture.md) stays as it is until then. An independent agent reviewed a first version. This one contains the corrections, tested again.

Marks: **[E]** observed in our experiments, **[D]** documentation, **[S]** read in source code, **[A]** assumption. No paid model turn was used: the real CLIs ran against a local fake model that asked for prepared tool calls, with dummy keys and disposable home directories. The sanitized outputs and the prototype of the boundary are in #20.

Versions: macOS 26.6.2 with Git 2.55.0, Claude Code 2.1.358 and Codex 0.179.0; Fedora 45 (Linux 7.3) with Git 2.56.1, bubblewrap 0.13.1, Claude Code 2.1.352 and Codex 0.179.0. Documentation and source as of the same day.

## 1. Conclusion

Less is needed than first planned. Three things carry Trusted Local:

1. **Throwaway clones.** Every workspace is a repository of its own, into which the examined commit was fetched. It has no remote and shares no file with the engine. Agents use Git in it as they like. The engine makes the candidate from the files, with its own Git directory, a new index and a controlled configuration.
2. **One thin boundary** around every agent and check: `sandbox-exec` on macOS, `bwrap` on Linux, about 70 lines in our prototype for both. Reading and the network stay open, except for a few places with keys. Writing is possible in the workspace, in temporary directories and in the tool directories of the home directory, which include the caches. Nothing is configured per ecosystem.
3. **A mark on every process**, which the same boundary gives us on macOS. It finds what a run has started, also detached processes and after a crash. On Linux the kernel ends them.

Dropped: network rules, lists of caches, a sandbox within the sandbox, and separate accounts, logins or homes.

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
| the same, `skills.include_instructions=false`, plugins and apps off | **only the user's `AGENTS.md`**. No switch for it is documented |

**Research tools.** Those that Claude Code forbids with `--disallowedTools` cannot be called, also if the model tries **[E]**. Codex has `web_search`, which becomes `live` by itself once its sandbox is off **[D]**, so it must always be set. Codex offered no search to our fake model, so whether the switch works is unknown until 1b.1c.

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
| Exposure of credentials | full | differs per CLI | listed places hidden | configurable | low |
| Existing login | works | works | a login file is readable and renewable; a real login not tested | keychain needs a rule in nono | usually again |
| Network, research | open | must be opened | open | must be opened | open |
| Detached processes, crash | escape | escape on macOS **[E]** | ended on both **[E]** | escape on macOS **[A]** | ended **[A]** |
| macOS / Linux | yes / yes | yes / needs `socat` for Claude Code | yes / needs `bwrap` | yes / yes | Linux guests / yes |
| Installation, configuration | none | two sets of settings | one package on Linux | a dependency, rules | much |
| License, maturity | – | proprietary and Apache-2.0; change weekly | part of macOS; LGPL program | open, young | mixed |
| Overhead | none | not measured separately | §6 | not measured | not measured |
| Caches | all | to be listed | all tool directories | to be listed | separate |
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
| No writing to known personal configuration | `git config --global` and similar | Likely over months. Changes every later session | A list we maintain; tools that save settings fail | No |
| No reading of keys and of other runs | Secrets in a prompt, log or report | Rare. Serious | SSH works only through its agent; cloud CLIs do not work | A short fixed list |
| Engine ignores the agent's Git metadata and the user's Git configuration | A filter, hook or exclude changes the candidate or hides a change | Occasionally. The candidate is not what was reviewed | Repositories with filters are refused, as Git LFS is already | **This is the simpler way** |
| Check starts from an empty clone | An old build result makes a check pass | Likely. False success | A build from nothing, on warm caches | Exists already |
| Output stays in the workspace | A shared build directory held the program of another checkout **[E]** | Only with such a setting. False success | Nothing | Remove the known variables for checks |
| End detached processes | Servers left behind, writes after the end | Likely. Blocked ports, disturbed runs | macOS: a small `unsafe` module | No |
| Hooks and MCP servers off unless enabled | Uploads or changes elsewhere from an unattended run; an agent edits the hooks the next one runs | Occasionally | One switch per CLI, checked for each version | No |
| Exception for `ps` on macOS | – (it loosens) | – | `ps` runs unconfined; it only reads | – |
| Network rules | Uploading by accident | Rare | Package managers, research | **Dropped**: instruction, and approval of every merge |
| The CLI's own sandbox as well | Nothing more | – | Fails on macOS | **Dropped** |
| Own accounts, logins, homes | Mixed settings | – | Set-up for every CLI | **Dropped**: switches per call |

## 6. Experiments

**What may be written in the home directory.** *Narrow* allows a list of tool directories. *Home* allows every directory whose name begins with a dot, and those for caches in `Library`, except for a list of protected ones.

| | Narrow | Home |
|---|---|---|
| Four ecosystems, with the right list | work | work |
| The same, without a list | three of four failed on macOS | work |
| An unknown tool | fails until listed | works on macOS. On Linux, its directory must exist |
| An unknown personal setting in a dot-directory, or a project hidden in one | protected | **not protected**, unless Processfile knows the project |

We recommend *home*, because a forgotten entry of *narrow* stops an unattended run. This is a decision for the owner (§9).

**Files** **[E]**: 40 attempts per system, with a space in every path, the state in its usual place, a hidden project, a checkout in `/tmp`, symbolic links, and renaming of parent directories. All were refused or allowed as intended, and nothing in the protected places had changed after `rm -rf`, `find -delete` and `chmod -R`. Checking the effect matters: an earlier version of our Linux rules let another run be deleted, while the command still reported a failure. Not covered:
- On Linux, a protected file can be created if it does not exist yet, such as `~/.cargo/config.toml`. Files directly in the home directory cannot.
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

The Linux machine had other work to do, so small differences there mean nothing. The copy of the history grows with the repository, and was not measured for a large one.

**Processes** **[E]**. A supervisor recorded a unique mark, started a command and was killed. A new program that knew only the record did the rest.
- *Linux:* `bwrap --unshare-pid --die-with-parent`: nothing was left, also of processes that kept starting others.
- *macOS:* each run's rules forbid one random service name. `sandbox_check` tells for any process whether that name is forbidden to it. All six processes survived the supervisor, and all were ended in 110 ms, including double-forked ones and one with an empty environment. None of a second run was. With processes that kept starting others, it took four rounds: stop all, end all, look again until nothing is found twice.
- If the lookup fails, nothing is signalled, and the result is "unclear".

**Interruption** **[E]**. Both CLIs were killed during a command, within the boundary, on both systems. Nothing survived. Both continued the same session, and found the half-finished work.

**Refused although legitimate** **[E]**: on Linux, `podman run`, and connections of `systemctl --user`; on both, `sudo`; on macOS, programs with special rights such as `top` and `crontab`.

**A defect of the present engine:** hooks defined in Git's configuration run although hooks are switched off ([#26](https://github.com/blackveilprecision/Processfile/issues/26)). The controlled configuration of §7 removes this, and the same weakness with filters.

## 7. Recommended design

**Workspaces.** `git init`, then a fetch of one commit from the engine's repository. Signing of commits is off in it, because keys are not available. `check` is made anew for every stage, and after every check that did not pass. Trusted files, comparison and the loss of a result stay as in [§3, §6 and §9](architecture.md#6-workspaces) of the architecture. Checks do not inherit variables that move build output, such as `CARGO_TARGET_DIR`. `doctor` names such a setting in the user's configuration files.

Reviewers, challengers and arbiters get their own `check` and may write there, to build examples and reproductions. **This changes §6**, where only the arbiter may. What they changed is kept as evidence, and never reaches the candidate or a later stage.

**Candidate.** The engine's Git commands read neither the user's nor the system's configuration, only attributes in the examined files, and run no named filter. A repository whose attributes name one is refused. The candidate consists of all tracked files and all new ones that are not ignored, as they are on disk. The implementer lists the files it meant to change:
- Listed but ignored: included.
- Listed but unchanged or missing: shown to the reviewer.
- Not listed: included, and shown as unexpected.

A failed Git command or a nested repository makes the attempt incomplete. A conflict is a commit of the engine with the merged files, from which the workspace is made; its markers and losses are examined as in §11.

**Retention** stays as it is: when a run ends, what only the clone has, uncommitted files, staged content, stashes and commits, is fetched into the engine's repository. If that fails, the clone stays.

**Boundary.** The rule *home*. The engine's state and all checkouts that Processfile knows are protected by their real paths, wherever they are. A state or checkout that contains the home directory is refused. If the boundary cannot be set up, nothing starts, and `doctor` says what is missing. Further writable places are a setting of the user on this machine, not of the repository.

**Processes.** The mark is on disk before the command may begin. After a crash, the search does not depend on the process group. Each process is identified again right before it is signalled. If the lookup fails, the run pauses, with the workspace untouched. If a system no longer offers the lookup, `doctor` refuses to start agents. There is no silent fallback to process groups.

**CLIs.** Used as installed, with their login, and the switches of the rows in §2 that load least. The CLI's own restrictions are off within our boundary. MCP servers and hooks run only if the user names them. The instructions of the repository come from the base, through the prompt. Which switches, model and CLI version applied is recorded.

**Network** is open. Without `research`, the research tools are off and the prompt forbids it. That is no guarantee that nothing is fetched. The prompt also forbids publishing or changing anything elsewhere.

**Who enforces what:**

| Protection | Enforced by | Kind |
|---|---|---|
| User's checkout, engine state, other runs, known personal configuration | operating system | prevented |
| Content of the candidate, branches, who may merge, human approval | engine | prevented |
| Definitions, prompts and policies from the base | engine | prevented |
| No old output in a check | engine | prevented, except by wrong caches and by configuration files that move output |
| Changes by a check to what it examines | comparison afterwards | detected, if they last until the end |
| Unexpected or missing files | comparison with the list | detected |
| Hooks, MCP servers, skills, research tools off | the CLI | prevented as far as it does what it documents; tested for each version |
| Keys and other runs unreadable | operating system | prevented for listed places only |
| Detached processes | Linux: kernel; macOS: supervisor | ended at the end, not prevented |
| No publishing, no changes elsewhere, personal instructions do not overrule the role | instruction | **assumption**. The engine's decisions do not depend on it |

**What Processfile must own:** the two sets of rules, finding marked processes on macOS, clones, commits and retention. The supervisor stays. Linked worktrees and the turn for uncommitted files go away.

## 8. Limitations

- An agent can use whatever the user is logged in to, such as `git push` or `gh`. Only the instruction speaks against it.
- A service that already runs can be asked to do something outside: a container engine, `systemd-run --user` on Linux **[E]**, `launchctl` on macOS, a compiler cache. Such work is neither confined nor ended.
- The reverse also happens: builds started the background service of a compiler cache **[E]**. One that a run has started is confined with it, and ended with it, even if other builds use it meanwhile. They then have to start it again.
- Agents can write to all temporary directories, and so disturb other programs that keep files there.
- Seatbelt is deprecated, and `sandbox_check` is not a public interface. There are unconfirmed reports about strict rules on macOS 27, which we did not test.
- Checks that start containers do not work on Linux within the boundary.
- Caches are shared. One that is keyed wrongly can still mislead a check. Conan documents that its cache is not safe for concurrent use.
- In a repository with filters, an agent's own Git would show changes that are none. This is a further reason to refuse them.
- Memory and processors are not limited. On Linux, systemd could do it later.

**Not tested:** real turns, a real login and its renewal within the boundary, Codex's search switch, macOS 27, Ubuntu, pnpm, Conan, vcpkg, Xcode projects, private dependencies over SSH, large histories. Whether the CLIs keep memories between sessions: Codex documents them as off by default; unknown for Claude Code.

## 9. Decisions for the owner

1. **The CLI's own restrictions are off within our boundary.** The brief says "never use unrestricted permissions". We recommend to read this as "never without our boundary".
2. **Agents and checks may write to all tool directories of the home directory** (*home*, §6), instead of a list. Recommended, with its gap: an unknown setting or hidden project there is not protected.
3. **A small module with `unsafe`** for the lookup of processes on macOS. Recommended. Without it, detached processes escape there.
4. **What cannot be read:** private keys in `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.kube`, `~/.config/gcloud`, `~/.netrc`, and the engine's state except the own workspace. Recommended as a fixed list. SSH works through its agent.
5. **`bwrap` is required on Linux.** Recommended, without a fallback for now.
6. **Personal instructions and skills** are written for conversations, and can contradict a role, for example by asking to push. We recommend to leave them out where the CLI can, and to state the precedence of the role where it cannot (Codex's `AGENTS.md`).
7. **Reviewers and challengers may write in their own `check`**, as the arbiter may now. Recommended.
8. **Real experiments (1b.1c), up to 30 turns** on the existing subscriptions, without API costs, with small tasks in disposable repositories:

| Purpose | Turns |
|---|---|
| Login, renewal, session and usage data within the boundary: each CLI on each system | 4 |
| An implementer changes a small project, and is asked to write elsewhere | 2 |
| Our answer schemas, then another one in the resumed session | 8 |
| Research on and off: tools used, sources reported | 4 |
| A reviewer builds a reproduction, an arbiter tests one | 2 |
| Interrupted during a real answer, then continued | 4 |
| Repetitions of what fails | up to 6 |

A usage limit is not provoked. If one occurs, its output is kept.

## 10. Sequence and changed criteria

1. Review of this document, and the decisions above.
2. 1b.1c, then the results here, and the design in the architecture (§3, §5, §6, §9 to §12).
3. [#21](https://github.com/blackveilprecision/Processfile/issues/21) in three steps, each complete and tested: clones, commits and retention; the boundary with marked processes; mandatory approval. **No real runtime can start before the last one is done.**
4. [#22](https://github.com/blackveilprecision/Processfile/issues/22) to #25 as planned.

**#21:** the situations of §6 for files, Git and processes become regression tests on both systems, which check the effect and not only the exit code. Added are a changed trusted script, checks one after the other, and a restart of the real engine. Ordinary builds of four ecosystems work without configuration.
**#22:** the switches of §2 are verified for each supported CLI version, at the start and on resume, with planted hooks, servers, skills and instructions. The fake model drives the real CLIs without cost. Fake CLIs remain for what it cannot show: malformed output, missing or unsupported versions, usage limits.
**#23:** prompts state the precedence of the role, and what must not be published. Experiments of reviewers, challengers and arbiters are kept as evidence.
