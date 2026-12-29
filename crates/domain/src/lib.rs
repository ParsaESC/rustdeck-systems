//! Pure models and policies shared by desktop, console, and the platform adapter.
#![forbid(unsafe_code)]
use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeStruct};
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

/// Explicit raw audio scalar. A bare JSON number cannot distinguish a raw
/// scalar of 1.0 (100%) from a display value of 1 (1%) once any JSON layer
/// that has a single number type (for example a JS bridge) rewrites `1.0`
/// as `1`, so the raw form is always tagged: `{"rawScalar":1.0}`. The tag
/// survives such round-trips, and the inner number is read numerically, so
/// `{"rawScalar":1}` still means 100%. Bare floats are accepted on decode
/// only as the legacy (pre-tag) spelling and are canonicalized to the tag
/// before anything is stored or journaled again. Portable profiles never
/// carry raw scalars; they keep integral percentages.
const RAW_SCALAR_KEY: &str = "rawScalar";

pub fn raw_scalar_value(scalar: f64) -> Value {
    json!({ RAW_SCALAR_KEY: scalar })
}

/// The raw scalar a value denotes, if it is in raw form (tagged, or a
/// legacy bare float). A bare integer is a display percentage, never raw.
pub fn raw_scalar(value: &Value) -> Option<f64> {
    let scalar = match value {
        Value::Object(map) if map.len() == 1 => map.get(RAW_SCALAR_KEY)?.as_f64()?,
        Value::Number(n) if n.is_f64() => n.as_f64()?,
        _ => return None,
    };
    (0.0..=1.0).contains(&scalar).then_some(scalar)
}

/// Scalar in an `ObservedValue::raw` field. That field is raw by
/// definition, so a legacy bare integer 0 or 1 there can only be a scalar
/// whose `.0` was stripped in transit; it is read as 0% or 100% and then
/// canonicalized, never as a display percentage.
fn raw_field_scalar(value: &Value) -> Option<f64> {
    raw_scalar(value).or_else(|| value.as_u64().filter(|n| *n <= 1).map(|n| n as f64))
}

/// The 0.0..=1.0 scalar any accepted audio volume value denotes: raw form
/// as itself, an integral percentage divided by 100. Platform adapters
/// must resolve writes through this instead of testing `is_f64()`.
pub fn volume_scalar(value: &Value) -> Option<f64> {
    raw_scalar(value).or_else(|| {
        value
            .as_u64()
            .filter(|n| *n <= 100)
            .map(|n| n as f64 / 100.0)
    })
}

/// Canonical spelling of a setting value: raw audio becomes the tagged
/// form; everything else (including display percentages) is unchanged.
pub fn normalize_value(id: &str, value: &Value) -> Value {
    if id == "audio.volume"
        && let Some(scalar) = raw_scalar(value)
    {
        return raw_scalar_value(scalar);
    }
    value.clone()
}

fn normalize_raw_field(id: &str, value: &Value) -> Value {
    if id == "audio.volume"
        && let Some(scalar) = raw_field_scalar(value)
    {
        return raw_scalar_value(scalar);
    }
    value.clone()
}

/// Semantic equality: `{"rawScalar":1}`, `{"rawScalar":1.0}` and a legacy
/// bare `1.0` are the same raw value, and none of them equals `1` (1%).
pub fn values_equal(id: &str, a: &Value, b: &Value) -> bool {
    normalize_value(id, a) == normalize_value(id, b)
}

#[derive(Debug, Clone, PartialEq)]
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

    /// Canonicalize a legacy raw spelling to the tagged form in place.
    pub fn normalize_raw(&mut self) {
        self.raw = normalize_raw_field(&self.id, &self.raw);
    }

    /// The timestamp is metadata. Never use rounded display values for conflict checks.
    pub fn unchanged(&self, other: &Self) -> bool {
        self.same_key(other)
            && normalize_raw_field(&self.id, &self.raw)
                == normalize_raw_field(&other.id, &other.raw)
            && self.value == other.value
    }
    pub fn check(&self, id: &str, target: &str) -> Result<(), String> {
        if self.id != id || self.target != target {
            return Err("4: The observed target changed. Refresh and review again.".into());
        }
        validate(id, &self.value)?;
        if id == "audio.volume" {
            match raw_field_scalar(&self.raw) {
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
impl Serialize for ObservedValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("ObservedValue", 5)?;
        state.serialize_field("id", &self.id)?;
        state.serialize_field("target", &self.target)?;
        state.serialize_field("value", &self.value)?;
        // Always emit the tagged raw form, even if a provider handed us a
        // legacy bare float in memory.
        state.serialize_field("raw", &normalize_raw_field(&self.id, &self.raw))?;
        state.serialize_field("time", &self.time)?;
        state.end()
    }
}
impl<'de> Deserialize<'de> for ObservedValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Shadow {
            id: String,
            target: String,
            value: Value,
            raw: Value,
            time: u64,
        }
        let shadow = Shadow::deserialize(deserializer)?;
        let mut observed = Self {
            id: shadow.id,
            target: shadow.target,
            value: shadow.value,
            raw: shadow.raw,
            time: shadow.time,
        };
        // Backward-compatible decode of pre-tag history.
        observed.normalize_raw();
        Ok(observed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftChange {
    pub before: ObservedValue,
    pub value: Value,
}
impl DraftChange {
    pub fn normalize_raw(&mut self) {
        self.before.normalize_raw();
        self.value = normalize_value(&self.before.id, &self.value);
    }
    pub fn is_noop(&self) -> bool {
        if self.before.id == "audio.volume"
            && let Some(scalar) = raw_scalar(&self.value)
        {
            raw_field_scalar(&self.before.raw) == Some(scalar)
        } else {
            self.value == self.before.value
        }
    }
}
impl Serialize for DraftChange {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("DraftChange", 2)?;
        state.serialize_field("before", &self.before)?;
        state.serialize_field("value", &normalize_value(&self.before.id, &self.value))?;
        state.end()
    }
}
impl<'de> Deserialize<'de> for DraftChange {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Shadow {
            before: ObservedValue,
            value: Value,
        }
        let shadow = Shadow::deserialize(deserializer)?;
        let mut change = Self {
            before: shadow.before,
            value: shadow.value,
        };
        change.normalize_raw();
        Ok(change)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub id: String,
    pub time: u64,
    pub source: String,
    pub profile: Option<String>,
    pub undo_of: Option<String>,
    pub items: Vec<RunItem>,
    pub status: String,
}
#[derive(Debug, Clone, PartialEq)]
pub struct RunItem {
    pub before: ObservedValue,
    pub requested: Value,
    pub verified: Option<ObservedValue>,
    pub status: String,
    pub error: Option<String>,
}
impl RunItem {
    pub fn normalize_raw(&mut self) {
        self.before.normalize_raw();
        self.requested = normalize_value(&self.before.id, &self.requested);
        if let Some(verified) = &mut self.verified {
            verified.normalize_raw();
        }
    }
}
impl Serialize for RunItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("RunItem", 5)?;
        state.serialize_field("before", &self.before)?;
        state.serialize_field(
            "requested",
            &normalize_value(&self.before.id, &self.requested),
        )?;
        state.serialize_field("verified", &self.verified)?;
        state.serialize_field("status", &self.status)?;
        state.serialize_field("error", &self.error)?;
        state.end()
    }
}
impl<'de> Deserialize<'de> for RunItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Shadow {
            before: ObservedValue,
            requested: Value,
            verified: Option<ObservedValue>,
            status: String,
            error: Option<String>,
        }
        let shadow = Shadow::deserialize(deserializer)?;
        let mut item = Self {
            before: shadow.before,
            requested: shadow.requested,
            verified: shadow.verified,
            status: shadow.status,
            error: shadow.error,
        };
        // Backward-compatible decode of pre-tag history: a legacy bare
        // float request was a raw scalar, never a percentage.
        item.normalize_raw();
        Ok(item)
    }
}
impl Serialize for Run {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("Run", 7)?;
        state.serialize_field("id", &self.id)?;
        state.serialize_field("time", &self.time)?;
        state.serialize_field("source", &self.source)?;
        state.serialize_field("profile", &self.profile)?;
        state.serialize_field("undo_of", &self.undo_of)?;
        state.serialize_field("items", &self.items)?;
        state.serialize_field("status", &self.status)?;
        state.end()
    }
}
impl<'de> Deserialize<'de> for Run {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Shadow {
            id: String,
            time: u64,
            source: String,
            profile: Option<String>,
            undo_of: Option<String>,
            items: Vec<RunItem>,
            status: String,
        }
        let shadow = Shadow::deserialize(deserializer)?;
        let mut run = Self {
            id: shadow.id,
            time: shadow.time,
            source: shadow.source,
            profile: shadow.profile,
            undo_of: shadow.undo_of,
            items: shadow.items,
            status: shadow.status,
        };
        // Legacy rows recorded a verified-plus-uncertain run as "partial",
        // hiding the unverified item. Migrate that one spelling on decode;
        // other status/item disagreements stay corrupt for validate_run.
        if run.status == "partial" && run.items.iter().any(|i| i.status == "uncertain") {
            run.status = "uncertain".into();
        }
        Ok(run)
    }
}
impl Run {
    pub fn normalize_raw(&mut self) {
        for item in &mut self.items {
            item.normalize_raw();
        }
    }
    /// Uncertain dominates: a run with any unverified item is "uncertain"
    /// even when other items verified, so the outcome that needs review
    /// is never hidden under "partial". (The CLI maps "uncertain" to
    /// exit code 5, as it did for "partial".)
    pub fn finish(&mut self) {
        let count = self
            .items
            .iter()
            .filter(|item| item.status == "verified")
            .count();
        self.status = if self.items.iter().any(|i| i.status == "uncertain") {
            "uncertain"
        } else if count > 0 && count == self.items.len() {
            "verified"
        } else if count > 0 {
            "partial"
        } else {
            "failed"
        }
        .into();
    }
}

/// Semantic invariants for a decoded run. Storage treats a failure as a
/// corrupt row to isolate, never as data to act on or overwrite blindly.
pub fn validate_run(run: &Run) -> Result<(), String> {
    let bad = |m: &str| Err(format!("2: Invalid history entry: {m}"));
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
            .map_err(|_| "2: Invalid history entry: bad reading".to_string())?;
        validate_target(&item.before.id, &item.before.target, false)
            .map_err(|_| "2: Invalid history entry: bad target".to_string())?;
        validate_write(&item.before.id, &item.requested)
            .map_err(|_| "2: Invalid history entry: bad requested value".to_string())?;
        if let Some(v) = &item.verified {
            v.check(&item.before.id, &item.before.target)
                .map_err(|_| "2: Invalid history entry: bad verified reading".to_string())?;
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
        // Legacy spelling: verified-plus-uncertain was recorded as
        // "partial". Decode migrates it to "uncertain"; an in-memory run
        // still carrying the old spelling is valid history, not corrupt.
        let legacy_partial = run.status == "partial" && probe.status == "uncertain";
        if probe.status != run.status && !legacy_partial {
            return bad("status does not match items");
        }
        if run.items.iter().any(|i| i.status == "pending") {
            return bad("finished run with pending item");
        }
    }
    Ok(())
}

/// Platform adapter boundary. Reads may return a legacy bare-float raw
/// scalar; it is canonicalized to the tagged form by the caller. Writes
/// and verification currently receive that same legacy spelling from the
/// application layer (exact in-process); adapters should resolve values
/// through `volume_scalar`/`raw_scalar` rather than testing `is_f64()`,
/// which also accepts the tagged form.
pub trait SettingsProvider {
    fn read(&mut self, id: &str, target: &str) -> Result<ObservedValue, String>;
    fn write(&mut self, id: &str, target: &str, value: &Value) -> Result<(), String>;
    fn validate(&mut self, id: &str, _target: &str, value: &Value) -> Result<(), String> {
        validate_write(id, value)
    }
    /// Providers may use documented device-specific quantization for volume.
    fn verified(&mut self, observed: &ObservedValue, requested: &Value) -> bool {
        observed.value == *requested
            || (observed.id == "audio.volume"
                && raw_scalar(requested).is_some()
                && raw_field_scalar(&observed.raw) == raw_scalar(requested))
    }
}

/// Editable numeric intervals, including both endpoints. Where Windows
/// documents a range it is used exactly: mouse speed 1..=20, keyboard
/// delay 0..=3, keyboard rate 0..=31, volume percent 0..=100, hover time
/// from USER_TIMER_MINIMUM (10 ms), message duration 5..=300 seconds.
/// The remaining SystemParametersInfo values have no documented maximum,
/// so they keep the conservative caps the desktop controls already offer
/// (scroll chars/lines 0..=100 as in Windows Settings, pixel sizes and
/// delays as below). A custom value outside them is rejected at read time
/// to avoid overwriting a setting that we could not later restore.
pub fn numeric_bounds(id: &str) -> Option<(u32, u32)> {
    Some(match id {
        "mouse.speed" => (1, 20),
        "mouse.chars" => (0, 100),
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

/// Portable volumes are integral percentages. Raw scalars are confined to
/// undo and are never a valid profile/display value.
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
                                // Same 0..=100 cap as mouse.chars; the
                                // page mode is the only larger step.
                                .is_some_and(|v| v <= 100)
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
    if id == "audio.volume" && raw_scalar(value).is_some() {
        return Ok(());
    }
    validate(id, value)
}

pub fn display_value(id: &str, value: &Value) -> Value {
    if id == "audio.volume"
        && let Some(scalar) = raw_scalar(value)
    {
        json!((scalar * 100.0).round() as u32)
    } else {
        value.clone()
    }
}

pub fn needs_confirmation(change: &DraftChange) -> bool {
    match change.before.id.as_str() {
        "audio.mute" => change.value == false && change.before.value != false,
        "audio.volume" => volume_scalar(&change.value).is_some_and(|scalar| {
            scalar > raw_field_scalar(&change.before.raw).unwrap_or_default()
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

/// Longest error text kept in the history journal.
pub const MAX_JOURNAL_ERROR_CHARS: usize = 512;

/// Normalize error text before it is journaled (or shown from the journal):
/// collapse control characters and whitespace, cap the length, keep a
/// typed `2:`/`3:`/`4:`/`5:` prefix (any other numeric prefix becomes
/// `3:`), and redact what must not persist in history — absolute paths
/// (drive, UNC, `%VAR%\...`, home directories), credential assignments,
/// bearer tokens, URL passwords, GUIDs (device ids) and long token-like
/// strings. Ordinary messages pass through unchanged.
pub fn redact_error_text(text: &str) -> String {
    fn starts_ci(s: &str, pat: &str) -> bool {
        s.len() >= pat.len() && s[..pat.len()].eq_ignore_ascii_case(pat)
    }
    fn token_end(s: &str, start: usize) -> usize {
        let mut end = start;
        for (i, c) in s[start..].char_indices() {
            if c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '|' | ';' | ',') {
                break;
            }
            end = start + i + c.len_utf8();
        }
        end
    }
    /// End of a path starting at `start`, allowing spaces inside it when
    /// the next word still looks like a path segment (`Jane Doe\file`,
    /// `Program Files (x86)\app`), but stopping before prose.
    fn path_end(s: &str, start: usize) -> usize {
        let mut end = token_end(s, start);
        loop {
            let rest = &s[end..];
            let spaces = rest.len() - rest.trim_start_matches(' ').len();
            if spaces == 0 {
                break;
            }
            let word_start = end + spaces;
            let word_end = token_end(s, word_start);
            let word = &s[word_start..word_end];
            if word.contains('\\') || word.contains('/') {
                end = word_end;
                continue;
            }
            // One capitalized plain word may be a folder name whose next
            // segment carries the separator: "Program Files (x86)\app".
            let after = &s[word_end..];
            let after_spaces = after.len() - after.trim_start_matches(' ').len();
            if after_spaces > 0 && word.chars().next().is_some_and(char::is_uppercase) {
                let next_start = word_end + after_spaces;
                let next_end = token_end(s, next_start);
                if s[next_start..next_end].contains('\\') {
                    end = next_end;
                    continue;
                }
            }
            break;
        }
        while end > start
            && matches!(
                s[..end].chars().next_back(),
                Some('.' | ',' | ';' | ':' | ')' | ']' | '}')
            )
        {
            end -= 1;
        }
        end
    }
    fn guid_end(s: &str, start: usize) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut i = start;
        if bytes.get(i) == Some(&b'{') {
            i += 1;
        }
        for (group, len) in [8usize, 4, 4, 4, 12].into_iter().enumerate() {
            if group > 0 {
                if bytes.get(i) != Some(&b'-') {
                    return None;
                }
                i += 1;
            }
            if s.get(i..i + len)
                .is_none_or(|g| !g.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return None;
            }
            i += len;
        }
        if bytes.get(start) == Some(&b'{') {
            if bytes.get(i) != Some(&b'}') {
                return None;
            }
            i += 1;
        }
        Some(i)
    }

    // Bound the scan; journal text is capped far below this anyway.
    let text: String = text.chars().take(8192).collect();
    let s = text.as_str();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let boundary = i == 0
            || !s[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-');
        let mut consumed: Option<usize> = None;
        // URL credentials: scheme://user:password@host (the ':' here is
        // never at a word boundary, so this runs before the boundary gate).
        if rest.starts_with("://") {
            let end = token_end(s, i);
            if let Some(at) = s[i + 3..end].find('@')
                && s[i + 3..i + 3 + at].contains(':')
            {
                out.push_str("://[redacted]@");
                consumed = Some(i + 3 + at + 1);
            }
        }
        if boundary {
            // Bearer token.
            if consumed.is_none() && starts_ci(rest, "bearer") {
                let after = &rest[6..];
                let spaces = after.len() - after.trim_start().len();
                if spaces > 0 {
                    let start = i + 6 + spaces;
                    let end = token_end(s, start);
                    if end > start {
                        out.push_str("Bearer [redacted]");
                        consumed = Some(end);
                    }
                }
            }
            // Credential assignments: password=..., token: ..., api-key ...
            if consumed.is_none() {
                const KEYS: [&str; 17] = [
                    "authorization",
                    "access-token",
                    "access_token",
                    "private-key",
                    "private_key",
                    "credentials",
                    "credential",
                    "api-key",
                    "api_key",
                    "apikey",
                    "password",
                    "passwd",
                    "secret",
                    "token",
                    "auth",
                    "pwd",
                    "key",
                ];
                for key in KEYS {
                    if !starts_ci(rest, key) {
                        continue;
                    }
                    let after_key = i + key.len();
                    let tail = s[after_key..].trim_start_matches([' ', '\t']);
                    let Some(sep) = tail.chars().next().filter(|c| *c == '=' || *c == ':') else {
                        continue;
                    };
                    // "key" alone is too generic unless assigned with '='.
                    if key == "key" && sep != '=' {
                        continue;
                    }
                    let value_start =
                        s.len() - tail[sep.len_utf8()..].trim_start_matches([' ', '\t']).len();
                    let value_end = if s[value_start..].starts_with(['"', '\'']) {
                        let quote = s[value_start..].chars().next().unwrap();
                        s[value_start + 1..]
                            .find(quote)
                            .map_or(s.len(), |n| value_start + 1 + n + 1)
                    } else {
                        token_end(s, value_start)
                    };
                    if value_end == value_start {
                        continue;
                    }
                    // "Authorization: Bearer <token>" consumes both words.
                    let mut end = value_end;
                    if starts_ci(&s[value_start..value_end], "bearer") {
                        let tail = s[end..].trim_start_matches([' ', '\t']);
                        if tail.len() < s[end..].len() {
                            end = token_end(s, s.len() - tail.len());
                        }
                    }
                    out.push_str(&s[i..after_key]);
                    out.push_str("=[redacted]");
                    consumed = Some(end);
                    break;
                }
            }
            // Paths: UNC, drive, %VAR%\..., home and system directories.
            if consumed.is_none() {
                let bytes = rest.as_bytes();
                let is_path = rest.starts_with("\\\\")
                    || (bytes.len() > 2
                        && bytes[0].is_ascii_alphabetic()
                        && bytes[1] == b':'
                        && matches!(bytes[2], b'\\' | b'/'))
                    || [
                        "/home/",
                        "/Users/",
                        "/root/",
                        "/private/",
                        "/var/folders/",
                        "/tmp/",
                        "/etc/",
                        "/mnt/",
                        "/media/",
                        "~/",
                    ]
                    .iter()
                    .any(|p| rest.starts_with(p))
                    || (rest.starts_with('%')
                        && rest[1..].find('%').is_some_and(|n| {
                            n > 0
                                && rest[1..1 + n]
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                                && matches!(rest.as_bytes().get(1 + n + 1), Some(b'\\' | b'/'))
                        }));
                if is_path {
                    out.push_str("[redacted]");
                    consumed = Some(path_end(s, i));
                }
            }
            // GUIDs, as in audio endpoint ids.
            if consumed.is_none()
                && let Some(end) = guid_end(s, i)
            {
                out.push_str("[redacted]");
                consumed = Some(end);
            }
            // Long token-like strings (keys, hashes, session ids).
            if consumed.is_none() {
                let end = {
                    let mut end = i;
                    for (n, c) in rest.char_indices() {
                        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
                        {
                            break;
                        }
                        end = i + n + c.len_utf8();
                    }
                    end
                };
                let token = &s[i..end];
                if token.len() >= 40
                    && token.bytes().any(|b| b.is_ascii_digit())
                    && token.bytes().any(|b| b.is_ascii_alphabetic())
                {
                    out.push_str("[redacted]");
                    consumed = Some(end);
                }
            }
        }
        match consumed {
            Some(end) if end > i => i = end,
            _ => {
                let c = rest.chars().next().unwrap();
                out.push(if c.is_control() { ' ' } else { c });
                i += c.len_utf8();
            }
        }
    }
    let mut normalized = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // Keep only the typed prefixes; anything else numeric becomes 3:.
    let bytes = normalized.as_bytes();
    if bytes.len() > 1
        && bytes[0].is_ascii_digit()
        && bytes[1] == b':'
        && !matches!(bytes[0], b'2'..=b'5')
    {
        normalized.replace_range(..1, "3");
    }
    if normalized.is_empty() {
        return "3: Unknown error.".into();
    }
    if normalized.chars().count() > MAX_JOURNAL_ERROR_CHARS {
        normalized = normalized
            .chars()
            .take(MAX_JOURNAL_ERROR_CHARS - 3)
            .collect::<String>()
            + "...";
    }
    normalized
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
            ("mouse.chars", 0, 100),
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
            json!({"mode":"lines","count":100}),
            json!({"mode":"page"}),
        ] {
            assert!(validate("mouse.lines", &value).is_ok())
        }
        for value in [
            json!({"mode":"lines","count":101}),
            json!({"mode":"lines","count":4294967295u32}),
            json!({"mode":"page","count":0}),
            json!({"mode":"lines","count":-1}),
            json!({"mode":"lines","count":5,"exec":"bad"}),
        ] {
            assert!(validate("mouse.lines", &value).is_err())
        }
        assert!(validate_write("audio.volume", &json!(0.5)).is_ok());
        assert!(validate_write("audio.volume", &raw_scalar_value(1.0)).is_ok());
        assert!(validate("audio.volume", &json!(0.5)).is_err());
        assert!(validate("audio.volume", &raw_scalar_value(1.0)).is_err());
        assert!(validate_write("audio.volume", &json!(1.3)).is_err());
        assert!(validate_write("audio.volume", &raw_scalar_value(1.3)).is_err());
        assert!(validate_write("audio.volume", &json!({"rawScalar":1,"exec":1})).is_err());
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
    #[test]
    fn raw_scalar_round_trip_is_unambiguous_at_full_volume() {
        // Regression: raw 1.0 (100%) must never collapse into display 1
        // (1%), even through a JSON layer that rewrites 1.0 as 1.
        let before = ObservedValue {
            id: "audio.volume".into(),
            target: "A".into(),
            value: json!(100),
            raw: json!(1.0),
            time: 1,
        };
        let text = serde_json::to_string(&before).unwrap();
        assert!(text.contains(r#""raw":{"rawScalar":1.0}"#), "{text}");
        let decoded: ObservedValue = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded.raw, raw_scalar_value(1.0));
        assert_eq!(display_value("audio.volume", &decoded.raw), json!(100));
        // Simulate a single-number-type JSON layer stripping the ".0".
        let mangled = text.replace("1.0", "1");
        let decoded: ObservedValue = serde_json::from_str(&mangled).unwrap();
        assert_eq!(decoded.raw, raw_scalar_value(1.0));
        assert_eq!(volume_scalar(&decoded.raw), Some(1.0));
        assert_eq!(volume_scalar(&json!(1)), Some(0.01));
        assert!(!values_equal("audio.volume", &decoded.raw, &json!(1)));
        // Undo draft: raw 1.0 against a 32% reading is a change to 100%,
        // and against a 100% reading it is a no-op; display 1 is neither.
        let quiet = ObservedValue {
            value: json!(32),
            raw: raw_scalar_value(0.32),
            ..before.clone()
        };
        let undo = DraftChange {
            before: quiet,
            value: decoded.raw.clone(),
        };
        assert!(!undo.is_noop());
        assert!(needs_confirmation(&undo));
        let undo_text = serde_json::to_string(&undo).unwrap();
        assert!(
            undo_text.contains(r#""value":{"rawScalar":1.0}"#),
            "{undo_text}"
        );
        let same = DraftChange {
            before: before.clone(),
            value: raw_scalar_value(1.0),
        };
        assert!(same.is_noop());
        let one_percent = DraftChange {
            before,
            value: json!(1),
        };
        assert!(!one_percent.is_noop());
        assert!(!needs_confirmation(&one_percent));
    }
    #[test]
    fn legacy_raw_history_decodes_to_tagged_form() {
        // Pre-tag history: bare float raw/requested, and a raw integer 1
        // whose ".0" was stripped. All decode to the tagged scalar.
        let legacy = r#"{"id":"r","time":1,"source":"undo","profile":null,"undo_of":null,
            "items":[{"before":{"id":"audio.volume","target":"A","value":100,"raw":1,"time":1},
            "requested":1.0,
            "verified":{"id":"audio.volume","target":"A","value":100,"raw":1.0,"time":2},
            "status":"verified","error":null}],"status":"verified"}"#;
        let run: Run = serde_json::from_str(legacy).unwrap();
        assert_eq!(run.items[0].before.raw, raw_scalar_value(1.0));
        assert_eq!(run.items[0].requested, raw_scalar_value(1.0));
        assert_eq!(
            run.items[0].verified.as_ref().unwrap().raw,
            raw_scalar_value(1.0)
        );
        assert!(validate_run(&run).is_ok());
        let text = serde_json::to_string(&run).unwrap();
        assert!(!text.contains(r#""raw":1"#), "{text}");
        assert!(text.contains(r#""requested":{"rawScalar":1.0}"#), "{text}");
        // A legacy display request stays a percentage.
        let legacy = legacy.replace(r#""requested":1.0"#, r#""requested":1"#);
        let run: Run = serde_json::from_str(&legacy).unwrap();
        assert_eq!(run.items[0].requested, json!(1));
        // Profiles never carry raw form, old or new.
        let profile: Profile = serde_json::from_str(
            r#"{"name":"P","settings":[{"id":"audio.volume","target":"output:1","value":100}]}"#,
        )
        .unwrap();
        assert!(validate_profile(&profile, true).is_ok());
        let mut raw_profile = profile;
        raw_profile.settings[0].value = raw_scalar_value(1.0);
        assert!(validate_profile(&raw_profile, true).is_err());
    }
    #[test]
    fn finish_reports_uncertain_distinctly_from_partial() {
        let item = |status: &str| RunItem {
            before: ObservedValue {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(10),
                raw: json!(10),
                time: 1,
            },
            requested: json!(7),
            verified: (status == "verified").then(|| ObservedValue {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(7),
                raw: json!(7),
                time: 2,
            }),
            status: status.into(),
            error: None,
        };
        let mut run = Run {
            id: "r".into(),
            time: 1,
            source: "test".into(),
            profile: None,
            undo_of: None,
            items: vec![item("verified"), item("uncertain")],
            status: "pending".into(),
        };
        run.finish();
        assert_eq!(run.status, "uncertain");
        assert!(validate_run(&run).is_ok());
        // Legacy rows spelled that outcome "partial"; decode migrates it
        // and validation accepts the old spelling in memory.
        run.status = "partial".into();
        assert!(validate_run(&run).is_ok());
        let decoded: Run = serde_json::from_str(&serde_json::to_string(&run).unwrap()).unwrap();
        assert_eq!(decoded.status, "uncertain");
        run.items[1].status = "failed".into();
        run.finish();
        assert_eq!(run.status, "partial");
        run.items[0].status = "failed".into();
        run.finish();
        assert_eq!(run.status, "failed");
    }
    #[test]
    fn journal_errors_are_normalized_and_redacted() {
        let cases = [
            (
                r"3: Cannot write C:\Users\Jane Doe\AppData\Local\ControlSurface\data.sqlite3: denied",
                "3: Cannot write [redacted]: denied",
            ),
            (
                r"3: Failed \\fileserver\private share\profile.json today",
                "3: Failed [redacted] today",
            ),
            (
                "3: Failed /home/jane/.local/share/app.db today",
                "3: Failed [redacted] today",
            ),
            (
                r"3: Failed %USERPROFILE%\Documents\secret.txt today",
                "3: Failed [redacted] today",
            ),
            (
                "3: password=hunter2 token: abc123 api-key='xyz' retry",
                "3: password=[redacted] token=[redacted] api-key=[redacted] retry",
            ),
            (
                "3: Authorization: Bearer abc.def-123 retry",
                "3: Authorization=[redacted] retry",
            ),
            (
                "3: POST https://jane:hunter2@example.com/hook failed",
                "3: POST https://[redacted]@example.com/hook failed",
            ),
            (
                "3: Output {0.0.0.00000000}.{12345678-1234-1234-1234-123456789abc} gone",
                "3: Output {0.0.0.00000000}.[redacted] gone",
            ),
            ("9: Odd\r\n\tprefix   spacing", "3: Odd prefix spacing"),
            (
                "4: mouse.speed changed to 12. Refresh and review again.",
                "4: mouse.speed changed to 12. Refresh and review again.",
            ),
            ("", "3: Unknown error."),
        ];
        for (input, expected) in cases {
            assert_eq!(redact_error_text(input), expected, "{input}");
        }
        let long = format!("3: {}", "x".repeat(2000));
        let capped = redact_error_text(&long);
        assert_eq!(capped.chars().count(), MAX_JOURNAL_ERROR_CHARS);
        assert!(capped.ends_with("..."));
        let token = format!("3: key {}", "a1".repeat(24));
        assert_eq!(redact_error_text(&token), "3: key [redacted]");
    }
}
