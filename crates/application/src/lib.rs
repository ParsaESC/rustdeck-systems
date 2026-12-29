//! Shared execution boundary for desktop workers and the console.
//! Provider calls are never made while an SQLite transaction is open.
#![forbid(unsafe_code)]
use domain::{
    DraftChange, MAX_CHANGES, MAX_LABEL_CHARS, MAX_PROFILE_NAME_CHARS, MAX_SESSION_RUNS,
    ObservedValue, Profile, Run, RunItem, SettingsProvider, is_portable, needs_confirmation, order,
    redact_error_text, validate, validate_target, validate_write, values_equal,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use storage::{Store, WriteGuard, portable};
use uuid::Uuid;

pub struct Engine {
    store: Store,
    session: Vec<Run>,
    session_epoch: u64,
}

pub fn data_dir() -> Result<PathBuf, String> {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("3: Local application data is unavailable.")?;
    Ok(base.join("ControlSurface").join("v1"))
}

/// Normalize a provider error to the shared code prefixes. A provider may
/// report usage (2), unavailable (3) or conflict (4), but never partial or
/// uncertain (5): that outcome is decided here from verified item states,
/// so a provider-supplied "5:" prefix is rewritten to unavailable instead
/// of being trusted to fake a partial write.
fn provider_error(error: String) -> String {
    // Redact here as well as at journal time: provider text may carry
    // paths or secrets, and this error can reach both the journal and
    // the caller.
    redact_error_text(&if let Some(rest) = error.strip_prefix("5:") {
        format!("3:{rest}")
    } else if ["2:", "3:", "4:"].iter().any(|p| error.starts_with(p)) {
        error
    } else {
        format!("3: {error}")
    })
}

fn read(p: &mut dyn SettingsProvider, id: &str, target: &str) -> Result<ObservedValue, String> {
    let mut value = p.read(id, target).map_err(provider_error)?;
    value.check(id, target)?;
    // Canonicalize a legacy bare-float raw scalar at the boundary so the
    // tagged form is the only spelling past this point.
    value.normalize_raw();
    Ok(value)
}

/// Provider-boundary spelling of a value: the tagged raw form, resolved by
/// adapters through `domain::volume_scalar`/`raw_scalar`. Never a bare
/// float, whose raw meaning a JSON layer could strip.
fn provider_value(_id: &str, value: &Value) -> Value {
    value.clone()
}

fn provider_observed(observed: &ObservedValue) -> ObservedValue {
    let mut observed = observed.clone();
    observed.raw = provider_value(&observed.id, &observed.raw);
    observed
}

fn recheck(p: &mut dyn SettingsProvider, before: &ObservedValue) -> Result<ObservedValue, String> {
    let now = read(p, &before.id, &before.target)?;
    if before.unchanged(&now) {
        Ok(now)
    } else {
        Err(format!(
            "4: {} changed to {}. Refresh and review again.",
            before.id, now.value
        ))
    }
}

impl Engine {
    pub fn open() -> Result<Self, String> {
        Self::open_at(&data_dir()?)
    }
    pub fn open_at(dir: &Path) -> Result<Self, String> {
        let store = Store::open(dir)?;
        let session_epoch = store.epoch()?;
        Ok(Self {
            store,
            session: Vec::new(),
            session_epoch,
        })
    }

    pub fn profiles(&self) -> Result<Vec<Profile>, String> {
        self.store.profiles()
    }
    /// (corrupt profiles, corrupt history entries) isolated by storage.
    pub fn corrupt_rows(&self) -> Result<(usize, usize), String> {
        self.store.corrupt_rows()
    }
    /// Create, replace or rename a profile. Automation rules referencing
    /// the old name follow the rename (and switch off if the profile is
    /// left without settings) in the same storage transaction; callers
    /// must not rewrite the rules separately around this call.
    pub fn save_profile(&mut self, old: Option<&str>, profile: &Profile) -> Result<(), String> {
        self.store.save_profile(old, profile)
    }
    /// Delete a profile and detach its automation rules in the same
    /// storage transaction; callers must not detach the rules separately
    /// before this call, or a failed delete would leave them detached.
    pub fn delete_profile(&mut self, name: &str) -> Result<(), String> {
        self.store.delete_profile(name)
    }
    pub fn import_profile(&mut self, path: &Path) -> Result<Profile, String> {
        let mut profile = portable::read(path)?;
        profile.name = profile.name.trim().to_owned();
        self.save_profile(None, &profile)?;
        Ok(profile)
    }
    pub fn export_profile(&self, name: &str, path: &Path, overwrite: bool) -> Result<(), String> {
        self.store.export_profile(name, path, overwrite)
    }
    pub fn get(&self, key: &str) -> Result<Option<Value>, String> {
        self.store.get(key)
    }
    pub fn put(&mut self, key: &str, value: &Value) -> Result<(), String> {
        self.store.put(key, value)
    }
    /// Atomic read-modify-write of one kv value, for collections stored as
    /// a single value such as the automation rules: saving, updating or
    /// deleting a rule must transform the value read inside this call, not
    /// a snapshot from an earlier `get`, so a concurrent change cannot be
    /// overwritten and a failed transform leaves the stored value intact.
    /// The transform runs under the writer lock and must not call back
    /// into the engine.
    pub fn update(
        &mut self,
        key: &str,
        update: impl FnOnce(Option<Value>) -> Result<Value, String>,
    ) -> Result<(), String> {
        self.store.update(key, update)
    }
    pub fn clear_data(&mut self) -> Result<(), String> {
        self.clear(true)
    }
    pub fn clear_history(&mut self) -> Result<(), String> {
        self.clear(false)
    }
    fn clear(&mut self, all: bool) -> Result<(), String> {
        // Session-only history (retention 0) lives in memory, outside the
        // store check in Store::clear. A stale session (epoch moved on) is
        // already invalidated, matching history().
        if self.store.epoch()? == self.session_epoch
            && self.session.iter().any(|r| r.status == "pending")
        {
            return Err("4: Review interrupted changes before clearing history.".into());
        }
        self.store.clear(all)?;
        self.session.clear();
        self.session_epoch = self.store.epoch()?;
        Ok(())
    }
    pub fn history(&self) -> Result<Vec<Run>, String> {
        if self.retention()? != 0 {
            self.store.history()
        } else if self.store.epoch()? == self.session_epoch {
            Ok(self.session.clone())
        } else {
            Ok(Vec::new())
        }
    }
    pub fn retention(&self) -> Result<usize, String> {
        self.store.retention()
    }
    pub fn set_retention(&mut self, count: usize) -> Result<(), String> {
        self.store.set_retention(count)?;
        self.refresh_epoch()
    }
    fn refresh_epoch(&mut self) -> Result<(), String> {
        let epoch = self.store.epoch()?;
        if self.session_epoch != epoch {
            self.session.clear();
            self.session_epoch = epoch;
        }
        Ok(())
    }
    fn record(&mut self, lock: &WriteGuard, run: &Run, retention: usize) -> Result<(), String> {
        if retention == 0 {
            // Session history is journaled in memory only, but it is
            // still history: canonical raw form and redacted errors.
            let mut run = run.clone();
            run.normalize_raw();
            for item in &mut run.items {
                if let Some(error) = &item.error {
                    item.error = Some(redact_error_text(error));
                }
            }
            if let Some(existing) = self.session.iter_mut().find(|item| item.id == run.id) {
                *existing = run;
            } else {
                self.session.insert(0, run);
                // Session history is bounded like stored history; never
                // drop a pending journal to make room.
                while self.session.len() > MAX_SESSION_RUNS {
                    match self.session.iter().rposition(|r| r.status != "pending") {
                        Some(i) => {
                            self.session.remove(i);
                        }
                        None => break,
                    }
                }
            }
            Ok(())
        } else {
            self.store.record(lock, run, retention)
        }
    }

    /// A crash may occur immediately before or immediately after a provider call.
    /// Even a matching reading cannot prove authorship. Never replay it or allow
    /// an automatic undo of an item that was not durably verified.
    pub fn recover(&mut self, p: &mut dyn SettingsProvider) -> Result<Vec<Run>, String> {
        let lock = self.store.lock()?;
        self.refresh_epoch()?;
        let retention = self.retention()?;
        let mut recovered = Vec::new();
        for mut run in self
            .history()?
            .into_iter()
            .filter(|r| r.status == "pending")
        {
            for item in &mut run.items {
                if item.status != "pending" {
                    continue;
                }
                let b = &item.before;
                item.error = Some(redact_error_text(&match read(p, &b.id, &b.target) {
                    Ok(now) => format!(
                        "Interrupted operation. Current reading is {}. Check before making changes.",
                        now.value
                    ),
                    Err(e) => format!("Interrupted operation. Cannot verify the result. {e}"),
                }));
                item.status = "uncertain".into();
            }
            run.finish();
            self.record(&lock, &run, retention)?;
            recovered.push(run);
        }
        Ok(recovered)
    }

    /// Return actionable changes separately from explanations for preserved items.
    pub fn undo_plan(
        &self,
        p: &mut dyn SettingsProvider,
        id: &str,
    ) -> Result<(Vec<DraftChange>, Vec<String>), String> {
        let runs = self.history()?;
        let index = runs
            .iter()
            .position(|r| r.id == id)
            .ok_or("2: History entry does not exist.")?;
        let run = &runs[index];
        if run.status == "pending" {
            return Err("4: Review interrupted changes first.".into());
        }
        if run.undo_of.is_some() {
            return Err("4: This entry already describes a rollback.".into());
        }
        let mut changes = Vec::new();
        let mut skipped = Vec::new();
        for item in &run.items {
            let b = &item.before;
            let skip = |reason: &str| format!("{}: {reason}", b.id);
            let Some(after) = item.verified.as_ref().filter(|_| item.status == "verified") else {
                skipped.push(skip("No confirmed change."));
                continue;
            };
            b.check(&b.id, &b.target)?;
            after.check(&b.id, &b.target)?;
            // Fold newer operations chronologically. A verified rollback resolves
            // only its own predecessor and only the setting it actually restored.
            let mut active = vec![id];
            for newer in runs[..index].iter().rev() {
                if let Some(later) = newer.items.iter().find(|i| i.before.same_key(b)) {
                    if later.status == "verified"
                        && newer.undo_of.is_some()
                        && newer.undo_of.as_deref() == active.last().copied()
                    {
                        active.pop();
                    } else if matches!(later.status.as_str(), "verified" | "pending" | "uncertain")
                    {
                        active.push(&newer.id);
                    }
                }
            }
            if active.first().copied() != Some(id) {
                skipped.push(skip("Already restored."));
                continue;
            }
            if active.len() != 1 {
                skipped.push(skip("Resolve the newer change first."));
                continue;
            }
            match read(p, &b.id, &b.target) {
                Err(e) => skipped.push(skip(&e)),
                Ok(now) if !after.unchanged(&now) => {
                    let unit = if b.id == "audio.volume" { "%" } else { "" };
                    skipped.push(skip(&format!("Changed later. Kept {}{unit}.", now.value)));
                }
                Ok(now) => {
                    // Restore the exact raw scalar in its tagged form:
                    // raw 1.0 is 100%, never display 1%.
                    let mut original = b.clone();
                    original.normalize_raw();
                    let change = DraftChange {
                        before: now,
                        value: original.raw,
                    };
                    if !change.is_noop() {
                        changes.push(change)
                    } else {
                        skipped.push(skip("Already at original value."))
                    }
                }
            }
        }
        Ok((changes, skipped))
    }

    /// `confirmed` is a separate acknowledgement of audible increases/unmute.
    /// A dry run does not enter this method. No write occurs before group preflight
    /// and a durable journal entry (or explicit memory-only session policy).
    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        p: &mut dyn SettingsProvider,
        changes: &[DraftChange],
        source: &str,
        profile: Option<&str>,
        undo_of: Option<&str>,
        confirmed: bool,
    ) -> Result<Run, String> {
        if changes.len() > MAX_CHANGES {
            return Err("2: Too many changes in one review.".into());
        }
        if source.chars().count() > MAX_LABEL_CHARS
            || profile.is_some_and(|p| p.chars().count() > MAX_PROFILE_NAME_CHARS)
            || undo_of.is_some_and(|u| u.chars().count() > MAX_LABEL_CHARS)
        {
            return Err("2: Invalid change label.".into());
        }
        let lock = self.store.lock()?;
        self.refresh_epoch()?;
        let retention = self.retention()?;
        if self.history()?.iter().any(|r| r.status == "pending") {
            return Err("4: Recover the interrupted operation first.".into());
        }
        // Canonicalize legacy raw spellings, then validate every change
        // before dropping no-ops: an unchanged but invalid, unmapped or
        // provider-denied value must surface its error instead of being
        // silently filtered out of the review.
        let mut changes: Vec<_> = changes
            .iter()
            .cloned()
            .map(|mut change| {
                change.normalize_raw();
                change
            })
            .collect();
        let mut seen = BTreeSet::new();
        for change in &changes {
            let b = &change.before;
            b.check(&b.id, &b.target)?;
            validate_target(&b.id, &b.target, false)?;
            if is_portable(&b.target) {
                return Err("4: Select and confirm a local audio output.".into());
            }
            if undo_of.is_some() {
                validate_write(&b.id, &change.value)?
            } else {
                validate(&b.id, &change.value)?
            }
            if !seen.insert((&b.id, &b.target)) {
                return Err("2: Duplicate setting and target.".into());
            }
            if needs_confirmation(change) && !confirmed {
                return Err("4: Confirm the volume increase or unmute separately.".into());
            }
        }
        for change in &changes {
            p.validate(
                &change.before.id,
                &change.before.target,
                &provider_value(&change.before.id, &change.value),
            )
            .map_err(provider_error)?;
        }
        changes.retain(|c| !c.is_noop());
        if changes.is_empty() {
            return Err("2: Nothing to apply.".into());
        }
        if let Some(id) = undo_of {
            let (eligible, _) = self.undo_plan(p, id)?;
            if !changes.iter().all(|c| {
                eligible.iter().any(|e| {
                    e.before.unchanged(&c.before) && values_equal(&c.before.id, &e.value, &c.value)
                })
            }) {
                return Err("4: Rollback eligibility changed. Review again.".into());
            }
        }
        changes.sort_by(|a, b| order(a).cmp(&order(b)));
        let mut levels = BTreeMap::new();
        for change in &mut changes {
            let b = &change.before;
            if b.id == "audio.mute" && change.value == false {
                levels.insert(b.target.clone(), read(p, "audio.volume", &b.target)?);
            }
            change.before = recheck(p, b)?;
        }
        let mut run = Run {
            id: Uuid::new_v4().to_string(),
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            source: source.to_owned(),
            profile: profile.map(str::to_owned),
            undo_of: undo_of.map(str::to_owned),
            items: changes
                .into_iter()
                .map(|change| RunItem {
                    before: change.before,
                    requested: change.value,
                    verified: None,
                    status: "skipped".into(),
                    error: None,
                })
                .collect(),
            status: "pending".into(),
        };
        for index in 0..run.items.len() {
            run.items[index].status = "pending".into();
            self.record(&lock, &run, retention).map_err(|e| {
                if index == 0 {
                    e
                } else {
                    format!("5: Recording failed after earlier changes. {e}")
                }
            })?;
            let item = &mut run.items[index];
            let b = &item.before;
            let result = (|| {
                if b.id == "audio.mute" && item.requested == false {
                    let expected = levels
                        .get(&b.target)
                        .ok_or("4: Cannot verify volume before unmuting.")?;
                    recheck(p, expected)?;
                }
                recheck(p, b)?;
                p.validate(&b.id, &b.target, &provider_value(&b.id, &item.requested))
                    .map_err(provider_error)
            })();
            if let Err(e) = result {
                item.status = "failed".into();
                item.error = Some(redact_error_text(&e));
            } else {
                // Route the write error through provider_error too: a raw
                // "5:" prefix must not turn an unchanged readback into an
                // uncertain (partial-looking) outcome below.
                let write = p
                    .write(&b.id, &b.target, &provider_value(&b.id, &item.requested))
                    .map_err(provider_error);
                let readback = read(p, &b.id, &b.target);
                match (write, readback) {
                    (Ok(()), Ok(now))
                        if p.verified(
                            &provider_observed(&now),
                            &provider_value(&b.id, &item.requested),
                        ) =>
                    {
                        if b.id == "audio.volume" {
                            levels.insert(b.target.clone(), now.clone());
                        }
                        item.status = "verified".into();
                        item.verified = Some(now);
                    }
                    (Err(e), Ok(now)) if now.unchanged(b) && !e.starts_with("5:") => {
                        item.status = "failed".into();
                        item.error = Some(redact_error_text(&e));
                    }
                    (result, reading) => {
                        item.status = "uncertain".into();
                        item.error = Some(redact_error_text(
                            &result
                                .err()
                                .or_else(|| reading.as_ref().err().cloned())
                                .unwrap_or_else(|| {
                                    "Readback differs from the request. Check the current setting."
                                        .into()
                                }),
                        ));
                        item.verified = reading.ok();
                    }
                }
            }
            if item.status != "verified" {
                break;
            }
            // Before starting the next item, the next record() persists this
            // verification together with the next pending item, in one commit.
        }
        run.finish();
        self.record(&lock, &run, retention).map_err(|e| {
            format!("5: Cannot commit the final outcome. Review interrupted operations. {e}")
        })?;
        Ok(run)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod provider_error_tests {
    use super::provider_error;

    #[test]
    fn provider_cannot_fake_partial_or_uncertain() {
        // A provider-supplied "5:" is normalized to unavailable; the
        // partial/uncertain outcome comes only from verified item states.
        assert_eq!(provider_error("5: partial".into()), "3: partial");
        assert_eq!(
            provider_error("5: Could not verify write".into()),
            "3: Could not verify write"
        );
        // The internal provider's 2/3/4 semantics pass through unchanged.
        assert_eq!(provider_error("2: Bad value.".into()), "2: Bad value.");
        assert_eq!(provider_error("3: Gone.".into()), "3: Gone.");
        assert_eq!(provider_error("4: Changed.".into()), "4: Changed.");
        assert_eq!(provider_error("Denied".into()), "3: Denied");
        // Paths and secrets never reach the journal or the caller.
        assert_eq!(
            provider_error(r"3: Failed C:\Users\Jane Doe\x.txt password=hunter2".into()),
            "3: Failed [redacted] password=[redacted]"
        );
    }
}
