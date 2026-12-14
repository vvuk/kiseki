// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One table of endpoints, and Moonraker's rule that derives the JSON-RPC
//! name from the HTTP path. Pure: the table, the name rule, the query
//! string.
//!
//! The rule (`docs/moonraker-shim-proposal.md` section 3): strip the
//! leading `/` of the path and replace every `/` with `.`
//! (`/server/files/list` -> `server.files.list`). An endpoint whose verbs
//! carry different meanings ([`Route::verb_names`]) gets one name per
//! verb, the verb before the last segment (`/server/database/item` ->
//! `server.database.get_item`, `.post_item`, `.delete_item`).
//!
//! A `printer/*` endpoint that only **reads** takes `GET` and `POST`
//! under one name, as Klipper's own do; one that **changes** something
//! (`emergency_stop`, `restart`, `firmware_restart`, `gcode/script`,
//! `print/*`) takes `POST` only. Moonraker registers both verbs for all
//! of them, but it pairs that with an API key and `force_logins`, which
//! this shim has not got: a `GET` that moves the printer is a request any
//! web page can make with one `<img>` tag, with no `Origin` header and no
//! preflight (`docs/moonraker-shim-proposal.md` section 4). No front end
//! uses the `GET` form.
//!
//! `HEAD` is served wherever `GET` is, as Moonraker's Tornado does; the
//! reply helper leaves the body out.

use serde_json::{Map, Value, json};

/// Which transports an endpoint is served on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// HTTP and every socket transport.
    Both,
    /// Only a WebSocket (it needs a connection to speak to afterwards).
    SocketOnly,
    /// Only HTTP (a body or a stream the JSON-RPC form cannot carry).
    HttpOnly,
}

/// What a route does; the one dispatch point is
/// [`crate::methods::dispatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Method {
    ServerInfo,
    ServerConfig,
    ServerRestart,
    TemperatureStore,
    GcodeStore,
    ConnectionIdentify,
    WebsocketId,
    FilesList,
    FilesRoots,
    FilesMetadata,
    FilesMetascan,
    FilesThumbnails,
    FilesGetDirectory,
    FilesPostDirectory,
    FilesDeleteDirectory,
    FilesMove,
    FilesCopy,
    FilesZip,
    FilesDeleteFile,
    DatabaseList,
    DatabaseGetItem,
    DatabasePostItem,
    DatabaseDeleteItem,
    HistoryList,
    HistoryGetJob,
    HistoryDeleteJob,
    HistoryTotals,
    HistoryResetTotals,
    JobQueueStatus,
    AnnouncementsList,
    AnnouncementsFeeds,
    AnnouncementsUpdate,
    AnnouncementsDismiss,
    WebcamsList,
    WebcamsGetItem,
    WebcamsPostItem,
    WebcamsDeleteItem,
    WebcamsTest,
    MachineSystemInfo,
    MachineProcStats,
    MachineUpdateStatus,
    DevicePowerDevices,
    AccessInfo,
    PrinterInfo,
    EmergencyStop,
    PrinterRestart,
    FirmwareRestart,
    ObjectsList,
    ObjectsQuery,
    ObjectsSubscribe,
    QueryEndstops,
    GcodeScript,
    GcodeHelp,
    PrintStart,
    PrintPause,
    PrintResume,
    PrintCancel,
}

/// One endpoint.
#[derive(Debug, Clone, Copy)]
pub struct Route {
    /// The HTTP path.
    pub path: &'static str,
    /// The HTTP verbs it answers, each with what it does.
    pub verbs: &'static [(&'static str, Method)],
    /// Each verb has its own JSON-RPC name (`get_item`, `post_item`).
    pub verb_names: bool,
    /// Where it is served.
    pub serve: Where,
    /// It changes something on the printer, so it may not answer `GET`
    /// (written once, here in the table: `r_acts` sets it).
    pub acts: bool,
}

impl Route {
    /// The verbs it answers.
    pub fn verb_names_list(&self) -> Vec<&'static str> {
        self.verbs.iter().map(|(v, _)| *v).collect()
    }

    /// What it does for `verb`.
    pub fn method_of(&self, verb: &str) -> Option<Method> {
        self.verbs.iter().find(|(v, _)| *v == verb).map(|(_, m)| *m)
    }

    /// What it does for its first verb.
    pub fn method(&self) -> Method {
        self.verbs
            .first()
            .map(|(_, m)| *m)
            .unwrap_or(Method::ServerInfo)
    }
}

/// Every endpoint of this stage.
pub const ROUTES: &[Route] = &[
    r("/server/info", &[("GET", Method::ServerInfo)]),
    r("/server/config", &[("GET", Method::ServerConfig)]),
    r("/server/restart", &[("POST", Method::ServerRestart)]),
    r(
        "/server/temperature_store",
        &[("GET", Method::TemperatureStore)],
    ),
    r("/server/gcode_store", &[("GET", Method::GcodeStore)]),
    Route {
        path: "/server/connection/identify",
        verbs: &[("POST", Method::ConnectionIdentify)],
        verb_names: false,
        serve: Where::SocketOnly,
        acts: false,
    },
    Route {
        path: "/server/websocket/id",
        verbs: &[("GET", Method::WebsocketId)],
        verb_names: false,
        serve: Where::SocketOnly,
        acts: false,
    },
    r("/server/files/list", &[("GET", Method::FilesList)]),
    r("/server/files/roots", &[("GET", Method::FilesRoots)]),
    r("/server/files/metadata", &[("GET", Method::FilesMetadata)]),
    r("/server/files/metascan", &[("POST", Method::FilesMetascan)]),
    r(
        "/server/files/thumbnails",
        &[("GET", Method::FilesThumbnails)],
    ),
    // One path, three meanings: `server.files.get_directory`,
    // `.post_directory`, `.delete_directory`.
    Route {
        path: "/server/files/directory",
        verbs: &[
            ("GET", Method::FilesGetDirectory),
            ("POST", Method::FilesPostDirectory),
            ("DELETE", Method::FilesDeleteDirectory),
        ],
        verb_names: true,
        serve: Where::Both,
        acts: false,
    },
    r("/server/files/move", &[("POST", Method::FilesMove)]),
    r("/server/files/copy", &[("POST", Method::FilesCopy)]),
    r("/server/files/zip", &[("POST", Method::FilesZip)]),
    // Websocket-only in Moonraker too (the HTTP form is
    // `DELETE /server/files/<root>/<path>`).
    Route {
        path: "/server/files/delete_file",
        verbs: &[("DELETE", Method::FilesDeleteFile)],
        verb_names: false,
        serve: Where::SocketOnly,
        acts: false,
    },
    r("/server/database/list", &[("GET", Method::DatabaseList)]),
    Route {
        path: "/server/database/item",
        verbs: &[
            ("GET", Method::DatabaseGetItem),
            ("POST", Method::DatabasePostItem),
            ("DELETE", Method::DatabaseDeleteItem),
        ],
        verb_names: true,
        serve: Where::Both,
        acts: false,
    },
    r("/server/history/list", &[("GET", Method::HistoryList)]),
    // One path, two meanings: `server.history.get_job`, `.delete_job`.
    Route {
        path: "/server/history/job",
        verbs: &[
            ("GET", Method::HistoryGetJob),
            ("DELETE", Method::HistoryDeleteJob),
        ],
        verb_names: true,
        serve: Where::Both,
        acts: false,
    },
    r("/server/history/totals", &[("GET", Method::HistoryTotals)]),
    r(
        "/server/history/reset_totals",
        &[("POST", Method::HistoryResetTotals)],
    ),
    r(
        "/server/job_queue/status",
        &[("GET", Method::JobQueueStatus)],
    ),
    r(
        "/server/announcements/list",
        &[("GET", Method::AnnouncementsList)],
    ),
    r(
        "/server/announcements/feeds",
        &[("GET", Method::AnnouncementsFeeds)],
    ),
    r(
        "/server/announcements/update",
        &[("POST", Method::AnnouncementsUpdate)],
    ),
    r(
        "/server/announcements/dismiss",
        &[("POST", Method::AnnouncementsDismiss)],
    ),
    r("/server/webcams/list", &[("GET", Method::WebcamsList)]),
    // One path, three meanings, as the database's item has.
    Route {
        path: "/server/webcams/item",
        verbs: &[
            ("GET", Method::WebcamsGetItem),
            ("POST", Method::WebcamsPostItem),
            ("DELETE", Method::WebcamsDeleteItem),
        ],
        verb_names: true,
        serve: Where::Both,
        acts: false,
    },
    r("/server/webcams/test", &[("POST", Method::WebcamsTest)]),
    r(
        "/machine/system_info",
        &[("GET", Method::MachineSystemInfo)],
    ),
    r("/machine/proc_stats", &[("GET", Method::MachineProcStats)]),
    r(
        "/machine/update/status",
        &[("GET", Method::MachineUpdateStatus)],
    ),
    r(
        "/machine/device_power/devices",
        &[("GET", Method::DevicePowerDevices)],
    ),
    r("/access/info", &[("GET", Method::AccessInfo)]),
    r(
        "/printer/info",
        &[("GET", Method::PrinterInfo), ("POST", Method::PrinterInfo)],
    ),
    // The acting endpoints are POST only: see the module comment.
    r_acts(
        "/printer/emergency_stop",
        &[("POST", Method::EmergencyStop)],
    ),
    r_acts("/printer/restart", &[("POST", Method::PrinterRestart)]),
    r_acts(
        "/printer/firmware_restart",
        &[("POST", Method::FirmwareRestart)],
    ),
    r(
        "/printer/objects/list",
        &[("GET", Method::ObjectsList), ("POST", Method::ObjectsList)],
    ),
    r(
        "/printer/objects/query",
        &[
            ("GET", Method::ObjectsQuery),
            ("POST", Method::ObjectsQuery),
        ],
    ),
    Route {
        path: "/printer/objects/subscribe",
        verbs: &[
            ("GET", Method::ObjectsSubscribe),
            ("POST", Method::ObjectsSubscribe),
        ],
        verb_names: false,
        serve: Where::SocketOnly,
        acts: false,
    },
    r(
        "/printer/query_endstops/status",
        &[
            ("GET", Method::QueryEndstops),
            ("POST", Method::QueryEndstops),
        ],
    ),
    r_acts("/printer/gcode/script", &[("POST", Method::GcodeScript)]),
    r(
        "/printer/gcode/help",
        &[("GET", Method::GcodeHelp), ("POST", Method::GcodeHelp)],
    ),
    r_acts("/printer/print/start", &[("POST", Method::PrintStart)]),
    r_acts("/printer/print/pause", &[("POST", Method::PrintPause)]),
    r_acts("/printer/print/resume", &[("POST", Method::PrintResume)]),
    r_acts("/printer/print/cancel", &[("POST", Method::PrintCancel)]),
];

/// Does the route at `path` change anything on the printer? Read from
/// the table itself ([`Route::acts`]), so the property is written in one
/// place only: a new acting endpoint declares itself with `r_acts` where
/// it is declared, and cannot be forgotten in a second list.
pub fn acts(path: &str) -> bool {
    ROUTES.iter().any(|r| r.path == path && r.acts)
}

/// A route served everywhere, under one JSON-RPC name.
const fn r(path: &'static str, verbs: &'static [(&'static str, Method)]) -> Route {
    Route {
        path,
        verbs,
        verb_names: false,
        serve: Where::Both,
        acts: false,
    }
}

/// The same for an endpoint that **changes** something on the printer:
/// it may not answer `GET` (see the module comment), which a test
/// asserts over the whole table.
const fn r_acts(path: &'static str, verbs: &'static [(&'static str, Method)]) -> Route {
    Route {
        acts: true,
        ..r(path, verbs)
    }
}

/// The JSON-RPC name of `path` (and `verb`, for an endpoint whose verbs
/// each have their own name).
pub fn rpc_name(path: &str, verb: Option<&str>) -> String {
    let dotted = path.trim_start_matches('/').replace('/', ".");
    match verb {
        None => dotted,
        Some(v) => {
            let verb = v.to_ascii_lowercase();
            match dotted.rsplit_once('.') {
                Some((head, last)) => format!("{head}.{verb}_{last}"),
                None => format!("{verb}_{dotted}"),
            }
        }
    }
}

/// What one JSON-RPC name means.
#[derive(Debug, Clone, Copy)]
pub struct Found {
    /// The endpoint.
    pub route: &'static Route,
    /// The HTTP verb the name belongs to.
    pub verb: &'static str,
    /// What it does.
    pub method: Method,
}

/// Every JSON-RPC name of a route, with the verb and method each belongs
/// to.
pub fn names_of(route: &'static Route) -> Vec<(String, Found)> {
    if route.verb_names {
        route
            .verbs
            .iter()
            .map(|(verb, method)| {
                (
                    rpc_name(route.path, Some(verb)),
                    Found {
                        route,
                        verb,
                        method: *method,
                    },
                )
            })
            .collect()
    } else {
        let (verb, method) = route
            .verbs
            .first()
            .copied()
            .unwrap_or(("POST", route.method()));
        vec![(
            rpc_name(route.path, None),
            Found {
                route,
                verb,
                method,
            },
        )]
    }
}

/// What a JSON-RPC name means.
pub fn by_name(name: &str) -> Option<Found> {
    ROUTES.iter().find_map(|route| {
        names_of(route)
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, f)| f)
    })
}

/// The route an HTTP request means (`Err(Some(why))`: the path is a route
/// but not like that; `Err(None)`: no such path).
pub fn by_http(verb: &str, path: &str) -> Result<Found, Option<String>> {
    let Some(route) = ROUTES.iter().find(|r| r.path == path) else {
        return Err(None);
    };
    if route.serve == Where::SocketOnly {
        return Err(Some(format!(
            "{path} is only served over the WebSocket, as in Moonraker"
        )));
    }
    // `HEAD` is served wherever `GET` is (the reply leaves the body out).
    let wanted = if verb == "HEAD" { "GET" } else { verb };
    match route.verbs.iter().find(|(v, _)| *v == wanted) {
        Some((v, method)) => Ok(Found {
            route,
            verb: v,
            method: *method,
        }),
        None if acts(path) => Err(Some(format!(
            "{path} changes the printer: it takes {}, not {verb} \
             (a GET that acts is what a web page can forge)",
            route.verb_names_list().join(", ")
        ))),
        None => Err(Some(format!(
            "{path} takes {}, not {verb}",
            route.verb_names_list().join(", ")
        ))),
    }
}

/// Percent-decode a path or query value (`+` is a space in a query).
pub fn decode(s: &str, plus_is_space: bool) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b[i]);
                        i += 1;
                    }
                }
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encode everything but the unreserved characters.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Moonraker's query-string parameters, with its type hints: a name
/// ending in `:int`, `:float`, `:bool` or `:json` gives a value of that
/// type instead of a string. A name without `=` is `true` (a flag).
pub fn parse_query(query: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (raw_key, raw_value) = match part.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (part, None),
        };
        let key = decode(raw_key, true);
        let (key, hint) = match key.rsplit_once(':') {
            Some((k, h)) if matches!(h, "int" | "float" | "bool" | "json") => {
                (k.to_string(), Some(h.to_string()))
            }
            _ => (key, None),
        };
        let text = raw_value.map(|v| decode(v, true));
        let value = match (hint.as_deref(), text.as_deref()) {
            (_, None) => Value::Bool(true),
            (Some("int"), Some(t)) => t.parse::<i64>().map(Value::from).unwrap_or(Value::Null),
            (Some("float"), Some(t)) => t
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map_or(Value::Null, Value::Number),
            (Some("bool"), Some(t)) => Value::Bool(matches!(
                t.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )),
            (Some("json"), Some(t)) => serde_json::from_str(t).unwrap_or(Value::Null),
            (_, Some(t)) => Value::String(t.to_string()),
        };
        out.insert(key, value);
    }
    out
}

/// The query string of `/printer/objects/query` and `.../subscribe`:
/// `?toolhead=position,status&extruder` means
/// `{"objects":{"toolhead":["position","status"],"extruder":null}}`.
pub fn parse_objects_query(query: &str) -> Map<String, Value> {
    let mut objects = Map::new();
    let mut rest = Map::new();
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = match part.split_once('=') {
            Some((k, v)) => (decode(k, true), Some(decode(v, true))),
            None => (decode(part, true), None),
        };
        // `connection_id` and friends are not object names.
        if key == "connection_id" {
            rest.insert(key, value.map_or(Value::Null, Value::String));
            continue;
        }
        let fields = match value {
            None => Value::Null,
            Some(v) if v.is_empty() => Value::Null,
            Some(v) => Value::Array(
                v.split(',')
                    .filter(|f| !f.is_empty())
                    .map(|f| json!(f.trim()))
                    .collect(),
            ),
        };
        objects.insert(key, fields);
    }
    let mut out = rest;
    out.insert("objects".into(), Value::Object(objects));
    out
}

/// The parameters of an HTTP request: the query string, then the body
/// (a JSON object, or a form body), which wins.
pub fn http_params(path: &str, query: &str, body: &[u8]) -> Map<String, Value> {
    let mut params = if path.starts_with("/printer/objects/") {
        parse_objects_query(query)
    } else {
        parse_query(query)
    };
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return params;
    }
    if trimmed.starts_with('{')
        && let Ok(Value::Object(o)) = serde_json::from_str::<Value>(trimmed)
    {
        for (k, v) in o {
            params.insert(k, v);
        }
        return params;
    }
    for (k, v) in parse_query(trimmed) {
        params.insert(k, v);
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_rule_matches_moonrakers() {
        assert_eq!(rpc_name("/server/files/list", None), "server.files.list");
        assert_eq!(
            rpc_name("/server/database/item", Some("GET")),
            "server.database.get_item"
        );
        assert_eq!(
            rpc_name("/server/files/directory", Some("DELETE")),
            "server.files.delete_directory"
        );
        assert_eq!(
            rpc_name("/printer/objects/query", None),
            "printer.objects.query"
        );
        assert_eq!(
            rpc_name("/printer/query_endstops/status", None),
            "printer.query_endstops.status"
        );
    }

    #[test]
    fn every_route_is_reachable_by_its_name_and_the_names_are_unique() {
        let mut seen: Vec<String> = Vec::new();
        for route in ROUTES {
            for (name, found) in names_of(route) {
                assert!(!seen.contains(&name), "two routes named {name}");
                let again = by_name(&name).expect("looked up by name");
                assert_eq!(again.route.path, route.path, "{name}");
                assert_eq!(again.method, found.method, "{name}");
                seen.push(name);
            }
        }
        // The ones a front end needs first.
        for name in [
            "server.info",
            "server.connection.identify",
            "printer.objects.subscribe",
            "printer.gcode.script",
            "server.files.list",
            "server.database.post_item",
            "machine.update.status",
        ] {
            assert!(by_name(name).is_some(), "{name}");
        }
        assert!(by_name("server.files.nonsense").is_none());
    }

    #[test]
    fn http_lookup_follows_verbs_and_transports() {
        assert!(by_http("GET", "/server/info").is_ok());
        assert!(
            by_http("POST", "/server/info")
                .unwrap_err()
                .is_some_and(|m| m.contains("/server/info")),
            "a wrong verb names the path"
        );
        assert!(
            by_http("POST", "/printer/objects/subscribe")
                .unwrap_err()
                .is_some(),
            "socket-only over HTTP"
        );
        assert_eq!(by_http("GET", "/nope").err(), Some(None), "no such path");
        let found = by_http("DELETE", "/server/database/item").expect("delete an item");
        assert_eq!(
            rpc_name(found.route.path, Some(found.verb)),
            "server.database.delete_item"
        );
        assert_eq!(found.method, Method::DatabaseDeleteItem);
        assert_eq!(
            by_name("server.database.post_item").map(|f| f.method),
            Some(Method::DatabasePostItem),
            "each verb does its own thing"
        );
        assert_eq!(
            by_name("server.files.delete_directory").map(|f| f.method),
            Some(Method::FilesDeleteDirectory)
        );
    }

    #[test]
    fn an_acting_printer_route_is_post_only_and_a_read_takes_get() {
        // What a `<img src=...>`, a `<script src=...>` or a top-level
        // navigation can send: a GET with no preflight and no `Origin`.
        for path in [
            "/printer/emergency_stop",
            "/printer/restart",
            "/printer/firmware_restart",
            "/printer/gcode/script",
            "/printer/print/start",
            "/printer/print/pause",
            "/printer/print/resume",
            "/printer/print/cancel",
        ] {
            assert!(acts(path), "{path} changes something");
            let why = by_http("GET", path)
                .err()
                .flatten()
                .unwrap_or_else(|| panic!("{path} must not answer GET"));
            assert!(why.contains("POST"), "{path}: {why}");
            assert!(by_http("POST", path).is_ok(), "{path} takes POST");
        }
        // The reads keep both verbs, as Klipper's own endpoints do.
        for path in [
            "/printer/info",
            "/printer/objects/list",
            "/printer/objects/query",
            "/printer/query_endstops/status",
            "/printer/gcode/help",
        ] {
            assert!(!acts(path), "{path} only reads");
            assert!(by_http("GET", path).is_ok(), "{path} takes GET");
            assert!(by_http("POST", path).is_ok(), "{path} takes POST");
        }
        // No acting route answers GET, whatever else the table says.
        for route in ROUTES {
            assert!(
                !route.acts || !route.verbs.iter().any(|(v, _)| *v == "GET"),
                "{}: an acting route must not answer GET",
                route.path
            );
        }
        // And the other way round, so a new endpoint cannot slip in on
        // `GET` without someone deciding it only reads: every route that
        // answers `GET` is one of these, each of which was checked to
        // change nothing on the printer. Adding a `GET` route means
        // adding it here — and marking it `r_acts` instead if it acts.
        let reads: &[&str] = &[
            "/server/info",
            "/server/config",
            "/server/temperature_store",
            "/server/gcode_store",
            "/server/websocket/id",
            "/server/files/list",
            "/server/files/roots",
            "/server/files/metadata",
            "/server/files/thumbnails",
            "/server/files/directory",
            "/server/database/list",
            "/server/database/item",
            "/server/history/list",
            "/server/history/job",
            "/server/history/totals",
            "/server/job_queue/status",
            "/server/announcements/list",
            "/server/announcements/feeds",
            "/server/webcams/list",
            "/server/webcams/item",
            "/machine/system_info",
            "/machine/proc_stats",
            "/machine/update/status",
            "/machine/device_power/devices",
            "/access/info",
            "/printer/info",
            "/printer/objects/list",
            "/printer/objects/query",
            "/printer/objects/subscribe",
            "/printer/query_endstops/status",
            "/printer/gcode/help",
        ];
        let mut answers_get: Vec<&str> = ROUTES
            .iter()
            .filter(|r| r.verbs.iter().any(|(v, _)| *v == "GET"))
            .map(|r| r.path)
            .collect();
        answers_get.sort_unstable();
        let mut expected: Vec<&str> = reads.to_vec();
        expected.sort_unstable();
        assert_eq!(
            answers_get, expected,
            "a route answering GET that is not in the read set (or one that left it)"
        );
    }

    #[test]
    fn head_is_served_wherever_get_is() {
        let found = by_http("HEAD", "/server/info").expect("HEAD is served");
        assert_eq!(found.verb, "GET");
        assert_eq!(found.method, Method::ServerInfo);
        assert!(by_http("HEAD", "/printer/objects/query").is_ok());
        // Not where there is no GET at all.
        assert!(by_http("HEAD", "/printer/emergency_stop").is_err());
    }

    #[test]
    fn query_type_hints_and_flags() {
        let q =
            parse_query("count:int=20&include_monitors&x:bool=false&f:float=1.5&j:json=%5B1%5D");
        assert_eq!(q["count"], json!(20));
        assert_eq!(q["include_monitors"], json!(true));
        assert_eq!(q["x"], json!(false));
        assert_eq!(q["f"], json!(1.5));
        assert_eq!(q["j"], json!([1]));
        assert_eq!(parse_query("name=a+b%20c")["name"], json!("a b c"));
    }

    #[test]
    fn the_objects_query_syntax() {
        let q = parse_objects_query("toolhead=position,status&extruder&gcode_move=");
        assert_eq!(
            q["objects"],
            json!({"toolhead":["position","status"],"extruder":null,"gcode_move":null})
        );
    }

    #[test]
    fn the_body_wins_over_the_query_string() {
        let p = http_params(
            "/server/files/metadata",
            "filename=a.gcode",
            br#"{"filename":"b.gcode"}"#,
        );
        assert_eq!(p["filename"], json!("b.gcode"));
        let p = http_params("/printer/print/start", "", b"filename=c.gcode");
        assert_eq!(p["filename"], json!("c.gcode"));
        let p = http_params("/printer/objects/query", "toolhead", b"");
        assert_eq!(p["objects"], json!({"toolhead":null}));
    }

    #[test]
    fn percent_coding_round_trips_a_file_name() {
        let name = "a b&c#d.gcode";
        assert_eq!(decode(&encode(name), false), name);
        assert_eq!(decode("%2Ffoo", false), "/foo");
        assert_eq!(decode("100%", false), "100%", "a stray percent is kept");
    }
}
