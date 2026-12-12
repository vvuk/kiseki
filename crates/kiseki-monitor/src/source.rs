// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where records come from: the live tap (reconnecting) or a recording
//! (replayed at its own pace times a speed). Both deliver [`Msg`]s on one
//! channel, so the views see the same thing either way.

use crate::history::MAX_LINE;
pub use crate::recording::{MAX_GAP_S, Pacer, Recorder, next_line, open_recording, read_recording};
use kiseki_telemetry::Record;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// What the source tells the views.
// One message per record, consumed at once: no boxing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Msg {
    /// A record (and its line as received, shared with the history and the
    /// web clients).
    Record(Record, Arc<str>),
    /// Connection state for the status line.
    Status(String),
    /// A replay ended.
    End,
}

/// Where the tap is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A Unix socket.
    Unix(PathBuf),
    /// A TCP `host:port`.
    Tcp(String),
}

impl Target {
    /// `host:port` (contains a colon and no slash) is TCP, else a path.
    pub fn parse(s: &str) -> Self {
        if s.contains(':') && !s.contains('/') {
            Self::Tcp(s.into())
        } else {
            Self::Unix(s.into())
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unix(p) => write!(f, "{}", p.display()),
            Self::Tcp(a) => write!(f, "tcp {a}"),
        }
    }
}

/// Longest wait for a TCP connection (an unreachable host would otherwise
/// block for the operating system's timeout, and quitting waits for it).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

fn connect(t: &Target) -> std::io::Result<Box<dyn Read + Send>> {
    Ok(match t {
        Target::Unix(p) => {
            let s = UnixStream::connect(p)?;
            s.set_read_timeout(Some(Duration::from_millis(500)))?;
            Box::new(s)
        }
        Target::Tcp(a) => {
            use std::net::ToSocketAddrs;
            let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no address");
            let mut found = None;
            for addr in a.to_socket_addrs()? {
                match std::net::TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                    Ok(s) => {
                        found = Some(s);
                        break;
                    }
                    Err(e) => last = e,
                }
            }
            let s = found.ok_or(last)?;
            s.set_read_timeout(Some(Duration::from_millis(500)))?;
            Box::new(s)
        }
    })
}

/// Read the live tap on a thread until `stop`: reconnects every second
/// while the host is away. Every line received is recorded when `rec` is
/// set.
pub fn spawn_live(
    target: Target,
    tx: Sender<Msg>,
    rec: Option<Recorder>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tap-reader".into())
        .spawn(move || {
            let mut said_waiting = false;
            while !stop.load(Ordering::Relaxed) {
                let s = match connect(&target) {
                    Ok(s) => s,
                    Err(e) => {
                        if !said_waiting {
                            let _ = tx.send(Msg::Status(format!(
                                "waiting for the tap at {target} ({e})"
                            )));
                            said_waiting = true;
                        }
                        std::thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                };
                said_waiting = false;
                let _ = tx.send(Msg::Status(format!("connected to {target}")));
                let mut r = BufReader::new(s);
                let mut line = String::new();
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    // A line this long is not the tap's: hang up. Each read
                    // takes at most what is left of the limit, so `line`
                    // never grows past MAX_LINE + 1 bytes, whatever mix of
                    // timeouts and partial reads the stream gives.
                    if line.len() > MAX_LINE {
                        let _ = tx.send(Msg::Status("line too long from the tap".into()));
                        break;
                    }
                    let room = (MAX_LINE + 1 - line.len()) as u64;
                    match r.by_ref().take(room).read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) if line.ends_with('\n') => {
                            let l = line.trim_end();
                            if let Ok(rec_) = Record::from_line(l) {
                                if let Some(w) = &rec {
                                    w.line(l);
                                }
                                if tx.send(Msg::Record(rec_, l.into())).is_err() {
                                    return;
                                }
                            }
                            line.clear();
                        }
                        // The limit reached (checked above), or a timeout keeps
                        // the partial line for the next read.
                        Ok(_) => {}
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => break,
                    }
                }
                if let Some(w) = &rec {
                    w.flush();
                }
                let _ = tx.send(Msg::Status(format!("disconnected from {target}")));
            }
        })
}

/// Replay a recording on a thread: records paced by [`Pacer`] (snapshot
/// and event `t_s`; with `skip_gaps`, gaps over [`MAX_GAP_S`] are skipped
/// and reported in the status) divided by `speed` (0: as fast as
/// possible), then [`Msg::End`].
pub fn spawn_replay(
    path: PathBuf,
    speed: f64,
    skip_gaps: bool,
    tx: Sender<Msg>,
    rec: Option<Recorder>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let mut r = open_recording(&path)?;
    std::thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            let _ = tx.send(Msg::Status(format!(
                "replaying {} at {speed}x",
                path.display()
            )));
            let mut pacer = Pacer::new(speed, skip_gaps);
            let mut line = String::new();
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if !next_line(&mut r, &mut line).unwrap_or(false) {
                    break;
                }
                let l = line.trim_end();
                let Ok(record) = Record::from_line(l) else {
                    continue;
                };
                let (wait, skipped) = pacer.before(&record);
                if let Some((at, len)) = skipped {
                    let _ = tx.send(Msg::Status(format!(
                        "replay: skipped a {len:.1} s gap at t={at:.1} s (--no-skip plays it)"
                    )));
                }
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
                if let Some(w) = &rec {
                    w.line(l);
                }
                if tx.send(Msg::Record(record, l.into())).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::End);
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Audit finding 11, live tap: a stream with no newline is hung up on
    /// once it passes [`MAX_LINE`], even when it arrives across read
    /// timeouts (each of which keeps the partial line).
    #[test]
    fn live_tap_without_newlines_is_hung_up_on() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("kiseki-mon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tap.sock");
        let _ = std::fs::remove_file(&path);
        let l = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let half = vec![b'x'; MAX_LINE / 2 + 1];
            let _ = s.write_all(&half);
            // Longer than the reader's 500 ms read timeout.
            std::thread::sleep(Duration::from_millis(700));
            let _ = s.write_all(&half);
            let _ = s.write_all(&half);
            // Hold the connection open: only the limit may end it.
            std::thread::sleep(Duration::from_secs(2));
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let j = spawn_live(Target::Unix(path.clone()), tx, None, stop.clone()).unwrap();
        let mut too_long = false;
        for _ in 0..20 {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Msg::Status(s)) if s.contains("too long") => {
                    too_long = true;
                    break;
                }
                _ => {}
            }
        }
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        j.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(too_long, "the reader hung up on the overlong line");
    }
}
