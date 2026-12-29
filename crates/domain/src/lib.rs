//! Pure models and policies shared by desktop, console, and the platform adapter.
#![forbid(unsafe_code)]
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Domain-boundary size caps. Import already limits profile files to
/// 256 KiB; these keep every other entry point (GUI, CLI, stored rows)
/// inside the same order of magnitude instead of trusting callers.
pub const MAX_PROFILE_NAME_CHARS: usize = 120;
pub const MAX_PROFILE_SETTINGS: usize = 512;
pub const MAX_CHANGES: usize = 512;
pub const MAX_RUN_ITEMS: usize = 512;
pub const MAX_SESSION_RUNS: usize = 100;
pub const MAX_TARGET_CHARS: usize = 512;
pub const MAX_LABEL_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub id: String,
    pub target: String,
    pub value: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub settings: Vec<Setting>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedValue {
    pub id: String,
    pub target: String,
    pub value: Value,
    pub raw: Value,
    /// Observation time, milliseconds since the Unix epoch.
    pub time: u64,
}
impl ObservedValue {
    pub fn same_key(&self, other: &Self) -> bool {
        self.id == other.id && self.target == other.target
    }

    /// The timestamp is metadata. Never use rounded display values for conflict checks.
    pub fn unchanged(&self, other: &Self) -> bool {
        self.same_key(other) && self.raw == other.raw && self.value == other.value
    }
    pub fn check(&self, id: &str, target: &str) -> Result<(), String> {
        if self.id != id || self.target != target {
            return Err("4: The observed target changed. Refresh and review again.".into());
        }
        validate(id, &self.value)?;
        if id == "audio.volume" {
            let raw = self.raw.as_f64().filter(|v| (0.0..=1.0).contains(v));
            match raw {
                // Display percent must be the rounded raw scalar; a pair
                // that disagrees would undo to a different volume than shown.
                Some(raw) if self.value == json!((raw * 100.0).round() as u32) => {}
                Some(_) => return Err("3: Inconsistent audio reading.".into()),
                None => return Err("3: Missing raw audio reading.".into()),
            }
        } else if self.raw != self.value {
            return Err("3: Inconsistent setting reading.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftChange {
    pub before: ObservedValue,
    pub value: Value,
}
impl DraftChange {
    pub fn is_noop(&self) -> bool {
        if self.before.id == "audio.volume" && self.value.is_f64() {
            self.value == self.before.raw
        } else {
            self.value == self.before.value
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub time: u64,
    pub source: String,
    pub profile: Option<String>,
    pub undo_of: Option<String>,
    pub items: Vec<RunItem>,
    pub status: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunItem {
    pub before: ObservedValue,
    pub requested: Value,
    pub verified: Option<ObservedValue>,
    pub status: String,
    pub error: Option<String>,
}
impl Run {
    pub fn finish(&mut self) {
        let count = self
            .items
            .iter()
            .filter(|item| item.status == "verified")
            .count();
        self.status = if count > 0 && count == self.items.len() {
            "verified"
        } else if count > 0 {
            "partial"
        } else if self.items.iter().any(|i| i.status == "uncertain") {
            "uncertain"
        } else {
            "failed"
        }
        .into();
    }
}

/// Semantic invariants for a decoded run. Storage treats a failure as a
/// corrupt row to isolate, never as data to act on or overwrite blindly.
pub fn validate_run(run: &Run) -> Result<(), String> {
    let bad = |m: &str| Err(format!("Invalid history entry: {m}"));
    if run.id.is_empty() || run.id.chars().count() > MAX_LABEL_CHARS {
        return bad("missing id");
    }
    if run.source.chars().count() > MAX_LABEL_CHARS
        || run
            .profile
            .as_ref()
            .is_some_and(|p| p.chars().count() > MAX_PROFILE_NAME_CHARS)
        || run
            .undo_of
            .as_ref()
            .is_some_and(|u| u.is_empty() || u.chars().count() > MAX_LABEL_CHARS)
    {
        return bad("label too long");
    }
    if run.items.len() > MAX_RUN_ITEMS {
        return bad("too many items");
    }
    if !matches!(
        run.status.as_str(),
        "pending" | "verified" | "partial" | "uncertain" | "failed"
    ) {
        return bad("unknown status");
    }
    for item in &run.items {
        if !matches!(
            item.status.as_str(),
            "pending" | "verified" | "uncertain" | "failed" | "skipped"
        ) {
            return bad("unknown item status");
        }
        item.before
            .check(&item.before.id, &item.before.target)
            .map_err(|_| "Invalid history entry: bad reading".to_string())?;
        validate_target(&item.before.id, &item.before.target, false)
            .map_err(|_| "Invalid history entry: bad target".to_string())?;
        validate_write(&item.before.id, &item.requested)
            .map_err(|_| "Invalid history entry: bad requested value".to_string())?;
        if let Some(v) = &item.verified {
            v.check(&item.before.id, &item.before.target)
                .map_err(|_| "Invalid history entry: bad verified reading".to_string())?;
        }
        if item.status == "verified" && item.verified.is_none() {
            return bad("verified without a reading");
        }
        if item
            .error
            .as_ref()
            .is_some_and(|e| e.chars().count() > 4096)
        {
            return bad("error too long");
        }
    }
    // Run status must agree with item statuses, except pending (journal
    // written before outcomes exist) which may hold any prefix state.
    if run.status != "pending" {
        let mut probe = run.clone();
        probe.finish();
        if probe.status != run.status {
            return bad("status does not match items");
        }
        if run.items.iter().any(|i| i.status == "pending") {
            return bad("finished run with pending item");
        }
    }
    Ok(())
}

pub trait SettingsProvider {
    fn read(&mut self, id: &str, target: &str) -> Result<ObservedValue, String>;
    fn write(&mut self, id: &str, target: &str, value: &Value) -> Result<(), String>;
    fn validate(&mut self, id: &str, _target: &str, value: &Value) -> Result<(), String> {
        validate_write(id, value)
    }
    /// Providers may use documented device-specific quantization for volume.
    fn verified(&mut self, observed: &ObservedValue, requested: &Value) -> bool {
        observed.value == *requested
            || (observed.id == "audio.volume" && requested.is_f64() && observed.raw == *requested)
    }
}

/// Editable numeric intervals, including both endpoints. New desktop controls use
/// intentionally conservative ranges. A custom value outside them is rejected at
/// read time to avoid overwriting a setting that we could not later restore.
pub fn numeric_bounds(id: &str) -> Option<(u32, u32)> {
    Some(match id {
        "mouse.speed" => (1, 20),
        "mouse.chars" => (0, u32::MAX),
        "keyboard.delay" => (0, 3),
        "keyboard.rate" => (0, 31),
        "audio.volume" => (0, 100),
        "mouse.hoverTime" => (10, 5000),
        "mouse.hoverWidth" => (1, 128),
        "mouse.hoverHeight" => (1, 128),
        "accessibility.focusWidth" => (1, 20),
        "accessibility.focusHeight" => (1, 20),
        "accessibility.messageDuration" => (5, 300),
        "effects.menuDelay" => (0, 5000),
        "accessibility.caretWidth" => (1, 20),
        _ => return None,
    })
}

/// Settings whose only valid values are booleans. This is the single list
/// behind validation and every surface that advertises an input kind, so a
/// setting is never offered as a switch unless it validates as one.
pub fn is_boolean(id: &str) -> bool {
    matches!(
        id,
        "audio.mute"
            | "mouse.hideTyping"
            | "mouse.locate"
            | "keyboard.cues"
            | "mouse.snap"
            | "mouse.clickLock"
            | "mouse.shadow"
            | "keyboard.preference"
            | "accessibility.animations"
            | "accessibility.showSounds"
            | "effects.comboAnimation"
            | "effects.smoothLists"
            | "effects.menuAnimation"
            | "effects.menuFade"
            | "effects.selectionFade"
            | "effects.tooltipAnimation"
            | "effects.tooltipFade"
            | "effects.dropShadow"
            | "system.beep"
            | "display.smoothing"
            | "system.arrange"
            | "system.dock"
            | "system.dragRestore"
            | "system.snapSize"
            | "system.dragContent"
    )
}

/// Portable volumes are integral percentages. Floating point scalars are confined to undo.
pub fn validate(id: &str, value: &Value) -> Result<(), String> {
    let good = match id {
        "mouse.lines" => {
            value
                .as_object()
                .is_some_and(|map| match map.get("mode").and_then(Value::as_str) {
                    Some("page") => map.len() == 1,
                    Some("lines") => {
                        map.len() == 2
                            && map
                                .get("count")
                                .and_then(Value::as_u64)
                                .is_some_and(|v| v < u32::MAX as u64)
                    }
                    _ => false,
                })
        }
        _ if is_boolean(id) => value.is_boolean(),
        _ => {
            let (lo, hi) = numeric_bounds(id).ok_or("2: Unknown setting.")?;
            value
                .as_u64()
                .is_some_and(|n| (u64::from(lo)..=u64::from(hi)).contains(&n))
        }
    };
    if good {
        Ok(())
    } else {
        Err(format!("2: Invalid value for {id}."))
    }
}

pub fn validate_write(id: &str, value: &Value) -> Result<(), String> {
    if id == "audio.volume"
        && value.is_f64()
        && value.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x))
    {
        return Ok(());
    }
    validate(id, value)
}

pub fn display_value(id: &str, value: &Value) -> Value {
    if id == "audio.volume" && value.is_f64() {
        json!((value.as_f64().unwrap_or_default() * 100.0).round() as u32)
    } else {
        value.clone()
    }
}

pub fn needs_confirmation(change: &DraftChange) -> bool {
    match change.before.id.as_str() {
        "audio.mute" => change.value == false && change.before.value != false,
        "audio.volume" => change.value.as_f64().is_some_and(|x| {
            let scalar = if change.value.is_f64() { x } else { x / 100.0 };
            scalar > change.before.raw.as_f64().unwrap_or_default()
        }),
        _ => false,
    }
}

/// Sort key ensures mute, then volume, then unmute on every endpoint.
pub fn order(change: &DraftChange) -> (u8, &str, &str) {
    let priority = match change.before.id.as_str() {
        "audio.mute" if change.value == true => 0,
        "audio.volume" => 1,
        "audio.mute" => 3,
        _ => 2,
    };
    (priority, &change.before.id, &change.before.target)
}

pub fn normalize(name: &str) -> String {
    name.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ك' => 'ک',
            'ي' | 'ى' => 'ی',
            '\u{200c}' | '\u{200d}' => ' ',
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            _ => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_portable(target: &str) -> bool {
    target
        .strip_prefix("output:")
        .is_some_and(|s| s.parse::<u32>().is_ok_and(|n| n > 0 && n.to_string() == s))
}

pub fn validate_target(id: &str, target: &str, portable_only: bool) -> Result<(), String> {
    if target.chars().count() > MAX_TARGET_CHARS {
        return Err("2: Invalid setting target.".into());
    }
    if id.starts_with("audio.") {
        if is_portable(target)
            || (!portable_only
                && !target.trim().is_empty()
                && target != "user"
                && !target.starts_with("output:")
                && !target.chars().any(char::is_control))
        {
            return Ok(());
        }
    } else if target == "user" {
        return Ok(());
    }
    Err("2: Invalid setting target.".into())
}

pub fn validate_profile(profile: &Profile, portable_only: bool) -> Result<(), String> {
    if profile.name.chars().any(char::is_control)
        || normalize(&profile.name).is_empty()
        || profile.name.chars().count() > MAX_PROFILE_NAME_CHARS
    {
        return Err("2: Enter a valid profile name.".into());
    }
    if profile.settings.len() > MAX_PROFILE_SETTINGS {
        return Err("2: Profile has too many settings.".into());
    }
    let mut keys = BTreeSet::new();
    for setting in &profile.settings {
        validate(&setting.id, &setting.value)?;
        validate_target(&setting.id, &setting.target, portable_only)?;
        if !keys.insert((&setting.id, &setting.target)) {
            return Err("2: Duplicate setting and target.".into());
        }
    }
    Ok(())
}

/// Preserve the original baseline even when a profile replaces a proposed value.
pub fn merge_drafts(
    current: &[DraftChange],
    additions: &[DraftChange],
    use_new: bool,
) -> Vec<DraftChange> {
    let mut result = current.to_vec();
    for add in additions {
        if let Some(i) = result.iter().position(|x| x.before.same_key(&add.before)) {
            if !use_new {
                continue;
            }
            result[i].value = add.value.clone();
            if result[i].is_noop() {
                result.remove(i);
            }
        } else if !add.is_noop() {
            result.push(add.clone());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_domains_and_special_scroll_values() {
        for (id, lo, hi) in [
            ("mouse.hoverTime", 10, 5000),
            ("mouse.hoverWidth", 1, 128),
            ("mouse.hoverHeight", 1, 128),
            ("accessibility.focusWidth", 1, 20),
            ("accessibility.focusHeight", 1, 20),
            ("accessibility.messageDuration", 5, 300),
            ("effects.menuDelay", 0, 5000),
            ("accessibility.caretWidth", 1, 20),
            ("mouse.speed", 1, 20),
            ("keyboard.delay", 0, 3),
            ("keyboard.rate", 0, 31),
            ("audio.volume", 0, 100),
            ("mouse.chars", 0, u32::MAX as i64),
        ] {
            for n in [lo, hi] {
                assert!(validate(id, &json!(n)).is_ok())
            }
            for n in [
                json!(lo - 1),
                json!(hi + 1),
                json!(0.0),
                json!(false),
                json!("3"),
            ] {
                assert!(validate(id, &n).is_err())
            }
        }
        for id in [
            "mouse.snap",
            "mouse.clickLock",
            "mouse.shadow",
            "keyboard.preference",
            "accessibility.animations",
            "accessibility.showSounds",
            "effects.comboAnimation",
            "effects.smoothLists",
            "effects.menuAnimation",
            "effects.menuFade",
            "effects.selectionFade",
            "effects.tooltipAnimation",
            "effects.tooltipFade",
            "effects.dropShadow",
            "system.beep",
            "display.smoothing",
            "system.arrange",
            "system.dock",
            "system.dragRestore",
            "system.snapSize",
            "system.dragContent",
            "keyboard.cues",
            "mouse.locate",
            "mouse.hideTyping",
            "audio.mute",
        ] {
            assert!(is_boolean(id), "{id}");
            assert!(validate(id, &json!(true)).is_ok());
            assert!(validate(id, &json!(0)).is_err());
        }
        for id in ["mouse.lines", "mouse.speed", "audio.volume", "unknown"] {
            assert!(!is_boolean(id), "{id}");
        }
        for value in [
            json!({"mode":"lines","count":0}),
            json!({"mode":"lines","count":4294967294u32}),
            json!({"mode":"page"}),
        ] {
            assert!(validate("mouse.lines", &value).is_ok())
        }
        for value in [
            json!({"mode":"lines","count":4294967295u32}),
            json!({"mode":"page","count":0}),
            json!({"mode":"lines","count":-1}),
            json!({"mode":"lines","count":5,"exec":"bad"}),
        ] {
            assert!(validate("mouse.lines", &value).is_err())
        }
        assert!(validate_write("audio.volume", &json!(0.5)).is_ok());
        assert!(validate("audio.volume", &json!(0.5)).is_err());
        assert!(validate_write("audio.volume", &json!(1.3)).is_err());
    }
    #[test]
    fn normalized_names_and_target_ids() {
        assert_eq!(normalize("  كي‌برد   ١۲3 "), normalize("کی برد 123"));
        assert_eq!(normalize(" PRESENTATION "), "presentation");
        for bad in [
            "output:0",
            "output:01",
            "output:+1",
            "output:A",
            "user",
            "C:/",
        ] {
            assert!(!is_portable(bad))
        }
        assert!(is_portable("output:12"));
    }
    #[test]
    fn audio_raw_and_display_must_agree() {
        let mut obs = ObservedValue {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(50),
            raw: json!(0.5),
            time: 1,
        };
        assert!(obs.check("audio.volume", "output:1").is_ok());
        obs.value = json!(51);
        assert!(obs.check("audio.volume", "output:1").is_err());
        obs.value = json!(50);
        obs.raw = json!(0.504);
        assert!(obs.check("audio.volume", "output:1").is_ok());
        obs.raw = json!(0.506);
        assert!(obs.check("audio.volume", "output:1").is_err());
    }
    #[test]
    fn profile_caps_are_enforced() {
        let mut profile = Profile {
            name: "x".repeat(MAX_PROFILE_NAME_CHARS + 1),
            settings: Vec::new(),
        };
        assert!(validate_profile(&profile, false).is_err());
        profile.name = "ok".into();
        profile.settings = (0..=MAX_PROFILE_SETTINGS)
            .map(|i| Setting {
                id: "audio.volume".into(),
                target: format!("output:{}", i + 1),
                value: json!(1),
            })
            .collect();
        assert!(validate_profile(&profile, false).is_err());
        profile.settings.truncate(MAX_PROFILE_SETTINGS);
        assert!(validate_profile(&profile, false).is_ok());
    }
    #[test]
    fn run_semantics_are_validated() {
        let item = RunItem {
            before: ObservedValue {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(10),
                raw: json!(10),
                time: 1,
            },
            requested: json!(7),
            verified: None,
            status: "verified".into(),
            error: None,
        };
        let mut run = Run {
            id: "r1".into(),
            time: 1,
            source: "test".into(),
            profile: None,
            undo_of: None,
            items: vec![item],
            status: "verified".into(),
        };
        assert!(validate_run(&run).is_err()); // verified without reading
        run.items[0].verified = Some(ObservedValue {
            value: json!(7),
            raw: json!(7),
            ..run.items[0].before.clone()
        });
        assert!(validate_run(&run).is_ok());
        run.status = "failed".into();
        assert!(validate_run(&run).is_err()); // status/items mismatch
        run.status = "bogus".into();
        assert!(validate_run(&run).is_err());
    }
    #[test]
    fn merge_keeps_baseline_and_removes_noop() {
        let before = ObservedValue {
            id: "mouse.speed".into(),
            target: "user".into(),
            value: json!(10),
            raw: json!(10),
            time: 1,
        };
        let current = [DraftChange {
            before: before.clone(),
            value: json!(7),
        }];
        let mut next = DraftChange {
            before,
            value: json!(4),
        };
        next.before.time = 3;
        assert_eq!(merge_drafts(&current, &[next.clone()], false), current);
        let merged = merge_drafts(&current, &[next.clone()], true);
        assert_eq!(merged[0].before.time, 1);
        assert_eq!(merged[0].value, 4);
        next.value = json!(10);
        assert!(merge_drafts(&current, &[next], true).is_empty());
    }
}
