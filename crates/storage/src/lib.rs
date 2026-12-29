//! Per-user SQLite persistence. Every mutation is serialized with the same OS
//! file lock that protects provider writes. Read-only clients can still inspect history.
pub mod portable;
mod sqlite;
use domain::{Profile, Run, normalize, validate_profile, validate_run};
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

pub struct Store {
    db: Db,
    dir: PathBuf,
}

fn encode<T: Serialize>(v: &T) -> Result<String, String> {
    serde_json::to_string(v).map_err(|_| "Could not serialize local data.".into())
}
fn decode<T: DeserializeOwned>(s: String) -> Result<T, String> {
    serde_json::from_str(&s)
        .map_err(|_| "Invalid local data. Back up the data folder before restoring it.".into())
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
                        "Unrecognized database. Back up the data folder before restoring it."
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
                "Unsupported database version. Open it with a compatible app version.".into(),
            );
        }
        if db.query("PRAGMA quick_check(1)", &[])? != ["ok"] {
            return Err("Damaged database. Restore a backup before applying changes.".into());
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
    pub fn put(&self, key: &str, value: &Value) -> Result<(), String> {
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
        let _guard = self.lock()?;
        self.db
            .execute("INSERT OR REPLACE INTO kv VALUES(?1,?2)", &[key, &body])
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
            match decode::<Run>(row).and_then(|r| validate_run(&r).map(|()| r)) {
                Ok(run) => good.push(run),
                Err(_) => corrupt += 1,
            }
        }
        Ok((good, corrupt))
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
    pub fn save_profile(&self, old: Option<&str>, profile: &Profile) -> Result<(), String> {
        validate_profile(profile, false)?;
        let key = normalize(&profile.name);
        let mut profile = profile.clone();
        profile.name = profile.name.trim().to_owned();
        let _guard = self.lock()?;
        self.db.transaction(|| {
            if let Some(old) = old {
                self.profile(old)?;
                self.db
                    .execute("DELETE FROM profiles WHERE key=?1", &[&normalize(old)])?;
            }
            if !self
                .db
                .query("SELECT key FROM profiles WHERE key=?1", &[&key])?
                .is_empty()
            {
                return Err("2: A profile with this name already exists.".into());
            }
            let count = self.db.query("SELECT COUNT(*) FROM profiles", &[])?;
            if count
                .first()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0)
                >= MAX_PROFILES
            {
                return Err("2: Too many profiles.".into());
            }
            self.db.execute(
                "INSERT INTO profiles VALUES(?1,?2)",
                &[&key, &encode(&profile)?],
            )
        })
    }
    pub fn delete_profile(&self, name: &str) -> Result<(), String> {
        let _guard = self.lock()?;
        self.profile(name)?;
        self.db
            .execute("DELETE FROM profiles WHERE key=?1", &[&normalize(name)])
    }
    pub fn export_profile(&self, name: &str, path: &Path, overwrite: bool) -> Result<(), String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
            && fs::canonicalize(parent).ok() == fs::canonicalize(&self.dir).ok()
        {
            return Err("2: Choose a destination outside the app data folder.".into());
        }
        portable::write(&self.profile(name)?, path, overwrite)
    }
    pub fn history(&self) -> Result<Vec<Run>, String> {
        Ok(self.scan_history()?.0)
    }
    /// Rewriting a run updates it in place. Keep insert order even across clock changes.
    pub fn record(&self, _guard: &WriteGuard, run: &Run, retention: usize) -> Result<(), String> {
        if retention == 0 {
            return Err("History is disabled.".into());
        }
        validate_run(run)?;
        self.db.transaction(||{
            self.db.execute("INSERT INTO runs (id,body) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",&[&run.id,&encode(run)?])?;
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
                _ => Err("Invalid retention policy.".into()),
            },
            _ => Err("Missing retention policy.".into()),
        }
    }
    pub fn epoch(&self) -> Result<u64, String> {
        self.db
            .query("SELECT epoch FROM policy", &[])?
            .first()
            .and_then(|s| s.parse().ok())
            .ok_or("Invalid history epoch.".into())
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
}
