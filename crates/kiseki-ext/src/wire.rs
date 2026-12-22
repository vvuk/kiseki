// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The connection: frames on a Unix stream socket. A thread reads them, so
//! that the end of the connection is noticed while the plugin works.
// A plugin's process is outside every clock of the daemon: real blocking.
#![allow(clippy::disallowed_methods)]

use kiseki_api::ext::{FRAME_HEADER, FrameKind, MAX_MESSAGE, frame_header, parse_frame_header};
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::{Pid, getpgrp, getpid};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TrySendError, sync_channel};
use std::time::Duration;

/// How long a plugin may still work once the daemon has closed the
/// connection; then its process is ended, so that one that is stuck does
/// not outlive a daemon that was killed.
const LINGER: Duration = Duration::from_secs(2);

/// A frame from the daemon larger than this is no frame.
const MAX_FROM_DAEMON: usize = 64 << 20;

/// Messages that may wait for the plugin to read them, as many as the daemon
/// keeps for it: one more, and the connection ends.
const UNREAD_MAX: usize = 4096;

pub(crate) enum Message {
    Text(String),
    Binary(Vec<u8>),
}

pub(crate) struct Wire {
    stream: UnixStream,
    messages: Receiver<Message>,
    closed: Arc<AtomicBool>,
    own_process: bool,
}

impl Wire {
    /// `own_process`: the connection is this process's reason to run.
    pub(crate) fn new(stream: UnixStream, own_process: bool) -> Result<Self> {
        let (tx, messages) = sync_channel(UNREAD_MAX);
        let closed = Arc::new(AtomicBool::new(false));
        let (mut r, end) = (stream.try_clone()?, closed.clone());
        std::thread::Builder::new()
            .name("kiseki-ext-read".into())
            .spawn(move || {
                while let Ok((kind, bytes)) = read_frame(&mut r) {
                    let m = match kind {
                        FrameKind::Text => {
                            Message::Text(String::from_utf8_lossy(&bytes).into_owned())
                        }
                        FrameKind::Binary => Message::Binary(bytes),
                    };
                    match tx.try_send(m) {
                        Ok(()) => {}
                        Err(TrySendError::Disconnected(_)) => return,
                        Err(TrySendError::Full(_)) => {
                            let _ = writeln!(
                                std::io::stderr(),
                                "kiseki-ext: {UNREAD_MAX} messages were not read; disconnecting"
                            );
                            // First: the daemon sees the end at once.
                            end.store(true, Ordering::SeqCst);
                            let _ = r.shutdown(std::net::Shutdown::Both);
                            break;
                        }
                    }
                }
                end.store(true, Ordering::SeqCst);
                drop(tx);
                if own_process {
                    std::thread::sleep(LINGER);
                    // Not `eprintln!`, which panics if nobody reads any more.
                    let _ = writeln!(
                        std::io::stderr(),
                        "kiseki-ext: still working after the daemon closed; exiting"
                    );
                    if leads() {
                        let _ = killpg(getpgrp(), Signal::SIGKILL);
                    }
                    std::process::exit(1);
                }
            })?;
        Ok(Self {
            stream,
            messages,
            closed,
            own_process,
        })
    }

    /// Send one message; may block while the daemon does not read.
    pub(crate) fn send(&self, kind: FrameKind, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_MESSAGE {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("a message of {} bytes (at most {MAX_MESSAGE})", bytes.len()),
            ));
        }
        let header = frame_header(kind, bytes.len()).ok_or(ErrorKind::InvalidInput)?;
        let mut frame = Vec::with_capacity(FRAME_HEADER + bytes.len());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(bytes);
        (&self.stream).write_all(&frame)
    }

    /// A message that has arrived.
    pub(crate) fn ready(&self) -> Option<Message> {
        self.messages.try_recv().ok()
    }

    /// The next message; `None`: the daemon has closed.
    pub(crate) fn wait(&self) -> Option<Message> {
        self.messages.recv().ok()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        let daemon_went = self.is_closed();
        // The reader holds the socket too: end it for both.
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        // The daemon went first. One that was killed cannot end what this
        // process started, and this process may exit before the reader does.
        if self.own_process && daemon_went && leads() {
            end_the_others();
        }
    }
}

/// Whether this process leads its process group, as the daemon starts it:
/// then the group is this process and what it started.
fn leads() -> bool {
    getpgrp() == getpid()
}

/// Kill the other processes of this process's group.
fn end_the_others() {
    let me = getpid();
    let Ok(all) = std::fs::read_dir("/proc") else {
        return;
    };
    for p in all.flatten() {
        let pid = p.file_name().to_str().and_then(|n| n.parse().ok());
        let Some(pid) = pid.map(Pid::from_raw).filter(|p| *p != me) else {
            continue;
        };
        // "pid (name) state ppid pgrp ...": the name may hold anything.
        let group = std::fs::read_to_string(p.path().join("stat"))
            .ok()
            .and_then(|s| {
                s.rsplit_once(')')?
                    .1
                    .split_whitespace()
                    .nth(2)?
                    .parse()
                    .ok()
            });
        if group == Some(me.as_raw()) {
            let _ = kill(pid, Signal::SIGKILL);
        }
    }
}

fn read_frame(r: &mut UnixStream) -> Result<(FrameKind, Vec<u8>)> {
    let mut header = [0; FRAME_HEADER];
    r.read_exact(&mut header)?;
    let (kind, len) = parse_frame_header(header)
        .filter(|(_, len)| *len <= MAX_FROM_DAEMON)
        .ok_or(ErrorKind::InvalidData)?;
    let mut bytes = vec![0; len];
    r.read_exact(&mut bytes)?;
    Ok((kind, bytes))
}
