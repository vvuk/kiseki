// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A private copy of checked image bytes for a tool that reads a file by
//! path (`probe-rs download`): the bytes the prebuilt check vouched for, in a
//! directory only this user can enter, created exclusively, removed when the
//! copy is dropped (the flow makes it just before the download and drops it
//! right after). The user's file can then change after the check without
//! changing what is written (review of ksk-uxyw, finding 1).

use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The copy; dropping it removes the file and its directory.
#[derive(Debug)]
pub(crate) struct PrivateCopy {
    dir: PathBuf,
    file: PathBuf,
}

impl PrivateCopy {
    /// `bytes` as `<temp dir>/kiseki-flash-<random>/image.elf`: the
    /// directory mode 0700 and new (`mkdir` fails if the name exists), the
    /// file mode 0600 and new (`O_EXCL`).
    pub(crate) fn new(bytes: &[u8]) -> Result<Self, String> {
        let base = std::env::temp_dir();
        let mut last = String::new();
        for _ in 0..16 {
            // A random name (the standard library's per-process hash keys).
            let r = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish();
            let dir = base.join(format!("kiseki-flash-{}-{r:016x}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    last = format!("{}: {e}", dir.display());
                    continue;
                }
                Err(e) => return Err(format!("{}: {e}", dir.display())),
            }
            let file = dir.join("image.elf");
            let copy = PrivateCopy { dir, file };
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&copy.file)
                .map_err(|e| format!("{}: {e}", copy.file.display()))?;
            f.write_all(bytes)
                .and_then(|()| f.sync_all())
                .map_err(|e| format!("{}: {e}", copy.file.display()))?;
            return Ok(copy);
        }
        Err(format!("no fresh private directory: {last}"))
    }

    /// The copy's path, to hand to the tool.
    pub(crate) fn path(&self) -> &Path {
        &self.file
    }
}

impl Drop for PrivateCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_private_copy_holds_the_bytes_and_is_removed() {
        let a = PrivateCopy::new(b"checked").unwrap();
        let b = PrivateCopy::new(b"other").unwrap();
        assert_ne!(a.path(), b.path());
        assert_eq!(std::fs::read(a.path()).unwrap(), b"checked");
        let dir = a.path().parent().unwrap().to_path_buf();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(a.path()), 0o600);
        drop(a);
        assert!(!dir.exists());
        assert_eq!(std::fs::read(b.path()).unwrap(), b"other");
    }
}
