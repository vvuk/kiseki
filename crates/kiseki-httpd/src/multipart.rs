// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A `multipart/form-data` body (the uploads of slicers and of Klipper web
//! front ends), read as a stream: a G-code file is far too big to hold in
//! memory, so each part's bytes are handed to a callback as they arrive
//! (the caller spools the file to disk).
//!
//! Pure apart from the reader it is given: no sockets, no files.

use std::io::Read;

/// What a part says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Part {
    /// The form field's name (`file`, `root`, `print`).
    pub name: String,
    /// The client's file name, when it sent one.
    pub filename: Option<String>,
}

/// What the parser reports.
#[derive(Debug)]
pub enum Event<'a> {
    /// A part begins.
    Start(&'a Part),
    /// Some of the current part's bytes.
    Data(&'a [u8]),
    /// The current part ended.
    End,
}

/// The boundary of a `multipart/form-data` content type.
pub fn boundary_of(content_type: &str) -> Option<String> {
    let lower = content_type.to_ascii_lowercase();
    if !lower.starts_with("multipart/form-data") {
        return None;
    }
    let at = lower.find("boundary=")? + "boundary=".len();
    let rest = content_type.get(at..)?.trim();
    let value = rest.split(';').next().unwrap_or("").trim();
    let value = value.trim_matches('"');
    (!value.is_empty()).then(|| value.to_string())
}

/// A failure reading the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The body is not what the boundary says.
    Malformed(String),
    /// Longer than the caller allows.
    TooLarge,
    /// Reading the stream, or the callback, failed.
    Io(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Malformed(m) => write!(f, "malformed multipart body: {m}"),
            Error::TooLarge => write!(f, "the upload is larger than the limit"),
            Error::Io(e) => write!(f, "reading the upload: {e}"),
        }
    }
}

/// Bytes read from the stream in one go.
const CHUNK: usize = 64 * 1024;
/// How far into the body the first boundary must appear. A well-formed
/// body starts with it; the preamble a client may put before it is
/// meaningless here. Without this bound a body that never holds the
/// boundary is buffered whole, up to the upload limit.
pub const MAX_PREAMBLE: usize = 8 * 1024;
/// Longest part headers (the blank line must come within this).
const MAX_PART_HEAD: usize = 16 * 1024;

/// Read `r` as a multipart body with `boundary`, reporting at most `max`
/// bytes in all. The callback sees every part in order; its error ends
/// the parse.
pub fn parse(
    r: &mut impl Read,
    boundary: &str,
    max: u64,
    mut on: impl FnMut(Event<'_>) -> std::io::Result<()>,
) -> Result<(), Error> {
    let delim = format!("\r\n--{boundary}").into_bytes();
    // The body starts with the first boundary, which has no leading
    // CRLF: the buffer starts with one, so every boundary looks the same.
    let mut buf: Vec<u8> = b"\r\n".to_vec();
    buf.reserve(CHUNK * 2);
    let mut total: u64 = 0;
    let mut done = false;

    // Exactly one read into the buffer. Never more than one per call: a
    // stream that has given everything it has would block until its read
    // timeout, while the client waits for the answer. The caller looks at
    // what it has and asks again.
    let mut read_once = |buf: &mut Vec<u8>, total: &mut u64, done: &mut bool| {
        if *done {
            return Ok(());
        }
        let mut chunk = [0u8; CHUNK];
        loop {
            match r.read(&mut chunk) {
                Ok(0) => *done = true,
                Ok(n) => {
                    *total += n as u64;
                    if *total > max {
                        return Err(Error::TooLarge);
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::Io(e.to_string())),
            }
            return Ok(());
        }
    };

    // Position of the first delimiter in `buf` at or after `from`. The
    // caller carries the cursor, so a delimiter that is not there yet is
    // never looked for twice in the same bytes: the whole scan is linear
    // in the body, not quadratic.
    let find_from = |buf: &[u8], delim: &[u8], from: usize| -> Option<usize> {
        if buf.len() < delim.len() || from > buf.len() - delim.len() {
            return None;
        }
        buf[from..]
            .windows(delim.len())
            .position(|w| w == delim)
            .map(|at| at + from)
    };
    let find = |buf: &[u8], delim: &[u8]| find_from(buf, delim, 0);
    // Where to carry on scanning after `n` bytes have been looked at: a
    // delimiter cut in half by a read must still be found.
    let carry_on = |n: usize, delim: &[u8]| n.saturating_sub(delim.len() - 1);

    loop {
        // Find the boundary that starts the next part, within
        // `MAX_PREAMBLE` bytes.
        let at = {
            let mut from = 0;
            loop {
                if let Some(at) = find_from(&buf, &delim, from) {
                    break at;
                }
                if done {
                    return Err(Error::Malformed("no boundary".into()));
                }
                if buf.len() > MAX_PREAMBLE {
                    return Err(Error::Malformed(format!(
                        "no boundary in the first {MAX_PREAMBLE} bytes"
                    )));
                }
                from = carry_on(buf.len(), &delim);
                read_once(&mut buf, &mut total, &mut done)?;
            }
        };
        buf.drain(..at + delim.len());
        // `--` after the boundary ends the body.
        while buf.len() < 2 && !done {
            read_once(&mut buf, &mut total, &mut done)?;
        }
        if buf.starts_with(b"--") {
            return Ok(());
        }
        if !buf.starts_with(b"\r\n") {
            return Err(Error::Malformed("boundary without a line end".into()));
        }
        buf.drain(..2);
        // The part's headers, up to the blank line.
        let head_end = {
            let mut from = 0;
            loop {
                if let Some(at) = find_from(&buf, b"\r\n\r\n", from) {
                    break at;
                }
                if done {
                    return Err(Error::Malformed("a part without headers".into()));
                }
                if buf.len() > MAX_PART_HEAD {
                    return Err(Error::Malformed("oversized part headers".into()));
                }
                from = carry_on(buf.len(), b"\r\n\r\n");
                read_once(&mut buf, &mut total, &mut done)?;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        buf.drain(..head_end + 4);
        let part = part_of(&head);
        on(Event::Start(&part)).map_err(|e| Error::Io(e.to_string()))?;
        // The part's body, up to the next delimiter. Everything but the
        // last `delim.len() - 1` bytes can be handed over at once: a
        // delimiter cut in half by a read must not be taken for data.
        loop {
            match find(&buf, &delim) {
                Some(at) => {
                    if at > 0 {
                        on(Event::Data(&buf[..at])).map_err(|e| Error::Io(e.to_string()))?;
                    }
                    buf.drain(..at);
                    break;
                }
                None => {
                    let keep = delim.len() - 1;
                    if buf.len() > keep {
                        let give = buf.len() - keep;
                        on(Event::Data(&buf[..give])).map_err(|e| Error::Io(e.to_string()))?;
                        buf.drain(..give);
                    }
                    if done {
                        return Err(Error::Malformed("a part without its end boundary".into()));
                    }
                    read_once(&mut buf, &mut total, &mut done)?;
                }
            }
        }
        on(Event::End).map_err(|e| Error::Io(e.to_string()))?;
    }
}

/// `name` and `filename` from a part's headers.
fn part_of(head: &str) -> Part {
    let mut part = Part::default();
    for line in head.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("content-disposition") {
            continue;
        }
        for item in params(value) {
            let Some((k, v)) = item.split_once('=') else {
                continue;
            };
            let v = unquote(v.trim());
            match k.trim().to_ascii_lowercase().as_str() {
                "name" => part.name = v,
                "filename" => part.filename = Some(v),
                _ => {}
            }
        }
    }
    part
}

/// The `;`-separated items of a header value; a `;` between quotes is part
/// of its item (`filename="a;b.gcode"`).
fn params(value: &str) -> Vec<&str> {
    let (mut out, mut start) = (Vec::new(), 0);
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in value.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&value[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&value[start..]);
    out
}

/// A parameter's value without its quotes, `\"` and `\\` unescaped.
fn unquote(v: &str) -> String {
    let Some(inner) = v.strip_prefix('"') else {
        return v.to_string();
    };
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&n @ ('"' | '\\')) if c == '\\' => {
                out.push(n);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_file_name_keeps_its_semicolon_and_quotes() {
        let name = |v: &str| {
            let p = part_of(&format!(
                "Content-Disposition: form-data; name=\"file\"; filename={v}"
            ));
            assert_eq!(p.name, "file");
            p.filename
        };
        assert_eq!(name(r#""a;b.gcode""#).as_deref(), Some("a;b.gcode"));
        assert_eq!(
            name(r#""a\"; x=\\.gcode""#).as_deref(),
            Some(r#"a"; x=\.gcode"#)
        );
        assert_eq!(name("plain.gcode").as_deref(), Some("plain.gcode"));
    }

    /// A reader that gives `n` bytes per read: every boundary lands in
    /// the middle of a read.
    struct Drip<'a> {
        data: &'a [u8],
        at: usize,
        n: usize,
    }

    impl Read for Drip<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let left = self.data.len() - self.at;
            let n = self.n.min(buf.len()).min(left);
            buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    fn body(boundary: &str, file: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        b.extend_from_slice(b"Content-Disposition: form-data; name=\"root\"\r\n\r\n");
        b.extend_from_slice(b"gcodes");
        b.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        b.extend_from_slice(
            b"Content-Disposition: form-data; name=\"file\"; filename=\"a b.gcode\"\r\n\
              Content-Type: application/octet-stream\r\n\r\n",
        );
        b.extend_from_slice(file);
        b.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        b.extend_from_slice(b"Content-Disposition: form-data; name=\"print\"\r\n\r\n");
        b.extend_from_slice(b"true");
        b.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        b
    }

    /// Parse and collect (part, bytes) pairs.
    fn collect(data: &[u8], boundary: &str, chunk: usize) -> Result<Vec<(Part, Vec<u8>)>, Error> {
        let mut out: Vec<(Part, Vec<u8>)> = Vec::new();
        let mut r = Drip {
            data,
            at: 0,
            n: chunk,
        };
        parse(&mut r, boundary, 1 << 20, |e| {
            match e {
                Event::Start(p) => out.push((p.clone(), Vec::new())),
                Event::Data(d) => {
                    if let Some(last) = out.last_mut() {
                        last.1.extend_from_slice(d);
                    }
                }
                Event::End => {}
            }
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn the_boundary_comes_from_the_content_type() {
        assert_eq!(
            boundary_of("multipart/form-data; boundary=----abc123"),
            Some("----abc123".into())
        );
        assert_eq!(
            boundary_of("Multipart/Form-Data; charset=utf-8; boundary=\"x y\""),
            Some("x y".into())
        );
        assert_eq!(boundary_of("application/json"), None);
        assert_eq!(boundary_of("multipart/form-data"), None);
    }

    #[test]
    fn every_part_arrives_whole_whatever_the_read_size() {
        let file: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let data = body("boundary42", &file);
        for chunk in [1, 3, 64, 4096, 1 << 20] {
            let parts = collect(&data, "boundary42", chunk).expect("parsed");
            assert_eq!(parts.len(), 3, "chunk {chunk}");
            assert_eq!(parts[0].0.name, "root");
            assert_eq!(parts[0].1, b"gcodes");
            assert_eq!(parts[1].0.name, "file");
            assert_eq!(parts[1].0.filename.as_deref(), Some("a b.gcode"));
            assert_eq!(parts[1].1, file, "chunk {chunk}: the file is intact");
            assert_eq!(parts[2].1, b"true");
        }
    }

    #[test]
    fn a_file_holding_something_like_the_boundary_survives() {
        let file = b"G1 X1\r\n--boundary4\r\nnot a boundary\r\nG1 X2".to_vec();
        let data = body("boundary42", &file);
        let parts = collect(&data, "boundary42", 7).expect("parsed");
        assert_eq!(parts[1].1, file);
    }

    #[test]
    fn a_truncated_body_and_an_oversized_one_are_refused() {
        let data = body("b", b"G1\r\n");
        let cut = &data[..data.len() - 10];
        assert!(matches!(collect(cut, "b", 16), Err(Error::Malformed(_))));
        let mut r = Drip {
            data: &data,
            at: 0,
            n: 16,
        };
        assert_eq!(parse(&mut r, "b", 8, |_| Ok(())), Err(Error::TooLarge));
        assert!(matches!(
            collect(b"no boundary here", "b", 4),
            Err(Error::Malformed(_))
        ));
    }

    /// Hands out `left` bytes of junk, counting what it gave.
    struct Junk {
        left: usize,
        given: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Read for Junk {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(self.left);
            if n == 0 {
                return Ok(0);
            }
            buf[..n].fill(b'x');
            self.left -= n;
            self.given.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
            Ok(n)
        }
    }

    /// A body whose boundary never comes is refused after a bounded read,
    /// not buffered whole (review finding 2: a 256 MiB upload limit meant
    /// 256 MiB resident and a quadratic rescan of every chunk).
    #[test]
    fn a_body_without_a_boundary_is_refused_after_a_bounded_read() {
        let given = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut r = Junk {
            left: 64 << 20,
            given: given.clone(),
        };
        let out = parse(&mut r, "----boundary", 256 << 20, |_| Ok(()));
        let read = given.load(std::sync::atomic::Ordering::SeqCst);
        assert!(
            matches!(out, Err(Error::Malformed(_))),
            "a body with no boundary is malformed: {out:?}"
        );
        // Bounded reading is also what makes the scan cheap: at most one
        // pass over `MAX_PREAMBLE + CHUNK` bytes, where the whole body
        // used to be rescanned after every 64 KiB read.
        assert!(
            read <= MAX_PREAMBLE + CHUNK,
            "the parser read {read} bytes looking for the first boundary"
        );
    }

    /// The same bound does not stop a legitimate body: a file far larger
    /// than the preamble bound goes through, and nothing of it is held.
    #[test]
    fn a_file_larger_than_the_preamble_bound_goes_through() {
        let file: Vec<u8> = (0..(MAX_PREAMBLE * 4) as u32)
            .map(|i| (i % 251) as u8)
            .collect();
        let data = body("b", &file);
        let parts = collect(&data, "b", CHUNK).expect("parsed");
        assert_eq!(parts[1].1, file);
    }

    #[test]
    fn an_empty_file_part_is_allowed() {
        let data = body("b", b"");
        let parts = collect(&data, "b", 5).expect("parsed");
        assert_eq!(parts[1].1, Vec::<u8>::new());
    }
}
