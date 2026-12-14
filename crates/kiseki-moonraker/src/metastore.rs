// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The metadata of the G-code files: what [`crate::meta`] read out of
//! them, kept in the shim's own data directory so a file is parsed once.
//!
//! * **Bounded reads**: the first [`meta::HEAD_BYTES`] and the last
//!   [`meta::TAIL_BYTES`] of a file, never the whole thing (a G-code
//!   file is far larger than the memory of the machine serving it).
//! * **One parse at a time** ([`MetaStore::parsing`]): a request that
//!   needs a parse waits behind the one running rather than every
//!   connection reading a megabyte at once.
//! * **Cached by name, size and modification time**: a file that was
//!   replaced is parsed again, as `server.files.metascan` forces.
//! * The thumbnails are written as files in the data directory, and
//!   served under the path Moonraker uses, `gcodes/.thumbs/<file>`
//!   ([`crate::server`]).
//!
//! The cache is bounded ([`MAX_ENTRIES`]) and the least recently used
//! entry is dropped with its thumbnails, so a store of thousands of
//! files cannot fill the printer's disk through this.

use crate::files::Files;
use crate::jsonrpc::RpcError;
use crate::meta;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Files whose metadata is kept.
pub const MAX_ENTRIES: usize = 128;
/// Where the thumbnails are kept inside the shim's data directory.
pub const THUMB_DIR: &str = "thumbs";
/// What a front end sees as the thumbnails' directory inside the
/// `gcodes` root, as Moonraker names it.
pub const THUMBS: &str = ".thumbs";

/// One file's metadata as it was parsed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// The file's size when it was parsed.
    pub size: u64,
    /// Its modification time when it was parsed, UNIX seconds.
    pub modified: f64,
    /// The metadata fields (Moonraker's names), thumbnails included.
    pub fields: Map<String, Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    /// By file name.
    entries: BTreeMap<String, Entry>,
    /// Least recently used first.
    order: Vec<String>,
}

impl Cache {
    /// Mark `name` as the most recently used.
    fn touch(&mut self, name: &str) {
        self.order.retain(|n| n != name);
        self.order.push(name.to_string());
    }
}

/// The metadata of every file the shim has looked at.
#[derive(Debug)]
pub struct MetaStore {
    dir: Mutex<Option<PathBuf>>,
    state: Mutex<Cache>,
    /// Held while a file is being read and parsed, so that several
    /// clients asking at once do not each read a megabyte.
    parsing: Mutex<()>,
    /// Held across serialising and renaming the cache file, so two
    /// writers cannot publish out of order.
    write_lock: Mutex<()>,
}

/// A name safe to use as a file name: everything else becomes `_` (a dot
/// too, so no stem holds `..`, which the thumbnail route refuses).
fn safe_stem(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    stem.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect()
}

/// A short digest of some text (FNV-1a), to tell two file names apart
/// whose safe stems are the same.
fn digest(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// The `uuid` field: a front end uses it to tell one version of a file's
/// metadata from another, so it is a digest of what was parsed, in the
/// shape of a UUID.
fn uuid_of(name: &str, size: u64, modified: f64) -> String {
    let a = digest(&format!("{name}:{size}:{modified}"));
    let b = digest(&format!("{modified}:{size}:{name}"));
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xffff,
        b >> 48,
        b & 0xffff_ffff_ffff
    )
}

/// The head and the tail of a file, as text, without reading the whole
/// of it.
fn read_ends(path: &Path, size: u64) -> std::io::Result<(String, String)> {
    let mut file = std::fs::File::open(path)?;
    let head_len = (size as usize).min(meta::HEAD_BYTES);
    let mut head = vec![0u8; head_len];
    file.read_exact(&mut head)?;
    let mut tail = Vec::new();
    if size > meta::HEAD_BYTES as u64 {
        // Whatever the head did not reach, up to the tail's length. For a
        // file just over the head the two overlap, which is harmless (the
        // tail wins, and says the same) and loses no line at the seam.
        let tail_len = (size as usize).min(meta::TAIL_BYTES);
        file.seek(SeekFrom::End(-(tail_len as i64)))?;
        tail.resize(tail_len, 0);
        file.read_exact(&mut tail)?;
    } else if head.last().is_some_and(|b| *b != b'\n') {
        // The head is the whole file; `parse` drops the head's last line
        // as possibly cut, so end a last line without a newline.
        head.push(b'\n');
    }
    Ok((
        String::from_utf8_lossy(&head).into_owned(),
        String::from_utf8_lossy(&tail).into_owned(),
    ))
}

/// Delete every file in the image directory that no entry of `cache`
/// lists.
fn sweep_thumbs(dir: &Path, cache: &Cache) {
    let kept: std::collections::HashSet<String> = cache
        .entries
        .values()
        .flat_map(|e| thumbs_of(&e.fields))
        .filter_map(|t| t.file)
        .collect();
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if !kept.contains(&name) && item.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(item.path());
        }
    }
}

impl MetaStore {
    /// A store kept in `dir`, reading what is already there.
    pub fn open(dir: Option<&Path>) -> MetaStore {
        let store = MetaStore {
            dir: Mutex::new(None),
            state: Mutex::new(Cache::default()),
            parsing: Mutex::new(()),
            write_lock: Mutex::new(()),
        };
        if let Some(d) = dir {
            store.use_dir(d);
        }
        store
    }

    /// Keep the store in `dir` from now on (with the default data
    /// directory this is only known once the daemon has said hello, as
    /// for the key/value store). An entry whose thumbnail files are gone
    /// is dropped, so the file is parsed again rather than a front end
    /// being shown a missing image.
    pub fn use_dir(&self, dir: &Path) {
        let mut held = self.dir.lock().unwrap_or_else(|e| e.into_inner());
        if held.as_deref() == Some(dir) {
            return;
        }
        let _ = std::fs::create_dir_all(dir.join(THUMB_DIR));
        let mut cache: Cache = std::fs::read_to_string(dir.join("metadata.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let names: Vec<String> = cache.entries.keys().cloned().collect();
        for name in names {
            let missing = cache.entries.get(&name).is_some_and(|e| {
                thumbs_of(&e.fields).iter().any(|t| {
                    !t.file
                        .as_ref()
                        .is_some_and(|f| dir.join(THUMB_DIR).join(f).is_file())
                })
            });
            if missing {
                cache.entries.remove(&name);
            }
        }
        cache.order.retain(|n| cache.entries.contains_key(n));
        for name in cache.entries.keys() {
            if !cache.order.contains(name) {
                cache.order.push(name.clone());
            }
        }
        // Nothing but what an entry lists stays in the image directory:
        // what a lost or unreadable cache file orphaned goes.
        sweep_thumbs(&dir.join(THUMB_DIR), &cache);
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = cache;
        *held = Some(dir.to_path_buf());
        // Not `write`: that would take the directory lock this holds.
        self.write_to(&dir.join("metadata.json"));
    }

    /// Where the store is kept, if anywhere.
    pub fn dir(&self) -> Option<PathBuf> {
        self.dir.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Write the cache's file (atomically: a temporary file, then a
    /// rename). A failure is reported and nothing else: the metadata is
    /// a cache, and losing it costs one parse.
    fn write(&self) {
        let Some(dir) = self.dir() else { return };
        self.write_to(&dir.join("metadata.json"));
    }

    /// The same, to a path the caller already knows (so a caller holding
    /// the directory lock does not take it again).
    fn write_to(&self, path: &Path) {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match serde_json::to_vec(&*state) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("ks-moonraker: the metadata cache could not be written: {e}");
                    return;
                }
            }
        };
        if let Err(e) = crate::write_atomic(path, &bytes) {
            eprintln!("ks-moonraker: {}: {e}", path.display());
        }
    }

    /// The metadata held for `name`, whatever its age (no file is read).
    /// This is what the parts that must not block use: the view's layer
    /// count, a listing with `extended`, a history entry.
    pub fn cached(&self, name: &str) -> Option<Map<String, Value>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let fields = state.entries.get(name).map(|e| e.fields.clone())?;
        state.touch(name);
        Some(fields)
    }

    /// The layer count of `name`, if it was parsed
    /// (`print_stats.info.total_layer`).
    pub fn layer_count(&self, name: &str) -> Option<u64> {
        self.cached(name)?.get("layer_count")?.as_u64()
    }

    /// The metadata of `name`, parsing the file when the cache has
    /// nothing fresh (or when `force`, as `server.files.metascan`).
    pub fn metadata(
        &self,
        files: &Files,
        name: &str,
        force: bool,
    ) -> Result<Map<String, Value>, RpcError> {
        let entry = files.entry(name)?;
        if !force && let Some(fields) = self.fresh(name, entry.size, entry.modified) {
            return Ok(fields);
        }
        let path = files.path_of(name)?;
        // One parse at a time; a second asker finds the answer waiting.
        let _parsing = self.parsing.lock().unwrap_or_else(|e| e.into_inner());
        if !force && let Some(fields) = self.fresh(name, entry.size, entry.modified) {
            return Ok(fields);
        }
        // A symlink or a FIFO in the folder is not read (a FIFO would
        // block this thread, and the parse lock with it, for ever).
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Err(RpcError::bad(format!("{name}: not a regular file")));
        }
        let (head, tail) = read_ends(&path, entry.size)
            .map_err(|e| RpcError::internal(format!("{}: {e}", path.display())))?;
        let parsed = meta::parse(&head, &tail);
        let fields = self.store(name, &entry, parsed);
        Ok(fields)
    }

    /// The metadata held for `name` if it is still the file that was
    /// parsed.
    fn fresh(&self, name: &str, size: u64, modified: f64) -> Option<Map<String, Value>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = state.entries.get(name)?;
        if entry.size != size || (entry.modified - modified).abs() > 0.001 {
            return None;
        }
        let fields = entry.fields.clone();
        state.touch(name);
        Some(fields)
    }

    /// Write the thumbnails, build the answer and keep it.
    fn store(
        &self,
        name: &str,
        entry: &crate::files::Entry,
        parsed: meta::Parsed,
    ) -> Map<String, Value> {
        let mut fields = parsed.fields;
        let mut thumbs: Vec<Value> = Vec::new();
        let thumb_dir = self.dir().map(|d| d.join(THUMB_DIR));
        let hash = digest(name);
        for t in &parsed.thumbs {
            let file = format!(
                "{}-{hash:016x}-{}x{}.{}",
                safe_stem(name),
                t.width,
                t.height,
                t.ext
            );
            let Some(dir) = &thumb_dir else { continue };
            if let Err(e) = std::fs::write(dir.join(&file), &t.data) {
                eprintln!("ks-moonraker: {}: {e}", dir.join(&file).display());
                continue;
            }
            thumbs.push(json!({
                "width": t.width,
                "height": t.height,
                "size": t.data.len(),
                // Relative to the G-code file's own folder, which in this
                // flat store is the root itself.
                "relative_path": format!("{THUMBS}/{file}"),
            }));
        }
        fields.insert("thumbnails".into(), Value::Array(thumbs));
        fields.insert("filename".into(), json!(name));
        fields.insert("size".into(), json!(entry.size));
        fields.insert("modified".into(), json!(entry.modified));
        fields.insert(
            "uuid".into(),
            json!(uuid_of(name, entry.size, entry.modified)),
        );
        fields.insert("file_processors".into(), json!([]));
        if !parsed.errors.is_empty() {
            fields.insert(
                "parsing_errors".into(),
                Value::Array(
                    parsed
                        .errors
                        .iter()
                        .map(|e| json!({"field": e.field, "message": e.message}))
                        .collect(),
                ),
            );
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let previous = state.entries.insert(
            name.to_string(),
            Entry {
                size: entry.size,
                modified: entry.modified,
                fields: fields.clone(),
            },
        );
        state.touch(name);
        // Bounded: the least recently used entry goes, with its images.
        let mut dropped: Vec<Entry> = Vec::new();
        while state.entries.len() > MAX_ENTRIES {
            let Some(oldest) = state.order.first().cloned() else {
                break;
            };
            state.order.remove(0);
            if let Some(e) = state.entries.remove(&oldest) {
                dropped.push(e);
            }
        }
        drop(state);
        for e in dropped {
            self.remove_thumbs(&e.fields, None);
        }
        // The parse this replaces: its images go unless the new entry
        // wrote the same names again.
        if let Some(old) = previous {
            self.remove_thumbs(&old.fields, Some(&fields));
        }
        self.write();
        fields
    }

    /// Forget a file (it was deleted), with its thumbnails.
    pub fn forget(&self, name: &str) {
        let entry = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.order.retain(|n| n != name);
            state.entries.remove(name)
        };
        if let Some(e) = entry {
            self.remove_thumbs(&e.fields, None);
            self.write();
        }
    }

    /// Delete the thumbnail files of an entry, except those `keep` (the
    /// entry that replaces it) lists too.
    fn remove_thumbs(&self, fields: &Map<String, Value>, keep: Option<&Map<String, Value>>) {
        let Some(dir) = self.dir().map(|d| d.join(THUMB_DIR)) else {
            return;
        };
        let kept: Vec<String> = keep
            .map(|k| thumbs_of(k).into_iter().filter_map(|t| t.file).collect())
            .unwrap_or_default();
        for t in thumbs_of(fields) {
            if let Some(file) = t.file
                && !kept.contains(&file)
            {
                let _ = std::fs::remove_file(dir.join(file));
            }
        }
    }

    /// The file a `gcodes/.thumbs/<file>` download means, if the name is
    /// one this store could have written.
    pub fn thumb_path(&self, file: &str) -> Result<PathBuf, RpcError> {
        if file.is_empty()
            || file.len() > 255
            || file.contains('/')
            || file.contains('\\')
            || file.starts_with('.')
            || file.contains("..")
            || file.chars().any(|c| c.is_control())
        {
            return Err(RpcError::bad(format!("{file}: not a thumbnail name")));
        }
        let dir = self.dir().ok_or_else(|| {
            RpcError::unavailable("the shim has no data directory for thumbnails")
        })?;
        let path = dir.join(THUMB_DIR).join(file);
        if !path.is_file() {
            return Err(RpcError::not_found(format!("{file} is not a thumbnail")));
        }
        Ok(path)
    }
}

/// One thumbnail of a metadata object.
pub struct ThumbRef {
    /// Its path inside the `gcodes` root (`.thumbs/<file>`).
    pub path: String,
    /// Its file name in the shim's thumbnail directory.
    pub file: Option<String>,
    /// The whole entry, as a front end reads it.
    pub value: Value,
}

/// The thumbnails of a metadata object.
pub fn thumbs_of(fields: &Map<String, Value>) -> Vec<ThumbRef> {
    fields
        .get("thumbnails")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    let path = t.get("relative_path").and_then(Value::as_str)?.to_string();
                    let file = path
                        .strip_prefix(&format!("{THUMBS}/"))
                        .map(str::to_string)
                        .filter(|f| !f.contains('/'));
                    Some(ThumbRef {
                        path,
                        file,
                        value: t.clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::Options;

    /// A test directory of its own.
    struct Dirs {
        root: PathBuf,
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Dirs {
        fn new(name: &str) -> Dirs {
            let root = std::env::temp_dir()
                .join(format!("ks-moonraker-meta-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("gcode")).unwrap();
            std::fs::create_dir_all(root.join("data")).unwrap();
            Dirs { root }
        }

        fn files(&self) -> Files {
            let files = Files::new(&Options::default());
            files.refresh_dir(&Some(
                self.root.join("gcode").to_string_lossy().into_owned(),
            ));
            files
        }

        fn store(&self) -> MetaStore {
            MetaStore::open(Some(&self.root.join("data")))
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.root.join("gcode").join(name), text).unwrap();
        }
    }

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    fn sliced(extra: &str) -> String {
        format!(
            "; generated by PrusaSlicer 2.7.1 on 2026-01-01 at 00:00:00\n\
             ; thumbnail begin 32x32 10\n; {PNG}\n; thumbnail end\n\
             G28\n{extra}\
             ; layer_height = 0.2\n; filament used [mm] = 100.5\n; total layer number: 7\n"
        )
    }

    #[test]
    fn a_file_is_parsed_once_and_its_thumbnail_written() {
        let d = Dirs::new("once");
        d.write("a.gcode", &sliced(""));
        let files = d.files();
        let store = d.store();
        let m = store.metadata(&files, "a.gcode", false).expect("parsed");
        assert_eq!(m["filename"], json!("a.gcode"));
        assert_eq!(m["slicer"], json!("PrusaSlicer"));
        assert_eq!(m["layer_count"], json!(7));
        assert_eq!(m["filament_total"], json!(100.5));
        assert!(m["uuid"].as_str().is_some_and(|u| u.len() == 36), "{m:?}");
        let thumbs = thumbs_of(&m);
        assert_eq!(thumbs.len(), 1);
        let file = thumbs[0].file.clone().expect("a thumbnail file");
        assert!(
            d.root.join("data").join(THUMB_DIR).join(&file).is_file(),
            "the image was written: {file}"
        );
        assert_eq!(thumbs[0].path, format!("{THUMBS}/{file}"));
        // The cache answers without reading the file again: the file is
        // removed and the metadata is still there.
        assert_eq!(store.layer_count("a.gcode"), Some(7));
        assert!(store.cached("a.gcode").is_some());
        // And the thumbnail is served by its name only.
        assert!(store.thumb_path(&file).is_ok());
        for bad in ["../etc/passwd", "a/b.png", ".hidden", "", "nope.png"] {
            assert!(store.thumb_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_replaced_file_is_parsed_again() {
        let d = Dirs::new("replaced");
        d.write("a.gcode", &sliced(""));
        let files = d.files();
        let store = d.store();
        let first = store.metadata(&files, "a.gcode", false).unwrap();
        assert_eq!(first["layer_count"], json!(7));
        // A different size: the cache does not answer for it.
        d.write(
            "a.gcode",
            &format!("{}; total layer number: 9\n", sliced("; replaced\n")),
        );
        let again = store.metadata(&files, "a.gcode", false).unwrap();
        assert_eq!(again["layer_count"], json!(9), "it was parsed again");
        assert_ne!(first["uuid"], again["uuid"], "a front end can tell");
        // metascan parses even when nothing changed.
        let forced = store.metadata(&files, "a.gcode", true).unwrap();
        assert_eq!(forced["layer_count"], json!(9));
    }

    #[test]
    fn the_cache_survives_a_restart_and_is_dropped_with_its_images() {
        let d = Dirs::new("restart");
        d.write("a.gcode", &sliced(""));
        let files = d.files();
        let file = {
            let store = d.store();
            let m = store.metadata(&files, "a.gcode", false).unwrap();
            thumbs_of(&m)[0].file.clone().unwrap()
        };
        // A new store in the same directory reads what was parsed.
        let store = d.store();
        assert_eq!(store.layer_count("a.gcode"), Some(7), "read from the file");
        // The file is deleted: the entry and its image go.
        store.forget("a.gcode");
        assert!(store.cached("a.gcode").is_none());
        assert!(
            !d.root.join("data").join(THUMB_DIR).join(&file).is_file(),
            "the image went with it"
        );
        // An entry whose image is gone is parsed again rather than shown.
        let store = d.store();
        d.write("b.gcode", &sliced(""));
        let m = store.metadata(&files, "b.gcode", false).unwrap();
        let bfile = thumbs_of(&m)[0].file.clone().unwrap();
        std::fs::remove_file(d.root.join("data").join(THUMB_DIR).join(&bfile)).unwrap();
        let store = d.store();
        assert!(
            store.cached("b.gcode").is_none(),
            "the entry was dropped with its missing image"
        );
    }

    #[test]
    fn a_file_without_slicer_comments_still_has_its_figures() {
        let d = Dirs::new("plain");
        d.write("plain.gcode", "G28\nG1 X1\n");
        let files = d.files();
        let store = d.store();
        let m = store
            .metadata(&files, "plain.gcode", false)
            .expect("parsed");
        assert_eq!(m["filename"], json!("plain.gcode"));
        assert_eq!(m["size"], json!("G28\nG1 X1\n".len()));
        assert!(m["modified"].as_f64().is_some_and(|v| v > 0.0));
        assert_eq!(m["thumbnails"], json!([]));
        assert!(!m.contains_key("slicer"));
        assert!(store.metadata(&files, "nope.gcode", false).is_err());
    }

    /// Only the head and the tail are read, so a file far larger than
    /// both is parsed from its ends alone.
    #[test]
    fn only_the_ends_of_a_large_file_are_read() {
        let d = Dirs::new("large");
        let filler = "G1 X1 Y1 E0.1\n".repeat(100_000);
        let text = format!(
            "; generated by OrcaSlicer 2.3.1 on x\n; total layer number: 3\n{filler}\
             ; layer_height = 0.3\n"
        );
        assert!(text.len() > meta::HEAD_BYTES, "larger than one read");
        d.write("big.gcode", &text);
        let files = d.files();
        let store = d.store();
        let m = store.metadata(&files, "big.gcode", false).unwrap();
        assert_eq!(m["slicer"], json!("OrcaSlicer"), "from the head");
        assert_eq!(m["layer_height"], json!(0.3), "from the tail");
        assert_eq!(m["layer_count"], json!(3));
    }

    #[test]
    fn two_names_that_sanitise_alike_keep_their_own_images() {
        let d = Dirs::new("names");
        d.write("a b.gcode", &sliced(""));
        d.write("a+b.gcode", &sliced("; one more\n"));
        let files = d.files();
        let store = d.store();
        let one = store.metadata(&files, "a b.gcode", false).unwrap();
        let two = store.metadata(&files, "a+b.gcode", false).unwrap();
        let f1 = thumbs_of(&one)[0].file.clone().unwrap();
        let f2 = thumbs_of(&two)[0].file.clone().unwrap();
        assert_ne!(f1, f2, "the digest tells them apart: {f1} {f2}");
        assert!(store.thumb_path(&f1).is_ok() && store.thumb_path(&f2).is_ok());
    }

    /// The names of the files in the image directory.
    fn thumb_files(d: &Dirs) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d.root.join("data").join(THUMB_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// A file sliced again with other preview sizes leaves no image of
    /// its earlier parses behind: the directory holds what the metadata
    /// lists, and nothing else.
    #[test]
    fn a_reparsed_file_leaves_no_old_images() {
        let d = Dirs::new("reparse");
        let files = d.files();
        let store = d.store();
        for size in [32, 33, 34] {
            d.write(
                "a.gcode",
                &format!(
                    "; generated by PrusaSlicer 2.7.1\n; thumbnail begin {size}x{size} 10\n; {PNG}\n\
                     ; thumbnail end\n; total layer number: {size}\n"
                ),
            );
            let m = store.metadata(&files, "a.gcode", true).unwrap();
            let listed: Vec<String> = thumbs_of(&m).into_iter().filter_map(|t| t.file).collect();
            assert_eq!(thumb_files(&d), listed, "size {size}");
        }
        assert_eq!(thumb_files(&d).len(), 1);
        // The same size again rewrites the same name and keeps it.
        let m = store.metadata(&files, "a.gcode", true).unwrap();
        assert_eq!(thumb_files(&d).len(), thumbs_of(&m).len());
        assert!(!thumb_files(&d).is_empty());
    }

    /// What a lost or unreadable cache file orphaned is swept when the
    /// store opens, so the directory is bounded by the cache.
    #[test]
    fn opening_the_store_sweeps_images_nothing_lists() {
        let d = Dirs::new("sweep");
        d.write("a.gcode", &sliced(""));
        let files = d.files();
        let listed = {
            let store = d.store();
            let m = store.metadata(&files, "a.gcode", false).unwrap();
            thumbs_of(&m)[0].file.clone().unwrap()
        };
        let dir = d.root.join("data").join(THUMB_DIR);
        std::fs::write(dir.join("stray-0000-1x1.png"), b"x").unwrap();
        let _store = d.store();
        assert_eq!(
            thumb_files(&d),
            vec![listed],
            "the stray went, the listed stayed"
        );
        // A cache file that does not parse orphans every image: all go.
        std::fs::write(d.root.join("data").join("metadata.json"), "not json").unwrap();
        let _again = MetaStore::open(Some(&d.root.join("data")));
        assert!(thumb_files(&d).is_empty());
    }

    /// A file just over the head read has its footer read: the tail is
    /// whatever the head did not reach, up to the tail length.
    #[test]
    fn a_file_just_over_the_head_read_has_its_footer_read() {
        for extra in [1usize, 1024, meta::TAIL_BYTES] {
            let d = Dirs::new(&format!("seam{extra}"));
            let head = "; generated by PrusaSlicer 2.7.1\n";
            let foot =
                "; layer_height = 0.15\n; estimated printing time (normal mode) = 1h 0m 0s\n";
            // G-code lines up to exactly `HEAD_BYTES + extra` bytes, the
            // footer last.
            let mut text = head.to_string();
            let line = "G1 X1 Y1 E0.1\n";
            while text.len() + foot.len() + line.len() <= meta::HEAD_BYTES + extra {
                text.push_str(line);
            }
            while text.len() + foot.len() < meta::HEAD_BYTES + extra {
                text.push('\n');
            }
            text.push_str(foot);
            assert_eq!(text.len(), meta::HEAD_BYTES + extra);
            d.write("s.gcode", &text);
            let files = d.files();
            let m = d.store().metadata(&files, "s.gcode", false).unwrap();
            assert_eq!(
                m["layer_height"],
                json!(0.15),
                "{extra} over: {}",
                text.len()
            );
            assert!(m.contains_key("estimated_time"), "{extra} over");
        }
    }

    /// A small file's last line counts even with no newline after it.
    #[test]
    fn a_small_files_last_line_is_kept() {
        let d = Dirs::new("lastline");
        d.write(
            "l.gcode",
            "; generated by Cura_SteamEngine 5.6.0\n;LAYER_COUNT:40",
        );
        let files = d.files();
        let m = d.store().metadata(&files, "l.gcode", false).unwrap();
        assert_eq!(m["layer_count"], json!(40));
    }

    /// Every name the file rules accept gives a thumbnail the route
    /// serves.
    #[test]
    fn every_offered_thumbnail_can_be_served() {
        let d = Dirs::new("names-served");
        let files = d.files();
        let store = d.store();
        let long = format!("{}.gcode", "x".repeat(200));
        let names = [
            "cube...gcode",
            "a..gcode",
            "a.b..gcode",
            "a...b.gco",
            "a b.g",
            "ünï.gcode",
            "a.gcode.gcode",
            "x.\u{202e}.gcode",
            "..a.gcode",
            long.as_str(),
        ];
        for name in names {
            if crate::files::check_name(name).is_err() {
                continue;
            }
            d.write(name, &sliced(""));
            let m = store.metadata(&files, name, false).unwrap();
            for t in thumbs_of(&m) {
                let file = t.file.expect("a file");
                store
                    .thumb_path(&file)
                    .unwrap_or_else(|e| panic!("{name}: {file}: {e:?}"));
            }
            assert!(!thumbs_of(&m).is_empty(), "{name}");
        }
    }

    /// A declared PNG that is not one is not stored, and the note says
    /// which field it is about.
    #[test]
    fn a_thumbnail_that_is_not_an_image_is_not_stored() {
        let d = Dirs::new("notimage");
        d.write(
            "h.gcode",
            "; generated by PrusaSlicer 2.7.1\n; thumbnail_PNG begin 32x32 10\n; PGh0bWw+PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==\n\
             ; thumbnail end\n",
        );
        let files = d.files();
        let m = d.store().metadata(&files, "h.gcode", false).unwrap();
        assert_eq!(m["thumbnails"], json!([]));
        assert!(thumb_files(&d).is_empty(), "nothing was written");
        let errors = m["parsing_errors"].as_array().expect("a note");
        assert_eq!(errors[0]["field"], json!("thumbnails"));
        assert!(errors[0]["message"].as_str().is_some());
    }

    /// A symlink in the G-code folder is not read.
    #[test]
    fn a_symlink_is_not_read_for_metadata() {
        let d = Dirs::new("symlink");
        std::fs::write(
            d.root.join("real.txt"),
            "; generated by PrusaSlicer 2.7.1\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(
            d.root.join("real.txt"),
            d.root.join("gcode").join("l.gcode"),
        )
        .unwrap();
        let files = d.files();
        let r = d.store().metadata(&files, "l.gcode", false);
        assert!(r.is_err(), "{r:?}");
    }
}
