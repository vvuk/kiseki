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

use crate::db;
use crate::files;
use crate::jsonrpc::{Reply, RpcError};
use crate::routes::Method;
use crate::script;
use crate::shim::{Answer, ClientInfo, Ctx, Outcome, Shim};
use crate::subs::{Selection, Subscription};
use kiseki_api::{Call, FilesDeleteParams, JobStartParams, MacrosResult};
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
        // Stage 2 keeps a real temperature history.
        Method::TemperatureStore => Outcome::Done(Ok(json!({}))),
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
        Method::FilesRoots => Outcome::Done(Ok(json!([{
            "name": files::ROOT,
            "path": ctx.shim.files.dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            "permissions": "rw",
        }]))),
        Method::FilesMetadata | Method::FilesMetascan => Outcome::Done(metadata(ctx)),
        // Stage 2 extracts thumbnails from the G-code.
        Method::FilesThumbnails => Outcome::Done(Ok(json!([]))),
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
        Method::HistoryList => Outcome::Done(Ok(json!({"count": 0, "jobs": []}))),
        Method::HistoryTotals | Method::HistoryResetTotals => {
            Outcome::Done(Ok(json!({"job_totals": totals(), "auxiliary_totals": []})))
        }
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
        Method::WebcamsList => Outcome::Done(Ok(json!({"webcams": []}))),
        Method::DevicePowerDevices => Outcome::Done(Ok(json!({"devices": []}))),
        Method::MachineUpdateStatus => Outcome::Done(Ok(json!({
            "busy": false,
            "github_rate_limit": 0,
            "github_requests_remaining": 0,
            "github_limit_reset_time": 0,
            "version_info": {},
        }))),

        // ---------------------------------------------------- machine
        Method::MachineSystemInfo => Outcome::Done(Ok(system_info(ctx.shim))),
        Method::MachineProcStats => Outcome::Done(Ok(proc_stats(ctx.shim))),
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
    check_root(ctx.maybe_text("root").as_deref())?;
    // Read-only: a listing must not take the change the watcher has not
    // announced yet (review finding 7).
    let list = ctx.shim.files.read_dir()?;
    Ok(Value::Array(
        list.iter().map(files::Entry::to_value).collect(),
    ))
}

/// `server.files.get_directory`.
fn get_directory(ctx: &Ctx) -> Reply {
    let path = ctx.maybe_text("path").unwrap_or_else(|| files::ROOT.into());
    let trimmed = path.trim_matches('/');
    if trimmed != files::ROOT && !trimmed.is_empty() {
        return Err(RpcError::bad(format!(
            "this shim has one flat file root, {}: {path} is not in it",
            files::ROOT
        )));
    }
    let list = ctx.shim.files.read_dir()?;
    Ok(json!({
        "dirs": [],
        "files": list.iter().map(files::Entry::to_directory_value).collect::<Vec<Value>>(),
        // Placeholder: the shim does not read the file system's figures.
        "disk_usage": {"total": 0, "used": 0, "free": 0},
        "root_info": {"name": files::ROOT, "permissions": "rw"},
    }))
}

/// `server.files.metadata`: what the shim knows without reading the file
/// (stage 2 parses the G-code for the slicer's figures and thumbnails).
fn metadata(ctx: &Ctx) -> Reply {
    let name = files::name_in_root(&ctx.text("filename")?)?;
    let entry = ctx.shim.files.entry(&name)?;
    Ok(json!({
        "filename": entry.path,
        "size": entry.size,
        "modified": entry.modified,
        "thumbnails": [],
        "print_start_time": Value::Null,
        "job_id": Value::Null,
    }))
}

/// `server.files.delete_file` and `DELETE /server/files/<root>/<path>`.
fn delete_file(ctx: &Ctx) -> Outcome {
    let name = match ctx.text("path").and_then(|p| files::name_in_root(&p)) {
        Ok(n) => n,
        Err(e) => return Outcome::Done(Err(e)),
    };
    let item = name.clone();
    ctx.relay(
        Call::FilesDelete(FilesDeleteParams { name }),
        move |_| {
            json!({
                "item": {"path": item, "root": files::ROOT, "size": 0, "modified": 0, "permissions": "rw"},
                "action": "delete_file",
            })
        },
    )
}

/// The only root this shim serves.
fn check_root(root: Option<&str>) -> Result<(), RpcError> {
    match root {
        None => Ok(()),
        Some(r) if r == files::ROOT => Ok(()),
        Some(r) => Err(RpcError::bad(format!(
            "this shim has one file root, {}, not {r}",
            files::ROOT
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

/// Zeros for a history this shim does not keep yet.
fn totals() -> Value {
    json!({
        "total_jobs": 0,
        "total_time": 0.0,
        "total_print_time": 0.0,
        "total_filament_used": 0.0,
        "longest_job": 0.0,
        "longest_print": 0.0,
    })
}

/// The host's name.
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .unwrap_or_default()
}

/// `machine.system_info`: the little the shim can say for certain.
fn system_info(shim: &Arc<Shim>) -> Value {
    let stats = shim.system_stats();
    json!({
        "system_info": {
            "provider": "ks-moonraker",
            "cpu_info": {
                "cpu_count": std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
                "bits": "64bit",
                "processor": "",
                "cpu_desc": "",
                "serial_number": "",
                "hardware_desc": "",
                "model": "",
                "total_memory": stats.get("memavail").cloned().unwrap_or(json!(0)),
                "memory_units": "kB",
            },
            "sd_info": {},
            "distribution": {},
            "available_services": [],
            "instance_ids": {},
            "service_state": {},
            "virtualization": {},
            "python": {},
            "network": {},
            "canbus": {},
        },
    })
}

/// `machine.proc_stats`.
fn proc_stats(shim: &Arc<Shim>) -> Value {
    let stats = shim.system_stats();
    json!({
        "moonraker_stats": [{
            "time": shim.uptime(),
            "cpu_usage": 0.0,
            "memory": 0,
            "mem_units": "kB",
        }],
        "throttled_state": Value::Null,
        "cpu_temp": Value::Null,
        "network": {},
        "system_cpu_usage": {"cpu": stats.get("sysload").cloned().unwrap_or(json!(0.0))},
        "system_uptime": shim.uptime(),
        "websocket_connections": shim.clients().len(),
    })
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
    run_calls(ctx, script::calls(&text, motors_released))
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

/// `printer.gcode.help`: the config's macros, which is what a front end
/// can usefully offer (Kiseki's built-in commands are in its guide).
fn gcode_help(ctx: &Ctx) -> Outcome {
    if let Err(e) = ready(ctx) {
        return Outcome::Done(Err(e));
    }
    ctx.relay(Call::MacrosList, |v| {
        let mut out = Map::new();
        if let Ok(list) = serde_json::from_value::<MacrosResult>(v) {
            for m in list.macros {
                out.insert(
                    m.name,
                    json!(if m.description.is_empty() {
                        "a Kiseki macro".to_string()
                    } else {
                        m.description.clone()
                    }),
                );
            }
        }
        Value::Object(out)
    })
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
        assert!(
            stats["moonraker_stats"]
                .as_array()
                .is_some_and(|a| a.len() == 1)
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
        let e = call(&shim, Method::FilesList, json!({"root": "config"})).expect_err("one root");
        assert_eq!(e.code, 400);
        assert!(e.message.contains("one file root"), "{e}");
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

    #[test]
    fn the_shims_own_config_is_readable() {
        let shim = shim();
        let c = call(&shim, Method::ServerConfig, json!({})).unwrap();
        assert_eq!(c["config"]["server"]["port"], json!("7125"));
        assert_eq!(c["files"], json!([]));
    }
}
