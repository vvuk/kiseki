// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shim itself: everything the connections share. The daemon link,
//! the clients and their subscriptions, the Klipper-shaped view of the
//! printer, the key/value store, the G-code directory, and the small
//! amount of its own state (the G-code store, the temperature extremes).
//!
//! The reader thread of [`crate::link`] is the only writer of the view:
//! it applies each `objects` delta, builds the view again and hands every
//! client the part of it that client follows. A client's thread only ever
//! reads the view and writes to its own outbox.

use crate::configroot::ConfigRoot;
use crate::db::Db;
use crate::files::Files;
use crate::history::History;
use crate::jsonrpc::{self, Reply, RpcError};
use crate::link::Link;
use crate::metastore::MetaStore;
use crate::options::Options;
use crate::procstats::ProcStats;
use crate::subs::{Selection, Subscription};
use crate::tempstore::TempStore;
use crate::view::{self, Objects, ViewCtx};
use crate::webcams::Webcams;
use kiseki_api::objects::{Mirror, ObjectsDelta};
use kiseki_api::{
    Call, ConsoleEntry, Event, Hello, JobObjectsResult, Level, MacroInfo, MacrosResult, ObjectState,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Bytes a client may have queued before it is dropped (a front end that
/// stopped reading).
pub const MAX_BACKLOG: usize = 4 << 20;
/// Entries kept for `server.gcode_store`.
pub const GCODE_STORE: usize = 1000;

/// What a connected client told us about itself
/// (`server.connection.identify`).
#[derive(Debug, Clone, Default)]
pub struct ClientInfo {
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// `web`, `mobile`, `desktop`, `display`, `bot`, `agent`, `other`.
    pub kind: String,
}

/// One WebSocket client.
#[derive(Debug)]
pub struct Client {
    /// Its connection id (what `identify` answers).
    pub id: u64,
    out: Mutex<Outbox>,
    sub: Mutex<Subscription>,
    info: Mutex<Option<ClientInfo>>,
}

#[derive(Debug, Default)]
struct Outbox {
    lines: VecDeque<String>,
    bytes: usize,
    dead: bool,
}

impl Client {
    fn new(id: u64) -> Client {
        Client {
            id,
            out: Mutex::new(Outbox::default()),
            sub: Mutex::new(Subscription::new()),
            info: Mutex::new(None),
        }
    }

    /// Queue a message; a client too far behind is marked dead and its
    /// thread closes the connection.
    pub fn push(&self, message: &Value) {
        let line = message.to_string();
        let mut g = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if g.dead {
            return;
        }
        if g.bytes + line.len() > MAX_BACKLOG {
            g.dead = true;
            g.lines.clear();
            g.bytes = 0;
            return;
        }
        g.bytes += line.len();
        g.lines.push_back(line);
    }

    /// Everything queued, in order.
    pub fn take(&self) -> Vec<String> {
        let mut g = self.out.lock().unwrap_or_else(|e| e.into_inner());
        g.bytes = 0;
        g.lines.drain(..).collect()
    }

    /// Has it fallen too far behind?
    pub fn dead(&self) -> bool {
        self.out.lock().unwrap_or_else(|e| e.into_inner()).dead
    }

    /// Replace what it follows; the answer is the full snapshot.
    pub fn subscribe(&self, select: Selection, view: &Objects) -> Map<String, Value> {
        self.sub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribe(select, view)
    }

    /// What it has been told about itself.
    pub fn info(&self) -> Option<ClientInfo> {
        self.info.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Record an `identify`; `false` when it has already identified (only
    /// one is allowed, as in Moonraker).
    pub fn identify(&self, info: ClientInfo) -> bool {
        let mut g = self.info.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return false;
        }
        *g = Some(info);
        true
    }

    fn status_update(&self, view: &Objects, eventtime: f64) {
        let delta = self
            .sub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .delta(view);
        if let Some(delta) = delta {
            self.push(&jsonrpc::notify(
                "notify_status_update",
                vec![Value::Object(delta), json!(eventtime)],
            ));
        }
    }

    /// Forget what this client has been told and send its whole
    /// selection again. Used when the daemon comes back: the view was
    /// emptied while it was away, so a delta against the values from
    /// before the outage would leave a front end showing stale fields
    /// (one that changed and changed back would never be resent).
    pub fn resend(&self, view: &Objects, eventtime: f64) {
        self.sub.lock().unwrap_or_else(|e| e.into_inner()).resend();
        self.status_update(view, eventtime);
    }
}

/// The view and what goes with it; only the daemon's reader thread
/// changes it.
#[derive(Default)]
struct State {
    mirror: Option<Mirror>,
    view: Objects,
    /// The daemon's `machine.state` as of the last look (`configured`
    /// means the drivers are configured and the motors released).
    machine_state: Option<String>,
    extremes: BTreeMap<String, (f64, f64)>,
    /// Console and event entries older than this are the daemon's replay
    /// of what happened before the shim connected.
    since_t_s: f64,
    system: Value,
    system_at: Option<Instant>,
    /// The last link problem reported, to say it once.
    last_problem: String,
    /// The config's macros (`macros.list`, which is a method, not an
    /// object), and the model generation they were read for.
    macros: Vec<MacroInfo>,
    macros_for: Option<u64>,
    /// The running job's labelled objects (`job.objects`, also a
    /// method), with the job and object count they were read for.
    job_objects: Vec<ObjectState>,
    objects_for: Option<(String, u32)>,
}

/// Everything the shim's connections share.
pub struct Shim {
    /// What it was told to do.
    pub opts: Options,
    /// The daemon connection.
    pub link: Link,
    /// The key/value store.
    pub db: Db,
    /// The G-code directory and the uploads.
    pub files: Files,
    /// What the slicer wrote in each file, and the thumbnails.
    pub meta: MetaStore,
    /// The record of the prints it watched.
    pub history: History,
    /// The temperature history (`server.temperature_store`).
    pub temps: TempStore,
    /// The host's figures (`machine.proc_stats`).
    pub proc: ProcStats,
    /// The cameras a front end has been told about
    /// (`server.webcams.*`).
    pub webcams: Webcams,
    /// The read-only view of the printer's config file (the `config`
    /// file root).
    pub config_root: ConfigRoot,
    /// Its own data directory, when it is known.
    pub data: Mutex<Option<PathBuf>>,
    started: Instant,
    stop: AtomicBool,
    clients: Mutex<Vec<Arc<Client>>>,
    next_client: AtomicU64,
    state: Mutex<State>,
    gcode_store: Mutex<VecDeque<Value>>,
}

impl std::fmt::Debug for Shim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shim")
            .field("listen", &self.opts.listen)
            .field("socket", &self.link.socket)
            .finish()
    }
}

impl Shim {
    /// Build the shim from its options (nothing is connected or served
    /// yet).
    pub fn new(opts: Options) -> Arc<Shim> {
        let socket = opts.socket.clone().unwrap_or_default();
        let data = opts.data.clone();
        if let Some(d) = &data {
            let _ = std::fs::create_dir_all(d);
        }
        let shim = Arc::new(Shim {
            link: Link::new(&socket),
            db: Db::open(data.as_deref()),
            files: Files::new(&opts),
            meta: MetaStore::open(data.as_deref()),
            history: History::open(data.as_deref()),
            temps: TempStore::new(),
            proc: ProcStats::new(),
            webcams: Webcams::open(data.as_deref()),
            config_root: ConfigRoot::new(),
            data: Mutex::new(data),
            opts,
            started: Instant::now(),
            stop: AtomicBool::new(false),
            clients: Mutex::new(Vec::new()),
            next_client: AtomicU64::new(1),
            state: Mutex::new(State::default()),
            gcode_store: Mutex::new(VecDeque::new()),
        });
        shim.db.set_own(
            crate::db::PROTECTED,
            json!({
                "ks_moonraker": {"version": crate::version()},
                "database": {"protected_namespaces": [crate::db::PROTECTED]},
            }),
        );
        shim
    }

    /// Seconds since the shim started: the `eventtime` of every
    /// notification and query.
    pub fn uptime(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Has the shim been told to stop?
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Stop the threads the shim owns (the listener's accept loop ends
    /// with the process).
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Sleep, but not past a shutdown.
    pub fn sleep(&self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end && !self.stopping() {
            std::thread::sleep(Duration::from_millis(20).min(d));
        }
    }

    /// The id of the job the object list was read for: what an
    /// exclusion names, so that the daemon refuses it once the job has
    /// changed.
    pub fn objects_job(&self) -> Option<String> {
        self.lock_state()
            .objects_for
            .as_ref()
            .map(|(id, _)| id.clone())
            .filter(|id| !id.is_empty())
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The Klipper objects as of the last look.
    pub fn view(&self) -> Objects {
        self.lock_state().view.clone()
    }

    /// Are the motors released (the machine is `configured`, drivers up
    /// and nothing energised)? The `G28` intercept enables them only
    /// then, so a home that is going to fail for another reason (a bad
    /// parameter, a refusal) energises nothing. `false` while the
    /// machine's state is unknown: enabling is then the daemon's to
    /// refuse.
    pub fn motors_released(&self) -> bool {
        self.lock_state().machine_state.as_deref() == Some("configured")
    }

    /// The config's macros as of the last look (`macros.list`).
    pub fn macros(&self) -> Vec<MacroInfo> {
        self.lock_state().macros.clone()
    }

    /// The printer's name, from the daemon's hello.
    pub fn printer(&self) -> Option<String> {
        self.link.state().hello.map(|h| h.printer)
    }

    /// The clients connected now.
    pub fn clients(&self) -> Vec<Arc<Client>> {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Register a WebSocket client.
    pub fn add_client(&self) -> Arc<Client> {
        let c = Arc::new(Client::new(self.next_client.fetch_add(1, Ordering::SeqCst)));
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(c.clone());
        c
    }

    /// Forget a client whose connection ended.
    pub fn remove_client(&self, id: u64) {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| c.id != id);
    }

    /// Send a notification to every client.
    pub fn broadcast(&self, method: &str, params: Vec<Value>) {
        let message = jsonrpc::notify(method, params);
        for c in self.clients() {
            c.push(&message);
        }
    }

    /// A line of G-code output for every client, and for the store.
    pub fn gcode_response(&self, text: &str) {
        self.store_gcode("response", text);
        self.broadcast("notify_gcode_response", vec![json!(text)]);
    }

    fn store_gcode(&self, kind: &str, text: &str) {
        let time = unix_now();
        let mut g = self.gcode_store.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= GCODE_STORE {
            g.pop_front();
        }
        g.push_back(json!({"message": text, "time": time, "type": kind}));
    }

    /// The last `count` entries of `server.gcode_store`.
    pub fn gcode_store(&self, count: usize) -> Vec<Value> {
        let g = self.gcode_store.lock().unwrap_or_else(|e| e.into_inner());
        let skip = g.len().saturating_sub(count);
        g.iter().skip(skip).cloned().collect()
    }

    /// The daemon's connection is up and subscribed.
    pub fn daemon_up(
        self: &Arc<Shim>,
        hello: Hello,
        mirror: Mirror,
        since_t_s: f64,
        writer: UnixStream,
    ) {
        let printer = hello.printer.clone();
        {
            let mut s = self.lock_state();
            s.mirror = Some(mirror);
            s.since_t_s = since_t_s;
            s.last_problem.clear();
            // What the methods answer (the macros, the job's objects) is
            // read again for this connection.
            s.macros_for = None;
            s.objects_for = None;
        }
        self.link.set_connection(hello, writer);
        self.resolve_data_dir(&printer);
        // With the default data directory this is the first moment the
        // directory is known, so this is where the key/value store stops
        // being memory-only.
        if let Some(dir) = self.data.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            self.db.use_dir(&dir);
            self.meta.use_dir(&dir);
            self.history.use_dir(&dir);
            self.webcams.use_dir(&dir);
        }
        self.rebuild();
        self.files.refresh_dir(&self.gcode_dir());
        eprintln!(
            "ks-moonraker: connected to the daemon on {} (printer {printer})",
            self.link.socket.display()
        );
        // The view was emptied while the daemon was away and no client
        // was told, so every subscriber is sent its whole selection
        // again before it hears that the printer is back.
        let view = self.view();
        let eventtime = self.uptime();
        for c in self.clients() {
            c.resend(&view, eventtime);
        }
        self.broadcast("notify_klippy_ready", vec![]);
    }

    /// The daemon's connection has ended.
    pub fn daemon_down(&self) {
        self.link.clear_connection();
        {
            let mut s = self.lock_state();
            s.mirror = None;
            s.view = Objects::new();
            s.macros.clear();
            s.macros_for = None;
            s.job_objects.clear();
            s.objects_for = None;
        }
        eprintln!("ks-moonraker: the daemon connection ended");
        self.broadcast("notify_klippy_disconnected", vec![]);
    }

    /// A problem reaching the daemon, said once per kind.
    pub fn note_link_problem(&self, text: &str) {
        let mut s = self.lock_state();
        if s.last_problem == text {
            return;
        }
        s.last_problem = text.to_string();
        drop(s);
        eprintln!("ks-moonraker: the daemon is not reachable: {text}");
    }

    /// The daemon's G-code directory, as the `files` object gives it.
    pub fn gcode_dir(&self) -> Option<String> {
        self.lock_state()
            .view
            .get("configfile")
            .and_then(|c| c.get("settings"))
            .and_then(|s| s.get("virtual_sdcard"))
            .and_then(|v| v.get("path"))
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
    }

    /// With the default data directory, the printer's name decides it, so
    /// it is only known once the daemon has said hello.
    fn resolve_data_dir(&self, printer: &str) {
        let mut g = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return;
        }
        let Some(base) = default_data_base() else {
            return;
        };
        let dir = base.join(printer);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("ks-moonraker: {}: {e}", dir.display());
            return;
        }
        *g = Some(dir);
    }

    /// Apply an `objects` delta and tell every client what changed.
    pub fn objects_delta(self: &Arc<Shim>, delta: &ObjectsDelta) {
        {
            let mut s = self.lock_state();
            let Some(mirror) = s.mirror.as_mut() else {
                return;
            };
            if !mirror.apply(delta) {
                return;
            }
        }
        self.rebuild();
        let view = self.view();
        let eventtime = self.uptime();
        for c in self.clients() {
            c.status_update(&view, eventtime);
        }
    }

    /// Build the Klipper view from the mirror again.
    fn rebuild(self: &Arc<Shim>) {
        let model = {
            let s = self.lock_state();
            let Some(mirror) = s.mirror.as_ref() else {
                return;
            };
            match mirror.model() {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("ks-moonraker: the daemon's object model did not parse: {e}");
                    return;
                }
            }
        };
        let system = self.system_stats();
        let machine_state = model.machine().and_then(|m| m.state.clone());
        let job = view::job_snapshot(&model);
        // Two things a front end needs are methods, not objects: the
        // config's macros and the running job's labelled objects. They
        // are asked for here, from the reader thread, and the answer is
        // kept for the view; nothing waits for them.
        self.refresh_methods(&model);
        let th = match model.get(kiseki_api::objects::TOOLHEAD_VIEW) {
            Some(kiseki_api::objects::Object::Toolhead(t)) => Some(t.clone()),
            _ => None,
        };
        self.config_root
            .set_file(model.config().map(|c| c.file.as_str()));
        // The layer count of the file on the machine, from the metadata
        // already parsed: this runs on the daemon's reader thread, which
        // must not read a file.
        let total_layer = job
            .as_ref()
            .filter(|j| !j.filename.is_empty())
            .and_then(|j| self.meta.layer_count(&j.filename));
        {
            let mut s = self.lock_state();
            s.machine_state = machine_state;
            crate::link::track_extremes(&mut s.extremes, &view::temperatures(&model));
            let ctx = ViewCtx {
                gcode_dir: model.objects.iter().find_map(|(_, o)| match o {
                    kiseki_api::objects::Object::Files(f) => Some(f.dir.clone()),
                    _ => None,
                }),
                uptime_s: self.started.elapsed().as_secs_f64(),
                extremes: s.extremes.clone(),
                system,
                total_layer,
                macros: s.macros.clone(),
                job_objects: s.job_objects.clone(),
                nozzle_diameter: th.as_ref().and_then(|t| t.nozzle_diameter),
                filament_diameter: th.as_ref().and_then(|t| t.filament_diameter),
            };
            s.view = view::build(&model, &ctx);
        }
        // The history follows the same snapshot `print_stats` reports.
        // Outside the state lock: it writes its own file and tells the
        // clients.
        let changes = self
            .history
            .update(job.as_ref(), unix_now(), |name| self.meta.cached(name));
        for change in changes {
            let job = self.history_value(&change.job);
            self.broadcast(
                "notify_history_changed",
                vec![json!({"action": change.action, "job": job})],
            );
        }
    }

    /// Ask the daemon for what the object model does not carry: the
    /// config's macros (`macros.list`) and the running job's labelled
    /// objects (`job.objects`). Called from the reader thread on every
    /// look; a request only goes out when the answer it holds has gone
    /// stale:
    ///
    /// * the macros when the set of objects changes (a config reload
    ///   gives a new `generation`), and
    /// * the job's objects when another job starts or the job has read
    ///   more object definitions out of the file (`object_count`).
    ///
    /// The answers come back on this same thread, through
    /// [`crate::link::Link::call_async`], so nothing here waits. The
    /// generation and count are recorded **before** the request goes
    /// out, so a look between the request and its answer does not send
    /// a second one.
    fn refresh_methods(self: &Arc<Shim>, model: &kiseki_api::objects::Model) {
        let job = model.job().filter(|j| view::job_live(Some(j)));
        let wanted = job.map(|j| {
            (
                j.id.clone().unwrap_or_default(),
                j.object_count.unwrap_or(0),
            )
        });
        let (macros_stale, objects_stale) = {
            let mut s = self.lock_state();
            let macros_stale = s.macros_for != Some(model.generation);
            if macros_stale {
                s.macros_for = Some(model.generation);
            }
            let objects_stale = s.objects_for != wanted;
            if objects_stale {
                s.objects_for = wanted.clone();
                if wanted.is_none() {
                    // No job: nothing to ask for, and the objects of the
                    // last one are not the next one's.
                    s.job_objects.clear();
                }
            }
            (macros_stale, objects_stale)
        };
        if macros_stale {
            let shim = self.clone();
            let generation = model.generation;
            self.link.call_async(Call::MacrosList, move |r| {
                if let Ok(v) = r
                    && let Ok(list) = serde_json::from_value::<MacrosResult>(v)
                {
                    shim.lock_state().macros = list.macros;
                    shim.rebuild();
                } else {
                    // Refused or lost: the next look asks again (a look
                    // is only made when the model changes).
                    let mut s = shim.lock_state();
                    if s.macros_for == Some(generation) {
                        s.macros_for = None;
                    }
                }
            });
        }
        if objects_stale && let Some((id, count)) = wanted {
            let shim = self.clone();
            self.link.call_async(Call::JobObjects, move |r| {
                // A job that ended between the request and its answer,
                // or one the daemon refused: keep what is there, and
                // ask again at the next look.
                if let Ok(v) = r
                    && let Ok(result) = serde_json::from_value::<JobObjectsResult>(v)
                    && result.job.as_deref().unwrap_or_default() == id
                {
                    shim.lock_state().job_objects = result.objects;
                    shim.rebuild();
                } else {
                    let mut s = shim.lock_state();
                    if s.objects_for == Some((id, count)) {
                        s.objects_for = None;
                    }
                }
            });
        }
    }

    /// One history entry as a front end reads it, with `exists` worked
    /// out from the G-code store.
    pub fn history_value(&self, job: &crate::history::Job) -> Value {
        let size = self.files.entry(&job.filename).ok().map(|e| e.size);
        job.to_value(self.history.file_matches(job, size))
    }

    /// `system_stats` as Klipper reports it, from `/proc` (at most one
    /// reading a second).
    pub fn system_stats(&self) -> Value {
        {
            let s = self.lock_state();
            if let Some(at) = s.system_at
                && at.elapsed() < Duration::from_secs(1)
            {
                return s.system.clone();
            }
        }
        let stats = json!({
            "sysload": sysload(),
            "cputime": cputime(),
            "memavail": memavail(),
        });
        let mut s = self.lock_state();
        s.system = stats.clone();
        s.system_at = Some(Instant::now());
        stats
    }

    /// One console entry from the daemon: the line and its output, from
    /// any client.
    pub fn console_entry(&self, entry: &ConsoleEntry) {
        if entry.t_s < self.lock_state().since_t_s {
            return;
        }
        self.store_gcode("command", &entry.line);
        for line in &entry.output {
            self.gcode_response(line);
        }
        if let Some(e) = &entry.error {
            self.gcode_response(&format!("!! {}", e.message));
        }
    }

    /// One event from the daemon: a warning or error is `!! `, anything
    /// else `// `, as Klipper's own responses are.
    pub fn event(&self, event: &Event) {
        // Told to programs; a Klipper console says nothing at a homing.
        if event.motors.is_some() {
            return;
        }
        if event.t_s < self.lock_state().since_t_s {
            return;
        }
        let text = match event.level {
            Level::Warn | Level::Error => format!("!! {}", event.message),
            Level::Info => format!("// {}", event.message),
        };
        self.gcode_response(&text);
    }
}

/// The wall clock, UNIX seconds: what the G-code store's and the
/// history's times are in (Moonraker's are too).
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `$XDG_DATA_HOME/kiseki-moonraker`, else `$HOME/.local/share/...`.
pub fn default_data_base() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join("kiseki-moonraker"));
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local/share/kiseki-moonraker"))
}

/// The one-minute load average.
fn sysload() -> f64 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|t| t.split_whitespace().next().and_then(|v| v.parse().ok()))
        .unwrap_or(0.0)
}

/// This process's CPU time, seconds.
fn cputime() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    // The 14th and 15th fields after the (possibly bracketed) name.
    let Some(after) = stat.rsplit_once(')') else {
        return 0.0;
    };
    let fields: Vec<&str> = after.1.split_whitespace().collect();
    let tick = |i: usize| -> f64 {
        fields
            .get(i)
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    // Field 14 is utime, 15 stime; after the name the index is 11 and 12
    // (state is 0). Clock ticks are 100 a second on Linux.
    (tick(11) + tick(12)) / 100.0
}

/// Memory available on the host, kB (as Klipper reports it).
fn memavail() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("MemAvailable:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

/// Where a late answer goes: the client that asked, and its request id.
pub struct Answer {
    client: Arc<Client>,
    id: Value,
}

impl Answer {
    /// Send the answer.
    pub fn send(self, reply: Reply) {
        let message = match reply {
            Ok(v) => jsonrpc::result(&self.id, v),
            Err(e) => jsonrpc::error(Some(&self.id), &e),
        };
        self.client.push(&message);
    }
}

/// What a method call answers.
pub enum Outcome {
    /// The answer, now.
    Done(Reply),
    /// The answer will be sent when the daemon answers.
    Deferred,
}

impl From<Reply> for Outcome {
    fn from(r: Reply) -> Outcome {
        Outcome::Done(r)
    }
}

/// One method call being served.
pub struct Ctx<'a> {
    /// The shim.
    pub shim: &'a Arc<Shim>,
    /// The call's named parameters.
    pub params: Map<String, Value>,
    /// The client, when the call came over a WebSocket.
    pub client: Option<Arc<Client>>,
    /// The JSON-RPC id to answer with, when there is one.
    pub id: Option<Value>,
}

impl Ctx<'_> {
    /// A required string parameter.
    pub fn text(&self, name: &str) -> Result<String, RpcError> {
        let missing = || {
            Err(RpcError::new(
                jsonrpc::INVALID_PARAMS,
                format!("{name} is required"),
            ))
        };
        match self.params.get(name) {
            Some(Value::String(s)) if s.is_empty() => missing(),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(Value::Null) | None => missing(),
            Some(other) => Ok(other.to_string()),
        }
    }

    /// An optional string parameter.
    pub fn maybe_text(&self, name: &str) -> Option<String> {
        self.params
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// An optional boolean parameter (a string `"true"` counts).
    pub fn flag(&self, name: &str) -> bool {
        match self.params.get(name) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "true" | "1"),
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
            _ => false,
        }
    }

    /// An optional number parameter.
    pub fn number(&self, name: &str) -> Option<f64> {
        match self.params.get(name) {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.parse().ok(),
            _ => None,
        }
    }

    /// Where a late answer would go, when the caller can take one.
    pub fn answer(&self) -> Option<Answer> {
        match (&self.client, &self.id) {
            (Some(c), Some(id)) => Some(Answer {
                client: c.clone(),
                id: id.clone(),
            }),
            _ => None,
        }
    }

    /// Call the daemon and answer with `map` applied to its result: late,
    /// through the client's outbox, when the caller is a WebSocket
    /// client; by waiting otherwise (an HTTP request has nowhere to put a
    /// late answer).
    pub fn relay(&self, call: Call, map: impl FnOnce(Value) -> Value + Send + 'static) -> Outcome {
        match self.answer() {
            Some(answer) => {
                self.shim
                    .link
                    .call_async(call, move |r| answer.send(r.map(map)));
                Outcome::Deferred
            }
            None => Outcome::Done(self.shim.link.call(call).map(map)),
        }
    }

    /// [`Ctx::relay`] answering `"ok"`, as Moonraker's print and restart
    /// endpoints do.
    pub fn relay_ok(&self, call: Call) -> Outcome {
        self.relay(call, |_| json!("ok"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shim() -> Arc<Shim> {
        Shim::new(Options {
            socket: Some(PathBuf::from("/nonexistent/kiseki.sock")),
            ..Options::default()
        })
    }

    #[test]
    fn a_clients_outbox_keeps_order_and_drops_a_client_too_far_behind() {
        let c = Client::new(1);
        c.push(&json!({"a": 1}));
        c.push(&json!({"a": 2}));
        let lines = c.take();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"a\":1") && lines[1].contains("\"a\":2"));
        assert!(c.take().is_empty());
        assert!(!c.dead());
        let big = json!({"x": "y".repeat(MAX_BACKLOG)});
        c.push(&big);
        assert!(c.dead(), "a client that cannot keep up is dropped");
        c.push(&json!({"a": 3}));
        assert!(c.take().is_empty(), "nothing more is queued for it");
    }

    /// A refused or lost `macros.list` / `job.objects` is asked for
    /// again at the next look, not never.
    #[test]
    fn a_failed_macros_or_objects_request_is_asked_for_again() {
        let shim = shim();
        let model = crate::view::tests::model();
        // No connection: both requests fail at once.
        shim.refresh_methods(&model);
        assert_eq!(shim.lock_state().macros_for, None, "asked again next time");
        let mut live = model.clone();
        for (id, o) in &mut live.objects {
            if id == "job" {
                *o = kiseki_api::objects::Object::Job(kiseki_api::objects::JobObj {
                    state: "running".into(),
                    id: Some("j1".into()),
                    object_count: Some(2),
                    ..kiseki_api::objects::JobObj::from_status(None)
                });
            }
        }
        shim.refresh_methods(&live);
        assert_eq!(shim.lock_state().objects_for, None);
    }

    #[test]
    fn identify_is_accepted_once() {
        let c = Client::new(7);
        assert!(c.identify(ClientInfo {
            name: "fluidd".into(),
            version: "1".into(),
            kind: "web".into()
        }));
        assert!(!c.identify(ClientInfo::default()), "only once");
        assert_eq!(c.info().map(|i| i.name), Some("fluidd".into()));
    }

    #[test]
    fn the_gcode_store_keeps_the_last_entries_and_reaches_every_client() {
        let shim = shim();
        let c = shim.add_client();
        shim.gcode_response("// hello");
        let lines = c.take();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("notify_gcode_response"), "{}", lines[0]);
        assert!(lines[0].contains("// hello"));
        for i in 0..GCODE_STORE + 10 {
            shim.gcode_response(&format!("line {i}"));
        }
        let store = shim.gcode_store(GCODE_STORE * 2);
        assert_eq!(store.len(), GCODE_STORE, "the store is bounded");
        assert_eq!(
            store.last().and_then(|e| e["message"].as_str()),
            Some(format!("line {}", GCODE_STORE + 9).as_str())
        );
        assert_eq!(shim.gcode_store(3).len(), 3);
        shim.remove_client(c.id);
        assert!(shim.clients().is_empty());
    }

    #[test]
    fn the_daemons_replay_of_older_entries_is_not_news() {
        let shim = shim();
        {
            let mut s = shim.lock_state();
            s.since_t_s = 100.0;
        }
        let c = shim.add_client();
        shim.event(&Event {
            seq: 1,
            t_s: 50.0,
            level: Level::Info,
            message: "old".into(),
            progress: None,
            motors: None,
            nozzle_on_bed: false,
        });
        assert!(c.take().is_empty(), "replayed events are dropped");
        shim.event(&Event {
            seq: 2,
            t_s: 101.0,
            level: Level::Error,
            message: "new".into(),
            progress: None,
            motors: None,
            nozzle_on_bed: false,
        });
        let lines = c.take();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("!! new"), "{}", lines[0]);
    }

    #[test]
    fn console_entries_become_gcode_responses() {
        let shim = shim();
        let c = shim.add_client();
        shim.console_entry(&ConsoleEntry {
            seq: 1,
            t_s: 1.0,
            client: 2,
            line: "M105".into(),
            output: vec!["T:200 /210".into()],
            error: None,
            truncated: false,
        });
        let lines = c.take();
        assert_eq!(lines.len(), 1, "the command itself is not a response");
        assert!(lines[0].contains("T:200 /210"));
        let store = shim.gcode_store(10);
        assert_eq!(store[0]["type"], json!("command"));
        assert_eq!(store[0]["message"], json!("M105"));
        assert_eq!(store[1]["type"], json!("response"));
        shim.console_entry(&ConsoleEntry {
            seq: 2,
            t_s: 2.0,
            client: 2,
            line: "G0 X1".into(),
            output: Vec::new(),
            error: Some(kiseki_api::ApiError::new(
                kiseki_api::ErrorCode::Refused,
                "not homed",
            )),
            truncated: false,
        });
        let lines = c.take();
        assert!(lines[0].contains("!! not homed"), "{}", lines[0]);
    }

    #[test]
    fn parameters_are_read_with_their_types() {
        let shim = shim();
        let params: Map<String, Value> = serde_json::from_str(
            r#"{"filename":"a.gcode","print":"true","count":5,"n":"2.5","empty":""}"#,
        )
        .unwrap();
        let ctx = Ctx {
            shim: &shim,
            params,
            client: None,
            id: None,
        };
        assert_eq!(ctx.text("filename").unwrap(), "a.gcode");
        assert!(ctx.text("nope").is_err());
        assert!(ctx.text("empty").is_err());
        assert!(ctx.flag("print"));
        assert!(!ctx.flag("nope"));
        assert_eq!(ctx.number("count"), Some(5.0));
        assert_eq!(ctx.number("n"), Some(2.5));
        assert_eq!(ctx.maybe_text("filename"), Some("a.gcode".into()));
        assert!(
            ctx.answer().is_none(),
            "HTTP has nowhere to put a late answer"
        );
    }

    #[test]
    fn system_stats_are_real_numbers() {
        let shim = shim();
        let s = shim.system_stats();
        assert!(s["sysload"].as_f64().is_some());
        assert!(s["cputime"].as_f64().is_some());
        assert!(s["memavail"].as_u64().is_some());
        // The second reading inside a second is the cached one.
        assert_eq!(shim.system_stats(), s);
    }
}
