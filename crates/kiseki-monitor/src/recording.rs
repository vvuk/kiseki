// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Recordings: the writer ([`Recorder`], gzip when the name ends in
//! `.gz`), the reader ([`open_recording`], [`read_recording`],
//! [`next_line`]) and the replay pacing ([`Pacer`]).

use crate::history::MAX_LINE;
use kiseki_telemetry::Record;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
pub fn next_line(r: &mut Box<dyn BufRead + Send>, line: &mut String) -> std::io::Result<bool> {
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

/// Gaps in a recording longer than this (s) are skipped on replay.
pub const MAX_GAP_S: f64 = 2.0;

/// Replay pacing: records at their recorded spacing (snapshot and event
/// `t_s`) divided by `speed` (0: as fast as possible); with `skip_gaps`, a
/// gap over [`MAX_GAP_S`] is skipped. A hello restarts it (a new stream).
#[derive(Debug)]
pub struct Pacer {
    speed: f64,
    skip_gaps: bool,
    start: std::time::Instant,
    t0: Option<f64>,
    last_t: Option<f64>,
}

impl Pacer {
    /// A pacer starting now.
    pub fn new(speed: f64, skip_gaps: bool) -> Self {
        Self {
            speed,
            skip_gaps,
            start: std::time::Instant::now(),
            t0: None,
            last_t: None,
        }
    }

    /// What to do before delivering `record`: the time to wait, and a
    /// skipped gap's start and length (s) to report. Pure bookkeeping:
    /// the caller sleeps.
    pub fn before(&mut self, record: &Record) -> (Duration, Option<(f64, f64)>) {
        let t = match record {
            Record::Snap(s) => Some(s.t_s),
            Record::Event(e) => Some(e.t_s),
            Record::LoadCell(r) => Some(r.t_s),
            Record::BacklogEnd => None,
            Record::Hello(_) => {
                self.t0 = None;
                self.last_t = None;
                self.start = std::time::Instant::now();
                None
            }
        };
        let (Some(t), true) = (t, self.speed > 0.0) else {
            return (Duration::ZERO, None);
        };
        let base = self.t0.get_or_insert(t);
        let mut skipped = None;
        // A gap in the recording (nothing connected, a trimmed stretch)
        // longer than MAX_GAP_S is skipped.
        if let Some(l) = self.last_t
            && self.skip_gaps
            && t - l > MAX_GAP_S
        {
            *base += t - l - 0.05;
            skipped = Some((l, t - l));
        }
        self.last_t = Some(t);
        let due = Duration::from_secs_f64(((t - *base) / self.speed).max(0.0));
        (due.saturating_sub(self.start.elapsed()), skipped)
    }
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
