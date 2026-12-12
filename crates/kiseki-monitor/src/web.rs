// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `--web` of the binary: [`crate::feed`] plus a static-file server and
//! the binary's own paths (`/ws`, `/history`) on one port, for the web UI.
//! Anything that is not the feed is a file from the static directory
//! (`index.html` for `/`; files under `/assets/` carry a content hash in
//! their name and are cached for a year, everything else is revalidated;
//! symbolic links inside the directory are followed: a local tool's own
//! build; served by `kiseki-httpd`), or, without one, a built-in page that
//! says how to build the web app. The daemon serves the feed itself and
//! does not use this module.

use crate::feed;
use crate::history::History;
use kiseki_httpd::{Request, static_file};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use crate::feed::{
    BACKLOG_CAP, BACKLOG_CAP_MAX, BACKLOG_EVERY_S, BACKLOG_FULL_S, CLIENT_QUEUE, Hub,
    MonitorStatus, PING_EVERY, RANGE_AUTO_MAX,
};
pub use kiseki_httpd::{WRITE_TIMEOUT, default_static_dir};

/// The feed's path as the daemon names it (alias of `/ws`).
pub const WS_ALIAS: &str = feed::WS_PATH;
/// The range path as the daemon names it (alias of `/history`).
pub const HISTORY_ALIAS: &str = feed::HISTORY_PATH;

/// Default listen address.
pub const DEFAULT_ADDR: &str = "127.0.0.1:8765";

/// The page served without a static directory (how to build the web app).
pub const PLACEHOLDER: &str = include_str!("../web/index.html");

/// Serve on `addr` until the process ends; returns the bound address.
pub fn serve(
    addr: &str,
    static_dir: Option<PathBuf>,
    history: Arc<Mutex<History>>,
    hub: Hub,
) -> std::io::Result<SocketAddr> {
    serve_with(addr, static_dir, history, hub, PING_EVERY)
}

/// [`serve`] with the ping interval given ([`PING_EVERY`] in
/// production; tests shorten it).
pub fn serve_with(
    addr: &str,
    static_dir: Option<PathBuf>,
    history: Arc<Mutex<History>>,
    hub: Hub,
    ping_every: Duration,
) -> std::io::Result<SocketAddr> {
    kiseki_httpd::serve(addr, "web", move |s| {
        handle(s, static_dir.as_deref(), &history, &hub, ping_every)
    })
}

fn handle(
    s: TcpStream,
    dir: Option<&Path>,
    history: &Mutex<History>,
    hub: &Hub,
    ping_every: Duration,
) -> std::io::Result<()> {
    let req = Request::peek(&s)?;
    let q = req.query();
    if req.path == "/ws" || req.path == WS_ALIAS {
        return feed::serve_websocket(s, &q, history, hub, ping_every);
    }
    if req.path == "/history" || req.path == HISTORY_ALIAS {
        return feed::serve_range(s, &req.method, &q, history);
    }
    static_file(s, &req.method, &req.path, dir, PLACEHOLDER)
}
