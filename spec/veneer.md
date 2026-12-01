# veneer Harness Contract

The normative contract between agents and the `veneer` binary. The formal
foundation is `spec/basis.md`.

## Laws

1. **Type-level constraint** — compose via sum/product types, sealed
   interfaces, explicit effects; errors are data; equality is structural.
2. **First-principles modules** — every module comprehensible from signature
   + sources alone. Proxy: warn above `loc_soft` (500), error above
   `loc_hard` (1000); configured in the project's config (see Storage). Entries in
   `loc_exclude` are exempt from the budget check only (extension entries
   like `".json"` match by suffix; all others are root-relative path
   prefixes like `"docs/"`); excluded files still participate in sealing,
   idempotency, and the tree hash.
3. **Total boundaries** — sealed modules (declared in config `[[modules]]`,
   `path` + `public` surface); idempotent operations.

## Lifecycle

`plan → implement → verify → ship`, `verify → implement` on findings,
`ship → plan` for the next cycle. Same-phase transitions are no-op successes.
`set ship` is gated: the recorded clean-check witness must match the current
one (see State file — the witness covers both the tree and the config).

## Finding schema (finding trace)

JSON array on stdout; human rendering on stderr.

    {
      "law": "module_budget" | "module_sealing" | "idempotency" | "protocol" | "oxidation" | "context_budget",
      "severity": "error" | "warning",
      "location": { "path": string, "line"?: number },
      "message": string,            // deterministic for identical input
      "suggested_fix": string | null
    }

In compact output (`--compact`, and always over MCP) `suggested_fix` is
omitted; per-law fix guidance lives in the skill.

## Binary surface

    veneer init [--local] [--link <skill-src-dir>]   # register the project, write its config, install the skill
    veneer project [local|global]          # show, or switch, where the project's state lives
    veneer projects [--prune]              # list the global dir's projects; drop ones whose path is gone
    veneer check [--compact] [--diff <file>] [--intent <file>] [paths...]
    veneer oxidize [--compact] [--file <shadow.rs>]   # transient Rust type-check
    veneer graph build [--compact] | query [--compact] <path>
    veneer state get [--json]|reset|set <phase> [--ref k=v ...]
    veneer usage [--compact] [--latest] [transcripts...] | --cycles | --hook
    veneer mcp                              # veneer_check / veneer_state / veneer_oxidize / veneer_graph / veneer_usage over stdio

`init` installs the skill to `~/.claude/skills/veneer` and
`~/.agents/skills/veneer`; with `--local`, to the same paths under the project.
`--link <skill-src-dir>` makes each a symlink to the given source directory;
without `--link` the single skill file is written verbatim. Exit codes: 0 clean (warnings
permitted) · 1 error findings · 2 usage error.

`init` is idempotent and is the only manual step when upgrading an existing
project to a new veneer version: it rewrites the embedded skill only when its
content changed (including a copy an older `init` left in the project) and
leaves an existing config untouched. Everything else is automatic: state left
in `<root>/.veneer/` by an older veneer moves to the global dir on the first
command, state files migrate to the current format on their next write, and
the knowledge graph rebuilds on the next clean `check`.

`--compact` emits the findings JSON on stdout only (no stderr render) and
omits `suggested_fix` — the token-lean trace for agent consumption. MCP
findings are always compact. State responses (CLI and MCP) carry `phase` and
`refs` only; gate internals stay in the state file. `veneer state get --json`
is the on-demand exception: it decodes the full stored state (including
`last_clean_check`) to readable, parseable JSON for inspection.

## Storage

veneer keeps each project's files in one global directory, `$VENEER_HOME`,
else `~/.config/veneer`:

    ~/.config/veneer/
      config.toml          # optional default laws for every project
      net.toml             # veneer net machine config
      projects/<key>/
        project.toml       # {path, mode}: points back to the project
        config.toml        # the project's laws (written by `veneer init`)
        state.toon  graph.toon  usage.jsonl  task.json  leaf.log  oxidize/

`<key>` is the project directory's name plus 8 hex digits of the FNV-1a hash
of its canonical path, so each path (and each git worktree) has its own state.
Moving a project starts fresh state; the next clean check rebuilds it.

**Local mode** is opt-in: `veneer init --local` or `veneer project local`
records `mode = "local"` in `project.toml` and keeps the generated files in
`<root>/.veneer/` instead. `veneer project global` moves them back.
`VENEER_STATE=local` forces local mode for one process without recording it.
With no home directory at all (`HOME` and `VENEER_HOME` unset) veneer uses
local mode.

**Config lookup** is independent of the mode. The first file that exists wins
(files are never merged):

1. `<root>/.veneer/config.toml`, committed with the project so CI and every
   clone check the same laws;
2. `projects/<key>/config.toml`;
3. the global `config.toml`;
4. the built-in defaults.

**Migration.** In global mode, generated files an older veneer left in
`<root>/.veneer/` move to the project's global dir on the first command; a
file already present globally is never overwritten, and the regenerable
`oxidize/` scratch crate is deleted. The repo's `config.toml` stays put.

Over MCP, `veneer_state` with `action: "project"` returns the same JSON as
`veneer project`: `root`, `key`, `mode`, `state_dir`, `config`,
`config_source`.

## Intent ADT

    {"intent": "expand_context", "query": <path>}     → file contents | findings
    {"intent": "propose_diff",   "patch": <unified>}  → findings
    {"intent": "conclude",       "summary": <text>}   → ship gate | findings
    {"intent": "oxidize",        "shadow": <rust>}    → findings (Law::Oxidation)
    {"intent": "query_graph",    "query": <path>}     → {entry, stale}

## State file

`state.toon` in the project's state dir (see Storage): `{version, phase, refs, last_clean_check, hash}` encoded as TOON
(token-efficient JSON) where `hash` is the FNV-1a content hash of the logical
state — taken over its canonical JSON form, so the witness is format-independent
and survives migration. Replayed writes converge; tampering is detected as a
protocol finding. `last_clean_check` is stored as a quoted decimal string so the
full-width u64 round-trips through TOON exactly. Never edit by hand.

Free-text fields (`refs`) are percent-encoded to pure ASCII on the TOON wire
(the same armor the knowledge graph uses — toon-rust 0.1.3 mishandles many
scalar shapes, so free text is percent-encoded to a conservatively safe ASCII
subset on the wire); the logical state, the integrity hash, and all JSON
output carry normal UTF-8.

A project written by an older veneer carries a legacy `state.json`.
`load` reads either file (TOON preferred, JSON fallback, decoded identically);
the next state-mutating write produces `state.toon` and removes the
legacy JSON. Migration is seamless and invisible. Older veneers also wrote
`state.toon` itself un-armored and without a `version` field (refs
stored raw, not percent-encoded); such a file is recognized by its
missing/zero `version`, loads with its refs taken raw rather than
percent-decoded (an unconditional decode could corrupt a raw ref that
happens to contain a valid `%XX` sequence), and migrates — gaining `version:
1` and armored refs — on the next write, exactly like the legacy-JSON case.

On the `ship → plan` transition, `last_clean_check` is cleared so that a stale
hash from a prior cycle cannot satisfy the ship gate of the next cycle; every
new cycle must earn a fresh clean check. Writes are crash-atomic: the new state
is written to a temporary file and renamed into place, so a partial write never
corrupts the existing state.

Note: the walker skips `.lock` files (generated artifacts), so lockfile-only edits neither count as modules nor stale the ship gate; their source manifests do.

`last_clean_check` stores the clean-check witness: an FNV-1a hash over the
raw bytes of the config file in effect (empty for the built-in defaults) and
the tree hash. Editing that config therefore
stales a recorded clean check, exactly like editing the tree — a verdict
earned under different rules does not transfer. A full `veneer check` with
no paths and no diff short-circuits when the current witness matches the
recorded one: the deterministic verdict is already known, so the laws are
not re-run and `[]` is emitted. A warning-only run records the witness too
(warnings are shippable), so a re-check of an unchanged tree reports `[]`;
warnings reappear on the next tree or config change.

## Oxidation

`veneer oxidize` lifts an agent-authored Rust *shadow skeleton* into the Rust
type system: the shadow is written to a persistent scratch crate
(`oxidize/` in the project's state dir, never part of the walked tree), checked
with `cargo check --message-format=json`. The shadow is never retained as an
artifact — it is overwritten on the next run. rustc diagnostics
become `Law::Oxidation` findings (`location.path` is the stable label
`<shadow>`; `line` indexes the shadow). Two wall-clock caps from the `[oxidize]`
config section bound the run: `steady_timeout_ms` (default 2000) on warm
incremental checks and `cold_timeout_ms` (default 30000) on the one-time
scaffold prime; a timeout is a Protocol finding. Oxidation is a check within the
existing phases, not a new phase.

The formal statement — what the lift preserves, erases, and skips, and the exact scope of the guarantee — is `spec/oxidation.md`.

**Trust boundary.** Oxidation runs `cargo check` on the supplied shadow, and a
`cargo check` *executes code*: built-in macros (`include_str!`, `env!`) and any
procedural macros expand at check time and can read files or the environment and
surface that content in diagnostics. The shadow is therefore trusted input — at
the same level as the source the agent already writes and compiles in the
project. The `edition` is validated against a fixed allowlist (2015/2018/2021/
2024) so a config value cannot inject extra manifest sections, but the shadow
body itself is not sandboxed. Do not feed an untrusted party's Rust through the
`veneer_oxidize` MCP tool without an external sandbox.

## Knowledge graph

`veneer graph build` walks the tree (the same walker `check` uses — `.veneer/`,
`target/`, etc. are skipped) and extracts, per file: heuristic public
signatures, a leading doc-comment summary, LoC, and a branch-keyword
complexity score. Heuristic, not an AST — honest about being structural, not
a real parser; the marker table is per-extension (Rust/Python/TypeScript today),
empty markers ⇒ no signatures for that file (LoC/complexity still apply).

For `.rs` files specifically, the extracted signatures are *lifted*: every
project-specific type is generic-erased to a fresh type parameter, consistently
within each signature, preserving its ownership/borrowing shape (`&`, `&mut`,
`Vec<_>`, `Option<_>`, `Box<_>`, ...) while erasing concrete names not
resolvable in a bare scratch crate. The result — the *canonical form* — is a
self-contained, generic Rust rendering of "what this module's public contract
owns and borrows": denser than source, language-uniform regardless of the
original source language, and itself a per-module domain-specific type theory
for the project. Running it through the **existing** `oxidize::oxidize()` (no
second semantic-analysis engine) attaches any real rustc-grade findings —
lifetime ambiguity, trait-bound failures, anything rustc itself would catch —
as that entry's `semantic_findings`.

See `spec/oxidation.md` for the lift's preservation invariants and soundness statement.

Output is `graph.toon` in the project's state dir (TOON-encoded), with its own FNV-1a content-hash
witness and its own staleness witness (`built_from`, a tree hash) — both fully
independent of `state.toon` and the ship-gate `clean_hash`. The graph
is never read by `check`, never gates a transition; a missing or
stale graph is a query-time concern only. The cache self-heals: a malformed,
old-format (`version` ≠ current), or hash-mismatched file reads as the empty
"never built" graph — stale, regenerated by the next clean check — never a
finding. Only a real IO error (e.g. permission denied) is a Protocol finding.
Building/rebuilding it is idempotent: an
unchanged tree always produces a byte-identical `graph.toon` (`semantic_findings`
included — cargo's diagnostics for a fixed shadow are deterministic).

The graph is maintained automatically: a clean full `veneer check` (no paths,
no diff) refreshes it as a best-effort side effect, immediately after
recording the ship-gate witness. This keeps it fresh once per cycle (a cycle
cannot ship without a clean check) with no explicit `graph build`. The
refresh is write-only — `check`'s findings and exit code are computed before
it and are byte-for-byte identical whether the rebuild succeeds, fails, or is
skipped; failures are swallowed. The clean-tree short-circuit returns before
the refresh, so an unchanged tree never pays the cost. `veneer graph build`
remains for a forced/manual rebuild.

`veneer graph query <path>` (CLI, MCP `veneer_graph`, and the
`query_graph` intent) returns `{"entry": <GraphEntry|null>, "stale": bool}` —
a read against the cache only, no re-walk or re-extraction. `--compact`/MCP
strip `suggested_fix` from any nested `semantic_findings`, same as a top-level
findings array.

## Usage and cycles

Agent cost is dominated by cache reads: every turn re-reads the whole context,
so a session costs roughly its context size times its turns. `veneer usage`
measures this from the agent's own transcript; it is orthogonal to the laws and
the gate, exactly like the graph — `check` never reads it and it never refuses
a transition.

**Report.** `veneer usage [paths...]` summarizes each transcript (`.jsonl`
files; directories are walked) and prints
`{budget_tokens, sessions, total, findings}`. With no paths it reads the Claude
Code transcript directory of the nearest of the root and its ancestors that has
one (`$CLAUDE_CONFIG_DIR`, default `~/.claude`, `/projects/<slug>`, where the
slug is the absolute path with every non-alphanumeric character replaced by
`-`); `--latest` keeps only the most recently modified transcript — with
default discovery, only among top-level session transcripts, since a subagent
(in a per-session subdirectory) can write after its parent. Per session:
`turns`, `input`, `cache_write`, `cache_read`, `output`, `mean_context`,
`peak_context`, `last_context`, `over_budget_turns`, and
`cache_read_over_budget` — the sum of each turn's cache read beyond the budget,
a lower bound on what compacting at the budget would have saved and the number
to drive toward zero. A turn's context is fresh input + cache writes + cache
reads. Claude Code repeats a response's usage on one line per content block,
so responses are deduplicated by message id (falling back to request id).
Context statistics describe the main chain; a transcript holding only sidechain
turns is a subagent's own window (`kind: "subagent"`). Malformed lines are
skipped; an unreadable file is a Protocol finding inside the report.

**Budget.** `[usage] budget_tokens` (default 150000). A session whose context
ever passed it yields one `context_budget` **warning** — never an error, since
it judges the agent's window, not the tree.

**Hook.** `veneer usage --hook` reads a Claude Code hook's stdin JSON
(`transcript_path`, `hook_event_name`) and, when the session's current context
is over budget, prints `{"hookSpecificOutput": {hookEventName,
additionalContext}}` telling the agent to compact or hand off at the next phase
boundary. Under budget, or on any missing or unreadable input, it prints
nothing; a malformed config falls back to the default budget. It always exits 0: a hook must never stand between the user and their
prompt. Install it as a `UserPromptSubmit` hook:

    {"hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": "veneer usage --hook"}]}]}}

**Cycles.** A real transition into `ship` (not the idempotent `ship → ship`)
— by `state set`, MCP `veneer_state`, or the `conclude` intent — appends one
JSON line to `usage.jsonl` in the project's state dir:
`{cycle, transcript, turns, cache_read, end_context, session_turns,
session_cache_read, refs}`, from the most recently modified top-level
transcript. `turns`/`cache_read` are the cycle's own cost — the session totals
minus those at the previous record from the same transcript, or the whole
session when the transcript is new — so a cycle started in a fresh session
reads as cheap. Recording is best-effort and every failure is swallowed;
`veneer usage --cycles` (MCP: `veneer_usage` with `action: "cycles"`) prints
the ledger, skipping malformed lines.
