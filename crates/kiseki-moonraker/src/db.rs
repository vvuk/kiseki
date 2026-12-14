// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `server.database.*`: the key/value store a front end keeps its
//! settings in. One JSON file in the shim's data directory, replaced
//! atomically; dotted or array keys address members inside a namespace.
//!
//! Reserved names, as in Moonraker: `moonraker` may be read but not
//! written (the shim fills it with what it knows about itself), and
//! `database` is refused entirely.

use crate::jsonrpc::RpcError;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Namespace clients may read but not write.
pub const PROTECTED: &str = "moonraker";
/// Namespace clients may not touch at all.
pub const FORBIDDEN: &str = "database";
/// Longest value a client may store, bytes of JSON (a front end keeps
/// settings here, not files).
pub const MAX_VALUE: usize = 1 << 20;
/// Longest the whole store may become, bytes of JSON. Nothing bounds how
/// many keys a client may make, and the file is on the printer's own
/// disk, so the store as a whole is bounded too.
pub const MAX_TOTAL: usize = 8 << 20;

/// Read the store's file. A file that does not parse is **kept**, as
/// `database.json.bad`, and reported: the next write would otherwise
/// overwrite a front end's settings without a word (review finding 9).
fn read_file(path: &Path) -> Map<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(o)) => o,
        other => {
            let bad = path.with_extension("json.bad");
            let why = match other {
                Ok(_) => "it is not a JSON object".to_string(),
                Err(e) => e.to_string(),
            };
            match std::fs::rename(path, &bad) {
                Ok(()) => eprintln!(
                    "ks-moonraker: {}: {why}; it was kept as {} and the store starts empty",
                    path.display(),
                    bad.display()
                ),
                Err(e) => eprintln!(
                    "ks-moonraker: {}: {why}; it could not be kept aside ({e}) \
                     and the store starts empty",
                    path.display()
                ),
            }
            Map::new()
        }
    }
}

/// Add what `from` has and `into` has not, member by member; a member
/// `into` already holds is kept (what is in memory wins over the file).
fn merge_under(into: &mut Value, from: &Value) {
    let (Value::Object(held), Value::Object(stored)) = (into, from) else {
        return;
    };
    for (key, value) in stored {
        match held.get_mut(key) {
            Some(mine) => merge_under(mine, value),
            None => {
                held.insert(key.clone(), value.clone());
            }
        }
    }
}

/// A key as a list of members: `"a.b"` and `["a","b"]` are the same key.
pub fn key_path(key: &Value) -> Result<Vec<String>, RpcError> {
    match key {
        Value::Null => Ok(Vec::new()),
        Value::String(s) if s.is_empty() => Ok(Vec::new()),
        Value::String(s) => Ok(s.split('.').map(str::to_string).collect()),
        Value::Array(a) => a
            .iter()
            .map(|k| match k {
                Value::String(s) => Ok(s.clone()),
                other => Ok(other.to_string()),
            })
            .collect(),
        other => Err(RpcError::bad(format!(
            "key must be a string or an array of strings, not {other}"
        ))),
    }
}

/// The value at `path` inside `root`.
pub fn get_path<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut at = root;
    for member in path {
        at = at.get(member)?;
    }
    Some(at)
}

/// Put `value` at `path` inside `root`, making the objects on the way.
pub fn set_path(root: &mut Value, path: &[String], value: Value) -> Result<(), RpcError> {
    let Some((last, parents)) = path.split_last() else {
        *root = value;
        return Ok(());
    };
    let mut at = root;
    for member in parents {
        if !at.is_object() {
            *at = Value::Object(Map::new());
        }
        let members = at
            .as_object_mut()
            .ok_or_else(|| RpcError::internal("the key could not be made"))?;
        at = members
            .entry(member.clone())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    if !at.is_object() {
        *at = Value::Object(Map::new());
    }
    at.as_object_mut()
        .ok_or_else(|| RpcError::internal("the key could not be made"))?
        .insert(last.clone(), value);
    Ok(())
}

/// Take the value at `path` out of `root`.
pub fn del_path(root: &mut Value, path: &[String]) -> Option<Value> {
    let (last, parents) = path.split_last()?;
    let mut at = root;
    for member in parents {
        at = at.as_object_mut()?.get_mut(member)?;
    }
    at.as_object_mut()?.remove(last)
}

/// The store: namespaces by name, in a file.
///
/// The file is written while the state lock is held, so two posts at
/// once can never write their snapshots in the wrong order (review
/// finding 9): the file always holds what the last writer saw.
#[derive(Debug)]
pub struct Db {
    file: Mutex<Option<PathBuf>>,
    state: Mutex<Map<String, Value>>,
}

impl Db {
    /// Open the store in `dir` (`<dir>/database.json`), reading what is
    /// there. Without a directory it is kept in memory only, until
    /// [`Db::use_dir`].
    pub fn open(dir: Option<&Path>) -> Db {
        let db = Db {
            file: Mutex::new(None),
            state: Mutex::new(Map::new()),
        };
        if let Some(d) = dir {
            db.use_dir(d);
        }
        db
    }

    /// Keep the store in `dir` from now on, reading whatever is already
    /// there (anything held in memory wins) and writing it once. With the
    /// default data directory the directory's name comes from the
    /// daemon's hello, so it is only known once the daemon has been
    /// reached (`crate::shim::Shim::daemon_up`).
    pub fn use_dir(&self, dir: &Path) {
        let path = dir.join("database.json");
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if file.as_deref() == Some(path.as_path()) {
            return;
        }
        let stored = read_file(&path);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (namespace, value) in stored {
            // The shim owns these two and fills them itself.
            if namespace == PROTECTED || namespace == FORBIDDEN {
                continue;
            }
            match state.get_mut(&namespace) {
                // What a client stored before the directory was known
                // wins over what is on disk.
                Some(held) => merge_under(held, &value),
                None => {
                    state.insert(namespace, value);
                }
            }
        }
        *file = Some(path);
        if let Ok(bytes) = serde_json::to_vec_pretty(&*state) {
            let _ = Db::write(file.as_deref(), &bytes);
        }
    }

    /// Where the store is kept, if anywhere.
    pub fn file(&self) -> Option<PathBuf> {
        self.file.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Read the state. Only the state lock: a read never queues behind a
    /// write's file work.
    fn with<T>(&self, f: impl FnOnce(&mut Map<String, Value>) -> T) -> T {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// Change `namespace` and write the file, both under the locks, so
    /// two changes at once cannot write their states in the wrong order.
    ///
    /// The store is serialised **once**: those bytes are measured
    /// against [`MAX_TOTAL`] and then written. A change that is too
    /// large, or that could not be written, leaves neither the file nor
    /// memory changed — only the one namespace is kept aside for that,
    /// not the whole store.
    fn change<T>(
        &self,
        namespace: &str,
        f: impl FnOnce(&mut Map<String, Value>) -> Result<T, RpcError>,
    ) -> Result<T, RpcError> {
        let file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.get(namespace).cloned();
        let restore = |state: &mut Map<String, Value>| match &before {
            Some(v) => {
                state.insert(namespace.to_string(), v.clone());
            }
            None => {
                state.remove(namespace);
            }
        };
        let out = match f(&mut state) {
            Ok(v) => v,
            Err(e) => {
                restore(&mut state);
                return Err(e);
            }
        };
        let bytes = match serde_json::to_vec_pretty(&*state) {
            Ok(b) => b,
            Err(e) => {
                restore(&mut state);
                return Err(RpcError::internal(format!(
                    "the database could not be written: {e}"
                )));
            }
        };
        // The store as a whole is bounded: a client may make as many
        // keys as it likes, on the printer's own disk.
        if bytes.len() > MAX_TOTAL {
            restore(&mut state);
            return Err(RpcError::new(
                413,
                format!("the store would be larger than {MAX_TOTAL} bytes"),
            ));
        }
        match Db::write(file.as_deref(), &bytes) {
            Ok(()) => Ok(out),
            Err(e) => {
                // The file is the store: a change that could not be
                // written is not kept in memory either.
                restore(&mut state);
                Err(e)
            }
        }
    }

    /// Write `bytes` as the file (atomically: a temporary file, then a
    /// rename).
    fn write(file: Option<&Path>, bytes: &[u8]) -> Result<(), RpcError> {
        let Some(file) = file else {
            return Ok(());
        };
        let tmp = file.with_extension("json.new");
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                RpcError::internal(format!("{}: {e}", file.display()))
            })
    }

    /// The namespaces a client may see.
    pub fn namespaces(&self) -> Vec<String> {
        self.with(|s| s.keys().filter(|n| *n != FORBIDDEN).cloned().collect())
    }

    /// Fill (or replace) a namespace the shim owns, without the checks a
    /// client gets.
    pub fn set_own(&self, namespace: &str, value: Value) {
        let _ = self.change(namespace, |s| {
            s.insert(namespace.to_string(), value);
            Ok(())
        });
    }

    fn check(namespace: &str, write: bool) -> Result<(), RpcError> {
        if namespace.is_empty() {
            return Err(RpcError::bad("namespace must be given"));
        }
        if namespace == FORBIDDEN {
            return Err(RpcError::bad(format!("namespace {FORBIDDEN} is reserved")));
        }
        if write && namespace == PROTECTED {
            return Err(RpcError::bad(format!(
                "namespace {PROTECTED} may be read but not written"
            )));
        }
        Ok(())
    }

    /// `server.database.get_item`: a key, or the whole namespace.
    pub fn get(&self, namespace: &str, key: &Value) -> Result<Value, RpcError> {
        Db::check(namespace, false)?;
        let path = key_path(key)?;
        self.with(|s| {
            let root = s
                .get(namespace)
                .ok_or_else(|| RpcError::not_found(format!("namespace {namespace} not found")))?;
            let value = get_path(root, &path).ok_or_else(|| {
                RpcError::not_found(format!("key {} not found in {namespace}", path.join(".")))
            })?;
            Ok(json!({"namespace": namespace, "key": key, "value": value.clone()}))
        })
    }

    /// `server.database.post_item`.
    pub fn post(&self, namespace: &str, key: &Value, value: Value) -> Result<Value, RpcError> {
        Db::check(namespace, true)?;
        let path = key_path(key)?;
        if path.is_empty() {
            return Err(RpcError::bad("key must be given"));
        }
        if serde_json::to_string(&value).map_or(0, |s| s.len()) > MAX_VALUE {
            return Err(RpcError::new(
                413,
                format!("the value is larger than {MAX_VALUE} bytes"),
            ));
        }
        self.change(namespace, |s| {
            let root = s
                .entry(namespace.to_string())
                .or_insert(Value::Object(Map::new()));
            set_path(root, &path, value.clone())
        })?;
        Ok(json!({"namespace": namespace, "key": key, "value": value}))
    }

    /// `server.database.delete_item`.
    pub fn delete(&self, namespace: &str, key: &Value) -> Result<Value, RpcError> {
        Db::check(namespace, true)?;
        let path = key_path(key)?;
        if path.is_empty() {
            return Err(RpcError::bad("key must be given"));
        }
        let value = self.change(namespace, |s| {
            let root = s
                .get_mut(namespace)
                .ok_or_else(|| RpcError::not_found(format!("namespace {namespace} not found")))?;
            del_path(root, &path).ok_or_else(|| {
                RpcError::not_found(format!("key {} not found in {namespace}", path.join(".")))
            })
        })?;
        Ok(json!({"namespace": namespace, "key": key, "value": value}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> Value {
        Value::String(k.into())
    }

    #[test]
    fn a_dotted_key_and_an_array_key_are_the_same() {
        assert_eq!(key_path(&key("a.b.c")).unwrap(), ["a", "b", "c"]);
        assert_eq!(key_path(&json!(["a", "b"])).unwrap(), ["a", "b"]);
        assert!(key_path(&Value::Null).unwrap().is_empty());
        assert!(key_path(&json!(3)).is_err());
    }

    #[test]
    fn values_nest_and_come_back() {
        let db = Db::open(None);
        db.post("fluidd", &key("uiSettings.theme"), json!("dark"))
            .expect("stored");
        db.post("fluidd", &key("uiSettings.size"), json!(12))
            .expect("stored");
        let got = db.get("fluidd", &key("uiSettings")).expect("read");
        assert_eq!(got["value"], json!({"theme": "dark", "size": 12}));
        assert_eq!(
            db.get("fluidd", &key("uiSettings.theme")).unwrap()["value"],
            json!("dark")
        );
        // The whole namespace.
        assert_eq!(
            db.get("fluidd", &Value::Null).unwrap()["value"]["uiSettings"]["size"],
            json!(12)
        );
        let gone = db
            .delete("fluidd", &key("uiSettings.theme"))
            .expect("deleted");
        assert_eq!(gone["value"], json!("dark"));
        assert!(db.get("fluidd", &key("uiSettings.theme")).is_err());
        assert_eq!(db.namespaces(), vec!["fluidd".to_string()]);
    }

    #[test]
    fn missing_things_are_not_found() {
        let db = Db::open(None);
        assert_eq!(db.get("nope", &Value::Null).unwrap_err().code, 404);
        db.post("x", &key("a"), json!(1)).unwrap();
        assert_eq!(db.get("x", &key("b")).unwrap_err().code, 404);
        assert_eq!(db.delete("x", &key("b")).unwrap_err().code, 404);
        assert_eq!(db.post("x", &Value::Null, json!(1)).unwrap_err().code, 400);
    }

    #[test]
    fn the_reserved_namespaces_are_enforced() {
        let db = Db::open(None);
        db.set_own(PROTECTED, json!({"version": "x"}));
        assert_eq!(
            db.get(PROTECTED, &key("version")).unwrap()["value"],
            json!("x")
        );
        assert_eq!(
            db.post(PROTECTED, &key("a"), json!(1)).unwrap_err().code,
            400
        );
        assert_eq!(db.delete(PROTECTED, &key("a")).unwrap_err().code, 400);
        assert_eq!(db.get(FORBIDDEN, &Value::Null).unwrap_err().code, 400);
        assert_eq!(
            db.post(FORBIDDEN, &key("a"), json!(1)).unwrap_err().code,
            400
        );
    }

    #[test]
    fn the_file_is_written_and_read_again() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let db = Db::open(Some(&dir));
            db.post("mainsail", &key("a.b"), json!([1, 2])).unwrap();
        }
        let db = Db::open(Some(&dir));
        assert_eq!(
            db.get("mainsail", &key("a.b")).unwrap()["value"],
            json!([1, 2])
        );
        assert!(
            !dir.join("database.json.new").exists(),
            "the temporary file is gone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_value_is_refused() {
        let db = Db::open(None);
        let big = "x".repeat(MAX_VALUE + 10);
        assert_eq!(db.post("x", &key("k"), json!(big)).unwrap_err().code, 413);
    }

    #[test]
    fn the_store_as_a_whole_is_bounded() {
        let db = Db::open(None);
        let chunk = "y".repeat(MAX_VALUE - 100);
        let mut refused = None;
        for i in 0..20 {
            if let Err(e) = db.post("big", &key(&format!("k{i}")), json!(chunk)) {
                refused = Some(e);
                break;
            }
        }
        let e = refused.expect("a client cannot grow the store without limit");
        assert_eq!(e.code, 413, "{}", e.message);
        // What was already there is still readable.
        assert!(db.get("big", &key("k0")).is_ok());
    }

    /// A directory given after the store was opened (the default data
    /// directory, whose name comes from the daemon's hello) is taken up,
    /// with what is already there and what is in memory
    /// (review finding 4).
    #[test]
    fn a_directory_given_later_is_used_and_what_is_there_is_read() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-db-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Something a run before left behind.
        {
            let first = Db::open(Some(&dir));
            first.post("fluidd", &key("old"), json!(1)).unwrap();
        }
        let db = Db::open(None);
        assert_eq!(db.file(), None, "memory only until a directory is known");
        db.post("fluidd", &key("fresh"), json!(2)).unwrap();
        db.use_dir(&dir);
        assert_eq!(db.file(), Some(dir.join("database.json")));
        assert_eq!(
            db.get("fluidd", &key("old")).unwrap()["value"],
            json!(1),
            "what was on disk is read"
        );
        db.post("fluidd", &key("later"), json!(3)).unwrap();
        // Everything survives the shim being restarted.
        let again = Db::open(Some(&dir));
        for (k, v) in [("old", 1), ("fresh", 2), ("later", 3)] {
            assert_eq!(
                again.get("fluidd", &key(k)).unwrap()["value"],
                json!(v),
                "{k} was persisted"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_does_not_parse_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-db-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("database.json"), "{not json").unwrap();
        let db = Db::open(Some(&dir));
        assert!(db.namespaces().is_empty());
        assert!(
            dir.join("database.json.bad").exists(),
            "the unreadable file is kept, not overwritten in silence"
        );
        db.post("x", &key("a"), json!(1)).unwrap();
        assert!(dir.join("database.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two clients posting at once: both values are in the file, whatever
    /// order they ran in (review finding 9: the snapshot was written
    /// outside the lock, so the older one could land last).
    // Real threads, racing on a real file: no virtual world takes part.
    #[allow(clippy::disallowed_methods)]
    #[test]
    fn two_posts_at_once_both_reach_the_file() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-db-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let db = std::sync::Arc::new(Db::open(Some(&dir)));
            let threads: Vec<_> = (0..4)
                .map(|t| {
                    let db = db.clone();
                    std::thread::spawn(move || {
                        for i in 0..25 {
                            db.post("fluidd", &key(&format!("t{t}.k{i}")), json!(i))
                                .expect("stored");
                        }
                    })
                })
                .collect();
            for h in threads {
                h.join().expect("joined");
            }
        }
        let again = Db::open(Some(&dir));
        for t in 0..4 {
            for i in 0..25 {
                assert_eq!(
                    again
                        .get("fluidd", &key(&format!("t{t}.k{i}")))
                        .unwrap_or_else(|e| panic!("t{t}.k{i}: {}", e.message))["value"],
                    json!(i)
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
