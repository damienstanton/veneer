use veneer::laws::Law;
use veneer::state::{load, record_clean_check, set_phase, store, transition, Phase, State};


#[test]
fn transition_table_is_exactly_the_lifecycle() {
    use Phase::*;
    let valid = [
        (Plan, Implement),
        (Implement, Verify),
        (Verify, Implement),
        (Verify, Ship),
        (Ship, Plan),
        (Plan, Plan), // no-op re-entry is always valid (idempotency)
        (Verify, Verify),
    ];
    for (a, b) in valid {
        assert!(transition(a, b).is_ok(), "{a:?}→{b:?} should be valid");
    }
    let invalid = [(Plan, Verify), (Plan, Ship), (Implement, Ship), (Ship, Verify), (Implement, Plan)];
    for (a, b) in invalid {
        let f = transition(a, b).unwrap_err();
        assert_eq!(f.law, Law::Protocol);
        assert!(f.message.contains("invalid transition"));
    }
}

#[test]
fn state_roundtrips_with_content_hash() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = State::default();
    s.phase = Phase::Implement;
    s.refs.insert("issue".into(), "42".into());
    store(&veneer::home::Layout::local(dir.path()), &s).unwrap();
    let loaded = load(&veneer::home::Layout::local(dir.path())).unwrap();
    assert_eq!(loaded.phase, Phase::Implement);
    assert_eq!(loaded.refs["issue"], "42");
}

#[test]
fn missing_state_defaults_to_plan() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap().phase, Phase::Plan);
}

#[test]
fn corrupt_state_is_a_protocol_finding() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".veneer")).unwrap();
    std::fs::write(dir.path().join(".veneer/state.json"), "{\"phase\":\"plan\",\"hash\":\"tampered\"}").unwrap();
    let f = load(&veneer::home::Layout::local(dir.path())).unwrap_err();
    assert_eq!(f.law, Law::Protocol);
}

#[test]
fn ship_gate_requires_fresh_clean_check() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("code.rs"), "fn main() {}\n").unwrap();
    // Walk the lifecycle to Verify.
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    // No clean check recorded → gate refuses.
    let f = set_phase(&veneer::home::Layout::local(dir.path()), Phase::Ship, &[]).unwrap_err();
    assert!(f.message.contains("clean check"));
    // Record a clean check of the current tree → gate opens.
    record_clean_check(&veneer::home::Layout::local(dir.path()), veneer::laws::clean_hash(&veneer::home::Layout::local(dir.path()))).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Ship, &[("pr".into(), "7".into())]).unwrap();
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap().phase, Phase::Ship);
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap().refs["pr"], "7");
}

#[test]
fn ship_gate_detects_stale_check() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("code.rs"), "fn main() {}\n").unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    record_clean_check(&veneer::home::Layout::local(dir.path()), veneer::laws::clean_hash(&veneer::home::Layout::local(dir.path()))).unwrap();
    // Tree changes after the clean check → stale → gate refuses.
    std::fs::write(dir.path().join("code.rs"), "fn main() { changed(); }\n").unwrap();
    let f = set_phase(&veneer::home::Layout::local(dir.path()), Phase::Ship, &[]).unwrap_err();
    assert!(f.message.contains("stale"));
}

#[test]
fn set_phase_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap(); // no-op success
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap().phase, Phase::Implement);
}

#[test]
fn full_state_roundtrips_including_clean_check() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = State::default();
    s.phase = Phase::Verify;
    s.refs.insert("issue".into(), "9".into());
    s.last_clean_check = Some(0xdead_beef);
    store(&veneer::home::Layout::local(dir.path()), &s).unwrap();
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap(), s);
}

#[test]
fn new_cycle_requires_fresh_clean_check() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("code.rs"), "fn main() {}\n").unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    record_clean_check(&veneer::home::Layout::local(dir.path()), veneer::laws::clean_hash(&veneer::home::Layout::local(dir.path()))).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Ship, &[]).unwrap();
    // New cycle; tree is byte-identical, but the old check must not count.
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Plan, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    let f = set_phase(&veneer::home::Layout::local(dir.path()), Phase::Ship, &[]).unwrap_err();
    assert!(f.message.contains("clean check"));
}

#[test]
fn truncated_state_file_is_a_protocol_finding() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".veneer")).unwrap();
    std::fs::write(dir.path().join(".veneer/state.json"), "{\"phase\":\"pl").unwrap();
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap_err().law, Law::Protocol);
}

#[test]
fn adversarial_state_shapes_are_findings_not_panics() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".veneer")).unwrap();
    for bad in ["[]", "{\"hash\": 42}", "{\"phase\": 99, \"hash\": \"x\"}", "null"] {
        std::fs::write(dir.path().join(".veneer/state.json"), bad).unwrap();
        assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap_err().law, Law::Protocol, "input: {bad}");
    }
}

#[test]
fn state_is_persisted_as_toon_not_json() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = State::default();
    s.phase = Phase::Verify;
    s.refs.insert("issue".into(), "5".into());
    store(&veneer::home::Layout::local(dir.path()), &s).unwrap();
    let toon = dir.path().join(".veneer/state.toon");
    assert!(toon.exists(), "TOON state file must exist");
    assert!(!dir.path().join(".veneer/state.json").exists(), "no JSON state file written");
    let body = std::fs::read_to_string(&toon).unwrap();
    assert!(!body.trim_start().starts_with('{'), "on-disk state is TOON, not JSON: {body}");
    assert!(serde_json::from_str::<serde_json::Value>(&body).is_err(), "TOON body is not JSON: {body}");
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap(), s);
}

#[test]
fn legacy_json_migrates_to_toon_on_next_write() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".veneer")).unwrap();
    // Hand-write a valid legacy JSON state file, hashed exactly as an older
    // veneer wrote it (FNV over the JSON serialization of the logical State).
    let mut s = State::default();
    s.phase = Phase::Implement;
    s.refs.insert("issue".into(), "5".into());
    let hash = format!("fnv:{:016x}", veneer::laws::fnv64(&serde_json::to_vec(&s).unwrap()));
    let mut v = serde_json::to_value(&s).unwrap();
    v.as_object_mut().unwrap().insert("hash".into(), serde_json::Value::String(hash));
    let json_path = dir.path().join(".veneer/state.json");
    std::fs::write(&json_path, serde_json::to_string_pretty(&v).unwrap()).unwrap();

    // A read decodes the legacy file faithfully and does not migrate (load is pure).
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap(), s);
    assert!(json_path.exists(), "a read must not migrate the legacy file");

    // The next write migrates: TOON appears, the legacy JSON is removed.
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    assert!(dir.path().join(".veneer/state.toon").exists(), "TOON file written on migration");
    assert!(!json_path.exists(), "legacy JSON removed after migration");
    let loaded = load(&veneer::home::Layout::local(dir.path())).unwrap();
    assert_eq!(loaded.phase, Phase::Verify);
    assert_eq!(loaded.refs["issue"], "5");
}

#[test]
fn tampered_toon_state_is_a_protocol_finding() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = State::default();
    s.phase = Phase::Verify;
    store(&veneer::home::Layout::local(dir.path()), &s).unwrap();
    let p = dir.path().join(".veneer/state.toon");
    let body = std::fs::read_to_string(&p).unwrap();
    // Corrupt the embedded hash itself — independent of TOON's exact
    // formatting, this guarantees a content-hash mismatch on load.
    assert!(body.contains("fnv:"), "TOON body: {body}");
    let tampered = body.replacen("fnv:", "fnv:ff", 1);
    assert_ne!(tampered, body, "tamper must alter the file");
    std::fs::write(&p, tampered).unwrap();
    assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap_err().law, Law::Protocol);
}

#[test]
fn corrupt_legacy_only_file_reports_legacy_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".veneer")).unwrap();
    std::fs::write(dir.path().join(".veneer/state.json"), "{\"phase\":\"plan\",\"hash\":\"tampered\"}").unwrap();
    let f = load(&veneer::home::Layout::local(dir.path())).unwrap_err();
    assert_eq!(f.law, Law::Protocol);
    assert_eq!(f.location.path, ".veneer/state.json", "finding must name the file that was actually read");
}

#[test]
fn unreadable_toon_file_does_not_fall_back_to_legacy() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".veneer")).unwrap();
    // A valid, readable legacy file exists...
    let s = State { phase: Phase::Implement, ..State::default() };
    let hash = format!("fnv:{:016x}", veneer::laws::fnv64(&serde_json::to_vec(&s).unwrap()));
    let mut v = serde_json::to_value(&s).unwrap();
    v.as_object_mut().unwrap().insert("hash".into(), serde_json::Value::String(hash));
    std::fs::write(dir.path().join(".veneer/state.json"), serde_json::to_string_pretty(&v).unwrap()).unwrap();
    // ...but state.toon is a directory, not a file: a real (non-NotFound) read
    // error on the authoritative path, which must surface, not be masked by
    // silently reading the legacy file underneath it.
    std::fs::create_dir(dir.path().join(".veneer/state.toon")).unwrap();
    let f = load(&veneer::home::Layout::local(dir.path())).unwrap_err();
    assert_eq!(f.law, Law::Protocol);
    assert_eq!(f.location.path, ".veneer/state.toon", "must not silently fall back to the legacy file");
}

#[test]
fn full_json_report_is_parseable_and_complete() {
    let mut s = State::default();
    s.phase = Phase::Verify;
    s.refs.insert("issue".into(), "5".into());
    s.last_clean_check = Some(7);
    let report = veneer::state::full_json(&s);
    let v: serde_json::Value = serde_json::from_str(&report).expect("report is valid JSON");
    assert_eq!(v["phase"], "verify");
    assert_eq!(v["refs"]["issue"], "5");
    assert_eq!(v["last_clean_check"], 7);
}

#[test]
fn non_ascii_refs_roundtrip_through_the_toon_wire() {
    let dir = tempfile::tempdir().unwrap();
    let s = set_phase(
        &veneer::home::Layout::local(dir.path()),
        Phase::Plan,
        &[("title".into(), "café — テスト 100%".into())],
    )
    .unwrap();
    let loaded = load(&veneer::home::Layout::local(dir.path())).expect("state written by set_phase must load");
    assert_eq!(loaded, s);
}

#[test]
fn config_change_stales_clean_check() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("code.rs"), "fn main() {}\n").unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Implement, &[]).unwrap();
    set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    record_clean_check(&veneer::home::Layout::local(dir.path()), veneer::laws::clean_hash(&veneer::home::Layout::local(dir.path()))).unwrap();
    // Tightening the config after the clean check must stale the gate:
    // the recorded verdict was earned under different rules.
    std::fs::write(dir.path().join(".veneer/config.toml"), "loc_hard = 1\n").unwrap();
    let f = set_phase(&veneer::home::Layout::local(dir.path()), Phase::Ship, &[]).unwrap_err();
    assert!(f.message.contains("stale"));
}

/// The on-disk shape of a pre-1.0 `.veneer/state.toon`: no `version` field,
/// and refs stored raw (the TOON wire was not yet armored). Serializing this
/// with the same `toon_rust` encoder the real `OnDisk` uses reproduces the
/// authentic wire layout without hardcoding a percent-encoding by hand.
#[derive(serde::Serialize)]
struct LegacyOnDisk {
    phase: Phase,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    refs: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_clean_check: Option<u64>,
    hash: String,
}

#[test]
fn legacy_versionless_toon_state_reads_refs_raw() {
    let dir = tempfile::tempdir().unwrap();
    let mut refs = std::collections::BTreeMap::new();
    // A ref containing a valid `%XX` sequence and one that is a bare `%` —
    // both would be altered by an unconditional percent-decode.
    refs.insert("pr".to_string(), "https://github.com/x/y/pull/2?q=a%20b".to_string());
    refs.insert("weird".to_string(), "%".to_string());
    let s = State { phase: Phase::Implement, refs: refs.clone(), last_clean_check: None };
    let hash = format!("fnv:{:016x}", veneer::laws::fnv64(&serde_json::to_vec(&s).unwrap()));

    let legacy = LegacyOnDisk { phase: s.phase, refs: refs.clone(), last_clean_check: None, hash };
    let body = toon_rust::to_string(&legacy).unwrap();
    assert!(!body.contains("version"), "fabricated legacy file must carry no version field: {body}");
    std::fs::create_dir_all(dir.path().join(".veneer")).unwrap();
    std::fs::write(dir.path().join(".veneer/state.toon"), body).unwrap();

    let loaded = load(&veneer::home::Layout::local(dir.path())).expect("a pre-1.0 (version-less) TOON state file must load");
    assert_eq!(loaded.phase, Phase::Implement);
    assert_eq!(loaded.refs, refs, "refs must be taken raw, byte-identical to the fabricated originals");
    assert_eq!(loaded.last_clean_check, None);
}

#[test]
fn legacy_versionless_toon_state_migrates_version_on_next_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut refs = std::collections::BTreeMap::new();
    refs.insert("pr".to_string(), "https://github.com/x/y/pull/2?q=a%20b".to_string());
    let s = State { phase: Phase::Implement, refs: refs.clone(), last_clean_check: None };
    let hash = format!("fnv:{:016x}", veneer::laws::fnv64(&serde_json::to_vec(&s).unwrap()));
    let legacy = LegacyOnDisk { phase: s.phase, refs, last_clean_check: None, hash };
    let body = toon_rust::to_string(&legacy).unwrap();
    std::fs::create_dir_all(dir.path().join(".veneer")).unwrap();
    std::fs::write(dir.path().join(".veneer/state.toon"), body).unwrap();

    // The next write (any state mutation) must upgrade the wire: version: 1
    // appears, refs are armored, and the file keeps loading correctly.
    let written = set_phase(&veneer::home::Layout::local(dir.path()), Phase::Verify, &[]).unwrap();
    let on_disk = std::fs::read_to_string(dir.path().join(".veneer/state.toon")).unwrap();
    assert!(on_disk.contains("version: 1"), "migrated write must carry version: 1: {on_disk}");
    let loaded = load(&veneer::home::Layout::local(dir.path())).unwrap();
    assert_eq!(loaded, written);
    assert_eq!(loaded.phase, Phase::Verify);
    assert_eq!(loaded.refs["pr"], "https://github.com/x/y/pull/2?q=a%20b");
}

/// The on-disk shape of a *future* `.veneer/state.toon` this binary doesn't
/// understand: a `version` newer than `STATE_VERSION`. Distinct from the
/// version-less legacy shape (`LegacyOnDisk`) only by the explicit field.
#[derive(serde::Serialize)]
struct FutureOnDisk {
    version: u32,
    phase: Phase,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    refs: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_clean_check: Option<u64>,
    hash: String,
}

#[test]
fn unsupported_future_state_wire_version_is_an_explicit_finding() {
    let dir = tempfile::tempdir().unwrap();
    let s = State { phase: Phase::Implement, refs: Default::default(), last_clean_check: None };
    let hash = format!("fnv:{:016x}", veneer::laws::fnv64(&serde_json::to_vec(&s).unwrap()));
    let future = FutureOnDisk { version: 2, phase: s.phase, refs: s.refs, last_clean_check: None, hash };
    let body = toon_rust::to_string(&future).unwrap();
    std::fs::create_dir_all(dir.path().join(".veneer")).unwrap();
    std::fs::write(dir.path().join(".veneer/state.toon"), body).unwrap();

    let err = load(&veneer::home::Layout::local(dir.path())).expect_err("a version this binary doesn't understand must not silently load");
    assert!(
        err.message.contains("unsupported wire version 2"),
        "must name the real problem, not a generic hash mismatch: {}",
        err.message
    );
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn state_store_load_roundtrips(
        phase_idx in 0usize..4,
        key in "[a-zA-Z0-9_./-]{1,12}",
        val in any::<String>(),
        witness in proptest::option::of(any::<u64>()),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let phase = [Phase::Plan, Phase::Implement, Phase::Verify, Phase::Ship][phase_idx];
        let mut refs = std::collections::BTreeMap::new();
        refs.insert(key, val);
        let s = veneer::state::State { phase, refs, last_clean_check: witness };
        veneer::state::store(&veneer::home::Layout::local(dir.path()), &s).unwrap();
        prop_assert_eq!(load(&veneer::home::Layout::local(dir.path())).unwrap(), s);
    }
}
