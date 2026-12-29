use super::*;
use serde_json::json;
use tempfile::{TempDir, tempdir};
#[derive(Default)]
struct TestProvider {
    data: BTreeMap<(String, String), ObservedValue>,
    fail: String,
    fail_error: String,
    denied: String,
    vanish: String,
    writes: Vec<String>,
    after_write: Option<(&'static str, &'static str, Value)>,
}
impl TestProvider {
    fn set(&mut self, id: &str, target: &str, value: Value) {
        let raw = if id == "audio.volume" {
            domain::raw_scalar_value(value.as_f64().unwrap() / 100.)
        } else {
            value.clone()
        };
        self.data.insert(
            (id.into(), target.into()),
            ObservedValue {
                id: id.into(),
                target: target.into(),
                value,
                raw,
                time: 1,
            },
        );
    }
    fn draft(&mut self, id: &str, target: &str, value: Value) -> DraftChange {
        DraftChange {
            before: self.read(id, target).unwrap(),
            value,
        }
    }
}
impl SettingsProvider for TestProvider {
    fn validate(&mut self, id: &str, _: &str, value: &Value) -> Result<(), String> {
        if self.denied == id {
            return Err("3: Managed by your organization.".into());
        }
        validate_write(id, value)
    }
    fn read(&mut self, id: &str, target: &str) -> Result<ObservedValue, String> {
        self.data
            .get(&(id.into(), target.into()))
            .cloned()
            .ok_or("3: Output disconnected.".into())
    }
    fn write(&mut self, id: &str, target: &str, value: &Value) -> Result<(), String> {
        self.writes.push(id.into());
        if self.fail == id {
            return Err(if self.fail_error.is_empty() {
                "Denied".into()
            } else {
                self.fail_error.clone()
            });
        }
        if self.vanish == id {
            self.data.remove(&(id.into(), target.into()));
            return Ok(());
        }
        self.set(id, target, domain::display_value(id, value));
        if id == "audio.volume" && domain::raw_scalar(value).is_some() {
            self.data.get_mut(&(id.into(), target.into())).unwrap().raw =
                domain::normalize_value(id, value)
        }
        if let Some((id, target, value)) = self.after_write.take() {
            self.set(id, target, value)
        }
        Ok(())
    }
}
fn setup() -> (Engine, TestProvider, TempDir) {
    let temp = tempdir().unwrap();
    let engine = Engine::open_at(temp.path()).unwrap();
    let mut p = TestProvider::default();
    p.set("mouse.speed", "user", json!(10));
    p.set("mouse.lines", "user", json!({"mode":"lines","count":3}));
    p.set("audio.volume", "A", json!(62));
    p.set("audio.volume", "B", json!(88));
    p.set("audio.mute", "A", json!(false));
    (engine, p, temp)
}
fn presentation(p: &mut TestProvider) -> [DraftChange; 3] {
    [
        p.draft("audio.volume", "A", json!(32)),
        p.draft("mouse.speed", "user", json!(7)),
        p.draft("mouse.lines", "user", json!({"mode":"lines","count":2})),
    ]
}
fn apply(e: &mut Engine, p: &mut TestProvider, v: &[DraftChange]) -> Run {
    e.apply(p, v, "test", Some("Presentation"), None, false)
        .unwrap()
}

#[test]
fn presentation_62_32_42_and_repeated_undo() {
    let (mut e, mut p, dir) = setup();
    let changes = presentation(&mut p);
    let run = apply(&mut e, &mut p, &changes);
    assert_eq!(run.status, "verified");
    assert_eq!(p.read("audio.volume", "A").unwrap().value, 32);
    assert_eq!(p.read("mouse.speed", "user").unwrap().value, 7);
    p.set("audio.volume", "A", json!(42));
    // Reopen the database. Undo must work with new observation timestamps.
    drop(e);
    let mut e = Engine::open_at(dir.path()).unwrap();
    let (undo, reasons) = e.undo_plan(&mut p, &run.id).unwrap();
    assert_eq!(undo.len(), 2);
    assert_eq!(reasons.len(), 1);
    assert!(reasons[0].contains("42%"));
    let undo_run = e
        .apply(&mut p, &undo, "undo", None, Some(&run.id), false)
        .unwrap();
    assert_eq!(undo_run.items.len(), 2);
    assert_eq!(undo_run.status, "verified");
    assert_eq!(p.read("audio.volume", "A").unwrap().value, 42);
    assert_eq!(p.read("mouse.speed", "user").unwrap().value, 10);
    assert_eq!(p.read("mouse.lines", "user").unwrap().value["count"], 3);
    assert!(e.undo_plan(&mut p, &run.id).unwrap().0.is_empty());
    assert!(
        e.apply(&mut p, &undo, "undo", None, Some(&run.id), false)
            .is_err()
    );
    assert_eq!(e.history().unwrap().len(), 2);
}

#[test]
fn preflight_refuses_missing_output_policy_or_conflict_without_partial_changes() {
    let (mut e, mut p, _dir) = setup();
    let changes = presentation(&mut p);
    p.denied = "mouse.speed".into();
    assert!(
        e.apply(&mut p, &changes, "cli", None, None, false)
            .unwrap_err()
            .starts_with("3:")
    );
    p.denied.clear();
    p.set("mouse.speed", "user", json!(12));
    assert!(
        e.apply(&mut p, &changes, "cli", None, None, false)
            .unwrap_err()
            .starts_with("4:")
    );
    p.set("mouse.speed", "user", json!(10));
    p.data.remove(&("audio.volume".into(), "A".into()));
    assert!(e.apply(&mut p, &changes, "cli", None, None, false).is_err());
    assert!(p.writes.is_empty());
    assert_eq!(p.read("audio.volume", "B").unwrap().value, 88);
    assert!(e.history().unwrap().is_empty());
}

#[test]
fn partial_stop_and_unknown_results_are_never_retried() {
    let (mut e, mut p, _dir) = setup();
    let changes = presentation(&mut p);
    p.fail = "mouse.lines".into();
    let run = apply(&mut e, &mut p, &changes);
    assert_eq!(run.status, "partial");
    assert_eq!(
        run.items
            .iter()
            .map(|x| x.status.as_str())
            .collect::<Vec<_>>(),
        ["verified", "failed", "skipped"]
    );
    assert_eq!(e.undo_plan(&mut p, &run.id).unwrap().0.len(), 1);
    p.vanish = "mouse.speed".into();
    let run = apply(&mut e, &mut p, &changes[1..2]);
    assert_eq!(run.status, "uncertain");
    assert_eq!(p.writes, ["audio.volume", "mouse.lines", "mouse.speed"]);
    assert!(e.undo_plan(&mut p, &run.id).unwrap().0.is_empty());
}

#[test]
fn raw_volume_conflicts_and_unmute_order() {
    let (mut e, mut p, _dir) = setup();
    let mut changes = vec![
        p.draft("audio.volume", "A", json!(32)),
        p.draft("audio.mute", "A", json!(true)),
    ];
    let run = apply(&mut e, &mut p, &changes);
    assert_eq!(p.writes, ["audio.mute", "audio.volume"]);
    p.data
        .get_mut(&("audio.volume".into(), "A".into()))
        .unwrap()
        .raw = domain::raw_scalar_value(0.321);
    let (undo, reasons) = e.undo_plan(&mut p, &run.id).unwrap();
    assert_eq!(undo.len(), 1);
    assert_eq!(reasons.len(), 1);
    changes = vec![
        p.draft("audio.mute", "A", json!(false)),
        p.draft("audio.volume", "A", json!(50)),
    ];
    assert!(
        e.apply(&mut p, &changes, "test", None, None, false)
            .unwrap_err()
            .starts_with("4:")
    );
    e.apply(&mut p, &changes, "test", None, None, true).unwrap();
    assert_eq!(
        p.writes,
        ["audio.mute", "audio.volume", "audio.volume", "audio.mute"]
    );
}

#[test]
fn raw_volume_undo_survives_reload() {
    let (mut e, mut p, dir) = setup();
    let exact = domain::raw_scalar_value(f64::from(0.623_103_4_f32));
    p.data
        .get_mut(&("audio.volume".into(), "A".into()))
        .unwrap()
        .raw = exact.clone();
    let changes = presentation(&mut p);
    let run = apply(&mut e, &mut p, &changes[..1]);
    drop(e);
    let mut e = Engine::open_at(dir.path()).unwrap();
    let (undo, _) = e.undo_plan(&mut p, &run.id).unwrap();
    assert_eq!(undo[0].value, exact);
    e.apply(&mut p, &undo, "undo", None, Some(&run.id), true)
        .unwrap();
    assert_eq!(p.read("audio.volume", "A").unwrap().raw, exact);
}

#[test]
fn later_history_blocks_earlier_until_resolved() {
    let (mut e, mut p, _dir) = setup();
    let speed = p.draft("mouse.speed", "user", json!(7));
    let first = apply(&mut e, &mut p, &[speed]);
    let speed = p.draft("mouse.speed", "user", json!(12));
    let second = apply(&mut e, &mut p, &[speed]);
    p.set("mouse.speed", "user", json!(7));
    assert!(e.undo_plan(&mut p, &first.id).unwrap().0.is_empty());
    p.set("mouse.speed", "user", json!(12));
    let (undo, _) = e.undo_plan(&mut p, &second.id).unwrap();
    e.apply(&mut p, &undo, "undo", None, Some(&second.id), false)
        .unwrap();
    assert_eq!(e.undo_plan(&mut p, &first.id).unwrap().0.len(), 1);
    p.set("mouse.speed", "user", json!(12));
    assert!(e.undo_plan(&mut p, &first.id).unwrap().0.is_empty());
}

#[test]
fn independent_changes_between_writes_are_preserved() {
    let (mut e, mut p, _dir) = setup();
    let changes = presentation(&mut p);
    p.after_write = Some(("mouse.speed", "user", json!(12)));
    let run = apply(&mut e, &mut p, &changes);
    assert_eq!(run.status, "partial");
    assert_eq!(p.read("mouse.speed", "user").unwrap().value, 12);
    assert!(!p.writes.iter().any(|id| id == "mouse.speed"));
}
#[test]
fn no_history_is_session_only_and_cross_process_lock_is_enforced() {
    let (mut e, mut p, dir) = setup();
    let changes = presentation(&mut p);
    let guard = e.store.lock().unwrap();
    let mut other = Engine::open_at(dir.path()).unwrap();
    assert!(
        other
            .apply(&mut p, &changes, "cli", None, None, false)
            .unwrap_err()
            .starts_with("4:")
    );
    assert!(p.writes.is_empty());
    drop(guard);
    e.set_retention(0).unwrap();
    let run = apply(&mut e, &mut p, &changes);
    assert!(other.history().unwrap().is_empty());
    assert!(e.store.history().unwrap().is_empty());
    assert_eq!(e.undo_plan(&mut p, &run.id).unwrap().0.len(), 3);
    other.clear_history().unwrap();
    assert!(e.history().unwrap().is_empty());
}

#[test]
fn recovery_never_replays_an_interrupted_change() {
    let (mut e, mut p, dir) = setup();
    let changes = presentation(&mut p);
    let mut run = apply(&mut e, &mut p, &changes);
    run.status = "pending".into();
    run.items[2].status = "pending".into();
    run.items[2].verified = None;
    let guard = e.store.lock().unwrap();
    e.store.record(&guard, &run, 30).unwrap();
    drop(guard);
    drop(e);
    let mut e = Engine::open_at(dir.path()).unwrap();
    let recovered = e.recover(&mut p).unwrap();
    // Two verified items plus one uncertain: uncertain dominates so the
    // unverified item is not hidden under "partial".
    assert_eq!(recovered[0].status, "uncertain");
    assert_eq!(recovered[0].items[2].status, "uncertain");
    assert_eq!(e.undo_plan(&mut p, &run.id).unwrap().0.len(), 2);
    assert!(e.recover(&mut p).unwrap().is_empty());
    assert_eq!(p.writes.len(), 3);
}

#[test]
fn retention_preserves_recent_and_clear_does_not_change_devices() {
    let (mut e, mut p, _dir) = setup();
    assert_eq!(e.retention().unwrap(), 30);
    e.set_retention(10).unwrap();
    for n in 1..=12 {
        let change = p.draft("mouse.speed", "user", json!(n));
        apply(&mut e, &mut p, &[change]);
    }
    assert_eq!(e.history().unwrap().len(), 10);
    let writes = p.writes.len();
    e.clear_data().unwrap();
    assert_eq!(e.retention().unwrap(), 30);
    assert!(e.history().unwrap().is_empty());
    assert_eq!(p.writes.len(), writes);
}

#[test]
fn clear_refuses_while_a_run_is_pending() {
    let (mut e, mut p, _dir) = setup();
    let changes = presentation(&mut p);
    let mut run = apply(&mut e, &mut p, &changes);
    run.status = "pending".into();
    run.items[2].status = "pending".into();
    run.items[2].verified = None;
    let guard = e.store.lock().unwrap();
    e.store.record(&guard, &run, 30).unwrap();
    drop(guard);
    e.put("key", &json!("keep")).unwrap();
    assert!(e.clear_history().unwrap_err().starts_with("4:"));
    assert!(e.clear_data().unwrap_err().starts_with("4:"));
    assert_eq!(e.history().unwrap()[0].status, "pending");
    assert_eq!(e.get("key").unwrap(), Some(json!("keep")));
    e.recover(&mut p).unwrap();
    e.clear_history().unwrap();
    assert!(e.history().unwrap().is_empty());
    let change = p.draft("mouse.speed", "user", json!(9));
    apply(&mut e, &mut p, &[change]);
    e.clear_data().unwrap();
    assert!(e.history().unwrap().is_empty());
    assert_eq!(e.get("key").unwrap(), None);
}

#[test]
fn clear_refuses_while_a_session_run_is_pending() {
    let (mut e, mut p, _dir) = setup();
    e.set_retention(0).unwrap();
    let changes = presentation(&mut p);
    apply(&mut e, &mut p, &changes);
    e.session[0].status = "pending".into();
    e.session[0].items[2].status = "pending".into();
    e.session[0].items[2].verified = None;
    assert!(e.clear_history().unwrap_err().starts_with("4:"));
    assert!(e.clear_data().unwrap_err().starts_with("4:"));
    assert_eq!(e.history().unwrap()[0].status, "pending");
    e.recover(&mut p).unwrap();
    e.clear_history().unwrap();
    assert!(e.history().unwrap().is_empty());
}

#[test]
fn change_and_session_history_caps() {
    let (mut engine, mut p, _temp) = setup();
    let change = p.draft("mouse.speed", "user", json!(7));
    let many = vec![change; domain::MAX_CHANGES + 1];
    assert!(
        engine
            .apply(&mut p, &many, "test", None, None, false)
            .unwrap_err()
            .starts_with("2:")
    );
    engine.set_retention(0).unwrap();
    let guard = engine.store.lock().unwrap();
    for i in 0..domain::MAX_SESSION_RUNS + 5 {
        let run = Run {
            id: format!("r{i}"),
            time: i as u64,
            source: "test".into(),
            profile: None,
            undo_of: None,
            items: Vec::new(),
            status: "failed".into(),
        };
        engine.record(&guard, &run, 0).unwrap();
    }
    drop(guard);
    assert_eq!(engine.history().unwrap().len(), domain::MAX_SESSION_RUNS);
}

#[test]
fn same_value_retention_clears_other_process_session() {
    let temp = tempdir().unwrap();
    let mut a = Engine::open_at(temp.path()).unwrap();
    let mut b = Engine::open_at(temp.path()).unwrap();
    a.set_retention(0).unwrap();
    b.refresh_epoch().unwrap();
    let guard = b.store.lock().unwrap();
    let run = Run {
        id: "session-only".into(),
        time: 1,
        source: "test".into(),
        profile: None,
        undo_of: None,
        items: Vec::new(),
        status: "failed".into(),
    };
    b.record(&guard, &run, 0).unwrap();
    drop(guard);
    assert_eq!(b.history().unwrap().len(), 1);
    a.set_retention(0).unwrap(); // same value: epoch must still move
    assert!(b.history().unwrap().is_empty());
}

#[test]
fn profile_and_rules_operations_are_all_or_nothing() {
    let temp = tempdir().unwrap();
    let mut e = Engine::open_at(temp.path()).unwrap();
    let profile = |name: &str| Profile {
        name: name.into(),
        settings: vec![domain::Setting {
            id: "mouse.speed".into(),
            target: "user".into(),
            value: json!(10),
        }],
    };
    e.save_profile(None, &profile("One")).unwrap();
    e.put(
        "automations",
        &json!([{"name":"r1","profile":"One","ac":true,"enabled":true}]),
    )
    .unwrap();
    // Rename carries the rule reference with it; no separate rules write.
    e.save_profile(Some("One"), &profile("Uno")).unwrap();
    assert_eq!(e.get("automations").unwrap().unwrap()[0]["profile"], "Uno");
    // Rule update/delete go through the atomic transform; a failed
    // transform leaves the stored rules untouched.
    e.update("automations", |current| {
        let mut rules = current.unwrap();
        rules[0]["enabled"] = json!(false);
        Ok(rules)
    })
    .unwrap();
    assert_eq!(e.get("automations").unwrap().unwrap()[0]["enabled"], false);
    let before = e.get("automations").unwrap();
    assert!(
        e.update("automations", |_| Err("2: Stale.".into()))
            .is_err()
    );
    assert_eq!(e.get("automations").unwrap(), before);
    // Corrupt rules block the delete and roll it back entirely.
    let corrupt = json!([
        {"name":"r1","profile":"Uno","ac":true,"enabled":true},
        {"name":"bad","profile":"Uno","ac":"yes","enabled":true}
    ]);
    e.put("automations", &corrupt).unwrap();
    assert!(e.delete_profile("Uno").is_err());
    assert_eq!(e.profiles().unwrap()[0].name, "Uno");
    assert_eq!(e.get("automations").unwrap(), Some(corrupt));
    // With readable rules the delete detaches them in the same operation.
    e.put(
        "automations",
        &json!([{"name":"r1","profile":"Uno","ac":true,"enabled":true}]),
    )
    .unwrap();
    e.delete_profile("Uno").unwrap();
    assert!(e.profiles().unwrap().is_empty());
    let rules = e.get("automations").unwrap().unwrap();
    assert_eq!(rules[0]["profile"], "");
    assert_eq!(rules[0]["enabled"], false);
}

#[test]
fn noops_are_validated_before_being_dropped() {
    let (mut e, mut p, _dir) = setup();
    // A valid no-op alone is still "nothing to apply", and a valid no-op
    // alongside a real change is dropped without being journaled.
    let noop = p.draft("mouse.speed", "user", json!(10));
    assert!(
        e.apply(&mut p, &[noop], "test", None, None, false)
            .unwrap_err()
            .starts_with("2:")
    );
    let change = p.draft("mouse.speed", "user", json!(7));
    // (Same setting twice would be a duplicate; use another setting.)
    let lines_noop = p.draft("mouse.lines", "user", json!({"mode":"lines","count":3}));
    let run = e
        .apply(&mut p, &[lines_noop, change], "test", None, None, false)
        .unwrap();
    assert_eq!(run.items.len(), 1);
    assert_eq!(p.writes, ["mouse.speed"]);
    // An unchanged but invalid value errors instead of vanishing: the
    // reading itself is outside the domain, so it cannot be restored.
    p.data.insert(
        ("mouse.chars".into(), "user".into()),
        ObservedValue {
            id: "mouse.chars".into(),
            target: "user".into(),
            value: json!(500),
            raw: json!(500),
            time: 1,
        },
    );
    let invalid_noop = p.draft("mouse.chars", "user", json!(500));
    assert!(invalid_noop.is_noop());
    assert!(
        e.apply(&mut p, &[invalid_noop], "test", None, None, false)
            .unwrap_err()
            .starts_with("2:")
    );
    // An unchanged value the provider denies (managed policy) errors too,
    // even when another change in the review is fine.
    p.set("mouse.speed", "user", json!(10));
    p.denied = "mouse.lines".into();
    let denied_noop = p.draft("mouse.lines", "user", json!({"mode":"lines","count":3}));
    let change = p.draft("mouse.speed", "user", json!(7));
    assert!(
        e.apply(&mut p, &[denied_noop, change], "test", None, None, false)
            .unwrap_err()
            .starts_with("3:")
    );
    assert_eq!(p.writes, ["mouse.speed"]);
    // An unmapped portable audio target is rejected even when unchanged.
    p.denied.clear();
    let portable_noop = DraftChange {
        before: ObservedValue {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(62),
            raw: domain::raw_scalar_value(0.62),
            time: 1,
        },
        value: json!(62),
    };
    assert!(portable_noop.is_noop());
    assert!(
        e.apply(&mut p, &[portable_noop], "test", None, None, false)
            .unwrap_err()
            .starts_with("4:")
    );
}

#[test]
fn full_volume_undo_restores_100_percent_not_1() {
    let (mut e, mut p, dir) = setup();
    p.set("audio.volume", "A", json!(100));
    assert_eq!(
        p.read("audio.volume", "A").unwrap().raw,
        domain::raw_scalar_value(1.0)
    );
    let change = p.draft("audio.volume", "A", json!(32));
    let run = apply(&mut e, &mut p, &[change]);
    assert_eq!(p.read("audio.volume", "A").unwrap().value, 32);
    // Reload from the journal: the undo value is the tagged raw scalar.
    drop(e);
    let mut e = Engine::open_at(dir.path()).unwrap();
    let (undo, reasons) = e.undo_plan(&mut p, &run.id).unwrap();
    assert!(reasons.is_empty(), "{reasons:?}");
    assert_eq!(undo[0].value, domain::raw_scalar_value(1.0));
    assert_eq!(
        domain::display_value("audio.volume", &undo[0].value),
        json!(100)
    );
    let undo_run = e
        .apply(&mut p, &undo, "undo", None, Some(&run.id), true)
        .unwrap();
    assert_eq!(undo_run.status, "verified");
    assert_eq!(undo_run.items[0].requested, domain::raw_scalar_value(1.0));
    assert_eq!(p.read("audio.volume", "A").unwrap().value, 100);
    assert_eq!(
        p.read("audio.volume", "A").unwrap().raw,
        domain::raw_scalar_value(1.0)
    );
}

#[test]
fn journaled_write_errors_are_redacted() {
    let (mut e, mut p, _dir) = setup();
    p.fail = "mouse.speed".into();
    p.fail_error = r"3: Write failed at C:\Users\Jane Doe\secret.txt password=hunter2".into();
    let change = p.draft("mouse.speed", "user", json!(7));
    let run = apply(&mut e, &mut p, &[change]);
    assert_eq!(run.status, "failed");
    assert_eq!(
        run.items[0].error.as_deref(),
        Some("3: Write failed at [redacted] password=[redacted]")
    );
    let stored = e.history().unwrap();
    assert_eq!(stored[0].items[0].error, run.items[0].error);
}
