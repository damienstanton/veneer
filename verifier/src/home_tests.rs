use super::*;

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("proj");
    let home = t.path().join("home");
    std::fs::create_dir_all(&root).unwrap();
    (t, root, home)
}

#[test]
fn key_is_stable_readable_and_distinct() {
    let t = tempfile::tempdir().unwrap();
    let (a, b) = (t.path().join("x/app"), t.path().join("y/app"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    assert_eq!(project_key(&a), project_key(&a));
    assert!(project_key(&a).starts_with("app-"));
    assert_ne!(project_key(&a), project_key(&b));
    assert_eq!(project_key(&a).len(), "app-".len() + 8);
}

#[test]
fn global_is_the_default_and_writes_nothing_into_the_project() {
    let (_t, root, home) = dirs();
    let l = Layout::resolve(&root, &home);
    assert_eq!(l.mode, Mode::Global);
    assert_eq!(Some(l.state_dir.clone()), l.project_dir());
    l.ensure_state_dir().unwrap();
    assert!(!root.join(LOCAL_DIR).exists());
    let listed = list_projects(&home);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].exists);
}

#[test]
fn config_precedence_is_repo_then_project_then_global_then_default() {
    let (_t, root, home) = dirs();
    assert_eq!(Layout::resolve(&root, &home).config_source, ConfigSource::Default);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(CONFIG_FILE), "loc_soft = 1\n").unwrap();
    assert_eq!(Layout::resolve(&root, &home).config_source, ConfigSource::Global);
    let pdir = Layout::resolve(&root, &home).project_dir().unwrap();
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join(CONFIG_FILE), "loc_soft = 2\n").unwrap();
    assert_eq!(Layout::resolve(&root, &home).config_source, ConfigSource::Project);
    std::fs::create_dir_all(root.join(LOCAL_DIR)).unwrap();
    std::fs::write(root.join(LOCAL_DIR).join(CONFIG_FILE), "loc_soft = 3\n").unwrap();
    let l = Layout::resolve(&root, &home);
    assert_eq!(l.config_source, ConfigSource::Repo);
    assert_eq!(l.config_raw(), "loc_soft = 3\n");
}

#[test]
fn migrate_moves_old_local_state_once_and_keeps_the_repo_config() {
    let (_t, root, home) = dirs();
    let local = root.join(LOCAL_DIR);
    std::fs::create_dir_all(local.join(SCRATCH)).unwrap();
    std::fs::write(local.join("state.toon"), "s").unwrap();
    std::fs::write(local.join("graph.toon"), "g").unwrap();
    std::fs::write(local.join(CONFIG_FILE), "loc_soft = 3\n").unwrap();
    let l = Layout::resolve(&root, &home);
    assert_eq!(l.migrate().unwrap(), vec!["state.toon", "graph.toon"]);
    assert_eq!(std::fs::read_to_string(l.file("state.toon")).unwrap(), "s");
    assert!(!local.join("state.toon").exists());
    assert!(!local.join(SCRATCH).exists());
    assert!(local.join(CONFIG_FILE).exists());
    assert!(l.migrate().unwrap().is_empty());
}

#[test]
fn migrate_never_overwrites_global_state() {
    let (_t, root, home) = dirs();
    let l = Layout::resolve(&root, &home);
    l.ensure_state_dir().unwrap();
    std::fs::write(l.file("state.toon"), "global").unwrap();
    std::fs::create_dir_all(root.join(LOCAL_DIR)).unwrap();
    std::fs::write(root.join(LOCAL_DIR).join("state.toon"), "stale").unwrap();
    assert!(l.migrate().unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(l.file("state.toon")).unwrap(), "global");
}

#[test]
fn local_and_global_round_trip_moves_state() {
    let (_t, root, home) = dirs();
    let g = Layout::resolve(&root, &home);
    g.ensure_state_dir().unwrap();
    std::fs::write(g.file("state.toon"), "s").unwrap();
    let l = g.set_mode(Mode::Local).unwrap();
    assert_eq!(l.mode, Mode::Local);
    assert_eq!(l.state_dir, root.join(LOCAL_DIR));
    assert_eq!(std::fs::read_to_string(root.join(LOCAL_DIR).join("state.toon")).unwrap(), "s");
    assert_eq!(Layout::resolve(&root, &home).mode, Mode::Local);
    assert_eq!(l.set_mode(Mode::Local).unwrap(), l);
    let back = l.set_mode(Mode::Global).unwrap();
    assert_eq!(std::fs::read_to_string(back.file("state.toon")).unwrap(), "s");
    assert!(!root.join(LOCAL_DIR).exists());
}

#[test]
fn local_layout_matches_the_pre_global_paths() {
    let (_t, root, _home) = dirs();
    let l = Layout::local(&root);
    assert_eq!(l.file("state.toon"), root.join(".veneer/state.toon"));
    assert_eq!(l.loc("state.toon"), ".veneer/state.toon");
    assert_eq!(l.config_loc(), ".veneer/config.toml");
    assert!(l.set_mode(Mode::Global).is_err());
}

#[test]
fn prune_removes_only_vanished_projects() {
    let (t, root, home) = dirs();
    let gone = t.path().join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    Layout::resolve(&root, &home).ensure_state_dir().unwrap();
    Layout::resolve(&gone, &home).ensure_state_dir().unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    let removed = prune_projects(&home).unwrap();
    assert_eq!(removed.len(), 1);
    assert!(removed[0].starts_with("gone-"));
    assert_eq!(list_projects(&home).len(), 1);
}
