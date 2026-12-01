//! Model and effort routing, within a harness and across harnesses.
//!
//! A task says what it needs in harness-neutral terms: a role (plan, execute,
//! review), a capability tier (fast, standard, frontier), and an effort level.
//! Each machine maps those to its harnesses' concrete models and flags, so the
//! orchestrator never has to know that Claude's fast tier is Haiku or that one
//! Gemini model stops at `high` thinking.
//!
//! Escalation is a ladder of routes. A failed rung re-queues the task on the
//! next rung (stronger model, more effort, or another harness), carrying the
//! failed attempt's summary, and resuming its session when the harness is the
//! same. The fold that does this lives in `tasks`; this module only computes
//! which route a rung means and how a harness spells it.

use super::envelope::HarnessPref;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The longest escalation ladder a task may carry.
pub const MAX_LADDER: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Fast,
    Standard,
    Frontier,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Fast => "fast",
            Tier::Standard => "standard",
            Tier::Frontier => "frontier",
        }
    }
}

/// One effort scale for every harness. Claude takes all five levels; Gemini
/// models stop at `xhigh`, and some at `high`, so levels are clamped per model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub fn name(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        }
    }
}

/// Planner, executor, reviewer: a strong model plans and reviews, a fast one
/// does the bounded work in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Read the code, decompose the work, queue routed subtasks.
    Plan,
    /// Do one bounded unit of work.
    Execute,
    /// Audit finished work and queue fixes.
    Review,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Plan => "plan",
            Role::Execute => "execute",
            Role::Review => "review",
        }
    }

    /// The route a role starts on when the envelope gives none.
    pub fn default_route(self) -> Route {
        let (tier, effort) = match self {
            Role::Plan => (Tier::Frontier, Effort::High),
            Role::Execute => (Tier::Fast, Effort::High),
            Role::Review => (Tier::Frontier, Effort::Xhigh),
        };
        Route { tier: Some(tier), effort: Some(effort), ..Route::default() }
    }

    /// The ladder a role climbs when the envelope gives none: an executor that
    /// fails goes to the standard tier, then to the frontier tier.
    pub fn default_ladder(self) -> Vec<Route> {
        match self {
            Role::Execute => vec![
                Route { tier: Some(Tier::Standard), ..Route::default() },
                Route { tier: Some(Tier::Frontier), ..Route::default() },
            ],
            Role::Plan | Role::Review => vec![],
        }
    }
}

/// A routing hint. Every field is optional: unset fields inherit from the rung
/// below, and an empty route means the harness's own default model and effort.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessPref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    /// A concrete model id; only meaningful with a concrete harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

impl Route {
    pub fn is_empty(&self) -> bool {
        *self == Route::default()
    }

    /// `next` laid over `self`. A tier or harness change drops an inherited
    /// model id, which named a model of the old tier or harness.
    pub fn then(&self, next: &Route) -> Route {
        let drops_model = next.tier.is_some() || next.harness.is_some_and(|h| Some(h) != self.harness);
        Route {
            harness: next.harness.or(self.harness),
            tier: next.tier.or(self.tier),
            model: next.model.clone().or_else(|| if drops_model { None } else { self.model.clone() }),
            effort: next.effort.or(self.effort),
        }
    }

    pub fn label(&self) -> String {
        let mut parts = vec![];
        if let Some(h) = self.harness {
            parts.push(h.name().to_string());
        }
        if let Some(m) = &self.model {
            parts.push(m.clone());
        } else if let Some(t) = self.tier {
            parts.push(t.name().to_string());
        }
        if let Some(e) = self.effort {
            parts.push(format!("effort {}", e.name()));
        }
        if parts.is_empty() { "harness default".into() } else { parts.join(" / ") }
    }
}

/// The route for each rung of a task: rung 0 is the start, rung k the start
/// with the first k ladder steps laid over it.
pub fn rungs(role: Option<Role>, start: &Route, ladder: &[Route]) -> Vec<Route> {
    let base = role.map(Role::default_route).unwrap_or_default().then(start);
    let default_ladder;
    let ladder = if ladder.is_empty() {
        default_ladder = role.map(Role::default_ladder).unwrap_or_default();
        &default_ladder
    } else {
        ladder
    };
    let mut out = vec![base];
    for step in ladder {
        let next = out.last().map(|r| r.then(step)).unwrap_or_default();
        out.push(next);
    }
    out
}

/// How one harness names its models and takes model and effort flags. Every
/// field falls back to the built-in default for that harness when unset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessModels {
    /// Flag that selects the model; `""` turns model routing off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_flag: Option<String>,
    /// Flag that sets the effort level; `""` turns effort routing off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_flag: Option<String>,
    /// Tier name (`fast`, `standard`, `frontier`) to model id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tiers: BTreeMap<String, String>,
    /// Highest effort per model id; `"*"` is the harness-wide ceiling.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub effort_max: BTreeMap<String, Effort>,
}

fn table(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Built-in defaults. Claude Code takes `--model <alias>` and `--effort`.
/// agy's model flag is left off until it is configured, since an unknown flag
/// would fail every routed launch; its tier names and ceilings follow the
/// Gemini 4 line (Carbon and Argon stop at `high`, Gemini at `xhigh`).
pub fn builtin(harness: &str) -> HarnessModels {
    match harness {
        "claude" => HarnessModels {
            model_flag: Some("--model".into()),
            effort_flag: Some("--effort".into()),
            tiers: table(&[("fast", "haiku"), ("standard", "sonnet"), ("frontier", "opus")]),
            effort_max: [("*".to_string(), Effort::Max)].into(),
        },
        "agy" | "agy-remote" => HarnessModels {
            model_flag: None,
            effort_flag: None,
            tiers: table(&[("fast", "gemini-4-hydrogen"), ("standard", "gemini-4-neon"), ("frontier", "gemini-4-carbon")]),
            effort_max: [
                ("*".to_string(), Effort::Xhigh),
                ("gemini-4-carbon".to_string(), Effort::High),
                ("gemini-4-argon".to_string(), Effort::High),
            ]
            .into(),
        },
        _ => HarnessModels::default(),
    }
}

/// A route made concrete for one harness on one machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    pub route: Route,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    /// Command-line arguments that apply the route.
    pub args: Vec<String>,
    /// Hints this machine could not apply, so the leaf and the result say so.
    pub unapplied: Vec<String>,
}

impl Resolved {
    pub fn label(&self) -> String {
        match (&self.model, self.effort) {
            (None, None) => "harness default".into(),
            (m, e) => {
                let m = m.clone().unwrap_or_else(|| "default model".into());
                e.map_or(m.clone(), |e| format!("{m}, effort {}", e.name()))
            }
        }
    }
}

/// Resolve `route` for `harness`: config entries first, then built-ins.
pub fn resolve(harness: &str, route: &Route, configured: Option<&HarnessModels>) -> Resolved {
    let def = builtin(harness);
    let empty = HarnessModels::default();
    let cfg = configured.unwrap_or(&empty);
    let flag = |c: &Option<String>, d: &Option<String>| c.clone().or_else(|| d.clone()).filter(|f| !f.is_empty());
    let model_flag = flag(&cfg.model_flag, &def.model_flag);
    let effort_flag = flag(&cfg.effort_flag, &def.effort_flag);
    let model = route.model.clone().or_else(|| {
        route.tier.and_then(|t| cfg.tiers.get(t.name()).or_else(|| def.tiers.get(t.name())).cloned())
    });
    let ceiling = |key: &str| cfg.effort_max.get(key).or_else(|| def.effort_max.get(key)).copied();
    let effort = route.effort.map(|e| {
        let cap = model.as_deref().and_then(ceiling).or_else(|| ceiling("*"));
        cap.map_or(e, |c| e.min(c))
    });
    let mut out = Resolved { route: route.clone(), model: model.clone(), effort, ..Resolved::default() };
    match (&model, model_flag) {
        (Some(m), Some(f)) => out.args.extend([f, m.clone()]),
        (Some(m), None) => out.unapplied.push(format!("model {m} (no model flag configured for {harness})")),
        (None, _) => {}
    }
    match (effort, effort_flag) {
        (Some(e), Some(f)) => out.args.extend([f, e.name().to_string()]),
        (Some(e), None) => out.unapplied.push(format!("effort {} (no effort flag configured for {harness})", e.name())),
        (None, _) => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(tier: Option<Tier>, model: Option<&str>, effort: Option<Effort>) -> Route {
        Route { harness: None, tier, model: model.map(String::from), effort }
    }

    #[test]
    fn ladders_inherit_and_tiers_drop_models() {
        let start = Route { harness: Some(HarnessPref::Claude), ..r(None, Some("claude-haiku-5-5"), Some(Effort::Medium)) };
        let ladder = [r(None, None, Some(Effort::High)), r(Some(Tier::Frontier), None, None)];
        let rs = rungs(None, &start, &ladder);
        assert_eq!(rs.len(), 3);
        assert_eq!(rs[1].model.as_deref(), Some("claude-haiku-5-5"), "effort-only step keeps the model");
        assert_eq!(rs[1].effort, Some(Effort::High));
        assert_eq!(rs[2].model, None, "a tier step drops the old model");
        assert_eq!(rs[2].tier, Some(Tier::Frontier));
        assert_eq!(rs[2].harness, Some(HarnessPref::Claude));
    }

    #[test]
    fn roles_give_planner_executor_reviewer_defaults() {
        let exec = rungs(Some(Role::Execute), &Route::default(), &[]);
        let tiers: Vec<_> = exec.iter().map(|r| r.tier).collect();
        assert_eq!(tiers, vec![Some(Tier::Fast), Some(Tier::Standard), Some(Tier::Frontier)]);
        assert!(exec.iter().all(|r| r.effort == Some(Effort::High)));
        let review = rungs(Some(Role::Review), &Route::default(), &[]);
        assert_eq!(review.len(), 1);
        assert_eq!(review[0].effort, Some(Effort::Xhigh));
        // An explicit start or ladder wins over the role's.
        let pinned = rungs(Some(Role::Execute), &r(Some(Tier::Standard), None, None), &[r(None, None, Some(Effort::Max))]);
        assert_eq!(pinned.len(), 2);
        assert_eq!(pinned[0].tier, Some(Tier::Standard));
        assert_eq!(pinned[1].effort, Some(Effort::Max));
        assert!(rungs(None, &Route::default(), &[])[0].is_empty());
    }

    #[test]
    fn claude_routes_to_flags() {
        let x = resolve("claude", &r(Some(Tier::Fast), None, Some(Effort::Max)), None);
        assert_eq!(x.args, vec!["--model", "haiku", "--effort", "max"]);
        assert!(x.unapplied.is_empty());
        assert!(resolve("claude", &Route::default(), None).args.is_empty());
    }

    #[test]
    fn effort_is_clamped_per_model() {
        let cfg = HarnessModels { model_flag: Some("--model".into()), effort_flag: Some("--thinking".into()), ..Default::default() };
        let carbon = resolve("agy", &r(Some(Tier::Frontier), None, Some(Effort::Xhigh)), Some(&cfg));
        assert_eq!(carbon.args, vec!["--model", "gemini-4-carbon", "--thinking", "high"]);
        let neon = resolve("agy", &r(Some(Tier::Standard), None, Some(Effort::Max)), Some(&cfg));
        assert_eq!(neon.effort, Some(Effort::Xhigh), "Gemini has no max");
    }

    #[test]
    fn unconfigured_agy_flags_are_reported_not_guessed() {
        let x = resolve("agy", &r(Some(Tier::Fast), None, Some(Effort::Low)), None);
        assert!(x.args.is_empty());
        assert_eq!(x.unapplied.len(), 2);
        assert_eq!(x.model.as_deref(), Some("gemini-4-hydrogen"));
    }

    #[test]
    fn config_overrides_tiers_and_can_turn_flags_off() {
        let cfg = HarnessModels {
            effort_flag: Some(String::new()),
            tiers: table(&[("fast", "claude-sonnet-5-5")]),
            ..Default::default()
        };
        let x = resolve("claude", &r(Some(Tier::Fast), None, Some(Effort::High)), Some(&cfg));
        assert_eq!(x.args, vec!["--model", "claude-sonnet-5-5"]);
        assert_eq!(x.unapplied.len(), 1);
    }
}
