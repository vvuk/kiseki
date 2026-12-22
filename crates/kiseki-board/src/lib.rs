// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Loader for Kiseki board definition files (`<id>.board.kdl`).
//!
//! The format is specified in `docs/board-definition.md`. [`Board::load`]
//! parses a file (KDL v2), resolves its `based-on` chain (the files' trees
//! merged, `kiseki_kdl::merge_layer`), checks it and
//! returns the typed, resolved [`Board`]. Every problem is reported as a
//! [`Diagnostic`] with file, line and column.
//!
//! ```no_run
//! let board = kiseki_board::Board::load("configs/boards/btt-skr-mini-e3-v3.0.board.kdl")?;
//! println!("{} {:016x}", board.id, board.hash());
//! # Ok::<(), kiseki_board::Error>(())
//! ```
//!
//! # Board hash
//!
//! [`Board::hash`] is computed over the *resolved model*, not the file text,
//! so comments, whitespace, number spelling (`8_000_000` vs `8000000`),
//! property order and the `based-on` split do not change it, while any fact
//! does. It is the first 8 bytes, read big-endian, of
//! `SHA-256("kiseki-board-hash-v1\n" ++ json)`, where `json` is the compact
//! `serde_json` serialization of [`Board`] (fields in declaration order,
//! nodes of each kind in resolved order). The resolved order is the base's
//! order with merged nodes kept in place and added nodes appended. Changing
//! the model types changes the hash, which is intended: the hash identifies
//! the board facts as this crate version understands them.
//!
//! # Bases
//!
//! A `based-on "<id>"` base is looked for as `<id>.board.kdl` in the
//! caller's board search path first, in order, then beside the file that
//! names it ([`Board::load_with_search_path`]); the first such file not
//! already in the chain wins, so a board earlier in the search path
//! overrides a shipped base of the same id, and an override may itself be
//! based on the id it overrides (it builds on the next file of that id).
//! With no search path ([`Board::load`], the firmware build scripts) only
//! the file beside is looked at. Where a base was found is in
//! [`Board::bases`]; a base that hides another file of its id is a
//! warning. The hash does not depend on where a base was found. A chain
//! of more than [`MAX_BASED_ON_DEPTH`] bases is an error.
#![forbid(unsafe_code)]

pub mod build_options;
pub mod build_target;
pub mod build_word;
pub mod device;
mod inputs;
pub mod model;
mod parse;
pub mod timers;

/// The board file's schema files (`schema/board.schema.kdl`), name and
/// text: the
/// vocabulary as data for the Setup editor (`kiseki_kdl::schema`), held
/// against the parser by the tests in `schema_tests`.
pub const SCHEMA: &[(&str, &str)] = &[(
    "board.schema.kdl",
    include_str!("../schema/board.schema.kdl"),
)];
#[cfg(test)]
mod schema_tests;

pub use device::{Device, DeviceChoices, parse_jumper_setting};
pub use inputs::{InputSlot, MAX_INPUTS};
pub use parse::i2c_speed_khz;

use model::*;
use parse::{Ctx, Item, Top};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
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
    if mcu.is_linux() {
        return if mcu.flash_kib == 0 && mcu.bootloader == model::Bootloader::None {
            Ok(())
        } else {
            Err("a process on the Linux host has no flash and no bootloader".into())
        };
    }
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

pub use kiseki_kdl::{Diagnostic, Error, Origin};

// ------------------------------------------------------------------ model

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
    /// Eddy-current probes fitted to the board (`eddy-probe`; at most one).
    /// Left out of the serialization when empty, so boards without one keep
    /// their hash.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub eddy_probes: Vec<BoardEddyProbe>,
    #[serde(skip)]
    origins: HashMap<(&'static str, String), Origin>,
    /// Problems that do not stop the board from loading (a `remove` of a
    /// node the same file defined). Not part of the hash.
    #[serde(skip)]
    pub warnings: Vec<Diagnostic>,
    /// The `based-on` bases, in chain order (the file's own base first),
    /// each with where it was found. Not part of the hash: the hash is of
    /// the content, not of where it came from.
    #[serde(skip)]
    pub bases: Vec<BaseFile>,
}

/// A `based-on` base of a loaded board and where it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseFile {
    /// The base's id.
    pub id: String,
    /// The board file whose `based-on` names it.
    pub named_by: PathBuf,
    /// The file used.
    pub file: PathBuf,
    /// The other files of this id the lookup found after it (later in the
    /// search, or beside the naming file), not used.
    pub shadowed: Vec<PathBuf>,
}

impl BaseFile {
    /// Whether the file used is beside the file that names it (where a
    /// load with no search path finds it too).
    pub fn beside(&self) -> bool {
        canon(&dir_of(&self.file)) == canon(&dir_of(&self.named_by))
    }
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
    /// Loads a board file with no search path: each `based-on` base is
    /// looked for beside the file that names it only. The firmware build
    /// scripts load their board this way.
    pub fn load(path: impl AsRef<Path>) -> Result<Board, Error> {
        Self::load_with_search_path(path, &[])
    }

    /// Loads a board file, looking up each `based-on` id as
    /// `<id>.board.kdl` in `search_path` first, in order, then beside the
    /// file that names it; the first file found that is not already in
    /// the chain wins (module docs, "Bases").
    pub fn load_with_search_path(
        path: impl AsRef<Path>,
        search_path: &[PathBuf],
    ) -> Result<Board, Error> {
        Self::load_with_overrides(path, search_path, &kiseki_kdl::Overrides::default())
    }

    /// [`Board::load_with_search_path`] with drafts read in place of files
    /// (the file itself or a base); a draft counts as an existing file when
    /// a base is looked for.
    pub fn load_with_overrides(
        path: impl AsRef<Path>,
        search_path: &[PathBuf],
        overrides: &kiseki_kdl::Overrides,
    ) -> Result<Board, Error> {
        let path = path.as_ref();
        let id = board_id(path).map_err(|d| Error(vec![d]))?;
        let mut found = Found::default();
        let (items, warnings) = resolve(path, &id, search_path, overrides, &mut found)?;
        let mut variant_dirs = search_path.to_vec();
        variant_dirs.push(dir_of(path));
        let mut b = build(id, items, &variant_dirs)?;
        b.warnings = warnings;
        b.bases = found.bases;
        let fw = firmware_timer_warnings(&b);
        b.warnings.extend(fw);
        Ok(b)
    }

    /// [`Board::effective_with_search_path`] with no search path (bases
    /// beside the files that name them, as [`Board::load`]).
    pub fn effective(path: impl AsRef<Path>) -> Result<String, Error> {
        Self::effective_with_search_path(path, &[])
    }

    /// The merged board file of `path` (its `based-on` chain merged,
    /// `remove`s applied, bases looked up as
    /// [`Board::load_with_search_path`] does) as KDL text, each line with a
    /// `// file:line` comment of where it was written
    /// (`ks-device board check --effective`). Only the reading and the
    /// merge run. Saved as `<id>.board.kdl` it loads to the same board
    /// (the same hash) with no search path: `ks-fw` hands it to the
    /// firmware build script when the base it resolves is not the one
    /// beside the file.
    pub fn effective_with_search_path(
        path: impl AsRef<Path>,
        search_path: &[PathBuf],
    ) -> Result<String, Error> {
        let path = path.as_ref();
        let id = board_id(path).map_err(|d| Error(vec![d]))?;
        let dir = dir_of(path);
        let mut map = kiseki_kdl::SourceMap::new();
        let mut layers = Vec::new();
        read_files(
            path,
            &id,
            search_path,
            &kiseki_kdl::Overrides::default(),
            &mut Found::default(),
            &mut map,
            &mut layers,
        )?;
        let mut ctx = Ctx::with_map(map.clone());
        let mut merged = Vec::new();
        for layer in layers {
            kiseki_kdl::merge_layer(
                &mut ctx,
                &parse::MERGE_RULES,
                &mut merged,
                layer,
                "the base",
            );
        }
        if !ctx.errors.is_empty() {
            return Err(Error(ctx.errors));
        }
        let show_file =
            |f: &Path| -> String { f.strip_prefix(&dir).unwrap_or(f).display().to_string() };
        let body = kiseki_kdl::effective::render(
            &merged,
            &kiseki_kdl::effective::Render {
                map: &map,
                show_file: &show_file,
                rewrite: &|_, _, _, _| None,
            },
        );
        Ok(format!(
            "// The effective board file of {}:\n\
             // its `based-on` chain merged into one, `remove`s applied\n\
             // (`ks-device board check --effective`). Each line ends with the\n\
             // file and line that wrote it. Saved as {id}{FILE_SUFFIX}, it loads to\n\
             // the same board.\n\
             format-version 1\n{body}",
            path.display()
        ))
    }

    /// The files [`Board::load`] reads for the board file at `path` (no
    /// search path: what the firmware build script reads).
    pub fn files(path: impl AsRef<Path>) -> Result<Vec<PathBuf>, Error> {
        Self::files_with_search_path(path, &[])
    }

    /// The files [`Board::load_with_search_path`] reads for the board file
    /// at `path`: the file itself, then its `based-on` base, that base's
    /// base and so on. Fails as the load fails on an unreadable or
    /// malformed file of the chain.
    pub fn files_with_search_path(
        path: impl AsRef<Path>,
        search_path: &[PathBuf],
    ) -> Result<Vec<PathBuf>, Error> {
        let path = path.as_ref();
        let id = board_id(path).map_err(|d| Error(vec![d]))?;
        let mut found = Found::default();
        resolve(
            path,
            &id,
            search_path,
            &kiseki_kdl::Overrides::default(),
            &mut found,
        )?;
        Ok(found.files)
    }

    /// The stable board hash (see the crate docs for its definition).
    pub fn hash(&self) -> u64 {
        // Serializing plain data to a String cannot fail.
        let json = serde_json::to_string(self).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(b"kiseki-board-hash-v1\n");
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

    /// Firmware motor index of stepper `name`: its position among the
    /// `stepper` nodes in resolved order (docs/board-definition.md).
    pub fn motor_index(&self, name: &str) -> Option<u8> {
        self.resources
            .iter()
            .filter(|r| matches!(r.kind, ResourceKind::Stepper(_)))
            .position(|r| r.name == name)
            .and_then(|i| u8::try_from(i).ok())
    }

    /// Firmware input index of input `name`: its position among the
    /// `input` nodes in resolved order.
    pub fn input_index(&self, name: &str) -> Option<u8> {
        self.resources
            .iter()
            .filter(|r| matches!(r.kind, ResourceKind::Input(_)))
            .position(|r| r.name == name)
            .and_then(|i| u8::try_from(i).ok())
    }

    /// Whether the board brings `pin` out on a `header`. A pin on none may
    /// be driven by something the board file only describes in words.
    pub fn on_header(&self, pin: &str) -> bool {
        self.resources.iter().any(|r| match &r.kind {
            ResourceKind::Header(h) => h.pins.iter().any(
                |p| matches!(&p.kind, HeaderPinKind::Signal { pin: x, .. } if x.as_str() == pin),
            ),
            _ => false,
        })
    }

    /// The steppers in firmware motor order.
    pub fn steppers(&self) -> impl Iterator<Item = (&Resource, &Stepper)> {
        self.resources.iter().filter_map(|r| match &r.kind {
            ResourceKind::Stepper(s) => Some((r, s)),
            _ => None,
        })
    }

    /// Firmware index of a `heater` / `pwm-output` / `thermistor` resource: its
    /// position among the resources of that node type in resolved board
    /// order (heater i, PWM output i, ADC channel i).
    pub fn thermal_index(&self, name: &str) -> Option<u8> {
        let r = self.resource(name)?;
        let ty = r.kind.node_type();
        if !matches!(ty, "heater" | "pwm-output" | "thermistor") {
            return None;
        }
        self.resources
            .iter()
            .filter(|x| x.kind.node_type() == ty)
            .position(|x| x.name == name)
            .and_then(|i| u8::try_from(i).ok())
    }

    /// The inputs in firmware input order.
    pub fn inputs(&self) -> impl Iterator<Item = (&Resource, &Input)> {
        self.resources.iter().filter_map(|r| match &r.kind {
            ResourceKind::Input(i) => Some((r, i)),
            _ => None,
        })
    }

    /// The bus with this node type (`"spi-bus"`, ...) and name.
    pub fn bus(&self, node_type: &str, name: &str) -> Option<&Bus> {
        self.buses
            .iter()
            .find(|b| b.name == name && b.kind.node_type() == node_type)
    }

    /// The Linux host's device node (`/dev/spidev1.0`) of accelerometer
    /// `resource` on a board that is that host.
    pub fn spidev_node(&self, resource: &str) -> Option<PathBuf> {
        let ResourceKind::Accelerometer(a) = &self.resource(resource)?.kind else {
            return None;
        };
        let model::DeviceBus::Spi { bus, cs } = &a.bus else {
            return None;
        };
        let BusKind::Spidev { number } = self.bus("spi-bus", bus)?.kind else {
            return None;
        };
        Some(format!("/dev/spidev{number}.{}", cs.chip_select()?).into())
    }

    /// The status LED: the `led` named "STATUS", else the first `led`.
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

    /// The node type of the named node `name` (names are unique per board),
    /// or `"MCU pin"` for an MCU pin name; `None` if nothing has that name.
    pub fn kind_of(&self, name: &str) -> Option<&'static str> {
        if name.is_empty() {
            return None;
        }
        self.origins
            .keys()
            .find(|(_, n)| n == name)
            .map(|(t, _)| *t)
            .or_else(|| Pin::parse(name).map(|_| "MCU pin"))
    }

    /// The message for a reference to `name` that needed a `wanted` (node
    /// type, or a description such as "resource") and found something else
    /// or nothing: names resolve alone, the kind is still checked.
    pub fn wrong_kind(&self, name: &str, wanted: &str) -> String {
        match self.kind_of(name) {
            Some("MCU pin") => format!(
                "`{name}` is an MCU pin, not {}; a raw pin is written `@{name}`",
                kiseki_kdl::a_kind(wanted)
            ),
            Some(found) => format!(
                "`{name}` is {} on board {}, not {}",
                kiseki_kdl::a_kind(found),
                self.id,
                kiseki_kdl::a_kind(wanted)
            ),
            None => format!("board {} has no {wanted} named `{name}`", self.id),
        }
    }

    /// `" (`name` is a <kind>)"` when `name` names something on this board,
    /// else empty: appended to a "has no <kind> `name`" message.
    pub fn found(&self, name: &str) -> String {
        self.kind_of(name).map_or(String::new(), |k| {
            format!(" (`{name}` is {})", kiseki_kdl::a_kind(k))
        })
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
            .ok_or_else(|| self.wrong_kind(name, "resource"))?;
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
                    "comm" => ("comm", s.driver.as_ref().and_then(|d| d.comm_pin.as_ref())),
                    _ => {
                        return Err(format!(
                            "stepper parts are step, dir, enable, diag, comm; not `{part}`"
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

/// What resolving a board's `based-on` chain found: the files read (the
/// board file first, then each base), the bases and the warnings of the
/// lookup.
#[derive(Default)]
struct Found {
    files: Vec<PathBuf>,
    /// Canonical paths of `files`, to skip a file already in the chain.
    canon: Vec<PathBuf>,
    /// The ids of the chain so far, for a cycle's message.
    ids: Vec<String>,
    bases: Vec<BaseFile>,
    warnings: Vec<Diagnostic>,
}

/// The most `based-on` links a board's chain may have (a board file, its
/// base, that file's base ...): a deeper chain is an error, for every
/// caller. The shipped boards have one. The limit keeps the loader's
/// recursion small whoever writes the files.
pub const MAX_BASED_ON_DEPTH: usize = 16;

/// A path for comparing files: canonical when it exists, else normalized
/// (a draft that is not on disk yet).
fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| kiseki_kdl::normalize_path(p))
}

/// The directory of a board file (`.` for a bare file name).
fn dir_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Load `path` and its base chain: each file read and checked alone
/// ([`parse::file_head`]), the trees merged base first
/// (`kiseki_kdl::merge_layer`), then the typed parse once on the merged
/// document. Returns the items and the warnings (the base lookup's, then
/// the layering's).
fn resolve(
    path: &Path,
    id: &str,
    search: &[PathBuf],
    overrides: &kiseki_kdl::Overrides,
    found: &mut Found,
) -> Result<(Vec<Placed>, Vec<Diagnostic>), Error> {
    let mut map = kiseki_kdl::SourceMap::new();
    let mut layers = Vec::new();
    read_files(path, id, search, overrides, found, &mut map, &mut layers)?;
    let mut ctx = Ctx::with_map(map);
    let mut merged = Vec::new();
    for layer in layers {
        kiseki_kdl::merge_layer(
            &mut ctx,
            &parse::MERGE_RULES,
            &mut merged,
            layer,
            "the base",
        );
    }
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }
    let items = parse::parse_items(&mut ctx, &merged);
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }
    let placed = items
        .into_iter()
        .map(|item| Placed {
            origin: ctx.origin(item.offset),
            item,
        })
        .collect();
    let mut warnings = std::mem::take(&mut found.warnings);
    warnings.extend(ctx.warnings);
    Ok((placed, warnings))
}

/// Read `path` into `map`, its base chain first, and push each file's layer
/// to `layers` in merge order (the root base first). `found` gets each file
/// read, the file itself before its base, and each base.
///
/// A `based-on` id is looked for as `<id>.board.kdl` in `search`, in
/// order, then beside `path`; the first such file that is not already in
/// the chain is the base. So a board may name its own id as its base when
/// another file of that id comes after it (an override of a shipped
/// board builds on the shipped one); when every file of the id is in the
/// chain already, it is a cycle.
fn read_files(
    path: &Path,
    id: &str,
    search: &[PathBuf],
    overrides: &kiseki_kdl::Overrides,
    found: &mut Found,
    map: &mut kiseki_kdl::SourceMap,
    layers: &mut Vec<Vec<kdl::KdlNode>>,
) -> Result<(), Error> {
    found.files.push(path.to_path_buf());
    found.canon.push(canon(path));
    found.ids.push(id.to_string());
    let src = overrides.read_to_string(path).map_err(|e| {
        Error(vec![Diagnostic::file(
            path,
            format!("cannot read board file: {e}"),
            None,
        )])
    })?;
    let mut doc = map.parse(path, &src).map_err(Error)?;
    let base = map.files().last().map_or(0, |f| f.base);
    let mut ctx = Ctx::with_map(map.clone());
    let (based_on, layer) = parse::file_head(&mut ctx, std::mem::take(doc.nodes_mut()), base);
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }
    if let Some((base, off)) = &based_on {
        if found.files.len() > MAX_BASED_ON_DEPTH {
            ctx.err(
                *off,
                format!(
                    "`based-on` chain too long: more than {MAX_BASED_ON_DEPTH} bases \
                     (the limit is {MAX_BASED_ON_DEPTH}; `{base}` would be one more)"
                ),
            );
            return Err(Error(ctx.errors));
        }
        let file = format!("{base}{FILE_SUFFIX}");
        let beside = dir_of(path);
        let places: Vec<&PathBuf> = search.iter().chain(std::iter::once(&beside)).collect();
        // Every file of this id, in search order, each once.
        let mut candidates: Vec<(PathBuf, PathBuf)> = Vec::new();
        for d in &places {
            let p = d.join(&file);
            if overrides.is_file(&p) {
                let c = canon(&p);
                if !candidates.iter().any(|(_, k)| *k == c) {
                    candidates.push((p, c));
                }
            }
        }
        let in_chain = |c: &PathBuf| found.canon.contains(c);
        let Some(at) = candidates.iter().position(|(_, c)| !in_chain(c)) else {
            if candidates.is_empty() {
                let mut dirs: Vec<String> = Vec::new();
                for d in &places {
                    let s = show_dir(d);
                    if !dirs.contains(&s) {
                        dirs.push(s);
                    }
                }
                ctx.err(
                    *off,
                    format!(
                        "base board `{base}` not found (looked for {file} in {})",
                        dirs.join(", ")
                    ),
                );
            } else {
                let mut chain = found.ids.clone();
                chain.push(base.clone());
                ctx.err_help(
                    *off,
                    format!("`based-on` cycle: {}", chain.join(" -> ")),
                    Some(
                        "a board may be based on its own id only when another file of that id \
                         comes later in the board search (an override of a shipped board)",
                    ),
                );
            }
            return Err(Error(ctx.errors));
        };
        let base_path = candidates[at].0.clone();
        let shadowed: Vec<PathBuf> = candidates[at + 1..]
            .iter()
            .filter(|(_, c)| !in_chain(c))
            .map(|(p, _)| p.clone())
            .collect();
        if !shadowed.is_empty() {
            let others: Vec<String> = shadowed.iter().map(|p| p.display().to_string()).collect();
            ctx.warn(
                *off,
                format!(
                    "base board `{base}` also exists in {}; using {}",
                    others.join(", "),
                    base_path.display()
                ),
                Some(
                    "the first file of the id in the board search wins, then the one beside \
                     the board file; remove or rename the copy you do not mean",
                ),
            );
            found.warnings.append(&mut ctx.warnings);
        }
        found.bases.push(BaseFile {
            id: base.clone(),
            named_by: path.to_path_buf(),
            file: base_path.clone(),
            shadowed,
        });
        read_files(&base_path, base, search, overrides, found, map, layers)?;
    }
    layers.push(layer);
    Ok(())
}

// ------------------------------------------------------------------ build + validate

fn build(id: String, items: Vec<Placed>, search: &[PathBuf]) -> Result<Board, Error> {
    let mut info = None;
    let mut mcu = None;
    let mut b = Board {
        id: id.clone(),
        info: BoardInfo {
            name: String::new(),
            vendor: String::new(),
            revision: String::new(),
            constrained: false,
            simulated: false,
            placeholder: None,
        },
        mcu: Mcu {
            chip: String::new(),
            hse_hz: None,
            bootloader: Bootloader::None,
            flash_kib: 0,
            swd: None,
            tick_in_ram: None,
            katapult_baud: None,
        },
        links: Vec::new(),
        buses: Vec::new(),
        resources: Vec::new(),
        jumpers: Vec::new(),
        shared: Vec::new(),
        eddy_probes: Vec::new(),
        origins: HashMap::new(),
        warnings: Vec::new(),
        bases: Vec::new(),
    };
    // One namespace per board (user decision 2026-12-02): every named node,
    // and the MCU pin names, which references name alone too.
    let named: Vec<kiseki_kdl::NamedNode<'_>> = items
        .iter()
        .filter_map(|p| {
            Some(kiseki_kdl::NamedNode {
                ty: p.item.ty,
                name: p.item.name.as_deref()?,
                origin: &p.origin,
            })
        })
        .collect();
    let mut errs = kiseki_kdl::check_namespace(&named, "board", |n| {
        Pin::parse(n).map(|_| "an MCU pin name".to_string())
    });
    drop(named);
    let mut first_origin = None;
    for Placed { item, origin } in items {
        first_origin.get_or_insert_with(|| origin.clone());
        let name = item.name.clone().unwrap_or_default();
        b.origins.insert((item.ty, name), origin);
        match item.top {
            Top::Board(i) => info = Some(i),
            Top::Mcu(m) => mcu = Some(m),
            Top::Link(l) => b.links.push(l),
            Top::Bus(x) => b.buses.push(x),
            Top::Resource(r) => b.resources.push(r),
            Top::Jumper(j) => b.jumpers.push(j),
            Top::Shared(j) => b.shared.push(j),
            Top::EddyProbe(p) => b.eddy_probes.push(*p),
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
        None => {
            // Sibling files `<id>-<chip>.board.kdl` are the variants of an abstract base.
            let mut variants: Vec<String> = search
                .iter()
                .filter_map(|d| std::fs::read_dir(d).ok())
                .flat_map(|rd| rd.filter_map(Result::ok))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|n| n.strip_suffix(FILE_SUFFIX).map(str::to_string))
                .filter(|n| n.starts_with(&format!("{id}-")))
                .collect();
            variants.sort();
            variants.dedup();
            let list = if variants.is_empty() {
                format!("`{id}-<chip>`")
            } else {
                variants
                    .iter()
                    .map(|v| format!("`{v}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            errs.push(file_origin.diag(
                "missing `mcu` node".into(),
                Some(format!("every board needs `mcu \"<chip>\" {{ ... }}`; a file without one is an abstract base: name one of its MCU variants instead: {list}")),
            ));
        }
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

/// Every string of `v` that is a well-formed pin name.
fn collect_pin_names(v: &serde_json::Value, out: &mut Vec<Pin>) {
    match v {
        serde_json::Value::String(s) => out.extend(Pin::parse(s)),
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_pin_names(x, out)),
        serde_json::Value::Object(m) => m.values().for_each(|x| collect_pin_names(x, out)),
        _ => {}
    }
}

impl Board {
    /// The origin of node `t` named `n` (the file's start when unknown).
    fn origin_of(&self, t: &'static str, n: &str) -> Origin {
        self.origins
            .get(&(t, n.to_string()))
            .cloned()
            .unwrap_or(Origin {
                file: PathBuf::new(),
                line: 0,
                column: 0,
            })
    }

    /// Every on-board use of each MCU pin, with where it is written: SWD,
    /// each link's pins, each bus's pins, each resource's pins. Header
    /// pins are aliases, not uses. The board's pin-conflict check reads it.
    fn pin_uses(&self) -> BTreeMap<Pin, Vec<(String, Origin)>> {
        let o = |t: &'static str, n: &str| self.origin_of(t, n);
        let mut users: BTreeMap<Pin, Vec<(String, Origin)>> = BTreeMap::new();
        let mut add = |pin: &Pin, who: String, orig: Origin| {
            users.entry(pin.clone()).or_default().push((who, orig));
        };
        if let Some(s) = &self.mcu.swd {
            add(&s.swdio, "mcu swdio".into(), o("mcu", ""));
            add(&s.swclk, "mcu swclk".into(), o("mcu", ""));
        }
        for l in &self.links {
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
                LinkKind::Process => {}
                LinkKind::Uart(u) => {
                    for (p, w) in [(&u.tx, "tx"), (&u.rx, "rx")] {
                        if let Some(p) = p {
                            add(p, format!("link `{n}` {w}"), lo.clone());
                        }
                    }
                }
            }
        }
        for bus in &self.buses {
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
                BusKind::Spidev { .. } => vec![],
                BusKind::I2c { scl, sda, .. } => vec![(scl, "scl"), (sda, "sda")],
            };
            for (p, w) in pins {
                add(p, format!("{ty} `{n}` {w}"), bo.clone());
            }
        }
        for r in &self.resources {
            let ro = o(r.kind.node_type(), &r.name);
            let n = &r.name;
            match &r.kind {
                ResourceKind::Stepper(s) => {
                    add(&s.step.pin, format!("{n}.step"), ro.clone());
                    add(&s.dir.pin, format!("{n}.dir"), ro.clone());
                    add(&s.enable.pin, format!("{n}.enable"), ro.clone());
                    if let Some(p) = s.driver.as_ref().and_then(|d| d.comm_pin.as_ref()) {
                        add(p, format!("{n}.comm"), ro.clone());
                    }
                    if let Some(p) = s
                        .driver
                        .as_ref()
                        .and_then(|d| d.spi.as_ref())
                        .and_then(|s| s.cs.as_ref())
                    {
                        add(p, format!("{n} cs"), ro.clone());
                    }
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
                ResourceKind::LoadCell(l) => {
                    add(&l.sck, format!("{n} sck"), ro.clone());
                    add(&l.dout, format!("{n} dout"), ro);
                }
                ResourceKind::Header(_) => {}
                k => {
                    if let Some(p) = k.pin() {
                        add(p, n.clone(), ro);
                    }
                }
            }
        }
        users
    }

    /// Each MCU pin the board names, with its users (as the pin-conflict
    /// check names them: `X.step`, `link `usb` dp`, `HE0`) and the header
    /// pins that are aliases of it (`EXP1.3`), in pin order.
    pub fn pin_map(&self) -> Vec<PinUsers> {
        let mut m: BTreeMap<Pin, PinUsers> = BTreeMap::new();
        for (pin, us) in self.pin_uses() {
            m.insert(
                pin.clone(),
                PinUsers {
                    pin,
                    users: us.into_iter().map(|(w, _)| w).collect(),
                    aliases: Vec::new(),
                },
            );
        }
        for r in &self.resources {
            if let ResourceKind::Header(h) = &r.kind {
                for p in &h.pins {
                    if let HeaderPinKind::Signal { pin, .. } = &p.kind {
                        m.entry(pin.clone())
                            .or_insert_with(|| PinUsers {
                                pin: pin.clone(),
                                users: Vec::new(),
                                aliases: Vec::new(),
                            })
                            .aliases
                            .push(format!("{}.{}", r.name, p.number));
                    }
                }
            }
        }
        m.into_values().collect()
    }
}

/// One MCU pin of a board and who uses it ([`Board::pin_map`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinUsers {
    /// The MCU pin.
    pub pin: Pin,
    /// Its on-board users; more than one is a conflict unless all are
    /// links or a `jumper` or `shared` names the pin. The check accepts
    /// every user of such a pin, not only the two the declaration joins.
    pub users: Vec<String>,
    /// Header pins wired to it (`EXP1.3`).
    pub aliases: Vec<String>,
}

/// Warnings for timer channels the board names that exist on the pin but
/// that the firmware does not drive for that use with its default build
/// options (`timers::pwm_refusal`, `timers::led_refusal`: TIM2 is the
/// device tick, ...). Not errors: the channel is a fact of the chip, and a
/// build option can leave it unused (`hardware-pwm "off"`, `neopixel
/// "off"`). Channels the chip table refuses are errors of [`validate`].
fn firmware_timer_warnings(b: &Board) -> Vec<Diagnostic> {
    let chip = b.mcu.chip.as_str();
    let mut out = Vec::new();
    for r in &b.resources {
        match &r.kind {
            ResourceKind::PwmOutput(f) => {
                let Some(p) = f.pwm.as_ref().filter(|p| !p.slice) else {
                    continue;
                };
                let Ok(af) = timers::resolve(chip, f.pin.as_str(), p.timer, p.channel) else {
                    continue;
                };
                let c = timers::TimerChannel {
                    timer: p.timer,
                    channel: p.channel,
                    af,
                    n: false,
                };
                if let Some(why) = timers::pwm_refusal(chip, &c) {
                    out.push(b.origin_of("pwm-output", &r.name).diag(
                        format!(
                            "pwm-output `{}`: {}: {why}; the firmware build refuses this `pwm=` unless it is built with `hardware-pwm \"off\"`",
                            r.name,
                            c.name()
                        ),
                        Some("choose another timer channel of the pin, or leave `pwm=` out (software PWM)".into()),
                    ));
                }
            }
            ResourceKind::Neopixel {
                pin,
                timer: Some(t),
            } => {
                let Ok(af) = timers::resolve_output(chip, pin.as_str(), t.timer, t.channel, t.n)
                else {
                    continue;
                };
                let c = timers::TimerChannel {
                    timer: t.timer,
                    channel: t.channel,
                    af,
                    n: t.n,
                };
                if let Some(why) = timers::led_refusal(chip, &c) {
                    out.push(b.origin_of("neopixel", &r.name).diag(
                        format!(
                            "neopixel `{}`: {}: the firmware does not drive the LED line from it: {why}",
                            r.name,
                            c.name()
                        ),
                        Some("choose another timer output of the pin, or build without the chain (`neopixel \"off\"`)".into()),
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

/// What only a board that is the Linux host has (`mcu "linux"`): the
/// `process` link, `spidev` buses and `CS<n>` pins; and what such a board may
/// have: those, and an accelerometer.
fn validate_linux(
    b: &Board,
    o: &dyn Fn(&'static str, &str) -> Origin,
    err: &mut dyn FnMut(Origin, String, Option<&str>),
) {
    const ONLY: &str = "it is for a board that is the Linux host itself (`mcu \"linux\"`)";
    let linux = b.mcu.is_linux();
    for l in &b.links {
        if linux != (l.kind == LinkKind::Process) {
            err(
                o("link", &l.name),
                if linux {
                    format!(
                        "link `{}`: `mcu \"linux\"` has only a `process` link",
                        l.name
                    )
                } else {
                    format!("link `{}` is a `process` link: {ONLY}", l.name)
                },
                None,
            );
        }
    }
    for x in &b.buses {
        let ty = x.kind.node_type();
        if linux != matches!(x.kind, BusKind::Spidev { .. }) {
            err(
                o(ty, &x.name),
                if linux {
                    format!(
                        "{ty} `{}`: a bus of `mcu \"linux\"` is an spi-bus with `peripheral=\"spidev<number>\"`",
                        x.name
                    )
                } else {
                    format!("{ty} `{}` is a spidev bus: {ONLY}", x.name)
                },
                None,
            );
        }
    }
    if linux {
        let mut numbers = Vec::new();
        for x in &b.buses {
            if let BusKind::Spidev { number } = x.kind {
                if numbers.contains(&number) {
                    err(
                        o("spi-bus", &x.name),
                        format!("spi-bus `{}`: spidev{number} is declared twice", x.name),
                        None,
                    );
                }
                numbers.push(number);
            }
        }
        let mut nodes = Vec::new();
        for r in &b.resources {
            if let Some(n) = b.spidev_node(&r.name) {
                if nodes.contains(&n) {
                    err(
                        o("accelerometer", &r.name),
                        format!(
                            "accelerometer `{}`: {} already has a sensor",
                            r.name,
                            n.display()
                        ),
                        None,
                    );
                }
                nodes.push(n);
            }
            let spi = match &r.kind {
                ResourceKind::Accelerometer(d) => match &d.bus {
                    model::DeviceBus::Spi { cs, .. } => cs.chip_select().is_some(),
                    model::DeviceBus::I2c { .. } => true,
                },
                _ => {
                    err(
                        o(r.kind.node_type(), &r.name),
                        format!(
                            "{} `{}`: a board that is the Linux host has accelerometers only",
                            r.kind.node_type(),
                            r.name
                        ),
                        None,
                    );
                    continue;
                }
            };
            if !spi {
                err(
                    o(r.kind.node_type(), &r.name),
                    format!(
                        "accelerometer `{}`: `cs=` on a spidev bus is its chip select, `CS<number>`",
                        r.name
                    ),
                    Some("`/dev/spidev1.0` is `cs=\"CS0\"` on `peripheral=\"spidev1\"`"),
                );
            }
        }
    } else {
        for (pin, users) in b.pin_uses() {
            if pin.chip_select().is_some()
                && let Some((who, at)) = users.first()
            {
                err(
                    at.clone(),
                    format!("{who}: `{pin}` is a spidev chip select: {ONLY}"),
                    None,
                );
            }
        }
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

    // Katapult's own UART rate needs a UART to talk to Katapult on.
    if let Some(baud) = b.mcu.katapult_baud
        && !b.links.iter().any(|l| matches!(l.kind, LinkKind::Uart(_)))
    {
        err(
            o("mcu", ""),
            format!("`bootloader \"katapult\" baud={baud}`: the board has no UART link"),
            Some(
                "`baud=` is the rate Katapult runs its UART at, for a board flashed over a UART; remove it",
            ),
        );
    }

    validate_linux(b, &o, &mut err);

    // Pin names are in the chip's own notation: `P<port><n>` on an STM32,
    // `GPIO<n>` (0..=29) and the USB pins on an RP2040. A name of the
    // other family would otherwise map to a wrong pin in the firmware
    // tables. Every pin of the board is a string equal to a pin name in
    // its serialization (node names cannot be pin names).
    if let Some(family) = build_target::ChipFamily::of_chip(&b.mcu.chip) {
        let mut names = Vec::new();
        if let Ok(v) = serde_json::to_value(b) {
            collect_pin_names(&v, &mut names);
        }
        names.sort();
        names.dedup();
        for pin in names {
            if !pin.fits(family) {
                err(
                    o("mcu", ""),
                    format!("pin `{pin}` does not exist on the {}", b.mcu.chip),
                    Some(if family == build_target::ChipFamily::Rp2040 {
                        "an RP2040 has `GPIO0` to `GPIO29` and `USB_DP`/`USB_DM`"
                    } else {
                        "an STM32 pin is written `P<port><n>`, for example \"PB13\""
                    }),
                );
            }
        }
    }

    // A CAN link: a controller of the chip on an STM32; on an RP2040, which
    // has none, the firmware's own on PIO1.
    for l in &b.links {
        let LinkKind::Can { periph, rx, tx } = &l.kind else {
            continue;
        };
        let rp = build_target::ChipFamily::of_chip(&b.mcu.chip)
            == Some(build_target::ChipFamily::Rp2040);
        if (rp && periph != "PIO1") || (!rp && periph.starts_with("PIO")) {
            err(
                o("link", &l.name),
                format!(
                    "link `{}`: `{periph}` is no CAN controller of the {}",
                    l.name, b.mcu.chip
                ),
                Some(if rp {
                    "the RP2040 has none; the firmware is one on its second PIO block: `can \"PIO1\" rx=\"GPIO<n>\" tx=\"GPIO<n>\"`"
                } else {
                    "`PIO1` is the RP2040's; an STM32 has for example \"FDCAN1\" or \"CAN1\""
                }),
            );
        }
        for pin in [rx, tx] {
            if rp && !pin.as_str().starts_with("GPIO") {
                err(
                    o("link", &l.name),
                    format!("link `{}`: `{pin}` cannot carry CAN", l.name),
                    Some("CAN RX and TX are two of `GPIO0` to `GPIO29`"),
                );
            }
        }
    }

    // `normal="steady"` only means something on the status LED.
    let status = b.status_led().map(|(r, _)| r.name.as_str());
    for r in &b.resources {
        if let ResourceKind::Led(l) = &r.kind
            && l.steady
            && Some(r.name.as_str()) != status
        {
            err(
                o("led", &r.name),
                format!(
                    "led `{}`: `normal=\"steady\"` is only for the status LED (the led named \"STATUS\", else the first led)",
                    r.name
                ),
                None,
            );
        }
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

    // Eddy probes: at most one, on an i2c-bus of this board.
    for (i, p) in b.eddy_probes.iter().enumerate() {
        if i > 0 {
            err(
                o("eddy-probe", &p.name),
                format!(
                    "eddy-probe `{}`: a board has at most one eddy-probe",
                    p.name
                ),
                None,
            );
        }
        match b.buses.iter().find(|x| x.name == p.bus) {
            Some(Bus {
                kind: BusKind::I2c { .. },
                ..
            }) => {}
            Some(x) => err(
                o("eddy-probe", &p.name),
                format!(
                    "eddy-probe `{}`: bus `{}` is {}, not an i2c-bus",
                    p.name,
                    p.bus,
                    kiseki_kdl::a_kind(x.kind.node_type())
                ),
                None,
            ),
            None => {
                let i2c: Vec<&str> = b
                    .buses
                    .iter()
                    .filter(|x| matches!(x.kind, BusKind::I2c { .. }))
                    .map(|x| x.name.as_str())
                    .collect();
                err(
                    o("eddy-probe", &p.name),
                    format!(
                        "eddy-probe `{}`: {}",
                        p.name,
                        b.wrong_kind(&p.bus, "i2c-bus")
                    ),
                    Some(&format!(
                        "{}i2c buses: {}",
                        kiseki_kdl::did_you_mean(&p.bus, i2c.iter().copied()),
                        if i2c.is_empty() {
                            "none".into()
                        } else {
                            i2c.join(", ")
                        }
                    )),
                );
            }
        }
    }

    // Addressable LED data lines: the timer output exists on the pin.
    for r in &b.resources {
        if let ResourceKind::Neopixel {
            pin,
            timer: Some(t),
        } = &r.kind
            && let Err(e) =
                timers::resolve_output(&b.mcu.chip, pin.as_str(), t.timer, t.channel, t.n)
        {
            err(
                o("neopixel", &r.name),
                format!("neopixel `{}`: {e}", r.name),
                None,
            );
        }
    }

    // Hardware PWM: the channel exists on the pin (chip table; on an
    // RP2040 the pin's slice channel by formula), one `pwm-output` per
    // channel, one frequency per timer or slice.
    let mut chans: HashMap<(bool, u8, u8), &str> = HashMap::new();
    let mut freqs: HashMap<(bool, u8), (u32, &str)> = HashMap::new();
    for r in &b.resources {
        if let ResourceKind::PwmOutput(f) = &r.kind
            && let Some(p) = &f.pwm
        {
            let checked = if p.slice {
                timers::resolve_slice(&b.mcu.chip, f.pin.as_str(), p.timer, p.channel)
            } else {
                timers::resolve(&b.mcu.chip, f.pin.as_str(), p.timer, p.channel).map(|_| ())
            };
            if let Err(e) = checked {
                err(
                    o("pwm-output", &r.name),
                    format!("pwm-output `{}`: {e}", r.name),
                    None,
                );
            }
            if let Some(prev) = chans.insert((p.slice, p.timer, p.channel), &r.name) {
                err(
                    o("pwm-output", &r.name),
                    format!(
                        "pwm-output `{}`: {} is already the PWM channel of pwm-output `{prev}`",
                        r.name,
                        p.name()
                    ),
                    None,
                );
            }
            match freqs.get(&(p.slice, p.timer)) {
                Some((hz, prev)) if *hz != p.hz => err(
                    o("pwm-output", &r.name),
                    format!(
                        "pwm-output `{}`: `pwm-hz={}` on {}, which pwm-output `{prev}` runs at {hz} Hz (one frequency per {})",
                        r.name,
                        p.hz,
                        p.unit(),
                        if p.slice { "slice" } else { "timer" }
                    ),
                    None,
                ),
                Some(_) => {}
                None => {
                    freqs.insert((p.slice, p.timer), (p.hz, &r.name));
                }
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
                            format!("stepper `{}`: {}", r.name, b.wrong_kind(&u.bus, "uart-bus")),
                            None,
                        );
                    }
                    if let Some(sp) = &d.spi
                        && b.bus("spi-bus", &sp.bus).is_none()
                    {
                        err(
                            o(ty, &r.name),
                            format!("stepper `{}`: {}", r.name, b.wrong_kind(&sp.bus, "spi-bus")),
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
                        format!("{ty} `{}`: {}", r.name, b.wrong_kind(bn, bt)),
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
    let users = b.pin_uses();
    // Links may overlap each other: an image is built with exactly one.
    let is_link = |w: &str| w.starts_with("link `");
    for (pin, us) in users {
        let all_links = us.iter().all(|(w, _)| is_link(w));
        // A chip select belongs to its bus: `validate_linux` checks those.
        let select = pin.chip_select().is_some();
        if us.len() > 1 && !all_links && !select && !declared.contains(&pin) {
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
#[cfg(test)]
mod tests_bases;
#[cfg(test)]
mod tests_build;
#[cfg(test)]
mod tests_rp2040;
