// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Loader for Bullet board definition files (`<id>.board.kdl`).
//!
//! The format is specified in `docs/board-definition.md`. [`Board::load`]
//! parses a file (KDL v2), resolves its `based-on` chain, checks it and
//! returns the typed, resolved [`Board`]. Every problem is reported as a
//! [`Diagnostic`] with file, line and column.
//!
//! ```no_run
//! let board = bullet_board::Board::load("boards/btt-skr-mini-e3-v3.0.board.kdl")?;
//! println!("{} {:016x}", board.id, board.hash());
//! # Ok::<(), bullet_board::Error>(())
//! ```
//!
//! # Board hash
//!
//! [`Board::hash`] is computed over the *resolved model*, not the file text,
//! so comments, whitespace, number spelling (`8_000_000` vs `8000000`),
//! property order and the `based-on` split do not change it, while any fact
//! does. It is the first 8 bytes, read big-endian, of
//! `SHA-256("bullet-board-hash-v1\n" ++ json)`, where `json` is the compact
//! `serde_json` serialization of [`Board`] (fields in declaration order,
//! nodes of each kind in resolved order). The resolved order is the base's
//! order with replaced nodes kept in place and added nodes appended. Changing
//! the model types changes the hash, which is intended: the hash identifies
//! the board facts as this crate version understands them.
#![forbid(unsafe_code)]

pub mod device;
pub mod model;
mod parse;

pub use device::{Device, DeviceChoices, parse_jumper_setting};

use model::*;
use parse::{Ctx, Item, Top};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

/// Largest accepted `flash-kib` (16 MiB).
pub const MAX_FLASH_KIB: u32 = 16 * 1024;

/// Required alignment of a bootloader offset (the application start).
///
/// Conservative and family-independent: 2 KiB is the STM32G0 flash page and
/// a multiple of every Cortex-M vector-table alignment the boards use.
pub const APP_ALIGN: u32 = 2048;

/// Checks an MCU's flash layout: size in range, application offset aligned
/// and below the flash size.
pub fn check_flash(mcu: &Mcu) -> Result<(), String> {
    if !(1..=MAX_FLASH_KIB).contains(&mcu.flash_kib) {
        return Err(format!(
            "flash-kib {} is out of range (1..={MAX_FLASH_KIB})",
            mcu.flash_kib
        ));
    }
    let off = mcu.app_offset();
    if !off.is_multiple_of(APP_ALIGN) {
        return Err(format!(
            "bootloader offset {off:#x} is not a multiple of {APP_ALIGN:#x}"
        ));
    }
    if u64::from(off) >= u64::from(mcu.flash_kib) * 1024 {
        return Err(format!(
            "bootloader offset {off:#x} is not below the flash size ({} KiB)",
            mcu.flash_kib
        ));
    }
    Ok(())
}

/// Shows a search directory; an empty relative path is the current one.
fn show_dir(d: &Path) -> String {
    if d.as_os_str().is_empty() {
        ".".into()
    } else {
        d.display().to_string()
    }
}

/// The suffix every board file name carries.
pub const FILE_SUFFIX: &str = ".board.kdl";

// ------------------------------------------------------------------ errors

/// One problem in a board file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The file the problem is in.
    pub file: PathBuf,
    /// 1-based line and column, if the problem has a location.
    pub location: Option<(usize, usize)>,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub help: Option<String>,
}

impl Diagnostic {
    pub(crate) fn at(
        file: &Path,
        src: &str,
        offset: usize,
        message: String,
        help: Option<String>,
    ) -> Self {
        Diagnostic {
            file: file.to_path_buf(),
            location: Some(line_col(src, offset)),
            message,
            help,
        }
    }

    fn file(file: &Path, message: String, help: Option<String>) -> Self {
        Diagnostic {
            file: file.to_path_buf(),
            location: None,
            message,
            help,
        }
    }
}

fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let mut off = offset.min(src.len());
    while !src.is_char_boundary(off) {
        off -= 1;
    }
    let before = &src[..off];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.display())?;
        if let Some((l, c)) = self.location {
            write!(f, ":{l}:{c}")?;
        }
        write!(f, ": error: {}", self.message)?;
        if let Some(h) = &self.help {
            write!(f, "\n  help: {h}")?;
        }
        Ok(())
    }
}

/// All problems found while loading a board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub Vec<Diagnostic>);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, d) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

// ------------------------------------------------------------------ model

/// Where a node was defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// File.
    pub file: PathBuf,
    /// 1-based line.
    pub line: usize,
    /// 1-based column.
    pub column: usize,
}

impl Origin {
    fn diag(&self, message: String, help: Option<String>) -> Diagnostic {
        Diagnostic {
            file: self.file.clone(),
            location: Some((self.line, self.column)),
            message,
            help,
        }
    }
}

/// A resolved, validated board definition.
#[derive(Clone, Debug, Serialize)]
pub struct Board {
    /// Board id: the file stem (`btt-skr-mini-e3-v3.0`).
    pub id: String,
    /// The `board` node.
    pub info: BoardInfo,
    /// The `mcu` node.
    pub mcu: Mcu,
    /// Links to the host; the first is the default.
    pub links: Vec<Link>,
    /// Dedicated buses.
    pub buses: Vec<Bus>,
    /// Named resources (one namespace).
    pub resources: Vec<Resource>,
    /// User-selectable jumpers joining two references.
    pub jumpers: Vec<Join>,
    /// Fixed shared wiring joining two references (`shared` nodes).
    pub shared: Vec<Join>,
    #[serde(skip)]
    origins: HashMap<(&'static str, String), Origin>,
}

/// What a reference (`X`, `X.diag`, `EXP1.8`, `@PB9`) points at.
#[derive(Clone, Debug, PartialEq)]
pub enum Target<'a> {
    /// A whole resource (`X`, `HE0`).
    Resource(&'a Resource),
    /// A signal of a stepper (`X.step`, `X.dir`, `X.enable`, `X.diag`).
    StepperPin {
        /// The stepper resource.
        stepper: &'a Resource,
        /// `"step"`, `"dir"`, `"enable"` or `"diag"`.
        part: &'static str,
        /// The MCU pin.
        pin: &'a Pin,
    },
    /// A signal pin of a header (`EXP1.8`).
    HeaderPin {
        /// The header resource.
        header: &'a Resource,
        /// The pin entry.
        pin: &'a HeaderPin,
    },
    /// A bare MCU pin (`@PB9`).
    RawPin(Pin),
}

impl Target<'_> {
    /// The single MCU pin this target is, if it is one pin.
    pub fn pin(&self) -> Option<&Pin> {
        match self {
            Target::Resource(r) => r.kind.pin(),
            Target::StepperPin { pin, .. } => Some(pin),
            Target::HeaderPin { pin, .. } => match &pin.kind {
                HeaderPinKind::Signal { pin, .. } => Some(pin),
                _ => None,
            },
            Target::RawPin(p) => Some(p),
        }
    }
}

impl Board {
    /// Loads a board file, looking up bases in the file's own directory.
    pub fn load(path: impl AsRef<Path>) -> Result<Board, Error> {
        let path = path.as_ref();
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        Self::load_with_search_path(path, &[dir])
    }

    /// Loads a board file, looking up each `based-on` id as
    /// `<id>.board.kdl` in `search_path`, first match wins.
    pub fn load_with_search_path(
        path: impl AsRef<Path>,
        search_path: &[PathBuf],
    ) -> Result<Board, Error> {
        let path = path.as_ref();
        let id = board_id(path).map_err(|d| Error(vec![d]))?;
        let mut stack = Vec::new();
        let items = resolve(path, &id, search_path, &mut stack)?;
        build(id, items)
    }

    /// The stable board hash (see the crate docs for its definition).
    pub fn hash(&self) -> u64 {
        // Serializing plain data to a String cannot fail.
        let json = serde_json::to_string(self).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(b"bullet-board-hash-v1\n");
        h.update(json.as_bytes());
        let d = h.finalize();
        let mut b = [0u8; 8];
        b.copy_from_slice(&d[..8]);
        u64::from_be_bytes(b)
    }

    /// The resource with this name.
    pub fn resource(&self, name: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.name == name)
    }

    /// The bus with this node type (`"spi-bus"`, ...) and name.
    pub fn bus(&self, node_type: &str, name: &str) -> Option<&Bus> {
        self.buses
            .iter()
            .find(|b| b.name == name && b.kind.node_type() == node_type)
    }

    /// The first resource of type `led`, as the conventional status LED.
    pub fn status_led(&self) -> Option<(&Resource, &DigitalOutput)> {
        let named = |n: &str| {
            self.resources.iter().find_map(|r| match &r.kind {
                ResourceKind::Led(o) if n.is_empty() || r.name == n => Some((r, o)),
                _ => None,
            })
        };
        named("STATUS").or_else(|| named(""))
    }

    /// Where a node was defined (`node_type` as in the file, `name` empty for
    /// `board` and `mcu`).
    pub fn origin(&self, node_type: &str, name: &str) -> Option<&Origin> {
        self.origins
            .iter()
            .find(|((t, n), _)| *t == node_type && n == name)
            .map(|(_, o)| o)
    }

    /// Resolves a reference: the part of a printer-config reference after
    /// `<device>:` (`X`, `X.diag`, `EXP1.8`, `@PB9`).
    pub fn lookup(&self, reference: &str) -> Result<Target<'_>, String> {
        if let Some(p) = reference.strip_prefix('@') {
            return Pin::parse(p)
                .map(Target::RawPin)
                .ok_or_else(|| format!("`{p}` is not a well-formed MCU pin"));
        }
        let (name, part) = match reference.split_once('.') {
            Some((n, p)) => (n, Some(p)),
            None => (reference, None),
        };
        let r = self
            .resource(name)
            .ok_or_else(|| format!("no resource named `{name}`"))?;
        let Some(part) = part else {
            return Ok(Target::Resource(r));
        };
        match &r.kind {
            ResourceKind::Header(h) => {
                let n: u32 = part
                    .parse()
                    .map_err(|_| format!("`{name}` is a header; refer to its pins by number"))?;
                h.pins
                    .iter()
                    .find(|p| p.number == n)
                    .map(|pin| Target::HeaderPin { header: r, pin })
                    .ok_or_else(|| format!("header `{name}` has no pin {n}"))
            }
            ResourceKind::Stepper(s) => {
                let (part, pin) = match part {
                    "step" => ("step", Some(&s.step.pin)),
                    "dir" => ("dir", Some(&s.dir.pin)),
                    "enable" => ("enable", Some(&s.enable.pin)),
                    "diag" => (
                        "diag",
                        s.driver
                            .as_ref()
                            .and_then(|d| d.diag.as_ref())
                            .map(|d| &d.pin),
                    ),
                    _ => {
                        return Err(format!(
                            "stepper parts are step, dir, enable, diag; not `{part}`"
                        ));
                    }
                };
                let pin = pin.ok_or_else(|| format!("stepper `{name}` has no {part} pin"))?;
                Ok(Target::StepperPin {
                    stepper: r,
                    part,
                    pin,
                })
            }
            _ => Err(format!("{} `{name}` has no parts", r.kind.node_type())),
        }
    }
}

/// The board id of a path: its file name minus `.board.kdl`.
pub fn board_id(path: &Path) -> Result<String, Diagnostic> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match name.strip_suffix(FILE_SUFFIX) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => Err(Diagnostic::file(
            path,
            format!("board files are named `<id>{FILE_SUFFIX}`"),
            Some("the board id is the file name without `.board.kdl`".into()),
        )),
    }
}

// ------------------------------------------------------------------ resolve

/// An item with the file it came from.
struct Placed {
    item: Item,
    origin: Origin,
}

fn origin(file: &Path, src: &str, offset: usize) -> Origin {
    let (line, column) = line_col(src, offset);
    Origin {
        file: file.to_path_buf(),
        line,
        column,
    }
}

fn resolve(
    path: &Path,
    id: &str,
    search: &[PathBuf],
    stack: &mut Vec<String>,
) -> Result<Vec<Placed>, Error> {
    let src = std::fs::read_to_string(path).map_err(|e| {
        Error(vec![Diagnostic::file(
            path,
            format!("cannot read board file: {e}"),
            None,
        )])
    })?;
    let mut ctx = Ctx {
        file: path,
        src: &src,
        errors: Vec::new(),
    };
    let doc = parse::parse_file(&mut ctx);
    // Duplicate (type, name) within one file, removes included.
    let mut keys: HashMap<(String, Option<String>), usize> = HashMap::new();
    for it in &doc.items {
        if keys
            .insert((it.ty.to_string(), it.name.clone()), it.offset)
            .is_some()
        {
            let what = it
                .name
                .as_ref()
                .map_or(it.ty.to_string(), |n| format!("{} \"{n}\"", it.ty));
            ctx.err(it.offset, format!("duplicate {what} in this file"));
        }
    }
    for r in &doc.removes {
        if keys
            .insert((r.ty.clone(), Some(r.name.clone())), r.offset)
            .is_some()
        {
            ctx.err(
                r.offset,
                format!(
                    "{} \"{}\" is both defined and removed in this file",
                    r.ty, r.name
                ),
            );
        }
    }
    if doc.based_on.is_none()
        && let Some(r) = doc.removes.first()
    {
        ctx.err_help(
            r.offset,
            "`remove` needs a base",
            Some("add `based-on \"<id>\"` or delete this line"),
        );
    }
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }

    let mut result: Vec<Placed> = Vec::new();
    if let Some((base, off)) = &doc.based_on {
        if base == id || stack.contains(base) {
            let mut chain = stack.clone();
            chain.push(id.to_string());
            chain.push(base.clone());
            ctx.err(*off, format!("`based-on` cycle: {}", chain.join(" -> ")));
            return Err(Error(ctx.errors));
        }
        let file = format!("{base}{FILE_SUFFIX}");
        let Some(base_path) = search.iter().map(|d| d.join(&file)).find(|p| p.is_file()) else {
            let dirs: Vec<String> = search.iter().map(|d| show_dir(d)).collect();
            ctx.err(
                *off,
                format!(
                    "base board `{base}` not found (looked for {file} in {})",
                    dirs.join(", ")
                ),
            );
            return Err(Error(ctx.errors));
        };
        stack.push(id.to_string());
        result = resolve(&base_path, base, search, stack)?;
        stack.pop();
    }
    for r in &doc.removes {
        let pos = result
            .iter()
            .position(|p| p.item.ty == r.ty && p.item.name.as_deref() == Some(r.name.as_str()));
        match pos {
            Some(i) => {
                result.remove(i);
            }
            None => ctx.err_help(
                r.offset,
                format!(
                    "cannot remove {} \"{}\": the base has no such node",
                    r.ty, r.name
                ),
                Some("a stale `remove` usually means the base changed; delete this line"),
            ),
        }
    }
    for item in doc.items {
        let o = origin(path, &src, item.offset);
        let pos = result
            .iter()
            .position(|p| p.item.ty == item.ty && p.item.name == item.name);
        let placed = Placed { item, origin: o };
        match pos {
            Some(i) => result[i] = placed,
            None => result.push(placed),
        }
    }
    if ctx.errors.is_empty() {
        Ok(result)
    } else {
        Err(Error(ctx.errors))
    }
}

// ------------------------------------------------------------------ build + validate

fn build(id: String, items: Vec<Placed>) -> Result<Board, Error> {
    let mut info = None;
    let mut mcu = None;
    let mut b = Board {
        id,
        info: BoardInfo {
            name: String::new(),
            vendor: String::new(),
            revision: String::new(),
            constrained: false,
        },
        mcu: Mcu {
            chip: String::new(),
            hse_hz: None,
            bootloader: Bootloader::None,
            flash_kib: 0,
            swd: None,
        },
        links: Vec::new(),
        buses: Vec::new(),
        resources: Vec::new(),
        jumpers: Vec::new(),
        shared: Vec::new(),
        origins: HashMap::new(),
    };
    let mut errs = Vec::new();
    let mut first_origin = None;
    for Placed { item, origin } in items {
        first_origin.get_or_insert_with(|| origin.clone());
        let name = item.name.clone().unwrap_or_default();
        // Resources share one namespace across their node types.
        if let Top::Resource(r) = &item.top
            && let Some(prev) = b.resources.iter().find(|p| p.name == r.name)
        {
            errs.push(origin.diag(
                format!(
                    "resource name `{}` is already used by a {}",
                    r.name,
                    prev.kind.node_type()
                ),
                Some("resource names share one namespace per board".into()),
            ));
        }
        b.origins.insert((item.ty, name), origin);
        match item.top {
            Top::Board(i) => info = Some(i),
            Top::Mcu(m) => mcu = Some(m),
            Top::Link(l) => b.links.push(l),
            Top::Bus(x) => b.buses.push(x),
            Top::Resource(r) => b.resources.push(r),
            Top::Jumper(j) => b.jumpers.push(j),
            Top::Shared(j) => b.shared.push(j),
        }
    }
    let file_origin = first_origin.unwrap_or(Origin {
        file: PathBuf::new(),
        line: 1,
        column: 1,
    });
    match info {
        Some(i) => b.info = i,
        None => errs.push(file_origin.diag("missing `board` node".into(), None)),
    }
    match mcu {
        Some(m) => b.mcu = m,
        None => errs.push(file_origin.diag(
            "missing `mcu` node".into(),
            Some("every board needs `mcu \"<chip>\" { ... }`".into()),
        )),
    }
    if !errs.is_empty() {
        return Err(Error(errs));
    }
    validate(&b, &mut errs);
    if errs.is_empty() {
        Ok(b)
    } else {
        Err(Error(errs))
    }
}

fn validate(b: &Board, errs: &mut Vec<Diagnostic>) {
    let o = |t: &'static str, n: &str| -> Origin {
        b.origins
            .get(&(t, n.to_string()))
            .cloned()
            .unwrap_or(Origin {
                file: PathBuf::new(),
                line: 0,
                column: 0,
            })
    };
    let mut err = |orig: Origin, msg: String, help: Option<&str>| {
        errs.push(orig.diag(msg, help.map(Into::into)));
    };

    // mcu: flash layout.
    if let Err(e) = check_flash(&b.mcu) {
        err(o("mcu", ""), e, None);
    }

    // TMC2209 UART addresses: 0..=3, unique per bus.
    let mut addrs: HashMap<(&str, u8), &str> = HashMap::new();
    for r in &b.resources {
        if let ResourceKind::Stepper(s) = &r.kind
            && let Some(d) = &s.driver
            && let Some(u) = &d.uart
        {
            if d.kind == DriverKind::Tmc2209 && u.address > 3 {
                err(
                    o("stepper", &r.name),
                    format!(
                        "stepper `{}`: TMC2209 address {} is not 0..=3",
                        r.name, u.address
                    ),
                    None,
                );
            }
            if let Some(prev) = addrs.insert((u.bus.as_str(), u.address), &r.name) {
                err(
                    o("stepper", &r.name),
                    format!(
                        "stepper `{}`: address {} on uart-bus `{}` is already used by `{prev}`",
                        r.name, u.address, u.bus
                    ),
                    None,
                );
            }
        }
    }

    // Jumper names are one namespace across their three declaration places.
    let mut seen_j: Vec<&str> = Vec::new();
    for n in b.jumper_names() {
        if seen_j.contains(&n) {
            err(
                o("mcu", ""),
                format!(
                    "jumper name `{n}` is declared twice (jumper node, link termination or thermistor jumper)"
                ),
                None,
            );
        }
        seen_j.push(n);
    }
    if b.links.is_empty() {
        err(
            o("mcu", ""),
            "a board needs at least one `link`".into(),
            Some("for example `link \"usb\" { usb dp=\"PA12\" dm=\"PA11\" }`"),
        );
    }

    // References to buses, jumpers and resources.
    let jumper_names: Vec<&str> = b.jumpers.iter().map(|j| j.name.as_str()).collect();
    for r in &b.resources {
        let ty = r.kind.node_type();
        match &r.kind {
            ResourceKind::Stepper(s) => {
                if let Some(d) = &s.driver {
                    if let Some(u) = &d.uart
                        && b.bus("uart-bus", &u.bus).is_none()
                    {
                        err(
                            o(ty, &r.name),
                            format!("stepper `{}`: no uart-bus named `{}`", r.name, u.bus),
                            None,
                        );
                    }
                    if let Some(j) = d.diag.as_ref().and_then(|d| d.jumper.as_ref())
                        && !jumper_names.contains(&j.as_str())
                    {
                        err(
                            o(ty, &r.name),
                            format!("stepper `{}`: no jumper named `{j}`", r.name),
                            Some("declare it with `jumper \"<name>\" connects=... to=...`"),
                        );
                    }
                }
            }
            ResourceKind::Eeprom(d)
            | ResourceKind::SdCard(d)
            | ResourceKind::Accelerometer(d)
            | ResourceKind::Rtd(d) => {
                let (bt, bn) = match &d.bus {
                    DeviceBus::Spi { bus, .. } => ("spi-bus", bus),
                    DeviceBus::I2c { bus, .. } => ("i2c-bus", bus),
                };
                if b.bus(bt, bn).is_none() {
                    err(
                        o(ty, &r.name),
                        format!("{ty} `{}`: no {bt} named `{bn}`", r.name),
                        None,
                    );
                }
                if let Some(det) = &d.detect
                    && !matches!(
                        b.resource(det).map(|x| &x.kind),
                        Some(ResourceKind::Input(_))
                    )
                {
                    err(
                        o(ty, &r.name),
                        format!("{ty} `{}`: detect=`{det}` is not an `input`", r.name),
                        None,
                    );
                }
            }
            _ => {}
        }
    }

    // Jumper / shared ends resolve to single pins.
    let mut declared: Vec<Pin> = Vec::new();
    for (ty, list) in [("jumper", &b.jumpers), ("shared", &b.shared)] {
        for j in list {
            let mut pins = Vec::new();
            for end in [&j.connects, &j.to] {
                match b.lookup(end) {
                    Ok(t) => match t.pin() {
                        Some(p) => pins.push(p.clone()),
                        None => err(
                            o(ty, &j.name),
                            format!("{ty} `{}`: `{end}` is not a single pin", j.name),
                            None,
                        ),
                    },
                    Err(e) => err(o(ty, &j.name), format!("{ty} `{}`: {e}", j.name), None),
                }
            }
            if let [a, c] = pins.as_slice() {
                if a == c {
                    declared.push(a.clone());
                } else if ty == "shared" {
                    err(
                        o(ty, &j.name),
                        format!(
                            "shared `{}` joins {a} and {c}; a shared path is one MCU pin",
                            j.name
                        ),
                        None,
                    );
                }
            }
        }
    }

    // Pin conflicts. Header pins are aliases and never conflict.
    let mut users: BTreeMap<Pin, Vec<(String, Origin)>> = BTreeMap::new();
    let mut add = |pin: &Pin, who: String, orig: Origin| {
        users.entry(pin.clone()).or_default().push((who, orig));
    };
    // Links may overlap each other: an image is built with exactly one.
    let is_link = |w: &str| w.starts_with("link `");
    if let Some(s) = &b.mcu.swd {
        add(&s.swdio, "mcu swdio".into(), o("mcu", ""));
        add(&s.swclk, "mcu swclk".into(), o("mcu", ""));
    }
    for l in &b.links {
        let lo = o("link", &l.name);
        let n = &l.name;
        match &l.kind {
            LinkKind::Usb { dp, dm } => {
                add(dp, format!("link `{n}` dp"), lo.clone());
                add(dm, format!("link `{n}` dm"), lo);
            }
            LinkKind::Can { rx, tx, .. } => {
                add(rx, format!("link `{n}` rx"), lo.clone());
                add(tx, format!("link `{n}` tx"), lo);
            }
            LinkKind::Uart(u) => {
                for (p, w) in [(&u.tx, "tx"), (&u.rx, "rx")] {
                    if let Some(p) = p {
                        add(p, format!("link `{n}` {w}"), lo.clone());
                    }
                }
            }
        }
    }
    for bus in &b.buses {
        let ty = bus.kind.node_type();
        let bo = o(ty, &bus.name);
        let n = &bus.name;
        let pins: Vec<(&Pin, &str)> = match &bus.kind {
            BusKind::Uart { pins, .. } => [(&pins.tx, "tx"), (&pins.rx, "rx")]
                .into_iter()
                .filter_map(|(p, w)| p.as_ref().map(|p| (p, w)))
                .collect(),
            BusKind::Spi {
                sck, miso, mosi, ..
            } => vec![(sck, "sck"), (miso, "miso"), (mosi, "mosi")],
            BusKind::I2c { scl, sda, .. } => vec![(scl, "scl"), (sda, "sda")],
        };
        for (p, w) in pins {
            add(p, format!("{ty} `{n}` {w}"), bo.clone());
        }
    }
    for r in &b.resources {
        let ro = o(r.kind.node_type(), &r.name);
        let n = &r.name;
        match &r.kind {
            ResourceKind::Stepper(s) => {
                add(&s.step.pin, format!("{n}.step"), ro.clone());
                add(&s.dir.pin, format!("{n}.dir"), ro.clone());
                add(&s.enable.pin, format!("{n}.enable"), ro.clone());
                if let Some(d) = s.driver.as_ref().and_then(|d| d.diag.as_ref()) {
                    add(&d.pin, format!("{n}.diag"), ro);
                }
            }
            ResourceKind::Eeprom(d)
            | ResourceKind::SdCard(d)
            | ResourceKind::Accelerometer(d)
            | ResourceKind::Rtd(d) => {
                if let DeviceBus::Spi { cs, .. } = &d.bus {
                    add(cs, format!("{n} cs"), ro);
                }
            }
            ResourceKind::Header(_) => {}
            k => {
                if let Some(p) = k.pin() {
                    add(p, n.clone(), ro);
                }
            }
        }
    }
    for (pin, us) in users {
        let all_links = us.iter().all(|(w, _)| is_link(w));
        if us.len() > 1 && !all_links && !declared.contains(&pin) {
            let names: Vec<&str> = us.iter().map(|(w, _)| w.as_str()).collect();
            err(
                us[1].1.clone(),
                format!("MCU pin {pin} is used by {}", names.join(" and ")),
                Some(
                    "if the board really shares this pin, declare it with `jumper \"<name>\" \
                     connects=\"<a>\" to=\"<b>\"` (user-selectable) or `shared \"<name>\" \
                     connects=\"<a>\" to=\"<b>\"` (fixed wiring)",
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests;
