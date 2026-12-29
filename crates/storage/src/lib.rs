//! Per-user SQLite persistence. Every mutation is serialized with the same OS
//! file lock that protects provider writes. Read-only clients can still inspect history.
pub mod portable;
mod sqlite;
use domain::{Profile, Run, normalize, redact_error_text, validate_profile, validate_run};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlite::Db;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

/// kv values share the portable-import ceiling; keys are short identifiers.
const MAX_KV_KEY_CHARS: usize = 128;
const MAX_KV_VALUE_BYTES: usize = 256 * 1024;
const MAX_PROFILES: usize = 256;
/// Automation rules live in kv as a JSON array of
/// `{name, profile, ac, enabled}` objects referencing a profile by its exact
/// stored name (see the desktop editor's `Rule`). Renaming or deleting a
/// profile rewrites those references in the same transaction, so a profile
/// and the rules pointing at it can never be left half-updated.
const RULES_KEY: &str = "automations";

pub struct Store {
    db: Db,
    dir: PathBuf,
}

fn encode<T: Serialize>(v: &T) -> Result<String, String> {
    serde_json::to_string(v).map_err(|_| "3: Could not serialize local data.".into())
}
fn decode<T: DeserializeOwned>(s: String) -> Result<T, String> {
    serde_json::from_str(&s)
        .map_err(|_| "3: Invalid local data. Back up the data folder before restoring it.".into())
}

/// Resolve a path for containment checks: make it absolute, canonicalize
/// the longest existing ancestor (resolving symlinks and `..` there), then
/// append the not-yet-existing remainder with `.`/`..` folded lexically.
/// A destination in a subfolder that does not exist yet, or reached
/// through a symlinked parent, still resolves inside its real folder.
fn resolve_path(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    for ancestor in absolute.ancestors() {
        if let Ok(canonical) = fs::canonicalize(ancestor) {
            let mut resolved = canonical;
            for component in absolute
                .strip_prefix(ancestor)
                .unwrap_or(Path::new(""))
                .components()
            {
                match component {
                    Component::Normal(part) => resolved.push(part),
                    Component::ParentDir => {
                        resolved.pop();
                    }
                    Component::CurDir => {}
                    // A root/prefix can only appear in the existing part,
                    // which canonicalize already handled.
                    Component::RootDir | Component::Prefix(_) => return None,
                }
            }
            return Some(resolved);
        }
    }
    None
}

pub struct WriteGuard(File);
impl Drop for WriteGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|_| "3: Cannot create the app data folder.")?;
        let path = dir.join("data.sqlite3");
        let store = Self {
            db: Db::open(&path)?,
            dir: dir.to_owned(),
        };
        let db = &store.db;
        db.execute("PRAGMA trusted_schema = OFF", &[])?;
        db.execute("PRAGMA secure_delete = ON", &[])?;
        db.execute("PRAGMA synchronous = FULL", &[])?;
        if db.query("PRAGMA user_version", &[])? == ["0"] {
            let _guard = store.lock_wait()?;
            if db.query("PRAGMA user_version", &[])? == ["0"] {
                // v1 only initializes empty databases. Never migrate unknown data
                // in place. Future schema upgrades must back up the old DB first.
                if !db
                    .query("SELECT name FROM sqlite_master LIMIT 1", &[])?
                    .is_empty()
                {
                    return Err(
                        "3: Unrecognized database. Back up the data folder before restoring it."
                            .into(),
                    );
                }
                db.transaction(||{
                    db.execute("CREATE TABLE profiles (key TEXT PRIMARY KEY, body TEXT NOT NULL)",&[])?;
                    db.execute("CREATE TABLE kv (key TEXT PRIMARY KEY, body TEXT NOT NULL)",&[])?;
                    db.execute("CREATE TABLE runs (seq INTEGER PRIMARY KEY, id TEXT UNIQUE NOT NULL, body TEXT NOT NULL)",&[])?;
                    db.execute("CREATE TABLE policy (retention INTEGER NOT NULL, epoch INTEGER NOT NULL)",&[])?;
                    db.execute("INSERT INTO policy VALUES(30,0)",&[])?;
                    db.execute("PRAGMA user_version = 1",&[])
                })?;
            }
        }
        if db.query("PRAGMA user_version", &[])? != ["1"] {
            return Err(
                "3: Unsupported database version. Open it with a compatible app version.".into(),
            );
        }
        if db.query("PRAGMA quick_check(1)", &[])? != ["ok"] {
            return Err("3: Damaged database. Restore a backup before applying changes.".into());
        }
        store.retention()?;
        Ok(store)
    }

    pub fn lock(&self) -> Result<WriteGuard, String> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join("writer.lock"))
            .map_err(|_| "3: Cannot create the writer lock.")?;
        file.try_lock()
            .map_err(|_| "4: Another operation is in progress. Try again when it finishes.")?;
        Ok(WriteGuard(file))
    }

    /// Bounded wait for first-run initialization: a second process started
    /// at the same time should wait for the schema to appear instead of
    /// failing, but never hang forever on a stuck holder.
    fn lock_wait(&self) -> Result<WriteGuard, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match self.lock() {
                Ok(guard) => return Ok(guard),
                Err(e) if e.starts_with("4:") && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(_) => {
                    return Err(
                        "4: Another copy is still initializing. Try again in a moment.".into(),
                    );
                }
            }
        }
    }

    pub fn get(&self, key: &str) -> Result<Option<Value>, String> {
        self.db
            .query("SELECT body FROM kv WHERE key=?1", &[key])?
            .into_iter()
            .next()
            .map(decode)
            .transpose()
    }
    fn validate_kv(key: &str, value: &Value) -> Result<String, String> {
        if key.is_empty()
            || key.chars().count() > MAX_KV_KEY_CHARS
            || key.chars().any(char::is_control)
        {
            return Err("2: Invalid local data key.".into());
        }
        let body = encode(value)?;
        if body.len() > MAX_KV_VALUE_BYTES {
            return Err("2: Local data value is too large.".into());
        }
        Ok(body)
    }
    pub fn put(&self, key: &str, value: &Value) -> Result<(), String> {
        let body = Self::validate_kv(key, value)?;
        let _guard = self.lock()?;
        // A single statement is already atomic in SQLite.
        self.db
            .execute("INSERT OR REPLACE INTO kv VALUES(?1,?2)", &[key, &body])
    }
    /// Atomic read-modify-write of one kv value: the current value is read,
    /// transformed and replaced under the writer lock inside one SQLite
    /// transaction. This is the all-or-nothing path for collections stored
    /// as a single kv value (automation rules save/update/delete): a
    /// separate get-then-put can silently overwrite a concurrent change,
    /// and an error from `update` (or a corrupt stored value, which is
    /// never silently overwritten) leaves the stored value untouched.
    /// `update` runs while the writer lock and transaction are held, so it
    /// must be a pure, fast transform and must not call back into the store.
    pub fn update(
        &self,
        key: &str,
        update: impl FnOnce(Option<Value>) -> Result<Value, String>,
    ) -> Result<(), String> {
        // Validate the key before taking the lock; the value is validated
        // once the transform has produced it.
        Self::validate_kv(key, &Value::Null)?;
        let _guard = self.lock()?;
        self.db.transaction(|| {
            let current = self.get(key)?;
            let body = Self::validate_kv(key, &update(current)?)?;
            self.db
                .execute("INSERT OR REPLACE INTO kv VALUES(?1,?2)", &[key, &body])
        })
    }
    /// Point every automation rule referencing `from` (the profile's exact
    /// stored name) at `to`, or detach it (`profile` cleared) when `to` is
    /// `None`; `disable` also switches such rules off. Must be called
    /// inside a transaction: unreadable rules fail the whole operation and
    /// roll the profile change back with them, instead of leaving rules
    /// pointing at a renamed or deleted profile. Rules are only rewritten
    /// when a reference actually changes, and unknown fields are preserved.
    fn rewrite_rule_references(
        &self,
        from: &str,
        to: Option<&str>,
        disable: bool,
    ) -> Result<(), String> {
        let Some(raw) = self
            .db
            .query("SELECT body FROM kv WHERE key=?1", &[RULES_KEY])?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        let corrupt = || {
            "3: Unable to read the saved rules. Back up the data folder before restoring it."
                .to_string()
        };
        let mut rules: Value = serde_json::from_str(&raw).map_err(|_| corrupt())?;
        let entries = rules.as_array_mut().ok_or_else(corrupt)?;
        let mut changed = false;
        for entry in entries {
            let rule = entry.as_object_mut().ok_or_else(corrupt)?;
            // Same shape the desktop editor requires; a malformed entry
            // anywhere blocks the operation rather than being rewritten.
            if !rule.get("name").is_some_and(Value::is_string)
                || !rule.get("ac").is_some_and(Value::is_boolean)
                || !rule.get("enabled").is_some_and(Value::is_boolean)
            {
                return Err(corrupt());
            }
            let Some(profile) = rule.get("profile").and_then(Value::as_str) else {
                return Err(corrupt());
            };
            if profile != from {
                continue;
            }
            let target = to.unwrap_or_default();
            if profile != target {
                rule.insert("profile".into(), Value::String(target.to_owned()));
                changed = true;
            }
            if disable && rule["enabled"] != Value::Bool(false) {
                rule.insert("enabled".into(), Value::Bool(false));
                changed = true;
            }
        }
        if changed {
            let body = Self::validate_kv(RULES_KEY, &rules)?;
            self.db.execute(
                "INSERT OR REPLACE INTO kv VALUES(?1,?2)",
                &[RULES_KEY, &body],
            )?;
        }
        Ok(())
    }
    /// One corrupt row must not hide every good profile. Corrupt rows are
    /// skipped here and counted by corrupt_rows() so callers can warn;
    /// they are never silently rewritten or deleted.
    pub fn profiles(&self) -> Result<Vec<Profile>, String> {
        Ok(self.scan_profiles()?.0)
    }
    fn scan_profiles(&self) -> Result<(Vec<Profile>, usize), String> {
        let mut good = Vec::new();
        let mut corrupt = 0;
        for row in self
            .db
            .query("SELECT body FROM profiles ORDER BY key", &[])?
        {
            match decode::<Profile>(row).and_then(|p| validate_profile(&p, false).map(|()| p)) {
                Ok(profile) => good.push(profile),
                Err(_) => corrupt += 1,
            }
        }
        Ok((good, corrupt))
    }
    fn scan_history(&self) -> Result<(Vec<Run>, usize), String> {
        let mut good = Vec::new();
        let mut corrupt = 0;
        for row in self
            .db
            .query("SELECT body FROM runs ORDER BY seq DESC", &[])?
        {
            // Decode migrates legacy raw scalars and the legacy
            // partial-plus-uncertain status; sanitize journaled errors
            // again on read so pre-redaction rows never surface paths or
            // secrets, even before they are rewritten.
            match decode::<Run>(row).and_then(|mut r| {
                r.normalize_raw();
                Self::sanitize_errors(&mut r);
                validate_run(&r).map(|()| r)
            }) {
                Ok(run) => good.push(run),
                Err(_) => corrupt += 1,
            }
        }
        Ok((good, corrupt))
    }
    fn sanitize_errors(run: &mut Run) {
        for item in &mut run.items {
            if let Some(error) = &item.error {
                item.error = Some(redact_error_text(error));
            }
        }
    }
    /// (corrupt profiles, corrupt history entries) currently isolated.
    pub fn corrupt_rows(&self) -> Result<(usize, usize), String> {
        Ok((self.scan_profiles()?.1, self.scan_history()?.1))
    }
    fn pending_exists(&self) -> Result<bool, String> {
        // Raw status read: even a semantically corrupt pending journal is
        // still the only recovery record and must block destructive ops.
        Ok(self
            .db
            .query("SELECT body FROM runs", &[])?
            .iter()
            .any(|body| {
                serde_json::from_str::<Value>(body).is_ok_and(|run| run["status"] == "pending")
            }))
    }
    pub fn profile(&self, name: &str) -> Result<Profile, String> {
        let value = self
            .db
            .query(
                "SELECT body FROM profiles WHERE key=?1",
                &[&normalize(name)],
            )?
            .into_iter()
            .next()
            .ok_or("2: Profile does not exist.")?;
        let profile = decode(value)?;
        validate_profile(&profile, false)?;
        Ok(profile)
    }
    /// Create a profile, or replace/rename the `old` one. All-or-nothing:
    /// the profile row and any automation rules referencing the old name
    /// change in one transaction under the writer lock, so a duplicate
    /// name, the profile cap or unreadable rules leave both untouched.
    /// Rules follow a rename, and are switched off when the saved profile
    /// has no settings left to suggest.
    pub fn save_profile(&self, old: Option<&str>, profile: &Profile) -> Result<(), String> {
        validate_profile(profile, false)?;
        let key = normalize(&profile.name);
        let mut profile = profile.clone();
        profile.name = profile.name.trim().to_owned();
        let body = encode(&profile)?;
        let _guard = self.lock()?;
        self.db.transaction(|| {
            // The exact stored name is what rules reference; `old` itself
            // may differ in case or spacing.
            let previous = old.map(|old| self.profile(old)).transpose()?;
            let replacing_self = old.is_some_and(|old| normalize(old) == key);
            if !replacing_self
                && !self
                    .db
                    .query("SELECT key FROM profiles WHERE key=?1", &[&key])?
                    .is_empty()
            {
                return Err("2: A profile with this name already exists.".into());
            }
            let count = self.db.query("SELECT COUNT(*) FROM profiles", &[])?;
            let count = count
                .first()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            // The cap applies to the count once a replaced profile is gone.
            if count - usize::from(previous.is_some()) >= MAX_PROFILES {
                return Err("2: Too many profiles.".into());
            }
            if let Some(old) = old {
                self.db
                    .execute("DELETE FROM profiles WHERE key=?1", &[&normalize(old)])?;
            }
            self.db
                .execute("INSERT INTO profiles VALUES(?1,?2)", &[&key, &body])?;
            if let Some(previous) = previous {
                self.rewrite_rule_references(
                    &previous.name,
                    Some(&profile.name),
                    profile.settings.is_empty(),
                )?;
            }
            Ok(())
        })
    }
    /// Delete a profile and detach (and switch off) automation rules
    /// referencing it in the same transaction, so a profile recreated with
    /// the same name can never silently inherit previously enabled rules,
    /// and a failure leaves the profile and its rules exactly as they were.
    pub fn delete_profile(&self, name: &str) -> Result<(), String> {
        let _guard = self.lock()?;
        self.db.transaction(|| {
            let existing = self.profile(name)?;
            self.db
                .execute("DELETE FROM profiles WHERE key=?1", &[&normalize(name)])?;
            self.rewrite_rule_references(&existing.name, None, true)
        })
    }
    pub fn export_profile(&self, name: &str, path: &Path, overwrite: bool) -> Result<(), String> {
        if self.is_in_data_dir(path) {
            return Err("2: Choose a destination outside the app data folder.".into());
        }
        portable::write(&self.profile(name)?, path, overwrite)
    }
    /// True when `path` is the app data folder or anywhere inside it,
    /// after resolving symlinks and `.`/`..` in the part that exists.
    /// Exporting into a subfolder would put a portable profile where a
    /// data clear or backup restore can silently take it along, exactly
    /// as exporting into the folder itself would.
    fn is_in_data_dir(&self, path: &Path) -> bool {
        let Some(dir) = resolve_path(&self.dir) else {
            return false;
        };
        resolve_path(path).is_some_and(|dest| dest.starts_with(&dir))
    }
    pub fn history(&self) -> Result<Vec<Run>, String> {
        Ok(self.scan_history()?.0)
    }
    /// Rewriting a run updates it in place. Keep insert order even across clock changes.
    pub fn record(&self, _guard: &WriteGuard, run: &Run, retention: usize) -> Result<(), String> {
        if retention == 0 {
            return Err("2: History is disabled.".into());
        }
        // Journal only the canonical raw spelling and redacted error text,
        // whoever constructed the run.
        let mut run = run.clone();
        run.normalize_raw();
        Self::sanitize_errors(&mut run);
        validate_run(&run)?;
        self.db.transaction(||{
            self.db.execute("INSERT INTO runs (id,body) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",&[&run.id,&encode(&run)?])?;
            if run.status!="pending" {self.trim(retention)?}
            Ok(())
        })
    }
    fn trim(&self, count: usize) -> Result<(), String> {
        self.db.execute(
            "DELETE FROM runs WHERE seq NOT IN (SELECT seq FROM runs ORDER BY seq DESC LIMIT ?1)",
            &[&count.to_string()],
        )
    }
    pub fn retention(&self) -> Result<usize, String> {
        let values = self.db.query("SELECT retention FROM policy", &[])?;
        match values.as_slice() {
            [s] => match s.parse::<usize>() {
                Ok(n @ (0 | 10 | 30 | 100)) => Ok(n),
                _ => Err("3: Invalid retention policy.".into()),
            },
            _ => Err("3: Missing retention policy.".into()),
        }
    }
    pub fn epoch(&self) -> Result<u64, String> {
        self.db
            .query("SELECT epoch FROM policy", &[])?
            .first()
            .and_then(|s| s.parse().ok())
            .ok_or("3: Invalid history epoch.".into())
    }
    pub fn set_retention(&self, count: usize) -> Result<(), String> {
        if !matches!(count, 0 | 10 | 30 | 100) {
            return Err("2: Select 0, 10, 30, or 100 runs.".into());
        }
        let _guard = self.lock()?;
        if self.pending_exists()? {
            return Err("4: Review interrupted changes before changing history retention.".into());
        }
        self.db.transaction(|| {
            // Always bump the epoch, even for the same value: re-selecting
            // retention is how a user invalidates session-only history held
            // by other processes, which only observe the epoch.
            self.db.execute(
                "UPDATE policy SET retention=?1,epoch=epoch+1",
                &[&count.to_string()],
            )?;
            self.trim(count)
        })
    }
    pub fn clear(&self, all: bool) -> Result<(), String> {
        let _guard = self.lock()?;
        // A pending run is the only recovery/undo journal for an interrupted
        // apply; refuse to destroy it, as set_retention does. Read the raw
        // status so a damaged row cannot block clearing damaged history.
        if self.pending_exists()? {
            return Err("4: Review interrupted changes before clearing history.".into());
        }
        self.db.transaction(|| {
            self.db.execute("DELETE FROM runs", &[])?;
            self.db.execute("UPDATE policy SET epoch=epoch+1", &[])?;
            if all {
                self.db.execute("DELETE FROM profiles", &[])?;
                self.db.execute("DELETE FROM kv", &[])?;
                self.db.execute("UPDATE policy SET retention=30", &[])?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_second_writer_and_preserves_duplicate_name_edits() {
        let dir = tempfile::tempdir().unwrap();
        let a = Store::open(dir.path()).unwrap();
        let b = Store::open(dir.path()).unwrap();
        let lock = a.lock().unwrap();
        assert!(b.put("abc", &json!("no")).unwrap_err().starts_with("4:"));
        drop(lock);
        b.put("abc", &json!("ok")).unwrap();
        assert_eq!(a.get("abc").unwrap(), Some(json!("ok")));
        let mut profile = Profile {
            name: "One".into(),
            settings: Vec::new(),
        };
        a.save_profile(None, &profile).unwrap();
        profile.name = "Two's  نمونه".into();
        a.save_profile(None, &profile).unwrap();
        profile.name = " TWO'S نمونه ".into();
        assert!(b.save_profile(Some("One"), &profile).is_err());
        assert_eq!(a.profiles().unwrap().len(), 2);
        b.delete_profile("one").unwrap();
        assert_eq!(a.profiles().unwrap().len(), 1);
    }
    #[test]
    fn corrupt_rows_are_isolated_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .save_profile(
                None,
                &Profile {
                    name: "Good".into(),
                    settings: Vec::new(),
                },
            )
            .unwrap();
        store
            .db
            .execute("INSERT INTO profiles VALUES('bad','not json')", &[])
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO runs (id,body) VALUES('bad','{\"id\":\"x\"}')",
                &[],
            )
            .unwrap();
        // Semantically invalid: verified status with no items.
        store.db.execute("INSERT INTO runs (id,body) VALUES('bad2','{\"id\":\"y\",\"time\":1,\"source\":\"t\",\"profile\":null,\"undo_of\":null,\"items\":[],\"status\":\"verified\"}')", &[]).unwrap();
        assert_eq!(store.profiles().unwrap().len(), 1);
        assert!(store.history().unwrap().is_empty());
        assert_eq!(store.corrupt_rows().unwrap(), (1, 2));
    }
    #[test]
    fn kv_caps_and_same_value_retention_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert!(
            store
                .put(&"k".repeat(MAX_KV_KEY_CHARS + 1), &json!(1))
                .is_err()
        );
        assert!(
            store
                .put("big", &json!("x".repeat(MAX_KV_VALUE_BYTES)))
                .is_err()
        );
        let before = store.epoch().unwrap();
        store.set_retention(30).unwrap(); // same as default
        assert_eq!(store.epoch().unwrap(), before + 1);
    }
    fn profile_with_setting(name: &str) -> Profile {
        Profile {
            name: name.into(),
            settings: vec![domain::Setting {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(10),
            }],
        }
    }
    #[test]
    fn rename_and_delete_rewrite_rules_in_the_same_operation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .save_profile(None, &profile_with_setting("One"))
            .unwrap();
        store
            .put(
                RULES_KEY,
                &json!([
                    {"name":"r1","profile":"One","ac":true,"enabled":true,"extra":"keep"},
                    {"name":"r2","profile":"Other","ac":false,"enabled":true}
                ]),
            )
            .unwrap();
        // `old` may differ in case from the exact name rules reference.
        store
            .save_profile(Some("one"), &profile_with_setting("Uno"))
            .unwrap();
        let rules = store.get(RULES_KEY).unwrap().unwrap();
        assert_eq!(rules[0]["profile"], "Uno");
        assert_eq!(rules[0]["enabled"], true);
        assert_eq!(rules[0]["extra"], "keep");
        assert_eq!(rules[1]["profile"], "Other");
        // Emptying the profile switches its rules off, still atomically.
        store
            .save_profile(
                Some("Uno"),
                &Profile {
                    name: "Uno".into(),
                    settings: Vec::new(),
                },
            )
            .unwrap();
        let rules = store.get(RULES_KEY).unwrap().unwrap();
        assert_eq!(rules[0]["profile"], "Uno");
        assert_eq!(rules[0]["enabled"], false);
        // Deleting detaches and disables, even via a case variant.
        let mut rules = rules;
        rules[0]["enabled"] = json!(true);
        store.put(RULES_KEY, &rules).unwrap();
        store.delete_profile("UNO").unwrap();
        assert!(store.profiles().unwrap().is_empty());
        let rules = store.get(RULES_KEY).unwrap().unwrap();
        assert_eq!(rules[0]["profile"], "");
        assert_eq!(rules[0]["enabled"], false);
        assert_eq!(rules[1]["profile"], "Other");
        assert_eq!(rules[1]["enabled"], true);
    }
    #[test]
    fn corrupt_rule_entry_rolls_back_rename_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .save_profile(None, &profile_with_setting("One"))
            .unwrap();
        // The first entry would be rewritten; the corrupt second entry
        // fails mid-operation, after the profile row has been replaced.
        let rules = json!([
            {"name":"r1","profile":"One","ac":true,"enabled":true},
            {"name":"bad","profile":42,"ac":true,"enabled":true}
        ]);
        store.put(RULES_KEY, &rules).unwrap();
        assert!(
            store
                .save_profile(Some("One"), &profile_with_setting("Uno"))
                .unwrap_err()
                .contains("saved rules")
        );
        assert_eq!(store.profiles().unwrap()[0].name, "One");
        assert_eq!(store.get(RULES_KEY).unwrap(), Some(rules.clone()));
        assert!(store.delete_profile("One").is_err());
        assert_eq!(store.profiles().unwrap()[0].name, "One");
        assert_eq!(store.get(RULES_KEY).unwrap(), Some(rules));
        // Unparseable rules are likewise never silently overwritten.
        store
            .db
            .execute(
                "INSERT OR REPLACE INTO kv VALUES('automations','not json')",
                &[],
            )
            .unwrap();
        assert!(store.delete_profile("One").is_err());
        assert_eq!(store.profiles().unwrap()[0].name, "One");
        assert_eq!(
            store
                .db
                .query("SELECT body FROM kv WHERE key='automations'", &[])
                .unwrap(),
            ["not json"]
        );
    }
    #[test]
    fn duplicate_rename_leaves_profile_and_rules_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .save_profile(None, &profile_with_setting("One"))
            .unwrap();
        store
            .save_profile(None, &profile_with_setting("Two"))
            .unwrap();
        let rules = json!([{"name":"r1","profile":"One","ac":true,"enabled":true}]);
        store.put(RULES_KEY, &rules).unwrap();
        assert!(
            store
                .save_profile(Some("One"), &profile_with_setting("two"))
                .unwrap_err()
                .starts_with("2:")
        );
        let names: Vec<_> = store
            .profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["One", "Two"]);
        assert_eq!(store.get(RULES_KEY).unwrap(), Some(rules));
    }
    #[test]
    fn update_is_an_atomic_read_modify_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let other = Store::open(dir.path()).unwrap();
        store
            .put(
                RULES_KEY,
                &json!([
                    {"name":"r1","profile":"One","ac":true,"enabled":true},
                    {"name":"r2","profile":"Two","ac":false,"enabled":false}
                ]),
            )
            .unwrap();
        // Deleting a rule transforms the value read under the lock.
        store
            .update(RULES_KEY, |current| {
                let mut rules = current.unwrap();
                rules.as_array_mut().unwrap().remove(0);
                Ok(rules)
            })
            .unwrap();
        let remaining = store.get(RULES_KEY).unwrap().unwrap();
        assert_eq!(remaining.as_array().unwrap().len(), 1);
        assert_eq!(remaining[0]["name"], "r2");
        // A failing transform, an oversized result and a corrupt stored
        // value all leave the stored value exactly as it was.
        assert!(
            store
                .update(RULES_KEY, |_| Err("2: Rule changed.".into()))
                .is_err()
        );
        assert!(
            store
                .update(RULES_KEY, |_| Ok(json!("x".repeat(MAX_KV_VALUE_BYTES))))
                .is_err()
        );
        assert_eq!(store.get(RULES_KEY).unwrap(), Some(remaining));
        store
            .db
            .execute("INSERT INTO kv VALUES('broken','not json')", &[])
            .unwrap();
        assert!(store.update("broken", |_| Ok(json!([]))).is_err());
        assert_eq!(
            store
                .db
                .query("SELECT body FROM kv WHERE key='broken'", &[])
                .unwrap(),
            ["not json"]
        );
        // A missing key is created from None, and the writer lock applies.
        store
            .update("pins", |current| {
                assert_eq!(current, None);
                Ok(json!([]))
            })
            .unwrap();
        assert_eq!(store.get("pins").unwrap(), Some(json!([])));
        let guard = store.lock().unwrap();
        assert!(
            other
                .update(RULES_KEY, |current| Ok(current.unwrap()))
                .unwrap_err()
                .starts_with("4:")
        );
        drop(guard);
    }
    #[test]
    fn lock_wait_waits_for_holder_then_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let a = Store::open(dir.path()).unwrap();
        let b = Store::open(dir.path()).unwrap();
        let guard = a.lock().unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(guard);
        });
        let waited = b.lock_wait().unwrap();
        drop(waited);
        releaser.join().unwrap();
    }
    #[test]
    fn corrupted_database_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.sqlite3");
        let bytes = b"not a database and must not be overwritten";
        std::fs::write(&path, bytes).unwrap();
        assert!(Store::open(dir.path()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    #[test]
    fn clear_refuses_while_a_run_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut run = Run {
            id: "interrupted".into(),
            time: 1,
            source: "test".into(),
            profile: None,
            undo_of: None,
            items: Vec::new(),
            status: "pending".into(),
        };
        let guard = store.lock().unwrap();
        store.record(&guard, &run, 30).unwrap();
        drop(guard);
        assert!(store.clear(false).unwrap_err().starts_with("4:"));
        assert!(store.clear(true).unwrap_err().starts_with("4:"));
        assert_eq!(store.history().unwrap().len(), 1);
        run.status = "failed".into();
        let guard = store.lock().unwrap();
        store.record(&guard, &run, 30).unwrap();
        drop(guard);
        store.clear(false).unwrap();
        assert!(store.history().unwrap().is_empty());
        // Damaged rows must not block clearing damaged history.
        store
            .db
            .execute("INSERT INTO runs (id,body) VALUES('bad','not json')", &[])
            .unwrap();
        store.clear(true).unwrap();
    }
    #[test]
    fn export_refuses_the_data_folder_and_its_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let store = Store::open(&data).unwrap();
        store
            .save_profile(None, &profile_with_setting("One"))
            .unwrap();
        let sub = data.join("sub");
        fs::create_dir(&sub).unwrap();
        for blocked in [
            data.join("profile.json"),
            sub.join("profile.json"),
            data.join("not-yet").join("deeper").join("profile.json"),
            data.clone(),
            dir.path()
                .join("outside")
                .join("..")
                .join("data")
                .join("sub")
                .join("profile.json"),
        ] {
            let error = store.export_profile("One", &blocked, true).unwrap_err();
            assert!(error.starts_with("2:"), "{blocked:?}: {error}");
            assert!(!blocked.is_file(), "{blocked:?} was written");
        }
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&sub, &link).unwrap();
            assert!(
                store
                    .export_profile("One", &link.join("profile.json"), true)
                    .unwrap_err()
                    .starts_with("2:")
            );
            assert!(!sub.join("profile.json").exists());
        }
        // Siblings, including a name that merely shares a prefix, are fine.
        for allowed in [
            dir.path().join("profile.json"),
            dir.path().join("data-backup.json"),
        ] {
            store.export_profile("One", &allowed, false).unwrap();
            assert!(allowed.is_file());
        }
        let sibling = dir.path().join("data2");
        fs::create_dir(&sibling).unwrap();
        store
            .export_profile("One", &sibling.join("profile.json"), false)
            .unwrap();
    }
    #[test]
    fn journaled_runs_are_canonicalized_and_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let item = domain::RunItem {
            before: domain::ObservedValue {
                id: "audio.volume".into(),
                target: "A".into(),
                value: json!(100),
                raw: json!(1.0),
                time: 1,
            },
            requested: json!(1.0),
            verified: None,
            status: "uncertain".into(),
            error: Some(r"3: Write failed at C:\Users\Jane Doe\secret.txt password=hunter2".into()),
        };
        let run = Run {
            id: "r1".into(),
            time: 1,
            source: "test".into(),
            profile: None,
            undo_of: None,
            items: vec![item],
            status: "uncertain".into(),
        };
        let guard = store.lock().unwrap();
        store.record(&guard, &run, 30).unwrap();
        drop(guard);
        let stored = store.history().unwrap();
        assert_eq!(stored[0].items[0].before.raw, domain::raw_scalar_value(1.0));
        assert_eq!(stored[0].items[0].requested, domain::raw_scalar_value(1.0));
        assert_eq!(
            stored[0].items[0].error.as_deref(),
            Some("3: Write failed at [redacted] password=[redacted]")
        );
        // A pre-tag, pre-redaction row with the legacy partial spelling
        // migrates on read instead of being isolated as corrupt.
        store.db.execute(
            "INSERT INTO runs (id,body) VALUES('legacy',?1)",
            &[r#"{"id":"legacy","time":1,"source":"test","profile":null,"undo_of":null,"items":[{"before":{"id":"mouse.speed","target":"user","value":10,"raw":10,"time":1},"requested":7,"verified":{"id":"mouse.speed","target":"user","value":7,"raw":7,"time":2},"status":"verified","error":null},{"before":{"id":"audio.volume","target":"A","value":100,"raw":1,"time":1},"requested":32,"verified":null,"status":"uncertain","error":"3: Failed /home/jane/secret token=abc"}],"status":"partial"}"#],
        ).unwrap();
        let history = store.history().unwrap();
        let legacy = history.iter().find(|r| r.id == "legacy").unwrap();
        assert_eq!(legacy.status, "uncertain");
        assert_eq!(legacy.items[1].before.raw, domain::raw_scalar_value(1.0));
        assert_eq!(
            legacy.items[1].error.as_deref(),
            Some("3: Failed [redacted] token=[redacted]")
        );
        assert_eq!(store.corrupt_rows().unwrap(), (0, 0));
    }
    #[test]
    fn storage_errors_carry_typed_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let guard = store.lock().unwrap();
        let run = Run {
            id: "r".into(),
            time: 1,
            source: "test".into(),
            profile: None,
            undo_of: None,
            items: Vec::new(),
            status: "failed".into(),
        };
        assert!(store.record(&guard, &run, 0).unwrap_err().starts_with("2:"));
        drop(guard);
        store
            .db
            .execute("UPDATE policy SET retention=7", &[])
            .unwrap();
        assert!(store.retention().unwrap_err().starts_with("3:"));
        store.db.execute("DELETE FROM policy", &[]).unwrap();
        assert!(store.retention().unwrap_err().starts_with("3:"));
        assert!(store.epoch().unwrap_err().starts_with("3:"));
        assert!(
            decode::<Profile>("not json".into())
                .unwrap_err()
                .starts_with("3:")
        );
    }
}
