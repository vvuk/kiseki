// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where records come from: the live tap (reconnecting) or a recording
//! (replayed at its own pace times a speed). Both deliver [`Msg`]s on one
//! channel, so the views see the same thing either way.

use crate::history::MAX_LINE;
use kiseki_telemetry::Record;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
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

/// Writes the stream to a file, gzipped when the name ends in `.gz`.
#[derive(Clone)]
pub struct Recorder(Arc<Mutex<Box<dyn Write + Send>>>);

impl Recorder {
    /// Create (truncate) `path`.
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let f = std::io::BufWriter::new(std::fs::File::create(path)?);
        let w: Box<dyn Write + Send> = if path.extension().is_some_and(|e| e == "gz") {
            Box::new(flate2::write::GzEncoder::new(
                f,
                flate2::Compression::default(),
            ))
        } else {
            Box::new(f)
        };
        Ok(Self(Arc::new(Mutex::new(w))))
    }

    /// Append one line.
    pub fn line(&self, l: &str) {
        if let Ok(mut w) = self.0.lock() {
            let _ = w.write_all(l.as_bytes());
            let _ = w.write_all(b"\n");
        }
    }

    /// Flush and finish (a gzip trailer is written when the last clone
    /// drops).
    pub fn flush(&self) {
        if let Ok(mut w) = self.0.lock() {
            let _ = w.flush();
        }
    }
}

/// Open a recording (gzip detected by its magic bytes).
pub fn open_recording(path: &Path) -> std::io::Result<Box<dyn BufRead + Send>> {
    let mut f = std::fs::File::open(path)?;
    let mut magic = [0u8; 2];
    let n = f.read(&mut magic)?;
    let f = std::fs::File::open(path)?;
    Ok(if n == 2 && magic == [0x1f, 0x8b] {
        Box::new(BufReader::new(flate2::read::MultiGzDecoder::new(f)))
    } else {
        Box::new(BufReader::new(f))
    })
}

/// Every record of a recording (lines that do not parse are skipped).
pub fn read_recording(path: &Path) -> std::io::Result<Vec<Record>> {
    let r = open_recording(path)?;
    Ok(r.lines()
        .map_while(Result::ok)
        .filter_map(|l| Record::from_line(&l).ok())
        .collect())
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
                    // A line this long is not the tap's: hang up.
                    if line.len() > MAX_LINE {
                        let _ = tx.send(Msg::Status("line too long from the tap".into()));
                        break;
                    }
                    match r.read_line(&mut line) {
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
                        // A timeout keeps the partial line for the next read.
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

/// Gaps in a recording longer than this (s) are skipped on replay.
pub const MAX_GAP_S: f64 = 2.0;

/// Replay a recording on a thread: records at their recorded spacing
/// (snapshot and event `t_s`; with `skip_gaps`, gaps over [`MAX_GAP_S`] are
/// skipped and reported in the status) divided by `speed` (0: as fast as
/// possible), then [`Msg::End`].
pub fn spawn_replay(
    path: PathBuf,
    speed: f64,
    skip_gaps: bool,
    tx: Sender<Msg>,
    rec: Option<Recorder>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let r = open_recording(&path)?;
    std::thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            let _ = tx.send(Msg::Status(format!(
                "replaying {} at {speed}x",
                path.display()
            )));
            let mut start = std::time::Instant::now();
            let mut t0: Option<f64> = None;
            let mut last_t: Option<f64> = None;
            for l in r.lines().map_while(Result::ok) {
                if l.len() > MAX_LINE {
                    continue;
                }
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(record) = Record::from_line(&l) else {
                    continue;
                };
                let t = match &record {
                    Record::Snap(s) => Some(s.t_s),
                    Record::Event(e) => Some(e.t_s),
                    Record::BacklogEnd => None,
                    Record::Hello(_) => {
                        t0 = None;
                        last_t = None;
                        start = std::time::Instant::now();
                        None
                    }
                };
                if let (Some(t), true) = (t, speed > 0.0) {
                    let base = t0.get_or_insert(t);
                    // A gap in the recording (nothing connected, a trimmed
                    // stretch) longer than MAX_GAP_S is skipped.
                    if let Some(l) = last_t
                        && skip_gaps
                        && t - l > MAX_GAP_S
                    {
                        *base += t - l - 0.05;
                        let _ = tx.send(Msg::Status(format!(
                            "replay: skipped a {:.1} s gap at t={l:.1} s (--no-skip plays it)",
                            t - l
                        )));
                    }
                    last_t = Some(t);
                    let due = Duration::from_secs_f64(((t - *base) / speed).max(0.0));
                    let el = start.elapsed();
                    if due > el {
                        std::thread::sleep(due - el);
                    }
                }
                if let Some(w) = &rec {
                    w.line(&l);
                }
                if tx.send(Msg::Record(record, l.into())).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::End);
        })
}
