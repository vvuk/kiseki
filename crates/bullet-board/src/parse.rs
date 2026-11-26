// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One file: KDL text to typed top-level items. No cross-file or
//! cross-node checks happen here, only the shape of each node.

use crate::Diagnostic;
use crate::model::*;
use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};
use std::path::Path;

/// Collects diagnostics for one file.
pub(crate) struct Ctx<'s> {
    pub file: &'s Path,
    pub src: &'s str,
    pub errors: Vec<Diagnostic>,
}

impl Ctx<'_> {
    pub fn err(&mut self, offset: usize, message: impl Into<String>) {
        self.err_help(offset, message, None::<String>);
    }

    pub fn err_help(
        &mut self,
        offset: usize,
        message: impl Into<String>,
        help: Option<impl Into<String>>,
    ) {
        self.errors.push(Diagnostic::at(
            self.file,
            self.src,
            offset,
            message.into(),
            help.map(Into::into),
        ));
    }
}

/// A top-level node after parsing.
#[derive(Clone, Debug)]
pub(crate) enum Top {
    Board(BoardInfo),
    Mcu(Mcu),
    Link(Link),
    Bus(Bus),
    Resource(Resource),
    Jumper(Join),
    Shared(Join),
}

/// A top-level node with its identity and origin.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub ty: &'static str,
    /// `None` for `board` and `mcu`, which are identified by type alone.
    pub name: Option<String>,
    pub top: Top,
    pub offset: usize,
}

/// `remove "<type>" "<name>"`.
#[derive(Clone, Debug)]
pub(crate) struct Remove {
    pub ty: String,
    pub name: String,
    pub offset: usize,
}

/// One parsed file.
#[derive(Debug, Default)]
pub(crate) struct FileDoc {
    pub based_on: Option<(String, usize)>,
    pub items: Vec<Item>,
    pub removes: Vec<Remove>,
}

/// Node types that carry a name argument and can be removed.
pub(crate) const NAMED_TYPES: &[&str] = &[
    "link",
    "uart-bus",
    "spi-bus",
    "i2c-bus",
    "stepper",
    "heater",
    "fan",
    "thermistor",
    "input",
    "output",
    "led",
    "neopixel",
    "eeprom",
    "sd-card",
    "accelerometer",
    "rtd",
    "header",
    "jumper",
    "shared",
];

const TOP_TYPES: &str = "format-version, based-on, remove, board, mcu, link, uart-bus, spi-bus, \
     i2c-bus, stepper, heater, fan, thermistor, input, output, led, neopixel, eeprom, sd-card, \
     accelerometer, rtd, header, jumper, shared";

/// Maximum `{` nesting accepted. The kdl crate's parser is recursive and
/// overflows the stack on very deep input, so this is checked before parsing.
pub(crate) const MAX_DEPTH: usize = 32;

/// Returns the offset of the first `{` (or nested `/*`) deeper than
/// [`MAX_DEPTH`]. Skips quoted strings and comments; braces inside raw
/// strings are counted, which can only make the check stricter.
fn too_deep(src: &str) -> Option<usize> {
    let b = src.as_bytes();
    let (mut i, mut depth, mut comment) = (0usize, 0usize, 0usize);
    while i < b.len() {
        let two = b.get(i..i + 2);
        if comment > 0 {
            if two == Some(b"*/") {
                comment -= 1;
                i += 2;
                continue;
            }
            if two == Some(b"/*") {
                comment += 1;
                if comment > MAX_DEPTH {
                    return Some(i);
                }
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'/' if two == Some(b"//") => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if two == Some(b"/*") => {
                comment = 1;
                i += 1;
            }
            b'{' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Some(i);
                }
            }
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn parse_file(ctx: &mut Ctx<'_>) -> FileDoc {
    if let Some(off) = too_deep(ctx.src) {
        ctx.err(off, format!("nesting deeper than {MAX_DEPTH} levels"));
        return FileDoc::default();
    }
    let doc = match KdlDocument::parse_v2(ctx.src) {
        Ok(d) => d,
        Err(e) => {
            for d in e.diagnostics {
                let msg = d
                    .message
                    .clone()
                    .unwrap_or_else(|| "KDL syntax error".into());
                ctx.err_help(d.span.offset(), format!("KDL v2 syntax: {msg}"), d.help);
            }
            return FileDoc::default();
        }
    };
    let mut out = FileDoc::default();
    let mut format_version_seen = false;
    let mut boards = 0usize;
    for (i, node) in doc.nodes().iter().enumerate() {
        let off = node.span().offset();
        let ty = node.name().value();
        if node.ty().is_some() {
            ctx.err(off, "type annotations are not used in board files");
        }
        match ty {
            "format-version" => {
                shape(ctx, node, 1, &[], false);
                if format_version_seen {
                    ctx.err(off, "duplicate `format-version`");
                }
                format_version_seen = true;
                if let Some(e) = arg(ctx, node, 0, "the format version") {
                    match e.value().as_integer() {
                        Some(1) => {}
                        _ => ctx.err_help(
                            e.span().offset(),
                            "unsupported format-version",
                            Some("this build understands `format-version 1`"),
                        ),
                    }
                }
            }
            "based-on" => {
                shape(ctx, node, 1, &[], false);
                let allowed_before = doc.nodes()[..i]
                    .iter()
                    .all(|n| n.name().value() == "format-version");
                if out.based_on.is_some() {
                    ctx.err(off, "`based-on` may appear only once");
                } else if !allowed_before {
                    ctx.err(
                        off,
                        "`based-on` must come before every node except `format-version`",
                    );
                }
                if let Some(s) = str_arg(ctx, node, 0, "the base board id") {
                    let plain = !s.is_empty()
                        && s != "."
                        && s != ".."
                        && !s.contains(['/', '\\', ':'])
                        && !s.ends_with(".board.kdl");
                    if plain {
                        out.based_on = Some((s, off));
                    } else {
                        ctx.err_help(
                            off,
                            format!("`based-on \"{s}\"` is not a plain board id"),
                            Some("give the base's id (its file stem), not a path; bases are found in the search path"),
                        );
                    }
                }
            }
            "remove" => {
                shape(ctx, node, 2, &[], false);
                let t = str_arg(ctx, node, 0, "the node type");
                let n = str_arg(ctx, node, 1, "the node name");
                if let (Some(t), Some(n)) = (t, n) {
                    if NAMED_TYPES.contains(&t.as_str()) {
                        out.removes.push(Remove {
                            ty: t,
                            name: n,
                            offset: off,
                        });
                    } else {
                        ctx.err_help(
                            off,
                            format!("cannot remove nodes of type `{t}`"),
                            Some("only named nodes (stepper, heater, header, ...) can be removed"),
                        );
                    }
                }
            }
            _ => {
                if ty == "board" {
                    boards += 1;
                    if boards == 2 {
                        ctx.err(off, "a board file has exactly one `board` node");
                    }
                }
                if let Some(item) = parse_top(ctx, node) {
                    out.items.push(item);
                }
            }
        }
    }
    if !format_version_seen {
        ctx.err_help(
            0,
            "missing `format-version`",
            Some("start the file with `format-version 1`"),
        );
    }
    if boards == 0 {
        ctx.err_help(
            0,
            "missing `board` node",
            Some("add `board { name \"...\"; vendor \"...\"; revision \"...\" }`"),
        );
    }
    out
}

fn parse_top(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Item> {
    let off = node.span().offset();
    let raw_ty = node.name().value();
    let (ty, name, top) = match raw_ty {
        "board" => {
            if node.entries().iter().any(|e| e.name().is_none()) {
                ctx.err_help(
                    off,
                    "`board` takes no arguments",
                    Some("the board id is the file stem (`<id>.board.kdl`)"),
                );
            }
            shape(ctx, node, usize::MAX, &[], true);
            ("board", None, Top::Board(board(ctx, node)?))
        }
        "mcu" => {
            shape(ctx, node, 1, &[], true);
            ("mcu", None, Top::Mcu(mcu(ctx, node)?))
        }
        _ => {
            let ty = NAMED_TYPES.iter().copied().find(|t| *t == raw_ty);
            let Some(ty) = ty else {
                ctx.err_help(
                    node.name().span().offset(),
                    format!("unknown node `{raw_ty}`"),
                    Some(format!("top-level nodes are: {TOP_TYPES}")),
                );
                return None;
            };
            let name = name_arg(ctx, node)?;
            let top = match ty {
                "link" => {
                    shape(ctx, node, 1, &[], true);
                    Top::Link(link(ctx, node, &name)?)
                }
                "uart-bus" | "spi-bus" | "i2c-bus" => {
                    shape(ctx, node, 1, &[], true);
                    Top::Bus(bus(ctx, node, ty, &name)?)
                }
                "jumper" | "shared" => {
                    shape(ctx, node, 1, &["connects", "to"], false);
                    let j = Join {
                        name: name.clone(),
                        connects: req_str(ctx, node, "connects")?,
                        to: req_str(ctx, node, "to")?,
                    };
                    if j.connects == j.to {
                        ctx.err(
                            off,
                            format!("{ty} \"{name}\" connects `{}` to itself", j.to),
                        );
                        return None;
                    }
                    if ty == "jumper" {
                        Top::Jumper(j)
                    } else {
                        Top::Shared(j)
                    }
                }
                _ => Top::Resource(Resource {
                    name: name.clone(),
                    kind: resource(ctx, node, ty)?,
                }),
            };
            (ty, Some(name), top)
        }
    };
    Some(Item {
        ty,
        name,
        top,
        offset: off,
    })
}

// ------------------------------------------------------------------ shape

/// Checks argument count (`max_args`, `usize::MAX` = don't check), that every
/// property is in `props` and appears once, and whether children are allowed.
fn shape(ctx: &mut Ctx<'_>, node: &KdlNode, max_args: usize, props: &[&str], children: bool) {
    let what = node.name().value();
    let mut seen: Vec<&str> = Vec::new();
    let mut nargs = 0usize;
    for e in node.entries() {
        let off = e.span().offset();
        if e.ty().is_some() {
            ctx.err(off, "type annotations are not used in board files");
        }
        match e.name() {
            None => {
                nargs += 1;
                if max_args != usize::MAX && nargs > max_args {
                    ctx.err(
                        off,
                        format!(
                            "`{what}` takes {max_args} argument{}",
                            if max_args == 1 { "" } else { "s" }
                        ),
                    );
                }
            }
            Some(k) => {
                let k = k.value();
                if !props.contains(&k) {
                    let help = if props.is_empty() {
                        format!("`{what}` takes no properties")
                    } else {
                        format!("`{what}` properties are: {}", props.join(", "))
                    };
                    ctx.err_help(
                        off,
                        format!("unknown property `{k}` on `{what}`"),
                        Some(help),
                    );
                } else if seen.contains(&k) {
                    ctx.err(off, format!("duplicate property `{k}`"));
                } else {
                    seen.push(k);
                }
            }
        }
    }
    if !children && node.children().is_some_and(|c| !c.nodes().is_empty()) {
        ctx.err(node.span().offset(), format!("`{what}` takes no children"));
    }
}

fn children(node: &KdlNode) -> &[KdlNode] {
    node.children().map_or(&[], |c| c.nodes())
}

fn unknown_child(ctx: &mut Ctx<'_>, parent: &str, child: &KdlNode, allowed: &str) {
    ctx.err_help(
        child.name().span().offset(),
        format!("unknown node `{}` in `{parent}`", child.name().value()),
        Some(format!("`{parent}` children are: {allowed}")),
    );
}

/// Reports a child that appears more than once, returns true if it is new.
fn once(ctx: &mut Ctx<'_>, seen: &mut Vec<String>, child: &KdlNode) -> bool {
    let n = child.name().value().to_string();
    if seen.contains(&n) {
        ctx.err(child.span().offset(), format!("duplicate `{n}`"));
        false
    } else {
        seen.push(n);
        true
    }
}

fn missing(ctx: &mut Ctx<'_>, node: &KdlNode, child: &str) {
    ctx.err(
        node.span().offset(),
        format!("`{}` needs a `{child}` child", node.name().value()),
    );
}

// ------------------------------------------------------------------ values

fn arg<'a>(ctx: &mut Ctx<'_>, node: &'a KdlNode, i: usize, what: &str) -> Option<&'a KdlEntry> {
    let e = node.entries().iter().filter(|e| e.name().is_none()).nth(i);
    if e.is_none() {
        ctx.err(
            node.span().offset(),
            format!(
                "`{}` needs {what} as argument {}",
                node.name().value(),
                i + 1
            ),
        );
    }
    e
}

fn prop<'a>(node: &'a KdlNode, key: &str) -> Option<&'a KdlEntry> {
    node.entries()
        .iter()
        .find(|e| e.name().is_some_and(|n| n.value() == key))
}

fn req<'a>(ctx: &mut Ctx<'_>, node: &'a KdlNode, key: &str) -> Option<&'a KdlEntry> {
    let e = prop(node, key);
    if e.is_none() {
        ctx.err(
            node.span().offset(),
            format!("`{}` needs the property `{key}=`", node.name().value()),
        );
    }
    e
}

fn v_str(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<String> {
    match e.value() {
        KdlValue::String(s) => Some(s.clone()),
        v => {
            ctx.err(e.span().offset(), format!("expected a string, found `{v}`"));
            None
        }
    }
}

fn v_int<T: TryFrom<i128>>(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<T> {
    match e.value() {
        KdlValue::Integer(i) => match T::try_from(*i) {
            Ok(v) => Some(v),
            Err(_) => {
                ctx.err(e.span().offset(), format!("{i} is out of range here"));
                None
            }
        },
        v => {
            ctx.err(
                e.span().offset(),
                format!("expected an integer, found `{v}`"),
            );
            None
        }
    }
}

fn v_pos_u32(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<u32> {
    let v = v_int::<u32>(ctx, e)?;
    if v == 0 {
        ctx.err(e.span().offset(), "must be positive, not 0");
        return None;
    }
    Some(v)
}

fn v_f64(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<f64> {
    match e.value() {
        KdlValue::Float(f) => Some(*f),
        #[allow(clippy::cast_precision_loss)]
        KdlValue::Integer(i) => Some(*i as f64),
        v => {
            ctx.err(e.span().offset(), format!("expected a number, found `{v}`"));
            None
        }
    }
}

fn v_bool(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<bool> {
    match e.value() {
        KdlValue::Bool(b) => Some(*b),
        v => {
            ctx.err_help(
                e.span().offset(),
                format!("expected #true or #false, found `{v}`"),
                Some("KDL v2 booleans are written `#true` / `#false`"),
            );
            None
        }
    }
}

fn v_pin(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<Pin> {
    let s = v_str(ctx, e)?;
    let p = Pin::parse(&s);
    if p.is_none() {
        ctx.err_help(
            e.span().offset(),
            format!("`{s}` is not a well-formed MCU pin"),
            Some("pins are written in vendor notation, for example \"PA8\" or \"PC15\""),
        );
    }
    p
}

fn str_arg(ctx: &mut Ctx<'_>, node: &KdlNode, i: usize, what: &str) -> Option<String> {
    let e = arg(ctx, node, i, what)?;
    v_str(ctx, e)
}

fn pin_arg(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Pin> {
    let e = arg(ctx, node, 0, "an MCU pin")?;
    v_pin(ctx, e)
}

fn req_str(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<String> {
    let e = req(ctx, node, key)?;
    v_str(ctx, e)
}

fn req_pin(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<Pin> {
    let e = req(ctx, node, key)?;
    v_pin(ctx, e)
}

/// `Some(None)` if absent, `None` on a bad value.
fn opt_str(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<Option<String>> {
    match prop(node, key) {
        None => Some(None),
        Some(e) => v_str(ctx, e).map(Some),
    }
}

fn opt_pin(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<Option<Pin>> {
    match prop(node, key) {
        None => Some(None),
        Some(e) => v_pin(ctx, e).map(Some),
    }
}

fn opt_bool(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<bool> {
    match prop(node, key) {
        None => Some(false),
        Some(e) => v_bool(ctx, e),
    }
}

/// A single-argument child value (`name "..."`).
fn child_str(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<String> {
    shape(ctx, c, 1, &[], false);
    str_arg(ctx, c, 0, "a string")
}

/// Names may not contain `.`, `:` or `@`, which the reference syntax uses.
fn name_arg(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<String> {
    let e = arg(ctx, node, 0, "a name")?;
    let s = v_str(ctx, e)?;
    if s.is_empty() || s.contains(['.', ':', '@']) {
        ctx.err_help(
            e.span().offset(),
            format!("invalid name `{s}`"),
            Some("names are non-empty and may not contain `.`, `:` or `@`"),
        );
        return None;
    }
    Some(s)
}

/// Parses the enum value of `e` from `options`.
fn v_enum<T: Copy>(ctx: &mut Ctx<'_>, e: &KdlEntry, options: &[(&str, T)]) -> Option<T> {
    let s = v_str(ctx, e)?;
    let found = options.iter().find(|(k, _)| *k == s).map(|(_, v)| *v);
    if found.is_none() {
        let names: Vec<String> = options.iter().map(|(k, _)| format!("\"{k}\"")).collect();
        ctx.err_help(
            e.span().offset(),
            format!("unknown value \"{s}\""),
            Some(format!("expected one of {}", names.join(", "))),
        );
    }
    found
}

// ------------------------------------------------------------------ nodes

fn board(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<BoardInfo> {
    let (mut name, mut vendor, mut revision, mut constrained) = (None, None, None, Some(false));
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "name" => name = child_str(ctx, c),
            "vendor" => vendor = child_str(ctx, c),
            "revision" => revision = child_str(ctx, c),
            "constrained" => {
                shape(ctx, c, 1, &[], false);
                constrained = arg(ctx, c, 0, "#true or #false").and_then(|e| v_bool(ctx, e));
            }
            _ => unknown_child(ctx, "board", c, "name, vendor, revision, constrained"),
        }
    }
    for (v, n) in [
        (&name, "name"),
        (&vendor, "vendor"),
        (&revision, "revision"),
    ] {
        if v.is_none() && !seen.iter().any(|s| s == n) {
            missing(ctx, node, n);
        }
    }
    Some(BoardInfo {
        name: name?,
        vendor: vendor?,
        revision: revision?,
        constrained: constrained?,
    })
}

fn mcu(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Mcu> {
    let chip = str_arg(ctx, node, 0, "the chip name");
    let (mut hse, mut boot, mut flash, mut swd) = (Some(None), None, None, Some(None));
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "hse-hz" => {
                shape(ctx, c, 1, &[], false);
                hse = arg(ctx, c, 0, "a frequency in Hz")
                    .and_then(|e| v_pos_u32(ctx, e))
                    .map(Some);
            }
            "flash-kib" => {
                shape(ctx, c, 1, &[], false);
                flash = arg(ctx, c, 0, "the flash size in KiB").and_then(|e| v_int::<u32>(ctx, e));
                if let Some(f) = flash
                    && !(1..=crate::MAX_FLASH_KIB).contains(&f)
                {
                    ctx.err(
                        c.span().offset(),
                        format!(
                            "flash-kib {f} is out of range (1..={})",
                            crate::MAX_FLASH_KIB
                        ),
                    );
                }
            }
            "bootloader" => {
                shape(ctx, c, 1, &["offset"], false);
                let kind = str_arg(ctx, c, 0, "the bootloader kind");
                boot = match (kind.as_deref(), prop(c, "offset")) {
                    (Some("none"), None) => Some(Bootloader::None),
                    (Some("none"), Some(e)) => {
                        ctx.err(e.span().offset(), "`bootloader \"none\"` takes no offset");
                        None
                    }
                    (Some(k), Some(e)) => v_int::<u32>(ctx, e).map(|offset| Bootloader::Kind {
                        kind: k.to_string(),
                        offset,
                    }),
                    (Some(k), None) => {
                        ctx.err_help(
                            c.span().offset(),
                            format!("bootloader \"{k}\" needs `offset=`"),
                            Some("write `bootloader \"none\"` if there is no bootloader"),
                        );
                        None
                    }
                    (None, _) => None,
                };
            }
            "swd" => {
                shape(ctx, c, 0, &["swdio", "swclk"], false);
                let d = req_pin(ctx, c, "swdio");
                let k = req_pin(ctx, c, "swclk");
                swd = match (d, k) {
                    (Some(swdio), Some(swclk)) => Some(Some(Swd { swdio, swclk })),
                    _ => None,
                };
            }
            _ => unknown_child(ctx, "mcu", c, "hse-hz, bootloader, flash-kib, swd"),
        }
    }
    if !seen.iter().any(|s| s == "flash-kib") {
        ctx.err_help(
            node.span().offset(),
            "`mcu` needs `flash-kib`",
            Some("state the total flash in KiB, bootloader included, e.g. `flash-kib 512`"),
        );
    }
    if !seen.iter().any(|s| s == "bootloader") {
        ctx.err_help(
            node.span().offset(),
            "`mcu` needs `bootloader`",
            Some("`bootloader \"none\"` or `bootloader \"<kind>\" offset=0x2000`"),
        );
    }
    Some(Mcu {
        chip: chip?,
        hse_hz: hse?,
        bootloader: boot?,
        flash_kib: flash?,
        swd: swd?,
    })
}

fn uart_pins(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<UartPins> {
    shape(ctx, c, 1, &["tx", "rx"], false);
    let periph = str_arg(ctx, c, 0, "the peripheral instance");
    let tx = opt_pin(ctx, c, "tx");
    let rx = opt_pin(ctx, c, "rx");
    if prop(c, "tx").is_none() && prop(c, "rx").is_none() {
        ctx.err(c.span().offset(), "`uart` needs `tx=`, `rx=` or both");
        return None;
    }
    Some(UartPins {
        periph: periph?,
        tx: tx?,
        rx: rx?,
    })
}

fn link(ctx: &mut Ctx<'_>, node: &KdlNode, name: &str) -> Option<Link> {
    let mut kind = None;
    let mut kinds = 0;
    let (mut connector, mut term) = (Some(None), Some(None));
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "usb" => {
                kinds += 1;
                shape(ctx, c, 0, &["dp", "dm"], false);
                let dp = req_pin(ctx, c, "dp");
                let dm = req_pin(ctx, c, "dm");
                kind = dp.zip(dm).map(|(dp, dm)| LinkKind::Usb { dp, dm });
            }
            "can" => {
                kinds += 1;
                shape(ctx, c, 1, &["rx", "tx"], false);
                let p = str_arg(ctx, c, 0, "the peripheral instance");
                let rx = req_pin(ctx, c, "rx");
                let tx = req_pin(ctx, c, "tx");
                kind = match (p, rx, tx) {
                    (Some(periph), Some(rx), Some(tx)) => Some(LinkKind::Can { periph, rx, tx }),
                    _ => None,
                };
            }
            "uart" => {
                kinds += 1;
                kind = uart_pins(ctx, c).map(LinkKind::Uart);
            }
            "connector" => connector = child_str(ctx, c).map(Some),
            "termination" => {
                shape(ctx, c, 0, &["jumper"], false);
                term = req_str(ctx, c, "jumper").map(Some);
            }
            _ => unknown_child(ctx, "link", c, "usb, can, uart, connector, termination"),
        }
    }
    if kinds != 1 {
        ctx.err(
            node.span().offset(),
            format!("link \"{name}\" needs exactly one of `usb`, `can`, `uart`"),
        );
        return None;
    }
    Some(Link {
        name: name.to_string(),
        kind: kind?,
        connector: connector?,
        termination_jumper: term?,
    })
}

fn bus(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str, name: &str) -> Option<Bus> {
    let want = &ty[..ty.len() - 4]; // "uart" / "spi" / "i2c"
    let allowed = if want == "uart" { "uart, mode" } else { want };
    let mut kind = None;
    let mut mode = Some(None);
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let cn = c.name().value();
        if cn == want {
            kind = match want {
                "uart" => uart_pins(ctx, c).map(|pins| BusKind::Uart { pins, mode: None }),
                "spi" => {
                    shape(ctx, c, 1, &["sck", "miso", "mosi"], false);
                    let p = str_arg(ctx, c, 0, "the peripheral instance");
                    let (sck, miso, mosi) = (
                        req_pin(ctx, c, "sck"),
                        req_pin(ctx, c, "miso"),
                        req_pin(ctx, c, "mosi"),
                    );
                    match (p, sck, miso, mosi) {
                        (Some(periph), Some(sck), Some(miso), Some(mosi)) => Some(BusKind::Spi {
                            periph,
                            sck,
                            miso,
                            mosi,
                        }),
                        _ => None,
                    }
                }
                _ => {
                    shape(ctx, c, 1, &["scl", "sda"], false);
                    let p = str_arg(ctx, c, 0, "the peripheral instance");
                    let (scl, sda) = (req_pin(ctx, c, "scl"), req_pin(ctx, c, "sda"));
                    match (p, scl, sda) {
                        (Some(periph), Some(scl), Some(sda)) => {
                            Some(BusKind::I2c { periph, scl, sda })
                        }
                        _ => None,
                    }
                }
            };
        } else if cn == "mode" && want == "uart" {
            shape(ctx, c, 1, &[], false);
            mode = arg(ctx, c, 0, "the mode")
                .and_then(|e| {
                    v_enum(
                        ctx,
                        e,
                        &[
                            ("single-wire", UartMode::SingleWire),
                            ("single-wire-resistor", UartMode::SingleWireResistor),
                        ],
                    )
                })
                .map(Some);
        } else {
            unknown_child(ctx, ty, c, allowed);
        }
    }
    if !seen.iter().any(|s| s == want) {
        missing(ctx, node, want);
    }
    let mut kind = kind?;
    if let BusKind::Uart { mode: m, .. } = &mut kind {
        *m = mode?;
    }
    Some(Bus {
        name: name.to_string(),
        kind,
    })
}

fn signal(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<Signal> {
    shape(ctx, c, 1, &["active-low"], false);
    let pin = pin_arg(ctx, c);
    let al = opt_bool(ctx, c, "active-low");
    Some(Signal {
        pin: pin?,
        active_low: al?,
    })
}

fn stepper(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Stepper> {
    shape(ctx, node, 1, &["connector"], true);
    let connector = req_str(ctx, node, "connector");
    let (mut step, mut dir, mut enable, mut driver) = (None, None, None, Some(None));
    let mut also = Vec::new();
    let mut seen = Vec::new();
    for c in children(node) {
        let cn = c.name().value();
        if cn != "also-connector" && !once(ctx, &mut seen, c) {
            continue;
        }
        match cn {
            "step" => step = signal(ctx, c),
            "dir" => dir = signal(ctx, c),
            "enable" => enable = signal(ctx, c),
            "also-connector" => {
                if let Some(s) = child_str(ctx, c) {
                    also.push(s);
                }
            }
            "driver" => driver = drv(ctx, c).map(Some),
            _ => unknown_child(
                ctx,
                "stepper",
                c,
                "step, dir, enable, also-connector, driver",
            ),
        }
    }
    for n in ["step", "dir", "enable"] {
        if !seen.iter().any(|s| s == n) {
            missing(ctx, node, n);
        }
    }
    Some(Stepper {
        connector: connector?,
        also_connectors: also,
        step: step?,
        dir: dir?,
        enable: enable?,
        driver: driver?,
    })
}

fn drv(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Driver> {
    shape(ctx, node, 1, &[], true);
    let kind = arg(ctx, node, 0, "the driver kind").and_then(|e| {
        v_enum(
            ctx,
            e,
            &[
                ("tmc2209", DriverKind::Tmc2209),
                ("socket", DriverKind::Socket),
            ],
        )
    });
    let (mut uart, mut sense, mut diag) = (Some(None), Some(None), Some(None));
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "uart-bus" => {
                shape(ctx, c, 1, &["address"], false);
                let bus = str_arg(ctx, c, 0, "the uart-bus name");
                let addr = req(ctx, c, "address").and_then(|e| v_int::<u8>(ctx, e));
                uart = bus
                    .zip(addr)
                    .map(|(bus, address)| Some(DriverUart { bus, address }));
            }
            "sense-ohm" => {
                shape(ctx, c, 1, &[], false);
                sense = arg(ctx, c, 0, "the resistance")
                    .and_then(|e| {
                        let v = v_f64(ctx, e)?;
                        if v.is_finite() && v > 0.0 {
                            Some(v)
                        } else {
                            ctx.err(
                                e.span().offset(),
                                format!("sense-ohm must be a positive number, not {v}"),
                            );
                            None
                        }
                    })
                    .map(Some);
            }
            "diag" => {
                shape(ctx, c, 1, &["jumper"], false);
                let pin = pin_arg(ctx, c);
                let j = opt_str(ctx, c, "jumper");
                diag = pin.zip(j).map(|(pin, jumper)| Some(Diag { pin, jumper }));
            }
            _ => unknown_child(ctx, "driver", c, "uart-bus, sense-ohm, diag"),
        }
    }
    Some(Driver {
        kind: kind?,
        uart: uart?,
        sense_ohm: sense?,
        diag: diag?,
    })
}

fn resource(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str) -> Option<ResourceKind> {
    Some(match ty {
        "stepper" => ResourceKind::Stepper(stepper(ctx, node)?),
        "heater" | "fan" => {
            shape(ctx, node, 1, &["pin", "connector", "active-low"], false);
            let pin = req_pin(ctx, node, "pin");
            let connector = opt_str(ctx, node, "connector");
            let al = opt_bool(ctx, node, "active-low");
            let p = PowerOutput {
                pin: pin?,
                connector: connector?,
                active_low: al?,
            };
            if ty == "heater" {
                ResourceKind::Heater(p)
            } else {
                ResourceKind::Fan(p)
            }
        }
        "thermistor" => {
            shape(ctx, node, 1, &["pin", "pullup-ohm"], true);
            let pin = req_pin(ctx, node, "pin");
            let pullup = req(ctx, node, "pullup-ohm").and_then(|e| v_pos_u32(ctx, e));
            let mut jumpers = Vec::new();
            for c in children(node) {
                if c.name().value() != "jumper" {
                    unknown_child(ctx, "thermistor", c, "jumper");
                    continue;
                }
                shape(ctx, c, 1, &["pullup-ohm"], false);
                let n = str_arg(ctx, c, 0, "the jumper name");
                let p = req(ctx, c, "pullup-ohm").and_then(|e| v_pos_u32(ctx, e));
                if let (Some(name), Some(pullup_ohm)) = (n, p) {
                    jumpers.push(PullupJumper { name, pullup_ohm });
                }
            }
            ResourceKind::Thermistor(Thermistor {
                pin: pin?,
                pullup_ohm: pullup?,
                jumpers,
            })
        }
        "input" => {
            shape(ctx, node, 1, &["pin", "pull", "filter", "connector"], false);
            let pin = req_pin(ctx, node, "pin");
            let pull = req(ctx, node, "pull").and_then(|e| {
                v_enum(
                    ctx,
                    e,
                    &[
                        ("none", Pull::None),
                        ("up-external", Pull::UpExternal),
                        ("down-external", Pull::DownExternal),
                    ],
                )
            });
            let filter = match prop(node, "filter") {
                None => Some(None),
                Some(e) => v_enum(ctx, e, &[("rc", Filter::Rc)]).map(Some),
            };
            let connector = opt_str(ctx, node, "connector");
            ResourceKind::Input(Input {
                pin: pin?,
                pull: pull?,
                filter: filter?,
                connector: connector?,
            })
        }
        "output" | "led" => {
            shape(ctx, node, 1, &["pin", "active-low"], false);
            let pin = req_pin(ctx, node, "pin");
            let al = opt_bool(ctx, node, "active-low");
            let o = DigitalOutput {
                pin: pin?,
                active_low: al?,
            };
            if ty == "led" {
                ResourceKind::Led(o)
            } else {
                ResourceKind::Output(o)
            }
        }
        "neopixel" => {
            shape(ctx, node, 1, &["pin"], false);
            ResourceKind::Neopixel {
                pin: req_pin(ctx, node, "pin")?,
            }
        }
        "eeprom" | "sd-card" | "accelerometer" | "rtd" => {
            let d = device(ctx, node, ty)?;
            match ty {
                "eeprom" => ResourceKind::Eeprom(d),
                "sd-card" => ResourceKind::SdCard(d),
                "accelerometer" => ResourceKind::Accelerometer(d),
                _ => ResourceKind::Rtd(d),
            }
        }
        _ => ResourceKind::Header(header(ctx, node)?),
    })
}

fn device(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str) -> Option<Device> {
    let mut props = vec!["kind", "spi-bus", "i2c-bus", "cs", "address", "connector"];
    if ty == "sd-card" {
        props.push("detect");
    }
    shape(ctx, node, 1, &props, ty == "rtd");
    let kind = if ty == "sd-card" {
        opt_str(ctx, node, "kind")
    } else {
        req_str(ctx, node, "kind").map(Some)
    };
    let off = node.span().offset();
    let bus = match (prop(node, "spi-bus"), prop(node, "i2c-bus")) {
        (Some(s), None) => {
            if let Some(a) = prop(node, "address") {
                ctx.err(
                    a.span().offset(),
                    "an SPI device takes `cs=`, not `address=`",
                );
            }
            let bus = v_str(ctx, s);
            let cs = req_pin(ctx, node, "cs");
            bus.zip(cs).map(|(bus, cs)| DeviceBus::Spi { bus, cs })
        }
        (None, Some(i)) => {
            if let Some(c) = prop(node, "cs") {
                ctx.err(
                    c.span().offset(),
                    "an I2C device takes `address=`, not `cs=`",
                );
            }
            let bus = v_str(ctx, i);
            let addr = req(ctx, node, "address").and_then(|e| v_int::<u8>(ctx, e));
            bus.zip(addr)
                .map(|(bus, address)| DeviceBus::I2c { bus, address })
        }
        _ => {
            ctx.err(
                off,
                format!("`{ty}` needs exactly one of `spi-bus=` or `i2c-bus=`"),
            );
            None
        }
    };
    let connector = opt_str(ctx, node, "connector");
    let detect = opt_str(ctx, node, "detect");
    let mut reference_ohm = Some(None);
    for c in children(node) {
        if c.name().value() == "reference-ohm" {
            shape(ctx, c, 1, &[], false);
            reference_ohm = arg(ctx, c, 0, "the resistance")
                .and_then(|e| v_int::<u32>(ctx, e))
                .map(Some);
        } else {
            unknown_child(ctx, ty, c, "reference-ohm");
        }
    }
    Some(Device {
        kind: kind?,
        bus: bus?,
        connector: connector?,
        detect: detect?,
        reference_ohm: reference_ohm?,
    })
}

fn header(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Header> {
    shape(ctx, node, 1, &[], true);
    let mut label = None;
    let mut pins: Vec<HeaderPin> = Vec::new();
    let mut ok = true;
    for c in children(node) {
        match c.name().value() {
            "label" => {
                if label.is_some() {
                    ctx.err(c.span().offset(), "duplicate `label`");
                }
                label = child_str(ctx, c);
            }
            "pin" => {
                shape(ctx, c, 2, &["label", "power", "gnd", "reset"], false);
                let Some(number) = arg(ctx, c, 0, "the pin number").and_then(|e| v_int(ctx, e))
                else {
                    ok = false;
                    continue;
                };
                if pins.iter().any(|p| p.number == number) {
                    ctx.err(c.span().offset(), format!("duplicate header pin {number}"));
                    ok = false;
                }
                let signal = c.entries().iter().filter(|e| e.name().is_none()).nth(1);
                let power = prop(c, "power");
                let gnd = prop(c, "gnd");
                let reset = prop(c, "reset");
                let count = [signal, power, gnd, reset]
                    .iter()
                    .filter(|x| x.is_some())
                    .count();
                if count != 1 {
                    ctx.err_help(
                        c.span().offset(),
                        format!("header pin {number} needs exactly one of an MCU pin, `power=`, `gnd=#true`, `reset=#true`"),
                        Some("for example `pin 3 \"PD6\" label=\"LCD-EN\"` or `pin 2 gnd=#true`"),
                    );
                    ok = false;
                    continue;
                }
                if prop(c, "label").is_some() && signal.is_none() {
                    ctx.err(c.span().offset(), "only signal pins take `label=`");
                }
                let kind = if let Some(s) = signal {
                    let pin = v_pin(ctx, s);
                    let label = opt_str(ctx, c, "label");
                    pin.zip(label)
                        .map(|(pin, label)| HeaderPinKind::Signal { pin, label })
                } else if let Some(p) = power {
                    v_str(ctx, p).map(HeaderPinKind::Power)
                } else {
                    let (e, k) = match gnd {
                        Some(g) => (g, HeaderPinKind::Gnd),
                        None => (reset?, HeaderPinKind::Reset),
                    };
                    match v_bool(ctx, e) {
                        Some(true) => Some(k),
                        Some(false) => {
                            ctx.err(e.span().offset(), "write `#true` or leave the pin out");
                            None
                        }
                        None => None,
                    }
                };
                match kind {
                    Some(kind) => pins.push(HeaderPin { number, kind }),
                    None => ok = false,
                }
            }
            _ => unknown_child(ctx, "header", c, "label, pin"),
        }
    }
    ok.then_some(Header { label, pins })
}
