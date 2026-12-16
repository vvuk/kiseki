// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `config` root: a **read-only** view of the printer's config file
//! and the files it includes, so that a front end's "configuration" page
//! can show and download them.
//!
//! Klipper's front ends edit `printer.cfg` through this root and then
//! send `RESTART`. Kiseki has no `SAVE_CONFIG` and the daemon never
//! writes its config, so **every write here is refused** with a message
//! saying so; the file is edited on the host and `RESTART`
//! (`config.reload`) picks it up.
//!
//! What is in the root:
//!
//! * the file the daemon loaded (the `config` object's `file`), and
//! * every file it `include`s, and theirs, resolved relative to the file
//!   that names them — **as long as the result stays inside the
//!   directory of the main config file**. An include that reaches
//!   outside it (a shared file in another directory, found through
//!   `--include-dir`) is left out rather than served from wherever it
//!   is, and board files are not in the root at all.
//!
//! A download is only served for a path this listing holds, so no
//! request can name a file of its own.

use crate::files::Entry;
use crate::jsonrpc::RpcError;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// The root's name.
pub const ROOT: &str = "config";
/// Files the root will hold (a config and its includes; a printer's is
/// two or three).
pub const MAX_FILES: usize = 32;
/// How much of a file is read looking for its `include` lines. The text
/// is parsed whole, so a config larger than this has none listed (the
/// repo's are a few KiB).
pub const SCAN_BYTES: usize = 256 * 1024;

/// The `include` lines of a KDL config, in order. `include "<file>"`
/// takes one string and must come before every node but
/// `format-version` (`docs/config.md`). The text is read with the same
/// KDL parser the config loader uses, so block comments, `/-` nodes and
/// every form of string mean what they mean to the loader. A file that
/// does not parse has no includes: the loader refuses it too.
pub fn includes_of(text: &str) -> Vec<String> {
    let mut ctx = kiseki_kdl::Ctx::new(Path::new(""), text);
    let Some(doc) = kiseki_kdl::parse_document(&mut ctx) else {
        return Vec::new();
    };
    doc.nodes()
        .iter()
        .map_while(|node| match node.name().value() {
            "format-version" => Some(None),
            "include" => Some(
                node.entries()
                    .first()
                    .filter(|e| e.name().is_none())
                    .and_then(|e| e.value().as_string())
                    .filter(|n| !n.is_empty())
                    .map(str::to_string),
            ),
            // Any other node: the include block is over.
            _ => None,
        })
        .flatten()
        .collect()
}

/// One file's entry, if it is a readable regular file.
fn entry_of(base: &Path, path: &Path) -> Option<Entry> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let rel = path.strip_prefix(base).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64());
    Some(Entry {
        path: rel.to_string_lossy().replace('\\', "/"),
        modified,
        size: meta.len(),
    })
}

/// Read at most [`SCAN_BYTES`] of a file as text.
fn head_of(path: &Path) -> String {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buf = vec![0u8; SCAN_BYTES];
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => break,
        }
    }
    buf.truncate(got);
    String::from_utf8_lossy(&buf).into_owned()
}

/// The printer's config file and its includes.
#[derive(Debug, Default)]
pub struct ConfigRoot {
    file: Mutex<Option<PathBuf>>,
}

impl ConfigRoot {
    /// A root that does not know its file yet.
    pub fn new() -> ConfigRoot {
        ConfigRoot::default()
    }

    /// Point the root at the config file the daemon loaded.
    pub fn set_file(&self, path: Option<&str>) {
        let mut g = self.file.lock().unwrap_or_else(|e| e.into_inner());
        *g = path.filter(|p| !p.is_empty()).map(PathBuf::from);
    }

    /// The config file, when the daemon has said which it is.
    pub fn file(&self) -> Option<PathBuf> {
        self.file.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The directory every file of the root is in.
    pub fn dir(&self) -> Result<PathBuf, RpcError> {
        let file = self.file().ok_or_else(|| {
            RpcError::unavailable("the daemon has not said which config file it loaded")
        })?;
        // A relative path means a file of the daemon's working directory,
        // not of this process's.
        if file.is_relative() {
            return Err(RpcError::unavailable(format!(
                "the daemon gave its config file as the relative path {}; start it with an \
                 absolute --config",
                file.display()
            )));
        }
        let canonical = std::fs::canonicalize(&file)
            .map_err(|e| RpcError::internal(format!("{}: {e}", file.display())))?;
        canonical
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| RpcError::internal("the config file has no directory"))
    }

    /// The files of the root, the main file first and its includes
    /// after it, each named by its path inside the config directory.
    pub fn entries(&self) -> Result<Vec<Entry>, RpcError> {
        let base = self.dir()?;
        let main = std::fs::canonicalize(
            self.file()
                .ok_or_else(|| RpcError::unavailable("no config file"))?,
        )
        .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut out: Vec<Entry> = Vec::new();
        let mut queue: Vec<PathBuf> = vec![main];
        let mut seen: Vec<PathBuf> = Vec::new();
        while let Some(path) = queue.pop() {
            if out.len() >= MAX_FILES || seen.contains(&path) {
                continue;
            }
            seen.push(path.clone());
            let Some(entry) = entry_of(&base, &path) else {
                continue;
            };
            out.push(entry);
            let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            // Later includes are pushed first so that the queue comes
            // out in the order the file names them.
            for name in includes_of(&head_of(&path)).into_iter().rev() {
                // A name with a parent reference or an absolute path
                // cannot stay inside the directory; `canonicalize` has
                // the final word either way.
                let Ok(target) = std::fs::canonicalize(dir.join(&name)) else {
                    continue;
                };
                if target.starts_with(&base) {
                    queue.push(target);
                }
            }
        }
        // The main file first, then the rest by name: a stable listing.
        let (first, rest) = out.split_at(1.min(out.len()));
        let mut sorted = rest.to_vec();
        sorted.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(first.iter().cloned().chain(sorted).collect())
    }

    /// The file `name` of the root, if the listing holds it: a request
    /// can then never name a file of its own.
    pub fn path_of(&self, name: &str) -> Result<PathBuf, RpcError> {
        let entries = self.entries()?;
        if !entries.iter().any(|e| e.path == name) {
            return Err(RpcError::not_found(format!(
                "{name} is not one of the printer's config files"
            )));
        }
        Ok(self.dir()?.join(name))
    }
}

/// The message every write to this root is refused with.
pub fn read_only() -> RpcError {
    RpcError::bad(
        "the config root is read only: Kiseki has no SAVE_CONFIG and the daemon writes only \
         its saved data (calibration results). Edit the printer's .kdl file on the host and send RESTART",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_include_lines_are_read_and_the_block_ends() {
        let text = "// a comment\n\
                    format-version 1\n\
                    include \"common.kdl\"\n\
                    include \"extra/more.kdl\"\n\
                    axes {\n    x { }\n}\n\
                    include \"too-late.kdl\"\n";
        assert_eq!(
            includes_of(text),
            vec!["common.kdl".to_string(), "extra/more.kdl".to_string()],
            "the block ends at the first other node"
        );
        assert_eq!(includes_of(""), Vec::<String>::new());
        assert_eq!(includes_of("include \"\"\n"), Vec::<String>::new());
        assert_eq!(
            includes_of("/-include \"off.kdl\"\n"),
            Vec::<String>::new(),
            "a commented-out node is not an include"
        );
    }

    /// Block comments before, between and after the lines (and a
    /// slash-dash node between two) do not end the scan: the loader
    /// accepts all of them.
    #[test]
    fn comments_do_not_end_the_include_block() {
        let text = "format-version 1\n\
                    /* the owner's printer.\n   Two lines of note. */\n\
                    include \"a.kdl\"\n\
                    /* between */ include \"b.kdl\" // trailing\n\
                    /-include \"off.kdl\"\n\
                    include \"c.kdl\"\n\
                    /* after */\n\
                    axes { }\n";
        assert_eq!(includes_of(text), vec!["a.kdl", "b.kdl", "c.kdl"]);
        assert_eq!(includes_of("include \"a.kdl\" {"), Vec::<String>::new());
    }

    /// What the real loader resolves is what the root lists, through a
    /// block comment.
    #[test]
    fn the_scan_agrees_with_the_loader_on_a_commented_wrapper() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-wrap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("main.kdl"),
            "format-version 1\n/* note\n note */\ninclude \"base.kdl\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("base.kdl"), "format-version 1\n").unwrap();
        let root = ConfigRoot::new();
        root.set_file(Some(&dir.join("main.kdl").to_string_lossy()));
        let names: Vec<String> = root
            .entries()
            .unwrap()
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(names, vec!["main.kdl", "base.kdl"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The listing is the config file and the includes inside its
    /// directory; a download is served for those and nothing else.
    #[test]
    fn the_root_holds_the_config_and_its_includes() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-conf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("printer/sub")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        let base = dir.join("printer");
        std::fs::write(
            base.join("main.kdl"),
            "format-version 1\ninclude \"common.kdl\"\ninclude \"sub/extra.kdl\"\n\
             include \"../outside/shared.kdl\"\ninclude \"missing.kdl\"\naxes { }\n",
        )
        .unwrap();
        std::fs::write(base.join("common.kdl"), "format-version 1\n").unwrap();
        std::fs::write(base.join("sub/extra.kdl"), "x 1\n").unwrap();
        std::fs::write(dir.join("outside/shared.kdl"), "x 1\n").unwrap();
        std::fs::write(base.join("secret.kdl"), "not included\n").unwrap();
        let root = ConfigRoot::new();
        assert!(root.entries().is_err(), "no file yet");
        root.set_file(Some(&base.join("main.kdl").to_string_lossy()));
        let names: Vec<String> = root
            .entries()
            .expect("listed")
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(
            names,
            vec![
                "main.kdl".to_string(),
                "common.kdl".to_string(),
                "sub/extra.kdl".to_string()
            ],
            "the main file first; nothing outside the directory, nothing missing"
        );
        assert!(root.path_of("main.kdl").is_ok());
        assert!(root.path_of("sub/extra.kdl").is_ok());
        for bad in [
            "secret.kdl",
            "../outside/shared.kdl",
            "/etc/passwd",
            "sub/../../outside/shared.kdl",
        ] {
            let e = root.path_of(bad).expect_err("refused");
            assert_eq!(e.code, 404, "{bad}: {e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A relative path is the daemon's, not this process's: it is
    /// refused, naming the path, and a file of that name here is not
    /// served.
    #[test]
    fn a_relative_config_path_is_refused() {
        let name = format!("ks-moonraker-decoy-{}.kdl", std::process::id());
        std::fs::write(&name, "format-version 1\n").unwrap();
        let root = ConfigRoot::new();
        root.set_file(Some(&name));
        let e = root.dir().expect_err("refused");
        assert_eq!(e.code, 503);
        assert!(e.message.contains(&name), "{e}");
        assert!(root.entries().is_err());
        let _ = std::fs::remove_file(&name);
    }

    /// A cycle of includes is read once, not for ever.
    #[test]
    fn a_cycle_of_includes_ends() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-cycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.kdl"), "include \"b.kdl\"\n").unwrap();
        std::fs::write(dir.join("b.kdl"), "include \"a.kdl\"\n").unwrap();
        let root = ConfigRoot::new();
        root.set_file(Some(&dir.join("a.kdl").to_string_lossy()));
        let names: Vec<String> = root
            .entries()
            .unwrap()
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(names, vec!["a.kdl".to_string(), "b.kdl".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
