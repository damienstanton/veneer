//! MCP surface: the same check/state code paths served as tools over stdio.
//! A thin adapter — no second implementation of anything.

use crate::laws::{findings_json_compact, load_config, run_checks, Finding, Law};
use crate::state::{load, set_phase, Phase};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use crate::home::Layout;
use std::path::PathBuf;

#[derive(Deserialize, JsonSchema)]
pub struct CheckArgs {
    /// Restrict the budget check to these paths (default: whole tree).
    #[serde(default)]
    pub paths: Vec<String>,
    /// Unified diff to test for idempotency.
    pub diff: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct OxidizeArgs {
    /// The Rust shadow skeleton to type-check.
    pub shadow: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct GraphArgs {
    /// "build" or "query"
    pub action: String,
    /// Target root-relative path for "query"
    pub query: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct StateArgs {
    /// "get", "set", "reset", or "project" (where state and config live)
    pub action: String,
    /// Target phase for "set": plan | implement | verify | ship
    pub phase: Option<String>,
    /// External refs to record, e.g. {"issue": "42"}
    #[serde(default)]
    pub refs: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct UsageArgs {
    /// "report" (default): per-session cache-read report. "cycles": the
    /// per-cycle ledger recorded at each ship.
    pub action: Option<String>,
    /// Transcript files or directories (default: this project's Claude Code
    /// transcript directory).
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TaskArgs {
    /// "list", "show", "new", "answer", or "cancel" (leaf-side progress, ask
    /// and complete stay on the CLI, where the worktree's context lives).
    pub action: String,
    /// Task id for show/answer/cancel.
    pub id: Option<String>,
    /// For "new": the task envelope (title, repo, prompt, acceptance, ...).
    pub envelope: Option<serde_json::Value>,
    /// For "answer" / "cancel": the answer or the reason.
    pub text: Option<String>,
    /// For "list": include finished tasks.
    #[serde(default)]
    pub all: bool,
}

#[derive(Deserialize, JsonSchema)]
pub struct MemoryArgs {
    /// "recall", "get", "put", or "del".
    pub action: String,
    /// global | repo:<owner/name> | task:<id>
    pub scope: Option<String>,
    pub key: Option<String>,
    /// fact | decision | preference | handoff
    pub kind: Option<String>,
    pub value: Option<String>,
    /// For "recall": narrow to a repo and/or task, a kind, a key prefix.
    pub repo: Option<String>,
    pub task: Option<String>,
    pub prefix: Option<String>,
}

#[derive(Clone)]
pub struct VeneerServer {
    at: Layout,
    #[allow(dead_code)] // used by #[tool_router] macro-generated dispatch code
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl VeneerServer {
    pub fn new(at: Layout) -> Self {
        Self { at, tool_router: Self::tool_router() + Self::net_router() }
    }

    #[tool(description = "Run the veneer laws (module budget, sealing, diff idempotency). Returns a JSON array of findings; empty means clean.")]
    fn veneer_check(&self, args: Parameters<CheckArgs>) -> CallToolResult {
        let cfg = match load_config(&self.at) {
            Ok(c) => c,
            Err(f) => {
                return CallToolResult::success(vec![ContentBlock::text(findings_json_compact(&[f]))])
            }
        };
        let paths: Vec<PathBuf> = args.0.paths.iter().map(PathBuf::from).collect();
        if args.0.diff.is_none() && paths.is_empty() {
            if let Ok(s) = crate::state::load(&self.at) {
                if s.last_clean_check == Some(crate::laws::clean_hash(&self.at)) {
                    return CallToolResult::success(vec![ContentBlock::text("[]".to_string())]);
                }
            }
        }
        let findings = run_checks(&self.at.root, &paths, args.0.diff.as_deref(), &cfg);
        CallToolResult::success(vec![ContentBlock::text(findings_json_compact(&findings))])
    }

    #[tool(description = "Type-check an agent-authored Rust shadow skeleton (oxidation). Returns a JSON array of Oxidation findings; empty means type-coherent.")]
    fn veneer_oxidize(&self, args: Parameters<OxidizeArgs>) -> CallToolResult {
        let cfg = match load_config(&self.at) {
            Ok(c) => c,
            Err(f) => {
                return CallToolResult::success(vec![ContentBlock::text(findings_json_compact(&[f]))])
            }
        };
        let findings = crate::oxidize::oxidize(&self.at, &args.0.shadow, &cfg.oxidize);
        CallToolResult::success(vec![ContentBlock::text(findings_json_compact(&findings))])
    }

    #[tool(description = "Build or query the codebase knowledge graph: cached per-file signatures, doc summaries, LoC, complexity, and (Rust files) real semantic findings lifted through oxidize. action=\"build\" regenerates the cache; action=\"query\" (with `query`: a root-relative path) returns that file's cached entry plus whether the cache is stale.")]
    fn veneer_graph(&self, args: Parameters<GraphArgs>) -> CallToolResult {
        let a = args.0;
        let body = match a.action.as_str() {
            "build" => {
                let cfg = match load_config(&self.at) {
                    Ok(c) => c,
                    Err(f) => return CallToolResult::success(vec![ContentBlock::text(findings_json_compact(&[f]))]),
                };
                match crate::graph::build(&self.at, &cfg) {
                    Ok(g) => match crate::graph::store(&self.at, &g) {
                        Ok(()) => {
                            let findings: Vec<Finding> =
                                g.entries.values().flat_map(|e| e.semantic_findings.clone()).collect();
                            findings_json_compact(&findings)
                        }
                        Err(e) => findings_json_compact(&[Finding::error(
                            Law::Protocol,
                            "<mcp>",
                            None,
                            &format!("cannot write graph: {e}"),
                            None,
                        )]),
                    },
                    Err(f) => findings_json_compact(&[f]),
                }
            }
            "query" => match a.query {
                None => findings_json_compact(&[Finding::error(
                    Law::Protocol,
                    "<mcp>",
                    None,
                    "query requires a target path",
                    None,
                )]),
                Some(target) => match crate::graph::load(&self.at) {
                    Ok(g) => {
                        let stale = crate::graph::is_stale(&g, &self.at.root);
                        let entry = crate::graph::entry_json_compact(crate::graph::query(&g, &target));
                        serde_json::json!({ "entry": entry, "stale": stale }).to_string()
                    }
                    Err(f) => findings_json_compact(&[f]),
                },
            },
            _ => findings_json_compact(&[Finding::error(Law::Protocol, "<mcp>", None, "action must be build|query", None)]),
        };
        CallToolResult::success(vec![ContentBlock::text(body)])
    }

    #[tool(description = "Report agent context usage, the lever behind cache-read cost: per transcript, turns, cache reads, mean/peak/last context, and cache reads past the configured `[usage] budget_tokens`. action=\"cycles\" returns the per-cycle ledger recorded at each ship. Over-budget sessions come back as context_budget warnings.")]
    fn veneer_usage(&self, args: Parameters<UsageArgs>) -> CallToolResult {
        let a = args.0;
        let cfg = match load_config(&self.at) {
            Ok(c) => c,
            Err(f) => return CallToolResult::success(vec![ContentBlock::text(findings_json_compact(&[f]))]),
        };
        let body = if a.action.as_deref() == Some("cycles") {
            serde_json::to_string(&crate::cycles::load(&self.at)).expect("ledger serialization is infallible")
        } else {
            let mut paths: Vec<PathBuf> = a.paths.iter().map(PathBuf::from).collect();
            if paths.is_empty() {
                paths.extend(crate::usage::claude_code_dir(&self.at.root));
            }
            let files = crate::usage::transcripts(&paths);
            crate::usage::report_json(&crate::usage::report(&files, cfg.usage.budget_tokens), true)
        };
        CallToolResult::success(vec![ContentBlock::text(body)])
    }

    #[tool(description = "Read or transition the veneer lifecycle state (plan → implement → verify → ship). Invalid transitions and a stale ship gate return protocol findings. action=\"project\" shows where this project's state and config live.")]
    fn veneer_state(&self, args: Parameters<StateArgs>) -> CallToolResult {
        let a = args.0;
        // All MCP findings output is compact (no suggested_fix), matching
        // veneer_check; success arms return the trimmed public state view.
        let body = match a.action.as_str() {
            "get" => match load(&self.at) {
                Ok(s) => crate::state::public_json(&s),
                Err(f) => findings_json_compact(&[f]),
            },
            "project" => self.at.describe().to_string(),
            "reset" => match set_phase(&self.at, Phase::Plan, &[]) {
                Ok(s) => crate::state::public_json(&s),
                Err(f) => findings_json_compact(&[f]),
            },
            "set" => {
                let before = load(&self.at).map(|s| s.phase).unwrap_or_default();
                let refs: Vec<(String, String)> = a.refs.into_iter().collect();
                match a.phase.as_deref().and_then(Phase::parse) {
                    None => findings_json_compact(&[Finding::error(
                        Law::Protocol,
                        "<mcp>",
                        None,
                        "set requires phase: plan|implement|verify|ship",
                        None,
                    )]),
                    Some(p) => match set_phase(&self.at, p, &refs) {
                        Ok(s) => {
                            crate::cycles::on_transition(&self.at, before, &s);
                            crate::state::public_json(&s)
                        }
                        Err(f) => findings_json_compact(&[f]),
                    },
                }
            }
            _ => findings_json_compact(&[Finding::error(
                Law::Protocol,
                "<mcp>",
                None,
                "action must be get|set|reset|project",
                None,
            )]),
        };
        CallToolResult::success(vec![ContentBlock::text(body)])
    }
}

#[tool_router(router = net_router)]
impl VeneerServer {
    #[tool(description = "veneer net task queue shared by every Claude Code and Antigravity session. action=list|show|new|answer|cancel. \"new\" takes an envelope {title, repo, prompt, acceptance[], harness: claude|agy|any, where: local|cloud|any, needs[], depends_on[], budget:{minutes}} and returns its id. A task is done only with a veneer ship-gate witness.")]
    fn veneer_task(&self, args: Parameters<TaskArgs>) -> CallToolResult {
        let body = match crate::net::mcp::task(args.0) {
            Ok(v) => v.to_string(),
            Err(e) => findings_json_compact(&[e.finding("<mcp>")]),
        };
        CallToolResult::success(vec![ContentBlock::text(body)])
    }

    #[tool(description = "veneer net agent memory shared across harnesses, machines and sessions. action=recall (optional repo, task, kind, prefix) | get | put (scope, key, kind, value) | del. Scopes: global, repo:<owner/name>, task:<id>. Kinds: fact, decision, preference, handoff.")]
    fn veneer_memory(&self, args: Parameters<MemoryArgs>) -> CallToolResult {
        let body = match crate::net::mcp::memory(args.0) {
            Ok(v) => v.to_string(),
            Err(e) => findings_json_compact(&[e.finding("<mcp>")]),
        };
        CallToolResult::success(vec![ContentBlock::text(body)])
    }
}

// Bumped by release-please (see release-please-config.json); pinned to Cargo.toml by mcp_server_version_matches_the_crate_version.
#[tool_handler(
    name = "veneer",
    version = "1.2.0", // x-release-please-version
    instructions = "veneer verifier: veneer_check for law findings; veneer_state to read/transition the lifecycle; veneer_oxidize to type-check a Rust shadow; veneer_graph to build/query the knowledge graph; veneer_usage to measure session context and cache reads; veneer_task and veneer_memory for the cross-harness task queue and shared agent memory."
)]
impl ServerHandler for VeneerServer {}

/// Serve over stdio until the client disconnects. Returns a process exit code.
pub fn serve(at: Layout) -> i32 {
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    rt.block_on(async {
        use rmcp::ServiceExt;
        match VeneerServer::new(at).serve(rmcp::transport::stdio()).await {
            Ok(service) => {
                let _ = service.waiting().await;
                0
            }
            Err(e) => {
                eprintln!("error: mcp serve failed: {e}");
                2
            }
        }
    })
}
