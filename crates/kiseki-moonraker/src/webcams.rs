// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `server.webcams.*`: the cameras a front end has been told about.
//!
//! **The shim serves no video.** A camera is a pair of URLs a front end
//! puts in an `<img>` or a video element, served by whatever streams it
//! (`mjpg-streamer`, `crowsnest`, a camera's own web server). All this
//! module does is keep the list, so that a front end's camera settings
//! survive a restart — which is the whole of Moonraker's webcam
//! component too, bar the reachability test.
//!
//! Kept in the shim's data directory as `webcams.json`, replaced
//! atomically, bounded ([`MAX_WEBCAMS`] cameras, [`MAX_TEXT`] bytes a
//! field, [`MAX_EXTRA`] bytes of `extra_data`) and validated on the way
//! in: a client may otherwise fill the printer's disk, and a URL a front
//! end will put in an `<img src>` may not be a `javascript:` one.
//!
//! Moonraker keeps its cameras in its database namespace `webcams`;
//! this shim keeps its own file, so `server.database` namespace
//! `webcams` is an unrelated, ordinary namespace.

use crate::jsonrpc::RpcError;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Cameras the shim will keep.
pub const MAX_WEBCAMS: usize = 16;
/// Longest a text field may be, bytes.
pub const MAX_TEXT: usize = 512;
/// Longest `extra_data` may be, bytes of JSON.
pub const MAX_EXTRA: usize = 4096;
/// The file in the data directory.
pub const FILE: &str = "webcams.json";

/// Counts up for the generated ids.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A fresh camera id, in the shape Moonraker's (a UUID) has, so that a
/// front end that treats it as an opaque string is happy either way.
fn new_uid() -> String {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let t = crate::shim::unix_now().to_bits();
    format!(
        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
        (t >> 32) as u32,
        (t >> 16) as u16,
        t as u16 & 0xfff,
        (n >> 32) as u16 & 0xfff,
        (std::process::id() as u64) << 24 | (n & 0xff_ffff)
    )
}

/// A text field, checked and trimmed.
fn text(params: &Map<String, Value>, key: &str) -> Result<Option<String>, RpcError> {
    let Some(v) = params.get(key) else {
        return Ok(None);
    };
    let s = match v {
        Value::Null => return Ok(None),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if s.len() > MAX_TEXT {
        return Err(RpcError::bad(format!("{key} is at most {MAX_TEXT} bytes")));
    }
    if s.chars().any(char::is_control) {
        return Err(RpcError::bad(format!(
            "{key} may not hold control characters"
        )));
    }
    Ok(Some(s.trim().to_string()))
}

/// A URL a front end will put in an `<img src>` or a video element: a
/// path on the same host (`/webcam/?action=stream`) or an `http`/`https`
/// URL. Anything else — `javascript:`, `data:`, `file:` — is refused,
/// because a camera entry is something any client may write and every
/// client then loads.
fn check_url(key: &str, url: &str) -> Result<(), RpcError> {
    if url.is_empty() || url.starts_with('/') {
        return Ok(());
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(());
    }
    // A bare relative path (`webcam/?action=stream`) is a path too, as
    // long as it carries no scheme at all.
    if !url.split_once(':').is_some_and(|(s, _)| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    }) {
        return Ok(());
    }
    Err(RpcError::bad(format!(
        "{key} must be a path on this host or an http(s) URL, not {url}"
    )))
}

/// One camera, as a front end reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Webcam {
    /// Its id (the shim's own; `uid` on the wire).
    pub uid: String,
    /// Everything else, already validated, in Moonraker's field names.
    pub fields: Map<String, Value>,
}

impl Webcam {
    /// As `server.webcams.list` and `.get_item` give it.
    pub fn to_value(&self) -> Value {
        let mut o = self.fields.clone();
        o.insert("uid".into(), json!(self.uid));
        // Moonraker says where an entry came from; the shim's all come
        // from a client, which is Moonraker's `database`.
        o.insert("source".into(), json!("database"));
        Value::Object(o)
    }

    /// Its name.
    pub fn name(&self) -> &str {
        self.fields
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
}

/// The fields of a camera, from a client's parameters. `base` is the
/// camera being changed, if this is a change rather than a new one.
fn fields_of(
    params: &Map<String, Value>,
    base: Option<&Map<String, Value>>,
) -> Result<Map<String, Value>, RpcError> {
    let mut o = base.cloned().unwrap_or_default();
    let name = match text(params, "name")? {
        Some(n) if !n.is_empty() => Some(n),
        Some(_) => return Err(RpcError::bad("name may not be empty")),
        None => None,
    };
    match (name, base.is_some()) {
        (Some(n), _) => {
            o.insert("name".into(), json!(n));
        }
        (None, false) => return Err(RpcError::bad("name is required")),
        (None, true) => {}
    }
    // Moonraker requires the stream URL of a new camera.
    if base.is_none() && text(params, "stream_url")?.is_none_or(|u| u.is_empty()) {
        return Err(RpcError::bad("stream_url is required"));
    }
    for key in [
        "location",
        "service",
        "icon",
        "stream_url",
        "snapshot_url",
        "aspect_ratio",
    ] {
        if let Some(v) = text(params, key)? {
            if key.ends_with("_url") {
                check_url(key, &v)?;
            }
            o.insert(key.into(), json!(v));
        }
    }
    for key in ["enabled", "flip_horizontal", "flip_vertical"] {
        if let Some(v) = params.get(key) {
            let b = match v {
                Value::Bool(b) => *b,
                Value::String(s) => matches!(s.to_ascii_lowercase().as_str(), "true" | "1"),
                Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
                Value::Null => continue,
                other => {
                    return Err(RpcError::bad(format!(
                        "{key} must be true or false, not {other}"
                    )));
                }
            };
            o.insert(key.into(), json!(b));
        }
    }
    for (key, lo, hi) in [("target_fps", 1.0, 240.0), ("target_fps_idle", 1.0, 240.0)] {
        if let Some(v) = params.get(key).and_then(Value::as_f64) {
            if !(lo..=hi).contains(&v) {
                return Err(RpcError::bad(format!("{key} must be {lo} to {hi}")));
            }
            o.insert(key.into(), json!(v.round() as i64));
        }
    }
    if let Some(v) = params.get("rotation").and_then(Value::as_i64) {
        if !matches!(v, 0 | 90 | 180 | 270) {
            return Err(RpcError::bad("rotation must be 0, 90, 180 or 270"));
        }
        o.insert("rotation".into(), json!(v));
    }
    if let Some(v) = params.get("extra_data") {
        if v.to_string().len() > MAX_EXTRA {
            return Err(RpcError::bad(format!(
                "extra_data is at most {MAX_EXTRA} bytes"
            )));
        }
        o.insert("extra_data".into(), v.clone());
    }
    // The defaults Moonraker fills in, so that every entry has every
    // field whichever client wrote it.
    for (key, value) in [
        ("location", json!("printer")),
        ("service", json!("mjpegstreamer")),
        ("icon", json!("mdiWebcam")),
        ("enabled", json!(true)),
        ("target_fps", json!(15)),
        ("target_fps_idle", json!(5)),
        ("snapshot_url", json!("")),
        ("flip_horizontal", json!(false)),
        ("flip_vertical", json!(false)),
        ("rotation", json!(0)),
        ("aspect_ratio", json!("4:3")),
        ("extra_data", json!({})),
    ] {
        o.entry(key.to_string()).or_insert(value);
    }
    Ok(o)
}

/// The name in a camera's fields.
fn fields_name(fields: &Map<String, Value>) -> &str {
    fields.get("name").and_then(Value::as_str).unwrap_or("")
}

/// The cameras, in a file.
#[derive(Debug)]
pub struct Webcams {
    file: Mutex<Option<PathBuf>>,
    state: Mutex<Vec<Webcam>>,
}

/// Read the file (anything that does not parse starts empty, with a
/// word, as the key/value store does).
fn read_file(path: &Path) -> Vec<Webcam> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(a)) => a
            .into_iter()
            .filter_map(|v| {
                let o = v.as_object()?;
                let uid = o.get("uid")?.as_str()?.to_string();
                let mut fields = o.clone();
                fields.remove("uid");
                fields.remove("source");
                Some(Webcam { uid, fields })
            })
            .take(MAX_WEBCAMS)
            .collect(),
        _ => {
            eprintln!(
                "ks-moonraker: {}: not a list of cameras; the list starts empty",
                path.display()
            );
            Vec::new()
        }
    }
}

impl Webcams {
    /// Open the list in `dir`, reading what is there. Without a
    /// directory it is kept in memory only, until [`Webcams::use_dir`]
    /// (the default data directory is only known once the daemon has
    /// said hello).
    pub fn open(dir: Option<&Path>) -> Webcams {
        let w = Webcams {
            file: Mutex::new(None),
            state: Mutex::new(Vec::new()),
        };
        if let Some(d) = dir {
            w.use_dir(d);
        }
        w
    }

    /// Keep the list in `dir` from now on. What a client stored
    /// meanwhile wins over the file, as in the key/value store.
    pub fn use_dir(&self, dir: &Path) {
        let path = dir.join(FILE);
        let stored = read_file(&path);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for cam in stored {
            if state.len() >= MAX_WEBCAMS {
                break;
            }
            if !state.iter().any(|c| c.uid == cam.uid) {
                state.push(cam);
            }
        }
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
        if let Err(e) = self.write(&state) {
            eprintln!("ks-moonraker: {e}");
        }
    }

    /// Write the list, atomically. The caller holds the state lock, so
    /// two writers cannot swap their snapshots; a failure is for the
    /// caller to report and to undo.
    fn write(&self, cams: &[Webcam]) -> Result<(), RpcError> {
        let Some(path) = self.file.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return Ok(());
        };
        let body = Value::Array(cams.iter().map(Webcam::to_value).collect()).to_string();
        crate::write_atomic(&path, body.as_bytes()).map_err(|e| {
            RpcError::internal(format!(
                "the camera list could not be written to {}: {e}",
                path.display()
            ))
        })
    }

    /// Every camera, in the order they were added.
    pub fn list(&self) -> Vec<Webcam> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// `server.webcams.list`.
    pub fn list_value(&self) -> Value {
        json!({"webcams": self.list().iter().map(Webcam::to_value).collect::<Vec<Value>>()})
    }

    /// The camera a client's `uid` or `name` means.
    pub fn find(&self, params: &Map<String, Value>) -> Result<Webcam, RpcError> {
        let uid = params.get("uid").and_then(Value::as_str);
        let name = params.get("name").and_then(Value::as_str);
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let found = match (uid, name) {
            (Some(u), _) => state.iter().find(|c| c.uid == u),
            (None, Some(n)) => state.iter().find(|c| c.name() == n),
            (None, None) => return Err(RpcError::bad("uid or name is required")),
        };
        found
            .cloned()
            .ok_or_else(|| RpcError::not_found("no such webcam"))
    }

    /// `server.webcams.post_item`: change the camera a `uid` names, or
    /// add one. A camera with the same name as an existing one is a
    /// change of that one, as in Moonraker.
    pub fn put(&self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let uid = params
            .get("uid")
            .and_then(Value::as_str)
            .map(str::to_string);
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let at = match (&uid, &name) {
            (Some(u), _) => Some(
                state
                    .iter()
                    .position(|c| &c.uid == u)
                    .ok_or_else(|| RpcError::not_found(format!("no webcam {u}")))?,
            ),
            (None, Some(n)) => state.iter().position(|c| c.name() == n),
            (None, None) => None,
        };
        let before = state.clone();
        let cam = match at {
            Some(i) => {
                let fields = fields_of(params, Some(&state[i].fields))?;
                // Names are unique, and a front end addresses a camera
                // by name: no rename onto another camera's.
                if let Some(other) = state
                    .iter()
                    .enumerate()
                    .find(|(j, c)| *j != i && c.name() == fields_name(&fields))
                {
                    return Err(RpcError::bad(format!(
                        "Cannot rename webcam {} to {}: a webcam with the requested name \
                         already exists",
                        state[i].name(),
                        other.1.name()
                    )));
                }
                state[i].fields = fields;
                state[i].clone()
            }
            None => {
                if state.len() >= MAX_WEBCAMS {
                    return Err(RpcError::bad(format!(
                        "this shim keeps at most {MAX_WEBCAMS} webcams"
                    )));
                }
                let cam = Webcam {
                    uid: new_uid(),
                    fields: fields_of(params, None)?,
                };
                state.push(cam.clone());
                cam
            }
        };
        if let Err(e) = self.write(&state) {
            *state = before;
            return Err(e);
        }
        Ok(json!({"webcam": cam.to_value()}))
    }

    /// `server.webcams.delete_item`.
    pub fn delete(&self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let gone = self.find(params)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.clone();
        state.retain(|c| c.uid != gone.uid);
        if let Err(e) = self.write(&state) {
            *state = before;
            return Err(e);
        }
        Ok(json!({"webcam": gone.to_value()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(o) => o,
            _ => Map::new(),
        }
    }

    /// Add, change, read and delete, with the list persisted.
    #[test]
    fn a_camera_is_added_changed_and_deleted() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-cams-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cams = Webcams::open(Some(&dir));
        assert_eq!(cams.list_value(), json!({"webcams": []}));
        let added = cams
            .put(&params(json!({
                "name": "bed",
                "stream_url": "/webcam/?action=stream",
                "snapshot_url": "/webcam/?action=snapshot",
            })))
            .expect("added");
        let uid = added["webcam"]["uid"].as_str().expect("a uid").to_string();
        assert_eq!(added["webcam"]["name"], json!("bed"));
        assert_eq!(added["webcam"]["source"], json!("database"));
        assert_eq!(added["webcam"]["target_fps"], json!(15), "the defaults");
        assert_eq!(added["webcam"]["enabled"], json!(true));
        // Read it back by uid and by name.
        assert_eq!(
            cams.find(&params(json!({"uid": uid.clone()})))
                .unwrap()
                .name(),
            "bed"
        );
        assert_eq!(cams.find(&params(json!({"name": "bed"}))).unwrap().uid, uid);
        assert_eq!(
            cams.find(&params(json!({"uid": "nope"}))).unwrap_err().code,
            404
        );
        // A change by uid keeps the fields it does not name.
        let changed = cams
            .put(&params(json!({"uid": uid.clone(), "rotation": 90})))
            .expect("changed");
        assert_eq!(changed["webcam"]["rotation"], json!(90));
        assert_eq!(changed["webcam"]["name"], json!("bed"));
        assert_eq!(cams.list().len(), 1, "it is the same camera");
        // A second post of the same name changes that camera too.
        cams.put(&params(json!({"name": "bed", "icon": "mdiPrinter"})))
            .expect("changed");
        assert_eq!(cams.list().len(), 1);
        // It survives a restart.
        let again = Webcams::open(Some(&dir));
        let read = again.find(&params(json!({"name": "bed"}))).expect("stored");
        assert_eq!(read.uid, uid);
        assert_eq!(read.fields["rotation"], json!(90));
        assert_eq!(read.fields["icon"], json!("mdiPrinter"));
        // And is deleted.
        let gone = again.delete(&params(json!({"uid": uid}))).expect("deleted");
        assert_eq!(gone["webcam"]["name"], json!("bed"));
        assert_eq!(again.list_value(), json!({"webcams": []}));
        assert_eq!(Webcams::open(Some(&dir)).list().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a hostile or careless client sends.
    #[test]
    fn a_camera_is_validated_and_the_list_is_bounded() {
        let cams = Webcams::open(None);
        assert!(cams.put(&params(json!({}))).is_err(), "name is required");
        assert!(cams.put(&params(json!({"name": ""}))).is_err());
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
        ] {
            let e = cams
                .put(&params(json!({"name": "x", "stream_url": url})))
                .expect_err("refused");
            assert!(e.message.contains("http(s) URL"), "{url}: {e}");
        }
        // A path, a relative path and an http URL are all fine.
        for url in [
            "/webcam/?action=stream",
            "webcam/?action=stream",
            "http://pi.local:8080/stream",
        ] {
            cams.put(&params(json!({"name": url, "stream_url": url})))
                .unwrap_or_else(|e| panic!("{url}: {e}"));
        }
        assert!(
            cams.put(&params(
                json!({"name": "y", "stream_url": "/s", "rotation": 45})
            ))
            .is_err()
        );
        assert!(
            cams.put(&params(
                json!({"name": "y", "stream_url": "/s", "target_fps": 0})
            ))
            .is_err()
        );
        assert!(
            cams.put(&params(json!({
                "name": "y",
                "extra_data": {"x": "y".repeat(MAX_EXTRA)}
            })))
            .is_err()
        );
        assert!(
            cams.put(&params(json!({"name": "z".repeat(MAX_TEXT + 1)})))
                .is_err()
        );
        assert!(
            cams.put(&params(json!({"name": "a\nb"}))).is_err(),
            "control characters"
        );
        // The list is bounded.
        while cams.list().len() < MAX_WEBCAMS {
            let n = cams.list().len();
            cams.put(&params(
                json!({"name": format!("cam{n}"), "stream_url": "/s"}),
            ))
            .expect("added");
        }
        let e = cams
            .put(&params(json!({"name": "one too many", "stream_url": "/s"})))
            .expect_err("bounded");
        assert!(e.message.contains("at most"), "{e}");
        // A change of one that is there still works at the bound.
        let last = cams.list().last().expect("a camera").name().to_string();
        assert!(
            cams.put(&params(json!({"name": last, "rotation": 180})))
                .is_ok()
        );
    }

    /// A rename onto another camera's name is refused, as Moonraker does.
    #[test]
    fn a_rename_keeps_the_names_unique() {
        let cams = Webcams::open(None);
        let bed = cams
            .put(&params(json!({"name": "bed", "stream_url": "/a"})))
            .unwrap();
        cams.put(&params(json!({"name": "hotend", "stream_url": "/b"})))
            .unwrap();
        let uid = bed["webcam"]["uid"].as_str().unwrap().to_string();
        let e = cams
            .put(&params(json!({"uid": uid.clone(), "name": "hotend"})))
            .expect_err("refused");
        assert_eq!(e.code, 400);
        assert!(e.message.contains("already exists"), "{e}");
        let names: Vec<String> = cams.list().iter().map(|c| c.name().to_string()).collect();
        assert_eq!(names, vec!["bed", "hotend"], "nothing changed");
        // Renaming to a free name, and to its own, is fine.
        cams.put(&params(json!({"uid": uid.clone(), "name": "bed"})))
            .unwrap();
        cams.put(&params(json!({"uid": uid, "name": "bed2"})))
            .unwrap();
    }

    /// A list that cannot be written is an error to the client and is
    /// not kept in memory either.
    #[test]
    fn a_failed_write_is_reported_and_undone() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-camfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cams = Webcams::open(Some(&dir));
        let a = cams
            .put(&params(json!({"name": "a", "stream_url": "/a"})))
            .unwrap();
        let uid = a["webcam"]["uid"].as_str().unwrap().to_string();
        // The directory goes away: every later write fails.
        std::fs::remove_dir_all(&dir).unwrap();
        let e = cams
            .put(&params(json!({"name": "b", "stream_url": "/b"})))
            .expect_err("not saved");
        assert_eq!(e.code, 500, "{e}");
        let e = cams
            .put(&params(json!({"uid": uid.clone(), "rotation": 90})))
            .expect_err("not saved");
        assert_eq!(e.code, 500, "{e}");
        assert!(cams.delete(&params(json!({"uid": uid}))).is_err());
        let list = cams.list();
        assert_eq!(list.len(), 1, "the list is as it was");
        assert_eq!(list[0].name(), "a");
        assert_eq!(list[0].fields["rotation"], json!(0));
    }

    /// Moonraker's defaults: `mjpegstreamer`, and a stream URL is
    /// required of a new camera.
    #[test]
    fn the_defaults_and_the_required_stream_url_are_moonrakers() {
        let cams = Webcams::open(None);
        let e = cams
            .put(&params(json!({"name": "x"})))
            .expect_err("needs a URL");
        assert!(e.message.contains("stream_url"), "{e}");
        let v = cams
            .put(&params(json!({"name": "x", "stream_url": "/s"})))
            .unwrap();
        assert_eq!(v["webcam"]["service"], json!("mjpegstreamer"));
    }

    /// Two cameras never share an id.
    #[test]
    fn ids_are_unique() {
        let cams = Webcams::open(None);
        let mut seen = Vec::new();
        for i in 0..MAX_WEBCAMS {
            let v = cams
                .put(&params(
                    json!({"name": format!("c{i}"), "stream_url": "/s"}),
                ))
                .unwrap();
            let uid = v["webcam"]["uid"].as_str().unwrap().to_string();
            assert!(!seen.contains(&uid), "{uid} twice");
            seen.push(uid);
        }
    }
}
