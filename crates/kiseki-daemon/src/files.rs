// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The G-code directory: one flat directory, names are single path
//! components, nothing outside it is ever opened
//! (`docs/daemon-proposal.md`, section 5). Slice 1 only lists and opens;
//! files get there by copying.

use kiseki_api::{ApiError, ErrorCode, FileInfo};
use std::path::{Component, Path, PathBuf};

/// File name extensions listed (lower case).
pub const EXTENSIONS: [&str; 3] = ["gcode", "gco", "g"];

/// A name that may be opened: one normal path component, no leading dot.
pub fn valid_name(name: &str) -> bool {
    let mut c = Path::new(name).components();
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && matches!((c.next(), c.next()), (Some(Component::Normal(_)), None))
}

/// The regular files of `dir` with a G-code extension, by name. A missing
/// directory is an empty list.
pub fn list(dir: &Path) -> std::io::Result<Vec<FileInfo>> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for e in rd {
        let e = e?;
        let Some(name) = e.file_name().to_str().map(String::from) else {
            continue;
        };
        let ext = Path::new(&name)
            .extension()
            .and_then(|x| x.to_str())
            .map(str::to_ascii_lowercase);
        if !valid_name(&name) || !ext.is_some_and(|x| EXTENSIONS.contains(&x.as_str())) {
            continue;
        }
        // Not followed: a symbolic link could point outside the directory.
        let md = std::fs::symlink_metadata(e.path())?;
        if md.is_file() {
            out.push(FileInfo {
                name,
                size: md.len(),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The path of `name` in `dir`: a valid name of an existing regular file
/// (not a symbolic link).
pub fn resolve(dir: &Path, name: &str) -> Result<PathBuf, ApiError> {
    if !valid_name(name) {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            format!("`{name}`: a file name without a path (no separators, no leading dot)"),
        ));
    }
    let p = dir.join(name);
    match std::fs::symlink_metadata(&p) {
        Ok(md) if md.is_file() => Ok(p),
        Ok(_) => Err(ApiError::new(
            ErrorCode::NotFound,
            format!("`{name}` is not a regular file"),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ApiError::new(
            ErrorCode::NotFound,
            format!("no file `{name}` in {}", dir.display()),
        )),
        Err(e) => Err(ApiError::new(ErrorCode::Io, format!("{name}: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["a.gcode", "Benchy v2.gcode", "x"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden.gcode",
            "a/b.gcode",
            "/etc/passwd",
            "a\\b",
            "../x",
            "a\0b",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn list_and_resolve_stay_inside() {
        let d = std::env::temp_dir().join(format!("kiseki-daemon-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub.gcode")).unwrap();
        std::fs::write(d.join("b.gcode"), "G28\n").unwrap();
        std::fs::write(d.join("a.GCODE"), "G28\nG1 X1\n").unwrap();
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", d.join("link.gcode")).unwrap();
        let l = list(&d).unwrap();
        let names: Vec<&str> = l.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a.GCODE", "b.gcode"]);
        assert_eq!(l[1].size, 4);
        assert!(resolve(&d, "b.gcode").is_ok());
        assert_eq!(
            resolve(&d, "c.gcode").unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            resolve(&d, "link.gcode").unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            resolve(&d, "sub.gcode").unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            resolve(&d, "../b.gcode").unwrap_err().code,
            ErrorCode::BadRequest
        );
        assert_eq!(list(&d.join("missing")).unwrap(), Vec::new());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
