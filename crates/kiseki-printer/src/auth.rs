// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! API tokens for the TCP port (DECIDED 2026-12-06).
//!
//! The token file is `<data>/tokens` ([`TOKEN_FILE`]): one `NAME TOKEN`
//! per line, blank lines and `#` comments ignored, mode 0600. A file that
//! group or others may read or write is refused (as ssh refuses a private
//! key): every token stops working until the mode is fixed. A token is
//! [`TOKEN_BYTES`] bytes from the OS random source (`/dev/urandom`), hex
//! encoded; `ks-printer token add` prints it once. No message of this
//! module carries a token's value.
//!
//! [`Tokens`] is the server's view of the file: read at start, read again
//! when its inode, size, times or mode change (the server looks once a
//! second) or on request (SIGHUP). [`Tokens::check`] compares in constant
//! time against every token, so neither the answer's timing nor an early
//! exit tells which bytes matched.
//!
//! The file is written whole (a temporary file of mode 0600 in the same
//! directory, then renamed into place), so a reader never sees half of it.
//! The verbs also hold an exclusive lock on `.<file>.lock` for their whole
//! read-modify-write, so two of them at once cannot lose an update or
//! write a removed token back. A file that does not parse keeps the
//! tokens last read (an editor that truncates before it writes cannot
//! revoke every name); only a mode error refuses every token.
// Real files and a plain wait outside every clock: the token file is read
// by the server's own real-time thread, never by a core thread.
#![allow(clippy::disallowed_methods)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;

/// The token file's name in the data directory.
pub const TOKEN_FILE: &str = "tokens";
/// Random bytes in a token (hex encoded: twice as many characters).
pub const TOKEN_BYTES: usize = 32;
/// Longest token name, characters.
pub const MAX_NAME: usize = 64;
/// Largest token file read, bytes (a few hundred tokens).
pub const MAX_FILE: u64 = 64 * 1024;
/// How often the server looks at the token file for a change.
pub const POLL: Duration = Duration::from_secs(1);

/// `<data>/tokens`.
pub fn token_file(data: &Path) -> PathBuf {
    data.join(TOKEN_FILE)
}

/// What to print when a token is required and none is configured; `file`
/// is the token file, named right after "no API tokens".
pub fn no_tokens(file: Option<&Path>) -> String {
    let at = file
        .map(|f| format!(" in {}", f.display()))
        .unwrap_or_default();
    format!(
        "no API tokens{at} and the password is off (`machine {{ password #false }}`): \
         create a token with `ks-printer token add --config CONFIG NAME`, or set a password"
    )
}

/// The warning when the default password ([`kiseki_api::DEFAULT_PASSWORD`])
/// opens the port at `addr`. `config_unread`: the printer config did not
/// load at start, so the default is in effect whatever it sets (user
/// decision 2026-12-16, K-920) until a config load succeeds.
pub fn default_password_warning(addr: &str, config_unread: bool) -> String {
    let p = kiseki_api::DEFAULT_PASSWORD;
    if config_unread {
        format!(
            "the printer config did not load, so the default password \"{p}\" opens {addr} \
             (a password the config sets, or `password #false`, takes effect only once it loads): \
             fix the config and reload"
        )
    } else {
        format!(
            "the default password \"{p}\" opens {addr}: set your own with \
             `machine {{ password \"...\" }}` in the printer config"
        )
    }
}

/// One token of the file. `Debug` leaves the value out.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    /// The token's name (the log names it; `token remove` takes it).
    pub name: String,
    token: String,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A token name: 1 to [`MAX_NAME`] of `A-Z a-z 0-9 . _ -`, and not a
/// token's shape (64 hex characters: a reversed `TOKEN NAME` line must
/// not load as a name, which would put a secret in the log).
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= MAX_NAME
        && !looks_like_token(n)
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A generated token's shape: exactly the [`TOKEN_BYTES`] bytes of a
/// token, hex. A token line must have it, and no name may look like one
/// (a reversed `TOKEN NAME` line must not load as a name, which would put
/// a secret in the log).
fn looks_like_token(t: &str) -> bool {
    t.len() == TOKEN_BYTES * 2 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The mode check: `Err` when group or others have any access.
fn check_mode(path: &Path, md: &std::fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = md.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "{}: group or others may access it (mode {mode:04o}); every token is refused until `chmod 600 {}`",
            path.display(),
            path.display()
        ));
    }
    Ok(())
}

/// Why a token file was refused. A mode error is like ssh's private key:
/// every token stops working until it is fixed. Any other refusal (a file
/// an editor has truncated before it writes, a FIFO, one over the size
/// bound) keeps the tokens last read: it cannot close every connection.
enum Refusal {
    Mode(String),
    Other(String),
}

impl Refusal {
    fn message(&self) -> &str {
        match self {
            Refusal::Mode(e) | Refusal::Other(e) => e,
        }
    }
}

/// Read the token file. A missing file is no tokens; a file group or
/// others may access, one over [`MAX_FILE`], or a malformed line is an
/// error (naming the line, never a token).
pub fn read_file(path: &Path) -> Result<Vec<Entry>, String> {
    read_file_at(path).map_err(|e| e.message().to_string())
}

fn read_file_at(path: &Path) -> Result<Vec<Entry>, Refusal> {
    let other = |e: String| Refusal::Other(e);
    // Only open a regular file: opening a FIFO placed there would block
    // the daemon (or this verb) for ever.
    let md = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(other(format!("{}: {e}", path.display()))),
    };
    if !md.is_file() {
        return Err(other(format!("{}: not a regular file", path.display())));
    }
    check_mode(path, &md).map_err(Refusal::Mode)?;
    if md.len() > MAX_FILE {
        return Err(other(format!(
            "{}: larger than {MAX_FILE} bytes",
            path.display()
        )));
    }
    let f = std::fs::File::open(path).map_err(|e| other(format!("{}: {e}", path.display())))?;
    let md = f
        .metadata()
        .map_err(|e| other(format!("{}: {e}", path.display())))?;
    if !md.is_file() {
        return Err(other(format!("{}: not a regular file", path.display())));
    }
    let mut text = String::new();
    f.take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .map_err(|e| other(format!("{}: {e}", path.display())))?;
    let mut out: Vec<Entry> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut w = l.split_whitespace();
        let (Some(name), Some(token), None) = (w.next(), w.next(), w.next()) else {
            return Err(other(format!(
                "{}:{}: expected `NAME TOKEN`",
                path.display(),
                i + 1
            )));
        };
        if !valid_name(name) {
            return Err(other(format!(
                "{}:{}: a name is 1 to {MAX_NAME} of A-Z a-z 0-9 . _ - (and not 64 hex characters)",
                path.display(),
                i + 1
            )));
        }
        if !looks_like_token(token) {
            return Err(other(format!(
                "{}:{}: the token of `{name}` is not {} hex characters",
                path.display(),
                i + 1,
                TOKEN_BYTES * 2
            )));
        }
        if out.iter().any(|e| e.name == name) {
            return Err(other(format!(
                "{}:{}: `{name}` is named twice",
                path.display(),
                i + 1
            )));
        }
        out.push(Entry {
            name: name.into(),
            token: token.into(),
        });
    }
    Ok(out)
}

/// Write the whole file: a new file of mode 0600 beside it, then renamed
/// into place (the directory is created if missing, mode 0700).
fn write_file(path: &Path, entries: &[Entry]) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_file_name(format!(".{TOKEN_FILE}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut text = String::from(
        "# Kiseki API tokens: NAME TOKEN per line (ks-printer token add|list|remove).\n",
    );
    for e in entries {
        text.push_str(&e.name);
        text.push(' ');
        text.push_str(&e.token);
        text.push('\n');
    }
    let r = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// A new token: [`TOKEN_BYTES`] bytes of the OS random source, hex.
pub fn generate() -> Result<String, String> {
    let mut b = [0u8; TOKEN_BYTES];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Hold an exclusive lock on `.<TOKEN_FILE>.lock` beside the file for a
/// whole read-modify-write (closing the returned file releases it).
fn lock(path: &Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let l = dir.join(format!(".{TOKEN_FILE}.lock"));
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&l)
        .map_err(|e| format!("{}: {e}", l.display()))?;
    f.lock()
        .map_err(|e| format!("{}: cannot lock: {e}", l.display()))?;
    Ok(f)
}

/// `token add NAME`: a new token under `name` in the file at `path`; the
/// token is returned (to be shown once).
pub fn add(path: &Path, name: &str) -> Result<String, String> {
    if !valid_name(name) {
        return Err(format!(
            "`{name}`: a name is 1 to {MAX_NAME} of A-Z a-z 0-9 . _ - (and not 64 hex characters)"
        ));
    }
    let _lock = lock(path)?;
    let mut v = read_file(path)?;
    if v.iter().any(|e| e.name == name) {
        return Err(format!(
            "a token named `{name}` exists (remove it first to replace it)"
        ));
    }
    let token = generate()?;
    v.push(Entry {
        name: name.into(),
        token: token.clone(),
    });
    write_file(path, &v)?;
    Ok(token)
}

/// `token list`: the names, in file order.
pub fn list(path: &Path) -> Result<Vec<String>, String> {
    Ok(read_file(path)?.into_iter().map(|e| e.name).collect())
}

/// `token remove NAME`.
pub fn remove(path: &Path, name: &str) -> Result<(), String> {
    let _lock = lock(path)?;
    let mut v = read_file(path)?;
    let n = v.len();
    v.retain(|e| e.name != name);
    if v.len() == n {
        return Err(format!("no token named `{name}`"));
    }
    write_file(path, &v)
}

/// Compare in time that depends only on the lengths, never on where the
/// bytes differ.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = u8::from(a.len() != b.len());
    for (i, y) in b.iter().enumerate() {
        diff |= a.get(i).copied().unwrap_or(0) ^ y;
    }
    diff == 0
}

/// What identifies a version of the file: inode, size, mode, modification
/// and change times (a `chmod` changes only the last two).
type Stamp = (u64, u64, u32, i64, i64, i64, i64);

fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| {
        (
            m.ino(),
            m.size(),
            m.mode(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    })
}

#[derive(Default)]
struct Snap {
    entries: Vec<Entry>,
    error: Option<String>,
    stamp: Option<Stamp>,
    /// The password's credential (`None`: passwords off).
    password: Option<String>,
    /// The password changed since the watcher last looked: its
    /// connections are to be closed.
    password_gone: bool,
    /// The password became the default one since the watcher last looked
    /// (a reload brought it back): the watcher warns.
    default_back: bool,
}

/// A change [`Tokens::refresh`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Names that no longer open anything (removed, their token changed,
    /// or every name when the file is now refused).
    pub removed: Vec<String>,
    /// Tokens usable now.
    pub count: usize,
    /// Why the file is refused, if it is.
    pub error: Option<String>,
    /// The password was changed to the default one
    /// ([`kiseki_api::DEFAULT_PASSWORD`]).
    pub default_password: bool,
}

/// The server's view of the token file.
pub struct Tokens {
    path: PathBuf,
    st: RwLock<Snap>,
    /// A reload was asked for (SIGHUP), or the watcher is to look at its
    /// stop flag. Set under the mutex so a wake-up cannot be lost.
    wake: Mutex<Waited>,
    cv: Condvar,
}

/// [`Tokens::wait`]'s state: a reload was asked for, or the server is
/// stopping.
#[derive(Default)]
struct Waited {
    reload: bool,
    stop: bool,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("path", &self.path)
            .field("count", &self.count())
            .finish_non_exhaustive()
    }
}

impl Tokens {
    /// Read `path` now (a missing file: no tokens; a refused one: no
    /// tokens and [`Tokens::error`]).
    pub fn open(path: &Path) -> Arc<Tokens> {
        let t = Arc::new(Tokens {
            path: path.to_path_buf(),
            st: RwLock::new(Snap::default()),
            wake: Mutex::new(Waited::default()),
            cv: Condvar::new(),
        });
        t.refresh(true);
        t
    }

    fn snap(&self) -> std::sync::RwLockReadGuard<'_, Snap> {
        self.st.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Tokens usable now.
    pub fn count(&self) -> usize {
        self.snap().entries.len()
    }

    /// Why the file is refused, if it is.
    pub fn error(&self) -> Option<String> {
        self.snap().error.clone()
    }

    /// `Ok` when a password is set or at least one token is usable;
    /// otherwise what to say (the file's error, or [`no_tokens`]).
    pub fn usable(&self) -> Result<(), String> {
        let s = self.snap();
        if s.password.is_some() {
            return Ok(());
        }
        match (&s.error, s.entries.len()) {
            (Some(e), _) => Err(e.clone()),
            (None, 0) => Err(no_tokens(Some(&self.path))),
            _ => Ok(()),
        }
    }

    /// The name of the token `presented` is, compared in constant time
    /// against every token and the password's credential (no early exit).
    /// The password's name is [`kiseki_api::PASSWORD_NAME`], which no
    /// token name can be ([`valid_name`]).
    pub fn check(&self, presented: &str) -> Option<String> {
        let s = self.snap();
        let mut found: Option<&str> = None;
        for e in &s.entries {
            if ct_eq(presented.as_bytes(), e.token.as_bytes()) {
                found = Some(&e.name);
            }
        }
        if let Some(p) = &s.password
            && ct_eq(presented.as_bytes(), p.as_bytes())
        {
            found = Some(kiseki_api::PASSWORD_NAME);
        }
        found.map(str::to_string)
    }

    /// Set the password's credential (`None`: passwords off), from the
    /// printer config at start and on every config load. A change closes
    /// the connections opened with the old one (through the watcher,
    /// which is woken).
    pub fn set_password(&self, credential: Option<&str>) {
        {
            let mut g = self.st.write().unwrap_or_else(|e| e.into_inner());
            if g.password.as_deref() == credential {
                return;
            }
            g.password_gone |= g.password.is_some();
            g.password = credential.map(str::to_string);
            g.default_back = credential.is_some_and(|c| {
                c == kiseki_api::password_credential(kiseki_api::DEFAULT_PASSWORD)
            });
        }
        self.request_reload();
    }

    /// Set the password's credential at start, before the server runs:
    /// nothing to close and nothing to warn about again (the startup line
    /// does).
    pub fn init_password(&self, credential: Option<&str>) {
        let mut g = self.st.write().unwrap_or_else(|e| e.into_inner());
        g.password = credential.map(str::to_string);
        g.password_gone = false;
        g.default_back = false;
    }

    /// A password is set.
    pub fn has_password(&self) -> bool {
        self.snap().password.is_some()
    }

    /// The password set is the default one ([`kiseki_api::DEFAULT_PASSWORD`]).
    pub fn password_is_default(&self) -> bool {
        self.snap().password.as_deref()
            == Some(&kiseki_api::password_credential(
                kiseki_api::DEFAULT_PASSWORD,
            ))
    }

    /// Ask for a reload (SIGHUP): the watcher reads the file at once.
    pub fn request_reload(&self) {
        self.lock_wake().reload = true;
        self.cv.notify_all();
    }

    /// Wake the watcher without a reload (the server is stopping). The
    /// flag is set under the mutex, so a watcher about to wait returns at
    /// once instead of sleeping a whole poll.
    pub fn wake(&self) {
        self.lock_wake().stop = true;
        self.cv.notify_all();
    }

    fn lock_wake(&self) -> std::sync::MutexGuard<'_, Waited> {
        self.wake.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wait up to `limit` for [`Tokens::request_reload`] or
    /// [`Tokens::wake`]; `true` when a reload was asked for.
    pub fn wait(&self, limit: Duration) -> bool {
        let mut g = self.lock_wake();
        if !g.reload && !g.stop {
            g = self
                .cv
                .wait_timeout(g, limit)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        std::mem::take(&mut g.reload)
    }

    /// Read the file again if it changed (or always, with `force`).
    /// `Some` when what it holds or its error changed.
    pub fn refresh(&self, force: bool) -> Option<Change> {
        let now = stamp(&self.path);
        if !force && now == self.snap().stamp {
            return None;
        }
        let read = read_file_at(&self.path);
        let mut g = self.st.write().unwrap_or_else(|e| e.into_inner());
        g.stamp = now;
        let password_gone = std::mem::take(&mut g.password_gone);
        let default_password = std::mem::take(&mut g.default_back);
        let (entries, error) = match read {
            Ok(v) => (v, None),
            // A mode error refuses every token (as built). Any other
            // refusal (a file half-written by an editor, a FIFO, a file
            // over the bound) keeps the tokens last read: it must not
            // close every connection over a transient write.
            Err(Refusal::Mode(e)) => (Vec::new(), Some(e)),
            Err(e) => (g.entries.clone(), Some(e.message().to_string())),
        };
        if g.entries == entries && g.error == error && !password_gone && !default_password {
            return None;
        }
        let mut removed: Vec<String> = g
            .entries
            .iter()
            .filter(|o| !entries.contains(o))
            .map(|o| o.name.clone())
            .collect();
        if password_gone {
            removed.push(kiseki_api::PASSWORD_NAME.to_string());
        }
        g.entries = entries;
        g.error = error.clone();
        Some(Change {
            removed,
            count: g.entries.len(),
            error,
            default_password,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-auth-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn add_list_remove_and_the_file_mode() {
        let d = dir("verbs");
        let p = token_file(&d.join("data"));
        assert_eq!(list(&p).unwrap(), Vec::<String>::new());
        let a = add(&p, "phone").unwrap();
        assert_eq!(a.len(), TOKEN_BYTES * 2);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        let b = add(&p, "laptop").unwrap();
        assert_ne!(a, b);
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
        let dmode = std::fs::metadata(p.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dmode, 0o700, "{dmode:o}");
        assert_eq!(list(&p).unwrap(), ["phone", "laptop"]);
        assert!(add(&p, "phone").unwrap_err().contains("exists"));
        assert!(add(&p, "a b").is_err());
        assert!(add(&p, "").is_err());
        remove(&p, "phone").unwrap();
        assert_eq!(list(&p).unwrap(), ["laptop"]);
        assert!(remove(&p, "phone").unwrap_err().contains("no token"));
        // Only the file and the lock file are left.
        let mut names: Vec<String> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, [".tokens.lock", TOKEN_FILE]);
        // Group-readable: refused, and the message has no token in it.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        let e = list(&p).unwrap_err();
        assert!(e.contains("mode 0640") && !e.contains(&b), "{e}");
        assert!(add(&p, "x").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Review finding 1: `add` and `remove` hold a lock over the whole
    /// read-modify-write, so concurrent verbs lose nothing (and a `remove`
    /// racing an `add` cannot write the removed token back).
    #[test]
    fn concurrent_adds_keep_every_token() {
        let d = dir("parallel");
        let p = token_file(&d);
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let p = p.clone();
                std::thread::spawn(move || add(&p, &format!("n{i}")).unwrap())
            })
            .collect();
        let tokens: Vec<String> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        let names = list(&p).unwrap();
        assert_eq!(names.len(), 8, "{names:?}");
        for (i, t) in tokens.iter().enumerate() {
            assert!(names.contains(&format!("n{i}")), "{names:?}");
            let found = read_file(&p)
                .unwrap()
                .into_iter()
                .find(|e| &e.token == t)
                .map(|e| e.name);
            assert_eq!(found.as_deref(), Some(format!("n{i}").as_str()));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn malformed_lines_name_the_line_not_the_token() {
        use std::os::unix::fs::OpenOptionsExt;
        let d = dir("bad");
        std::fs::create_dir_all(&d).unwrap();
        let p = token_file(&d);
        let hex = |c: char| c.to_string().repeat(TOKEN_BYTES * 2);
        let w = |text: &str| {
            let _ = std::fs::remove_file(&p);
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&p)
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        };
        w(&format!("# c\n\nok {}\n", hex('a')));
        assert_eq!(list(&p).unwrap(), ["ok"]);
        w(&format!("ok {} extra\n", hex('a')));
        let e = list(&p).unwrap_err();
        assert!(e.contains(":1:") && !e.contains(&hex('a')), "{e}");
        w(&format!("ok {}\nok {}\n", hex('a'), hex('b')));
        assert!(list(&p).unwrap_err().contains("twice"));
        // A token must be 64 hex characters: a cut one is refused (and
        // never echoed).
        w(&format!("ok {}\n", &hex('a')[..40]));
        let e = list(&p).unwrap_err();
        assert!(e.contains("64 hex") && !e.contains(&hex('a')[..40]), "{e}");
        w(&format!("ok {}\n", hex('z')));
        assert!(list(&p).unwrap_err().contains("64 hex"));
        // A reversed `TOKEN NAME` line: the 64-hex first word is a token,
        // not a name; the secret must not be echoed or load as a name.
        w(&format!("{} phone\n", hex('c')));
        let e = list(&p).unwrap_err();
        assert!(e.contains(":1:") && !e.contains(&hex('c')), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn check_and_refresh() {
        let d = dir("refresh");
        let p = token_file(&d);
        let t = Tokens::open(&p);
        assert_eq!(t.count(), 0);
        assert!(t.usable().unwrap_err().contains("token add"));
        let a = add(&p, "a").unwrap();
        let c = t.refresh(false).unwrap();
        assert_eq!((c.removed.len(), c.count, c.error), (0, 1, None));
        assert_eq!(t.check(&a).as_deref(), Some("a"));
        assert_eq!(t.check(&a[..10]), None);
        assert_eq!(t.check(&format!("{a}0")), None);
        assert_eq!(t.check(""), None);
        assert_eq!(t.refresh(false), None, "unchanged");
        let b = add(&p, "b").unwrap();
        remove(&p, "a").unwrap();
        let c = t.refresh(false).unwrap();
        assert_eq!(c.removed, ["a"]);
        assert_eq!(t.check(&a), None);
        assert_eq!(t.check(&b).as_deref(), Some("b"));
        // A chmod alone is seen (ctime), and refuses every token.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let c = t.refresh(false).unwrap();
        assert_eq!(c.removed, ["b"]);
        assert!(c.error.is_some());
        assert_eq!(t.check(&b), None);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(t.refresh(false).unwrap().count, 1);
        assert_eq!(t.check(&b).as_deref(), Some("b"));
        // A file that stops parsing (an editor between truncate and write)
        // keeps the tokens last read: it revokes nothing (finding 4).
        std::fs::write(&p, "laptop\n").unwrap();
        let c = t.refresh(false).unwrap();
        assert_eq!((c.removed.len(), c.count), (0, 1));
        assert!(c.error.as_deref().unwrap_or("").contains(":1:"), "{c:?}");
        assert_eq!(t.check(&b).as_deref(), Some("b"));
        assert_eq!(t.refresh(false), None, "the same error is not logged again");
        // The file back in shape: the error goes, nothing was revoked.
        std::fs::write(&p, format!("b {b}\n")).unwrap();
        let c = t.refresh(false).unwrap();
        assert_eq!((c.removed.len(), c.count, c.error), (0, 1, None));
        assert_eq!(t.check(&b).as_deref(), Some("b"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Review finding 10: a wake-up before the wait is not lost (it is a
    /// flag under the mutex), so shutdown does not wait a whole poll.
    #[test]
    fn a_wake_before_the_wait_ends_it_at_once() {
        let d = dir("wake");
        std::fs::create_dir_all(&d).unwrap();
        let p = token_file(&d);
        let t = Tokens::open(&p);
        t.wake();
        let t0 = std::time::Instant::now();
        assert!(!t.wait(Duration::from_secs(30)));
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Review finding 13: a FIFO at the token file's path is refused
    /// without opening it (which would block for ever).
    #[test]
    fn a_fifo_is_not_opened() {
        let d = dir("fifo");
        std::fs::create_dir_all(&d).unwrap();
        let p = token_file(&d);
        let ok = std::process::Command::new("mkfifo").arg(&p).status();
        let Ok(ok) = ok else {
            // No mkfifo: nothing to test here.
            return;
        };
        assert!(ok.success());
        let e = list(&p).unwrap_err();
        assert!(e.contains("not a regular file"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abd", b"abc"));
        assert!(!ct_eq(b"ab", b"abc"));
        assert!(!ct_eq(b"abcd", b"abc"));
        assert!(!ct_eq(b"", b"a"));
        // Debug never shows a token.
        let e = Entry {
            name: "n".into(),
            token: "sekrit".into(),
        };
        assert!(!format!("{e:?}").contains("sekrit"));
    }
}
