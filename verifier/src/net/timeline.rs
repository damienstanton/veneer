//! Temporal windows over the op log (`spec/net.md` §9).
//!
//! The log is the event record and is never rewritten; a snapshot is the
//! understanding derived from a window of it. A window is named by a
//! [`Frontier`], a version vector holding the latest stamp admitted from each
//! replica. Each replica's file is append-only, so a frontier denotes one fixed
//! set of ops: the snapshot at a frontier is immutable, and ops that arrive
//! later (from a lagging replica, with stamps older than the frontier's
//! newest) fall outside it instead of rewriting it. Frontiers form a lattice
//! under pointwise max (`join`) and min (`meet`).
//!
//! A [`Transition`] is the path from window W to W′: the ops in between in
//! stamp order, each with the effect it had, so the move is a chain of
//! single-op steps rather than a jump. Everything here is a pure function of
//! the op set.

use super::error::{NetError, fnv64};
use super::hlc::Stamp;
use super::op::Op;
use super::replica::Snapshot;
use super::tasks::Status;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A version vector: replica name to the latest stamp admitted from it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Frontier(BTreeMap<String, Stamp>);

impl Frontier {
    /// Everything in `ops`.
    pub fn of(ops: &[Op]) -> Frontier {
        let mut f = Frontier::default();
        for o in ops {
            f.advance(&o.at);
        }
        f
    }

    /// Every op stamped at or before `at`, from any replica.
    pub fn upto(ops: &[Op], at: &Stamp) -> Frontier {
        Frontier::of(&ops.iter().filter(|o| o.at <= *at).cloned().collect::<Vec<_>>())
    }

    /// Every op written at or before wall time `ms`.
    pub fn until_ms(ops: &[Op], ms: u64) -> Frontier {
        Frontier::of(&ops.iter().filter(|o| o.at.wall_ms <= ms).cloned().collect::<Vec<_>>())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, replica: &str) -> Option<&Stamp> {
        self.0.get(replica)
    }

    /// Admit everything up to `s` from its replica.
    pub fn advance(&mut self, s: &Stamp) {
        let e = self.0.entry(s.replica.clone()).or_insert_with(|| s.clone());
        if *s > *e {
            *e = s.clone();
        }
    }

    pub fn admits(&self, o: &Op) -> bool {
        self.0.get(&o.at.replica).is_some_and(|m| o.at <= *m)
    }

    /// Whether every op this admits, `other` admits too.
    pub fn le(&self, other: &Frontier) -> bool {
        self.0.iter().all(|(r, s)| other.0.get(r).is_some_and(|t| s <= t))
    }

    /// Least frontier admitting everything either admits.
    pub fn join(&self, other: &Frontier) -> Frontier {
        let mut f = self.clone();
        for s in other.0.values() {
            f.advance(s);
        }
        f
    }

    /// Greatest frontier admitting only what both admit.
    pub fn meet(&self, other: &Frontier) -> Frontier {
        Frontier(
            self.0
                .iter()
                .filter_map(|(r, s)| other.0.get(r).map(|t| (r.clone(), s.min(t).clone())))
                .collect(),
        )
    }

    /// The newest wall time admitted; the instant a window's task statuses
    /// (leases) are read at.
    pub fn horizon(&self) -> u64 {
        self.0.values().map(|s| s.wall_ms).max().unwrap_or(0)
    }

    /// Resolve a cut named on the command line: `head`, a wall time in
    /// milliseconds, a stamp (`0000000000010.0000@replica`), or a frontier as
    /// JSON. Always yields a concrete frontier, so the answer is immutable
    /// even when the name was a moving one.
    pub fn resolve(ops: &[Op], name: &str) -> Result<Frontier, NetError> {
        let name = name.trim();
        if name == "head" {
            Ok(Frontier::of(ops))
        } else if let Ok(ms) = name.parse::<u64>() {
            Ok(Frontier::until_ms(ops, ms))
        } else if name.starts_with('{') {
            serde_json::from_str(name).map_err(|e| NetError::Invalid(format!("frontier {name:?}: {e}")))
        } else if let Some(s) = Stamp::parse(name) {
            Ok(Frontier::upto(ops, &s))
        } else {
            Err(NetError::Invalid(format!("cut {name:?}: use head, <wall ms>, a stamp, or a frontier as JSON")))
        }
    }
}

/// The ops a frontier admits, in stamp order (`ops` must be in stamp order).
pub fn cut(ops: &[Op], f: &Frontier) -> Vec<Op> {
    ops.iter().filter(|o| f.admits(o)).cloned().collect()
}

/// Content address of an op set: FNV-1a over its canonical lines in stamp
/// order. Equal op sets have equal digests on every replica.
pub fn digest(ops: &[Op]) -> String {
    let mut bytes = Vec::new();
    for o in ops {
        bytes.extend(serde_json::to_vec(o).unwrap_or_default());
        bytes.push(b'\n');
    }
    format!("fnv:{:016x}", fnv64(&bytes))
}

/// A window's identity: where it ends, how many ops it holds, and their digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub frontier: Frontier,
    pub ops: usize,
    pub digest: String,
}

pub fn frame(ops: &[Op], f: &Frontier) -> Frame {
    let held = cut(ops, f);
    Frame { frontier: f.clone(), ops: held.len(), digest: digest(&held) }
}

/// One line of the timeline: what an op did and the window it closes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub op: &'static str,
    pub subject: Option<String>,
    /// Ops at or before this stamp, and their digest.
    pub ops: usize,
    pub digest: String,
}

/// The newest `last` ops by stamp, each with the digest of the window of
/// everything stamped at or before it.
pub fn timeline(ops: &[Op], last: usize) -> BTreeMap<Stamp, Entry> {
    let skip = ops.len().saturating_sub(last);
    (skip..ops.len())
        .map(|i| {
            let o = &ops[i];
            (o.at.clone(), Entry { op: o.body.name(), subject: o.body.subject(), ops: i + 1, digest: digest(&ops[..=i]) })
        })
        .collect()
}

// ---- the state graph -------------------------------------------------------

/// A typed link between two nodes. Nodes are `task:<id>`, `mem:<scope>/<key>`,
/// `replica:<name>` and `repo:<owner/name>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Edge {
    pub from: String,
    pub rel: &'static str,
    pub to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Graph {
    pub nodes: BTreeSet<String>,
    pub edges: BTreeSet<Edge>,
}

impl Graph {
    fn link(&mut self, from: String, rel: &'static str, to: String) {
        self.nodes.insert(from.clone());
        self.nodes.insert(to.clone());
        self.edges.insert(Edge { from, rel, to });
    }
}

/// The graph of a snapshot: tasks, memory, replicas and repos, and who made,
/// holds, or is about what. Read at `horizon` (see [`Frontier::horizon`]).
pub fn graph(s: &Snapshot, horizon: u64) -> Graph {
    let mut g = Graph::default();
    for t in s.tasks.values() {
        let node = format!("task:{}", t.id);
        g.nodes.insert(node.clone());
        g.link(node.clone(), "in_repo", format!("repo:{}", t.task.repo));
        g.link(node.clone(), "created_by", format!("replica:{}", t.created_by));
        for d in &t.task.depends_on {
            g.link(node.clone(), "depends_on", format!("task:{d}"));
        }
        if let (Status::Running, Some(h)) = (t.status_at(horizon), &t.holder) {
            g.link(node, "held_by", format!("replica:{}", h.replica));
        }
    }
    for e in s.memory.entries() {
        let node = format!("mem:{}/{}", e.scope, e.key);
        g.nodes.insert(node.clone());
        g.link(node.clone(), "written_by", format!("replica:{}", e.by));
        if e.scope.starts_with("task:") || e.scope.starts_with("repo:") {
            g.link(node, "about", e.scope.clone());
        }
    }
    g
}

// ---- deltas and transitions ------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskChange {
    pub id: String,
    /// `None` when the task did not exist in the earlier window.
    pub from: Option<String>,
    pub to: String,
    pub rung: usize,
    /// Progress notes and dialogue lines gained.
    pub notes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemChange {
    pub scope: String,
    pub key: String,
    /// `put` (new), `replaced` (a later write won), or `deleted`.
    pub change: &'static str,
    pub value: Option<String>,
    pub by: Option<String>,
}

/// What differs between two windows' states.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Delta {
    pub tasks: Vec<TaskChange>,
    pub memory: Vec<MemChange>,
    pub nodes_added: Vec<String>,
    pub nodes_removed: Vec<String>,
    pub edges_added: Vec<Edge>,
    pub edges_removed: Vec<Edge>,
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        *self == Delta::default()
    }

    /// `a` read at `ha`, `b` read at `hb`.
    pub fn between(a: &Snapshot, ha: u64, b: &Snapshot, hb: u64) -> Delta {
        let mut d = Delta::default();
        for (id, t) in &b.tasks {
            let (status, notes) = (t.status_at(hb), t.progress.len() + t.dialogue.len());
            let before = a.tasks.get(id);
            let prior = before.map(|p| (p.status_at(ha), p.rung, p.progress.len() + p.dialogue.len()));
            if prior != Some((status, t.rung, notes)) {
                d.tasks.push(TaskChange {
                    id: id.clone(),
                    from: before.map(|p| p.status_at(ha).name().to_string()),
                    to: status.name().to_string(),
                    rung: t.rung,
                    notes: notes - prior.map_or(0, |p| p.2).min(notes),
                });
            }
        }
        let old: BTreeMap<_, _> = a.memory.entries().map(|e| ((&e.scope, &e.key), e)).collect();
        let new: BTreeMap<_, _> = b.memory.entries().map(|e| ((&e.scope, &e.key), e)).collect();
        for (k, e) in &new {
            let change = match old.get(k) {
                None => "put",
                Some(p) if p.at != e.at => "replaced",
                Some(_) => continue,
            };
            d.memory.push(MemChange {
                scope: e.scope.clone(),
                key: e.key.clone(),
                change,
                value: Some(e.value.clone()),
                by: Some(e.by.clone()),
            });
        }
        for (k, e) in &old {
            if !new.contains_key(k) {
                d.memory.push(MemChange {
                    scope: e.scope.clone(),
                    key: e.key.clone(),
                    change: "deleted",
                    value: None,
                    by: None,
                });
            }
        }
        let (ga, gb) = (graph(a, ha), graph(b, hb));
        d.nodes_added = gb.nodes.difference(&ga.nodes).cloned().collect();
        d.nodes_removed = ga.nodes.difference(&gb.nodes).cloned().collect();
        d.edges_added = gb.edges.difference(&ga.edges).cloned().collect();
        d.edges_removed = ga.edges.difference(&gb.edges).cloned().collect();
        d
    }
}

/// One op's contribution to a transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    pub at: String,
    pub replica: String,
    pub op: &'static str,
    pub subject: Option<String>,
    /// What the window's state gained from this op. Empty when the op was
    /// ignored, a heartbeat, or a checkpoint.
    pub effect: Delta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Transition {
    pub from: Frame,
    pub to: Frame,
    /// Ops per replica in the window: who observed what, fused into one order.
    pub by_replica: BTreeMap<String, usize>,
    /// One step per op, in stamp order; empty with `truncated` when the window
    /// is larger than the step budget.
    pub steps: Vec<Step>,
    pub truncated: bool,
    /// The whole move at once; composing `steps` reproduces it.
    pub net: Delta,
}

/// The path from the window `from` to the later window `to`.
///
/// Every intermediate state is itself a window: adding the ops in stamp order
/// grows each replica's prefix, so each step is a valid frontier.
pub fn transition(ops: &[Op], from: &Frontier, to: &Frontier, max_steps: usize) -> Result<Transition, NetError> {
    if !from.le(to) {
        return Err(NetError::Invalid("`from` must not admit ops that `to` lacks; a transition moves forward".into()));
    }
    let window: Vec<&Op> = ops.iter().filter(|o| to.admits(o) && !from.admits(o)).collect();
    let mut by_replica = BTreeMap::new();
    for o in &window {
        *by_replica.entry(o.at.replica.clone()).or_default() += 1;
    }
    let state = |f: &Frontier| Snapshot::fold(&cut(ops, f));
    let (start, end) = (state(from), state(to));
    let net = Delta::between(&start, from.horizon(), &end, to.horizon());
    let truncated = window.len() > max_steps;
    let mut steps = Vec::new();
    if !truncated {
        let (mut f, mut prev) = (from.clone(), start);
        for o in window {
            let h = f.horizon();
            f.advance(&o.at);
            let next = state(&f);
            steps.push(Step {
                at: o.at.text(),
                replica: o.at.replica.clone(),
                op: o.body.name(),
                subject: o.body.subject(),
                effect: Delta::between(&prev, h, &next, f.horizon()),
            });
            prev = next;
        }
    }
    Ok(Transition { from: frame(ops, from), to: frame(ops, to), by_replica, steps, truncated, net })
}

// ---- checkpoints -----------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckReport {
    pub at: String,
    pub note: String,
    /// `ok`: this replica holds the window and it digests as attested.
    /// `mismatch`: it holds the window and the digest differs.
    /// `pending`: this replica has not yet received everything the window names.
    pub status: &'static str,
}

/// Re-derive every checkpoint's digest from the ops held here.
pub fn verify(ops: &[Op]) -> Vec<CheckReport> {
    let held = Frontier::of(ops);
    ops.iter()
        .filter_map(|o| match &o.body {
            super::op::Body::Checkpoint { frontier, digest: claimed, note } => {
                let status = if !frontier.le(&held) {
                    "pending"
                } else if digest(&cut(ops, frontier)) == *claimed {
                    "ok"
                } else {
                    "mismatch"
                };
                Some(CheckReport { at: o.at.text(), note: note.clone(), status })
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
