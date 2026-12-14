// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a slicer wrote in a G-code file's comments: the figures a front
//! end shows about a file, and the preview images. Pure: the head and
//! tail of a file in, a map of Moonraker's metadata fields and the
//! decoded thumbnails out. No I/O (that is [`crate::metastore`]).
//!
//! Slicers write their figures as comments, in two shapes that this
//! parser reads as one: `; key = value` (the configuration block
//! PrusaSlicer, SuperSlicer, OrcaSlicer and BambuStudio append to the
//! file) and `;Key: value` (Cura's header, and OrcaSlicer's header
//! block). Every field is optional: what is not there is not answered.
//! The field names are Moonraker's, because that is the API a front end
//! reads (`docs/moonraker-shim-proposal.md` section 8.1); nothing here
//! is ported from its parser.
//!
//! Thumbnails are `; thumbnail begin <w>x<h> <size>` blocks of base64
//! between a `begin` and an `end` line. PNG and JPEG are kept as they
//! are; a format that would need decoding (QOI) is **skipped** with a
//! note in `parsing_errors`, because the shim has no image library and
//! this is not worth a dependency.

use serde_json::{Map, Number, Value};

/// Bytes read from the start of a file (the header, with the
/// thumbnails).
pub const HEAD_BYTES: usize = 1 << 20;
/// Bytes read from the end of a file (the configuration block).
pub const TAIL_BYTES: usize = 128 << 10;
/// Thumbnails kept for one file.
pub const MAX_THUMBS: usize = 6;
/// Largest thumbnail kept, bytes of image.
pub const MAX_THUMB_BYTES: usize = 512 << 10;
/// Largest set of thumbnails kept for one file, bytes of image.
pub const MAX_THUMB_TOTAL: usize = 1 << 20;
/// Longest text field kept (a filament name, not an essay).
const MAX_TEXT: usize = 1024;
/// Longest base64 block read before a `thumbnail end` is given up on.
const MAX_BLOCK: usize = MAX_THUMB_BYTES * 2;
/// Notes about what could not be read.
const MAX_ERRORS: usize = 8;

/// One preview image out of the G-code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumb {
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// `png` or `jpg`: what the image is, as written by the slicer.
    pub ext: &'static str,
    /// The image itself.
    pub data: Vec<u8>,
}

/// What one file's comments held.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    /// Moonraker's metadata fields that were found.
    pub fields: Map<String, Value>,
    /// The preview images, largest last (as the slicers write them).
    pub thumbs: Vec<Thumb>,
    /// What could not be read, for `parsing_errors`.
    pub errors: Vec<Note>,
}

/// How a key's value is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A number (the first of a comma-separated list).
    Float,
    /// A whole number.
    Int,
    /// Text (the first of a list; quotes stripped).
    Text,
    /// `1h 39m 12s`, or plain seconds.
    Time,
}

/// A comment key a slicer writes, and the metadata field it fills.
/// Several slicers write the same figure under different names; each is
/// a row here. `scale` turns the slicer's unit into the field's
/// (Cura writes filament in metres, Moonraker's field is mm).
struct Key {
    field: &'static str,
    key: &'static str,
    kind: Kind,
    scale: f64,
}

const fn k(field: &'static str, key: &'static str, kind: Kind) -> Key {
    Key {
        field,
        key,
        kind,
        scale: 1.0,
    }
}

/// Every comment key this parser knows, in the order it prefers them
/// (the first row that a file has wins).
#[rustfmt::skip]
const KEYS: &[Key] = &[
    k("layer_height", "layer_height", Kind::Float),
    k("layer_height", "layer height", Kind::Float),
    k("first_layer_height", "first_layer_height", Kind::Float),
    k("first_layer_height", "initial_layer_print_height", Kind::Float),
    k("first_layer_height", "initial layer print height", Kind::Float),
    k("object_height", "max_z_height", Kind::Float),
    k("object_height", "maxz", Kind::Float),
    k("layer_count", "total layer number", Kind::Int),
    k("layer_count", "total layers count", Kind::Int),
    k("layer_count", "layer_count", Kind::Int),
    k("estimated_time", "estimated printing time (normal mode)", Kind::Time),
    k("estimated_time", "estimated printing time", Kind::Time),
    k("estimated_time", "total estimated time", Kind::Time),
    k("estimated_time", "time", Kind::Time),
    k("filament_total", "filament used [mm]", Kind::Float),
    k("filament_total", "filament_used [mm]", Kind::Float),
    // Cura writes metres: `;Filament used: 9.15955m`.
    Key { field: "filament_total", key: "filament used", kind: Kind::Float, scale: 1000.0 },
    k("filament_weight_total", "filament used [g]", Kind::Float),
    k("filament_weight_total", "total filament weight [g]", Kind::Float),
    k("filament_weight_total", "filament_weight_total", Kind::Float),
    k("filament_type", "filament_type", Kind::Text),
    k("filament_type", "filament type", Kind::Text),
    k("filament_name", "filament_settings_id", Kind::Text),
    k("filament_name", "filament_name", Kind::Text),
    k("nozzle_diameter", "nozzle_diameter", Kind::Float),
    k("nozzle_diameter", "nozzle diameter", Kind::Float),
    k("first_layer_extr_temp", "first_layer_temperature", Kind::Float),
    k("first_layer_extr_temp", "nozzle_temperature_initial_layer", Kind::Float),
    k("first_layer_bed_temp", "first_layer_bed_temperature", Kind::Float),
    k("first_layer_bed_temp", "bed_temperature_initial_layer", Kind::Float),
    k("first_layer_bed_temp", "hot_plate_temp_initial_layer", Kind::Float),
    k("chamber_temp", "chamber_temperature", Kind::Float),
    k("chamber_temp", "chamber_temp", Kind::Float),
];

/// A finite number as JSON.
fn num(v: f64) -> Option<Value> {
    Number::from_f64(v).map(Value::Number)
}

/// The comment text of a line (`; a = b` -> `a = b`), if it is a
/// comment at all.
fn comment(line: &str) -> Option<&str> {
    let t = line.trim();
    t.strip_prefix(';').map(str::trim)
}

/// A comment's key and value: whichever of `=` or `:` comes first
/// separates them. The key is lower case with its spaces collapsed, so
/// `; Total layer number: 10` and `;total_layer_number:10` are the same
/// key as far as the table is concerned.
fn comment_kv(line: &str) -> Option<(String, &str)> {
    let text = comment(line)?;
    let at = text
        .char_indices()
        .find(|(_, c)| *c == '=' || *c == ':')
        .map(|(i, _)| i)?;
    let (raw_key, rest) = text.split_at(at);
    let value = rest.get(1..)?.trim();
    let key: String = raw_key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    let mut collapsed = String::with_capacity(key.len());
    let mut space = false;
    for c in key.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !collapsed.is_empty() {
            collapsed.push(' ');
        }
        space = false;
        collapsed.push(c);
    }
    Some((collapsed, value))
}

/// The first number in `text` (`0.45mm`, `0.4,0.4`, `215` -> 0.45, 0.4,
/// 215).
fn first_number(text: &str) -> Option<f64> {
    let first = text.split([',', ';', ' ']).find(|p| !p.trim().is_empty())?;
    let digits: String = first
        .trim()
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+')
        .collect();
    digits.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The first item of a list of texts (`"Generic PLA";"PETG"` -> `Generic
/// PLA`), bounded.
fn first_text(text: &str) -> Option<String> {
    let first = text
        .split(';')
        .find(|p| !p.trim().is_empty())
        .unwrap_or(text)
        .trim()
        .trim_matches('"')
        .trim();
    if first.is_empty() {
        return None;
    }
    Some(first.chars().take(MAX_TEXT).collect())
}

/// `1h 39m 12s`, `2d 3h`, `01:39:12` or plain seconds, in seconds.
pub fn duration(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    // `HH:MM:SS`.
    if t.contains(':') && t.split(':').all(|p| p.trim().parse::<f64>().is_ok()) {
        let parts: Vec<f64> = t.split(':').filter_map(|p| p.trim().parse().ok()).collect();
        return match parts[..] {
            [h, m, s] => Some(h * 3600.0 + m * 60.0 + s),
            [m, s] => Some(m * 60.0 + s),
            [s] => Some(s),
            _ => None,
        };
    }
    let mut total = 0.0;
    let mut number = String::new();
    let mut any = false;
    for c in t.chars() {
        match c {
            '0'..='9' | '.' => number.push(c),
            'd' | 'h' | 'm' | 's' => {
                let Ok(v) = number.parse::<f64>() else {
                    number.clear();
                    continue;
                };
                number.clear();
                any = true;
                total += v * match c {
                    'd' => 86400.0,
                    'h' => 3600.0,
                    'm' => 60.0,
                    _ => 1.0,
                };
            }
            _ => number.clear(),
        }
    }
    if any {
        return Some(total);
    }
    // Plain seconds (Cura's `;TIME:5947`).
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// `<name> <version>` out of a "generated by" line.
fn slicer_of(text: &str) -> Option<(String, Option<String>)> {
    let lower = text.to_ascii_lowercase();
    let after = if let Some(i) = lower.find("generated by") {
        text.get(i + "generated by".len()..)?
    } else if let Some(i) = lower.find("generated with") {
        text.get(i + "generated with".len()..)?
    } else {
        let i = lower.find("sliced by")?;
        text.get(i + "sliced by".len()..)?
    };
    let mut words = after.split_whitespace();
    let raw = words.next()?;
    // Cura's engine names itself `Cura_SteamEngine`.
    let name = match raw.split_once('_') {
        Some(("Cura", _)) => "Cura".to_string(),
        _ => raw.to_string(),
    };
    if name.is_empty() || name.len() > 64 {
        return None;
    }
    let version = words
        .next()
        .filter(|v| *v != "on" && v.len() <= 64)
        .map(str::to_string);
    Some((name, version))
}

/// The first `M104`/`M109` (hotend) or `M140`/`M190` (bed) temperature
/// of the start G-code: what Cura and others set without saying so in a
/// comment.
fn first_temperature(text: &str, codes: [&str; 2]) -> Option<f64> {
    for line in text.lines() {
        let code = line.split([';', ' ']).next().unwrap_or("").trim();
        if !codes.contains(&code) {
            continue;
        }
        let before_comment = line.split(';').next().unwrap_or(line);
        for word in before_comment.split_whitespace() {
            if let Some(v) = word
                .strip_prefix('S')
                .or_else(|| word.strip_prefix('s'))
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
            {
                return Some(v);
            }
        }
    }
    None
}

/// Decode base64 (the standard alphabet; whitespace ignored).
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for c in text.bytes() {
        if c.is_ascii_whitespace() || c == b'=' {
            continue;
        }
        let v = value(c)?;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// What an image's first bytes say it is.
fn image_kind(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if data.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    None
}

/// `32x32` -> (32, 32).
fn dimensions(word: &str) -> Option<(u32, u32)> {
    let (w, h) = word.trim().split_once(['x', 'X'])?;
    let w: u32 = w.trim().parse().ok()?;
    let h: u32 = h.trim().parse().ok()?;
    (w > 0 && h > 0 && w <= 4096 && h <= 4096).then_some((w, h))
}

/// Collect the thumbnails of one chunk of a file.
fn thumbnails(text: &str, out: &mut Parsed) {
    let mut open: Option<((u32, u32), Option<&'static str>, String)> = None;
    for line in text.lines() {
        let Some(body) = comment(line) else {
            continue;
        };
        let lower = body.to_ascii_lowercase();
        if lower.starts_with("thumbnail") && (lower.contains(" begin") || lower.contains(" end")) {
            let mut words = body.split_whitespace();
            let marker = words.next().unwrap_or("").to_ascii_lowercase();
            let verb = words.next().unwrap_or("").to_ascii_lowercase();
            if verb == "begin" {
                let size = words.next().unwrap_or("");
                let Some(dim) = dimensions(size) else {
                    continue;
                };
                // `thumbnail_JPG`, `thumbnail_QOI`: the slicer says what
                // it wrote; a plain `thumbnail` is read from the image.
                let declared = match marker.split_once('_').map(|(_, f)| f) {
                    Some("jpg") | Some("jpeg") => Some("jpg"),
                    Some("png") => Some("png"),
                    Some(other) => {
                        note(
                            out,
                            "thumbnails",
                            &format!(
                                "a {other} thumbnail was skipped: ks-moonraker decodes no image formats (it keeps PNG and JPEG as they are)"
                            ),
                        );
                        None
                    }
                    None => None,
                };
                if marker.split_once('_').is_some() && declared.is_none() {
                    continue;
                }
                open = Some((dim, declared, String::new()));
            } else if verb == "end" {
                let Some((dim, declared, data)) = open.take() else {
                    continue;
                };
                finish_thumb(dim, declared, &data, out);
            }
            continue;
        }
        if let Some((_, _, data)) = open.as_mut() {
            if data.len() + body.len() > MAX_BLOCK {
                note(
                    out,
                    "thumbnails",
                    "a thumbnail block was longer than this shim reads",
                );
                open = None;
                continue;
            }
            data.push_str(body);
        }
    }
}

/// Something that could not be read: Moonraker's `Parsing Error`
/// (`field` and `message`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The metadata field it concerns.
    pub field: &'static str,
    /// What went wrong.
    pub message: String,
}

/// Add a note about what could not be read (bounded, no repeats).
fn note(out: &mut Parsed, field: &'static str, text: &str) {
    if out.errors.len() >= MAX_ERRORS || out.errors.iter().any(|e| e.message == text) {
        return;
    }
    out.errors.push(Note {
        field,
        message: text.to_string(),
    });
}

/// Decode one finished thumbnail block and keep it if it fits.
fn finish_thumb(
    (width, height): (u32, u32),
    declared: Option<&'static str>,
    data: &str,
    out: &mut Parsed,
) {
    if out.thumbs.len() >= MAX_THUMBS {
        note(out, "thumbnails", "more thumbnails than this shim keeps");
        return;
    }
    let Some(bytes) = base64(data) else {
        note(
            out,
            "thumbnails",
            "a thumbnail was not base64 and was skipped",
        );
        return;
    };
    // The bytes must be an image of a kind this shim passes through,
    // and the kind the slicer said it wrote.
    let Some(ext) = image_kind(&bytes) else {
        note(
            out,
            "thumbnails",
            "a thumbnail in an unknown image format was skipped (ks-moonraker keeps PNG and JPEG \
             as they are and decodes none)",
        );
        return;
    };
    if declared.is_some_and(|d| d != ext) {
        note(
            out,
            "thumbnails",
            "a thumbnail was not the image format its block declared and was skipped",
        );
        return;
    }
    let total: usize = out.thumbs.iter().map(|t| t.data.len()).sum();
    if bytes.len() > MAX_THUMB_BYTES || total + bytes.len() > MAX_THUMB_TOTAL {
        note(
            out,
            "thumbnails",
            "a thumbnail was larger than this shim keeps",
        );
        return;
    }
    if out
        .thumbs
        .iter()
        .any(|t| (t.width, t.height) == (width, height))
    {
        return;
    }
    out.thumbs.push(Thumb {
        width,
        height,
        ext,
        data: bytes,
    });
}

/// Read the metadata of a file from its head and tail.
///
/// Both are read as text (invalid UTF-8 replaced). The **head's** last
/// line is dropped: the bounded read can cut it in the middle of a
/// value, and `; layer_height = 0.` would be read as zero. The tail's
/// first line is kept as it is: a cut there damages the key, which then
/// matches nothing. The tail wins where both hold a key: the slicers
/// that write a configuration block put it at the end.
pub fn parse(head: &str, tail: &str) -> Parsed {
    let mut out = Parsed::default();
    let head = head.rsplit_once('\n').map_or(head, |(whole, _)| whole);

    // The slicer: whichever chunk says it.
    for chunk in [head, tail] {
        for line in chunk.lines().take(4096) {
            let Some(body) = comment(line) else { continue };
            if let Some((name, version)) = slicer_of(body) {
                out.fields.insert("slicer".into(), Value::String(name));
                if let Some(v) = version {
                    out.fields.insert("slicer_version".into(), Value::String(v));
                }
                break;
            }
        }
        if out.fields.contains_key("slicer") {
            break;
        }
    }

    // The figures. Every line that holds a known key is read; the last
    // one of a field wins, so the tail (the configuration block the
    // PrusaSlicer family appends) overrides a header that says the same
    // thing.
    for chunk in [head, tail] {
        for line in chunk.lines() {
            let Some((key, value)) = comment_kv(line) else {
                continue;
            };
            for row in KEYS.iter().filter(|r| r.key == key) {
                let parsed = match row.kind {
                    Kind::Float => first_number(value).and_then(|v| num(v * row.scale)),
                    Kind::Int => first_number(value)
                        .filter(|v| *v >= 0.0 && *v < 1e9)
                        .map(|v| Value::Number(Number::from(v as u64))),
                    Kind::Text => first_text(value).map(Value::String),
                    Kind::Time => duration(value).and_then(num),
                };
                if let Some(v) = parsed {
                    out.fields.insert(row.field.to_string(), v);
                    break;
                }
            }
        }
    }

    // What the start G-code sets without a comment about it.
    let number = |fields: &Map<String, Value>, name: &str| -> Option<f64> {
        fields.get(name).and_then(Value::as_f64)
    };
    if !out.fields.contains_key("first_layer_extr_temp")
        && let Some(t) = first_temperature(head, ["M109", "M104"]).and_then(num)
    {
        out.fields.insert("first_layer_extr_temp".into(), t);
    }
    if !out.fields.contains_key("first_layer_bed_temp")
        && let Some(t) = first_temperature(head, ["M190", "M140"]).and_then(num)
    {
        out.fields.insert("first_layer_bed_temp".into(), t);
    }

    // What one figure says about another. Nothing here is guessed from
    // the moves themselves: a slicer's "move the head up at the end"
    // would make the object taller than it is.
    let layer_height = number(&out.fields, "layer_height");
    if out.fields.get("first_layer_height").is_none()
        && let Some(h) = layer_height.and_then(num)
    {
        out.fields.insert("first_layer_height".into(), h);
    }
    let first_layer = number(&out.fields, "first_layer_height").or(layer_height);
    let height = number(&out.fields, "object_height");
    let count = out.fields.get("layer_count").and_then(Value::as_u64);
    if let (None, Some(h), Some(lh), Some(fh)) = (count, height, layer_height, first_layer)
        && lh > 0.0
        && h >= fh
    {
        let layers = ((h - fh) / lh).round() + 1.0;
        if (1.0..1e6).contains(&layers) {
            out.fields.insert(
                "layer_count".into(),
                Value::Number(Number::from(layers as u64)),
            );
        }
    }
    if let (None, Some(n), Some(lh), Some(fh)) = (height, count, layer_height, first_layer)
        && n > 0
        && let Some(v) = num(fh + (n - 1) as f64 * lh)
    {
        out.fields.insert("object_height".into(), v);
    }

    thumbnails(head, &mut out);
    if out.thumbs.is_empty() {
        thumbnails(tail, &mut out);
    }
    // As the slicers write them: smallest first.
    out.thumbs.sort_by_key(|t| (t.width, t.height));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A 1x1 PNG, as a slicer would write it into a thumbnail block.
    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    fn fields(p: &Parsed) -> &Map<String, Value> {
        &p.fields
    }

    #[test]
    fn a_prusaslicer_file_gives_its_figures() {
        let head = format!(
            "; generated by PrusaSlicer 2.7.1+win64 on 2026-01-27 at 12:00:00 UTC\n\
             ;\n\
             ; thumbnail begin 16x16 123\n\
             ; {PNG_1X1}\n\
             ; thumbnail end\n\
             M190 S60\n\
             M104 S215 ; set extruder temp\n\
             G28\n"
        );
        let tail = "; filament used [mm] = 9159.55\n\
             ; filament used [g] = 27.32\n\
             ; estimated printing time (normal mode) = 1h 39m 12s\n\
             ; layer_height = 0.2\n\
             ; first_layer_height = 0.2\n\
             ; nozzle_diameter = 0.4\n\
             ; filament_type = PLA\n\
             ; filament_settings_id = \"Generic PLA Brown\"\n\
             ; first_layer_temperature = 215\n\
             ; first_layer_bed_temperature = 60\n\
             ; max_z_height = 8\n";
        let p = parse(&head, tail);
        let f = fields(&p);
        assert_eq!(f["slicer"], json!("PrusaSlicer"));
        assert_eq!(f["slicer_version"], json!("2.7.1+win64"));
        assert_eq!(f["filament_total"], json!(9159.55));
        assert_eq!(f["filament_weight_total"], json!(27.32));
        assert_eq!(f["estimated_time"], json!(5952.0));
        assert_eq!(f["layer_height"], json!(0.2));
        assert_eq!(f["first_layer_height"], json!(0.2));
        assert_eq!(f["nozzle_diameter"], json!(0.4));
        assert_eq!(f["filament_type"], json!("PLA"));
        assert_eq!(f["filament_name"], json!("Generic PLA Brown"));
        assert_eq!(f["first_layer_extr_temp"], json!(215.0));
        assert_eq!(f["first_layer_bed_temp"], json!(60.0));
        assert_eq!(f["object_height"], json!(8.0));
        // 0.2 + 39 * 0.2 = 8.0
        assert_eq!(f["layer_count"], json!(40));
        assert_eq!(p.thumbs.len(), 1);
        assert_eq!((p.thumbs[0].width, p.thumbs[0].height), (16, 16));
        assert_eq!(p.thumbs[0].ext, "png");
        assert!(p.thumbs[0].data.starts_with(b"\x89PNG"));
        assert!(p.errors.is_empty(), "{:?}", p.errors);
    }

    #[test]
    fn a_superslicer_file_gives_its_figures() {
        let head = "; generated by SuperSlicer 2.4.58.5 on 2026-02-01 at 09:10:11\n";
        let tail = "; layer_height = 0.15\n\
             ; first_layer_height = 0.25\n\
             ; filament used [mm] = 1234.5\n\
             ; estimated printing time (normal mode) = 25m 4s\n\
             ; chamber_temperature = 50\n\
             ; first_layer_temperature = 240,240\n\
             ; nozzle_diameter = 0.6,0.6\n";
        let p = parse(head, tail);
        let f = fields(&p);
        assert_eq!(f["slicer"], json!("SuperSlicer"));
        assert_eq!(f["slicer_version"], json!("2.4.58.5"));
        assert_eq!(f["layer_height"], json!(0.15));
        assert_eq!(f["first_layer_height"], json!(0.25));
        assert_eq!(f["estimated_time"], json!(1504.0));
        assert_eq!(f["chamber_temp"], json!(50.0));
        assert_eq!(
            f["nozzle_diameter"],
            json!(0.6),
            "the first of a per-extruder list"
        );
        assert_eq!(f["first_layer_extr_temp"], json!(240.0));
        assert!(!f.contains_key("object_height"), "nothing says how tall");
    }

    #[test]
    fn an_orcaslicer_file_gives_its_figures() {
        let head = "; HEADER_BLOCK_START\n\
             ; generated by OrcaSlicer 2.3.1 on 2026-12-06 at 12:33:33\n\
             ; total layer number: 10\n\
             ; filament_density: 1.24\n\
             ; filament_diameter: 1.75\n\
             ; max_z_height: 2.00\n\
             ; HEADER_BLOCK_END\n\
             ; external perimeters extrusion width = 0.45mm\n";
        let tail = "; layer_height = 0.2\n\
             ; initial_layer_print_height = 0.2\n\
             ; nozzle_diameter = 0.4\n\
             ; filament_type = PLA\n\
             ; nozzle_temperature_initial_layer = 220\n\
             ; hot_plate_temp_initial_layer = 55\n\
             ; filament used [mm] = 500.25\n\
             ; total filament weight [g] = 1.5\n\
             ; estimated printing time (normal mode) = 12m 30s\n";
        let p = parse(head, tail);
        let f = fields(&p);
        assert_eq!(f["slicer"], json!("OrcaSlicer"));
        assert_eq!(f["slicer_version"], json!("2.3.1"));
        assert_eq!(f["layer_count"], json!(10));
        assert_eq!(f["object_height"], json!(2.0));
        assert_eq!(f["first_layer_height"], json!(0.2));
        assert_eq!(f["first_layer_extr_temp"], json!(220.0));
        assert_eq!(f["first_layer_bed_temp"], json!(55.0));
        assert_eq!(f["filament_total"], json!(500.25));
        assert_eq!(f["filament_weight_total"], json!(1.5));
        assert_eq!(f["estimated_time"], json!(750.0));
    }

    #[test]
    fn a_cura_file_gives_its_figures() {
        let head = format!(
            ";FLAVOR:Marlin\n\
             ;TIME:5947\n\
             ;Filament used: 9.15955m\n\
             ;Layer height: 0.2\n\
             ;MINX:10\n;MINY:10\n;MINZ:0.2\n;MAXX:110\n;MAXY:110\n;MAXZ:8.0\n\
             ;Generated with Cura_SteamEngine 5.6.0\n\
             ;LAYER_COUNT:40\n\
             ; thumbnail begin 32x32 999\n\
             ; {PNG_1X1}\n\
             ; thumbnail end\n\
             M140 S60\n\
             M105\n\
             M190 S60\n\
             M104 S205\n\
             M109 S205\n"
        );
        let p = parse(&head, "");
        let f = fields(&p);
        assert_eq!(f["slicer"], json!("Cura"));
        assert_eq!(f["slicer_version"], json!("5.6.0"));
        assert_eq!(f["estimated_time"], json!(5947.0));
        assert_eq!(
            f["filament_total"],
            json!(9159.55),
            "Cura writes metres, the field is mm"
        );
        assert_eq!(f["layer_height"], json!(0.2));
        assert_eq!(f["first_layer_height"], json!(0.2), "no first layer key");
        assert_eq!(f["layer_count"], json!(40));
        assert_eq!(f["object_height"], json!(8.0));
        assert_eq!(
            f["first_layer_extr_temp"],
            json!(205.0),
            "Cura says it only in the start G-code"
        );
        assert_eq!(f["first_layer_bed_temp"], json!(60.0));
        assert_eq!(p.thumbs.len(), 1);
        assert_eq!((p.thumbs[0].width, p.thumbs[0].height), (32, 32));
    }

    #[test]
    fn a_file_without_any_slicer_comments_yields_nothing() {
        let p = parse("G28\nG1 X10 Y10 F3000\n", "M84\n");
        assert!(p.fields.is_empty(), "{:?}", p.fields);
        assert!(p.thumbs.is_empty());
        assert!(p.errors.is_empty());
    }

    #[test]
    fn thumbnails_are_kept_in_order_and_bounded() {
        let mut head = String::from("; generated by PrusaSlicer 2.7.1 on x\n");
        for (w, h) in [(300, 300), (32, 32), (48, 48)] {
            head.push_str(&format!(
                "; thumbnail begin {w}x{h} 10\n; {PNG_1X1}\n; thumbnail end\n"
            ));
        }
        let p = parse(&head, "");
        assert_eq!(
            p.thumbs
                .iter()
                .map(|t| (t.width, t.height))
                .collect::<Vec<_>>(),
            vec![(32, 32), (48, 48), (300, 300)],
            "smallest first, as a front end expects"
        );
        // The same size twice is kept once.
        let twice = format!(
            "; thumbnail begin 32x32 10\n; {PNG_1X1}\n; thumbnail end\n\
             ; thumbnail begin 32x32 10\n; {PNG_1X1}\n; thumbnail end\n"
        );
        assert_eq!(parse(&twice, "").thumbs.len(), 1);
    }

    #[test]
    fn a_thumbnail_this_shim_cannot_read_is_skipped_with_a_note() {
        let qoi = format!("; thumbnail_QOI begin 32x32 10\n; {PNG_1X1}\n; thumbnail end\n");
        let p = parse(&qoi, "");
        assert!(p.thumbs.is_empty(), "QOI needs an image library");
        assert!(
            p.errors.iter().any(|e| e.message.contains("qoi")),
            "and it says so: {:?}",
            p.errors
        );
        // Something that is not an image at all.
        let junk = "; thumbnail begin 32x32 10\n; bm90IGFuIGltYWdl\n; thumbnail end\n";
        let p = parse(junk, "");
        assert!(p.thumbs.is_empty());
        assert!(
            p.errors
                .iter()
                .any(|e| e.message.contains("unknown image format"))
        );
        // A declared image format needs the bytes of that format: HTML
        // under a `thumbnail_PNG` header is not kept.
        let html = "; thumbnail_PNG begin 32x32 10\n; PGh0bWw+PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==\n; thumbnail end\n";
        let p = parse(html, "");
        assert!(p.thumbs.is_empty(), "no image bytes, no image");
        assert!(p.errors.iter().all(|e| e.field == "thumbnails"));
        assert!(!p.errors.is_empty());
        // ... and a PNG declared as JPEG is a mismatch, not a PNG.
        let lie = format!("; thumbnail_JPG begin 32x32 10\n; {PNG_1X1}\n; thumbnail end\n");
        let p = parse(&lie, "");
        assert!(p.thumbs.is_empty());
        assert!(p.errors.iter().any(|e| e.message.contains("declared")));
        // A block that never ends costs one buffer and nothing else.
        let unending = format!("; thumbnail begin 32x32 10\n; {}\n", "A".repeat(4096));
        assert!(parse(&unending, "").thumbs.is_empty());
    }

    #[test]
    fn a_jpeg_thumbnail_is_kept_as_it_is() {
        // JPEG magic (ff d8 ff) and a little more.
        let jpeg = base64_of(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46]);
        let text = format!("; thumbnail_JPG begin 64x64 10\n; {jpeg}\n; thumbnail end\n");
        let p = parse(&text, "");
        assert_eq!(p.thumbs.len(), 1);
        assert_eq!(p.thumbs[0].ext, "jpg");
    }

    /// Encode bytes as base64 (tests only: the shim never writes any).
    fn base64_of(data: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(A[((n >> (18 - 6 * i)) & 0x3f) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn base64_round_trips_and_refuses_rubbish() {
        for bytes in [vec![], vec![1u8], vec![1, 2], vec![1, 2, 3], vec![0xff; 10]] {
            assert_eq!(base64(&base64_of(&bytes)).as_deref(), Some(&bytes[..]));
        }
        assert_eq!(base64("QUJD"), Some(b"ABC".to_vec()));
        assert_eq!(
            base64("QU JD\n"),
            Some(b"ABC".to_vec()),
            "spaces are skipped"
        );
        assert_eq!(base64("not*base64"), None);
    }

    #[test]
    fn durations_are_read_in_every_shape_a_slicer_writes() {
        assert_eq!(duration("1h 39m 12s"), Some(5952.0));
        assert_eq!(duration("2d 3h"), Some(183600.0));
        assert_eq!(duration("45s"), Some(45.0));
        assert_eq!(duration("5947"), Some(5947.0));
        assert_eq!(duration("01:39:12"), Some(5952.0));
        assert_eq!(duration("unknown"), None);
        assert_eq!(duration(""), None);
    }

    #[test]
    fn a_key_is_read_whatever_spacing_and_case_it_has() {
        assert_eq!(
            comment_kv("; Total  layer   number: 10"),
            Some(("total layer number".into(), "10"))
        );
        assert_eq!(
            comment_kv(";LAYER_COUNT:40"),
            Some(("layer_count".into(), "40"))
        );
        assert_eq!(comment_kv("G1 X1 ; a move"), None);
        assert_eq!(comment_kv("; no separator"), None);
        assert_eq!(first_number("0.45mm"), Some(0.45));
        assert_eq!(first_number("0.4,0.4"), Some(0.4));
        assert_eq!(first_number("nope"), None);
        assert_eq!(
            first_text("\"Generic PLA\";\"PETG\""),
            Some("Generic PLA".into())
        );
    }

    /// A line cut in half by the bounded read must not be read as a key.
    #[test]
    fn a_half_line_at_the_read_boundary_is_dropped() {
        let p = parse(
            "; layer_height = 0.2\n; nozzle_diam",
            "eter = 9.9\n; layer_height = 0.3\n",
        );
        assert_eq!(p.fields["layer_height"], json!(0.3), "the tail wins");
        assert!(
            !p.fields.contains_key("nozzle_diameter"),
            "neither half is a key"
        );
    }
}
