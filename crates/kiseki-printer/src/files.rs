// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The G-code directory: one flat directory, names are single path
//! components, nothing outside it is ever opened
//!. Slice 1 lists and opens;
//! slice 3a adds [`store`] (the upload: a temporary name, then a rename)
//! and [`delete`].

use kiseki_api::{ApiError, ErrorCode, FileInfo, MAX_UPLOAD, UploadResult};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// File name extensions listed (lower case).
pub const EXTENSIONS: [&str; 3] = ["gcode", "gco", "g"];

/// A name that may be opened: one normal path component, no leading dot.
pub fn valid_name(name: &str) -> bool {
    let mut c = Path::new(name).components();
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        // Control characters (NUL, CR, LF, ESC, DEL, C1): a name goes
        // verbatim into events, listings and terminals.
        && !name.chars().any(char::is_control)
        && matches!((c.next(), c.next()), (Some(Component::Normal(_)), None))
}

/// The longest name, in bytes (the common file-system limit of one path
/// component).
pub const MAX_NAME_BYTES: usize = 255;

/// Whether `name` has one of the listed G-code [`EXTENSIONS`].
pub fn gcode_ext(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| EXTENSIONS.contains(&x.to_ascii_lowercase().as_str()))
}

fn bad_name(name: &str) -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        format!(
            "`{}`: a file name without a path (no separators, no leading dot, no control characters, at most {MAX_NAME_BYTES} bytes)",
            name.escape_debug()
        ),
    )
}

/// A name an upload or a delete may use: [`valid_name`] with a G-code
/// extension (anything else would never be listed).
pub fn check_writable_name(name: &str) -> Result<(), ApiError> {
    if !valid_name(name) {
        return Err(bad_name(name));
    }
    if !gcode_ext(name) {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            format!(
                "`{}`: not a G-code file name (extensions: {})",
                name.escape_debug(),
                EXTENSIONS.join(", ")
            ),
        ));
    }
    Ok(())
}

/// The refusal for the running (or starting) job's file.
pub fn in_use_error(name: &str, summary: kiseki_api::Summary) -> ApiError {
    ApiError::state(
        summary,
        format!("`{name}` is the file of the running job (cancel it or wait for its end)"),
    )
}

/// Decode a percent-encoded path segment (`%20` and the like; `+` stays a
/// plus). `None`: a malformed escape or not UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A hold on a name, released when dropped ([`store`]'s `reserve`).
pub type Reservation = Box<dyn std::any::Any>;

/// An upload being received: a temporary file in the G-code directory (a
/// leading-dot name, never listed or opened as a job). [`Spool::commit`]
/// gives it its name; dropped without that, it is removed and the directory
/// is as it was.
pub struct Spool {
    file: std::fs::File,
    tmp: PathBuf,
    len: u64,
}

fn io_error(what: &str, e: &std::io::Error) -> ApiError {
    ApiError::new(ErrorCode::Io, format!("{what}: {e}"))
}

impl Spool {
    /// An empty temporary file in `dir`, which is created when missing.
    pub fn create(dir: &Path) -> Result<Spool, ApiError> {
        std::fs::create_dir_all(dir).map_err(|e| io_error(&dir.display().to_string(), &e))?;
        static N: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".upload-{}-{}.part",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| io_error(&tmp.display().to_string(), &e))?;
        Ok(Spool { file, tmp, len: 0 })
    }

    /// Sync the file and rename it over `name` in its directory. A refused
    /// `reserve(name)` leaves the directory as it was; what it answers is
    /// held until the rename is done. The daemon's
    /// ([`crate::core::DaemonHandle::reserve_upload`]) refuses the file of
    /// the queued or running job, and while it is held a `job.start` of the
    /// name is refused: the name always means what the running job prints.
    pub fn commit(
        mut self,
        name: &str,
        reserve: &dyn Fn(&str) -> Result<Reservation, ApiError>,
    ) -> Result<UploadResult, ApiError> {
        check_writable_name(name)?;
        self.file.flush().map_err(|e| io_error(name, &e))?;
        self.file.sync_all().map_err(|e| io_error(name, &e))?;
        let _reserved = reserve(name)?;
        let target = self.tmp.with_file_name(name);
        let replaced = match std::fs::symlink_metadata(&target) {
            Ok(md) if md.is_file() => true,
            Ok(_) => {
                return Err(ApiError::new(
                    ErrorCode::Io,
                    format!("`{name}` exists and is not a regular file (left untouched)"),
                ));
            }
            Err(_) => false,
        };
        std::fs::rename(&self.tmp, &target).map_err(|e| io_error(name, &e))?;
        Ok(UploadResult {
            name: name.to_string(),
            size: self.len,
            replaced,
        })
    }
}

impl Write for Spool {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(buf)?;
        self.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        // After a commit the name is gone, and never used again.
        let _ = std::fs::remove_file(&self.tmp);
    }
}

/// Write an upload: `len` bytes of `body` go to a [`Spool`], which becomes
/// `name`. A reader that ends early, a failed write or a refused
/// `reserve(name)` leaves `dir` as it was. `reserve(name)` is asked before
/// anything is written (and its answer dropped at once) and again by
/// [`Spool::commit`].
pub fn store(
    dir: &Path,
    name: &str,
    body: &mut dyn Read,
    len: u64,
    reserve: &dyn Fn(&str) -> Result<Reservation, ApiError>,
) -> Result<UploadResult, ApiError> {
    check_writable_name(name)?;
    if len > MAX_UPLOAD {
        return Err(too_large(len));
    }
    drop(reserve(name)?);
    let mut spool = Spool::create(dir)?;
    let n = std::io::copy(&mut body.take(len), &mut spool).map_err(|e| io_error("upload", &e))?;
    if n != len {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            format!("upload ended after {n} of {len} bytes"),
        ));
    }
    spool.commit(name, reserve)
}

/// Remove upload temporaries (`.upload-<pid>-<n>.part`) a crashed daemon
/// left in `dir`; run once at start, before any upload. Returns how many
/// went. The print-files directory is shared by every printer's daemon
/// (K-853): only a temporary whose process is gone goes, never one of a
/// running daemon's uploads in progress. Without `/proc` (not Linux) every
/// process counts as alive: nothing goes (a leftover is never listed).
pub fn sweep_partials(dir: &Path) -> usize {
    sweep_partials_with(dir, &|pid| {
        !Path::new("/proc/self").exists() || Path::new("/proc").join(pid.to_string()).exists()
    })
}

/// [`sweep_partials`] with `alive(pid)` deciding whose temporaries stay.
fn sweep_partials_with(dir: &Path, alive: &dyn Fn(u32) -> bool) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            let pid = n
                .strip_prefix(".upload-")
                .and_then(|r| r.strip_suffix(".part"))
                .and_then(|r| r.split_once('-'))
                .and_then(|(pid, _)| pid.parse::<u32>().ok());
            pid.is_some_and(|p| !alive(p)) && e.file_type().is_ok_and(|t| t.is_file())
        })
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// The refusal of an upload of `len` bytes.
pub fn too_large(len: u64) -> ApiError {
    ApiError::new(
        ErrorCode::TooLarge,
        format!("{len} bytes: uploads are limited to {MAX_UPLOAD} bytes"),
    )
}

/// Remove `name` from `dir` (a regular file with a G-code extension; a
/// symbolic link or a directory is refused). `in_use` is asked right
/// before the removal.
pub fn delete(
    dir: &Path,
    name: &str,
    in_use: &dyn Fn(&str) -> Option<ApiError>,
) -> Result<(), ApiError> {
    check_writable_name(name)?;
    let p = resolve(dir, name)?;
    if let Some(e) = in_use(name) {
        return Err(e);
    }
    std::fs::remove_file(&p).map_err(|e| ApiError::new(ErrorCode::Io, format!("{name}: {e}")))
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
        if !valid_name(&name) || !gcode_ext(&name) {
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
        return Err(bad_name(name));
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

/// A file of the G-code directory opened for `GET /api/files/NAME`: the
/// percent-decoded `raw` name must be a listed G-code file (a valid name,
/// a G-code extension, a regular file and not a symbolic link, checked on
/// the opened handle too). Answers the file, its size and its name.
pub fn open_download(dir: &Path, raw: &str) -> Result<(std::fs::File, u64, String), ApiError> {
    use std::os::unix::fs::MetadataExt;
    let name = percent_decode(raw).ok_or_else(|| {
        ApiError::new(
            ErrorCode::BadRequest,
            "malformed percent-encoding in the name",
        )
    })?;
    check_writable_name(&name)?;
    let p = resolve(dir, &name)?;
    let io = |e: std::io::Error| ApiError::new(ErrorCode::Io, format!("{name}: {e}"));
    let before = std::fs::symlink_metadata(&p).map_err(io)?;
    let f = std::fs::File::open(&p).map_err(io)?;
    let md = f.metadata().map_err(io)?;
    // Replaced by something else between the look and the open.
    if !md.is_file() || md.ino() != before.ino() || md.dev() != before.dev() {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            format!("`{name}` changed while it was opened"),
        ));
    }
    Ok((f, md.len(), name))
}

/// The `Content-Disposition` value of a download: an attachment named
/// `name`, percent-encoded (RFC 6266 and 8187 `filename*`), with a plain
/// ASCII fallback.
pub fn content_disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' && c != '%' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut enc = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            enc.push(b as char);
        } else {
            enc.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{enc}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_names() {
        assert_eq!(
            content_disposition("a b\u{e9}.gcode"),
            "attachment; filename=\"a_b_.gcode\"; filename*=UTF-8''a%20b%C3%A9.gcode"
        );
        let d = std::env::temp_dir().join(format!("kiseki-dl-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x y.gcode"), b"G28\n").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        let (_, len, name) = open_download(&d, "x%20y.gcode").unwrap();
        assert_eq!((len, name.as_str()), (4, "x y.gcode"));
        assert_eq!(
            open_download(&d, "notes.txt").unwrap_err().code,
            ErrorCode::BadRequest
        );
        assert_eq!(
            open_download(&d, "..%2Fx.gcode").unwrap_err().code,
            ErrorCode::BadRequest
        );
        assert_eq!(
            open_download(&d, "none.gcode").unwrap_err().code,
            ErrorCode::NotFound
        );
        std::os::unix::fs::symlink(d.join("x y.gcode"), d.join("l.gcode")).unwrap();
        assert_eq!(
            open_download(&d, "l.gcode").unwrap_err().code,
            ErrorCode::NotFound
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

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
            // Review 3a finding 3: control characters.
            "a\r\nFAKE EVENT.gcode",
            "a\u{1b}[2Jb.gcode",
            "tab\t.gcode",
            "del\u{7f}.gcode",
            "c1\u{9b}.gcode",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
            assert_eq!(
                check_writable_name(bad).unwrap_err().code,
                ErrorCode::BadRequest
            );
        }
        // Decoded first, then checked: an escaped control is refused too.
        let n = percent_decode("a%0d%0aFAKE%20EVENT.gcode").unwrap();
        assert!(!valid_name(&n));
        assert!(!check_writable_name(&n).unwrap_err().message.contains('\n'));
        assert!(valid_name(&"a".repeat(MAX_NAME_BYTES)));
        assert!(!valid_name(&"a".repeat(MAX_NAME_BYTES + 1)));
    }

    #[test]
    fn list_and_resolve_stay_inside() {
        let d = std::env::temp_dir().join(format!("kiseki-printer-files-{}", std::process::id()));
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

    fn dir(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("kiseki-printer-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn free(_: &str) -> Option<ApiError> {
        None
    }

    fn free_r(_: &str) -> Result<Box<dyn std::any::Any>, ApiError> {
        Ok(Box::new(()))
    }

    #[test]
    fn store_writes_renames_and_refuses() {
        let d = dir("store");
        // The directory is created; a new file, then a replacement.
        let r = store(&d, "a b.gcode", &mut &b"G28\n"[..], 4, &free_r).unwrap();
        assert_eq!((r.size, r.replaced), (4, false));
        let r = store(&d, "a b.gcode", &mut &b"G28\nG1 X1\n"[..], 10, &free_r).unwrap();
        assert!(r.replaced);
        assert_eq!(
            std::fs::read_to_string(d.join("a b.gcode")).unwrap(),
            "G28\nG1 X1\n"
        );
        // A body shorter than announced, a bad name, a wrong extension, a
        // file in use, too large: nothing changes and no temporary is left.
        let e = store(&d, "a b.gcode", &mut &b"G2"[..], 4, &free_r).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
        for n in ["../x.gcode", ".x.gcode", "x.txt", ""] {
            let e = store(&d, n, &mut &b"x"[..], 1, &free_r).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadRequest, "{n}");
        }
        let busy = |n: &str| -> Result<Box<dyn std::any::Any>, ApiError> {
            Err(in_use_error(n, kiseki_api::Summary::Printing))
        };
        let e = store(&d, "a b.gcode", &mut &b"M84\n"[..], 4, &busy).unwrap_err();
        assert_eq!(e.code, ErrorCode::State);
        let e = store(&d, "big.gcode", &mut &b""[..], MAX_UPLOAD + 1, &free_r).unwrap_err();
        assert_eq!(e.code, ErrorCode::TooLarge);
        assert_eq!(
            std::fs::read_to_string(d.join("a b.gcode")).unwrap(),
            "G28\nG1 X1\n"
        );
        let names: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a b.gcode"]);
        // A directory in the way is left alone.
        std::fs::create_dir(d.join("sub.gcode")).unwrap();
        let e = store(&d, "sub.gcode", &mut &b"x"[..], 1, &free_r).unwrap_err();
        assert_eq!(e.code, ErrorCode::Io);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Review 3a note 10: leftovers of a crash go at start; nothing else.
    /// K-853 review finding 5: the directory is shared, so a temporary of
    /// a live process (another printer's daemon uploading) stays.
    #[test]
    fn sweep_removes_only_upload_temporaries_of_dead_processes() {
        let d = dir("sweep");
        let me = std::process::id();
        std::fs::create_dir_all(d.join(".upload-7-2.part.d")).unwrap();
        let live = format!(".upload-{me}-0.part");
        for n in [
            ".upload-7-0.part",
            ".upload-99-3.part",
            live.as_str(),
            "a.gcode",
            ".upload-x",
            ".upload-x-1.part",
        ] {
            std::fs::write(d.join(n), "x").unwrap();
        }
        assert_eq!(sweep_partials_with(&d, &|p| p == me), 2);
        let mut left: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let mut want = vec![
            live.clone(),
            ".upload-7-2.part.d".to_string(),
            ".upload-x".to_string(),
            ".upload-x-1.part".to_string(),
            "a.gcode".to_string(),
        ];
        want.sort();
        assert_eq!(left, want);
        // The real liveness check: this process is alive.
        assert_eq!(sweep_partials(&d), 0);
        assert!(d.join(&live).exists());
        assert_eq!(sweep_partials(&d.join("missing")), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn delete_only_regular_files_not_in_use() {
        let d = dir("delete");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.gcode"), "G28\n").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", d.join("link.gcode")).unwrap();
        let busy = |n: &str| Some(in_use_error(n, kiseki_api::Summary::Printing));
        assert_eq!(
            delete(&d, "a.gcode", &busy).unwrap_err().code,
            ErrorCode::State
        );
        assert!(d.join("a.gcode").exists());
        delete(&d, "a.gcode", &free).unwrap();
        assert!(!d.join("a.gcode").exists());
        assert_eq!(
            delete(&d, "a.gcode", &free).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            delete(&d, "link.gcode", &free).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            delete(&d, "../a.gcode", &free).unwrap_err().code,
            ErrorCode::BadRequest
        );
        assert!(std::fs::symlink_metadata(d.join("link.gcode")).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b.gcode").as_deref(), Some("a b.gcode"));
        assert_eq!(percent_decode("a+b").as_deref(), Some("a+b"));
        assert_eq!(percent_decode("%2e%2E%2fx").as_deref(), Some("../x"));
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(percent_decode("%2"), None);
        assert_eq!(percent_decode("%ff"), None);
    }
}
