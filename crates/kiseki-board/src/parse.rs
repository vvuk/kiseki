// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One file: KDL text to typed top-level items. No cross-file or
//! cross-node checks happen here, only the shape of each node.

use crate::model::*;
pub(crate) use kiseki_kdl::Ctx;
use kiseki_kdl::kdl::{KdlEntry, KdlNode, KdlValue};
use kiseki_kdl::*;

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
    EddyProbe(Box<BoardEddyProbe>),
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

/// Node types that carry a name argument (identified by type and name
/// when layered).
pub(crate) const NAMED_TYPES: &[&str] = &[
    "link",
    "uart-bus",
    "spi-bus",
    "i2c-bus",
    "stepper",
    "heater",
    "pwm-output",
    "thermistor",
    "input",
    "output",
    "led",
    "neopixel",
    "eeprom",
    "sd-card",
    "accelerometer",
    "rtd",
    "load-cell",
    "header",
    "jumper",
    "shared",
    "eddy-probe",
];

const TOP_TYPES: &str = "format-version, based-on, remove, board, mcu, link, uart-bus, spi-bus, \
     i2c-bus, stepper, heater, pwm-output, thermistor, input, output, led, neopixel, eeprom, sd-card, \
     accelerometer, rtd, load-cell, header, jumper, shared, eddy-probe";

/// The board file's layering rules (`kiseki_kdl::merge_layer`): the named
/// top-level types, and the repeated children of the vocabulary, keyed by
/// their first argument. The board vocabulary has no list children.
pub(crate) const MERGE_RULES: MergeRules = MergeRules {
    top_named: NAMED_TYPES,
    keyed: &[
        ("thermistor", "jumper"),
        ("header", "pin"),
        ("stepper", "also-connector"),
    ],
    lists: &[],
    kinds: &[],
    whole: &[],
    replaced: &[],
    opaque: &[],
    overlay: false,
};

/// A file's own lines, checked and taken out before the merge:
/// `format-version` (required) and `based-on` (at most one, first). Returns
/// the base id with its offset and the file's layer (its other nodes, in
/// file order). `base` is the file's base offset.
pub(crate) fn file_head(
    ctx: &mut Ctx<'_>,
    nodes: Vec<KdlNode>,
    base: usize,
) -> (Option<(String, usize)>, Vec<KdlNode>) {
    let mut based_on = None;
    let mut based_on_seen = false;
    let mut layer = Vec::new();
    let mut format_version_seen = false;
    let mut only_head = true;
    for node in nodes {
        let off = node.span().offset();
        let ty = node.name().value();
        if matches!(ty, "format-version" | "based-on") && node.ty().is_some() {
            ctx.err(off, "type annotations are not used in this file format");
        }
        match ty {
            "format-version" => {
                shape(ctx, &node, 1, &[], false);
                if format_version_seen {
                    ctx.err(off, "duplicate `format-version`");
                }
                format_version_seen = true;
                if let Some(e) = arg(ctx, &node, 0, "the format version") {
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
                shape(ctx, &node, 1, &[], false);
                if based_on_seen {
                    ctx.err(off, "`based-on` may appear only once");
                } else if !only_head {
                    ctx.err(
                        off,
                        "`based-on` must come before every node except `format-version`",
                    );
                }
                based_on_seen = true;
                if let Some(s) = str_arg(ctx, &node, 0, "the base board id") {
                    let plain = !s.is_empty()
                        && s != "."
                        && s != ".."
                        && !s.contains(['/', '\\', ':'])
                        && !s.ends_with(".board.kdl");
                    if plain {
                        based_on.get_or_insert((s, off));
                    } else {
                        ctx.err_help(
                            off,
                            format!("`based-on \"{s}\"` is not a plain board id"),
                            Some("give the base's id (its file stem), not a path; bases are found in the search path"),
                        );
                    }
                }
            }
            _ => {
                only_head = false;
                if ty == "remove"
                    && node
                        .entries()
                        .iter()
                        .find(|e| e.name().is_none())
                        .and_then(|e| e.value().as_string())
                        == Some("fan")
                {
                    ctx.err_help(
                        off,
                        "cannot remove nodes of type `fan`",
                        Some(format!("{OLD_FAN_HINT}: `remove pwm-output \"<name>\"`")),
                    );
                    continue;
                }
                layer.push(node);
            }
        }
    }
    if !format_version_seen {
        ctx.err_help(
            base,
            "missing `format-version`",
            Some("start the file with `format-version 1`"),
        );
    }
    (based_on, layer)
}

/// The typed parse of the merged top-level nodes (every file's
/// `format-version` and `based-on` taken out, every `remove` applied).
pub(crate) fn parse_items(ctx: &mut Ctx<'_>, nodes: &[KdlNode]) -> Vec<Item> {
    nodes.iter().filter_map(|n| parse_top(ctx, n)).collect()
}

/// The hint for the board resource keyword `fan`, renamed `pwm-output`
/// (ksk-m0d6, no alias), as a node and in `remove`.
const OLD_FAN_HINT: &str =
    "a board's PWM outputs are `pwm-output`s (`fan` is a printer-config role placed on one)";

fn parse_top(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Item> {
    let off = node.span().offset();
    let raw_ty = node.name().value();
    let (ty, name, top) = match raw_ty {
        "board" => {
            let has_args = node.entries().iter().any(|e| e.name().is_none());
            if has_args {
                ctx.err_help(
                    off,
                    "`board` takes no arguments",
                    Some("the board id is the file stem (`<id>.board.kdl`)"),
                );
            }
            // Arguments are refused above; `0` when there are none (the same
            // check) tells the vocabulary recorder that `board` takes none.
            shape(ctx, node, if has_args { usize::MAX } else { 0 }, &[], true);
            ("board", None, Top::Board(board(ctx, node)?))
        }
        "mcu" => {
            shape(ctx, node, 1, &[], true);
            ("mcu", None, Top::Mcu(mcu(ctx, node)?))
        }
        _ => {
            let ty = NAMED_TYPES.iter().copied().find(|t| *t == raw_ty);
            let Some(ty) = ty else {
                kiseki_kdl::recorder::unknown_child(ctx, node, TOP_TYPES);
                ctx.err_help(
                    node.name().span().offset(),
                    format!("unknown node `{raw_ty}`"),
                    Some(if raw_ty == "fan" {
                        format!("{OLD_FAN_HINT}: write `pwm-output \"FAN0\" ...`")
                    } else {
                        format!(
                            "{}top-level nodes are: {TOP_TYPES}",
                            did_you_mean(raw_ty, TOP_TYPES.split(", "))
                        )
                    }),
                );
                return None;
            };
            let name = name_arg(ctx, node)?;
            let top = match ty {
                "link" => {
                    shape(ctx, node, 1, &[], true);
                    Top::Link(link(ctx, node, &name)?)
                }
                "uart-bus" | "spi-bus" | "i2c-bus" => Top::Bus(bus(ctx, node, ty, &name)?),
                "eddy-probe" => Top::EddyProbe(Box::new(eddy_probe(ctx, node, &name)?)),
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

/// A board `eddy-probe`: the node line (name, `bus=`) and the child names.
/// Values are not read here (one parser for them, in `kiseki-config`).
fn eddy_probe(ctx: &mut Ctx<'_>, node: &KdlNode, name: &str) -> Option<BoardEddyProbe> {
    shape(ctx, node, 1, &["bus"], true);
    let bus = req_str(ctx, node, "bus")?;
    let mut ok = true;
    let mut seen = Vec::new();
    let mut canon = Vec::new();
    let (mut held, mut clock) = (None, None);
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            ok = false;
            continue;
        }
        let cn = c.name().value();
        if !BOARD_EDDY_PROBE_CHILDREN.contains(&cn) {
            ok = false;
            if matches!(cn, "i2c-khz" | "i2c-internal-pull-ups") {
                ctx.err_help(
                    c.name().span().offset(),
                    format!("`{cn}` moved to the bus"),
                    Some(format!(
                        "write it on the `i2c-bus \"{bus}\"` node as `{}`",
                        if cn == "i2c-khz" {
                            "speed-khz"
                        } else {
                            "internal-pull-ups"
                        }
                    )),
                );
            } else if PRINTER_EDDY_PROBE_CHILDREN.contains(&cn) {
                ctx.err_help(
                    c.name().span().offset(),
                    format!("`{cn}` is a printer setting, not a board fact"),
                    Some("put it in the printer config's eddy-probe node (`eddy-probe \"<name>\" from=\"<device>:<board probe>\" { ... }`)"),
                );
            } else {
                unknown_child(ctx, "eddy-probe", c, &BOARD_EDDY_PROBE_CHILDREN.join(", "));
            }
            continue;
        }
        match cn {
            "hold" => {
                held = hold(ctx, c);
                ok &= held.is_some();
            }
            "clock-out" => {
                clock = clock_out(ctx, c);
                ok &= clock.is_some();
            }
            _ => canon.push(canonical_node(c)),
        }
    }
    ok.then(|| BoardEddyProbe {
        name: name.to_string(),
        bus,
        children: canon,
        hold: held,
        clock_out: clock,
        source: BoardNodeSource {
            map: ctx.source_map(),
            node: node.clone(),
        },
    })
}

/// The printer config's eddy-probe children that are not board facts, for a
/// pointed message (the full set lives in `kiseki-config`).
const PRINTER_EDDY_PROBE_CHILDREN: &[&str] = &[
    "fin-divider",
    "fref-divider",
    "drive-current",
    "sample-rate",
    "settle-us",
    "deglitch",
    "trigger-samples",
    "far-flags",
    "offset",
    "home-trigger-height",
    "safe-start-offset",
    "home-max-approach",
    "calibration-xy",
    "calibration",
    "calibrate",
    "tap",
];

/// A child in a form independent of formatting and comments: its name, then
/// each entry (`key=value` or `value`) as KDL prints the value.
fn canonical_node(c: &KdlNode) -> String {
    let mut s = c.name().value().to_string();
    for e in c.entries() {
        s.push(' ');
        if let Some(n) = e.name() {
            s.push_str(n.value());
            s.push('=');
        }
        s.push_str(&e.value().to_string());
    }
    s
}

// ------------------------------------------------------------------ shape

// ------------------------------------------------------------------ values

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

fn pin_arg(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Pin> {
    let e = arg(ctx, node, 0, "an MCU pin")?;
    v_pin(ctx, e)
}

fn req_pin(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<Pin> {
    let e = req(ctx, node, key)?;
    v_pin(ctx, e)
}

fn opt_pin(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<Option<Pin>> {
    match prop(node, key) {
        None => Some(None),
        Some(e) => v_pin(ctx, e).map(Some),
    }
}

// ------------------------------------------------------------------ nodes

fn board(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<BoardInfo> {
    let (mut name, mut vendor, mut revision, mut constrained) = (None, None, None, Some(false));
    let mut simulated = Some(false);
    let mut placeholder = Some(None);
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
            "simulated" => {
                shape(ctx, c, 1, &[], false);
                simulated = arg(ctx, c, 0, "#true or #false").and_then(|e| v_bool(ctx, e));
            }
            "placeholder" => placeholder = child_str(ctx, c).map(Some),
            _ => unknown_child(
                ctx,
                "board",
                c,
                "name, vendor, revision, constrained, simulated, placeholder",
            ),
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
        simulated: simulated?,
        placeholder: placeholder?,
    })
}

fn mcu(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Mcu> {
    let chip = str_arg(ctx, node, 0, "the chip name");
    let (mut hse, mut boot, mut flash, mut swd) = (Some(None), None, None, Some(None));
    let mut tick_in_ram = Some(None);
    let mut katapult_baud = Some(None);
    let mut seen = Vec::new();
    let linux = chip.as_deref() == Some(LINUX_CHIP);
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        if linux {
            ctx.err(
                c.span().offset(),
                format!(
                    "`mcu \"linux\"` takes no `{}`: the device is a process on the Linux host",
                    c.name().value()
                ),
            );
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
                shape(ctx, c, 1, &["offset", "baud"], false);
                let kind = str_arg(ctx, c, 0, "the bootloader kind");
                katapult_baud = bootloader_baud(ctx, c, kind.as_deref());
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
            "tick-in-ram" => {
                shape(ctx, c, 1, &[], false);
                tick_in_ram = arg(ctx, c, 0, "#true or #false")
                    .and_then(|e| v_bool(ctx, e))
                    .map(Some);
            }
            _ => unknown_child(
                ctx,
                "mcu",
                c,
                "hse-hz, bootloader, flash-kib, swd, tick-in-ram",
            ),
        }
    }
    if linux {
        return seen.is_empty().then(|| Mcu {
            chip: LINUX_CHIP.to_string(),
            hse_hz: None,
            bootloader: Bootloader::None,
            flash_kib: 0,
            swd: None,
            tick_in_ram: None,
            katapult_baud: None,
        });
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
            Some(
                "as the board ships: `bootloader \"<kind>\" offset=0x2000` when a bootloader (Katapult, the vendor's) stays at the flash start and the image goes after it; `bootloader \"none\"` when the image starts at the flash start (written by a debug probe, it overwrites any bootloader there)",
            ),
        );
    }
    Some(Mcu {
        chip: chip?,
        hse_hz: hse?,
        bootloader: boot?,
        flash_kib: flash?,
        swd: swd?,
        tick_in_ram: tick_in_ram?,
        katapult_baud: katapult_baud?,
    })
}

/// `baud=` on the `bootloader` node: the rate Katapult runs its UART at,
/// only on `bootloader "katapult"` (whether the board has a UART link is
/// checked with the whole board). `Some(None)`: not given.
fn bootloader_baud(ctx: &mut Ctx<'_>, c: &KdlNode, kind: Option<&str>) -> Option<Option<u32>> {
    use crate::build_options::{UART_BAUD_MAX, UART_BAUD_MIN};
    let Some(e) = prop(c, "baud") else {
        return Some(None);
    };
    if kind.is_some_and(|k| k != "katapult") {
        ctx.err_help(
            e.span().offset(),
            format!(
                "`baud=` is only for `bootloader \"katapult\"`, not \"{}\"",
                kind.unwrap_or_default()
            ),
            Some("it is the rate Katapult runs its UART at; remove it"),
        );
        return None;
    }
    let baud = v_int::<u32>(ctx, e)?;
    if !(UART_BAUD_MIN..=UART_BAUD_MAX).contains(&baud) {
        ctx.err_help(
            e.span().offset(),
            format!("`baud={baud}` is outside {UART_BAUD_MIN} to {UART_BAUD_MAX}"),
            Some("the rate Katapult was built for, usually 250000"),
        );
        return None;
    }
    Some(Some(baud))
}

fn comm_pins(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<UartPins> {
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
    let mut held = Some(None);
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
                kind = comm_pins(ctx, c).map(LinkKind::Uart);
            }
            "process" => {
                kinds += 1;
                shape(ctx, c, 0, &[], false);
                kind = Some(LinkKind::Process);
            }
            "connector" => connector = child_str(ctx, c).map(Some),
            "termination" => {
                shape(ctx, c, 0, &["jumper"], false);
                term = req_str(ctx, c, "jumper").map(Some);
            }
            "hold" => held = hold(ctx, c).map(Some),
            _ => unknown_child(
                ctx,
                "link",
                c,
                "usb, can, uart, process, connector, termination, hold",
            ),
        }
    }
    if kinds != 1 {
        ctx.err(
            node.span().offset(),
            format!("link \"{name}\" needs exactly one of `usb`, `can`, `uart`, `process`"),
        );
        return None;
    }
    Some(Link {
        name: name.to_string(),
        kind: kind?,
        connector: connector?,
        termination_jumper: term?,
        hold: held?,
    })
}

/// `hold "<pin>" level="high"|"low"`.
fn hold(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<Hold> {
    shape(ctx, c, 1, &["level"], false);
    let pin = pin_arg(ctx, c);
    let level = req(ctx, c, "level")?;
    let high = v_enum(ctx, level, &[("high", true), ("low", false)])?;
    Some(Hold { pin: pin?, high })
}

/// `clock-out "<pin>" hz=<frequency>`.
fn clock_out(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<ClockOut> {
    shape(ctx, c, 1, &["hz"], false);
    let pin = pin_arg(ctx, c);
    let hz = req(ctx, c, "hz")?;
    let hz = v_pos_u32(ctx, hz)?;
    Some(ClockOut { pin: pin?, hz })
}

/// A board bus: `peripheral=` and the pins on the node line, the settings
/// as children. `uart-bus "<n>" peripheral="USART2" tx= rx= { mode .. }`,
/// `spi-bus "<n>" peripheral="SPI1" sck= miso= mosi=` (`peripheral="none"`:
/// bit-banged on the pins), `i2c-bus "<n>" peripheral="I2C1" scl= sda=
/// { speed-khz ..; internal-pull-ups .. }`.
fn bus(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str, name: &str) -> Option<Bus> {
    let want = &ty[..ty.len() - 4]; // "uart" / "spi" / "i2c"
    let (props, allowed): (&[&str], &str) = match want {
        "uart" => (&["peripheral", "tx", "rx"], "mode, idle"),
        "spi" => (&["peripheral", "sck", "miso", "mosi"], ""),
        _ => (
            &["peripheral", "scl", "sda"],
            "speed-khz, internal-pull-ups",
        ),
    };
    // The earlier form held the peripheral and pins in an inner node
    // (`spi "SPI1" sck= ..`, `gpio sck= ..`): refused with the new line, and
    // nothing else reported on this bus (its line has no pins yet).
    let old: Vec<&KdlNode> = children(node)
        .iter()
        .filter(|c| {
            let cn = c.name().value();
            cn == want || (cn == "gpio" && want == "spi")
        })
        .collect();
    if !old.is_empty() {
        for c in old {
            old_inner_bus_node(ctx, node, ty, name, c);
        }
        return None;
    }
    // An spi-bus's children are refused in the loop below with its own
    // message; telling `shape` so only when there are none (the same
    // result) lets the vocabulary recorder see that it takes none.
    shape(
        ctx,
        node,
        1,
        props,
        want != "spi" || !children(node).is_empty(),
    );
    let kind = match want {
        "uart" => {
            let periph = bus_periph(ctx, node, want).flatten();
            let tx = opt_pin(ctx, node, "tx");
            let rx = opt_pin(ctx, node, "rx");
            if prop(node, "tx").is_none() && prop(node, "rx").is_none() {
                ctx.err(
                    node.span().offset(),
                    format!("uart-bus `{name}` needs `tx=`, `rx=` or both"),
                );
                None
            } else {
                match (periph, tx, rx) {
                    (Some(periph), Some(tx), Some(rx)) => Some(BusKind::Uart {
                        pins: UartPins { periph, tx, rx },
                        mode: None,
                        idle: LineIdle::PullUp,
                    }),
                    _ => None,
                }
            }
        }
        "spi" => {
            let periph = bus_periph(ctx, node, want);
            let spidev = periph
                .as_ref()
                .and_then(|p| p.as_deref()?.strip_prefix("spidev"));
            if let Some(n) = spidev {
                spidev_bus(ctx, node, n)
            } else {
                spi_pins(ctx, node)
                    .zip(periph)
                    .map(|((sck, miso, mosi), periph)| BusKind::Spi {
                        periph,
                        sck,
                        miso,
                        mosi,
                    })
            }
        }
        _ => {
            let periph = bus_periph(ctx, node, want).flatten();
            let (scl, sda) = (req_pin(ctx, node, "scl"), req_pin(ctx, node, "sda"));
            match (periph, scl, sda) {
                (Some(periph), Some(scl), Some(sda)) => Some(BusKind::I2c { periph, scl, sda }),
                _ => None,
            }
        }
    };
    let mut mode = Some(None);
    let mut idle = Some((LineIdle::PullUp, None));
    let (mut speed_khz, mut internal_pull_ups) = (Some(None), Some(None));
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let cn = c.name().value();
        if cn == "speed-khz" && want == "i2c" {
            speed_khz = i2c_speed_khz(ctx, c).map(Some);
        } else if cn == "internal-pull-ups" && want == "i2c" {
            shape(ctx, c, 1, &[], false);
            internal_pull_ups = arg(ctx, c, 0, "#true or #false")
                .and_then(|e| v_bool(ctx, e))
                .map(Some);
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
        } else if cn == "idle" && want == "uart" {
            shape(ctx, c, 1, &[], false);
            let at = c.name().span().offset();
            idle = arg(ctx, c, 0, "the idle state")
                .and_then(|e| {
                    v_enum(
                        ctx,
                        e,
                        &[("pull-up", LineIdle::PullUp), ("driven", LineIdle::Driven)],
                    )
                })
                .map(|i| (i, Some(at)));
        } else if allowed.is_empty() {
            ctx.err(
                c.name().span().offset(),
                format!("unknown node `{cn}` in `{ty}`: an spi-bus takes no children"),
            );
        } else {
            unknown_child(ctx, ty, c, allowed);
        }
    }
    let mut kind = kind?;
    if let BusKind::Uart {
        mode: m, idle: i, ..
    } = &mut kind
    {
        *m = mode?;
        let (state, at) = idle?;
        if let (LineIdle::Driven, Some(at)) = (state, at)
            && *m != Some(UartMode::SingleWire)
        {
            ctx.err_help(
                at,
                format!("uart-bus `{name}`: `idle \"driven\"` is for a `mode \"single-wire\"` bus"),
                Some("a single-wire-resistor bus's TX already idles high; leave `idle` out"),
            );
            return None;
        }
        *i = state;
    }
    Some(Bus {
        name: name.to_string(),
        kind,
        speed_khz: speed_khz?,
        internal_pull_ups: internal_pull_ups?,
    })
}

/// The value of `peripheral=` on a bus line (`want`: `"uart"`, `"spi"`,
/// `"i2c"`): required on every bus. `peripheral="none"` is a bit-banged
/// bus, on an `spi-bus` only (`Some(None)`); an empty value is refused.
/// `None` after an error.
fn bus_periph(ctx: &mut Ctx<'_>, node: &KdlNode, want: &str) -> Option<Option<String>> {
    let ty = node.name().value();
    let example = match want {
        "uart" => "USART2",
        "spi" => "SPI1",
        _ => "I2C1",
    };
    let Some(e) = prop(node, "peripheral") else {
        let help = if want == "spi" {
            format!(
                "write `peripheral=\"{example}\"` for the chip's {} peripheral, or `peripheral=\"none\"` for a bus bit-banged on its pins",
                want.to_uppercase()
            )
        } else {
            format!(
                "write the chip's {} peripheral, e.g. `peripheral=\"{example}\"`",
                want.to_uppercase()
            )
        };
        ctx.err_help(
            node.span().offset(),
            format!("`{ty}` needs the property `peripheral=`"),
            Some(help),
        );
        return None;
    };
    let p = v_str(ctx, e)?;
    let at = e.span().offset();
    match p.as_str() {
        "" => {
            ctx.err_help(
                at,
                "`peripheral=` is empty",
                Some(if want == "spi" {
                    format!(
                        "write the chip's peripheral (`peripheral=\"{example}\"`), or `peripheral=\"none\"` for a bus bit-banged on its pins"
                    )
                } else {
                    format!("write the chip's peripheral, e.g. `peripheral=\"{example}\"`")
                }),
            );
            None
        }
        "none" if want == "spi" => Some(None),
        "none" => {
            ctx.err_help(
                at,
                format!(
                    "`{ty}` cannot be bit-banged: `peripheral=\"none\"` is for an spi-bus only"
                ),
                Some(format!(
                    "write the chip's {} peripheral, e.g. `peripheral=\"{example}\"`",
                    want.to_uppercase()
                )),
            );
            None
        }
        _ => Some(Some(p)),
    }
}

/// Refuses the earlier inner bus node (`spi "SPI1" sck= ..`, `gpio ..`,
/// `uart ..`, `i2c ..`) with the bus line it becomes: the bus line's own
/// properties, then the inner node's first argument as `peripheral=`
/// (`"none"` for `gpio`) and its properties, each key once, in KDL
/// quoting.
fn old_inner_bus_node(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str, name: &str, c: &KdlNode) {
    let cn = c.name().value();
    let quote = |s: &str| format!("\"{}\"", s.escape_debug());
    let mut props: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: String| {
        if !props.iter().any(|p| p.0 == k) {
            props.push((k.to_string(), v));
        }
    };
    let show = |v: &KdlValue| v.as_string().map_or_else(|| v.to_string(), quote);
    for e in node.entries() {
        if let Some(k) = e.name() {
            add(k.value(), show(e.value()));
        }
    }
    if cn == "gpio" {
        add("peripheral", quote("none"));
    } else if let Some(e) = c.entries().iter().find(|e| e.name().is_none()) {
        add("peripheral", show(e.value()));
    }
    for e in c.entries() {
        if let Some(k) = e.name() {
            add(k.value(), show(e.value()));
        }
    }
    // `peripheral=` first, as the docs write it.
    props.sort_by_key(|p| p.0 != "peripheral");
    let mut line = format!("{ty} {}", quote(name));
    for (k, v) in props {
        line.push_str(&format!(" {k}={v}"));
    }
    ctx.err_help(
        c.name().span().offset(),
        format!(
            "`{cn}` inside `{ty}` is no longer read: the peripheral and pins go on the bus line"
        ),
        Some(format!("write `{line}`")),
    );
}

/// `peripheral="spidev<n>"`: an SPI bus of the Linux host, which has no pins
/// to name.
fn spidev_bus(ctx: &mut Ctx<'_>, node: &KdlNode, n: &str) -> Option<BusKind> {
    let mut ok = true;
    for k in ["sck", "miso", "mosi"] {
        if let Some(e) = prop(node, k) {
            ctx.err(
                e.span().offset(),
                format!("a spidev bus takes no `{k}=`: its pins are the host's own"),
            );
            ok = false;
        }
    }
    let number = n.parse().ok().filter(|v: &u8| v.to_string() == n);
    if number.is_none() {
        ctx.err_help(
            node.span().offset(),
            format!("`peripheral=\"spidev{n}\"`: a spidev bus is `spidev<number>`"),
            Some("the host's `/dev/spidev1.0` is chip select CS0 of `peripheral=\"spidev1\"`"),
        );
    }
    ok.then_some(number?)
        .map(|number| BusKind::Spidev { number })
}

/// `sck= miso= mosi=` of an SPI bus.
fn spi_pins(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<(Pin, Pin, Pin)> {
    let (sck, miso, mosi) = (
        req_pin(ctx, c, "sck"),
        req_pin(ctx, c, "miso"),
        req_pin(ctx, c, "mosi"),
    );
    Some((sck?, miso?, mosi?))
}

/// `speed-khz` of an I2C bus: 100 (standard mode) or 400 (fast mode).
/// Shared with the printer config's `i2c-bus` node.
pub fn i2c_speed_khz(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<u16> {
    shape(ctx, c, 1, &[], false);
    let e = arg(ctx, c, 0, "the I2C clock in kHz (100 or 400)")?;
    let v = v_int::<i128>(ctx, e)?;
    match v {
        100 | 400 => Some(v as u16),
        _ => {
            ctx.err(
                c.span().offset(),
                format!("`speed-khz` {v}: 100 (standard mode) or 400 (fast mode)"),
            );
            None
        }
    }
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
                ("tmc5160", DriverKind::Tmc5160),
                ("socket", DriverKind::Socket),
            ],
        )
    });
    let (mut uart, mut sense, mut diag) = (Some(None), Some(None), Some(None));
    let mut comm_pin = Some(None);
    let mut comm_address = Some(None);
    let mut comm_pull_up = Some(None);
    let mut comm_idle = Some(LineIdle::PullUp);
    let mut spi = Some(None);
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
            "comm-pin" => {
                shape(ctx, c, 1, &["address", "pull-up-ohm", "idle"], false);
                comm_idle = match prop(c, "idle") {
                    Some(e) => v_enum(
                        ctx,
                        e,
                        &[("pull-up", LineIdle::PullUp), ("driven", LineIdle::Driven)],
                    ),
                    None => Some(LineIdle::PullUp),
                };
                comm_pull_up = match prop(c, "pull-up-ohm") {
                    Some(e) => v_int::<u32>(ctx, e).map(Some),
                    None => Some(None),
                };
                comm_pin = pin_arg(ctx, c).map(Some);
                comm_address = match prop(c, "address") {
                    Some(e) => v_int::<u8>(ctx, e).map(Some),
                    None => Some(None),
                };
            }
            "spi-bus" => {
                shape(ctx, c, 1, &["cs"], false);
                let bus = str_arg(ctx, c, 0, "the spi-bus name");
                let cs = match prop(c, "cs") {
                    Some(_) => req_pin(ctx, c, "cs").map(Some),
                    None => Some(None),
                };
                spi = bus.zip(cs).map(|(bus, cs)| Some(DriverSpi { bus, cs }));
            }
            _ => unknown_child(
                ctx,
                "driver",
                c,
                "uart-bus, spi-bus, comm-pin, sense-ohm, diag",
            ),
        }
    }
    let has = |n: &str| seen.iter().any(|s| s == n);
    if has("uart-bus") && has("comm-pin") {
        ctx.err_help(
            node.span().offset(),
            "a driver has either `uart-bus` (shared, addressed) or `comm-pin` (dedicated line), not both".to_string(),
            None::<&str>,
        );
        return None;
    }
    if kind == Some(DriverKind::Socket) && has("sense-ohm") {
        ctx.err_help(
            node.span().offset(),
            "a socket has no `sense-ohm`: the sense resistor is on the driver module".to_string(),
            Some("state it in the printer config: `stepper ... { driver \"tmc2209\" sense-ohm=0.11 }`"),
        );
        return None;
    }
    let spi_cs = spi
        .as_ref()
        .and_then(|s| s.as_ref())
        .map(|s| s.cs.is_some());
    let bad = match kind {
        Some(DriverKind::Tmc2209) if has("spi-bus") => Some((
            "a TMC2209 talks UART: no `spi-bus`",
            "use `uart-bus \"<bus>\" address=`",
        )),
        Some(DriverKind::Tmc5160) if !has("spi-bus") || has("uart-bus") || has("comm-pin") => {
            Some((
                "a TMC5160 needs `spi-bus \"<bus>\" cs=\"<pin>\"` (and no `uart-bus` or `comm-pin`)",
                "for example `spi-bus \"DRV\" cs=\"PE0\"`",
            ))
        }
        Some(DriverKind::Tmc5160) if spi_cs == Some(false) => Some((
            "a soldered TMC5160 needs its chip select: `cs=\"<pin>\"` on its `spi-bus`",
            "for example `spi-bus \"DRV\" cs=\"PE0\"`",
        )),
        Some(DriverKind::Socket) if spi_cs == Some(true) => Some((
            "a socket's `spi-bus` takes no `cs=`: its `comm-pin` is the module's chip select",
            "write `spi-bus \"<bus>\"` next to `comm-pin \"<pin>\"`",
        )),
        Some(DriverKind::Tmc2209) if has("comm-pin") && comm_address == Some(None) => Some((
            "a soldered TMC2209 on its own line needs its UART address: `comm-pin \"<pin>\" address=<0..3>`",
            "the address is set by the board's MS1/MS2 wiring, for example `comm-pin \"PA6\" address=3`",
        )),
        Some(DriverKind::Tmc2209) if comm_address.flatten().is_some_and(|a| a > 3) => Some((
            "a TMC2209's UART address is 0..3",
            "for example `comm-pin \"PA6\" address=3`",
        )),
        Some(DriverKind::Socket) if comm_address.flatten().is_some() => Some((
            "a socket's `comm-pin` takes no `address=`: the address belongs to the module",
            "state it in the printer config: `stepper ... { driver \"tmc2209\" address=1 }`",
        )),
        Some(DriverKind::Socket) if comm_idle == Some(LineIdle::Driven) => Some((
            "`idle=\"driven\"` is for a soldered TMC2209's own line, not a socket's",
            "a socket's line stays an input with the MCU pull-up between transfers",
        )),
        Some(DriverKind::Socket) if has("spi-bus") && !has("comm-pin") => Some((
            "a socket's `spi-bus` needs its `comm-pin` (the module's chip select)",
            "add `comm-pin \"<pin>\"`",
        )),
        _ => None,
    };
    if let Some((msg, help)) = bad {
        ctx.err_help(node.span().offset(), msg.to_string(), Some(help));
        return None;
    }
    if kind == Some(DriverKind::Socket) && has("uart-bus") {
        ctx.err_help(
            node.span().offset(),
            "a socket has no `uart-bus` address: the address pins belong to the module".to_string(),
            Some("give the socket's dedicated line with `comm-pin \"<pin>\"`"),
        );
        return None;
    }
    Some(Driver {
        kind: kind?,
        uart: uart?,
        sense_ohm: sense?,
        diag: diag?,
        comm_pin: comm_pin?,
        comm_address: comm_address?,
        comm_pull_up_ohm: comm_pull_up?,
        comm_idle: comm_idle?,
        spi: spi?,
    })
}

/// `pwm="TIMx_CHy"` and `pwm-hz=` of a `pwm-output` (a heater with either is
/// an error: heaters stay on software PWM, user decision 2026-11-30).
fn hw_pwm(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str) -> Option<Option<HwPwm>> {
    let spec = opt_str(ctx, node, "pwm")?;
    let hz_e = prop(node, "pwm-hz");
    if ty != "pwm-output" {
        if spec.is_some() || hz_e.is_some() {
            ctx.err_help(
                node.span().offset(),
                format!("`{ty}` takes no `pwm=` or `pwm-hz=`"),
                Some("hardware PWM is for `pwm-output`s only; heaters stay on the device's software PWM (its safety argument relies on it)"),
            );
            return None;
        }
        return Some(None);
    }
    let Some(spec) = spec else {
        if hz_e.is_some() {
            ctx.err_help(
                node.span().offset(),
                "`pwm-hz=` without `pwm=`".to_string(),
                Some("the software PWM of a `pwm-output` runs at a fixed 100 Hz; `pwm-hz=` sets the timer frequency of a hardware-PWM output"),
            );
            return None;
        }
        return Some(None);
    };
    let (timer, channel, slice) = match crate::timers::parse_channel(&spec) {
        Some((t, c)) => (t, c, false),
        None => match crate::timers::parse_slice(&spec) {
            Some((s, c)) => (s, c, true),
            None => {
                ctx.err_help(
                    node.span().offset(),
                    format!("`pwm=\"{spec}\"` is not a timer channel or a PWM slice channel"),
                    Some("write the datasheet's name: an STM32 timer channel, e.g. `pwm=\"TIM15_CH2\"` (no complementary `CHyN` outputs), or an RP2040 PWM slice channel, e.g. `pwm=\"PWM2_A\"`"),
                );
                return None;
            }
        },
    };
    let hz = match hz_e {
        None => HwPwm::DEFAULT_HZ,
        Some(e) => {
            let v = v_pos_u32(ctx, e)?;
            if !HwPwm::HZ_RANGE.contains(&v) {
                ctx.err_help(
                    e.span().offset(),
                    format!(
                        "`pwm-hz={v}` is outside {}..={}",
                        HwPwm::HZ_RANGE.start(),
                        HwPwm::HZ_RANGE.end()
                    ),
                    None::<String>,
                );
                return None;
            }
            v
        }
    };
    Some(Some(HwPwm {
        timer,
        channel,
        hz,
        slice,
    }))
}

fn resource(ctx: &mut Ctx<'_>, node: &KdlNode, ty: &str) -> Option<ResourceKind> {
    Some(match ty {
        "stepper" => ResourceKind::Stepper(stepper(ctx, node)?),
        "heater" | "pwm-output" => {
            shape(
                ctx,
                node,
                1,
                &["pin", "connector", "active-low", "pwm", "pwm-hz"],
                false,
            );
            let pin = req_pin(ctx, node, "pin");
            let pwm = hw_pwm(ctx, node, ty);
            let connector = opt_str(ctx, node, "connector");
            // Required: a wrong default would make "inactive" ON on a board
            // with inverted heater/PWM outputs.
            let al = match prop(node, "active-low") {
                Some(e) => v_bool(ctx, e),
                None => {
                    ctx.err_help(
                        node.span().offset(),
                        format!("`{ty}` needs `active-low=`"),
                        Some("state the output's polarity from the schematic: `active-low=#false` when a high MCU pin turns the load on (most MOSFET outputs), `#true` when low turns it on; mark it VERIFY in a comment if not checked"),
                    );
                    None
                }
            };
            let p = PowerOutput {
                pin: pin?,
                connector: connector?,
                active_low: al?,
                pwm: pwm?,
            };
            if ty == "heater" {
                ResourceKind::Heater(p)
            } else {
                ResourceKind::PwmOutput(p)
            }
        }
        "thermistor" => {
            shape(ctx, node, 1, &["pin", "pullup-ohm", "series-ohm"], true);
            let pin = req_pin(ctx, node, "pin");
            let pullup = req(ctx, node, "pullup-ohm").and_then(|e| v_pos_u32(ctx, e));
            let series = match prop(node, "series-ohm") {
                None => Some(0),
                Some(e) => v_pos_u32(ctx, e),
            };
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
                series_ohm: series?,
                jumpers,
            })
        }
        "load-cell" => {
            shape(
                ctx,
                node,
                1,
                &["chip", "sck", "dout", "dout-pull", "rate-sps"],
                false,
            );
            let chip = req(ctx, node, "chip")
                .and_then(|e| v_enum(ctx, e, &[("hx711", LoadCellChip::Hx711)]));
            let sck = req_pin(ctx, node, "sck");
            let dout = req_pin(ctx, node, "dout");
            let dout_pull = match prop(node, "dout-pull") {
                None => Some(Pull::None),
                Some(e) => v_pull(ctx, e),
            };
            let rate_sps = req(ctx, node, "rate-sps").and_then(|e| {
                let v = v_pos_u32(ctx, e)?;
                if v == 10 || v == 80 {
                    Some(v as u16)
                } else {
                    ctx.err_help(
                        e.span().offset(),
                        format!("rate-sps {v}: an HX711 converts at 10 or 80 per second"),
                        Some("the RATE pin's level: low 10, high 80 (HX711 datasheet p. 2)"),
                    );
                    None
                }
            });
            let (sck, dout) = (sck?, dout?);
            if sck == dout {
                ctx.err(
                    node.span().offset(),
                    "load-cell: `sck` and `dout` are the same pin",
                );
                return None;
            }
            ResourceKind::LoadCell(LoadCell {
                chip: chip?,
                sck,
                dout,
                dout_pull: dout_pull?,
                rate_sps: rate_sps?,
            })
        }
        "input" => {
            shape(
                ctx,
                node,
                1,
                &["pin", "external-pull", "pull", "filter", "connector"],
                false,
            );
            let pin = req_pin(ctx, node, "pin");
            let external_pull = req(ctx, node, "external-pull").and_then(|e| v_pull(ctx, e));
            let pull = pulls(ctx, node, external_pull);
            let filter = match prop(node, "filter") {
                None => Some(None),
                Some(e) => v_enum(ctx, e, &[("rc", Filter::Rc)]).map(Some),
            };
            let connector = opt_str(ctx, node, "connector");
            ResourceKind::Input(Input {
                pin: pin?,
                external_pull: external_pull?,
                pull: pull?,
                filter: filter?,
                connector: connector?,
            })
        }
        "output" | "led" => {
            let props: &[&str] = if ty == "led" {
                &["pin", "active-low", "normal"]
            } else {
                &["pin", "active-low"]
            };
            shape(ctx, node, 1, props, false);
            let pin = req_pin(ctx, node, "pin");
            let al = opt_bool(ctx, node, "active-low");
            let steady = match prop(node, "normal") {
                None => Some(false),
                Some(e) => v_enum(ctx, e, &[("blink", false), ("steady", true)]),
            };
            let o = DigitalOutput {
                pin: pin?,
                active_low: al?,
                steady: steady?,
            };
            if ty == "led" {
                ResourceKind::Led(o)
            } else {
                ResourceKind::Output(o)
            }
        }
        "neopixel" => {
            shape(ctx, node, 1, &["pin", "timer"], false);
            let timer = match opt_str(ctx, node, "timer")? {
                None => None,
                Some(spec) => match crate::timers::parse_output(&spec) {
                    Some((timer, channel, n)) => Some(crate::model::LedTimer { timer, channel, n }),
                    None => {
                        ctx.err_help(
                            node.span().offset(),
                            format!("`timer=\"{spec}\"` is not a timer output"),
                            Some("write the datasheet's alternate-function name of the pin, e.g. `timer=\"TIM1_CH1\"` or `timer=\"TIM1_CH2N\"`"),
                        );
                        return None;
                    }
                },
            };
            ResourceKind::Neopixel {
                pin: req_pin(ctx, node, "pin")?,
                timer,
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

/// A `"none"` / `"up"` / `"down"` value; points the old `"up-external"`
/// spelling at `external-pull=`.
fn v_pull(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<Pull> {
    kiseki_kdl::recorder::enumeration(ctx, e, vec!["none".into(), "up".into(), "down".into()]);
    let s = v_str(ctx, e)?;
    if let Some(p) = Pull::parse(&s) {
        return Some(p);
    }
    let help = match s.as_str() {
        "up-external" | "down-external" => Some(
            "a pull resistor on the board is `external-pull=\"up\"` (or \"down\"); `pull=` is the MCU pull",
        ),
        _ => None,
    };
    ctx.err_help(
        e.span().offset(),
        format!("pull `{s}` is not one of none, up, down"),
        help,
    );
    None
}

/// The optional MCU `pull=` of a node (default none), refused when it
/// works against the board's `external` pull.
fn pulls(ctx: &mut Ctx<'_>, node: &KdlNode, external: Option<Pull>) -> Option<Pull> {
    let Some(e) = prop(node, "pull") else {
        return Some(Pull::None);
    };
    let p = v_pull(ctx, e)?;
    if let Some(x) = external
        && p.fights(x)
    {
        ctx.err(
            e.span().offset(),
            format!(
                "MCU pull `{}` works against the board's external pull `{}`",
                p.as_str(),
                x.as_str()
            ),
        );
        return None;
    }
    Some(p)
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
                shape(
                    ctx,
                    c,
                    2,
                    &["label", "power", "gnd", "reset", "external-pull", "pull"],
                    false,
                );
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
                for p in ["label", "external-pull", "pull"] {
                    if prop(c, p).is_some() && signal.is_none() {
                        ctx.err(c.span().offset(), format!("only signal pins take `{p}=`"));
                    }
                }
                let kind = if let Some(s) = signal {
                    let pin = v_pin(ctx, s);
                    let label = opt_str(ctx, c, "label");
                    let external_pull = match prop(c, "external-pull") {
                        None => Some(Pull::None),
                        Some(e) => v_pull(ctx, e),
                    };
                    let pull = pulls(ctx, c, external_pull);
                    match (pin, label, external_pull, pull) {
                        (Some(pin), Some(label), Some(external_pull), Some(pull)) => {
                            Some(HeaderPinKind::Signal {
                                pin,
                                label,
                                external_pull,
                                pull,
                            })
                        }
                        _ => None,
                    }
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
