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

/// Every record of a recording (lines that do not parse, or are longer
/// than [`MAX_LINE`], are skipped).
pub fn read_recording(path: &Path) -> std::io::Result<Vec<Record>> {
    let mut r = open_recording(path)?;
    let mut out = Vec::new();
    let mut line = String::new();
    while next_line(&mut r, &mut line)? {
        if let Ok(rec_) = Record::from_line(line.trim_end()) {
            out.push(rec_);
        }
    }
    Ok(out)
}

/// Read a line into `line` (the newline kept). A line longer than
/// [`MAX_LINE`] bytes (without its newline) is bounded and then discarded,
/// so the next call starts on a line boundary (a skipped line reads back
/// as empty); so is a line that is not valid UTF-8 (one bad line does not
/// end a recording). An unterminated last line within the limit is
/// returned as is. `Ok(false)` at end of input. A recording read never
/// times out, so errors here are real (I/O) and end the recording.
fn next_line(r: &mut Box<dyn BufRead + Send>, line: &mut String) -> std::io::Result<bool> {
    // Read bytes, not a `String`: the cap can cut a multibyte character,
    // which `read_line` would report as an error for the whole read.
    let mut buf = std::mem::take(line).into_bytes();
    buf.clear();
    match r
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)?
    {
        0 => return Ok(false),
        // A whole line, or the last one cut by the end of input.
        _ if buf.ends_with(b"\n") || buf.len() <= MAX_LINE => {}
        _ => {
            // Overlong: drop the rest up to and including its newline, in
            // the reader's own buffer, so nothing after it is lost.
            buf.clear();
            *line = String::from_utf8(buf).unwrap_or_default();
            loop {
                let b = r.fill_buf()?;
                if b.is_empty() {
                    return Ok(true);
                }
                if let Some(i) = b.iter().position(|&c| c == b'\n') {
                    r.consume(i + 1);
                    return Ok(true);
                }
                let n = b.len();
                r.consume(n);
            }
        }
    }
    // Not UTF-8: skipped (reads back as empty, like an overlong line).
    *line = String::from_utf8(buf).unwrap_or_default();
    Ok(true)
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
    let mut r = open_recording(&path)?;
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
    use std::io::Cursor;

    /// Audit finding 11: a line with no newline is bounded (no unbounded
    /// `read_line`) and an overlong line is skipped without desyncing the
    /// next line.
    #[test]
    fn next_line_caps_and_skips_overlong_lines() {
        let mut data = Vec::new();
        data.extend_from_slice(b"first\n");
        data.extend(std::iter::repeat_n(b'x', MAX_LINE + 100));
        data.extend_from_slice(b"tail\n");
        data.extend_from_slice(b"last\n");
        let mut r: Box<dyn BufRead + Send> = Box::new(BufReader::new(Cursor::new(data)));
        let mut line = String::new();
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "first\n");
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "", "the overlong line is skipped, nothing kept");
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "last\n");
        assert!(!next_line(&mut r, &mut line).unwrap());
    }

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

    /// Review finding 1: an overlong line whose cap falls inside a
    /// multibyte character, and a line that is not UTF-8, are skipped; the
    /// lines around them and the rest of the recording are kept.
    #[test]
    fn next_line_skips_a_cut_character_and_invalid_utf8() {
        let mut data = Vec::new();
        data.extend_from_slice(b"first\n");
        data.extend(std::iter::repeat_n(b'x', MAX_LINE));
        data.extend_from_slice("\u{b0}C tail\n".as_bytes());
        data.extend_from_slice(b"bad \xff\xfe\n");
        data.extend_from_slice(b"last\n");
        let mut r: Box<dyn BufRead + Send> = Box::new(BufReader::new(Cursor::new(data)));
        let mut line = String::new();
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "first\n");
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "", "the overlong line is skipped");
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "", "the non-UTF-8 line is skipped");
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "last\n");
        assert!(!next_line(&mut r, &mut line).unwrap());

        // A whole recording with both kinds of bad line still reads.
        let end = Record::BacklogEnd.to_line();
        let mut data = Vec::new();
        data.extend_from_slice(format!("{end}\n").as_bytes());
        data.extend(std::iter::repeat_n(b'x', MAX_LINE));
        data.extend_from_slice("\u{b0}C tail\n".as_bytes());
        data.extend_from_slice(b"bad \xff\n");
        data.extend_from_slice(format!("{end}\n").as_bytes());
        let dir = std::env::temp_dir().join(format!("kiseki-mon-utf8-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("r.ndjson");
        std::fs::write(&p, &data).unwrap();
        let got = read_recording(&p);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.unwrap().len(), 2);
    }

    /// A line of exactly [`MAX_LINE`] is kept; the unterminated last line
    /// is returned (as `lines()` did before the cap).
    #[test]
    fn next_line_keeps_a_line_at_the_limit_and_an_unterminated_last_line() {
        let mut data = vec![b'y'; MAX_LINE];
        data.extend_from_slice(b"\nend");
        let mut r: Box<dyn BufRead + Send> = Box::new(BufReader::new(Cursor::new(data)));
        let mut line = String::new();
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line.len(), MAX_LINE + 1);
        assert!(next_line(&mut r, &mut line).unwrap());
        assert_eq!(line, "end");
        assert!(!next_line(&mut r, &mut line).unwrap());
    }
}
