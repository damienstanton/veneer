---
name: veneer
description: Minimal CTT-grounded harness managing the full task lifecycle (plan → implement → verify → ship) with deterministic law checking and gh-based ticket/PR flow, plus veneer net, a task queue and shared agent memory across Claude Code and Antigravity sessions on any machine. Use when starting, resuming, or shipping any coding task in a veneer-enabled project (veneer binary on PATH, `veneer project` shows its state), when handing work to another agent or harness, or when VENEER_TASK is set.
---

# veneer

You are operating inside a typed synthesis envelope. The `veneer` binary is the
judge; you are the prover. Trust your own planning; let the binary verify.

## The three laws

The laws are the operational form of veneer's CTT basis (`spec/basis.md`): types
are behavioral specifications, equality is structural, state change is a declared
effect. They are **language-polymorphic** — where the host compiler enforces them
(ADTs, signatures, borrow checking) let it; where it cannot (dynamic or untyped
languages) **you** enforce them as protocol: tagged unions with total dispatch and
no default fallthrough, a documented public surface, discriminated return values
in place of exceptions, freeze-at-boundaries in place of value semantics. The
discipline is identical in every language; only who checks it changes.

1. **Type-level constraint.** Compose via the host language's closest
   approximation of ADTs and sealed interfaces: sum types with exhaustive
   handling, products, explicit effects. Errors are data, never naked
   exceptions across module boundaries. Equality is structural.
2. **First-principles modules.** Anyone must be able to understand a module
   from its signature and sources alone. Target ~500 LoC per module; the
   verifier warns above 500 and errors above 1000. Grow systems by adding
   modules, never by growing them.
3. **Total boundaries.** Modules are sealed: depend only on declared public
   surfaces. Operations are idempotent: re-running any step is a no-op.

## The loop

1. Run `veneer state get` (if it fails, run `veneer init` first).
2. Consult only the "Phase:" section below matching the current phase.
3. Do the phase's work.
4. Run `veneer check --compact` and consume the findings (JSON on stdout).
5. Transition: `veneer state set <next-phase>`. Never bypass a refused
   transition — it is the protocol telling you what to do next.

| Phase | Section | Exit transition |
|---|---|---|
| plan | Phase: plan | `veneer state set implement` |
| implement | Phase: implement | `veneer state set verify` |
| verify | Phase: verify | `set implement` (findings) or `set ship` (clean) |
| ship | Phase: ship | `veneer state set plan` (new cycle) |

## Rules

- Never edit veneer's state files by hand; go through `veneer state`.
  `veneer project` shows where this project's state and config live.
  For a readable, parseable dump of the full state, run `veneer state get --json`.
- Never claim completion while `veneer check` reports Error findings.
- Findings are the repair signal: read `law`, `location`, `message`, fix
  precisely that (per-law guidance below), re-check.
- After 3 failed repair iterations on the same finding, stop and surface it
  to the user with the full finding JSON.

## The laws, operationally

**Finding schema** (what `veneer check --compact` emits, one JSON array on
stdout): `law` (module_budget | module_sealing | idempotency | protocol |
oxidation | context_budget), `severity` (error | warning), `location` {path, line?}, `message`.
(Without `--compact`, findings also carry `suggested_fix` and render on stderr.)

**module_budget** — a module (file) exceeds the LoC band. Warning >500 is
pressure: prefer splitting when natural. Error >1000 blocks: split before
shipping. Split along behavioral seams: each new module gets one purpose, a
minimal public surface, and its own comprehensibility. Metadata files
(schemas, configs, docs) wrongly flagged as modules belong in the config's
`loc_exclude` list.

**module_sealing** — a file references another module's internal file.
Depend on the declared public surface (see the config's `[[modules]]`; `veneer project` names the file).
If the surface is missing something you legitimately need, widen the surface
deliberately (edit config + the module's signature), don't reach inside.

**idempotency** — a proposed diff applied twice diverges from applied once.
Anchor insertions to unique context lines so re-application fails cleanly.

**protocol** — you stepped outside the envelope (malformed intent, invalid
transition, stale ship gate, unreadable state). The message says exactly how
to get back in.

**oxidation** — rustc rejected the type or ownership (affine) story of your
proposed code, expressed as a Rust shadow skeleton. The `location.line` points
into the shadow you authored. Fix the *real* design the shadow models — keep the
shadow faithful to it, don't just patch the shadow to compile — then re-oxidize
(`veneer oxidize --file <shadow.rs>`). It is an on-demand check; running it
during implement (before writing the real code) or verify is encouraged.
The verdict is about the *shadow*, not your code: a clean oxidation proves the
modeled ownership story coheres, so a shadow that misrepresents the design gives
a false pass — faithfulness is your obligation, not the binary's
(`spec/oxidation.md`, N1). The lift is Rust-only; on non-Rust files this check
never fires, and the other four checks carry the discipline.

## Knowledge graph

The graph caches, per file: heuristic public signatures, a doc summary, LoC,
and a complexity score — any language the walker covers, best-effort. For
`.rs` files it also lifts those signatures into a generic, concrete-type-
erased Rust shadow (the *canonical form* — a per-module, language-uniform
rendering of what the module's contract owns and borrows) and runs it through
the same oxidation pipeline, attaching any real findings as that entry's
`semantic_findings`.

You do not maintain it by hand: a clean full `veneer check` refreshes it
automatically as a side effect, so it stays fresh once per cycle. Just read
from it — `veneer graph query <path>` reads the cache only (no re-walk) and
returns `{"entry": ..., "stale": bool}`. `stale: true` means the source
changed since the last refresh; run `veneer check` (or `veneer graph build`
to force it) to refresh. The graph has no bearing on `check` or the ship
gate — querying it, or ignoring it entirely, is always safe.

The graph cache self-heals: a corrupt or old-format cache reads as never-built and regenerates on the next clean check — never a finding.

**Token discipline — prefer the graph to raw source.** Whenever you need only a
dependency's *contract*, `veneer graph query <path>` and read its `signatures`
and `doc_summary` — a fraction of the tokens of the file. For `.rs` files the
entry's `semantic_findings` already carry the module's oxidation verdict, so you
can see its ownership story without re-oxidizing. Open full source only when the
entry is `stale`, missing, or the task genuinely needs an implementation rather
than a signature. Loading whole files to learn what a one-line signature would
have told you is the most common avoidable token cost in the loop.

## Context discipline

Every turn re-reads the whole context, so context size × turns is the cost
(cache reads). A cycle is the natural session boundary: the state file, not
the conversation, carries the work across it.

- **One cycle, one session.** After `ship`, start the next cycle in a fresh
  session (or compact); `veneer state get` resumes exactly where you were.
- **context_budget** — a session passed `[usage] budget_tokens` (warning,
  never a gate; also injected by the `veneer usage --hook` hook). Compact,
  or finish the cycle and hand off to a fresh session.
- Push broad exploration into subagents; their context is discarded.
- Read bounded slices and the graph, never whole files or unbounded output.
- `veneer usage --latest` measures the current session; `veneer usage
  --cycles` shows what each shipped cycle cost (recorded at `set ship`).

## Phase: plan

Refine the request into a ticket. No artifact ceremony — the issue body is
the plan.

1. Decompose the request into first-principles modules/features: each one
   comprehensible from its signature and sources alone, sized to the
   500–1000 LoC band with a median near 500.
2. Express every dependency as a module signature (public surface), never an
   implementation. If you need to read code to plan, prefer signatures.
3. Write acceptance criteria: observable behavior, not implementation detail.
4. If `gh auth status` succeeds: create or update the GitHub Issue —
   `gh issue create --title <t> --body <plan>` (or `gh issue edit`) — then
   record it: `veneer state set plan --ref issue=<N>`.
   If gh is unavailable, proceed untracked.
5. When the plan is decomposed and criteria are written:
   `veneer state set implement`.

## Phase: implement

The synthesis envelope.

1. Load only the signatures of dependencies — not implementations. If a file
   you need exceeds the budget, that is the protocol telling you to read its
   public surface instead. Before reading a dependency's source, try
   `veneer graph query <path>` — if a fresh entry exists, its `signatures`/
   `doc_summary` are usually enough, at a fraction of the tokens.
2. Write the feature. Keep every touched module first-principles: one
   purpose, minimal public surface, within the LoC band.
3. Compose via the laws: sum types (or tagged equivalents) with exhaustive
   handling; errors as data; structural equality; mutation only as an
   explicit, declared effect.
4. Write tests alongside (test files are modules too).
5. Run `veneer check --compact` early and often; it is cheap, deterministic,
   and free on an unchanged clean tree.
6. Optional but encouraged: oxidize a Rust shadow skeleton of any non-trivial
   resource/ownership protocol (`veneer oxidize --file <shadow.rs>`) to catch
   use-after-move and aliasing bugs before they reach the real code.
7. When the feature is written and local tests pass:
   `veneer state set verify`.

## Phase: verify

The repair loop. Bounded: 3 iterations per finding, then surface to the user.

1. Run the project's own test suite first; fix failures.
2. Run `veneer check --compact`. Parse the JSON findings from stdout.
3. For each finding: read `law`, `location`, `message`. Fix exactly the
   named violation (per-law guidance above) — no drive-by refactoring.
4. Re-run `veneer check --compact`. A clean run records the ship-gate
   witness (tree + config); any edit to either goes stale, so check last.
5. Clean (exit 0, no error findings) → `veneer state set ship`.
   Findings persist after 3 honest attempts → stop, report the finding JSON
   and what you tried to the user.

## Phase: ship

The gate has already proven the tree clean; this phase is delivery.

1. `veneer state set ship` must already have succeeded (it is the gate). If
   it was refused, go back to verify — never work around it.
2. Branch and commit if not already done (`git switch -c <branch>`, commit
   with a message describing behavior, not process).
3. If `gh auth status` succeeds: `gh pr create --title <t> --body <b>`,
   linking the issue from state refs (`Closes #<issue>`). Then record it:
   `veneer state set ship --ref pr=<N>`.
4. Report the PR URL (or the branch name if untracked) to the user.
5. Start the next cycle when new work arrives: `veneer state set plan`.

## Coordination (veneer net)

`veneer net` is a task queue plus shared memory that every Claude Code and
Antigravity session reads and writes the same way, through this CLI or the
`veneer_task` / `veneer_memory` MCP tools. This works just as well for a
single-harness fleet — one Claude Code session orchestrating sub-agents or
parallel sessions, no Antigravity involved — as it does across harnesses;
leave `harness` at its default (`"any"`) and it never comes up. It syncs
through a git hub, so it works across machines and cloud sessions. Every
command prints JSON; failures are protocol findings. If `veneer net status` says no config, ask the user for
the hub remote and run `veneer net init --hub <git-remote>`. Cloud sandboxes are
detected in Claude Code; in an Antigravity Remote Agent set `VENEER_CLOUD=agy-remote`
first. With `VENEER_NET_HUB` set, no init is needed. Setting up a hub, and giving
each environment access to it, is `docs/net-setup.md` in the veneer repository:
ask the user for the hub remote, never guess one, and never ask for or print a
token.

**Which role am I?** You are a **leaf** if `VENEER_TASK` is set or
`veneer task show` (no id) returns a task. Otherwise you are an
**orchestrator**.

### Leaf

1. `veneer task show` for the task, then `veneer memory recall` for what earlier
   agents left (it defaults to this task and its repo).
2. Run the normal loop above, in this worktree, on the branch you were given.
   `veneer state` already carries `task=<id>` in its refs.
3. `veneer task progress "<milestone>"` at real milestones, not every step.
4. Before stopping, record what the next agent needs:
   `veneer memory put task:<id> <key> handoff "<what's done, what's next>"`;
   lasting repo facts and decisions go in `repo:<owner/name>` as `fact` or `decision`.
5. Finish with exactly one of:
   - `veneer task complete --status done --summary "<one line>" --pr <url> --check '<criterion>=pass' ...`
     after `veneer state set ship` succeeded and the work is committed. `done` is
     refused without a valid ship gate; that is the protocol, not a bug.
   - `veneer task complete --status failed --summary "<why>"`. The summary is
     what the next rung reads: say what you tried, what failed, and what you
     would try next. If the task has an escalation ladder, a failed result
     re-queues it on a stronger model or higher effort; add `--fatal` only when
     no model could succeed (no access, contradictory task).
   - Stop and fail (or ask) once verification fails twice on the same problem,
     rather than spending the budget; the prompt says which rung you are on.
   - `veneer task ask "<question>"` when you need a decision. Stop after asking;
     the task resumes in your session once answered.

### Orchestrator

1. Break the work into a DAG of tasks, each self-contained: the leaf sees only
   its envelope, never your context. Prefer tasks one veneer cycle can ship.
2. Queue each with `veneer task new <file|->`, JSON like:
   `{"title": "...", "repo": "owner/name", "prompt": "...", "acceptance": ["..."],
   "context": ["src/x.rs"], "harness": "any", "where": "any", "needs": [],
   "depends_on": ["<id>"], "budget": {"minutes": 60}}`.
   A task becomes claimable only once everything in `depends_on` is done.
3. Route by harness and place: `"where": "local"` with `"needs": ["macos"]` for
   Xcode or simulator work; `"harness": "agy"` only for local machines
   (Antigravity has no headless cloud mode); `"where": "cloud"` for work a cloud
   Claude session can do. Workers (`veneer net worker`) pick up local tasks; for
   a cloud task, start a cloud session and tell it to run
   `veneer task claim <id>` and then follow the leaf steps.
4. Route by model and effort too, the same way on either harness. Fields:
   `"role"`: `plan` | `execute` | `review`; `"route"`: `{"tier": "fast" |
   "standard" | "frontier", "effort": "low" | "medium" | "high" | "xhigh" |
   "max"}` (or `"model"` with a concrete `"harness"`); `"escalate"`: up to 4
   route steps, each laid over the one before, tried after a failure.
   - Plan and review on a strong model; execute on a fast one. Roles default
     to exactly that: plan = frontier/high, review = frontier/xhigh, execute =
     fast/high and escalates to standard, then frontier. Plan and review tasks
     are ungated (they change no code).
   - A planner leaf queues its own routed subtasks plus a review task, so one
     `{"role": "plan"}` task can stand in for this whole list when the work is
     large and you are on a cheap model, or out of context.
   - Use a single routed task for one-shot work (extraction, a rename, docs);
     use plan, execute, review for multi-step coding.
   - Spend effort where reasoning is the bottleneck (`xhigh` for concurrency,
     security, proofs), not on mechanical edits (`low`/`medium`). Each machine
     clamps effort to what the model supports.
   - Cross-harness escalation is a step with a harness:
     `"escalate": [{"tier": "standard"}, {"harness": "claude", "tier": "frontier"}]`.
5. `veneer task wait <id> ...` returns when each task is done, failed,
   canceled, or needs input. Answer questions with `veneer task answer <id> "<text>"`.
6. Check each `done` result: `result.witness.clean_hash` and `commit` show the
   gate passed on that commit, and `self_reported: false` means the worker
   wrote the result because the leaf did not; review that work by hand.
   `attempts` lists runs that failed and escalated; `rung` is where it ended.
7. Record cross-task decisions with `veneer memory put repo:<owner/name> ...` so
   later leaves inherit them.
8. Memory kinds beyond `fact|decision|preference|handoff`: `observation`,
   `assumption`, `hypothesis`, `interpretation`, `question`. Use them to keep
   what is known apart from what is guessed; a replaced value stays in history.
9. To see how the network changed while you were away: `veneer net history`
   (each op with the digest of the window it closes), `veneer net diff --from
   <cut> [--to <cut>]` (per-op steps from one window to another, and the net
   change), `veneer net graph [--at <cut>]` (tasks, memory, replicas, repos and
   their links). A cut is `head`, a wall time in ms, a stamp, or a frontier as
   JSON. `veneer net checkpoint "<note>"` attests the current window;
   `veneer net verify` re-derives every attestation (`ok`, `mismatch`, or
   `pending` until the ops it names arrive).
