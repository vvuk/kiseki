// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What every endpoint of [`crate::routes`] does. One `match` in
//! [`dispatch`]; the pieces that can be tested without a daemon are in
//! the pure modules.
//!
//! Three shapes of answer:
//! * worked out here and now (the shim's own state: the database, the
//!   file listing, the printer objects it holds);
//! * relayed to the daemon ([`Ctx::relay`]): answered late over a
//!   WebSocket, waited for over HTTP;
//! * a valid empty answer, for what Moonraker has and Kiseki has not
//!   (updates, announcements, webcams, power, the job queue, history).
//!   These are listed in `docs/moonraker-shim-proposal.md` section 9; a
//!   front end needs them to come up at all.

use crate::configroot;
use crate::db;
use crate::files;
use crate::jsonrpc::{Reply, RpcError};
use crate::routes::Method;
use crate::script;
use crate::shim::{Answer, ClientInfo, Ctx, Outcome, Shim};
use crate::subs::{Selection, Subscription};
use kiseki_api::{Call, FilesDeleteParams, JobStartParams};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::sync::Arc;

/// Serve one call.
pub fn dispatch(ctx: &mut Ctx, method: Method) -> Outcome {
    match method {
        // ----------------------------------------------------- server
        Method::ServerInfo => Outcome::Done(Ok(server_info(ctx.shim))),
        Method::ServerConfig => Outcome::Done(Ok(server_config(ctx.shim))),
        // Restarting the shim is the host's business (systemd), not a
        // client's: answered as Moonraker does, and nothing happens.
        Method::ServerRestart => Outcome::Done(Ok(json!("ok"))),
        // `include_monitors` is taken and ignored: Kiseki has no
        // temperature monitors (a sensor that may read null), so the
        // answer is the same either way.
        Method::TemperatureStore => Outcome::Done(Ok(ctx.shim.temps.answer())),
        Method::GcodeStore => {
            let count = ctx.number("count").unwrap_or(1000.0).max(0.0) as usize;
            Outcome::Done(Ok(json!({"gcode_store": ctx.shim.gcode_store(count)})))
        }
        Method::ConnectionIdentify => Outcome::Done(identify(ctx)),
        Method::WebsocketId => Outcome::Done(match &ctx.client {
            Some(c) => Ok(json!({"websocket_id": c.id})),
            None => Err(RpcError::bad("only a WebSocket connection has an id")),
        }),

        // ------------------------------------------------------ files
        Method::FilesList => Outcome::Done(files_list(ctx)),
        Method::FilesRoots => Outcome::Done(Ok(json!([
            {
                "name": files::ROOT,
                "path": ctx.shim.files.dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
                "permissions": "rw",
            },
            {
                "name": configroot::ROOT,
                "path": ctx.shim.config_root.dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
                "permissions": "r",
            },
        ]))),
        Method::FilesMetadata => Outcome::Done(metadata(ctx, false)),
        Method::FilesMetascan => Outcome::Done(metadata(ctx, true)),
        Method::FilesThumbnails => Outcome::Done(thumbnails(ctx)),
        Method::FilesGetDirectory => Outcome::Done(get_directory(ctx)),
        Method::FilesPostDirectory | Method::FilesDeleteDirectory => Outcome::Done(Err(
            RpcError::bad("the Kiseki G-code store is flat: it has no directories"),
        )),
        Method::FilesMove | Method::FilesCopy | Method::FilesZip => Outcome::Done(Err(
            RpcError::bad("the Kiseki G-code store has no move, copy or zip; upload again instead"),
        )),

        Method::FilesDeleteFile => delete_file(ctx),

        // --------------------------------------------------- database
        Method::DatabaseList => Outcome::Done(Ok(json!({
            "namespaces": ctx.shim.db.namespaces(),
            "backups": [],
        }))),
        Method::DatabaseGetItem => Outcome::Done(database(ctx, DbVerb::Get)),
        Method::DatabasePostItem => Outcome::Done(database(ctx, DbVerb::Post)),
        Method::DatabaseDeleteItem => Outcome::Done(database(ctx, DbVerb::Delete)),

        // ------------------------------------- history and job queue
        Method::HistoryList => Outcome::Done(history_list(ctx)),
        Method::HistoryGetJob => Outcome::Done(history_job(ctx)),
        Method::HistoryDeleteJob => Outcome::Done(history_delete(ctx)),
        Method::HistoryTotals => Outcome::Done(Ok(json!({
            "job_totals": ctx.shim.history.totals().to_value(),
            "auxiliary_totals": [],
        }))),
        Method::HistoryResetTotals => Outcome::Done(Ok(json!({
            "last_totals": ctx.shim.history.reset_totals().to_value(),
            "last_auxiliary_totals": [],
        }))),
        Method::JobQueueStatus => Outcome::Done(Ok(json!({
            "queued_jobs": [],
            "queue_state": "ready",
        }))),

        // ----------------------------- announcements, webcams, power
        Method::AnnouncementsList => Outcome::Done(Ok(json!({"entries": [], "feeds": []}))),
        Method::AnnouncementsFeeds => Outcome::Done(Ok(json!({"feeds": []}))),
        Method::AnnouncementsUpdate => Outcome::Done(Ok(json!({"entries": [], "modified": false}))),
        Method::AnnouncementsDismiss => Outcome::Done(Ok(json!({
            "entry_id": ctx.maybe_text("entry_id").unwrap_or_default(),
        }))),
        Method::WebcamsList => Outcome::Done(Ok(ctx.shim.webcams.list_value())),
        Method::WebcamsGetItem => Outcome::Done(
            ctx.shim
                .webcams
                .find(&ctx.params)
                .map(|c| json!({"webcam": c.to_value()})),
        ),
        Method::WebcamsPostItem => {
            Outcome::Done(webcams_changed(ctx, |s| s.webcams.put(&ctx.params)))
        }
        Method::WebcamsDeleteItem => {
            Outcome::Done(webcams_changed(ctx, |s| s.webcams.delete(&ctx.params)))
        }
        // Moonraker fetches the camera's snapshot URL to say whether it
        // answers. This shim does not fetch URLs a client gave it (that
        // is a request from the printer's own network, to wherever the
        // client said) and serves no video of its own.
        Method::WebcamsTest => Outcome::Done(Err(RpcError::bad(
            "ks-moonraker does not stream or test video: it only keeps the camera list. \
             Open the stream URL yourself to test it",
        ))),
        Method::DevicePowerDevices => Outcome::Done(Ok(json!({"devices": []}))),
        Method::MachineUpdateStatus => Outcome::Done(Ok(json!({
            "busy": false,
            "github_rate_limit": 0,
            "github_requests_remaining": 0,
            "github_limit_reset_time": 0,
            "version_info": {},
        }))),

        // ---------------------------------------------------- machine
        Method::MachineSystemInfo => Outcome::Done(Ok(crate::procstats::system_info())),
        Method::MachineProcStats => {
            Outcome::Done(Ok(ctx.shim.proc.answer(ctx.shim.clients().len())))
        }
        Method::AccessInfo => Outcome::Done(Ok(json!({
            "default_source": "moonraker",
            "available_sources": [],
            "login_required": false,
            "trusted": true,
        }))),

        // ---------------------------------------------------- printer
        Method::PrinterInfo => Outcome::Done(printer_info(ctx.shim)),
        Method::EmergencyStop => when_ready(ctx, |ctx| ctx.relay_ok(Call::Estop)),
        Method::PrinterRestart => when_ready(ctx, |ctx| ctx.relay_ok(Call::ConfigReload)),
        Method::FirmwareRestart => when_ready(ctx, |ctx| {
            run_calls(ctx, vec![Call::MachineRecover, Call::SessionReconnect])
        }),
        Method::ObjectsList => when_ready(ctx, |ctx| {
            Outcome::Done(Ok(json!({
                "objects": ctx.shim.view().keys().cloned().collect::<Vec<String>>(),
            })))
        }),
        Method::ObjectsQuery => Outcome::Done(objects_query(ctx)),
        Method::ObjectsSubscribe => Outcome::Done(objects_subscribe(ctx)),
        Method::QueryEndstops => when_ready(ctx, |ctx| ctx.relay(Call::MachineEndstops, endstops)),
        Method::GcodeScript => gcode_script(ctx),
        Method::GcodeHelp => gcode_help(ctx),
        Method::PrintStart => print_start(ctx),
        Method::PrintPause => when_ready(ctx, |ctx| ctx.relay_ok(Call::JobPause)),
        Method::PrintResume => when_ready(ctx, |ctx| ctx.relay_ok(Call::JobResume)),
        Method::PrintCancel => when_ready(ctx, |ctx| ctx.relay_ok(Call::JobCancel)),
    }
}

/// Serve `f` when the daemon is there, else answer `503`.
fn when_ready(ctx: &Ctx, f: impl FnOnce(&Ctx) -> Outcome) -> Outcome {
    match ready(ctx) {
        Ok(()) => f(ctx),
        Err(e) => Outcome::Done(Err(e)),
    }
}

/// Every `printer.*` method needs the daemon.
fn ready(ctx: &Ctx) -> Result<(), RpcError> {
    if ctx.shim.link.ready() {
        Ok(())
    } else {
        Err(RpcError::unavailable("the Kiseki daemon is not connected"))
    }
}

/// `server.info`.
fn server_info(shim: &Arc<Shim>) -> Value {
    let state = shim.link.state();
    let view = shim.view();
    let warnings: Vec<String> = view
        .get("configfile")
        .and_then(|c| c.get("warnings"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "klippy_connected": state.ready,
        "klippy_state": state.klippy_state(&view),
        "components": [
            "server", "file_manager", "klippy_connection", "database",
            "job_queue", "history", "announcements", "webcams",
            "machine", "update_manager",
        ],
        "failed_components": [],
        "registered_directories": [files::ROOT],
        "warnings": warnings,
        "websocket_count": shim.clients().len(),
        "moonraker_version": crate::version(),
        "missing_klippy_requirements": [],
        "api_version": crate::API_VERSION,
        "api_version_string": crate::API_VERSION
            .iter()
            .map(u32::to_string)
            .collect::<Vec<String>>()
            .join("."),
    })
}

/// `server.config`: what this shim was told to do (it has no config file).
fn server_config(shim: &Arc<Shim>) -> Value {
    let o = &shim.opts;
    let config = json!({
        "server": {
            "host": o.listen.split(':').next().unwrap_or(""),
            "port": o.listen.rsplit(':').next().unwrap_or(""),
            "klippy_uds_address": shim.link.socket.to_string_lossy(),
        },
        "file_manager": {
            "enable_object_processing": false,
        },
        "authorization": {
            "trusted_clients": o.trusted.iter().map(|c| format!("{}/{}", c.addr, c.bits)).collect::<Vec<String>>(),
            "cors_domains": o.cors.clone(),
        },
    });
    json!({"config": config, "orig": config, "files": []})
}

/// `server.connection.identify`.
fn identify(ctx: &mut Ctx) -> Reply {
    let Some(client) = ctx.client.clone() else {
        return Err(RpcError::bad(
            "identify is only served over the WebSocket, as in Moonraker",
        ));
    };
    let name = ctx.text("client_name")?;
    let version = ctx.text("version")?;
    let kind = ctx.text("type")?;
    if !matches!(
        kind.as_str(),
        "web" | "mobile" | "desktop" | "display" | "bot" | "agent" | "other"
    ) {
        return Err(RpcError::bad(format!("{kind} is not a known client type")));
    }
    let info = ClientInfo {
        name,
        version,
        kind,
    };
    if !client.identify(info) {
        return Err(RpcError::bad("this connection has already identified"));
    }
    Ok(json!({"connection_id": client.id}))
}

/// `server.files.list`.
fn files_list(ctx: &Ctx) -> Reply {
    let root = ctx.maybe_text("root").unwrap_or_else(|| files::ROOT.into());
    check_root(Some(&root))?;
    if root == configroot::ROOT {
        let list = ctx.shim.config_root.entries()?;
        return Ok(Value::Array(
            list.iter().map(|e| e.to_value_perm("r")).collect(),
        ));
    }
    // Read-only: a listing must not take the change the watcher has not
    // announced yet (review finding 7).
    let list = ctx.shim.files.read_dir()?;
    Ok(Value::Array(
        list.iter().map(files::Entry::to_value).collect(),
    ))
}

/// `server.files.get_directory`. With `extended` each file carries the
/// metadata **already parsed** for it: a listing must not read every
/// file of the store in a connection's thread, and the directory watcher
/// has parsed what it announced.
fn get_directory(ctx: &Ctx) -> Reply {
    let path = ctx.maybe_text("path").unwrap_or_else(|| files::ROOT.into());
    let (root, rest) = files::split_root(&path);
    check_root(Some(root))?;
    if root == configroot::ROOT {
        if !rest.trim_matches('/').is_empty() {
            return Err(RpcError::bad(format!(
                "{path}: the config root is listed whole, not by directory"
            )));
        }
        let list = ctx.shim.config_root.entries()?;
        return Ok(json!({
            "dirs": [],
            "files": list.iter().map(|e| e.to_directory_value_perm("r")).collect::<Vec<Value>>(),
            "disk_usage": {"total": 0, "used": 0, "free": 0},
            "root_info": {"name": configroot::ROOT, "permissions": "r"},
        }));
    }
    if !rest.trim_matches('/').is_empty() {
        return Err(RpcError::bad(format!(
            "this shim's G-code root is flat: {path} is not in it"
        )));
    }
    let extended = ctx.flag("extended");
    let list = ctx.shim.files.read_dir()?;
    let files: Vec<Value> = list
        .iter()
        .map(|e| {
            let mut value = e.to_directory_value();
            if extended
                && let Some(fields) = ctx.shim.meta.cached(&e.path)
                && let Some(o) = value.as_object_mut()
            {
                for (k, v) in fields {
                    // What the listing itself says wins: it is fresh.
                    o.entry(k).or_insert(v);
                }
            }
            value
        })
        .collect();
    Ok(json!({
        "dirs": [],
        "files": files,
        // Placeholder: the shim does not read the file system's figures.
        "disk_usage": {"total": 0, "used": 0, "free": 0},
        "root_info": {"name": files::ROOT, "permissions": "rw"},
    }))
}

/// `server.files.metadata` (and `.metascan`, which parses the file
/// again): what the slicer wrote in the file, parsed once and cached
/// (`crate::metastore`).
fn metadata(ctx: &Ctx, force: bool) -> Reply {
    let name = files::name_in_root(&ctx.text("filename")?)?;
    let mut fields = ctx.shim.meta.metadata(&ctx.shim.files, &name, force)?;
    // What the shim's own history knows about this file, as Moonraker's
    // metadata carries it.
    let last = ctx.shim.history.last_for(&name);
    fields.insert(
        "job_id".into(),
        last.as_ref()
            .map_or(Value::Null, |(id, _)| Value::String(id.clone())),
    );
    fields.insert(
        "print_start_time".into(),
        last.as_ref().map_or(Value::Null, |(_, at)| json!(at)),
    );
    Ok(Value::Object(fields))
}

/// `server.files.thumbnails`: the same images as the metadata, by their
/// path inside the `gcodes` root (which is flat, so it is the same path
/// the metadata gives relative to the file's folder).
fn thumbnails(ctx: &Ctx) -> Reply {
    let name = files::name_in_root(&ctx.text("filename")?)?;
    let fields = ctx.shim.meta.metadata(&ctx.shim.files, &name, false)?;
    Ok(Value::Array(
        crate::metastore::thumbs_of(&fields)
            .into_iter()
            .map(|t| {
                let mut o = t.value;
                if let Some(map) = o.as_object_mut() {
                    map.remove("relative_path");
                    map.insert("thumbnail_path".into(), json!(t.path));
                }
                o
            })
            .collect(),
    ))
}

/// `server.history.list`.
fn history_list(ctx: &Ctx) -> Reply {
    let limit = ctx
        .number("limit")
        .map_or(crate::history::DEFAULT_LIMIT, |n| n.max(0.0) as usize);
    let start = ctx.number("start").map_or(0, |n| n.max(0.0) as usize);
    let order = ctx.maybe_text("order").unwrap_or_default();
    let jobs: Vec<Value> = ctx
        .shim
        .history
        .list(
            start,
            limit,
            ctx.number("since"),
            ctx.number("before"),
            order.eq_ignore_ascii_case("asc"),
        )
        .iter()
        .map(|j| ctx.shim.history_value(j))
        .collect();
    Ok(json!({"count": jobs.len(), "jobs": jobs}))
}

/// `server.history.get_job`.
fn history_job(ctx: &Ctx) -> Reply {
    let uid = ctx.text("uid")?;
    let job = ctx
        .shim
        .history
        .get(&uid)
        .ok_or_else(|| RpcError::not_found(format!("no history entry {uid}")))?;
    Ok(json!({"job": ctx.shim.history_value(&job)}))
}

/// `server.history.delete_job` (`all` removes every entry).
fn history_delete(ctx: &Ctx) -> Reply {
    let all = ctx.flag("all");
    let uid = ctx.maybe_text("uid");
    if !all && uid.is_none() {
        return Err(RpcError::bad("uid is required (or all=true)"));
    }
    let deleted = ctx
        .shim
        .history
        .delete(uid.as_deref(), all)
        .map_err(RpcError::bad)?;
    Ok(json!({"deleted_jobs": deleted}))
}

/// `server.files.delete_file` and `DELETE /server/files/<root>/<path>`.
fn delete_file(ctx: &Ctx) -> Outcome {
    let name = match ctx.text("path").and_then(|p| files::name_in_root(&p)) {
        Ok(n) => n,
        Err(e) => return Outcome::Done(Err(e)),
    };
    let item = name.clone();
    // The file is going: its metadata and thumbnails go with it, once
    // the daemon has accepted the delete (a refused one leaves both).
    let shim = ctx.shim.clone();
    ctx.relay(
        Call::FilesDelete(FilesDeleteParams { name: name.clone() }),
        move |_| {
            shim.meta.forget(&name);
            json!({
                "item": {"path": item, "root": files::ROOT, "size": 0, "modified": 0, "permissions": "rw"},
                "action": "delete_file",
            })
        },
    )
}

/// The roots this shim serves: the G-code store and the read-only view
/// of the printer config.
fn check_root(root: Option<&str>) -> Result<(), RpcError> {
    match root {
        None => Ok(()),
        Some(r) if r == files::ROOT || r == configroot::ROOT => Ok(()),
        Some(r) => Err(RpcError::bad(format!(
            "this shim has two file roots, {} and {}, not {r}",
            files::ROOT,
            configroot::ROOT
        ))),
    }
}

enum DbVerb {
    Get,
    Post,
    Delete,
}

/// `server.database.*`.
fn database(ctx: &Ctx, verb: DbVerb) -> Reply {
    let namespace = ctx.text("namespace")?;
    let key = ctx.params.get("key").cloned().unwrap_or(Value::Null);
    match verb {
        DbVerb::Get => ctx.shim.db.get(&namespace, &key),
        DbVerb::Post => {
            let value = ctx
                .params
                .get("value")
                .cloned()
                .ok_or_else(|| RpcError::bad("value is required"))?;
            ctx.shim.db.post(&namespace, &key, value)
        }
        DbVerb::Delete => ctx.shim.db.delete(&namespace, &key),
    }
}

/// The host's name.
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .unwrap_or_default()
}

/// Run a change to the camera list and tell every client about it, as
/// Moonraker does (`notify_webcams_changed` carries the whole list).
fn webcams_changed(ctx: &Ctx, f: impl FnOnce(&Arc<Shim>) -> Reply) -> Reply {
    let answer = f(ctx.shim)?;
    ctx.shim.broadcast(
        "notify_webcams_changed",
        vec![ctx.shim.webcams.list_value()],
    );
    Ok(answer)
}

/// `printer.info`.
fn printer_info(shim: &Arc<Shim>) -> Reply {
    let state = shim.link.state();
    if !state.ready {
        return Err(RpcError::unavailable("the Kiseki daemon is not connected"));
    }
    let view = shim.view();
    let webhooks = view.get("webhooks").cloned().unwrap_or(json!({}));
    let config_file = view
        .get("configfile")
        .and_then(|c| c.get("settings"))
        .and_then(|s| s.get("virtual_sdcard"))
        .and_then(|v| v.get("path"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({
        "state": webhooks.get("state").cloned().unwrap_or(json!("startup")),
        "state_message": webhooks.get("state_message").cloned().unwrap_or(json!("")),
        "hostname": hostname(),
        "klipper_path": "",
        "python_path": "",
        "process_id": std::process::id(),
        "user_id": 0,
        "group_id": 0,
        "log_file": "",
        "config_file": config_file,
        "software_version": state
            .hello
            .as_ref()
            .map(|h| format!("kiseki-{}", h.daemon))
            .unwrap_or_default(),
        "cpu_info": "",
    }))
}

/// `printer.objects.query`.
fn objects_query(ctx: &Ctx) -> Reply {
    ready(ctx)?;
    let select = selection(ctx)?;
    let view = ctx.shim.view();
    Ok(json!({
        "eventtime": ctx.shim.uptime(),
        "status": Subscription::snapshot(&select, &view),
    }))
}

/// `printer.objects.subscribe` (a WebSocket connection only: the deltas
/// need somewhere to go).
fn objects_subscribe(ctx: &Ctx) -> Reply {
    ready(ctx)?;
    let Some(client) = ctx.client.clone() else {
        return Err(RpcError::bad(
            "subscribe is only served over the WebSocket, as in Moonraker",
        ));
    };
    let select = selection(ctx)?;
    let view = ctx.shim.view();
    let status = client.subscribe(select, &view);
    Ok(json!({"eventtime": ctx.shim.uptime(), "status": status}))
}

/// The `objects` parameter of a query or subscription.
fn selection(ctx: &Ctx) -> Result<Selection, RpcError> {
    match ctx.params.get("objects") {
        Some(Value::Object(o)) => Ok(crate::subs::selection_of(o)),
        Some(Value::Null) | None => Err(RpcError::new(
            crate::jsonrpc::INVALID_PARAMS,
            "objects is required: {\"objects\": {\"toolhead\": null}}",
        )),
        Some(_) => Err(RpcError::new(
            crate::jsonrpc::INVALID_PARAMS,
            "objects must be an object of name to field list or null",
        )),
    }
}

/// `machine.endstops`' answer as Klipper's `query_endstops`.
fn endstops(v: Value) -> Value {
    let mut out = Map::new();
    if let Some(list) = v.get("endstops").and_then(Value::as_array) {
        for e in list {
            let axis = e.get("axis").and_then(Value::as_str).unwrap_or("?");
            let triggered = e.get("triggered").and_then(Value::as_bool).unwrap_or(false);
            out.insert(
                axis.to_string(),
                json!(if triggered { "TRIGGERED" } else { "open" }),
            );
        }
    }
    Value::Object(out)
}

/// `printer.gcode.script`.
fn gcode_script(ctx: &mut Ctx) -> Outcome {
    if let Err(e) = ready(ctx) {
        return Outcome::Done(Err(e));
    }
    let text = match ctx.text("script") {
        Ok(t) => t,
        Err(e) => return Outcome::Done(Err(e)),
    };
    let motors_released = ctx.shim.motors_released();
    // A command this shim refuses itself (Kiseki has no such thing and
    // the daemon's "unknown command" would not say what to send
    // instead): nothing of the script runs.
    match script::calls(&text, motors_released, ctx.shim.objects_job().as_deref()) {
        Ok(calls) => run_calls(ctx, calls),
        Err(why) => Outcome::Done(Err(RpcError::bad(why))),
    }
}

/// Run `calls` in order, stopping at the first error, and answer `"ok"`.
fn run_calls(ctx: &Ctx, calls: Vec<Call>) -> Outcome {
    match ctx.answer() {
        Some(answer) => {
            chain(ctx.shim.clone(), answer, calls.into());
            Outcome::Deferred
        }
        // A notification over a WebSocket: run it, answer nothing, and do
        // not hold that client's thread while it runs.
        None if ctx.client.is_some() => {
            unanswered(ctx.shim.clone(), calls.into());
            Outcome::Deferred
        }
        None => {
            for call in calls {
                if let Err(e) = ctx.shim.link.call(call) {
                    return Outcome::Done(Err(e));
                }
            }
            Outcome::Done(Ok(json!("ok")))
        }
    }
}

/// The same for a notification: nothing to answer, so a failure only
/// shows in the G-code responses the daemon sends anyway.
fn unanswered(shim: Arc<Shim>, mut calls: VecDeque<Call>) {
    let Some(call) = calls.pop_front() else {
        return;
    };
    let next = shim.clone();
    shim.link.call_async(call, move |r| {
        if r.is_ok() {
            unanswered(next, calls);
        }
    });
}

/// One call after the other, each started when the one before it was
/// answered, so that a client's thread is never held up.
fn chain(shim: Arc<Shim>, answer: Answer, mut calls: VecDeque<Call>) {
    let Some(call) = calls.pop_front() else {
        answer.send(Ok(json!("ok")));
        return;
    };
    let next = shim.clone();
    shim.link.call_async(call, move |r| match r {
        Ok(_) => chain(next, answer, calls),
        Err(e) => answer.send(Err(e)),
    });
}

/// `printer.gcode.help`: the config's macros (read with every look at
/// the object model) and the Klipper commands this shim translates
/// itself. Kiseki's own G-code is not in it: the daemon publishes no
/// catalogue of it and a list written here would go stale (the user
/// guide has it).
fn gcode_help(ctx: &Ctx) -> Outcome {
    if let Err(e) = ready(ctx) {
        return Outcome::Done(Err(e));
    }
    let commands = ctx
        .shim
        .view()
        .get("gcode")
        .and_then(|g| g.get("commands"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut out = Map::new();
    for (name, value) in commands {
        let help = value
            .get("help")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.insert(name, Value::String(help));
    }
    Outcome::Done(Ok(Value::Object(out)))
}

/// `printer.print.start`.
fn print_start(ctx: &mut Ctx) -> Outcome {
    if let Err(e) = ready(ctx) {
        return Outcome::Done(Err(e));
    }
    let file = match ctx.text("filename").and_then(|f| files::name_in_root(&f)) {
        Ok(f) => f,
        Err(e) => return Outcome::Done(Err(e)),
    };
    ctx.relay_ok(Call::JobStart(JobStartParams { file, run: None }))
}

/// The namespaces the shim fills in itself (its own, read-only).
pub fn own_namespace() -> &'static str {
    db::PROTECTED
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::Options;
    use std::path::PathBuf;

    fn shim() -> Arc<Shim> {
        Shim::new(Options {
            socket: Some(PathBuf::from("/nonexistent/kiseki.sock")),
            trusted: vec![],
            ..Options::default()
        })
    }

    fn call(shim: &Arc<Shim>, method: Method, params: Value) -> Reply {
        let params = match params {
            Value::Object(o) => o,
            _ => Map::new(),
        };
        let mut ctx = Ctx {
            shim,
            params,
            client: None,
            id: None,
        };
        match dispatch(&mut ctx, method) {
            Outcome::Done(r) => r,
            Outcome::Deferred => panic!("an HTTP call is never deferred"),
        }
    }

    #[test]
    fn server_info_says_the_daemon_is_away() {
        let shim = shim();
        let info = call(&shim, Method::ServerInfo, json!({})).expect("answered");
        assert_eq!(info["klippy_connected"], json!(false));
        assert_eq!(info["klippy_state"], json!("disconnected"));
        assert_eq!(info["api_version"], json!([1, 5, 0]));
        assert_eq!(info["api_version_string"], json!("1.5.0"));
        assert_eq!(info["registered_directories"], json!(["gcodes"]));
        assert_eq!(info["websocket_count"], json!(0));
        assert!(
            info["moonraker_version"]
                .as_str()
                .is_some_and(|v| v.starts_with("ks-moonraker-")),
            "a front end sees which program it talks to"
        );
    }

    #[test]
    fn printer_methods_are_unavailable_without_the_daemon() {
        let shim = shim();
        for method in [
            Method::PrinterInfo,
            Method::ObjectsList,
            Method::ObjectsQuery,
            Method::EmergencyStop,
            Method::PrintPause,
            Method::GcodeScript,
        ] {
            let e = call(&shim, method, json!({"script": "G28", "objects": {}}))
                .expect_err("no daemon");
            assert_eq!(e.code, 503, "{method:?}: {e}");
        }
    }

    #[test]
    fn the_empty_stubs_are_valid_answers() {
        let shim = shim();
        assert_eq!(
            call(&shim, Method::HistoryList, json!({})).unwrap()["jobs"],
            json!([])
        );
        assert_eq!(
            call(&shim, Method::HistoryTotals, json!({})).unwrap()["job_totals"]["total_jobs"],
            json!(0)
        );
        assert_eq!(
            call(&shim, Method::JobQueueStatus, json!({})).unwrap()["queue_state"],
            json!("ready")
        );
        assert_eq!(
            call(&shim, Method::AnnouncementsList, json!({})).unwrap()["entries"],
            json!([])
        );
        assert_eq!(
            call(&shim, Method::WebcamsList, json!({})).unwrap()["webcams"],
            json!([])
        );
        assert_eq!(
            call(&shim, Method::MachineUpdateStatus, json!({})).unwrap()["busy"],
            json!(false)
        );
        assert_eq!(
            call(&shim, Method::DevicePowerDevices, json!({})).unwrap()["devices"],
            json!([])
        );
        assert_eq!(
            call(&shim, Method::AccessInfo, json!({})).unwrap()["login_required"],
            json!(false)
        );
        assert_eq!(
            call(&shim, Method::TemperatureStore, json!({})).unwrap(),
            json!({})
        );
        let stats = call(&shim, Method::MachineProcStats, json!({})).unwrap();
        assert_eq!(
            stats["moonraker_stats"],
            json!([]),
            "nothing has been sampled yet"
        );
        assert_eq!(stats["websocket_connections"], json!(0));
        shim.proc.sample(shim.uptime());
        let stats = call(&shim, Method::MachineProcStats, json!({})).unwrap();
        assert!(
            stats["moonraker_stats"]
                .as_array()
                .is_some_and(|a| a.len() == 1),
            "{stats}"
        );
        assert!(call(&shim, Method::MachineSystemInfo, json!({})).unwrap()["system_info"]
            ["cpu_info"]["cpu_count"]
            .as_u64()
            .is_some());
    }

    #[test]
    fn the_database_is_served_through_the_methods() {
        let shim = shim();
        call(
            &shim,
            Method::DatabasePostItem,
            json!({"namespace": "fluidd", "key": "a.b", "value": 3}),
        )
        .expect("stored");
        let got = call(
            &shim,
            Method::DatabaseGetItem,
            json!({"namespace": "fluidd", "key": "a.b"}),
        )
        .expect("read");
        assert_eq!(got["value"], json!(3));
        let list = call(&shim, Method::DatabaseList, json!({})).unwrap();
        let namespaces = list["namespaces"].as_array().cloned().unwrap_or_default();
        assert!(namespaces.contains(&json!("fluidd")));
        assert!(
            namespaces.contains(&json!(own_namespace())),
            "the shim's own namespace is readable"
        );
        assert_eq!(
            call(
                &shim,
                Method::DatabasePostItem,
                json!({"namespace": "fluidd", "key": "a"}),
            )
            .unwrap_err()
            .code,
            400,
            "a post without a value"
        );
        call(
            &shim,
            Method::DatabaseDeleteItem,
            json!({"namespace": "fluidd", "key": "a.b"}),
        )
        .expect("deleted");
    }

    #[test]
    fn directories_and_moves_are_refused_with_a_reason() {
        let shim = shim();
        for method in [
            Method::FilesPostDirectory,
            Method::FilesDeleteDirectory,
            Method::FilesMove,
            Method::FilesCopy,
            Method::FilesZip,
        ] {
            let e = call(&shim, method, json!({"path": "gcodes/x"})).expect_err("refused");
            assert_eq!(e.code, 400);
            assert!(!e.message.is_empty(), "{method:?} says why");
        }
    }

    #[test]
    fn a_file_list_without_a_daemon_says_so() {
        let shim = shim();
        let e = call(&shim, Method::FilesList, json!({})).expect_err("no directory");
        assert_eq!(e.code, 503, "{e}");
        let e = call(&shim, Method::FilesList, json!({"root": "logs"})).expect_err("no such root");
        assert_eq!(e.code, 400);
        assert!(e.message.contains("two file roots"), "{e}");
        // The config root is a root of this shim, but the daemon has
        // not said which file it loaded.
        let e =
            call(&shim, Method::FilesList, json!({"root": "config"})).expect_err("no config file");
        assert_eq!(e.code, 503, "{e}");
    }

    #[test]
    fn endstops_become_triggered_or_open() {
        let answer = json!({"endstops": [
            {"axis": "x", "triggered": true},
            {"axis": "y", "triggered": false},
        ]});
        assert_eq!(endstops(answer), json!({"x": "TRIGGERED", "y": "open"}));
        assert_eq!(endstops(json!({})), json!({}));
    }

    #[test]
    fn identify_needs_a_websocket_and_its_fields() {
        let shim = shim();
        let e = call(
            &shim,
            Method::ConnectionIdentify,
            json!({"client_name": "x", "version": "1", "type": "web", "url": "http://x"}),
        )
        .expect_err("HTTP cannot identify");
        assert!(e.message.contains("WebSocket"), "{e}");
        let client = shim.add_client();
        let mut ctx = Ctx {
            shim: &shim,
            params: match json!({"client_name": "fluidd", "version": "1", "type": "nope"}) {
                Value::Object(o) => o,
                _ => Map::new(),
            },
            client: Some(client.clone()),
            id: Some(json!(1)),
        };
        let Outcome::Done(r) = dispatch(&mut ctx, Method::ConnectionIdentify) else {
            panic!("answered now");
        };
        assert!(r.unwrap_err().message.contains("client type"));
        ctx.params = match json!({"client_name": "fluidd", "version": "1", "type": "web"}) {
            Value::Object(o) => o,
            _ => Map::new(),
        };
        let Outcome::Done(r) = dispatch(&mut ctx, Method::ConnectionIdentify) else {
            panic!("answered now");
        };
        assert_eq!(r.unwrap()["connection_id"], json!(client.id));
        let Outcome::Done(r) = dispatch(&mut ctx, Method::ConnectionIdentify) else {
            panic!("answered now");
        };
        assert!(r.unwrap_err().message.contains("already identified"));
    }

    #[test]
    fn the_gcode_store_is_served_with_its_count() {
        let shim = shim();
        shim.gcode_response("// one");
        shim.gcode_response("// two");
        let all = call(&shim, Method::GcodeStore, json!({})).unwrap();
        assert_eq!(all["gcode_store"].as_array().map(Vec::len), Some(2));
        let one = call(&shim, Method::GcodeStore, json!({"count": 1})).unwrap();
        assert_eq!(one["gcode_store"][0]["message"], json!("// two"));
    }

    /// A shim with a G-code directory and a data directory of its own.
    struct Rig {
        root: PathBuf,
        shim: Arc<Shim>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let root = std::env::temp_dir().join(format!(
                "ks-moonraker-methods-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("gcode")).unwrap();
            std::fs::create_dir_all(root.join("data")).unwrap();
            let shim = Shim::new(Options {
                socket: Some(PathBuf::from("/nonexistent/kiseki.sock")),
                data: Some(root.join("data")),
                ..Options::default()
            });
            shim.files
                .refresh_dir(&Some(root.join("gcode").to_string_lossy().into_owned()));
            Rig { root, shim }
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.root.join("gcode").join(name), text).unwrap();
        }
    }

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    #[test]
    fn a_files_metadata_is_parsed_and_its_thumbnails_listed() {
        let rig = Rig::new("metadata");
        rig.write(
            "part.gcode",
            &format!(
                "; generated by PrusaSlicer 2.7.1 on 2026-01-01 at 00:00:00\n\
                 ; thumbnail begin 32x32 10\n; {PNG}\n; thumbnail end\n\
                 G28\n; layer_height = 0.2\n; total layer number: 12\n\
                 ; filament used [mm] = 250.5\n; estimated printing time (normal mode) = 10m\n"
            ),
        );
        let shim = &rig.shim;
        let m = call(
            shim,
            Method::FilesMetadata,
            json!({"filename": "part.gcode"}),
        )
        .expect("answered");
        assert_eq!(m["filename"], json!("part.gcode"));
        assert_eq!(m["slicer"], json!("PrusaSlicer"));
        assert_eq!(m["layer_count"], json!(12));
        assert_eq!(m["filament_total"], json!(250.5));
        assert_eq!(m["estimated_time"], json!(600.0));
        assert_eq!(m["job_id"], Value::Null, "it has never been printed");
        assert_eq!(m["print_start_time"], Value::Null);
        let path = m["thumbnails"][0]["relative_path"]
            .as_str()
            .expect("a thumbnail")
            .to_string();
        assert!(path.starts_with(".thumbs/"), "{path}");
        // `thumbnails` gives the same images by their path in the root.
        let t = call(
            shim,
            Method::FilesThumbnails,
            json!({"filename": "part.gcode"}),
        )
        .expect("answered");
        assert_eq!(t[0]["thumbnail_path"], json!(path));
        assert_eq!(t[0]["width"], json!(32));
        assert!(t[0].get("relative_path").is_none(), "{t}");
        // A metascan parses it again and answers the same shape.
        let again = call(
            shim,
            Method::FilesMetascan,
            json!({"filename": "part.gcode"}),
        )
        .expect("answered");
        assert_eq!(again["layer_count"], json!(12));
        // A file that is not there, and one that is not G-code.
        assert_eq!(
            call(
                shim,
                Method::FilesMetadata,
                json!({"filename": "nope.gcode"})
            )
            .unwrap_err()
            .code,
            404
        );
        assert_eq!(
            call(shim, Method::FilesMetadata, json!({"filename": "a.txt"}))
                .unwrap_err()
                .code,
            400
        );
    }

    #[test]
    fn a_directory_listing_carries_the_metadata_when_it_is_asked_for() {
        let rig = Rig::new("extended");
        rig.write(
            "part.gcode",
            "; generated by OrcaSlicer 2.3.1 on x\n; total layer number: 3\nG28\n",
        );
        let shim = &rig.shim;
        let plain = call(shim, Method::FilesGetDirectory, json!({})).expect("answered");
        assert_eq!(plain["files"][0]["filename"], json!("part.gcode"));
        assert!(
            plain["files"][0].get("layer_count").is_none(),
            "nothing extra without `extended`"
        );
        // Nothing has parsed it yet: `extended` carries what is known.
        let before = call(shim, Method::FilesGetDirectory, json!({"extended": true})).unwrap();
        assert!(before["files"][0].get("slicer").is_none());
        call(
            shim,
            Method::FilesMetadata,
            json!({"filename": "part.gcode"}),
        )
        .unwrap();
        let after = call(shim, Method::FilesGetDirectory, json!({"extended": true})).unwrap();
        assert_eq!(after["files"][0]["slicer"], json!("OrcaSlicer"));
        assert_eq!(after["files"][0]["layer_count"], json!(3));
        assert_eq!(
            after["files"][0]["filename"],
            json!("part.gcode"),
            "the listing's own fields stand"
        );
    }

    #[test]
    fn the_history_is_served_through_its_methods() {
        let rig = Rig::new("history");
        let shim = &rig.shim;
        // One finished print, recorded as the job layer reported it.
        let snap = |state: &'static str, kiseki: &str, total: f64| crate::view::JobSnapshot {
            filename: "part.gcode".into(),
            id: Some("j1".into()),
            state,
            kiseki_state: kiseki.into(),
            message: None,
            layer: None,
            total_duration: total,
            print_duration: total,
            filament_used: 0.0,
        };
        shim.history
            .update(Some(&snap("printing", "running", 0.0)), 1000.0, |_| None);
        shim.history
            .update(Some(&snap("complete", "done", 60.0)), 1060.0, |_| None);
        let list = call(shim, Method::HistoryList, json!({})).expect("answered");
        assert_eq!(list["count"], json!(1));
        let job = list["jobs"][0].clone();
        assert_eq!(job["filename"], json!("part.gcode"));
        assert_eq!(job["status"], json!("completed"));
        assert_eq!(job["total_duration"], json!(60.0));
        assert_eq!(
            job["exists"],
            json!(false),
            "the file is not in the store any more"
        );
        let uid = job["job_id"].as_str().expect("an id").to_string();
        let one = call(shim, Method::HistoryGetJob, json!({"uid": uid})).expect("answered");
        assert_eq!(one["job"]["job_id"], json!(uid));
        assert_eq!(
            call(shim, Method::HistoryGetJob, json!({"uid": "nope"}))
                .unwrap_err()
                .code,
            404
        );
        let totals = call(shim, Method::HistoryTotals, json!({})).expect("answered");
        assert_eq!(totals["job_totals"]["total_jobs"], json!(1));
        assert_eq!(totals["job_totals"]["total_time"], json!(60.0));
        assert_eq!(totals["auxiliary_totals"], json!([]));
        let reset = call(shim, Method::HistoryResetTotals, json!({})).expect("answered");
        assert_eq!(reset["last_totals"]["total_jobs"], json!(1));
        assert_eq!(
            call(shim, Method::HistoryTotals, json!({})).unwrap()["job_totals"]["total_jobs"],
            json!(0)
        );
        // Deleting needs a uid or `all`.
        assert_eq!(
            call(shim, Method::HistoryDeleteJob, json!({}))
                .unwrap_err()
                .code,
            400
        );
        let deleted = call(shim, Method::HistoryDeleteJob, json!({"uid": uid})).expect("answered");
        assert_eq!(deleted["deleted_jobs"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            call(shim, Method::HistoryList, json!({})).unwrap()["count"],
            json!(0)
        );
    }

    #[test]
    fn the_temperature_store_is_served_from_the_ring() {
        let shim = shim();
        assert_eq!(
            call(&shim, Method::TemperatureStore, json!({})).unwrap(),
            json!({}),
            "nothing has been sampled yet"
        );
        let mut view: crate::view::Objects = Default::default();
        view.insert(
            "heaters".into(),
            json!({
                "available_heaters": ["extruder"],
                "available_sensors": ["extruder"],
                "available_monitors": [],
            }),
        );
        view.insert(
            "extruder".into(),
            json!({"temperature": 205.0, "target": 210.0, "power": 0.5}),
        );
        shim.temps.sample(&view);
        let store = call(&shim, Method::TemperatureStore, json!({})).unwrap();
        assert_eq!(store["extruder"]["temperatures"], json!([205.0]));
        assert_eq!(store["extruder"]["targets"], json!([210.0]));
        assert_eq!(store["extruder"]["powers"], json!([0.5]));
        // `include_monitors` is accepted and changes nothing here.
        assert_eq!(
            call(
                &shim,
                Method::TemperatureStore,
                json!({"include_monitors": true})
            )
            .unwrap(),
            store
        );
    }

    /// The camera list through its four methods, with the list kept in
    /// the data directory.
    #[test]
    fn the_webcam_list_is_served_through_its_methods() {
        let rig = Rig::new("webcams");
        let shim = &rig.shim;
        assert_eq!(
            call(shim, Method::WebcamsList, json!({}))
                .unwrap()
                .get("webcams")
                .cloned(),
            Some(json!([]))
        );
        let added = call(
            shim,
            Method::WebcamsPostItem,
            json!({"name": "bed", "stream_url": "/webcam/?action=stream"}),
        )
        .expect("added");
        let uid = added["webcam"]["uid"].as_str().expect("a uid").to_string();
        let listed = call(shim, Method::WebcamsList, json!({})).unwrap();
        assert_eq!(listed["webcams"].as_array().map(Vec::len), Some(1));
        assert_eq!(listed["webcams"][0]["name"], json!("bed"));
        let one = call(shim, Method::WebcamsGetItem, json!({"uid": uid.clone()})).unwrap();
        assert_eq!(one["webcam"]["stream_url"], json!("/webcam/?action=stream"));
        assert_eq!(
            call(shim, Method::WebcamsGetItem, json!({"uid": "nope"}))
                .unwrap_err()
                .code,
            404
        );
        // The shim does not fetch a client's URL to test it.
        let e = call(shim, Method::WebcamsTest, json!({"uid": uid.clone()})).unwrap_err();
        assert_eq!(e.code, 400);
        assert!(e.message.contains("does not stream"), "{e}");
        let gone = call(shim, Method::WebcamsDeleteItem, json!({"uid": uid})).expect("deleted");
        assert_eq!(gone["webcam"]["name"], json!("bed"));
        assert_eq!(
            call(shim, Method::WebcamsList, json!({})).unwrap()["webcams"],
            json!([])
        );
    }

    /// A change to the list reaches every client.
    #[test]
    fn a_webcam_change_is_announced() {
        let rig = Rig::new("webcams-notify");
        let shim = &rig.shim;
        let client = shim.add_client();
        call(
            shim,
            Method::WebcamsPostItem,
            json!({"name": "bed", "stream_url": "/s"}),
        )
        .expect("added");
        let lines = client.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("notify_webcams_changed"), "{}", lines[0]);
        assert!(lines[0].contains("\"name\":\"bed\""), "{}", lines[0]);
    }

    /// The `config` root: the printer's config file and its includes,
    /// listed and downloadable, and nothing else.
    #[test]
    fn the_config_root_is_listed_read_only() {
        let rig = Rig::new("config-root");
        let shim = &rig.shim;
        let dir = rig.root.join("conf");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("printer.kdl"),
            "include \"common.kdl\"\naxes { }\n",
        )
        .unwrap();
        std::fs::write(dir.join("common.kdl"), "format-version 1\n").unwrap();
        std::fs::write(dir.join("other.kdl"), "not included\n").unwrap();
        shim.config_root
            .set_file(Some(&dir.join("printer.kdl").to_string_lossy()));
        let roots = call(shim, Method::FilesRoots, json!({})).unwrap();
        assert_eq!(roots[0]["name"], json!("gcodes"));
        assert_eq!(roots[1]["name"], json!("config"));
        assert_eq!(roots[1]["permissions"], json!("r"));
        let list = call(shim, Method::FilesList, json!({"root": "config"})).unwrap();
        let names: Vec<&str> = list
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        assert_eq!(names, vec!["printer.kdl", "common.kdl"]);
        assert_eq!(list[0]["permissions"], json!("r"));
        let dir_list = call(shim, Method::FilesGetDirectory, json!({"path": "config"})).unwrap();
        assert_eq!(dir_list["root_info"]["permissions"], json!("r"));
        assert_eq!(dir_list["files"][0]["filename"], json!("printer.kdl"));
        assert_eq!(dir_list["dirs"], json!([]));
        // Only what the listing holds can be read.
        assert!(shim.config_root.path_of("printer.kdl").is_ok());
        assert_eq!(
            shim.config_root.path_of("other.kdl").unwrap_err().code,
            404,
            "a file the config does not include"
        );
        // A delete of a config file is not a delete of a G-code file.
        let e = call(
            shim,
            Method::FilesDeleteFile,
            json!({"path": "config/printer.kdl"}),
        )
        .expect_err("refused");
        assert_eq!(e.code, 400);
        assert!(e.message.contains("not the G-code store"), "{e}");
    }

    /// `printer.gcode.help` is the macros plus the commands the shim
    /// translates, and nothing invented.
    #[test]
    fn the_gcode_help_lists_the_macros_and_the_translations() {
        let shim = shim();
        // Without a daemon it is unavailable, as every `printer.*` is.
        assert_eq!(
            call(&shim, Method::GcodeHelp, json!({})).unwrap_err().code,
            503
        );
        let help = crate::view::gcode_commands(&crate::view::ViewCtx {
            macros: vec![kiseki_api::MacroInfo {
                name: "LOAD_FILAMENT".into(),
                description: String::new(),
                visible: true,
                group: None,
                params: Vec::new(),
                plugin: None,
            }],
            ..Default::default()
        });
        assert_eq!(help["LOAD_FILAMENT"]["help"], json!("a Kiseki macro"));
        assert!(help.contains_key("CANCEL_PRINT"));
        assert!(
            !help.contains_key("G28"),
            "Kiseki's own G-code is in its guide, not invented here"
        );
    }

    #[test]
    fn the_shims_own_config_is_readable() {
        let shim = shim();
        let c = call(&shim, Method::ServerConfig, json!({})).unwrap();
        assert_eq!(c["config"]["server"]["port"], json!("7125"));
        assert_eq!(c["files"], json!([]));
    }
}
