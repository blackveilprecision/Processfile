# Experiments

What the [design of the isolation](../docs/isolation-research.md) rests on. This is no product code, and `scripts/check.sh` does not run it. It needs Python 3, Git and the CLIs, on Linux also `bwrap`, and uses disposable home directories with dummy secrets. Run it again when a CLI or system changes.

| | |
|---|---|
| `boundary.py` | The prototype of the boundary for macOS and Linux, used by the isolation experiments. The product has its own, in `src/boundary.rs` |
| `fake_model.py` | A local model for the real Claude Code and Codex: they work without a login and without cost |
| `clis.py` | What both CLIs can do, load and pass on within the boundary, resumed, interrupted and simultaneous |
| `adapters.py` | The product itself with the real CLIs, from the plan to the approval: what each role loads, is offered and answers |
| `files.sh` | What may be written and read |
| `probe.sh` | How `doctor` can find missing permissions |
| `processes.py` | That all processes of a run end, and no others |
| `cache.py` | Two builds that share the service of a compiler cache |
| `builds.sh` | Builds in four ecosystems |
| `history.sh` | What workspaces cost in a repository with a long history. With `small` as the repository, whether a history in several packs arrives complete, and nothing of another run |
| `allowance.sh` | A temporary allowance of launches for real agents, enforced by wrappers around both CLIs. For the first real task |
| `allowance_test.py` | That nothing starts beyond it, with fake CLIs only |
| `turns.py` | **Real turns, which use a subscription.** It starts nothing beyond the allowance given to it |
| `s19.sh` | [S19 baseline](../docs/milestones/2-distributed-execution.md#retrying-a-broken-setup) for a required check with a read-only prerequisite. Mock runtime only |

Run `sh experiments/s19.sh` as a non-root user with the [build dependencies](../README.md#try-it) cached for offline use. It creates and removes its own temporary directory.

Each other experiment takes a new directory for its files as the first argument, such as `python3 experiments/clis.py ~/.cache/experiments/clis`. Most of them empty it first, so name one that holds nothing else.
