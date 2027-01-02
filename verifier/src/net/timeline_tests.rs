use super::*;
use crate::net::envelope::tests::task;
use crate::net::op::{Body, MemKind, Op};
use proptest::prelude::*;

fn at(ms: u64, r: &str) -> Stamp {
    Stamp { wall_ms: ms, counter: 0, replica: r.into() }
}
fn op(ms: u64, r: &str, body: Body) -> Op {
    Op { at: at(ms, r), body }
}
fn put(ms: u64, r: &str, scope: &str, key: &str, v: &str) -> Op {
    op(ms, r, Body::MemPut { scope: scope.into(), key: key.into(), kind: MemKind::Hypothesis, value: v.into() })
}
fn create(ms: u64, r: &str, id: &str) -> Op {
    op(ms, r, Body::TaskCreate { id: id.into(), task: task() })
}
fn claim(ms: u64, r: &str, id: &str) -> Op {
    op(ms, r, Body::TaskClaim { id: id.into(), run: format!("{r}-{ms}"), harness: "claude".into(), lease_ms: 60_000, model: None, effort: None })
}
fn sorted(mut v: Vec<Op>) -> Vec<Op> {
    v.sort_by(|a, b| a.at.cmp(&b.at));
    v
}

#[test]
fn a_frontier_is_immutable_when_a_lagging_replica_catches_up() {
    let known = sorted(vec![put(10, "mac", "global", "k", "one"), put(30, "mac", "global", "k", "three")]);
    let f = Frontier::of(&known);
    let before = frame(&known, &f);
    // The cloud replica wrote at t=20 but only syncs now: it sorts between.
    let all = sorted([known.clone(), vec![put(20, "cloud", "global", "k", "two")]].concat());
    assert_eq!(frame(&all, &f), before, "the window does not absorb ops outside its frontier");
    let head = frame(&all, &Frontier::of(&all));
    assert_ne!(head.digest, before.digest);
    assert_eq!(head.ops, 3);
    // Folding the larger window sees the late write in its place in history.
    let m = Snapshot::fold(&all).memory;
    assert_eq!(m.get("global", "k").unwrap().history, vec!["one", "two"]);
}

#[test]
fn digests_do_not_depend_on_arrival_order() {
    let a = vec![put(1, "a", "global", "x", "1"), put(3, "a", "global", "y", "2")];
    let b = vec![put(2, "b", "global", "x", "3")];
    let one = sorted([a.clone(), b.clone()].concat());
    let two = sorted([b, a].concat());
    assert_eq!(digest(&one), digest(&two));
    assert_eq!(Frontier::of(&one), Frontier::of(&two));
}

#[test]
fn a_transition_is_a_chain_of_single_op_steps() {
    let ops = sorted(vec![
        create(10, "orch", "t1"),
        put(15, "orch", "repo:o/r", "db", "postgres"),
        claim(20, "mac", "t1"),
        op(25, "mac", Body::TaskProgress { id: "t1".into(), run: "mac-20".into(), text: "parser".into() }),
        put(30, "cloud", "repo:o/r", "db", "sqlite"),
        op(35, "mac", Body::TaskHeartbeat { id: "t1".into(), run: "mac-20".into() }),
    ]);
    let from = Frontier::upto(&ops, &at(10, "orch"));
    let to = Frontier::of(&ops);
    let t = transition(&ops, &from, &to, 100).unwrap();

    assert_eq!(t.steps.len(), 5);
    assert_eq!(t.by_replica, BTreeMap::from([("cloud".into(), 1), ("mac".into(), 3), ("orch".into(), 1)]));
    assert_eq!(t.to, frame(&ops, &to));

    let names: Vec<_> = t.steps.iter().map(|s| s.op).collect();
    assert_eq!(names, ["mem_put", "task_claim", "task_progress", "mem_put", "task_heartbeat"]);
    // The claim moved the task and added the held_by link; the heartbeat did neither.
    assert_eq!(t.steps[1].effect.tasks[0].to, "running");
    assert!(t.steps[1].effect.edges_added.iter().any(|e| e.rel == "held_by" && e.to == "replica:mac"));
    assert!(t.steps[4].effect.is_empty());
    assert_eq!(t.steps[3].effect.memory[0].change, "replaced");

    // Composition: the net change names every task and memory key the steps touched.
    let touched: BTreeSet<_> = t.steps.iter().flat_map(|s| s.effect.tasks.iter().map(|c| c.id.clone())).collect();
    assert_eq!(touched, t.net.tasks.iter().map(|c| c.id.clone()).collect());
    assert_eq!(t.net.memory.len(), 1);
    assert_eq!(t.net.memory[0].value.as_deref(), Some("sqlite"));
}

#[test]
fn transitions_run_forward_only_and_large_windows_truncate() {
    let ops = sorted(vec![put(1, "a", "global", "k", "1"), put(2, "a", "global", "k", "2"), put(3, "a", "global", "k", "3")]);
    let (early, late) = (Frontier::upto(&ops, &at(1, "a")), Frontier::of(&ops));
    assert!(transition(&ops, &late, &early, 10).is_err());
    let t = transition(&ops, &early, &late, 1).unwrap();
    assert!(t.truncated && t.steps.is_empty());
    assert_eq!(t.net.memory.len(), 1, "the net change survives truncation");
    let same = transition(&ops, &late, &late, 10).unwrap();
    assert!(same.steps.is_empty() && same.net.is_empty() && !same.truncated);
}

#[test]
fn graph_links_tasks_memory_replicas_and_repos() {
    let mut dep = task();
    dep.depends_on = vec!["t1".into()];
    let ops = sorted(vec![
        create(1, "orch", "t1"),
        op(2, "orch", Body::TaskCreate { id: "t2".into(), task: dep }),
        put(3, "mac", "task:t1", "handoff", "left off"),
    ]);
    let s = Snapshot::fold(&ops);
    let g = graph(&s, 3);
    let has = |from: &str, rel: &str, to: &str| g.edges.iter().any(|e| e.from == from && e.rel == rel && e.to == to);
    assert!(has("task:t2", "depends_on", "task:t1"));
    assert!(has("task:t1", "created_by", "replica:orch"));
    assert!(has("mem:task:t1/handoff", "about", "task:t1"));
    assert!(has("mem:task:t1/handoff", "written_by", "replica:mac"));
    assert!(g.nodes.contains("repo:damienstanton/veneer") || g.nodes.iter().any(|n| n.starts_with("repo:")));
}

#[test]
fn checkpoints_attest_a_window_and_catch_divergence() {
    let dir = tempfile::tempdir().unwrap();
    let mut mac = crate::net::replica::Replica::open(dir.path(), "mac").unwrap().with_time(100);
    assert!(mac.checkpoint("empty").is_err());
    let mut cloud = crate::net::replica::Replica::open(dir.path(), "cloud").unwrap().with_time(50);
    cloud.remember("global", "from-cloud", MemKind::Fact, "hi").unwrap();
    mac.remember("global", "k", MemKind::Observation, "seen").unwrap();
    mac.set_time(200);
    mac.checkpoint("after first").unwrap();
    mac.set_time(300);
    mac.remember("global", "k", MemKind::Interpretation, "means x").unwrap();

    let ops = mac.ops().unwrap();
    let r = verify(&ops);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].status, "ok");
    // The window the checkpoint names is still what it attested, later writes notwithstanding.
    assert_eq!(mac.snapshot_at(&Frontier::of(&ops[..2])).unwrap().memory.get("global", "k").unwrap().value, "seen");

    // A replica that has not received the named ops cannot judge it yet.
    let lacking: Vec<Op> = ops.iter().filter(|o| o.at.replica != "cloud").cloned().collect();
    assert_eq!(verify(&lacking)[0].status, "pending");

    // An op altered after the fact no longer digests to the attestation.
    let mut forged = ops.clone();
    if let Body::MemPut { value, .. } = &mut forged[0].body {
        *value = "tampered".into();
    }
    assert_eq!(forged[0].at.replica, "cloud");
    assert_eq!(verify(&forged)[0].status, "mismatch");
}

#[test]
fn cuts_resolve_to_concrete_frontiers() {
    let ops = sorted(vec![put(10, "a", "global", "k", "1"), put(20, "b", "global", "k", "2")]);
    assert_eq!(Frontier::resolve(&ops, "head").unwrap(), Frontier::of(&ops));
    assert_eq!(Frontier::resolve(&ops, "15").unwrap(), Frontier::of(&ops[..1]));
    assert_eq!(Frontier::resolve(&ops, &ops[1].at.text()).unwrap(), Frontier::of(&ops));
    let json = serde_json::to_string(&Frontier::of(&ops[..1])).unwrap();
    assert_eq!(Frontier::resolve(&ops, &json).unwrap(), Frontier::of(&ops[..1]));
    assert!(Frontier::resolve(&ops, "soon").is_err());
}

#[test]
fn timeline_is_a_btreemap_keyed_by_stamp() {
    let ops = sorted(vec![put(1, "a", "global", "x", "1"), put(2, "b", "global", "y", "2"), put(3, "a", "global", "z", "3")]);
    let t = timeline(&ops, 2);
    assert_eq!(t.keys().map(|s| s.wall_ms).collect::<Vec<_>>(), [2, 3]);
    assert_eq!(t[&at(3, "a")].ops, 3);
    assert_eq!(t[&at(3, "a")].digest, digest(&ops));
}

fn frontiers() -> impl Strategy<Value = Frontier> {
    proptest::collection::btree_map("[abc]", 0u64..50, 0..4).prop_map(|m| {
        let mut f = Frontier::default();
        for (r, ms) in m {
            f.advance(&at(ms, &r));
        }
        f
    })
}

proptest! {
    #[test]
    fn frontiers_form_a_lattice(a in frontiers(), b in frontiers(), c in frontiers()) {
        prop_assert_eq!(a.join(&b), b.join(&a));
        prop_assert_eq!(a.meet(&b), b.meet(&a));
        prop_assert_eq!(a.join(&b).join(&c), a.join(&b.join(&c)));
        prop_assert_eq!(a.join(&a), a.clone());
        prop_assert!(a.le(&a.join(&b)) && b.le(&a.join(&b)));
        prop_assert!(a.meet(&b).le(&a) && a.meet(&b).le(&b));
        prop_assert_eq!(a.join(&a.meet(&b)), a.clone(), "absorption");
    }

    /// Windows nest: what a smaller frontier admits, a larger one admits too,
    /// and a window's digest is fixed by its ops alone.
    #[test]
    fn windows_nest_and_digest_deterministically(
        writes in proptest::collection::vec(("[abc]", 0u64..30, "[xy]", "[01]"), 1..12)
    ) {
        let mut seen = BTreeSet::new();
        let ops = sorted(
            writes.iter().filter(|(r, ms, _, _)| seen.insert((r.clone(), *ms)))
                .map(|(r, ms, k, v)| put(*ms, r, "global", k, v)).collect(),
        );
        let (head, mid) = (Frontier::of(&ops), Frontier::until_ms(&ops, 15));
        prop_assert!(mid.le(&head));
        let (fm, fh) = (cut(&ops, &mid), cut(&ops, &head));
        prop_assert!(fm.iter().all(|o| fh.contains(o)));
        let mut rev = ops.clone();
        rev.reverse();
        let rev = sorted(rev);
        prop_assert_eq!(frame(&ops, &mid), frame(&rev, &mid));
        // Transition end states are the windows' frames.
        let t = transition(&ops, &mid, &head, 100).unwrap();
        prop_assert_eq!(t.to, frame(&ops, &head));
        prop_assert_eq!(t.steps.len(), fh.len() - fm.len());
    }
}
