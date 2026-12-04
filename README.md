# veneer

**Agents say they're done. veneer makes the tree prove it.**

veneer is a Rust binary and a skill file. The binary checks the agent's work, and the skill teaches the agent the loop. It works with Claude Code, Zed, and any MCP client.

    plan → implement → verify → ship
              ↑           │
              └───────────┘  findings send you back

## Features

- **Ship gate.** `veneer state set ship` succeeds only if the last clean check's hash matches the current tree and config.
- **Oxidation.** veneer lifts public signatures, or a shadow the agent writes, into type-erased Rust and runs `cargo check` on it. rustc then checks the ownership and borrowing story for code in any language.
- **Three laws.** Errors are data. Modules stay small: a warning past 500 LoC, an error past 1000. Boundaries are sealed and operations are idempotent, with idempotency judged by a small CTT kernel. The same tree always gives the same findings, as typed JSON.
- **Knowledge graph.** `veneer graph query <path>` returns a module's signatures, docs and ownership verdict in far fewer tokens than the file itself.
- **Usage accounting.** `veneer usage` reads the agent's transcript and reports cache reads per session and per shipped cycle.
- **Agent coordination.** `veneer net` adds a task queue and shared memory for Claude Code and Antigravity, synced through a git remote.

## Install

Download a prebuilt binary from the [latest release](https://github.com/damienstanton/veneer/releases/latest). Targets: `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`.

    curl -L https://github.com/damienstanton/veneer/releases/latest/download/veneer-aarch64-apple-darwin.tar.gz | tar xz
    mv veneer ~/.local/bin/

To build from source instead, run `cargo make install` (requires Rust and cargo-make).

Then set up a project:

    cd <project> && veneer init

`veneer init` installs the skill to `~/.claude` and `~/.agents` and keeps the project's state in `~/.config/veneer`, so the project gets no new files. Run `veneer project` to see where everything lives. Re-run `veneer init` after upgrading.

To share the laws with CI and other clones, commit a `.veneer/config.toml`. It takes precedence over the global config. To keep state inside the project instead, use `veneer init --local`.

Invoke the `veneer` skill in your agent, or serve the same tools over MCP with `veneer mcp`.

## Token usage

Every turn re-reads the whole context, so the bill is context size times turns.

One real workload: 9,622 turns of Claude Code logs re-read 3.53B cache tokens, an average context of 367K per turn. Capping context at 150K, by compacting or starting a fresh session, limits those turns to 1.44B. That saves at least 2.09B tokens (59%). Real compaction lands well under the cap, so the actual saving is larger.

| Cache-read price | Before | Saved, at least | Per turn, before → after |
|---|---|---|---|
| $0.50/MTok (Opus 5, Opus 4.x) | $1,765 | $1,043 | $0.18 → ≤ $0.075 |
| $0.20/MTok (Opus 5.5, Sonnet 5.5) | $706 | $417 | $0.07 → ≤ $0.03 |

These are API-equivalent prices. On a subscription plan, the saving is headroom against usage limits. Each fresh session re-caches about 75K tokens of fixed context once.

Measure your own sessions:

    veneer usage --latest     # this session: turns, cache reads, mean and peak context
    veneer usage --cycles     # cost of each shipped cycle

The `cache_read_over_budget` field reports the same floor per session. To warn the agent when its context passes `[usage] budget_tokens` (default 150K), add this hook to `.claude/settings.json`:

    {"hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": "veneer usage --hook"}]}]}}

## Coordinating agents

`veneer net` gives Claude Code and Antigravity sessions a shared task queue and memory, on any machine or in the cloud. It syncs through a git remote as an op-log CRDT, so there is no server to run.

    veneer net init --hub git@github.com:you/agent-hub.git   # once per machine or cloud session
    veneer task new task.json                                # orchestrator: queue a task
    veneer net worker                                        # worker: claim tasks, run claude -p or agy -p
    veneer task wait <id>                                    # orchestrator: done, failed, or a question

A task's `harness` defaults to `"any"`, so an all-Claude-Code fleet works without Antigravity. Tasks route by harness, model and effort: a `plan` task runs on a frontier model and queues `execute` subtasks on a fast one, and a `review` task audits at high effort. A failed executor climbs an escalation ladder (a stronger model, more effort, or the other harness) and carries its failed attempt's summary. A task counts as done only when it carries a passing ship-gate hash. Agents leave handoffs and facts with `veneer memory put`, and the next agent reads them with `veneer memory recall`.

Setup, including access for cloud sandboxes: `docs/net-setup.md`. Contract: `spec/net.md`.

## Limits

veneer does not prove your code correct. Oxidation checks the shadow, and keeping the shadow faithful to the real code is the agent's job. `spec/oxidation.md` §5 states the exact boundary of each guarantee.

## Specs

- `spec/veneer.md`: the harness contract.
- `spec/basis.md`: the formal basis (Harper's *Computational Type Theory*).
- `spec/oxidation.md`: the lift and its soundness, building on Patterson, Wagner and Ahmed, *Semantic Encapsulation using Linking Types* (TyDe 2023).
- `spec/net.md`: the coordination contract.

## Development

    cargo make test         # unit, property and integration tests
    cargo make self-check   # veneer checks its own laws

## License

MIT. See [LICENSE](LICENSE).
