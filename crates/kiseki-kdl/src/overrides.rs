// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Draft texts a loader reads in place of files on disk: the setup page
//! validates a draft of a printer config or board file with the loaders
//! that read the real files (`docs/config.md`, "Editing the config over
//! the API").

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Error, ErrorKind, Read as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Files read from memory instead of from disk, keyed by absolute path
/// (made absolute against the working directory, `.` and `..` taken out by
/// their names; symbolic links are not followed). A file in the map exists
/// for the loader even when there is none on disk. Empty by default; cheap
/// to clone (a clone shares the [`Limits`] and what they counted).
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    files: Arc<BTreeMap<PathBuf, Arc<str>>>,
    limits: Option<Arc<(Limits, Mutex<Used>)>>,
}

/// Bounds on one load's reads through [`Overrides::read_to_string`]: the
/// daemon's loads, whose files a client can write (an include fanned out a
/// thousand times keeps a thread busy for minutes), and the setup page's
/// checks of drafts, whose includes name files a client chose.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Files read, drafts included.
    pub max_files: usize,
    /// Bytes read, drafts included.
    pub max_bytes: u64,
    /// When set, a file read from disk must be inside one of these
    /// directories (symbolic links followed) or be one of `also`.
    pub roots: Option<Vec<PathBuf>>,
    /// Files allowed outside `roots`.
    pub also: Vec<PathBuf>,
}

#[derive(Debug, Default)]
struct Used {
    files: usize,
    bytes: u64,
}

impl Overrides {
    /// No overrides.
    pub fn new() -> Self {
        Overrides::default()
    }

    /// Read `path` from `text` from now on.
    pub fn insert(&mut self, path: &Path, text: impl Into<Arc<str>>) {
        Arc::make_mut(&mut self.files).insert(key(path), text.into());
    }

    /// Bound what is read from now on (counting starts at zero).
    pub fn limit(&mut self, mut limits: Limits) {
        let canon = |p: &PathBuf| std::fs::canonicalize(p).unwrap_or_else(|_| key(p));
        if let Some(r) = &mut limits.roots {
            *r = r.iter().map(canon).collect();
        }
        limits.also = limits.also.iter().map(canon).collect();
        self.limits = Some(Arc::new((limits, Mutex::new(Used::default()))));
    }

    /// The same [`Limits`] with nothing counted yet, and no drafts: for
    /// another load of the files on disk.
    pub fn renewed(&self) -> Self {
        Overrides {
            files: Arc::default(),
            limits: self
                .limits
                .as_ref()
                .map(|l| Arc::new((l.0.clone(), Mutex::new(Used::default())))),
        }
    }

    /// The same drafts and [`Limits`] with nothing counted yet: for a
    /// further check in one load, which reads the same files again.
    pub fn recounted(&self) -> Self {
        Overrides {
            files: self.files.clone(),
            ..self.renewed()
        }
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The draft of `path`, if there is one.
    pub fn get(&self, path: &Path) -> Option<&str> {
        if self.files.is_empty() {
            return None;
        }
        self.files.get(&key(path)).map(|s| &**s)
    }

    /// The text of `path`: the draft, else the file, within the
    /// [`Limits`] when there are some.
    pub fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        let Some(l) = &self.limits else {
            return match self.get(path) {
                Some(s) => Ok(s.to_string()),
                None => std::fs::read_to_string(path),
            };
        };
        let (limits, used) = &**l;
        let left = {
            let mut u = used.lock().unwrap_or_else(|e| e.into_inner());
            u.files += 1;
            if u.files > limits.max_files {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    format!(
                        "more than {} files read in one load: too many includes",
                        limits.max_files
                    ),
                ));
            }
            limits.max_bytes.saturating_sub(u.bytes)
        };
        let too_much = || {
            Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "more than {} KiB read in one load: too many or too large includes",
                    limits.max_bytes / 1024
                ),
            )
        };
        let text = match self.get(path) {
            Some(s) => s.to_string(),
            None => {
                if let Some(roots) = &limits.roots {
                    let c = std::fs::canonicalize(path)?;
                    let also: BTreeSet<&PathBuf> = limits.also.iter().collect();
                    if !roots.iter().any(|r| c.starts_with(r)) && !also.contains(&c) {
                        return Err(Error::new(
                            ErrorKind::PermissionDenied,
                            "outside the config's directory and the include directories: \
                             a draft may include only files there or files the saved config reads",
                        ));
                    }
                }
                let md = std::fs::metadata(path)?;
                if !md.is_file() {
                    return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
                }
                if md.len() > left {
                    return Err(too_much());
                }
                let mut s = String::new();
                std::fs::File::open(path)?
                    .take(left + 1)
                    .read_to_string(&mut s)?;
                s
            }
        };
        let mut u = used.lock().unwrap_or_else(|e| e.into_inner());
        u.bytes += text.len() as u64;
        if u.bytes > limits.max_bytes {
            return Err(too_much());
        }
        Ok(text)
    }

    /// Whether `path` is a draft or a file on disk.
    pub fn is_file(&self, path: &Path) -> bool {
        self.get(path).is_some() || path.is_file()
    }

    /// The drafts' paths.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().map(PathBuf::as_path)
    }
}

/// `path` absolute, with `.` and `..` resolved by name.
pub fn normalize(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn key(path: &Path) -> PathBuf {
    normalize(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_found_by_any_spelling_of_its_path() {
        let mut o = Overrides::new();
        let d = std::env::temp_dir().join("kiseki-overrides-test");
        o.insert(&d.join("a/printer.kdl"), "x");
        assert_eq!(o.get(&d.join("a/./b/../printer.kdl")), Some("x"));
        assert!(o.is_file(&d.join("a/printer.kdl")));
        assert!(!o.is_file(&d.join("a/other.kdl")));
        assert_eq!(o.read_to_string(&d.join("a/printer.kdl")).unwrap(), "x");
        assert!(o.read_to_string(&d.join("a/other.kdl")).is_err());
    }

    #[test]
    fn limits_bound_files_bytes_and_places() {
        let d =
            std::env::temp_dir().join(format!("kiseki-overrides-limits-{}", std::process::id()));
        let inside = d.join("in");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("a.kdl"), "a 1\n").unwrap();
        std::fs::write(d.join("out.kdl"), "secret 1\n").unwrap();
        std::fs::write(d.join("also.kdl"), "also 1\n").unwrap();
        let mut o = Overrides::new();
        o.insert(&inside.join("draft.kdl"), "x 1\n");
        o.limit(Limits {
            max_files: 4,
            max_bytes: 1024,
            roots: Some(vec![inside.clone()]),
            also: vec![d.join("also.kdl")],
        });
        assert_eq!(o.read_to_string(&inside.join("a.kdl")).unwrap(), "a 1\n");
        assert_eq!(o.read_to_string(&d.join("also.kdl")).unwrap(), "also 1\n");
        let e = o.read_to_string(&inside.join("../out.kdl")).unwrap_err();
        assert!(e.to_string().contains("outside"), "{e}");
        assert!(o.read_to_string(&inside.join("draft.kdl")).is_ok());
        let e = o.read_to_string(&inside.join("a.kdl")).unwrap_err();
        assert!(e.to_string().contains("more than 4 files"), "{e}");

        let mut o = Overrides::new();
        o.insert(&inside.join("big.kdl"), "x".repeat(600));
        o.limit(Limits {
            max_files: 10,
            max_bytes: 1000,
            roots: None,
            also: Vec::new(),
        });
        assert!(o.read_to_string(&inside.join("big.kdl")).is_ok());
        let e = o.read_to_string(&inside.join("big.kdl")).unwrap_err();
        assert!(e.to_string().contains("KiB"), "{e}");
        // A clone counts against the same limits.
        let o2 = o.clone();
        assert!(o2.read_to_string(&inside.join("a.kdl")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
