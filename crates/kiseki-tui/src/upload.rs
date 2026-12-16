// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An upload from the Files panel: one `PUT /api/files/NAME` over the
//! daemon's TCP port, as `ks upload` sends it
//! (`kiseki_cli::client::upload_progress`), on a helper thread so the
//! screen, the keys and the stop never wait for it. The main thread polls
//! its progress (bytes handed to the socket, not bytes the daemon has:
//! the panel says "connecting" until the first tick, then "sending") and
//! its end. `stop` ends it at its next
//! chunk: before the last byte the daemon keeps nothing of it, after it
//! the daemon may keep the file ([`stopped_why`]). A stopped upload is
//! left to end on its thread; the panel takes a new one at once.
//!
//! The TCP port is not the session's Unix socket: a daemon started with
//! `--no-listen` cannot take an upload, and a port that needs an API
//! token (any address but loopback, or `--require-token`) needs
//! `ks-tui --token-file` (or `KISEKI_TOKEN`, or `--token`), else it
//! answers 401 (K-889; the remote use of the TUI is K-691).

use kiseki_api::UploadResult;
use kiseki_cli::client::Fail;
use kiseki_time::Clock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Where uploads go: the daemon's TCP address and the token or password.
/// The token is never drawn, logged or printed (its `Debug` says only
/// whether there is one).
#[derive(Clone, PartialEq, Eq)]
pub struct Port {
    /// `ADDR:PORT`.
    pub addr: String,
    /// The API token or password (`None`: `$KISEKI_TOKEN` if set).
    pub token: Option<String>,
}

impl std::fmt::Debug for Port {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Port")
            .field("addr", &self.addr)
            .field("token", &self.token.as_ref().map(|_| "(set)"))
            .finish()
    }
}

impl Default for Port {
    fn default() -> Port {
        Port {
            addr: kiseki_api::DEFAULT_ADDR.to_string(),
            token: None,
        }
    }
}

/// An upload under way.
pub struct Upload {
    /// The name on the daemon.
    pub name: String,
    /// The request's tag (its answer goes to `App::answer`).
    pub tag: u64,
    /// The daemon's TCP address it goes to.
    pub addr: String,
    /// Bytes handed to the socket and in all, from the first tick (once
    /// connected); `None` while connecting.
    progress: Arc<Mutex<Option<(u64, u64)>>>,
    stop: Arc<AtomicBool>,
    rx: Receiver<Result<UploadResult, String>>,
}

impl Upload {
    /// Start uploading `local` as `name` to `port`, on a helper thread
    /// timed on `clock`.
    pub fn start(
        clock: &Clock,
        port: &Port,
        local: &str,
        name: &str,
        tag: u64,
    ) -> Result<Upload, String> {
        if port.addr.is_empty() {
            return Err("no TCP address for uploads: start ks-tui with --http ADDR:PORT".into());
        }
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (p2, s2) = (progress.clone(), stop.clone());
        let addr = port.addr.clone();
        let (port, local, n2) = (port.clone(), home(local), name.to_string());
        clock
            .spawn_daemon("ks-tui-upload", move || {
                let mut sink = std::io::sink();
                let r = kiseki_cli::client::upload_progress(
                    &local,
                    Some(&n2),
                    &port.addr,
                    port.token.as_deref(),
                    &mut sink,
                    &mut |sent, total| {
                        if let Ok(mut p) = p2.lock() {
                            *p = Some((sent, total));
                        }
                        if s2.load(Ordering::SeqCst) {
                            return Err(Fail::failed(stopped_why(sent, total)));
                        }
                        Ok(())
                    },
                );
                let _ = tx.send(r.map_err(|e| why(&e.msg, &port.addr)));
            })
            .map_err(|e| format!("upload thread: {e}"))?;
        Ok(Upload {
            name: name.to_string(),
            tag,
            addr,
            progress,
            stop,
            rx,
        })
    }

    /// Tests: an upload whose thread never ends by itself: its result is
    /// what is sent on the sender, its progress what is set in the mutex.
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub(crate) fn stuck(
        name: &str,
        tag: u64,
    ) -> (
        Upload,
        std::sync::mpsc::Sender<Result<UploadResult, String>>,
        Arc<Mutex<Option<(u64, u64)>>>,
        Arc<AtomicBool>,
    ) {
        let (tx, rx) = channel();
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        (
            Upload {
                name: name.into(),
                tag,
                addr: "127.0.0.1:9".into(),
                progress: progress.clone(),
                stop: stop.clone(),
                rx,
            },
            tx,
            progress,
            stop,
        )
    }

    /// Bytes handed to the socket and in all (`None`: still connecting,
    /// nothing sent).
    pub fn progress(&self) -> Option<(u64, u64)> {
        self.progress.lock().ok().and_then(|p| *p)
    }

    /// Stop it at its next chunk.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Its result once it ended (`None`: still under way).
    pub fn poll(&self) -> Option<Result<UploadResult, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the upload thread ended".into())),
        }
    }
}

/// What a stop did, by the bytes handed to the socket when the stop was
/// seen: before the last one the daemon gets a short body and keeps
/// nothing; after it, the whole body may be in the kernel's buffers on
/// its way, and the daemon may keep the file (review finding 4).
pub fn stopped_why(sent: u64, total: u64) -> String {
    if sent < total {
        format!("stopped after {sent} of {total} bytes: the daemon keeps nothing of it")
    } else {
        "stopped after the whole file was sent: the daemon may keep the file \
         (the list is read again)"
            .into()
    }
}

/// An upload's failure in words, with what to do where it is the port or
/// its token.
pub fn why(msg: &str, addr: &str) -> String {
    let m = msg.to_string();
    if m.contains("unauthorized") || m.contains("401") || m.contains("token") {
        format!(
            "{m}: the daemon's TCP port ({addr}) needs an API token: start ks-tui with \
             --token-file FILE (or KISEKI_TOKEN, or --token) (K-889)"
        )
    } else {
        m
    }
}

/// `~/` at the start of a typed path is the home directory (as a shell
/// would read it); any other path is used as typed (relative to the
/// directory ks-tui was started in).
pub fn home(local: &str) -> String {
    match (local.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => std::path::Path::new(&h)
            .join(rest)
            .to_string_lossy()
            .into_owned(),
        _ => local.to_string(),
    }
}
