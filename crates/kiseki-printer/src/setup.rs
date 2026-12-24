// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon side of the setup page: the printer config's state
//! (`missing`, `empty`, `errors`, `ok`) with structured diagnostics, and
//! the `setup.*` methods that read, validate and write the printer config,
//! its includes and the user's board files (`docs/config.md`, "Editing the
//! config over the API").
//!
//! Files are named by file id ([`kiseki_api::setup`]); a path never comes
//! from the client, and a draft's `include` reads only files in the
//! config's directory or an include directory, or files the saved config
//! reads. Writes are atomic (a temporary file created anew in the same
//! directory, synced, renamed over the old one; the old file's mode kept,
//! `0600` for a new file and every backup), back the old content up to
//! `<data>/config-backups/<file id>/` (the [`BACKUPS_KEPT`] made last
//! kept), are refused when the file changed since the client read it
//! (`conflict`, by SHA-256) and while a job prints, is paused or is
//! starting ([`Gate`]).
//!
//! One [`Setup`] per daemon. Its [`Setup::load`] is the daemon's config
//! loader (start, `config.reload`, `SIGHUP`): every load records the
//! state the API reports. Every load, and every check of drafts, reads at
//! most [`LOAD_MAX_FILES`] files and [`LOAD_MAX_BYTES`] bytes.

use kiseki_api::setup::{
    Backup, BackupsResult, ConfigFile, ConfigKind, ConflictData, DeleteParams, DeviceSummary,
    Diagnostic, EditParams, EditResult, EditValue, FileKind, FilesResult, MAX_FILE, OptionSummary,
    OutlineArg, OutlineNode, OutlineParams, OutlineProp, OutlineResult, ReadParams, ReadResult,
    SetupCall, SetupConfig, SetupState, Severity, Span, ValidateParams, ValidateResult,
    ValidateSummary, WriteParams, WriteResult,
};
use kiseki_api::{ApiError, ErrorCode, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_kdl::edit;
use serde_json::Value;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Backups kept per file.
pub const BACKUPS_KEPT: usize = 20;

/// The most files one load reads (config, includes, boards, drafts).
pub const LOAD_MAX_FILES: usize = 128;

/// The most bytes one load reads.
pub const LOAD_MAX_BYTES: u64 = 8 << 20;

/// The mode of a new config file and of every backup.
pub const NEW_FILE_MODE: u32 = 0o600;

/// What the daemon does around a change to a file ([`Setup::write`],
/// [`Setup::delete`]): no job may start between [`Gate::open`] and
/// [`Gate::close`], and the change is refused when one runs or is
/// starting.
pub trait Gate {
    /// From now on no job starts; `Err` (and nothing held) when one prints,
    /// is paused or is starting.
    fn open(&self) -> Result<(), ApiError>;
    /// Jobs may start again.
    fn close(&self);
}

/// A [`Gate`] that never refuses (tests, a daemon without jobs).
pub struct NoGate;

impl Gate for NoGate {
    fn open(&self) -> Result<(), ApiError> {
        Ok(())
    }
    fn close(&self) {}
}

/// Closes a [`Gate`] when dropped.
struct Opened<'a>(&'a dyn Gate);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// The directory of the backups under the printer's data directory.
pub const BACKUP_DIR: &str = "config-backups";

/// What a [`Setup`] is made with.
#[derive(Clone, Debug, Default)]
pub struct SetupOptions {
    /// The printer config file (need not exist).
    pub config: PathBuf,
    /// The `--board-dir` directories.
    pub board_dirs: Vec<PathBuf>,
    /// The `--include-dir` directories.
    pub include_dirs: Vec<PathBuf>,
    /// The release package the daemon runs from, if any.
    pub package: Option<PathBuf>,
    /// The deploy tree the daemon runs from, if any: its `configs/` is
    /// searched last, and is not read-only as a package's files are.
    pub deploy: Option<PathBuf>,
    /// The printer's data directory (backups go below it).
    pub data: PathBuf,
    /// Whether the daemon can run `ks-fw` (`setup.state`'s `fw_tool`).
    pub fw_tool: bool,
    /// The config file was named (`--config`, `$KISEKI_CONFIG`) rather
    /// than the default place taken because there was none: a missing
    /// named file is more likely a mistyped path than a new printer.
    pub named: bool,
}

/// Adjusts a loaded config before the daemon takes it (`--sim`: the
/// simulator's saved data and probe calibration).
pub type Finish = Box<dyn Fn(PrinterConfig) -> PrinterConfig + Send + Sync>;

/// The config's state as of the last load.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// How it stands.
    pub kind: ConfigKind,
    /// Errors, or the warnings of a config that loaded.
    pub diagnostics: Vec<Diagnostic>,
}

/// The setup side of one daemon.
pub struct Setup {
    o: SetupOptions,
    /// `o.config` absolute.
    config: PathBuf,
    /// Its directory.
    dir: PathBuf,
    finish: Finish,
    /// The last load's outcome.
    status: Mutex<Status>,
    /// The outcome of the last load that succeeded: the config that runs
    /// (a failed reload keeps it). `None` before the first.
    running: Mutex<Option<Status>>,
    /// The files of the running config (of the last load while none
    /// runs), each with its hash then (`None`: not there):
    /// [`Setup::changed`] compares them with the disk.
    loaded: Mutex<Vec<(PathBuf, Option<String>)>>,
    /// Whether the default password opens the daemon's port
    /// ([`Setup::set_default_password`]).
    default_password: Mutex<Option<Box<dyn Fn() -> bool + Send + Sync>>>,
    /// The printer's data directory ([`Setup::set_data`]).
    data: Mutex<PathBuf>,
    /// One write or delete at a time.
    writing: Mutex<()>,
    /// Run while a write is between its gate's open and close (tests).
    write_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// The host's firmware tools (`setup.firmware.status`).
    fw_host: std::sync::OnceLock<crate::setup_firmware::FwHost>,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("config", &self.config)
            .finish()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn err(code: ErrorCode, m: impl Into<String>) -> ApiError {
    ApiError::new(code, m)
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value, ApiError> {
    serde_json::to_value(v).map_err(|e| err(ErrorCode::Io, format!("encode: {e}")))
}

/// SHA-256 of `bytes`, lower-case hex.
pub fn hash(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let d = sha2::Sha256::digest(bytes);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// A board id the API takes: `[a-z0-9][a-z0-9._-]*` (upper case too).
fn board_id_ok(id: &str) -> bool {
    let mut c = id.chars();
    c.next().is_some_and(|f| f.is_ascii_alphanumeric())
        && c.all(|x| x.is_ascii_alphanumeric() || matches!(x, '.' | '-' | '_'))
        && !id.contains("..")
}

/// A relative `.kdl` path of plain names (no `..`, no root).
fn rel_ok(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains('\\')
        && rel.ends_with(".kdl")
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// A resolved file id.
#[derive(Clone, Debug)]
struct Target {
    id: String,
    kind: FileKind,
    /// Where the file is (or would be written).
    path: PathBuf,
    writable: bool,
    /// Why not, when not.
    why_not: Option<String>,
    /// A user board's shadowed shipped copy.
    shadows: Option<PathBuf>,
}

impl Setup {
    /// A setup for the config of `o`.
    pub fn new(o: SetupOptions, finish: Finish) -> Setup {
        let config = kiseki_kdl::normalize_path(&o.config);
        let dir = config
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        Setup {
            data: Mutex::new(o.data.clone()),
            o,
            config,
            dir,
            finish,
            status: Mutex::new(Status {
                kind: ConfigKind::Missing,
                diagnostics: Vec::new(),
            }),
            writing: Mutex::new(()),
            running: Mutex::new(None),
            loaded: Mutex::new(Vec::new()),
            default_password: Mutex::new(None),
            write_hook: Mutex::new(None),
            fw_host: std::sync::OnceLock::new(),
        }
    }

    /// How `setup.state` learns whether the default password opens the
    /// daemon's port now (`ks-printer`, once the server listens).
    pub fn set_default_password(&self, f: Box<dyn Fn() -> bool + Send + Sync>) {
        *lock(&self.default_password) = Some(f);
    }

    /// For tests: run `f` in every later `setup.write` while its gate is
    /// open (job starts held off), before the file is written.
    #[doc(hidden)]
    pub fn set_write_hook(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.write_hook) = Some(f);
    }

    /// What `setup.firmware.status` reports of the host's firmware tools
    /// (set once; later calls are ignored).
    pub fn set_fw_host(&self, h: crate::setup_firmware::FwHost) {
        let _ = self.fw_host.set(h);
    }

    /// [`Setup::set_fw_host`]'s value.
    pub fn fw_host(&self) -> Option<&crate::setup_firmware::FwHost> {
        self.fw_host.get()
    }

    /// The options it was made with.
    pub fn setup_options(&self) -> &SetupOptions {
        &self.o
    }

    /// The printer's data directory, when it is known only after the
    /// first load (`ks-printer`).
    pub fn set_data(&self, data: PathBuf) {
        *lock(&self.data) = data;
    }

    /// The printer's data directory (backups, flash job records).
    pub fn data_dir(&self) -> PathBuf {
        lock(&self.data).clone()
    }

    /// The config file (absolute).
    pub fn config_path(&self) -> &Path {
        &self.config
    }

    /// Where new boards go: `boards/` beside the config.
    pub fn user_board_dir(&self) -> PathBuf {
        self.dir.join("boards")
    }

    /// The state of the last load.
    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    /// The files a load reads now, each with its hash.
    fn fingerprint(&self) -> Vec<(PathBuf, Option<String>)> {
        if !self.config.is_file() {
            return Vec::new();
        }
        PrinterConfig::files(&self.config, &self.disk_options())
            .into_iter()
            .map(|p| {
                let h = std::fs::read(&p).ok().map(|b| hash(&b));
                (p, h)
            })
            .collect()
    }

    /// Whether the config or a file it includes changed on disk since the
    /// last load.
    pub fn changed(&self) -> bool {
        *lock(&self.loaded) != self.fingerprint()
    }

    fn options(&self, overrides: kiseki_kdl::Overrides) -> LoadOptions {
        LoadOptions {
            board_dirs: self.o.board_dirs.clone(),
            include_dirs: self.o.include_dirs.clone(),
            package: self.o.package.clone(),
            deploy: self.o.deploy.clone(),
            overrides,
        }
    }

    /// The options of a load of the files on disk, within the load limits.
    fn disk_options(&self) -> LoadOptions {
        self.options(limited(kiseki_kdl::Overrides::default(), None, Vec::new()))
    }

    /// Load the config file: the daemon's loader. The outcome is recorded
    /// for the API (`missing` when there is no file, `empty` when it has
    /// no printer in it); one that succeeds is the running config from
    /// then on, one that fails leaves the running config as it was.
    pub fn load(&self) -> Result<PrinterConfig, kiseki_config::Error> {
        let (r, status) = self.load_with(&self.disk_options().overrides);
        let fp = self.fingerprint();
        let mut running = lock(&self.running);
        if r.is_ok() || running.is_none() {
            *lock(&self.loaded) = fp;
        }
        if r.is_ok() {
            *running = Some(status.clone());
        }
        drop(running);
        *lock(&self.status) = status;
        r.map(|c| (self.finish)(c))
    }

    /// One load with `overrides`, and the status it gives.
    pub(crate) fn load_with(
        &self,
        overrides: &kiseki_kdl::Overrides,
    ) -> (Result<PrinterConfig, kiseki_config::Error>, Status) {
        if !overrides.is_file(&self.config) {
            let e = kiseki_config::Error(vec![if self.o.named {
                kiseki_kdl::Diagnostic::file(
                    &self.config,
                    "the printer config named (--config or $KISEKI_CONFIG) is not there".into(),
                    Some(
                        "check the path; to start a new printer config at exactly this path, \
                         write one (the setup page at /setup/ does), then reload the config"
                            .into(),
                    ),
                )
            } else {
                kiseki_kdl::Diagnostic::file(
                    &self.config,
                    "there is no printer config file yet".into(),
                    Some(
                        "write one (the setup page at /setup/ does), then reload the config".into(),
                    ),
                )
            }]);
            let status = Status {
                kind: ConfigKind::Missing,
                diagnostics: self.diagnostics(&e.0, Severity::Error),
            };
            return (Err(e), status);
        }
        match PrinterConfig::load(&self.config, &self.options(overrides.clone())) {
            Ok(c) => {
                let status = Status {
                    kind: ConfigKind::Ok,
                    diagnostics: self.diagnostics(&c.warnings, Severity::Warning),
                };
                (Ok(c), status)
            }
            Err(e) => {
                let empty =
                    e.0.len() == 1 && e.0[0].message.starts_with(kiseki_config::EMPTY_CONFIG);
                let status = Status {
                    kind: if empty {
                        ConfigKind::Empty
                    } else {
                        ConfigKind::Errors
                    },
                    diagnostics: self.diagnostics(&e.0, Severity::Error),
                };
                (Err(e), status)
            }
        }
    }

    /// Loader diagnostics for the API, each with the file id of its file.
    pub fn diagnostics(&self, d: &[kiseki_kdl::Diagnostic], severity: Severity) -> Vec<Diagnostic> {
        d.iter()
            .map(|d| Diagnostic {
                severity,
                file: if d.file.as_os_str().is_empty() {
                    None
                } else {
                    self.id_of(&d.file)
                },
                path: d.file.display().to_string(),
                line: d.location.map(|(l, _)| l as u32),
                col: d.location.map(|(_, c)| c as u32),
                message: d.message.clone(),
                help: d.help.clone(),
            })
            .collect()
    }

    /// The file id of a path the loader read.
    fn id_of(&self, path: &Path) -> Option<String> {
        let p = kiseki_kdl::normalize_path(path);
        if p == self.config {
            return Some("printer".into());
        }
        let name = p.file_name()?.to_str()?;
        if let Some(id) = name.strip_suffix(kiseki_board::FILE_SUFFIX) {
            return Some(format!("board:{id}"));
        }
        for d in self.include_roots() {
            if let Ok(rel) = p.strip_prefix(&d)
                && let Some(rel) = rel.to_str()
                && rel_ok(rel)
            {
                return Some(format!("include:{rel}"));
            }
        }
        None
    }

    /// Where the config's includes are looked for, in order, the config's
    /// directory first; then the shipped `configs/` above an include
    /// directory, where the includes of the files in it are looked for
    /// (normalized).
    fn include_roots(&self) -> Vec<PathBuf> {
        let mut dirs = self.options(Default::default()).include_places(&self.dir);
        for d in &self.o.include_dirs {
            if let Some(c) = kiseki_config::search::configs_above(d) {
                kiseki_config::search::push_new_dir(&mut dirs, c);
            }
        }
        dirs.iter().map(|d| kiseki_kdl::normalize_path(d)).collect()
    }

    fn board_dirs(&self) -> Vec<PathBuf> {
        let o = self.options(Default::default());
        kiseki_config::search::board_dirs(&self.dir, &o.board_dirs, o.tree())
            .iter()
            .map(|d| kiseki_kdl::normalize_path(d))
            .collect()
    }

    /// Whether `path` (absolute) stays inside `root` once symbolic links
    /// are followed (as far as the path exists).
    fn inside(path: &Path, root: &Path) -> bool {
        let Ok(root) = std::fs::canonicalize(root) else {
            // The root does not exist yet: nothing below it can lead out.
            return path.starts_with(root);
        };
        let mut p = path.to_path_buf();
        let mut rest = Vec::new();
        loop {
            if let Ok(c) = std::fs::canonicalize(&p) {
                let full = rest.iter().rev().fold(c, |acc: PathBuf, r| acc.join(r));
                return full.starts_with(&root);
            }
            match (p.file_name().map(|f| f.to_os_string()), p.parent()) {
                (Some(f), Some(parent)) => {
                    rest.push(f);
                    p = parent.to_path_buf();
                }
                _ => return false,
            }
        }
    }

    /// Why `path` (a file in the config's directory tree) is a shipped
    /// file this page does not write, if it is one: below the release
    /// package; below a `--board-dir` or `--include-dir` that lies apart
    /// from the config's directory; or, for an `--include-dir` that
    /// contains the config's directory, below its `printers/` (the shipped
    /// printer configs and their includes: `--config
    /// configs/printers/x.kdl --include-dir configs`). A search directory
    /// inside the config's directory, or the user board directory, is the
    /// user's own; one that contains the config's directory (`--include-dir
    /// ~`) makes nothing else of it read-only.
    fn shipped(&self, path: &Path) -> Option<String> {
        let canon = |p: &Path| std::fs::canonicalize(p).ok();
        let user = canon(&self.user_board_dir());
        let keep = "this page does not change shipped files; keep your printer config and its includes in a directory of your own";
        if let Some(pk) = &self.o.package {
            let pk = kiseki_kdl::normalize_path(pk);
            if Self::inside(path, &pk) {
                return Some(format!(
                    "a shipped file (below {}, the release package): {keep}",
                    pk.display()
                ));
            }
        }
        let dirs = self
            .o
            .include_dirs
            .iter()
            .map(|d| (d, "--include-dir"))
            .chain(self.o.board_dirs.iter().map(|d| (d, "--board-dir")));
        for (d, flag) in dirs {
            let d = kiseki_kdl::normalize_path(d);
            let c = canon(&d);
            // The user's own: their board directory, or a search place in
            // the config's directory.
            if (c.is_some() && c == user) || Self::inside(&d, &self.dir) {
                continue;
            }
            let shipped_below = if Self::inside(&self.dir, &d) {
                if flag != "--include-dir" {
                    continue;
                }
                d.join("printers")
            } else {
                d.clone()
            };
            if Self::inside(path, &shipped_below) {
                return Some(format!(
                    "a shipped file (below {}, from `{flag} {}`): {keep}",
                    shipped_below.display(),
                    d.display()
                ));
            }
        }
        None
    }

    /// Why an include id may not name `path`, if it may not: the printer
    /// config, a board in the user board directory and the data directory
    /// (backups, saved state) each have their own ids or none.
    fn include_alias(&self, path: &Path) -> Option<String> {
        let same = |a: &Path, b: &Path| match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => kiseki_kdl::normalize_path(a) == kiseki_kdl::normalize_path(b),
        };
        if same(path, &self.config) {
            return Some("the printer config itself: its id is `printer`".into());
        }
        if Self::inside(path, &self.user_board_dir()) {
            return Some("in the user board directory: a board's id is `board:<id>`".into());
        }
        let data = lock(&self.data).clone();
        if !data.as_os_str().is_empty() && Self::inside(path, &kiseki_kdl::normalize_path(&data)) {
            return Some("in the printer's data directory, which this page does not write".into());
        }
        None
    }

    /// Resolve a file id.
    fn resolve(&self, id: &str) -> Result<Target, ApiError> {
        let refused = |m: String| err(ErrorCode::Refused, m);
        if id == "printer" {
            // Through a symbolic link to the file it names.
            let path = std::fs::canonicalize(&self.config).unwrap_or_else(|_| self.config.clone());
            let why_not = self.shipped(&path);
            return Ok(Target {
                id: id.into(),
                kind: FileKind::Printer,
                path,
                writable: why_not.is_none(),
                why_not,
                shadows: None,
            });
        }
        if let Some(rel) = id.strip_prefix("include:") {
            if !rel_ok(rel) {
                return Err(refused(format!(
                    "`{id}`: an include id is a relative path of a `.kdl` file without `..`"
                )));
            }
            let own = self.dir.join(rel);
            let found = self
                .include_roots()
                .into_iter()
                .map(|d| d.join(rel))
                .find(|p| p.is_file());
            let path = found.clone().unwrap_or_else(|| own.clone());
            let ours = path == own;
            if ours && !Self::inside(&own, &self.dir) {
                return Err(refused(format!(
                    "`{id}` leads outside the config's directory {}",
                    self.dir.display()
                )));
            }
            if let Some(why) = self.include_alias(&path) {
                return Err(refused(format!("`{id}`: {why}")));
            }
            // Found in an include directory: written only when that is in
            // the config's directory tree (the user's own).
            let why_not = if ours || Self::inside(&path, &self.dir) {
                self.shipped(&path)
            } else {
                Some(format!(
                    "found in an include directory outside the config's directory {}: this page writes only below it; copy what you need into your config",
                    self.dir.display()
                ))
            };
            return Ok(Target {
                id: id.into(),
                kind: FileKind::Include,
                path,
                writable: why_not.is_none(),
                why_not,
                shadows: None,
            });
        }
        if let Some(bid) = id.strip_prefix("board:") {
            if !board_id_ok(bid) {
                return Err(refused(format!(
                    "`{id}`: a board id is letters, digits, `.`, `-` and `_`"
                )));
            }
            let user_dir = self.user_board_dir();
            let own = user_dir.join(format!("{bid}{}", kiseki_board::FILE_SUFFIX));
            let dirs = self.board_dirs();
            let user_at = dirs.iter().position(|d| *d == user_dir);
            let found = kiseki_config::search::find_board(bid, &dirs);
            let (path, writable, why_not, shadows) = match found {
                Ok((first, others)) => {
                    let first = kiseki_kdl::normalize_path(&first);
                    if first == own {
                        let shadows = others.first().map(|p| kiseki_kdl::normalize_path(p));
                        (first, true, None, shadows)
                    } else {
                        let at = dirs.iter().position(|d| first.starts_with(d));
                        // A shipped board found after the user board
                        // directory: a user board of the id would hide it.
                        let later = matches!((at, user_at), (Some(a), Some(u)) if a > u);
                        (
                            first.clone(),
                            false,
                            Some(if later {
                                format!(
                                    "a shipped board; to change it, write a board of your own: copy it to a new id, or base one on it (`based-on \"{bid}\"`)"
                                )
                            } else {
                                format!(
                                    "found first in {} (a --board-dir or the config's directory), which this page does not write",
                                    first
                                        .parent()
                                        .map_or(String::new(), |p| p.display().to_string())
                                )
                            }),
                            None,
                        )
                    }
                }
                Err(_) => (own.clone(), true, None, None),
            };
            if path == own && !Self::inside(&own, &self.dir) {
                return Err(refused(format!(
                    "`{id}`: {} leads outside the config's directory",
                    user_dir.display()
                )));
            }
            let (writable, why_not) = match (writable, self.shipped(&path)) {
                (true, Some(why)) => (false, Some(why)),
                (w, _) => (w, why_not),
            };
            return Ok(Target {
                id: id.into(),
                kind: FileKind::Board,
                path,
                writable,
                why_not,
                shadows,
            });
        }
        if let Some(name) = id.strip_prefix("template:") {
            if !board_id_ok(name) {
                return Err(refused(format!("`{id}`: not a template name")));
            }
            let file = format!("{name}.kdl");
            let path = PrinterConfig::include_dirs(&self.options(Default::default()))
                .into_iter()
                .map(|d| kiseki_kdl::normalize_path(&d.join("printers").join(&file)))
                .find(|p| p.is_file())
                .ok_or_else(|| err(ErrorCode::NotFound, format!("no template `{name}`")))?;
            return Ok(Target {
                id: id.into(),
                kind: FileKind::Template,
                path,
                writable: false,
                why_not: Some("a shipped printer config: start a new printer from it".into()),
                shadows: None,
            });
        }
        Err(err(
            ErrorCode::BadRequest,
            format!(
                "`{id}` is not a file id (`printer`, `include:<path>`, `board:<id>`, `template:<name>`)"
            ),
        ))
    }

    /// The file that `id`, `include:<name as written>`, means in the file
    /// `from`: the one the loader reads, or an error, never another file.
    /// One without an include id of its own (outside the directories this
    /// page reads) is refused.
    fn resolve_from(&self, id: &str, from: &str) -> Result<Target, ApiError> {
        let Some(name) = id.strip_prefix("include:") else {
            return Err(err(
                ErrorCode::BadRequest,
                format!("`{id}`: `from` goes with an `include:` id"),
            ));
        };
        // The loader takes the config's directory as named, before a
        // symbolic link of the file itself is followed.
        let dir = if from == "printer" {
            self.dir.clone()
        } else {
            let f = self.resolve(from)?;
            f.path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let places = self.options(Default::default()).include_places(&dir);
        let found = kiseki_config::search::include_file_in(name, &places, &|p| p.is_file())
            .map_err(|e| match e {
                kiseki_config::search::NotFound::Absolute => err(
                    ErrorCode::Refused,
                    format!("`{name}`: an include is a relative path"),
                ),
                kiseki_config::search::NotFound::Places(_) => err(
                    ErrorCode::NotFound,
                    format!("not in {}, nor in an include directory", dir.display()),
                ),
            })?;
        let Some(fid) = self.id_of(&found).filter(|i| i.starts_with("include:")) else {
            return Err(err(
                ErrorCode::Refused,
                format!("`{name}` is outside the directories this page reads"),
            ));
        };
        let t = self.resolve(&fid)?;
        // An id folds `..` by name and takes the first directory that has
        // the file; the loader's file may be another one.
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        if real(&found).is_none() || real(&found) != real(&t.path) {
            return Err(err(
                ErrorCode::Refused,
                format!(
                    "{}: this page cannot show it, `{fid}` is {}",
                    found.display(),
                    t.path.display()
                ),
            ));
        }
        Ok(t)
    }

    /// A file's [`ConfigFile`], reading it for its size and hash.
    fn info(&self, t: &Target) -> ConfigFile {
        let bytes = std::fs::read(&t.path).ok();
        let title = bytes.as_deref().and_then(|b| title_of(t.kind, b));
        ConfigFile {
            id: t.id.clone(),
            kind: t.kind,
            path: t.path.display().to_string(),
            writable: t.writable,
            exists: bytes.is_some(),
            size: bytes.as_ref().map(|b| b.len() as u64),
            hash: bytes.as_deref().map(hash),
            shadows: t.shadows.as_ref().map(|p| p.display().to_string()),
            title,
        }
    }

    /// `setup.state`: the config that runs (the last load that
    /// succeeded, as `state.get` has it), and the errors of a later load
    /// that failed.
    pub fn state(&self, summary: Summary) -> SetupState {
        let last = self.status();
        let running = lock(&self.running).clone();
        let (st, load_errors) = match running {
            Some(r) if last.kind != ConfigKind::Ok => (r, last.diagnostics),
            Some(r) => (r, Vec::new()),
            None => (last, Vec::new()),
        };
        let why_not = write_refusal(summary);
        let default_password = lock(&self.default_password).as_ref().is_some_and(|f| f());
        SetupState {
            config: SetupConfig {
                kind: st.kind,
                file: "printer".into(),
                path: self.config.display().to_string(),
                diagnostics: st.diagnostics,
                changed: self.changed(),
                load_errors,
                named: self.o.named,
            },
            summary,
            writable: why_not.is_none(),
            why_not,
            user_board_dir: self.user_board_dir().display().to_string(),
            fw_tool: self.o.fw_tool,
            default_password,
        }
    }

    /// `setup.files`.
    pub fn files(&self) -> FilesResult {
        let mut files = Vec::new();
        if let Ok(t) = self.resolve("printer") {
            files.push(self.info(&t));
        }
        // The includes the printer config reads.
        let read = PrinterConfig::files(&self.config, &self.disk_options());
        for p in read.iter().skip(1) {
            if let Some(id) = self.id_of(p)
                && id.starts_with("include:")
                && !files.iter().any(|f: &ConfigFile| f.id == id)
                && let Ok(t) = self.resolve(&id)
            {
                files.push(self.info(&t));
            }
        }
        for bid in kiseki_config::search::board_ids(&self.board_dirs()) {
            if let Ok(t) = self.resolve(&format!("board:{bid}")) {
                files.push(self.info(&t));
            }
        }
        let mut templates: Vec<String> =
            PrinterConfig::include_dirs(&self.options(Default::default()))
                .iter()
                .filter_map(|d| std::fs::read_dir(d.join("printers")).ok())
                .flat_map(|rd| rd.flatten())
                .filter_map(|e| {
                    e.file_name()
                        .to_str()
                        .and_then(|n| n.strip_suffix(".kdl"))
                        .map(str::to_string)
                })
                .collect();
        templates.sort();
        templates.dedup();
        for name in templates {
            if let Ok(t) = self.resolve(&format!("template:{name}")) {
                files.push(self.info(&t));
            }
        }
        FilesResult { files }
    }

    fn read_text(path: &Path) -> Result<String, ApiError> {
        let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => err(
                ErrorCode::NotFound,
                format!("{}: not there", path.display()),
            ),
            _ => err(ErrorCode::Io, format!("{}: {e}", path.display())),
        })?;
        if meta.len() > MAX_FILE as u64 {
            return Err(err(
                ErrorCode::TooLarge,
                format!("{}: larger than {} KiB", path.display(), MAX_FILE / 1024),
            ));
        }
        std::fs::read_to_string(path)
            .map_err(|e| err(ErrorCode::Io, format!("{}: {e}", path.display())))
    }

    /// `setup.read`.
    pub fn read(&self, p: &ReadParams) -> Result<ReadResult, ApiError> {
        let t = match &p.from {
            Some(from) => self.resolve_from(&p.id, from)?,
            None => self.resolve(&p.id)?,
        };
        let text = match &p.backup {
            Some(name) => {
                if !backup_name_ok(name) {
                    return Err(err(
                        ErrorCode::BadRequest,
                        format!("`{name}` is not a backup name"),
                    ));
                }
                Self::read_text(&self.backup_dir(&t.id).join(name))?
            }
            None => Self::read_text(&t.path)?,
        };
        Ok(ReadResult {
            info: self.info(&t),
            hash: hash(text.as_bytes()),
            text,
        })
    }

    /// The overrides of `drafts` (file id to text).
    fn overrides(
        &self,
        drafts: &std::collections::BTreeMap<String, String>,
    ) -> Result<kiseki_kdl::Overrides, ApiError> {
        let mut o = kiseki_kdl::Overrides::new();
        for (id, text) in drafts {
            if text.len() > MAX_FILE {
                return Err(err(
                    ErrorCode::TooLarge,
                    format!("draft `{id}`: larger than {} KiB", MAX_FILE / 1024),
                ));
            }
            let t = self.resolve(id)?;
            if t.kind == FileKind::Template {
                return Err(err(
                    ErrorCode::BadRequest,
                    format!("`{id}`: a template takes no draft"),
                ));
            }
            // A new user board: where the loader will find it once written.
            let path = if t.kind == FileKind::Board && t.writable {
                self.user_board_dir().join(format!(
                    "{}{}",
                    &id["board:".len()..],
                    kiseki_board::FILE_SUFFIX
                ))
            } else {
                t.path
            };
            o.insert(&path, text.as_str());
            if t.kind == FileKind::Printer {
                o.insert(&self.config, text.as_str());
            }
        }
        // A draft's includes name files the client chose: only the
        // config's directory and the include directories (with a shipped
        // `configs/` above one of them), and what the
        // saved config reads already (an include of `../shared.kdl` that
        // loads today checks too).
        let (roots, also) = self.draft_places();
        Ok(limited(o, Some(roots), also))
    }

    /// Where a draft's includes may read: the config's directory, the
    /// include and board directories, a shipped `configs/` above one of
    /// them ([`Self::include_roots`]); and, outside them, the files the
    /// saved config reads already (an include of `../shared.kdl` that
    /// loads today checks too).
    fn draft_places(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let mut roots = self.include_roots();
        roots.extend(self.board_dirs());
        (
            roots,
            PrinterConfig::files(&self.config, &self.disk_options()),
        )
    }

    /// `setup.validate`.
    pub fn validate(&self, p: &ValidateParams) -> Result<ValidateResult, ApiError> {
        let ov = self.overrides(&p.drafts)?;
        let t = self.resolve(&p.target)?;
        match t.kind {
            FileKind::Include if !self.reads(&t.path, &ov) => {
                // Not part of the printer config: checked as KDL alone.
                let text = match ov.get(&t.path) {
                    Some(s) => s.to_string(),
                    None => Self::read_text(&t.path)?,
                };
                let mut d = self.include_alone(&t.path, &text);
                let loads = d.is_empty();
                d.push(Diagnostic {
                    severity: Severity::Warning,
                    file: Some(t.id.clone()),
                    path: t.path.display().to_string(),
                    line: None,
                    col: None,
                    message:
                        "the printer config does not include this file: only its KDL is checked"
                            .into(),
                    help: Some(
                        "add `include \"<its path>\"` to the printer config to use it".into(),
                    ),
                });
                Ok(ValidateResult {
                    loads,
                    diagnostics: d,
                    summary: None,
                })
            }
            FileKind::Printer | FileKind::Include => {
                let (r, status) = self.load_with(&ov);
                Ok(ValidateResult {
                    loads: r.is_ok(),
                    diagnostics: status.diagnostics,
                    summary: r.ok().map(|c| summary(&c)),
                })
            }
            FileKind::Board => {
                let bid = &p.target["board:".len()..];
                let own = self
                    .user_board_dir()
                    .join(format!("{bid}{}", kiseki_board::FILE_SUFFIX));
                let path = if ov.get(&own).is_some() { own } else { t.path };
                match kiseki_board::Board::load_with_overrides(&path, &self.board_dirs(), &ov) {
                    Ok(b) => Ok(ValidateResult {
                        loads: true,
                        diagnostics: self.diagnostics(&b.warnings, Severity::Warning),
                        summary: Some(ValidateSummary {
                            devices: vec![DeviceSummary {
                                name: b.id.clone(),
                                board: b.id.clone(),
                                link: b
                                    .links
                                    .iter()
                                    .map(|l| l.name.clone())
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                options: Vec::new(),
                            }],
                            axes: Vec::new(),
                            heaters: Vec::new(),
                            board: Some(crate::setup_board::board_summary(&b)),
                        }),
                    }),
                    Err(e) => Ok(ValidateResult {
                        loads: false,
                        diagnostics: self.diagnostics(&e.0, Severity::Error),
                        summary: None,
                    }),
                }
            }
            FileKind::Template => Err(err(
                ErrorCode::BadRequest,
                "a template is validated as the printer config it becomes",
            )),
        }
    }

    /// Whether the printer config (with the drafts of `ov`) reads `path`.
    fn reads(&self, path: &Path, ov: &kiseki_kdl::Overrides) -> bool {
        let p = kiseki_kdl::normalize_path(path);
        // Its own budget: the check after it reads the files again.
        let mut o = kiseki_kdl::Overrides::new();
        for d in ov.paths() {
            if let Some(t) = ov.get(d) {
                o.insert(d, t);
            }
        }
        let (roots, also) = self.draft_places();
        let o = limited(o, Some(roots), also);
        PrinterConfig::files(&self.config, &self.options(o))
            .iter()
            .any(|f| kiseki_kdl::normalize_path(f) == p)
    }

    /// The KDL problems of an include checked alone.
    fn include_alone(&self, path: &Path, text: &str) -> Vec<Diagnostic> {
        let mut ctx = kiseki_kdl::Ctx::new(path, text);
        let _ = kiseki_kdl::parse_document(&mut ctx);
        self.diagnostics(&ctx.errors, Severity::Error)
    }

    fn backup_dir(&self, id: &str) -> PathBuf {
        lock(&self.data).join(BACKUP_DIR).join(encode_id(id))
    }

    /// `setup.backups`.
    pub fn backups(&self, id: &str) -> Result<BackupsResult, ApiError> {
        let t = self.resolve(id)?;
        let mut backups: Vec<Backup> = std::fs::read_dir(self.backup_dir(&t.id))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_str()?.to_string();
                        if !backup_name_ok(&name) {
                            return None;
                        }
                        Some(Backup {
                            time: time_of(&name),
                            size: e.metadata().ok()?.len(),
                            name,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Newest first, by the order they were made in.
        backups.sort_by(|a, b| (seq_of(&b.name), &b.name).cmp(&(seq_of(&a.name), &a.name)));
        Ok(BackupsResult { backups })
    }

    /// Back `old` up for `id`; its name. A backup's name starts with its
    /// number in the order of making (the clock may be wrong, a board
    /// without a real-time clock before NTP); the ones made first beyond
    /// [`BACKUPS_KEPT`] are removed, never the one just made.
    fn backup(&self, id: &str, old: &[u8]) -> Result<String, ApiError> {
        let dir = self.backup_dir(id);
        {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| err(ErrorCode::Io, format!("{}: {e}", dir.display())))?;
        }
        let names = |dir: &Path| -> Vec<String> {
            std::fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| e.file_name().to_str().map(str::to_string))
                        .filter(|n| backup_name_ok(n))
                        .collect()
                })
                .unwrap_or_default()
        };
        let seq = names(&dir).iter().map(|n| seq_of(n)).max().unwrap_or(0) + 1;
        let name = format!("{seq:08}-{}.kdl", wall_stamp());
        atomic_write(&dir.join(&name), old, false)?;
        let mut all = names(&dir);
        all.retain(|n| *n != name);
        all.sort_by(|a, b| (seq_of(a), a).cmp(&(seq_of(b), b)));
        let excess = (all.len() + 1).saturating_sub(BACKUPS_KEPT);
        for old in &all[..excess.min(all.len())] {
            let _ = std::fs::remove_file(dir.join(old));
        }
        Ok(name)
    }

    /// The file on disk against `base_hash`: `conflict` when they differ.
    fn check_base(path: &Path, base_hash: Option<&str>) -> Result<Option<Vec<u8>>, ApiError> {
        let cur = match std::fs::read(path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(err(ErrorCode::Io, format!("{}: {e}", path.display()))),
        };
        let cur_hash = cur.as_deref().map(hash);
        if cur_hash.as_deref() != base_hash {
            let mut e = err(
                ErrorCode::Conflict,
                match (&cur_hash, base_hash) {
                    (None, _) => format!("{} is not there any more", path.display()),
                    (Some(_), None) => format!("{} exists already", path.display()),
                    _ => format!("{} changed since it was read", path.display()),
                },
            );
            e.data = serde_json::to_value(ConflictData {
                text: cur
                    .as_deref()
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default(),
                hash: cur_hash,
            })
            .ok();
            return Err(e);
        }
        Ok(cur)
    }

    /// `setup.write`.
    pub fn write(
        &self,
        p: &WriteParams,
        summary: Summary,
        gate: &dyn Gate,
    ) -> Result<WriteResult, ApiError> {
        if let Some(why) = write_refusal(summary) {
            return Err(ApiError::state(summary, format!("setup.write: {why}")));
        }
        if p.text.len() > MAX_FILE {
            return Err(err(
                ErrorCode::TooLarge,
                format!("setup.write: larger than {} KiB", MAX_FILE / 1024),
            ));
        }
        let t = self.resolve(&p.id)?;
        if !t.writable {
            return Err(err(
                ErrorCode::Refused,
                format!(
                    "setup.write: `{}` is read-only: {}",
                    t.id,
                    t.why_not.unwrap_or_default()
                ),
            ));
        }
        let check = self.validate(&ValidateParams {
            target: p.id.clone(),
            drafts: [(p.id.clone(), p.text.clone())].into(),
        })?;
        if !check.loads && !p.allow_errors {
            let mut e = err(
                ErrorCode::BadRequest,
                format!(
                    "setup.write: `{}` does not load ({} problem(s)); write it anyway with allow_errors",
                    t.id,
                    check.diagnostics.len()
                ),
            );
            e.data =
                serde_json::to_value(serde_json::json!({ "diagnostics": check.diagnostics })).ok();
            return Err(e);
        }
        let _w = lock(&self.writing);
        // Checked again, from the live state, with job starts held off
        // until the file is written (the summary above was read before
        // the check, which takes a while).
        gate.open()?;
        let _g = Opened(gate);
        let hook = lock(&self.write_hook).clone();
        if let Some(h) = hook {
            h();
        }
        let old = Self::check_base(&t.path, p.base_hash.as_deref())?;
        let backup = match &old {
            Some(b) => Some(self.backup(&t.id, b)?),
            None => None,
        };
        if let Some(parent) = t.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| err(ErrorCode::Io, format!("{}: {e}", parent.display())))?;
        }
        atomic_write(&t.path, p.text.as_bytes(), true)?;
        Ok(WriteResult {
            info: self.info(&t),
            hash: hash(p.text.as_bytes()),
            diagnostics: check.diagnostics,
            backup,
        })
    }

    /// `setup.delete`.
    pub fn delete(
        &self,
        p: &DeleteParams,
        summary: Summary,
        gate: &dyn Gate,
    ) -> Result<(), ApiError> {
        if let Some(why) = write_refusal(summary) {
            return Err(ApiError::state(summary, format!("setup.delete: {why}")));
        }
        let t = self.resolve(&p.id)?;
        if !t.writable || !matches!(t.kind, FileKind::Board | FileKind::Include) {
            return Err(err(
                ErrorCode::Refused,
                format!(
                    "setup.delete: `{}`: only your own boards and includes are deleted here",
                    t.id
                ),
            ));
        }
        let _w = lock(&self.writing);
        gate.open()?;
        let _g = Opened(gate);
        let old = Self::check_base(&t.path, Some(&p.base_hash))?;
        if let Some(b) = old {
            self.backup(&t.id, &b)?;
        }
        std::fs::remove_file(&t.path)
            .map_err(|e| err(ErrorCode::Io, format!("{}: {e}", t.path.display())))
    }

    /// One `setup.*` request; `summary` is the daemon's now, `gate` holds
    /// job starts off while a file changes.
    pub fn handle(
        &self,
        call: &SetupCall,
        summary: Summary,
        gate: &dyn Gate,
    ) -> Result<Value, ApiError> {
        match call {
            SetupCall::State => to_value(&self.state(summary)),
            SetupCall::Files => to_value(&self.files()),
            SetupCall::Read(p) => to_value(&self.read(p)?),
            SetupCall::Validate(p) => to_value(&self.validate(p)?),
            SetupCall::Write(p) => to_value(&self.write(p, summary, gate)?),
            SetupCall::Delete(p) => {
                self.delete(p, summary, gate)?;
                Ok(Value::Object(serde_json::Map::new()))
            }
            SetupCall::Backups(p) => to_value(&self.backups(&p.id)?),
            SetupCall::Outline(p) => to_value(&outline(p)?),
            SetupCall::Edit(p) => to_value(&edit_text(p)?),
            SetupCall::Schema(p) => to_value(crate::setup_schema::schema(p.kind)?),
            SetupCall::BoardResources(p) => to_value(&crate::setup_schema::board_resources(
                &self.board_dirs(),
                &p.board,
            )?),
            // The daemon answers it with what it saw of the devices
            // (`core`); alone, nothing was seen.
            SetupCall::FirmwareStatus => to_value(&crate::setup_firmware::status(
                self,
                &crate::setup_firmware::Observed::default(),
            )),
            SetupCall::Chips => to_value(&crate::setup_board::chips()),
            SetupCall::ChipPins(p) => to_value(&crate::setup_board::chip_pins(&p.chip)?),
            SetupCall::FlashPlan(p) => to_value(&crate::setup_flash::plan(
                self,
                &p.device,
                &kiseki_time::Clock::real(),
                &|| false,
            )?),
            // The job needs the daemon's core.
            SetupCall::FlashStart(_) | SetupCall::FlashJob(_) | SetupCall::FlashCancel(_) => {
                Err(err(
                    ErrorCode::Unavailable,
                    format!("{}: answered by the daemon only", call.method()),
                ))
            }
        }
    }
}

/// `o` within the load limits; `roots`, `also`: see [`kiseki_kdl::Limits`].
fn limited(
    mut o: kiseki_kdl::Overrides,
    roots: Option<Vec<PathBuf>>,
    also: Vec<PathBuf>,
) -> kiseki_kdl::Overrides {
    o.limit(kiseki_kdl::Limits {
        max_files: LOAD_MAX_FILES,
        max_bytes: LOAD_MAX_BYTES,
        roots,
        also,
    });
    o
}

/// Why files may not be written in `summary`, if they may not.
pub fn write_refusal(summary: Summary) -> Option<String> {
    matches!(summary, Summary::Printing | Summary::Paused).then(|| {
        format!(
            "not while {summary}: a file changed under a job would be loaded by the next reload"
        )
    })
}

/// `setup.outline`.
pub fn outline(p: &OutlineParams) -> Result<OutlineResult, ApiError> {
    if p.text.len() > MAX_FILE {
        return Err(err(
            ErrorCode::TooLarge,
            format!("larger than {} KiB", MAX_FILE / 1024),
        ));
    }
    Ok(match edit::outline(&p.text) {
        Ok(nodes) => OutlineResult::Nodes {
            nodes: nodes.iter().map(node).collect(),
        },
        Err(d) => OutlineResult::ParseError {
            parse_error: Diagnostic {
                severity: Severity::Error,
                file: None,
                path: String::new(),
                line: d.location.map(|(l, _)| l as u32),
                col: d.location.map(|(_, c)| c as u32),
                message: d.message,
                help: d.help,
            },
        },
    })
}

fn span(s: edit::Span) -> Span {
    Span {
        start: s.start,
        end: s.end,
    }
}

fn value(v: &edit::Value) -> Value {
    match v {
        edit::Value::Str(s) => Value::String(s.clone()),
        edit::Value::Int(i) => i64::try_from(*i)
            .map(Value::from)
            .unwrap_or_else(|_| Value::from(*i as f64)),
        edit::Value::Float(f) => {
            serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number)
        }
        edit::Value::Bool(b) => Value::Bool(*b),
        edit::Value::Null => Value::Null,
    }
}

fn node(n: &edit::OutlineNode) -> OutlineNode {
    OutlineNode {
        name: n.name.clone(),
        span: span(n.span),
        name_span: span(n.name_span),
        args: n
            .args
            .iter()
            .map(|a| OutlineArg {
                value: value(&a.value),
                raw: a.raw.clone(),
                span: span(a.span),
            })
            .collect(),
        props: n
            .props
            .iter()
            .map(|a| OutlineProp {
                key: a.key.clone().unwrap_or_default(),
                value: value(&a.value),
                raw: a.raw.clone(),
                span: span(a.span),
            })
            .collect(),
        children: n.children.as_ref().map(|c| c.iter().map(node).collect()),
        children_span: n.children_span.map(span),
    }
}

fn new_value(v: &EditValue) -> Result<edit::NewValue, ApiError> {
    Ok(match v {
        EditValue::Raw { raw } => edit::NewValue::Raw(raw.clone()),
        EditValue::Plain(Value::String(s)) => edit::NewValue::Str(s.clone()),
        EditValue::Plain(Value::Bool(b)) => edit::NewValue::Bool(*b),
        EditValue::Plain(Value::Null) => edit::NewValue::Null,
        EditValue::Plain(Value::Number(n)) => match n.as_i64() {
            Some(i) => edit::NewValue::Int(i),
            None => edit::NewValue::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        EditValue::Plain(other) => {
            return Err(err(
                ErrorCode::BadRequest,
                format!(
                    "`{other}` is not a value (a string, number, boolean, null or {{\"raw\": ...}})"
                ),
            ));
        }
    })
}

/// `setup.edit`.
pub fn edit_text(p: &EditParams) -> Result<EditResult, ApiError> {
    use kiseki_api::setup::Edit as E;
    if p.text.len() > MAX_FILE {
        return Err(err(
            ErrorCode::TooLarge,
            format!("larger than {} KiB", MAX_FILE / 1024),
        ));
    }
    let mut edits = Vec::with_capacity(p.edits.len());
    for e in &p.edits {
        edits.push(match e {
            E::SetProp { node, key, value } => edit::Edit::SetProp {
                node: node.clone(),
                key: key.clone(),
                value: new_value(value)?,
            },
            E::RemoveProp { node, key } => edit::Edit::RemoveProp {
                node: node.clone(),
                key: key.clone(),
            },
            E::SetArg { node, index, value } => edit::Edit::SetArg {
                node: node.clone(),
                index: *index,
                value: new_value(value)?,
            },
            E::SetChildValue { node, child, value } => edit::Edit::SetChildValue {
                node: node.clone(),
                child: child.clone(),
                value: new_value(value)?,
            },
            E::AddNode {
                parent,
                index,
                text,
            } => edit::Edit::AddNode {
                parent: parent.clone(),
                index: *index,
                text: text.clone(),
            },
            E::RemoveNode { node } => edit::Edit::RemoveNode { node: node.clone() },
            E::MoveNode {
                node,
                to_parent,
                index,
            } => edit::Edit::MoveNode {
                node: node.clone(),
                to_parent: to_parent.clone(),
                index: *index,
            },
        });
    }
    let text = edit::apply(&p.text, &edits)
        .map_err(|e| err(ErrorCode::BadRequest, format!("setup.edit: {e}")))?;
    if text.len() > MAX_FILE {
        return Err(err(
            ErrorCode::TooLarge,
            format!("the result is larger than {} KiB", MAX_FILE / 1024),
        ));
    }
    Ok(EditResult { text })
}

/// What a config that loads defines.
fn summary(c: &PrinterConfig) -> ValidateSummary {
    let view = c.firmware_view();
    ValidateSummary {
        devices: c
            .devices
            .iter()
            .enumerate()
            .map(|(i, d)| DeviceSummary {
                name: d.name.clone(),
                board: d.board.id.clone(),
                link: format!("{} ({})", d.link.name, d.link.transport),
                options: kiseki_config::firmware_options::derive(&view, i)
                    .map(|o| {
                        o.options
                            .into_iter()
                            .map(|(k, value, from)| OptionSummary {
                                key: k.file_name().to_string(),
                                value,
                                from,
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect(),
        axes: c.axes.iter().map(|a| a.axis.name().to_string()).collect(),
        heaters: c.heaters.iter().map(|h| h.name.clone()).collect(),
        board: None,
    }
}

/// A file id as one directory name.
fn encode_id(id: &str) -> String {
    id.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// A backup's number in the order of making: the eight digits before the
/// first `-` (0 for any other name).
fn seq_of(name: &str) -> u64 {
    match name.split_once('-') {
        Some((n, _)) if n.len() == 8 && n.bytes().all(|b| b.is_ascii_digit()) => {
            n.parse().unwrap_or(0)
        }
        _ => 0,
    }
}

/// A backup file name: `NNNNNNNN-YYYYMMDDTHHMMSS.mmmZ.kdl`.
fn backup_name_ok(n: &str) -> bool {
    n.len() <= 40
        && n.ends_with(".kdl")
        && n.starts_with(|c: char| c.is_ascii_digit())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

/// The UTC time of a backup name, RFC 3339.
fn time_of(name: &str) -> String {
    let name = if seq_of(name) > 0 { &name[9..] } else { name };
    let b = name.as_bytes();
    if b.len() < 20 {
        return String::new();
    }
    let s = |r: std::ops::Range<usize>| name.get(r).unwrap_or("");
    format!(
        "{}-{}-{}T{}:{}:{}{}Z",
        s(0..4),
        s(4..6),
        s(6..8),
        s(9..11),
        s(11..13),
        s(13..15),
        s(15..19)
    )
}

/// The wall clock now as `YYYYMMDDTHHMMSS.mmmZ`.
fn wall_stamp() -> String {
    // The one wall-clock read of the setup side: a backup's name is when
    // it was made, outside any virtual world.
    #[allow(clippy::disallowed_methods)]
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let (days, rem) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil(days);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

/// Year, month, day of a day count since 1970-01-01 (proleptic
/// Gregorian).
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The number in the next temporary file's name ([`atomic_write`]).
static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// For tests: the temporary file names [`atomic_write`] of `path` tries
/// next, in order (it tries up to [`TEMP_TRIES`]).
#[doc(hidden)]
pub fn next_temp_names(path: &Path, n: usize) -> Vec<PathBuf> {
    let seq = TEMP_SEQ.load(std::sync::atomic::Ordering::Relaxed);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    (seq..seq + n as u64)
        .map(|k| path.with_file_name(format!(".{name}.{}.{k}.tmp", std::process::id())))
        .collect()
}

/// How many temporary names [`atomic_write`] tries before it gives up.
pub const TEMP_TRIES: usize = 9;

/// Write `bytes` to `path` atomically: a temporary file created anew in
/// the same directory (never through a link someone put at its name),
/// synced, renamed over `path`, the directory synced. Its mode is the old
/// file's when `keep_mode` and there is one, else [`NEW_FILE_MODE`].
pub fn atomic_write(path: &Path, bytes: &[u8], keep_mode: bool) -> Result<(), ApiError> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let io = |e: std::io::Error| err(ErrorCode::Io, format!("{}: {e}", path.display()));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| err(ErrorCode::Io, format!("{}: no file name", path.display())))?;
    let mode = match std::fs::metadata(path) {
        Ok(m) if keep_mode => m.permissions().mode() & 0o7777,
        _ => NEW_FILE_MODE,
    };
    // A fresh name each time, created exclusively (`O_EXCL`: an existing
    // file or link at the name is an error, not followed).
    let (tmp, mut f) = {
        let mut tries = 0;
        loop {
            let n = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&tmp)
            {
                Ok(f) => break (tmp, f),
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists && tries + 1 < TEMP_TRIES =>
                {
                    tries += 1
                }
                Err(e) => return Err(io(e)),
            }
        }
    };
    let r = (|| {
        // The umask may have cut bits of the old mode.
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Some(dir) = path.parent()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map_err(io)
}

/// A board's `name`, a template's first comment line.
fn title_of(kind: FileKind, bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    match kind {
        FileKind::Template => text
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("//"))
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty()),
        FileKind::Board => {
            let doc = kiseki_kdl::parse_kdl(text).ok()?;
            let board = doc.nodes().iter().find(|n| n.name().value() == "board")?;
            let name = board
                .children()?
                .nodes()
                .iter()
                .find(|n| n.name().value() == "name")?;
            name.entries()
                .first()?
                .value()
                .as_string()
                .map(str::to_string)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_439), (2025, 12, 17));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(
            time_of("20261217T001500.123Z.kdl"),
            "2026-12-17T00:15:00.123Z"
        );
        assert_eq!(
            time_of("00000042-20261217T001500.123Z.kdl"),
            "2026-12-17T00:15:00.123Z"
        );
        assert_eq!(seq_of("00000042-20261217T001500.123Z.kdl"), 42);
        assert_eq!(seq_of("20261217T001500.123Z-000.kdl"), 0);
        assert!(backup_name_ok(&format!("00000001-{}.kdl", wall_stamp())));
        assert!(!backup_name_ok("../x.kdl"));
        assert!(!backup_name_ok("a/b.kdl"));
    }

    #[test]
    fn ids_are_checked() {
        assert!(board_id_ok("btt-skr-mini-e3-v3.0"));
        assert!(!board_id_ok("../x"));
        assert!(!board_id_ok("a/b"));
        assert!(!board_id_ok(".x"));
        assert!(rel_ok("printers/x.kdl"));
        assert!(!rel_ok("../x.kdl"));
        assert!(!rel_ok("/etc/x.kdl"));
        assert!(!rel_ok("x.txt"));
        assert_eq!(encode_id("include:a/b.kdl"), "include%3Aa%2Fb.kdl");
    }
}
