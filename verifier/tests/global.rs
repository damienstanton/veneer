//! Global state, end to end: by default veneer writes nothing into the
//! project; per-project storage is an explicit opt-in.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    user: PathBuf,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("app.py"), "def f():\n    return 1\n").unwrap();
        Env { home: tmp.path().join("veneer-home"), user: tmp.path().join("user"), root, _tmp: tmp }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_veneer"))
            .args(args)
            .current_dir(&self.root)
            .env("VENEER_HOME", &self.home)
            .env("HOME", &self.user)
            .env_remove("VENEER_STATE")
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    fn project(&self) -> Value {
        serde_json::from_str(&self.ok(&["project"])).unwrap()
    }

    fn entries(&self) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(&self.root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        v.sort();
        v
    }
}

fn under(p: &Value, dir: &Path) -> bool {
    let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let s = p.as_str().unwrap();
    s.starts_with(dir.to_str().unwrap()) || s.starts_with(canon.to_str().unwrap())
}

#[test]
fn a_full_cycle_leaves_nothing_in_the_project() {
    let e = Env::new();
    e.ok(&["init"]);
    let p = e.project();
    assert_eq!(p["mode"], "global");
    assert_eq!(p["config_source"], "project");
    assert!(under(&p["state_dir"], &e.home), "{p}");
    assert!(e.user.join(".claude/skills/veneer/SKILL.md").is_file());
    assert!(e.user.join(".agents/skills/veneer/SKILL.md").is_file());

    e.ok(&["state", "set", "implement"]);
    e.ok(&["state", "set", "verify"]);
    e.ok(&["check"]);
    e.ok(&["state", "set", "ship"]);
    assert_eq!(e.entries(), vec!["app.py"]);

    // The gate still sees the tree: a fresh cycle edited after its check is refused.
    e.ok(&["state", "set", "plan"]);
    e.ok(&["state", "set", "implement"]);
    e.ok(&["state", "set", "verify"]);
    e.ok(&["check"]);
    std::fs::write(e.root.join("app.py"), "def f():\n    return 2\n").unwrap();
    assert_eq!(e.run(&["state", "set", "ship"]).status.code(), Some(1));
}

#[test]
fn editing_the_global_project_config_invalidates_the_gate() {
    let e = Env::new();
    e.ok(&["init"]);
    e.ok(&["state", "set", "implement"]);
    e.ok(&["state", "set", "verify"]);
    e.ok(&["check"]);
    let cfg = PathBuf::from(e.project()["config"].as_str().unwrap());
    std::fs::write(&cfg, "loc_soft = 400\nloc_hard = 1000\n").unwrap();
    assert_eq!(e.run(&["state", "set", "ship"]).status.code(), Some(1));
}

#[test]
fn a_committed_repo_config_wins() {
    let e = Env::new();
    std::fs::create_dir_all(e.root.join(".veneer")).unwrap();
    std::fs::write(e.root.join(".veneer/config.toml"), "loc_soft = 1\nloc_hard = 1000\n").unwrap();
    e.ok(&["init"]);
    let p = e.project();
    assert_eq!(p["config_source"], "repo");
    assert_eq!(p["mode"], "global");
    // A warning-level finding under the repo's stricter law.
    let out = e.run(&["check", "--compact"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("loc"), "{out:?}");
}

#[test]
fn state_left_by_an_older_veneer_moves_to_the_global_dir() {
    let e = Env::new();
    let local = Command::new(env!("CARGO_BIN_EXE_veneer"))
        .args(["state", "set", "implement"])
        .current_dir(&e.root)
        .env("VENEER_STATE", "local")
        .output()
        .unwrap();
    assert!(local.status.success());
    assert!(e.root.join(".veneer/state.toon").is_file());
    let got: Value = serde_json::from_str(&e.ok(&["state", "get"])).unwrap();
    assert_eq!(got["phase"], "implement");
    assert!(!e.root.join(".veneer").exists());
    assert!(under(&e.project()["state_dir"], &e.home));
}

#[test]
fn local_storage_is_opt_in_and_reversible() {
    let e = Env::new();
    e.ok(&["init", "--local"]);
    let p = e.project();
    assert_eq!(p["mode"], "local");
    assert_eq!(p["config_source"], "repo");
    assert!(e.root.join(".veneer/config.toml").is_file());
    assert!(e.root.join(".claude/skills/veneer/SKILL.md").is_file());
    e.ok(&["state", "set", "implement"]);
    assert!(e.root.join(".veneer/state.toon").is_file());

    assert_eq!(serde_json::from_str::<Value>(&e.ok(&["project", "global"])).unwrap()["mode"], "global");
    assert!(!e.root.join(".veneer/state.toon").exists());
    let got: Value = serde_json::from_str(&e.ok(&["state", "get"])).unwrap();
    assert_eq!(got["phase"], "implement");

    e.ok(&["project", "local"]);
    assert!(e.root.join(".veneer/state.toon").is_file());
    let got: Value = serde_json::from_str(&e.ok(&["state", "get"])).unwrap();
    assert_eq!(got["phase"], "implement");
}

#[test]
fn projects_lists_and_prunes() {
    let e = Env::new();
    e.ok(&["init"]);
    let listed: Value = serde_json::from_str(&e.ok(&["projects"])).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["exists"], true);
    let pruned: Value = serde_json::from_str(&e.ok(&["projects", "--prune"])).unwrap();
    assert_eq!(pruned["pruned"].as_array().unwrap().len(), 0);
}
