//! The AgentIntent ADT (the veneer interaction protocol): the single typed
//! entry path shared by the CLI and MCP surfaces.

use crate::laws::{loc, run_checks, Config, Finding, Law};
use crate::state::{set_phase, Phase};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum AgentIntent {
    /// Read a signature/interface; rejected if it would blow the context budget.
    ExpandContext { query: String },
    /// Propose a unified diff; runs the laws against it.
    ProposeDiff { patch: String },
    /// Request the ship gate.
    Conclude { summary: String },
    /// Type-check an agent-authored Rust shadow skeleton (oxidation).
    Oxidize { shadow: String },
    /// Look up a file's cached knowledge-graph entry.
    QueryGraph { query: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Context(String),
    Findings(Vec<Finding>),
    Concluded(String),
    /// The looked-up entry (`None` if not present) and whether the graph is
    /// stale relative to the current tree.
    GraphQuery(Option<crate::graph::GraphEntry>, bool),
}

/// Parse an intent; out-of-protocol input is a Protocol finding, never a crash.
pub fn parse_intent(s: &str) -> Result<AgentIntent, Finding> {
    serde_json::from_str(s).map_err(|e| {
        Finding::error(
            Law::Protocol,
            "<intent>",
            None,
            &format!("malformed intent: {e}"),
            Some(r#"emit {"intent":"expand_context"|"propose_diff"|"conclude"|"oxidize"|"query_graph", ...}"#),
        )
    })
}

/// Execute an intent against the project `at` describes.
pub fn execute(at: &crate::home::Layout, intent: AgentIntent, cfg: &Config) -> Outcome {
    let root = at.root.as_path();
    match intent {
        AgentIntent::ExpandContext { query } => {
            let p = root.join(&query);
            match std::fs::read_to_string(&p) {
                Err(e) => Outcome::Findings(vec![Finding::error(
                    Law::Protocol,
                    &query,
                    None,
                    &format!("cannot read: {e}"),
                    None,
                )]),
                Ok(text) if loc(&text) > cfg.loc_hard => Outcome::Findings(vec![Finding::error(
                    Law::Protocol,
                    &query,
                    None,
                    &format!(
                        "file is {} LoC, exceeds the context budget ({})",
                        loc(&text),
                        cfg.loc_hard
                    ),
                    Some("read the module's signature/public surface instead of its implementation"),
                )]),
                Ok(text) => Outcome::Context(text),
            }
        }
        AgentIntent::ProposeDiff { patch } => {
            Outcome::Findings(run_checks(root, &[], Some(&patch), cfg))
        }
        AgentIntent::Conclude { summary } => {
            let before = crate::state::load(at).map(|s| s.phase).unwrap_or_default();
            match set_phase(at, Phase::Ship, &[]) {
                Ok(s) => {
                    crate::cycles::on_transition(at, before, &s);
                    Outcome::Concluded(summary)
                }
                Err(f) => Outcome::Findings(vec![f]),
            }
        }
        AgentIntent::Oxidize { shadow } => {
            Outcome::Findings(crate::oxidize::oxidize(at, &shadow, &cfg.oxidize))
        }
        AgentIntent::QueryGraph { query } => match crate::graph::load(at) {
            Ok(g) => {
                let stale = crate::graph::is_stale(&g, root);
                let entry = crate::graph::query(&g, &query).cloned();
                Outcome::GraphQuery(entry, stale)
            }
            Err(f) => Outcome::Findings(vec![f]),
        },
    }
}
