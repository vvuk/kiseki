// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Draft texts a loader reads in place of files on disk: the setup page
//! validates a draft of a printer config or board file with the loaders
//! that read the real files (`docs/config.md`, "Editing the config from
//! the web page").

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Files read from memory instead of from disk, keyed by absolute path
/// (made absolute against the working directory, `.` and `..` taken out by
/// their names; symbolic links are not followed). A file in the map exists
/// for the loader even when there is none on disk. Empty by default; cheap
/// to clone.
#[derive(Clone, Debug, Default)]
pub struct Overrides(Arc<BTreeMap<PathBuf, Arc<str>>>);

impl Overrides {
    /// No overrides.
    pub fn new() -> Self {
        Overrides::default()
    }

    /// Read `path` from `text` from now on.
    pub fn insert(&mut self, path: &Path, text: impl Into<Arc<str>>) {
        Arc::make_mut(&mut self.0).insert(key(path), text.into());
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The draft of `path`, if there is one.
    pub fn get(&self, path: &Path) -> Option<&str> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&key(path)).map(|s| &**s)
    }

    /// The text of `path`: the draft, else the file.
    pub fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        match self.get(path) {
            Some(s) => Ok(s.to_string()),
            None => std::fs::read_to_string(path),
        }
    }

    /// Whether `path` is a draft or a file on disk.
    pub fn is_file(&self, path: &Path) -> bool {
        self.get(path).is_some() || path.is_file()
    }

    /// The drafts' paths.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.0.keys().map(PathBuf::as_path)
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
}
