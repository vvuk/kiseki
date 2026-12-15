// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The two zips of a firmware built on another machine
//! (`docs/remote-fw-build-proposal.md` 5.1, 5.2): the **request zip**
//! (`ks-fw build-request`: every device's key and the board files its build
//! reads) and the **images zip** (`ks-fw build <request zip>`: the images and
//! their keys). A zip is recognised by its first entry, a manifest whose
//! name says what it is, never by the file name.
//!
//! One reader serves both, under fixed limits ([`Kind::limits`]). The
//! zip's layout is checked first, by this module and not the `zip` crate,
//! reading only the end record, the central directory and the local
//! headers (`layout`): the end record at the very end, the entry count and
//! central-directory size within the limits, local headers that agree with
//! the central directory and follow one another with nothing before,
//! between or after the entries. Then the file size, the number of
//! entries, each entry's and all entries' uncompressed
//! size counted while reading (the header's size is not trusted), names of
//! `[A-Za-z0-9._-]` segments only (no `.` or `..`, no leading `/`, no `\`,
//! at most 160 bytes), no duplicate names (also equal ignoring ASCII case),
//! regular files only (a directory entry, a symbolic link or any other Unix
//! file type is refused), stored or deflate only, no encryption, and the
//! CRC-32 the crate checks at the end of each entry. A zip breaking any rule
//! is refused whole, naming the rule and the entry. Nothing is ever
//! extracted by entry name: entries are read into memory, and the callers
//! write only to paths they make themselves from checked names.
//!
//! [`Request::parse`] and [`Images::parse`] then check the entries against
//! the manifest: every entry must be one the manifest names (directly or
//! through a key's `board-file` lines), and every one it names must be
//! there.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The first entry of a request zip.
pub const REQUEST_MANIFEST: &str = "KISEKI-BUILD-REQUEST";
/// The first entry of an images zip.
pub const IMAGES_MANIFEST: &str = "KISEKI-IMAGES";
/// The first line of a request manifest, before its format number.
const REQUEST_PREFIX: &str = "kiseki build request ";
/// The first line of an images manifest, before its format number.
const IMAGES_PREFIX: &str = "kiseki images ";
/// The manifest formats this `ks-fw` reads and writes.
pub const FORMAT: u32 = 1;
/// The longest entry name.
pub const NAME_MAX: usize = 160;

/// What a zip is, by its first entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A build request (`KISEKI-BUILD-REQUEST`).
    Request,
    /// Built images (`KISEKI-IMAGES`).
    Images,
}

/// The reader's limits for one kind of zip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The zip file's size.
    pub file: u64,
    /// The number of entries.
    pub entries: usize,
    /// One entry, uncompressed.
    pub entry: u64,
    /// All entries, uncompressed.
    pub total: u64,
}

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

impl Kind {
    /// The manifest entry's name.
    pub fn manifest(self) -> &'static str {
        match self {
            Kind::Request => REQUEST_MANIFEST,
            Kind::Images => IMAGES_MANIFEST,
        }
    }

    /// What messages call it.
    pub fn what(self) -> &'static str {
        match self {
            Kind::Request => "build request zip",
            Kind::Images => "images zip",
        }
    }

    /// The limits of section 5.2.
    pub fn limits(self) -> Limits {
        match self {
            Kind::Request => Limits {
                file: 4 * MIB,
                entries: 128,
                entry: 256 * KIB,
                total: 8 * MIB,
            },
            Kind::Images => Limits {
                file: 128 * MIB,
                entries: 64,
                entry: 16 * MIB,
                total: 128 * MIB,
            },
        }
    }
}

/// A zip read under the limits: its kind and its entries in the zip's
/// order, the manifest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zip {
    /// What the first entry says it is.
    pub kind: Kind,
    /// `(name, bytes)`, the manifest first.
    pub entries: Vec<(String, Vec<u8>)>,
}

/// The four bytes a zip file starts with (a local file header).
const MAGIC: [u8; 4] = *b"PK\x03\x04";

/// Whether the file at `path` starts as a zip does (a local file header):
/// what `build` asks of a positional argument before reading it as a zip.
pub fn looks_like_zip(path: &Path) -> bool {
    let mut head = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| head == MAGIC)
}

/// Read the zip file at `path` under the limits of the kind its first
/// entry names ([`read_bytes`]). Its layout ([`layout`]) is checked on the
/// file first, reading only its end record, central directory and local
/// headers, so a file over its kind's limit, or one whose end record
/// claims more entries or a larger central directory than any Kiseki zip
/// has, is refused before it is read into memory.
pub fn read(path: &Path) -> Result<Zip, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    let mut f = std::fs::File::open(path).map_err(|e| at(e.to_string()))?;
    let len = f.metadata().map_err(|e| at(e.to_string()))?.len();
    let lim = layout(&mut f, len).map_err(at)?.kind.limits();
    f.seek(SeekFrom::Start(0)).map_err(|e| at(e.to_string()))?;
    let mut bytes = Vec::with_capacity(usize::try_from(len.min(lim.file)).unwrap_or(0));
    f.take(lim.file + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| at(e.to_string()))?;
    if bytes.len() as u64 != len {
        return Err(at("the file changed while it was read".into()));
    }
    read_bytes(&bytes).map_err(at)
}

/// The largest of either kind's limits (what holds before the kind is
/// known).
fn largest() -> Limits {
    let (r, i) = (Kind::Request.limits(), Kind::Images.limits());
    Limits {
        file: r.file.max(i.file),
        entries: r.entries.max(i.entries),
        entry: r.entry.max(i.entry),
        total: r.total.max(i.total),
    }
}

/// The longest extra field a header may carry.
const EXTRA_MAX: u64 = 128;
/// The fixed part of a central-directory record and of a local header.
const CENTRAL_FIXED: u64 = 46;
const LOCAL_FIXED: u64 = 30;
/// The end-of-central-directory record without a comment.
const EOCD_LEN: u64 = 22;

/// One central-directory record, as read before the `zip` crate parses it.
struct Record {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    crc: u32,
    csize: u64,
    usize: u64,
    offset: u64,
}

/// A zip's layout, checked: its kind and its central-directory records.
struct Layout {
    kind: Kind,
    records: Vec<Record>,
}

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn le64(b: &[u8], at: usize) -> u64 {
    u64::from(le32(b, at)) | (u64::from(le32(b, at + 4)) << 32)
}

/// `n` bytes at `at` of a source of `len` bytes (`n` bounded by the
/// caller).
fn read_at<R: Read + Seek>(r: &mut R, len: u64, at: u64, n: u64) -> Result<Vec<u8>, String> {
    if at.checked_add(n).is_none_or(|end| end > len) {
        return Err(
            "not a readable zip (damaged or cut short?): a header lies past its end".into(),
        );
    }
    let mut v = vec![0u8; usize::try_from(n).map_err(|_| "too large")?];
    r.seek(SeekFrom::Start(at))
        .and_then(|_| r.read_exact(&mut v))
        .map_err(|e| format!("not a readable zip: {e}"))?;
    Ok(v)
}

/// The layout of a zip of `len` bytes, read before anything else and
/// before the `zip` crate parses it, so that what a hostile file costs is
/// bounded by the limits: the end record at the very end (no comment, no
/// data after it), its entry count and central-directory size within any
/// kind's limits (a zip64 end record is read for those, then refused:
/// `ks-fw` never writes one), the central directory right before the end
/// record, then its records (no zip64 sizes, no comments, short extra
/// fields), the kind from the first one's name, the file size and count
/// within that kind's limits, and every entry's local header right after
/// the previous entry's data (the first at offset 0, the last ending where
/// the central directory starts: no data before, between or around the
/// entries, none shared) and agreeing with its central record on name,
/// flags, method, CRC and sizes (no data descriptor).
fn layout<R: Read + Seek>(r: &mut R, len: u64) -> Result<Layout, String> {
    let any = largest();
    let refuse_any = |rule: String| format!("refused zip ({rule})");
    if len > any.file {
        return Err(refuse_any(format!(
            "the file is {len} bytes, more than {} MiB, the largest Kiseki zip",
            any.file / MIB
        )));
    }
    if len < EOCD_LEN {
        return Err("not a readable zip (damaged or cut short?): too short".into());
    }
    let eocd_at = len - EOCD_LEN;
    let e = read_at(r, len, eocd_at, EOCD_LEN)?;
    if &e[..4] != b"PK\x05\x06" {
        return Err(
            "not a readable zip (damaged or cut short?): it does not end in an end record (a zip \
             comment or data after the zip is refused)"
                .into(),
        );
    }
    let (disk, cd_disk, n_disk) = (le16(&e, 4), le16(&e, 6), le16(&e, 8));
    let (n16, cd32, off32) = (le16(&e, 10), le32(&e, 12), le32(&e, 16));
    let zip64 =
        [disk, cd_disk, n_disk, n16].contains(&u16::MAX) || cd32 == u32::MAX || off32 == u32::MAX;
    let (n, cd_size, cd_off, cd_end) = if zip64 {
        let loc_at = eocd_at
            .checked_sub(20)
            .ok_or("not a readable zip: a zip64 end record without its locator")?;
        let loc = read_at(r, len, loc_at, 20)?;
        if &loc[..4] != b"PK\x06\x07" {
            return Err("not a readable zip: a zip64 end record without its locator".into());
        }
        let rec_at = le64(&loc, 8);
        let rec = read_at(r, len, rec_at, 56)?;
        if &rec[..4] != b"PK\x06\x06" {
            return Err("not a readable zip: no zip64 end record where its locator says".into());
        }
        (le64(&rec, 32), le64(&rec, 40), le64(&rec, 48), rec_at)
    } else {
        (u64::from(n16), u64::from(cd32), u64::from(off32), eocd_at)
    };
    if n > any.entries as u64 {
        return Err(refuse_any(format!(
            "{n} entries, more than {}",
            any.entries
        )));
    }
    let cd_max = n * (CENTRAL_FIXED + NAME_MAX as u64 + EXTRA_MAX);
    if cd_size > cd_max {
        return Err(refuse_any(format!(
            "its central directory is {cd_size} bytes, more than {n} entries take ({cd_max})"
        )));
    }
    if zip64 {
        return Err(refuse_any("a zip64 archive: ks-fw writes none".into()));
    }
    if disk != 0 || cd_disk != 0 || n_disk != n16 {
        return Err(refuse_any("a zip split over several disks".into()));
    }
    if n == 0 {
        return Err("an empty zip: no manifest".into());
    }
    if cd_off.checked_add(cd_size) != Some(cd_end) {
        return Err(refuse_any(
            "its central directory does not end where its end record starts".into(),
        ));
    }
    let cd = read_at(r, len, cd_off, cd_size)?;
    let mut records = Vec::new();
    let mut pos = 0usize;
    for i in 0..n {
        let rec = cd
            .get(pos..pos + CENTRAL_FIXED as usize)
            .filter(|h| &h[..4] == b"PK\x01\x02")
            .ok_or_else(|| refuse_any(format!("central record {i} is damaged")))?;
        let (nlen, xlen, clen) = (
            usize::from(le16(rec, 28)),
            u64::from(le16(rec, 30)),
            le16(rec, 32),
        );
        let (csize, usize_, offset) = (le32(rec, 20), le32(rec, 24), le32(rec, 42));
        let name_at = pos + CENTRAL_FIXED as usize;
        let name = cd
            .get(name_at..name_at + nlen)
            .ok_or_else(|| refuse_any(format!("central record {i} is damaged")))?
            .to_vec();
        let shown = String::from_utf8_lossy(&name).into_owned();
        let at = |rule: &str| refuse_any(format!("entry `{shown}`: {rule}"));
        if [csize, usize_, offset].contains(&u32::MAX) {
            return Err(at("zip64 sizes: ks-fw writes none"));
        }
        if xlen > EXTRA_MAX {
            return Err(at(&format!(
                "an extra field of {xlen} bytes, more than {EXTRA_MAX}"
            )));
        }
        if clen != 0 || le16(rec, 34) != 0 {
            return Err(at("a file comment or another disk"));
        }
        records.push(Record {
            flags: le16(rec, 8),
            method: le16(rec, 10),
            crc: le32(rec, 16),
            csize: u64::from(csize),
            usize: u64::from(usize_),
            offset: u64::from(offset),
            name,
        });
        pos = name_at + nlen + xlen as usize;
    }
    if pos != cd.len() {
        return Err(refuse_any(
            "its central directory holds more than its end record counts".into(),
        ));
    }
    let first = String::from_utf8_lossy(&records[0].name).into_owned();
    let kind = match first.as_str() {
        REQUEST_MANIFEST => Kind::Request,
        IMAGES_MANIFEST => Kind::Images,
        _ => {
            return Err(format!(
                "not a Kiseki zip: its first entry is `{first}`, not {REQUEST_MANIFEST} (a build \
                 request, `ks-fw build-request`) or {IMAGES_MANIFEST} (images, `ks-fw build` of a \
                 request)"
            ));
        }
    };
    let lim = kind.limits();
    let refuse = |rule: String| format!("refused {} ({rule})", kind.what());
    if len > lim.file {
        return Err(refuse(format!(
            "the file is {len} bytes, more than {} MiB",
            lim.file / MIB
        )));
    }
    if n > lim.entries as u64 {
        return Err(refuse(format!("{n} entries, more than {}", lim.entries)));
    }
    let mut names = BTreeSet::new();
    if !records.iter().all(|r| names.insert(r.name.as_slice())) {
        return Err(refuse("two entries have the same name".into()));
    }
    let mut next = 0u64;
    for rec in &records {
        let shown = String::from_utf8_lossy(&rec.name).into_owned();
        let at = |rule: &str| refuse(format!("entry `{shown}`: {rule}"));
        if rec.offset != next {
            return Err(at(
                "its local header is not right after the previous entry (data before, between or \
                 shared by entries)",
            ));
        }
        let h = read_at(r, cd_off, rec.offset, LOCAL_FIXED)
            .map_err(|_| at("its local header lies past the entries"))?;
        if &h[..4] != b"PK\x03\x04" {
            return Err(at("no local header where its central record says"));
        }
        let (nlen, xlen) = (u64::from(le16(&h, 26)), u64::from(le16(&h, 28)));
        if xlen > EXTRA_MAX {
            return Err(at(&format!(
                "a local extra field of {xlen} bytes, more than {EXTRA_MAX}"
            )));
        }
        let local_name = read_at(r, cd_off, rec.offset + LOCAL_FIXED, nlen)
            .map_err(|_| at("its local header lies past the entries"))?;
        if rec.flags & 0x0008 != 0 {
            return Err(at("a data descriptor: ks-fw writes none"));
        }
        if local_name != rec.name
            || le16(&h, 6) != rec.flags
            || le16(&h, 8) != rec.method
            || le32(&h, 14) != rec.crc
            || u64::from(le32(&h, 18)) != rec.csize
            || u64::from(le32(&h, 22)) != rec.usize
        {
            return Err(at(
                "its local header and its central record differ (name, flags, method, CRC or \
                 sizes)",
            ));
        }
        next = rec.offset + LOCAL_FIXED + nlen + xlen + rec.csize;
    }
    if next != cd_off {
        return Err(refuse(
            "data between the last entry and the central directory".into(),
        ));
    }
    Ok(Layout { kind, records })
}

/// [`read`] of a zip in memory: its [`layout`] first, then the entries
/// read through the `zip` crate, which must see the same records.
pub fn read_bytes(bytes: &[u8]) -> Result<Zip, String> {
    let Layout { kind, records } = layout(&mut std::io::Cursor::new(bytes), bytes.len() as u64)?;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("not a readable zip (damaged or cut short?): {e}"))?;
    let lim = kind.limits();
    let refuse = |rule: String| format!("refused {} ({rule})", kind.what());
    if z.len() != records.len() {
        return Err(refuse(format!(
            "it reads as {} entries and as {}",
            records.len(),
            z.len()
        )));
    }
    for (i, rec) in records.iter().enumerate() {
        let f = z
            .by_index_raw(i)
            .map_err(|e| refuse(format!("entry {i}: {e}")))?;
        if f.name_raw() != rec.name.as_slice()
            || f.header_start() != rec.offset
            || f.compressed_size() != rec.csize
            || f.size() != rec.usize
            || f.crc32() != rec.crc
        {
            return Err(refuse(format!("entry {i} reads two ways")));
        }
    }
    if z.has_duplicate_names() {
        return Err(refuse("two entries have the same name".into()));
    }
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    let mut entries = Vec::with_capacity(z.len());
    for i in 0..z.len() {
        let name = {
            let f = z
                .by_index_raw(i)
                .map_err(|e| refuse(format!("entry {i}: {e}")))?;
            let shown = String::from_utf8_lossy(f.name_raw()).into_owned();
            let at = |rule: &str| refuse(format!("entry `{shown}`: {rule}"));
            if f.is_dir() {
                return Err(at("a directory entry"));
            }
            if f.is_symlink() {
                return Err(at("a symbolic link"));
            }
            if let Some(mode) = f.unix_mode() {
                let kind = mode & 0o170_000;
                if kind != 0 && kind != 0o100_000 {
                    return Err(at(&format!("not a regular file (Unix mode {mode:#o})")));
                }
            }
            if f.encrypted() {
                return Err(at("encrypted"));
            }
            match f.compression() {
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated => {}
                m => {
                    return Err(at(&format!(
                        "compression method {m:?}: only stored and deflate"
                    )));
                }
            }
            let name = check_name(f.name_raw()).map_err(|e| refuse(format!("entry {i}: {e}")))?;
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(at(
                    "its name is another entry's (names equal ignoring case are refused)",
                ));
            }
            if f.size() > lim.entry {
                return Err(at(&format!(
                    "its header says {} bytes, more than {} KiB",
                    f.size(),
                    lim.entry / KIB
                )));
            }
            name
        };
        let at = |rule: String| refuse(format!("entry `{name}`: {rule}"));
        let f = z.by_index(i).map_err(|e| at(e.to_string()))?;
        let header = f.size();
        let mut data = Vec::new();
        f.take(lim.entry + 1)
            .read_to_end(&mut data)
            .map_err(|e| at(format!("damaged: {e}")))?;
        let n = data.len() as u64;
        if n > lim.entry {
            return Err(at(format!(
                "more than {} KiB when read (its header says {header} bytes)",
                lim.entry / KIB
            )));
        }
        if n != header {
            return Err(at(format!("{n} bytes read, its header says {header}")));
        }
        total += n;
        if total > lim.total {
            return Err(at(format!(
                "the entries so far hold {total} bytes, more than {} MiB",
                lim.total / MIB
            )));
        }
        entries.push((name, data));
    }
    Ok(Zip { kind, entries })
}

/// An entry name of the formats: segments of `[A-Za-z0-9._-]` joined by
/// `/`, none `.` or `..` or empty (so no leading `/`), at most
/// [`NAME_MAX`] bytes.
fn check_name(raw: &[u8]) -> Result<String, String> {
    let shown = String::from_utf8_lossy(raw);
    if raw.len() > NAME_MAX {
        return Err(format!(
            "a name of {} bytes, more than {NAME_MAX}",
            raw.len()
        ));
    }
    if raw.contains(&b'\\') {
        return Err(format!("`{shown}`: a backslash in the name"));
    }
    if raw.first() == Some(&b'/') {
        return Err(format!("`{shown}`: an absolute name"));
    }
    let name = std::str::from_utf8(raw).map_err(|_| format!("`{shown}`: not UTF-8"))?;
    for seg in name.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!("`{shown}`: an empty, `.` or `..` part"));
        }
        if !seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(format!(
                "`{shown}`: only letters, digits, `.`, `_` and `-` are taken in a name"
            ));
        }
    }
    Ok(name.to_string())
}

/// Whether `s` is one segment of an entry name.
pub fn is_segment(s: &str) -> bool {
    check_name(s.as_bytes()).is_ok() && !s.contains('/')
}

/// The zip of `kind` with `manifest` first, then `entries` sorted by name;
/// `.elf` and `.uf2` entries deflated, the rest stored; fixed times and
/// modes (the same inputs give the same bytes). The result is read back
/// under the limits, so a zip this writes is one the reader takes.
pub fn write_bytes(
    kind: Kind,
    manifest: &str,
    entries: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, String> {
    use std::io::Write as _;
    let mut sorted: Vec<&(String, Vec<u8>)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = |deflate: bool| {
        zip::write::SimpleFileOptions::default()
            .compression_method(if deflate {
                zip::CompressionMethod::Deflated
            } else {
                zip::CompressionMethod::Stored
            })
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644)
    };
    let err = |e: zip::result::ZipError| format!("writing the zip: {e}");
    w.start_file(kind.manifest(), opts(false)).map_err(err)?;
    w.write_all(manifest.as_bytes())
        .map_err(|e| format!("writing the zip: {e}"))?;
    for (name, data) in sorted {
        let deflate = name.ends_with(".elf") || name.ends_with(".uf2");
        w.start_file(name.as_str(), opts(deflate)).map_err(err)?;
        w.write_all(data)
            .map_err(|e| format!("writing the zip: {e}"))?;
    }
    let bytes = w.finish().map_err(err)?.into_inner();
    read_bytes(&bytes).map_err(|e| format!("the zip made does not read back: {e}"))?;
    Ok(bytes)
}

/// Write `bytes` to `path` under a temporary name beside it, then rename
/// (a reader never sees half a zip).
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let r = std::fs::write(&tmp, bytes)
        .map_err(|e| format!("{}: {e}", tmp.display()))
        .and_then(|()| std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display())));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The manifest's text (UTF-8) and its format number checked.
fn manifest_text<'a>(z: &'a Zip, prefix: &str) -> Result<&'a str, String> {
    let (_, bytes) = z.entries.first().ok_or("no manifest")?;
    let text = std::str::from_utf8(bytes).map_err(|_| "the manifest is not UTF-8".to_string())?;
    if let Some(c) = text.chars().find(|&c| c != '\n' && !printable(c)) {
        return Err(format!(
            "its manifest holds the character U+{:04X}: only printable text is taken (its \
             fields are shown)",
            u32::from(c)
        ));
    }
    let first = text.lines().next().unwrap_or_default();
    match first.strip_prefix(prefix) {
        Some(n) if n == FORMAT.to_string() => Ok(text),
        Some(n) => Err(format!(
            "made by a ks-fw with {} format {n}; this one reads format {FORMAT}",
            z.kind.what()
        )),
        None => Err(format!(
            "its manifest does not start with `{prefix}{FORMAT}`"
        )),
    }
}

/// Whether `c` may be shown on a terminal as it is: not a control
/// character (C0, DEL, C1) and not an invisible format character
/// (directional overrides and isolates, zero-width characters, the byte
/// order mark, interlinear annotation).
pub fn printable(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
        )
}

/// A manifest field: the one line `<tag> <value>`.
fn field<'a>(text: &'a str, tag: &str) -> Result<&'a str, String> {
    let mut v = text
        .lines()
        .filter_map(|l| l.strip_prefix(tag)?.strip_prefix(' '));
    match (v.next(), v.next()) {
        (Some(x), None) if !x.trim().is_empty() => Ok(x.trim()),
        (None, _) => Err(format!("its manifest has no `{tag}` line")),
        _ => Err(format!("its manifest has two `{tag}` lines")),
    }
}

/// A firmware source id: 64 lowercase hex digits.
fn is_source_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// One device of a build request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestDevice {
    /// `<board>-<device>-<build hash>` (`saved::file_stem`).
    pub stem: String,
    /// The device's name in the printer config.
    pub device: String,
    /// The device's key (format 2, up to its last compared line).
    pub key: String,
}

/// A build request (`KISEKI-BUILD-REQUEST`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The firmware source id of the printer's `ks-fw`.
    pub source: String,
    /// The printer's release id (`checkout` from a checkout).
    pub release: String,
    /// The printer config's file name.
    pub config: String,
    /// The devices to build, in the config's order.
    pub devices: Vec<RequestDevice>,
    /// Skipped devices and why.
    pub skipped: Vec<(String, String)>,
    /// The board files, by `<FNV-64 hex>/<name>`.
    pub boards: BTreeMap<String, Vec<u8>>,
}

/// `<name> <length> <FNV-64 hex>` of a key's `board-file` line.
pub fn board_file_line(l: &str) -> Option<(&str, u64, &str)> {
    let mut w = l.strip_prefix("board-file ")?.split(' ');
    let (name, len, digest) = (w.next()?, w.next()?, w.next()?);
    let len = len.parse().ok()?;
    let hex = digest.len() == 16 && digest.bytes().all(|b| b.is_ascii_hexdigit());
    (w.next().is_none() && hex && is_segment(name)).then_some((name, len, digest))
}

/// The value of the key line `<tag> <value>`.
pub fn key_field<'a>(key: &'a str, tag: &str) -> Option<&'a str> {
    key.lines()
        .find_map(|l| l.strip_prefix(tag)?.strip_prefix(' '))
}

impl Request {
    /// The entry name of a board file (`boards/<digest>/<name>`).
    pub fn board_entry(name: &str, digest: &str) -> String {
        format!("boards/{digest}/{name}")
    }

    /// The manifest and the entries of this request, for [`write_bytes`].
    pub fn to_zip(&self) -> Result<Vec<u8>, String> {
        let mut m = format!(
            "{REQUEST_PREFIX}{FORMAT}\nsource {}\nrelease {}\nconfig {}\n",
            self.source, self.release, self.config
        );
        let mut entries = Vec::new();
        for d in &self.devices {
            m.push_str(&format!("request {} {}\n", d.stem, d.device));
            entries.push((
                format!("requests/{}.key", d.stem),
                d.key.clone().into_bytes(),
            ));
        }
        for (d, why) in &self.skipped {
            m.push_str(&format!("skipped {d} {}\n", one_line(why)));
        }
        for (k, v) in &self.boards {
            entries.push((format!("boards/{k}"), v.clone()));
        }
        let bytes = write_bytes(Kind::Request, &m, &entries)?;
        Request::parse(&read_bytes(&bytes)?)
            .map_err(|e| format!("the request made does not read back: {e}"))?;
        Ok(bytes)
    }

    /// The request a zip holds, every entry checked against the manifest.
    pub fn parse(z: &Zip) -> Result<Request, String> {
        if z.kind != Kind::Request {
            return Err(format!("an {}, not a build request", z.kind.what()));
        }
        let refuse = |e: String| format!("refused build request zip ({e})");
        let text = manifest_text(z, REQUEST_PREFIX).map_err(refuse)?;
        let source = field(text, "source").map_err(refuse)?.to_string();
        if !is_source_id(&source) {
            return Err(refuse(format!("`source {source}` is not a source id")));
        }
        let release = field(text, "release").map_err(refuse)?.to_string();
        let config = field(text, "config").map_err(refuse)?.to_string();
        let body: BTreeMap<&str, &[u8]> = z.entries[1..]
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let mut used: BTreeSet<&str> = BTreeSet::new();
        let mut devices = Vec::new();
        let mut skipped = Vec::new();
        let mut boards = BTreeMap::new();
        for l in text.lines().skip(1) {
            let (tag, rest) = l.split_once(' ').unwrap_or((l, ""));
            match tag {
                "source" | "release" | "config" => {}
                "request" => {
                    let (stem, device) = rest
                        .split_once(' ')
                        .filter(|(s, d)| is_segment(s) && !d.is_empty())
                        .ok_or_else(|| refuse(format!("manifest line `{l}`")))?;
                    if devices
                        .iter()
                        .any(|d: &RequestDevice| d.stem == stem || d.device == device)
                    {
                        return Err(refuse(format!(
                            "manifest line `{l}`: that image or device is requested twice"
                        )));
                    }
                    let entry = format!("requests/{stem}.key");
                    let (name, bytes) = body
                        .get_key_value(entry.as_str())
                        .ok_or_else(|| refuse(format!("no entry {entry}, which it names")))?;
                    used.insert(name);
                    let key = std::str::from_utf8(bytes)
                        .map_err(|_| refuse(format!("{entry} is not UTF-8")))?
                        .to_string();
                    if key
                        .lines()
                        .any(|l| l.starts_with("board-file ") && board_file_line(l).is_none())
                    {
                        return Err(refuse(format!("{entry}: a malformed board-file line")));
                    }
                    for (bname, len, digest) in key.lines().filter_map(board_file_line) {
                        let be = Self::board_entry(bname, digest);
                        let (n, b) = body
                            .get_key_value(be.as_str())
                            .ok_or_else(|| refuse(format!("no entry {be}, which {entry} names")))?;
                        if b.len() as u64 != len || hex_digest(b) != digest {
                            return Err(refuse(format!(
                                "{be} is not the board file {entry} names (length or digest differ)"
                            )));
                        }
                        used.insert(n);
                        boards.insert(format!("{digest}/{bname}"), b.to_vec());
                    }
                    devices.push(RequestDevice {
                        stem: stem.to_string(),
                        device: device.to_string(),
                        key,
                    });
                }
                "skipped" => {
                    let (d, why) = rest.split_once(' ').unwrap_or((rest, ""));
                    skipped.push((d.to_string(), why.to_string()));
                }
                _ => return Err(refuse(format!("unknown manifest line `{l}`"))),
            }
        }
        if let Some(extra) = body.keys().find(|n| !used.contains(*n)) {
            return Err(refuse(format!(
                "entry {extra} is not named by the manifest"
            )));
        }
        if devices.is_empty() {
            return Err(refuse("it requests no image".into()));
        }
        Ok(Request {
            source,
            release,
            config,
            devices,
            skipped,
            boards,
        })
    }
}

/// One image of an images zip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// `<board>-<device>-<build hash>`.
    pub stem: String,
    /// Its key file's text (UTF-8 checked; its content is checked by
    /// `import`).
    pub key: String,
    /// The ELF.
    pub elf: Vec<u8>,
    /// The UF2 (RP2040), when the zip has one.
    pub uf2: Option<Vec<u8>>,
}

/// An images zip (`KISEKI-IMAGES`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Images {
    /// The firmware source id of the `ks-fw` that built them.
    pub source: String,
    /// The builder's release id (`checkout` from a checkout).
    pub release: String,
    /// The images, in the manifest's order.
    pub images: Vec<Image>,
}

impl Images {
    /// The zip of these images.
    pub fn to_zip(&self) -> Result<Vec<u8>, String> {
        let mut m = format!(
            "{IMAGES_PREFIX}{FORMAT}\nsource {}\nrelease {}\n",
            self.source, self.release
        );
        let mut entries = Vec::new();
        for i in &self.images {
            m.push_str(&format!("image {}\n", i.stem));
            entries.push((format!("{}.key", i.stem), i.key.clone().into_bytes()));
            entries.push((format!("{}.elf", i.stem), i.elf.clone()));
            if let Some(u) = &i.uf2 {
                entries.push((format!("{}.uf2", i.stem), u.clone()));
            }
        }
        let bytes = write_bytes(Kind::Images, &m, &entries)?;
        Images::parse(&read_bytes(&bytes)?)
            .map_err(|e| format!("the images zip made does not read back: {e}"))?;
        Ok(bytes)
    }

    /// The images a zip holds, every entry checked against the manifest.
    pub fn parse(z: &Zip) -> Result<Images, String> {
        if z.kind != Kind::Images {
            return Err(format!("a {}, not an images zip", z.kind.what()));
        }
        let refuse = |e: String| format!("refused images zip ({e})");
        let text = manifest_text(z, IMAGES_PREFIX).map_err(refuse)?;
        let source = field(text, "source").map_err(refuse)?.to_string();
        if !is_source_id(&source) {
            return Err(refuse(format!("`source {source}` is not a source id")));
        }
        let release = field(text, "release").map_err(refuse)?.to_string();
        let body: BTreeMap<&str, &[u8]> = z.entries[1..]
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut images = Vec::new();
        for l in text.lines().skip(1) {
            let (tag, rest) = l.split_once(' ').unwrap_or((l, ""));
            match tag {
                "source" | "release" => {}
                "image" if is_segment(rest) => {
                    let get = |ext: &str| body.get(format!("{rest}.{ext}").as_str()).copied();
                    let key = get("key")
                        .ok_or_else(|| refuse(format!("no entry {rest}.key, which it names")))?;
                    let key = std::str::from_utf8(key)
                        .map_err(|_| refuse(format!("{rest}.key is not UTF-8")))?
                        .to_string();
                    let elf = get("elf")
                        .ok_or_else(|| refuse(format!("no entry {rest}.elf, which it names")))?;
                    let uf2 = get("uf2");
                    for ext in ["key", "elf", "uf2"] {
                        if !used.insert(format!("{rest}.{ext}")) {
                            return Err(refuse(format!("image {rest} is named twice")));
                        }
                    }
                    images.push(Image {
                        stem: rest.to_string(),
                        key,
                        elf: elf.to_vec(),
                        uf2: uf2.map(<[u8]>::to_vec),
                    });
                }
                _ => return Err(refuse(format!("unknown manifest line `{l}`"))),
            }
        }
        if let Some(extra) = body.keys().find(|n| !used.contains(**n)) {
            return Err(refuse(format!(
                "entry {extra} is not named by the manifest"
            )));
        }
        if images.is_empty() {
            return Err(refuse("it holds no image".into()));
        }
        Ok(Images {
            source,
            release,
            images,
        })
    }
}

/// The FNV-64 digest of a key's `board-file` and `file` lines, as 16 hex
/// digits.
pub fn hex_digest(bytes: &[u8]) -> String {
    format!("{:016x}", crate::saved::digest(bytes))
}

/// `s` on one line (control and invisible characters as spaces), trimmed.
pub fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if printable(c) { c } else { ' ' })
        .collect::<String>()
        .trim()
        .to_string()
}
