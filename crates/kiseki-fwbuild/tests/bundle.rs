// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The zip reader of a firmware built on another machine
//! (`kiseki_fwbuild::bundle`, `docs/remote-fw-build-proposal.md` 5.2): the
//! two formats round trip, and every rule refuses the zip that breaks it.
//! The hostile zips are made with the `zip` writer and, where the writer
//! would not make them, by editing the bytes of its headers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_fwbuild::bundle::{self, Image, Images, Kind, Request, RequestDevice};
use std::io::Write as _;

const SOURCE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A board file and the key naming it.
fn board() -> (&'static str, Vec<u8>) {
    ("b.board.kdl", b"board text\n".to_vec())
}

fn request() -> Request {
    let (name, bytes) = board();
    let digest = bundle::hex_digest(&bytes);
    let key = format!(
        "kiseki saved image key 2\nsource {SOURCE}\nboard b\nboard-file {name} {} {digest}\n\
         device main\nbuild-hash 0x0000000000000001\noption board \"b\"\n",
        bytes.len()
    );
    Request {
        source: SOURCE.into(),
        release: "r1".into(),
        config: "printer.kdl".into(),
        devices: vec![RequestDevice {
            stem: "b-main-0000000000000001".into(),
            device: "main".into(),
            key,
        }],
        skipped: vec![("sim".into(), "a simulated board".into())],
        boards: [(format!("{digest}/{name}"), bytes)].into_iter().collect(),
    }
}

fn images() -> Images {
    Images {
        source: SOURCE.into(),
        release: "r2".into(),
        images: vec![Image {
            stem: "b-main-0000000000000001".into(),
            key: "kiseki saved image key 2\n".into(),
            elf: vec![7; 1000],
            uf2: Some(vec![9; 10]),
        }],
    }
}

/// A zip of `entries` in this order, each stored (or deflated), with the
/// names as given.
fn zip_of(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(if deflate {
        zip::CompressionMethod::Deflated
    } else {
        zip::CompressionMethod::Stored
    });
    for (n, d) in entries {
        w.start_file(*n, o).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// A request manifest naming nothing (the reader's rules come before the
/// format's).
const MANIFEST: &[u8] = b"kiseki build request 1\n";

/// Each local and central header of the entry `name`: `f(bytes, offset of
/// the header, central)`.
fn patch(z: &mut [u8], name: &str, f: impl Fn(&mut [u8], usize, bool)) {
    let u16_at = |z: &[u8], o: usize| usize::from(u16::from_le_bytes([z[o], z[o + 1]]));
    let mut hits = 0;
    for pos in 0..z.len().saturating_sub(46) {
        let (central, nlen_at, name_at) = match &z[pos..pos + 4] {
            b"PK\x03\x04" => (false, 26, 30),
            b"PK\x01\x02" => (true, 28, 46),
            _ => continue,
        };
        let n = u16_at(z, pos + nlen_at);
        if z.get(pos + name_at..pos + name_at + n) == Some(name.as_bytes()) {
            f(z, pos, central);
            hits += 1;
        }
    }
    assert_eq!(hits, 2, "{name}: a local and a central header");
}

/// Offsets of a field in a local / central header.
fn field(central: bool, local: usize, cen: usize) -> usize {
    if central { cen } else { local }
}

fn refused(z: &[u8], want: &str) {
    match bundle::read_bytes(z).and_then(|z| Request::parse(&z).map(|_| ())) {
        Ok(()) => panic!("taken; expected a refusal with `{want}`"),
        Err(e) => assert!(e.contains(want), "expected `{want}` in: {e}"),
    }
}

#[test]
fn both_formats_round_trip_and_are_known_by_their_manifest() {
    let r = request();
    let z = bundle::read_bytes(&r.to_zip().unwrap()).unwrap();
    assert_eq!(z.kind, Kind::Request);
    assert_eq!(z.entries[0].0, bundle::REQUEST_MANIFEST);
    assert_eq!(Request::parse(&z).unwrap(), r);
    let i = images();
    let z = bundle::read_bytes(&i.to_zip().unwrap()).unwrap();
    assert_eq!(z.kind, Kind::Images);
    assert_eq!(Images::parse(&z).unwrap(), i);
    // Each refuses the other's zip.
    assert!(
        Request::parse(&z)
            .unwrap_err()
            .contains("not a build request")
    );
    // The same inputs give the same bytes (fixed times and order).
    assert_eq!(r.to_zip().unwrap(), request().to_zip().unwrap());
}

#[test]
fn names_are_refused_by_rule() {
    for (name, want) in [
        ("../x", "`..` part"),
        ("requests/../../x", "`..` part"),
        ("./x", "`.` or `..` part"),
        ("/etc/passwd", "an absolute name"),
        ("a\\b", "a backslash"),
        ("a//b", "an empty"),
        ("a b", "only letters"),
        ("caf\u{e9}", "only letters"),
    ] {
        refused(
            &zip_of(&[(bundle::REQUEST_MANIFEST, MANIFEST), (name, b"x")], false),
            want,
        );
    }
    let long = "a".repeat(bundle::NAME_MAX + 1);
    refused(
        &zip_of(
            &[(bundle::REQUEST_MANIFEST, MANIFEST), (&long, b"x")],
            false,
        ),
        "more than 160",
    );
}

#[test]
fn duplicates_are_refused_also_ignoring_case() {
    refused(
        &zip_of(
            &[
                (bundle::REQUEST_MANIFEST, MANIFEST),
                ("requests/A.key", b"x"),
                ("requests/a.key", b"y"),
            ],
            false,
        ),
        "names equal ignoring case",
    );
    // An exact duplicate (the writer refuses one: made by renaming).
    let mut z = zip_of(
        &[
            (bundle::REQUEST_MANIFEST, MANIFEST),
            ("dup1", b"x"),
            ("dup2", b"y"),
        ],
        false,
    );
    patch(&mut z, "dup2", |z, o, c| {
        let at = o + field(c, 30, 46) + 3;
        z[at] = b'1';
    });
    refused(&z, "same name");
}

#[test]
fn only_regular_files_are_taken() {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    w.start_file(bundle::REQUEST_MANIFEST, o).unwrap();
    w.write_all(MANIFEST).unwrap();
    w.add_directory("boards", o).unwrap();
    refused(&w.finish().unwrap().into_inner(), "a directory entry");
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(bundle::REQUEST_MANIFEST, o).unwrap();
    w.write_all(MANIFEST).unwrap();
    w.add_symlink("link", "/etc/passwd", o).unwrap();
    refused(&w.finish().unwrap().into_inner(), "a symbolic link");
    // A directory entry by its mode, with a name without the slash.
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(bundle::REQUEST_MANIFEST, o).unwrap();
    w.write_all(MANIFEST).unwrap();
    w.start_file("fifo", o.unix_permissions(0o010_644)).unwrap();
    let mut z = w.finish().unwrap().into_inner();
    // The writer keeps the permission bits only: the type set by hand in
    // the central header's external attributes (upper 16 bits).
    patch(&mut z, "fifo", |z, o, c| {
        if c {
            z[o + 40..o + 42].copy_from_slice(&0o010_644u16.to_le_bytes());
        }
    });
    refused(&z, "not a regular file");
}

#[test]
fn encrypted_and_unknown_methods_are_refused() {
    let mut z = zip_of(
        &[(bundle::REQUEST_MANIFEST, MANIFEST), ("x", b"data")],
        false,
    );
    patch(&mut z, "x", |z, o, c| z[o + field(c, 6, 8)] |= 1);
    refused(&z, "encrypted");
    let mut z = zip_of(
        &[(bundle::REQUEST_MANIFEST, MANIFEST), ("x", b"data")],
        false,
    );
    // 12: bzip2.
    patch(&mut z, "x", |z, o, c| {
        z[o + field(c, 8, 10)..o + field(c, 8, 10) + 2].copy_from_slice(&12u16.to_le_bytes());
    });
    refused(&z, "compression method");
}

#[test]
fn sizes_are_counted_while_reading_not_taken_from_the_header() {
    // Deflated: 300 KiB of zeros whose headers say 10 bytes.
    let big = vec![0u8; 300 * 1024];
    let mut z = zip_of(&[(bundle::REQUEST_MANIFEST, MANIFEST), ("x", &big)], true);
    patch(&mut z, "x", |z, o, c| {
        let at = o + field(c, 22, 24);
        z[at..at + 4].copy_from_slice(&10u32.to_le_bytes());
    });
    let e = bundle::read_bytes(&z).unwrap_err();
    assert!(e.contains("entry `x`"), "{e}");
    assert!(
        e.contains("more than 256 KiB when read")
            || e.contains("bytes read, its header says 10")
            || e.contains("larger than its declared uncompressed size"),
        "{e}"
    );
    // Stored, 100 bytes whose headers say 10.
    let mut z = zip_of(
        &[(bundle::REQUEST_MANIFEST, MANIFEST), ("x", &[1u8; 100])],
        false,
    );
    patch(&mut z, "x", |z, o, c| {
        let at = o + field(c, 22, 24);
        z[at..at + 4].copy_from_slice(&10u32.to_le_bytes());
    });
    assert!(bundle::read_bytes(&z).unwrap_err().contains("entry `x`"));
    // A header that says too much is refused before reading.
    refused(
        &zip_of(&[(bundle::REQUEST_MANIFEST, MANIFEST), ("x", &big)], true),
        "its header says 307200 bytes",
    );
    // All entries together: 40 of 250 KiB is more than 8 MiB.
    let part = vec![0u8; 250 * 1024];
    let names: Vec<String> = (0..40).map(|i| format!("p{i}")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![(bundle::REQUEST_MANIFEST, MANIFEST)];
    entries.extend(names.iter().map(|n| (n.as_str(), part.as_slice())));
    refused(&zip_of(&entries, true), "more than 8 MiB");
    // The images zip's own limit for one entry: 16 MiB.
    let huge = vec![0u8; 17 * 1024 * 1024];
    let e = bundle::read_bytes(&zip_of(
        &[
            (bundle::IMAGES_MANIFEST, b"kiseki images 1\n"),
            ("x.elf", &huge),
        ],
        true,
    ))
    .unwrap_err();
    assert!(e.contains("more than 16384 KiB"), "{e}");
}

#[test]
fn the_file_and_the_entry_count_are_bounded() {
    let names: Vec<String> = (0..128).map(|i| format!("e{i}")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![(bundle::REQUEST_MANIFEST, MANIFEST)];
    entries.extend(names.iter().map(|n| (n.as_str(), &b"x"[..])));
    refused(&zip_of(&entries, false), "129 entries, more than 128");
    // 21 stored entries of 200 KiB: a file over 4 MiB (each entry and the
    // total within their limits).
    let part: Vec<u8> = (0..200 * 1024u32).map(|i| (i * 7919 % 251) as u8).collect();
    let names: Vec<String> = (0..21).map(|i| format!("p{i}")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![(bundle::REQUEST_MANIFEST, MANIFEST)];
    entries.extend(names.iter().map(|n| (n.as_str(), part.as_slice())));
    refused(&zip_of(&entries, false), "more than 4 MiB");
}

#[test]
fn the_manifest_says_what_it_is() {
    let e = bundle::read_bytes(&zip_of(&[("README", b"hi")], false)).unwrap_err();
    assert!(
        e.contains("not a Kiseki zip: its first entry is `README`"),
        "{e}"
    );
    // The manifest second is no manifest.
    let e = bundle::read_bytes(&zip_of(
        &[("a", b"x"), (bundle::REQUEST_MANIFEST, MANIFEST)],
        false,
    ))
    .unwrap_err();
    assert!(e.contains("its first entry is `a`"), "{e}");
    refused(
        &zip_of(
            &[(bundle::REQUEST_MANIFEST, b"kiseki build request 2\n")],
            false,
        ),
        "request zip format 2; this one reads format 1",
    );
    refused(
        &zip_of(&[(bundle::REQUEST_MANIFEST, b"hello\n")], false),
        "does not start with `kiseki build request 1`",
    );
    assert!(
        bundle::read_bytes(b"not a zip")
            .unwrap_err()
            .contains("not a readable zip")
    );
}

#[test]
fn every_entry_is_one_the_manifest_names() {
    let good = request().to_zip().unwrap();
    let z = bundle::read_bytes(&good).unwrap();
    // An entry more.
    let mut entries: Vec<(&str, &[u8])> = z
        .entries
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    entries.push(("requests/other.key", b"x"));
    refused(
        &zip_of(&entries, false),
        "entry requests/other.key is not named",
    );
    // A named entry missing.
    let without: Vec<(&str, &[u8])> = entries
        .iter()
        .copied()
        .filter(|(n, _)| !n.starts_with("boards/") && *n != "requests/other.key")
        .collect();
    refused(
        &zip_of(&without, false),
        "which requests/b-main-0000000000000001.key names",
    );
    // A board file that is not the one its key names.
    let tampered: Vec<(&str, &[u8])> = entries
        .iter()
        .copied()
        .filter(|(n, _)| *n != "requests/other.key")
        .map(|(n, b)| {
            if n.starts_with("boards/") {
                (n, &b"board text!\n"[..])
            } else {
                (n, b)
            }
        })
        .collect();
    refused(&zip_of(&tampered, false), "is not the board file");
}

#[test]
fn a_cut_short_zip_is_refused_whole() {
    let good = images().to_zip().unwrap();
    for len in [good.len() / 2, good.len() - 1, 30] {
        assert!(
            bundle::read_bytes(&good[..len]).is_err(),
            "{len} of {}",
            good.len()
        );
    }
    // A flipped byte in the stored data: the CRC.
    let mut z = zip_of(
        &[(bundle::REQUEST_MANIFEST, MANIFEST), ("x", b"data")],
        false,
    );
    let at = z.windows(4).position(|w| w == b"data").unwrap();
    z[at] = b'D';
    let e = bundle::read_bytes(&z).unwrap_err();
    assert!(e.contains("entry `x`: damaged"), "{e}");
}

/// CRC-32 (IEEE) of `d`, for the zips made by hand.
fn crc32(d: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in d {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// One stored entry of a zip made by hand, its local header and central
/// record allowed to disagree.
#[derive(Clone)]
struct Raw {
    local_name: Vec<u8>,
    name: Vec<u8>,
    local_method: u16,
    data: Vec<u8>,
    local_size: u32,
    /// The central record points at this earlier entry's local header
    /// (and no local header of its own is written).
    shares: Option<usize>,
}

fn raw(name: &str, data: &[u8]) -> Raw {
    Raw {
        local_name: name.into(),
        name: name.into(),
        local_method: 0,
        data: data.to_vec(),
        local_size: data.len() as u32,
        shares: None,
    }
}

/// The zip of `entries` (stored), with `before` ahead of it and `after`
/// behind its end record.
fn raw_zip(before: &[u8], entries: &[Raw], after: &[u8]) -> Vec<u8> {
    let mut out = before.to_vec();
    let mut offsets = Vec::new();
    for e in entries {
        offsets.push(out.len() as u32);
        if e.shares.is_some() {
            continue;
        }
        out.extend(b"PK\x03\x04");
        out.extend(20u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(e.local_method.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(crc32(&e.data).to_le_bytes());
        out.extend((e.data.len() as u32).to_le_bytes());
        out.extend(e.local_size.to_le_bytes());
        out.extend((e.local_name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(&e.local_name);
        out.extend(&e.data);
    }
    let cd_start = out.len() as u32;
    for (i, e) in entries.iter().enumerate() {
        out.extend(b"PK\x01\x02");
        out.extend((3u16 << 8 | 20).to_le_bytes());
        out.extend(20u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(crc32(&e.data).to_le_bytes());
        out.extend((e.data.len() as u32).to_le_bytes());
        out.extend((e.data.len() as u32).to_le_bytes());
        out.extend((e.name.len() as u16).to_le_bytes());
        out.extend([0u8; 8]);
        out.extend((0o100_644u32 << 16).to_le_bytes());
        out.extend(offsets[e.shares.unwrap_or(i)].to_le_bytes());
        out.extend(&e.name);
    }
    let cd_size = out.len() as u32 - cd_start;
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]);
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend(cd_size.to_le_bytes());
    out.extend(cd_start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(after);
    out
}

const IMAGE_STEM: &str = "a-b-0000000000000001";

fn raw_images() -> Vec<Raw> {
    let m = format!("kiseki images 1\nsource {SOURCE}\nrelease r\nimage {IMAGE_STEM}\n");
    vec![
        raw(bundle::IMAGES_MANIFEST, m.as_bytes()),
        raw(&format!("{IMAGE_STEM}.elf"), b"ELF..."),
        raw(&format!("{IMAGE_STEM}.key"), b"key"),
    ]
}

/// The end of a zip64 archive whose central directory of `cd_size` bytes
/// at `cd_at` holds `n` records, its zip64 end record at `at`.
fn zip64_end(at: u64, n: u64, cd_size: u64, cd_at: u64) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(b"PK\x06\x06");
    out.extend(44u64.to_le_bytes());
    out.extend(45u16.to_le_bytes());
    out.extend(45u16.to_le_bytes());
    out.extend([0u8; 8]);
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend(cd_size.to_le_bytes());
    out.extend(cd_at.to_le_bytes());
    out.extend(b"PK\x06\x07");
    out.extend(0u32.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]);
    out.extend([0xff; 4]);
    out.extend([0xff; 8]);
    out.extend(0u16.to_le_bytes());
    out
}

/// The process's peak resident memory, in bytes (Linux).
fn peak_rss() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: u64 = s
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))?
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kb * 1024)
}

/// A sparse file of `len` bytes: `head` at 0, `tail` at its end.
fn sparse(path: &std::path::Path, len: u64, head: &[u8], tail: &[u8]) {
    use std::io::{Seek as _, SeekFrom};
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(head).unwrap();
    f.set_len(len).unwrap();
    f.seek(SeekFrom::Start(len - tail.len() as u64)).unwrap();
    f.write_all(tail).unwrap();
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-bundle-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// K-786 review finding 1: the end record is read first, so a file whose
/// end record claims millions of entries (or a central directory larger
/// than its count allows, or a file larger than its kind takes) is refused
/// before the file is read into memory or the `zip` crate parses
/// anything: peak memory stays far below the file's size.
#[test]
fn a_hostile_end_record_is_refused_before_the_file_is_read() {
    // In memory: a tiny zip64 end claiming 2.6 million entries.
    let n = 2_600_000u64;
    let e = bundle::read_bytes(&zip64_end(0, n, n * 60, 0)).unwrap_err();
    assert!(e.contains("2600000 entries, more than 128"), "{e}");
    // 65535 entries by the plain end record.
    let mut z = raw_zip(&[], &raw_images(), &[]);
    let at = z.len() - 22;
    z[at + 8..at + 12].copy_from_slice(&[0xfe, 0xff, 0xfe, 0xff]);
    let e = bundle::read_bytes(&z).unwrap_err();
    assert!(e.contains("65534 entries, more than 128"), "{e}");
    // Three entries in a central directory of 1 MiB.
    let mut z = raw_zip(&[], &raw_images(), &[]);
    z[at + 12..at + 16].copy_from_slice(&(1u32 << 20).to_le_bytes());
    let e = bundle::read_bytes(&z).unwrap_err();
    assert!(e.contains("its central directory is 1048576 bytes"), "{e}");
    // A 127 MiB file (sparse) whose zip64 end claims 2.6 million records
    // filling it: refused from its last 98 bytes.
    let dir = scratch("hostile");
    let len = 127 * 1024 * 1024;
    let head = raw_zip(&[], &raw_images()[..1], &[]);
    let tail_at = len - 98;
    let tail = zip64_end(tail_at, n, tail_at - 100, 100);
    let p = dir.join("many.zip");
    sparse(&p, len, &head[..100], &tail);
    let before = peak_rss();
    let e = bundle::read(&p).unwrap_err();
    assert!(e.contains("2600000 entries, more than 128"), "{e}");
    if let (Some(b), Some(a)) = (before, peak_rss()) {
        assert!(a - b < 8 << 20, "peak memory grew by {} bytes", a - b);
    }
    // A request zip of 5 MiB (its second entry a hole): refused by the
    // request's 4 MiB before it is read.
    let big = 5 * 1024 * 1024usize;
    let mut entries = vec![raw(bundle::REQUEST_MANIFEST, MANIFEST)];
    let mut x = raw("x", &[]);
    x.data = vec![0; big];
    x.local_size = big as u32;
    entries.push(x);
    let z = raw_zip(&[], &entries, &[]);
    let data_at = z.windows(5).position(|w| w == b"PK\x03\x04\x14").unwrap();
    let second = data_at
        + 1
        + z[data_at + 1..]
            .windows(4)
            .position(|w| w == b"PK\x03\x04")
            .unwrap();
    let data_start = second + 30 + 1;
    let cd_at = data_start + big;
    let p = dir.join("big-request.zip");
    sparse(&p, z.len() as u64, &z[..data_start], &z[cd_at..]);
    let before = peak_rss();
    let e = bundle::read(&p).unwrap_err();
    assert!(
        e.contains("refused build request zip (the file is") && e.contains("more than 4 MiB"),
        "{e}"
    );
    if let (Some(b), Some(a)) = (before, peak_rss()) {
        assert!(a - b < 2 << 20, "peak memory grew by {} bytes", a - b);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// K-786 review finding 7: the local headers must agree with the central
/// directory, follow one another with nothing between or shared, and the
/// zip must have nothing before or after it.
#[test]
fn local_headers_agree_and_nothing_surrounds_the_entries() {
    assert!(bundle::read_bytes(&raw_zip(&[], &raw_images(), &[])).is_ok());
    let refused_raw = |z: &[u8], want: &str| {
        let e = bundle::read_bytes(z).unwrap_err();
        assert!(e.contains(want), "expected `{want}` in: {e}");
    };
    let differ = "its local header and its central record differ";
    let mut es = raw_images();
    es[1].local_name = b"../../../etc/evil".to_vec();
    // The names differ in length, so the next header is out of place too:
    // either refusal is right; the first entry that breaks a rule names it.
    let e = bundle::read_bytes(&raw_zip(&[], &es, &[])).unwrap_err();
    assert!(e.contains(differ) || e.contains("not right after"), "{e}");
    let mut es = raw_images();
    es[1].local_name = b"a-b-0000000000000001.uf2".to_vec();
    refused_raw(&raw_zip(&[], &es, &[]), differ);
    let mut es = raw_images();
    es[1].local_method = 12;
    refused_raw(&raw_zip(&[], &es, &[]), differ);
    let mut es = raw_images();
    es[1].local_method = 8;
    refused_raw(&raw_zip(&[], &es, &[]), differ);
    let mut es = raw_images();
    es[1].local_size = 999;
    refused_raw(&raw_zip(&[], &es, &[]), differ);
    // A `.uf2` record pointing at the `.elf`'s local header.
    let mut es = raw_images();
    let mut uf2 = es[1].clone();
    uf2.name = format!("{IMAGE_STEM}.uf2").into_bytes();
    uf2.shares = Some(1);
    es.push(uf2);
    refused_raw(
        &raw_zip(&[], &es, &[]),
        "not right after the previous entry",
    );
    refused_raw(
        &raw_zip(&[0x7f; 1000], &raw_images(), &[]),
        "not right after",
    );
    refused_raw(
        &raw_zip(b"\x7fELFxxxx", &raw_images(), &[]),
        "not right after",
    );
    refused_raw(
        &raw_zip(&[], &raw_images(), &[0x41; 1000]),
        "does not end in an end record",
    );
}

/// K-786 review finding 2: one image or device requested twice.
#[test]
fn a_request_names_each_image_and_device_once() {
    let r = request();
    let d = r.devices[0].clone();
    for second in [
        RequestDevice {
            device: "main2".into(),
            ..d.clone()
        },
        RequestDevice {
            stem: "b-main-0000000000000002".into(),
            ..d.clone()
        },
    ] {
        let manifest = format!(
            "kiseki build request 1\nsource {SOURCE}\nrelease r1\nconfig printer.kdl\nrequest {} {}\nrequest {} {}\n",
            d.stem, d.device, second.stem, second.device
        );
        let mut entries: Vec<(String, Vec<u8>)> = vec![(
            format!("requests/{}.key", d.stem),
            d.key.clone().into_bytes(),
        )];
        if second.stem != d.stem {
            entries.push((
                format!("requests/{}.key", second.stem),
                d.key.clone().into_bytes(),
            ));
        }
        for (k, v) in &r.boards {
            entries.push((format!("boards/{k}"), v.clone()));
        }
        let mut all: Vec<(&str, &[u8])> = vec![(bundle::REQUEST_MANIFEST, manifest.as_bytes())];
        all.extend(entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())));
        refused(&zip_of(&all, false), "is requested twice");
    }
}

/// K-786 review finding 3: control and invisible characters in a manifest
/// (shown by `build` and `import`) are refused, in either format; the
/// writer makes them spaces where it takes free text.
#[test]
fn a_manifest_holds_printable_text_only() {
    let r = request();
    let z = bundle::read_bytes(&r.to_zip().unwrap()).unwrap();
    let manifest = String::from_utf8(z.entries[0].1.clone()).unwrap();
    for (from, to) in [
        ("release r1", "release \u{1b}[31mEVIL"),
        ("config printer.kdl", "config c\u{1b}]0;title\u{7}"),
        (
            "request b-main-0000000000000001 main",
            "request b-main-0000000000000001 ma\u{1b}[2Jin",
        ),
        (
            "skipped sim a simulated board",
            "skipped sim a \u{202e}simulated board",
        ),
        ("release r1", "release r1\r"),
    ] {
        let bad = manifest.replace(from, to);
        assert_ne!(bad, manifest);
        let mut entries: Vec<(&str, &[u8])> = z
            .entries
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        entries[0].1 = bad.as_bytes();
        refused(&zip_of(&entries, false), "only printable text is taken");
    }
    let i = images();
    let z = bundle::read_bytes(&i.to_zip().unwrap()).unwrap();
    let bad = String::from_utf8(z.entries[0].1.clone())
        .unwrap()
        .replace("release r2", "release \u{1b}[31mX");
    let mut entries: Vec<(&str, &[u8])> = z
        .entries
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    entries[0].1 = bad.as_bytes();
    let e = Images::parse(&bundle::read_bytes(&zip_of(&entries, false)).unwrap()).unwrap_err();
    assert!(e.contains("only printable text is taken"), "{e}");
    // The writer: a skipped reason and a config name with such characters
    // travel as spaces.
    let mut r = request();
    r.skipped = vec![("sim".into(), "a \u{1b}[1m\u{200b}board".into())];
    let back = Request::parse(&bundle::read_bytes(&r.to_zip().unwrap()).unwrap()).unwrap();
    assert_eq!(back.skipped[0].1, "a  [1m board");
}
