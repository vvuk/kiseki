// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `gcodes` root: listing, download, upload and delete.
//!
//! The shim runs on the daemon's own host, so **listing and download read
//! the daemon's G-code directory directly** (the daemon's `files.list`
//! has no modification times, which every front end shows). Everything
//! that changes something goes through the daemon: an upload is a
//! `PUT /api/files/NAME` on the daemon's HTTP port, a delete is
//! `files.delete`. Nothing here ever writes into that directory itself.
//!
//! One root only (`gcodes`), flat: the daemon's store has no
//! directories, so making, moving or copying one is refused with a clear
//! message (`docs/moonraker-shim-proposal.md` section 8).

use crate::jsonrpc::RpcError;
use crate::options::Options;
use crate::routes::encode;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The G-code root.
pub const ROOT: &str = "gcodes";
/// Every root a reference may name: the G-code store (`rw`) and the
/// read-only view of the printer config (`crate::configroot`). Moonraker
/// has `logs`, `config_examples` and `docs` as well; this shim has not,
/// and says so when one is named.
pub const ROOTS: [&str; 5] = [
    ROOT,
    crate::configroot::ROOT,
    "logs",
    "config_examples",
    "docs",
];
/// What a G-code file may be called.
pub const EXTENSIONS: [&str; 3] = [".gcode", ".gco", ".g"];
/// How often the G-code directory is looked at for changes.
pub const POLL: Duration = Duration::from_secs(2);
/// Longest an answer from the daemon's HTTP port may take.
const HTTP_TIMEOUT: Duration = Duration::from_secs(120);

/// A download that failed, and whether its response head had already
/// gone out (after that nothing more may be written: the client is
/// reading a body of the length it was promised).
#[derive(Debug, Clone, PartialEq)]
pub struct SendError {
    /// What went wrong.
    pub error: RpcError,
    /// The `200` head was already written.
    pub sent: bool,
}

/// One file of the root.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its name (the path inside the root; always one component here).
    pub path: String,
    /// Modification time, UNIX seconds.
    pub modified: f64,
    /// Size, bytes.
    pub size: u64,
}

impl Entry {
    /// As Moonraker lists it, with the root's permissions (`rw` for the
    /// G-code store, `r` for the read-only config root).
    pub fn to_value_perm(&self, permissions: &str) -> Value {
        json!({
            "path": self.path,
            "modified": self.modified,
            "size": self.size,
            "permissions": permissions,
        })
    }

    /// As Moonraker lists it.
    pub fn to_value(&self) -> Value {
        self.to_value_perm("rw")
    }

    /// As Moonraker lists it inside a directory (`filename` there).
    pub fn to_directory_value_perm(&self, permissions: &str) -> Value {
        json!({
            "filename": self.path,
            "modified": self.modified,
            "size": self.size,
            "permissions": permissions,
        })
    }

    /// As Moonraker lists it inside a directory.
    pub fn to_directory_value(&self) -> Value {
        self.to_directory_value_perm("rw")
    }
}

/// Is `name` a G-code file name the daemon would accept?
pub fn check_name(name: &str) -> Result<(), RpcError> {
    let bad = |why: &str| Err(RpcError::bad(format!("{name}: {why}")));
    if name.is_empty() || name.len() > 255 {
        return bad("a file name is 1 to 255 bytes");
    }
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return bad("the G-code store is flat: a file name is one component");
    }
    if name.starts_with('.') {
        return bad("a file name may not start with a dot");
    }
    if name.chars().any(|c| c.is_control()) {
        return bad("a file name may not hold control characters");
    }
    let lower = name.to_ascii_lowercase();
    if !EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
        return bad("a G-code file ends in .gcode, .gco or .g");
    }
    Ok(())
}

/// Which root a `<root>/<path>` reference names, and the path inside it.
/// A reference without a root (a bare `a.gcode`) is the G-code store, as
/// in Moonraker.
pub fn split_root(reference: &str) -> (&str, &str) {
    let text = reference.trim_start_matches('/');
    let known = |r: &str| ROOTS.contains(&r);
    match text.split_once('/') {
        Some((root, rest)) if known(root) => (root, rest),
        None if known(text) => (text, ""),
        _ => (ROOT, text),
    }
}

/// The name inside the G-code root of a `<root>/<path>` reference
/// (`gcodes/a.gcode`, or a bare `a.gcode`).
pub fn name_in_root(reference: &str) -> Result<String, RpcError> {
    let (root, name) = split_root(reference);
    if root != ROOT {
        return Err(RpcError::bad(format!(
            "{root} is not the G-code store (the {} root is read only)",
            crate::configroot::ROOT
        )));
    }
    check_name(name)?;
    Ok(name.to_string())
}

/// The `gcodes` root.
#[derive(Debug)]
pub struct Files {
    /// The daemon's TCP address, for uploads.
    daemon_http: String,
    /// One API token of the daemon, when it needs one.
    token: Option<String>,
    /// The daemon's G-code directory, once it is known.
    dir: Mutex<Option<PathBuf>>,
    /// The listing of the last poll.
    listing: Mutex<Vec<Entry>>,
}

impl Files {
    /// From the options (the token file is read once, at start).
    pub fn new(opts: &Options) -> Files {
        let token = opts.daemon_token_file.as_ref().and_then(|p| {
            match std::fs::read_to_string(p) {
                // `ks-printer token add` prints one token per line; a
                // `NAME TOKEN` line from the daemon's own file works too.
                Ok(text) => text
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with('#'))
                    .map(|l| l.split_whitespace().last().unwrap_or(l).to_string()),
                Err(e) => {
                    eprintln!("ks-moonraker: {}: {e}", p.display());
                    None
                }
            }
        });
        Files {
            daemon_http: opts.daemon_http.clone(),
            token,
            dir: Mutex::new(None),
            listing: Mutex::new(Vec::new()),
        }
    }

    /// Point the root at the daemon's G-code directory.
    pub fn refresh_dir(&self, dir: &Option<String>) {
        let mut g = self.dir.lock().unwrap_or_else(|e| e.into_inner());
        *g = dir.as_ref().map(PathBuf::from);
    }

    /// The directory, when the daemon has said where it is.
    pub fn dir(&self) -> Option<PathBuf> {
        self.dir.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn need_dir(&self) -> Result<PathBuf, RpcError> {
        self.dir().ok_or_else(|| {
            RpcError::unavailable("the daemon has not said where its G-code directory is")
        })
    }

    /// The file `name` in the root.
    pub fn path_of(&self, name: &str) -> Result<PathBuf, RpcError> {
        check_name(name)?;
        Ok(self.need_dir()?.join(name))
    }

    /// Read the directory now, sorted by name.
    pub fn read_dir(&self) -> Result<Vec<Entry>, RpcError> {
        let dir = self.need_dir()?;
        let mut out = Vec::new();
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| RpcError::internal(format!("{}: {e}", dir.display())))?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if check_name(&name).is_err() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64());
            out.push(Entry {
                path: name,
                modified,
                size: meta.len(),
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// Take the directory as it is now to be what the watcher has
    /// already told the clients about, so that an upload or delete the
    /// shim made itself is not announced twice. **Only a path that
    /// announces the change itself may call this**: reading the listing
    /// must not swallow a change nobody has heard of yet (review
    /// finding 7).
    pub fn sync_listing(&self) {
        if let Ok(fresh) = self.read_dir() {
            *self.listing.lock().unwrap_or_else(|e| e.into_inner()) = fresh;
        }
    }

    /// One file's entry.
    pub fn entry(&self, name: &str) -> Result<Entry, RpcError> {
        let path = self.path_of(name)?;
        let meta = std::fs::metadata(&path)
            .map_err(|_| RpcError::not_found(format!("{name} is not in the G-code store")))?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64());
        Ok(Entry {
            path: name.to_string(),
            modified,
            size: meta.len(),
        })
    }

    /// What changed against the poll before (`action`, entry).
    pub fn changes(&self, fresh: &[Entry]) -> Vec<(&'static str, Entry)> {
        let mut g = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        for entry in fresh {
            match g.iter().find(|o| o.path == entry.path) {
                None => out.push(("create_file", entry.clone())),
                Some(old) if old != entry => out.push(("modify_file", entry.clone())),
                Some(_) => {}
            }
        }
        for old in g.iter() {
            if !fresh.iter().any(|n| n.path == old.path) {
                out.push(("delete_file", old.clone()));
            }
        }
        *g = fresh.to_vec();
        out
    }

    /// Send a file as the body of an HTTP response, in chunks (a G-code
    /// file is far too big to hold in memory). `extra` are headers to
    /// carry (the CORS ones, so a browser page may read the file).
    pub fn send(
        &self,
        w: &mut impl Write,
        method: &str,
        name: &str,
        extra: &[(String, String)],
    ) -> Result<(), SendError> {
        let path = self.path_of(name).map_err(|e| SendError {
            error: e,
            sent: false,
        })?;
        send_path(
            w,
            method,
            &path,
            &format!("attachment; filename=\"{}\"", name.replace('"', "")),
            "text/plain; charset=utf-8",
            extra,
            &format!("{name} is not in the G-code store"),
        )
    }

    /// Hand a spooled file to the daemon: `PUT /api/files/NAME` on its
    /// HTTP port, the file as the body.
    pub fn upload(&self, name: &str, spool: &Path) -> Result<Value, RpcError> {
        check_name(name)?;
        let mut file = std::fs::File::open(spool)
            .map_err(|e| RpcError::internal(format!("{}: {e}", spool.display())))?;
        let len = file
            .metadata()
            .map_err(|e| RpcError::internal(e.to_string()))?
            .len();
        let mut s = std::net::TcpStream::connect(&self.daemon_http).map_err(|e| {
            RpcError::unavailable(format!(
                "{}: {e} (the daemon's TCP port: --daemon-http)",
                self.daemon_http
            ))
        })?;
        let _ = s.set_read_timeout(Some(HTTP_TIMEOUT));
        let _ = s.set_write_timeout(Some(HTTP_TIMEOUT));
        let auth = match &self.token {
            Some(t) => format!("Authorization: Bearer {t}\r\n"),
            None => String::new(),
        };
        let head = format!(
            "PUT {}{} HTTP/1.1\r\nHost: {}\r\nContent-Length: {len}\r\n{auth}\
             Content-Type: text/plain\r\nConnection: close\r\n\r\n",
            kiseki_api::FILES_PATH,
            encode(name),
            self.daemon_http
        );
        s.write_all(head.as_bytes())
            .map_err(|e| RpcError::unavailable(format!("the upload could not be sent: {e}")))?;
        // A refusal can arrive before the body is all sent: read the
        // answer whatever the copy did.
        let sent = std::io::copy(&mut file, &mut s);
        let mut answer = Vec::new();
        let _ = s.read_to_end(&mut answer);
        let text = String::from_utf8_lossy(&answer);
        let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        let status: u16 = text
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        if status == 200 || status == 201 {
            return serde_json::from_str(body).map_err(|e| {
                RpcError::internal(format!("the daemon's answer did not parse: {e}"))
            });
        }
        if let Ok(e) = serde_json::from_str::<kiseki_api::ApiError>(body) {
            return Err(crate::link::from_api(&e));
        }
        match sent {
            Err(e) => Err(RpcError::unavailable(format!("the upload failed: {e}"))),
            Ok(_) => Err(RpcError::internal(format!(
                "the daemon answered {}",
                text.lines().next().unwrap_or("nothing")
            ))),
        }
    }
}

/// Send a file as the body of an HTTP response, in chunks (a G-code
/// file is far too big to hold in memory). Used for a download and for
/// a thumbnail; `extra` are headers to carry (the CORS ones, so a
/// browser page may read it).
///
/// Once the `200` head has gone out a failure can only end the
/// connection: the client is reading a body of the length it was
/// promised, so a second response must never be written onto it.
pub fn send_path(
    w: &mut impl Write,
    method: &str,
    path: &Path,
    disposition: &str,
    ctype: &str,
    extra: &[(String, String)],
    missing: &str,
) -> Result<(), SendError> {
    let before = |e: RpcError| SendError {
        error: e,
        sent: false,
    };
    let mut file =
        std::fs::File::open(path).map_err(|_| before(RpcError::not_found(missing.to_string())))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let headers: String = extra.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\n\
         Content-Disposition: {disposition}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n{headers}\r\n"
    );
    w.write_all(head.as_bytes())
        .map_err(|e| before(RpcError::internal(e.to_string())))?;
    let sent = |e: std::io::Error| SendError {
        error: RpcError::internal(e.to_string()),
        sent: true,
    };
    if method != "HEAD" {
        std::io::copy(&mut file, w).map_err(sent)?;
    }
    w.flush().map_err(sent)
}

/// Watch the G-code directory and tell the clients what changed.
pub fn poll(shim: std::sync::Arc<crate::Shim>) {
    while !shim.stopping() {
        shim.sleep(POLL);
        if shim.stopping() || !shim.link.ready() {
            continue;
        }
        let Ok(fresh) = shim.files.read_dir() else {
            continue;
        };
        for (action, entry) in shim.files.changes(&fresh) {
            // The metadata of a file that appeared or changed is parsed
            // here, in this thread, so that a front end's request for it
            // finds the answer waiting instead of reading the file in a
            // connection's thread. A file that went takes its metadata
            // and thumbnails with it.
            match action {
                "create_file" | "modify_file" => {
                    if let Err(e) = shim.meta.metadata(&shim.files, &entry.path, false) {
                        eprintln!("ks-moonraker: {}: {e}", entry.path);
                    }
                }
                "delete_file" => shim.meta.forget(&entry.path),
                _ => {}
            }
            shim.broadcast(
                "notify_filelist_changed",
                vec![json!({
                    "action": action,
                    "item": {
                        "path": entry.path,
                        "root": ROOT,
                        "modified": entry.modified,
                        "size": entry.size,
                        "permissions": "rw",
                    },
                })],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_follow_the_daemons_rules() {
        assert!(check_name("a.gcode").is_ok());
        assert!(check_name("A B.GCO").is_ok());
        assert!(check_name("x.g").is_ok());
        for bad in [
            "",
            ".hidden.gcode",
            "sub/dir.gcode",
            "..",
            "a.txt",
            "a.gcode\n",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(check_name(&format!("{}.gcode", "x".repeat(300))).is_err());
    }

    #[test]
    fn a_root_reference_names_the_file() {
        assert_eq!(name_in_root("gcodes/a.gcode").unwrap(), "a.gcode");
        assert_eq!(name_in_root("/gcodes/a.gcode").unwrap(), "a.gcode");
        assert_eq!(name_in_root("a.gcode").unwrap(), "a.gcode");
        assert!(
            name_in_root("config/printer.kdl")
                .unwrap_err()
                .message
                .contains("not the G-code store")
        );
        assert!(name_in_root("gcodes/sub/a.gcode").is_err());
        assert_eq!(split_root("config/printer.kdl"), ("config", "printer.kdl"));
        assert_eq!(split_root("/gcodes/a.gcode"), ("gcodes", "a.gcode"));
        assert_eq!(split_root("a.gcode"), ("gcodes", "a.gcode"));
        assert_eq!(split_root("logs/x"), ("logs", "x"));
        assert_eq!(split_root("nonsense/x"), ("gcodes", "nonsense/x"));
        assert!(
            name_in_root("logs/moonraker.log")
                .unwrap_err()
                .message
                .contains("not the G-code store")
        );
    }

    #[test]
    fn the_listing_and_its_changes_come_from_the_directory() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.gcode"), "G1 X1\n").unwrap();
        std::fs::write(dir.join("a.gcode"), "G1\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "no").unwrap();
        let files = Files::new(&Options::default());
        assert!(files.read_dir().is_err(), "no directory yet");
        files.refresh_dir(&Some(dir.to_string_lossy().into_owned()));
        let list = files.read_dir().expect("listed");
        assert_eq!(
            list.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            vec!["a.gcode", "b.gcode"],
            "sorted, and only G-code files"
        );
        assert_eq!(files.entry("a.gcode").unwrap().size, 3);
        assert!(files.entry("nope.gcode").is_err());
        // The first look is all new; the second sees nothing.
        let changes = files.changes(&list);
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|(a, _)| *a == "create_file"));
        assert!(files.changes(&list).is_empty());
        std::fs::remove_file(dir.join("a.gcode")).unwrap();
        std::fs::write(dir.join("b.gcode"), "G1 X1\nG1 X2\n").unwrap();
        let fresh = files.read_dir().unwrap();
        let changes = files.changes(&fresh);
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .any(|(a, e)| *a == "delete_file" && e.path == "a.gcode")
        );
        assert!(
            changes
                .iter()
                .any(|(a, e)| *a == "modify_file" && e.path == "b.gcode")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reading the listing must not swallow the next announcement: a
    /// file that appears and is then listed by a client is still news to
    /// the watcher (review finding 7).
    #[test]
    fn listing_a_directory_does_not_swallow_the_next_change() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-swallow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = Files::new(&Options::default());
        files.refresh_dir(&Some(dir.to_string_lossy().into_owned()));
        // The watcher has seen an empty directory.
        assert!(files.changes(&files.read_dir().unwrap()).is_empty());
        std::fs::write(dir.join("new.gcode"), "G1\n").unwrap();
        // A client lists the directory before the next poll.
        let listed = files.read_dir().expect("listed");
        assert_eq!(listed.len(), 1);
        let changes = files.changes(&files.read_dir().unwrap());
        assert_eq!(
            changes
                .iter()
                .map(|(a, e)| (*a, e.path.as_str()))
                .collect::<Vec<_>>(),
            vec![("create_file", "new.gcode")],
            "the poll still announces the new file"
        );
        // What announces a change itself does take the listing.
        std::fs::write(dir.join("own.gcode"), "G1\n").unwrap();
        files.sync_listing();
        assert!(
            files.changes(&files.read_dir().unwrap()).is_empty(),
            "an upload the shim announced itself is not said twice"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_is_written_as_a_response() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.gcode"), "G28\nG1 X1\n").unwrap();
        let files = Files::new(&Options::default());
        files.refresh_dir(&Some(dir.to_string_lossy().into_owned()));
        let mut out: Vec<u8> = Vec::new();
        let cors = vec![(
            "Access-Control-Allow-Origin".to_string(),
            "http://pi.local".to_string(),
        )];
        files.send(&mut out, "GET", "a.gcode", &cors).expect("sent");
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(text.contains("Content-Length: 10"), "{text}");
        assert!(text.contains("filename=\"a.gcode\""));
        assert!(
            text.contains("X-Content-Type-Options: nosniff\r\n"),
            "a browser takes the declared type: {text}"
        );
        assert!(
            text.contains("Access-Control-Allow-Origin: http://pi.local\r\n"),
            "a page on an allowed origin may read it with fetch: {text}"
        );
        assert!(text.ends_with("G28\nG1 X1\n"));
        let mut head: Vec<u8> = Vec::new();
        files.send(&mut head, "HEAD", "a.gcode", &[]).expect("sent");
        assert!(String::from_utf8(head).unwrap().ends_with("\r\n\r\n"));
        let missing = files
            .send(&mut Vec::new(), "GET", "nope.gcode", &[])
            .expect_err("not there");
        assert_eq!(missing.error.code, 404);
        assert!(
            !missing.sent,
            "nothing was written, so a refusal may still be answered"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_token_file_is_read_once() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tokens");
        std::fs::write(&path, "# a comment\nshim 0123456789abcdef\n").unwrap();
        let files = Files::new(&Options {
            daemon_token_file: Some(path),
            ..Options::default()
        });
        assert_eq!(files.token.as_deref(), Some("0123456789abcdef"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
