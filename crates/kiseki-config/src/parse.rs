// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer-config KDL to raw top-level items: each file's own lines
//! ([`file_head`]: `format-version`, `include`), the layering rule table
//! ([`MERGE_RULES`]) and the typed parse of the merged nodes
//! ([`parse_items`]). Only the shape and local value ranges of each node are
//! checked here; references to devices and board resources are checked
//! after.

use crate::{
    Bootloader, Chopper, Direction, KinematicsKind, Origin, RawAxis, RawDevice, RawEndstop,
    RawExtruder, RawHoming, RawKinematics, RawLink, RawMachine, RawRole, RawStepper, RawToolhead,
    Ref,
};
use crate::{FirmwareConfig, HostLossTimeout, Setting};
use kiseki_board::model::Pull;
use kiseki_kdl::kdl::{KdlEntry, KdlNode, KdlValue};
use kiseki_kdl::*;

/// A top-level node after parsing.
#[derive(Clone, Debug)]
pub(crate) enum Top {
    Machine(RawMachine),
    Device(Box<RawDevice>),
    Stepper(RawStepper),
    Kinematics(RawKinematics),
    Axis(RawAxis),
    Heater(crate::thermal::RawHeater),
    Fan(crate::thermal::RawFan),
    Sensor(crate::thermal::RawSensor),
    Led(crate::thermal::RawLed),
    Neopixel(crate::neopixel::RawNeopixel),
    Toolhead(RawToolhead),
    EddyProbe(crate::eddy_probe::RawEddyProbe),
    I2cBus(crate::i2c_bus::RawI2cBus),
    SpiBus(crate::spi_bus::RawSpiBus),
    ZTilt(crate::ztilt::RawZTilt),
    Probing(crate::probing::RawProbing),
    GcodeOffset(crate::gcode_offset::GcodeOffsetConfig),
    ExcludeObject(crate::exclude_object::ExcludeObjectConfig),
    /// `None`: there, but it did not parse (its errors are reported).
    BedBounds(Option<crate::bed_bounds::RawBedBounds>),
    GantryLevel(Box<crate::gantry_level::RawGantryLevel>),
    BedMesh(crate::mesh::RawMesh),
    Macro(crate::macros::RawMacro),
    /// Its manifest is read with the node (`None`: it did not load, the
    /// errors are reported).
    Plugin(Option<Box<crate::plugin::PluginConfig>>),
    Accelerometer(crate::accelerometer::RawAccelerometer),
    /// `rtd`.
    Rtd(crate::rtd::RawRtd),
    LoadCell(crate::load_cell::RawLoadCell),
    EmergencyStop(crate::RawEmergencyStop),
    ResonanceTest(crate::accelerometer::RawResonanceTest),
    StepperMirror(crate::stepper_mirror::RawStepperMirror),
    /// A named node a firmware build does not read: kept by name only, so the
    /// one-namespace check sees it (`Mode::Firmware`), with the `sensor=` of
    /// a heater or temperature sensor (`thermal::refuse_rp2040_rtd`).
    Skipped(Option<Ref>),
}

/// A top-level node with its identity and origin.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub ty: &'static str,
    pub name: Option<String>,
    pub top: Top,
    pub origin: Origin,
}

/// The printer config's layering rules (`kiseki_kdl::merge_layer`): the
/// named top-level types, and the repeated children of the vocabulary,
/// keyed by their first argument or replaced as a list.
pub(crate) const MERGE_RULES: MergeRules = MergeRules {
    top_named: NAMED_TYPES,
    keyed: &[
        ("device", "jumper"),
        ("stepper-mirror", "stepper"),
        ("z-tilt", "pivot"),
        (crate::macros::NODE, "param"),
        ("resonance-test", "accel"),
        (crate::overlay::NODE, "alias"),
    ],
    lists: &[
        ("z-tilt", "point"),
        ("quad-gantry-level", "point"),
        ("sensor-type", "point"),
        ("calibration", "point"),
    ],
    kinds: &[("heater", "control")],
    whole: &[(crate::macros::NODE, crate::macros::RENAME_PREVIOUS)],
    replaced: &[("eddy-probe", "calibration", "the probe is not calibrated")],
    opaque: &[crate::overlay::NODE],
    overlay: false,
};

/// Named node types (identified by type and name when layered).
pub(crate) const NAMED_TYPES: &[&str] = &[
    "device",
    "stepper",
    "axis",
    "heater",
    "fan",
    "eddy-probe",
    "i2c-bus",
    "spi-bus",
    "temperature-sensor",
    "led",
    "neopixel",
    "accelerometer",
    "rtd",
    "load-cell",
    "emergency-stop",
    "toolhead",
    crate::macros::NODE,
    crate::plugin::NODE,
    crate::overlay::NODE,
];

pub(crate) const TOP_TYPES: &str = "format-version, include, remove, machine, device, stepper, kinematics, axis, bed-bounds, heater, temperature-sensor, fan, led, neopixel, toolhead, i2c-bus, spi-bus, eddy-probe, probing, z-tilt, quad-gantry-level, bed-mesh, gcode-offset, exclude-object, accelerometer, rtd, load-cell, emergency-stop, resonance-test, stepper-mirror, gcode-macro, plugin, overlay";

/// Top-level node types of the planned vocabulary that this format version
/// does not have yet (reported as such rather than as typos).
const NOT_YET: &[&str] = &[];

const DEVICE_CHILDREN: &str = "link, bridge, jumper, bootloader, flash-kib, host-loss-timeout, heat-without-watchdog, merge-tolerance, max-clock-uncertainty-us, firmware";

/// The children a `device` node takes (the same list as its diagnostics).
pub const DEVICE_CHILD_NAMES: &[&str] = &[
    "link",
    "bridge",
    "jumper",
    "bootloader",
    "flash-kib",
    "host-loss-timeout",
    "heat-without-watchdog",
    "merge-tolerance",
    "max-clock-uncertainty-us",
    "firmware",
];
const FIRMWARE_CHILDREN: &str = "watchdog, tick-in-ram, step-output, step-edges, status-pin, spare-pins, unused-motors, hardware-pwm, log, socket-modules (board mode only), motor-groups (board mode only), comm-pin-idle";
const STEPPER_CHILDREN: &str = "rotation-distance, full-steps-per-rotation, microsteps, \
     invert-direction, run-current, hold-fraction, max-current, driver-mode, interpolate, max-accel, driver";
const KIN_CHILDREN: &str = "max-velocity, max-accel, square-corner-velocity, and the roles (cartesian: x, y, z; corexy: a, b, z)";
const TOOLHEAD_CHILDREN: &str = "heater, part-fan, extruder";
const EXTRUDER_CHILDREN: &str = "stepper, max-velocity, max-accel, max-extrude-only-velocity, \
     max-extrude-only-accel, instantaneous-velocity, pressure-advance, \
     pressure-advance-smooth-time, filament-diameter, nozzle-diameter, \
     max-extrude-cross-section, allow-cold-extrusion, min-extrude-temp, retraction";
const RETRACTION_CHILDREN: &str = "length, speed, unretract-speed, unretract-extra-length, z-hop";
const AXIS_CHILDREN: &str = "position-min, position-max, max-velocity, max-accel, endstop, homing, probe-offset, input-shaper";
const HOMING_CHILDREN: &str = "direction, position, speed, second-speed, second-approach, retract, accel, xy-position, xy-speed, random-distance, hop";

/// What a parse keeps: the whole config, or only what a firmware build needs
/// (`device`, the buses and their users' bus facts: `i2c-bus`, `spi-bus`,
/// `eddy-probe`, `accelerometer`, `rtd`, `load-cell`, a `stepper`'s motor and driver;
/// `neopixel` and `stepper-mirror`; every other top-level node, and every other child of those,
/// is skipped unread, so a placeholder elsewhere does not stop a build).
/// The layering itself runs over the whole tree in both modes, so a merge
/// error anywhere (a duplicate property on a replaced node, a stale
/// `remove`) stops a firmware build too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Full,
    Firmware,
}

/// Top-level node types a firmware build reads (`kinematics` and
/// `toolhead` for their steppers: a role or an extruder of two or more
/// steppers is a motor group, build option `motor-groups` of a device
/// whose step output carries groups).
const FIRMWARE_TYPES: &[&str] = &[
    "device",
    "stepper",
    "kinematics",
    "toolhead",
    "i2c-bus",
    "spi-bus",
    "eddy-probe",
    "neopixel",
    "accelerometer",
    "rtd",
    "load-cell",
    "stepper-mirror",
];

/// A file's own lines, checked and taken out before the merge:
/// `format-version` (required unless `need_format_version` is false, for
/// an in-memory layer on a generated base) and the `include`s, which come
/// first. Returns the includes (path, offset) and the file's layer: its
/// other nodes, in file order. `base` is the file's base offset (where a
/// missing `format-version` is reported).
pub(crate) fn file_head(
    ctx: &mut Ctx<'_>,
    nodes: Vec<KdlNode>,
    base: usize,
    need_format_version: bool,
) -> (Vec<(String, usize)>, Vec<KdlNode>) {
    let mut includes = Vec::new();
    let mut layer = Vec::new();
    let mut format_version_seen = false;
    let mut only_head = true;
    for node in nodes {
        let off = node.span().offset();
        match node.name().value() {
            "format-version" => {
                if node.ty().is_some() {
                    ctx.err(off, "type annotations are not used in this file format");
                }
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
            "include" => {
                if node.ty().is_some() {
                    ctx.err(off, "type annotations are not used in this file format");
                }
                shape(ctx, &node, 1, &[], false);
                if !only_head {
                    ctx.err_help(
                        off,
                        "`include` must come before every node except `format-version`",
                        Some("an included file is the base this file builds on; move the line up"),
                    );
                }
                if let Some(p) = str_arg(ctx, &node, 0, "the file to include") {
                    if p.is_empty() {
                        ctx.err(off, "empty include path");
                    } else {
                        includes.push((p, off));
                    }
                }
            }
            _ => {
                only_head = false;
                layer.push(node);
            }
        }
    }
    if need_format_version && !format_version_seen {
        ctx.err_help(
            base,
            "missing `format-version`",
            Some("start the file with `format-version 1`"),
        );
    }
    (includes, layer)
}

/// The typed parse of the merged top-level nodes (every file's `include`
/// and `format-version` taken out, every `remove` applied).
pub(crate) fn parse_items(ctx: &mut Ctx<'_>, nodes: &[KdlNode], mode: Mode) -> Vec<Item> {
    refuse_old_extruder(ctx, nodes);
    let mut out = Vec::new();
    for node in nodes {
        let off = node.span().offset();
        let ty = node.name().value();
        match ty {
            // Every other top-level node is skipped unread, but its NAME is
            // checked against the full set (a typo is still found).
            _ if mode == Mode::Firmware
                && !FIRMWARE_TYPES.contains(&ty)
                && TOP_TYPES.split(", ").any(|t| t == ty) =>
            {
                // A named one stays as a name-only item: it takes part in
                // the one-namespace check.
                if let Some(nt) = NAMED_TYPES.iter().find(|t| **t == ty)
                    && let Some(name) = node
                        .entries()
                        .iter()
                        .find(|e| e.name().is_none())
                        .and_then(|e| e.value().as_string())
                {
                    // A bare name is an `rtd` node's; whether there is one
                    // is the full load's check.
                    let sensor = node
                        .entry("sensor")
                        .filter(|_| matches!(ty, "heater" | "temperature-sensor"))
                        .and_then(|e| Some((e, e.value().as_string()?.split_once(':')?)))
                        .map(|(e, (d, r))| Ref {
                            device: d.to_string(),
                            resource: r.to_string(),
                            origin: ctx.origin(e.span().offset()),
                        });
                    out.push(Item {
                        ty: nt,
                        name: Some(name.to_string()),
                        top: Top::Skipped(sensor),
                        origin: ctx.origin(off),
                    });
                }
            }
            _ => {
                if let Some(item) = parse_top(ctx, node, mode) {
                    out.push(item);
                }
            }
        }
    }
    out
}

/// Refuse the forms of the extruder from before the toolhead
/// (`docs/config.md` "Toolhead"): role `e` in `kinematics`, a top-level
/// `extruder` node and `min-extrude-temp` on a heater, each at its line,
/// all in one run. The help is the toolhead block to write, built from the
/// names the config uses. (`heater` inside a toolhead's extruder is
/// refused by its parse.)
fn refuse_old_extruder(ctx: &mut Ctx<'_>, nodes: &[KdlNode]) {
    let first_arg = |n: &KdlNode| -> Option<String> {
        n.entries()
            .iter()
            .find(|e| e.name().is_none())
            .and_then(|e| e.value().as_string())
            .map(str::to_string)
    };
    let number = |n: &KdlNode| -> Option<String> {
        n.entries()
            .iter()
            .find(|e| e.name().is_none())
            .and_then(|e| {
                let v = e.value();
                v.as_integer()
                    .map(|i| i.to_string())
                    .or_else(|| v.as_float().map(show))
            })
    };
    let of_type = |ty: &'static str| nodes.iter().filter(move |n| n.name().value() == ty);
    let toolhead = of_type("toolhead")
        .find_map(first_arg)
        .unwrap_or_else(|| "t0".to_string());
    // The `e` role's steppers, as a toolhead extruder's `stepper` line.
    let e_role = of_type("kinematics")
        .flat_map(children)
        .find(|c| c.name().value() == "e");
    let stepper_line = match e_role {
        Some(r) => {
            let names: Vec<String> = r
                .entries()
                .iter()
                .filter(|e| e.name().is_none())
                .filter_map(|e| e.value().as_string())
                .map(|n| format!("{n:?}"))
                .collect();
            let group = prop(r, "group")
                .and_then(|g| g.value().as_bool())
                .filter(|g| !g)
                .map_or("", |_| " group=#false");
            if names.is_empty() {
                "stepper \"<stepper>\"".to_string()
            } else {
                format!("stepper {}{group}", names.join(" "))
            }
        }
        None => "stepper \"<stepper>\"".to_string(),
    };
    let old_extruder = of_type("extruder").next();
    let old_heater = old_extruder
        .and_then(|x| children(x).iter().find(|c| c.name().value() == "heater"))
        .and_then(first_arg);
    let heaters: Vec<&KdlNode> = of_type("heater").collect();
    let heater = old_heater
        .clone()
        .or_else(|| {
            heaters
                .iter()
                .find(|h| first_arg(h).as_deref() == Some("hotend"))
                .and(Some("hotend".to_string()))
        })
        .or_else(|| {
            heaters
                .iter()
                .find(|h| {
                    children(h)
                        .iter()
                        .any(|c| c.name().value() == "min-extrude-temp")
                })
                .and_then(|h| first_arg(h))
        })
        .unwrap_or_else(|| "<heater>".to_string());
    // The fan M106/M107 without `P` drove before the toolhead: the manual
    // fan (no `heater`, `with-motors` or `cool`) named `part`, else the
    // first manual fan. The toolhead names it as its `part-fan`.
    let manual: Vec<String> = of_type("fan")
        .filter(|f| {
            !children(f)
                .iter()
                .any(|c| matches!(c.name().value(), "heater" | "with-motors" | "cool"))
        })
        .filter_map(first_arg)
        .collect();
    // (Not suggested when a declared toolhead already names one.)
    let has_part_fan = of_type("toolhead")
        .flat_map(children)
        .any(|c| c.name().value() == "part-fan");
    let old_part_fan = manual
        .iter()
        .find(|n| *n == "part")
        .or(manual.first())
        .filter(|_| !has_part_fan);
    let part_fan = old_part_fan.map_or(String::new(), |f| format!(" part-fan {f:?};"));
    if let Some(r) = e_role {
        ctx.err_help(
            r.span().offset(),
            "kinematics: role `e` is gone: the extruder belongs to a toolhead",
            Some(format!(
                "write `toolhead {toolhead:?} {{ heater {heater:?};{part_fan} extruder {{ {stepper_line} }} }}` and take `e` out of kinematics"
            )),
        );
    }
    for x in of_type("extruder") {
        let heater_part = match &old_heater {
            Some(h) => format!("move its `heater {h:?}` up to the toolhead"),
            None => format!("name the heater in the toolhead: `heater {heater:?}`"),
        };
        let fan_part = old_part_fan.map_or(String::new(), |f| {
            format!(", and name the part fan in it: `part-fan {f:?}`")
        });
        ctx.err_help(
            x.name().span().offset(),
            "`extruder` belongs inside a `toolhead` now",
            Some(format!(
                "move this block into `toolhead {toolhead:?} {{ ... }}`, add `{stepper_line}` to it, and {heater_part}{fan_part}"
            )),
        );
    }
    // An extruder (old or in a toolhead) that writes its own minimum:
    // that one held, so the heater's line goes.
    let extruder_min = of_type("extruder")
        .chain(
            of_type("toolhead")
                .flat_map(children)
                .filter(|c| c.name().value() == "extruder"),
        )
        .flat_map(children)
        .find(|c| c.name().value() == "min-extrude-temp")
        .and_then(number);
    for h in &heaters {
        for c in children(h)
            .iter()
            .filter(|c| c.name().value() == "min-extrude-temp")
        {
            let v = number(c).unwrap_or_else(|| "170".to_string());
            let help = match &extruder_min {
                Some(x) => format!(
                    "the extruder writes its own `min-extrude-temp {x}`, which holds: remove this line"
                ),
                None => format!(
                    "write it in `toolhead {toolhead:?} {{ extruder {{ min-extrude-temp {v} }} }}`"
                ),
            };
            ctx.err_help(
                c.span().offset(),
                "`min-extrude-temp` belongs to the extruder",
                Some(help),
            );
        }
    }
}

fn parse_top(ctx: &mut Ctx<'_>, node: &KdlNode, mode: Mode) -> Option<Item> {
    let off = node.span().offset();
    let raw_ty = node.name().value();
    let origin = ctx.origin(off);
    let (ty, name, top) = match raw_ty {
        "device" => {
            shape(ctx, node, 1, &["board"], true);
            let name = name_arg(ctx, node)?;
            let d = device(ctx, node, name.clone())?;
            ("device", Some(name), Top::Device(Box::new(d)))
        }
        "stepper" => {
            shape(ctx, node, 1, &["motor"], true);
            let name = name_arg(ctx, node)?;
            let s = stepper(ctx, node, name.clone(), mode == Mode::Firmware)?;
            ("stepper", Some(name), Top::Stepper(s))
        }
        "machine" => {
            shape(ctx, node, 0, &[], true);
            ("machine", None, Top::Machine(machine(ctx, node)?))
        }
        "kinematics" => {
            shape(ctx, node, 1, &[], true);
            ("kinematics", None, Top::Kinematics(kinematics(ctx, node)?))
        }
        "axis" => {
            shape(ctx, node, 1, &[], true);
            let name = name_arg(ctx, node)?;
            let a = axis(ctx, node, name.clone())?;
            ("axis", Some(name), Top::Axis(a))
        }
        "heater" => {
            shape(ctx, node, 1, &["output", "sensor"], true);
            let name = name_arg(ctx, node)?;
            let h = crate::thermal::heater(ctx, node, name.clone())?;
            ("heater", Some(name), Top::Heater(h))
        }
        "fan" => {
            shape(ctx, node, 1, &["output"], true);
            let name = name_arg(ctx, node)?;
            let f = crate::thermal::fan(ctx, node, name.clone())?;
            ("fan", Some(name), Top::Fan(f))
        }
        "temperature-sensor" => {
            shape(ctx, node, 1, &["sensor"], true);
            let name = name_arg(ctx, node)?;
            let s = crate::thermal::sensor(ctx, node, name.clone())?;
            ("temperature-sensor", Some(name), Top::Sensor(s))
        }
        "led" => {
            shape(ctx, node, 1, &["output"], true);
            let name = name_arg(ctx, node)?;
            let l = crate::thermal::led(ctx, node, name.clone())?;
            ("led", Some(name), Top::Led(l))
        }
        "neopixel" => {
            shape(ctx, node, 1, &["output"], true);
            let name = name_arg(ctx, node)?;
            let n = crate::neopixel::neopixel(ctx, node, name.clone())?;
            ("neopixel", Some(name), Top::Neopixel(n))
        }
        // The old forms of the extruder: reported by `refuse_old_extruder`.
        "extruder" => return None,
        "toolhead" => {
            shape(ctx, node, 1, &["tool"], true);
            let name = name_arg(ctx, node)?;
            let t = toolhead(ctx, node, name.clone())?;
            ("toolhead", Some(name), Top::Toolhead(t))
        }
        "eddy-probe" => {
            // `sensor=`, `scl=`, `sda=` are accepted by the shape only to be
            // refused with the new form (they moved to `i2c-bus`).
            shape(ctx, node, 1, &["from", "bus", "sensor", "scl", "sda"], true);
            let name = name_arg(ctx, node)?;
            let p = if mode == Mode::Firmware {
                crate::eddy_probe::eddy_probe_bus_only(ctx, node, name.clone())?
            } else {
                crate::eddy_probe::eddy_probe(ctx, node, name.clone())?
            };
            ("eddy-probe", Some(name), Top::EddyProbe(p))
        }
        "i2c-bus" => {
            shape(ctx, node, 1, &["from", "scl", "sda"], true);
            let name = name_arg(ctx, node)?;
            let b = crate::i2c_bus::i2c_bus(ctx, node, name.clone())?;
            ("i2c-bus", Some(name), Top::I2cBus(b))
        }
        "spi-bus" => {
            shape(ctx, node, 1, &["from", "sck", "miso", "mosi"], false);
            let name = name_arg(ctx, node)?;
            let b = crate::spi_bus::spi_bus(ctx, node, name.clone())?;
            ("spi-bus", Some(name), Top::SpiBus(b))
        }
        "z-tilt" => {
            shape(ctx, node, 0, &[], true);
            ("z-tilt", None, Top::ZTilt(crate::ztilt::z_tilt(ctx, node)?))
        }
        "quad-gantry-level" => {
            shape(ctx, node, 0, &[], true);
            (
                "quad-gantry-level",
                None,
                Top::GantryLevel(Box::new(crate::gantry_level::gantry_level(ctx, node)?)),
            )
        }
        "probing" => {
            shape(ctx, node, 0, &[], true);
            (
                "probing",
                None,
                Top::Probing(crate::probing::probing(ctx, node)?),
            )
        }
        "gcode-offset" => {
            shape(ctx, node, 0, &[], true);
            (
                "gcode-offset",
                None,
                Top::GcodeOffset(crate::gcode_offset::gcode_offset(ctx, node)?),
            )
        }
        "exclude-object" => {
            shape(ctx, node, 0, &[], true);
            (
                "exclude-object",
                None,
                Top::ExcludeObject(crate::exclude_object::exclude_object(ctx, node)?),
            )
        }
        "accelerometer" => {
            // Children are refused one by one (`accelerometer.rs`); with
            // none, `shape` records that it takes none.
            shape(ctx, node, 1, &["from", "bus"], !children(node).is_empty());
            let name = name_arg(ctx, node)?;
            let a = crate::accelerometer::accelerometer(ctx, node, name.clone())?;
            ("accelerometer", Some(name), Top::Accelerometer(a))
        }
        "rtd" => {
            shape(ctx, node, 1, &["from", "kind", "cs", "bus"], true);
            let name = name_arg(ctx, node)?;
            let r = crate::rtd::rtd(ctx, node, name.clone())?;
            ("rtd", Some(name), Top::Rtd(r))
        }
        "load-cell" => {
            shape(ctx, node, 1, &["from"], true);
            let name = name_arg(ctx, node)?;
            let l = crate::load_cell::load_cell(ctx, node, name.clone())?;
            ("load-cell", Some(name), Top::LoadCell(l))
        }
        "emergency-stop" => {
            shape(ctx, node, 1, &["input", "trigger", "pull"], false);
            let name = name_arg(ctx, node)?;
            let input = req(ctx, node, "input").and_then(|e| reference(ctx, e));
            let trigger = trigger_level(ctx, node);
            let pull = pull(ctx, node);
            let s = crate::RawEmergencyStop {
                name: name.clone(),
                input: RawEndstop {
                    input: input?,
                    active_high: trigger?,
                    pull: pull?,
                    min_duration_us: 0.0,
                },
            };
            ("emergency-stop", Some(name), Top::EmergencyStop(s))
        }
        "resonance-test" => {
            shape(ctx, node, 0, &[], true);
            (
                "resonance-test",
                None,
                Top::ResonanceTest(crate::accelerometer::resonance_test(ctx, node)?),
            )
        }
        "stepper-mirror" => {
            shape(ctx, node, 0, &[], true);
            (
                "stepper-mirror",
                None,
                Top::StepperMirror(crate::stepper_mirror::stepper_mirror(ctx, node)?),
            )
        }
        "bed-bounds" => {
            shape(ctx, node, 0, &[], true);
            (
                "bed-bounds",
                None,
                Top::BedBounds(crate::bed_bounds::bed_bounds(ctx, node)),
            )
        }
        "bed-mesh" => {
            shape(ctx, node, 0, &[], true);
            (
                "bed-mesh",
                None,
                Top::BedMesh(crate::mesh::bed_mesh(ctx, node)?),
            )
        }
        crate::macros::NODE => {
            shape(ctx, node, 1, crate::macros::NODE_PROPS, true);
            let name = name_arg(ctx, node)?;
            let m = crate::macros::macro_node(ctx, node, name.clone())?;
            (crate::macros::NODE, Some(name), Top::Macro(m))
        }
        crate::plugin::NODE => {
            shape(ctx, node, 1, &["path"], true);
            let name = name_arg(ctx, node)?;
            let config = crate::plugin::plugin_node(ctx, node, name.clone());
            (
                crate::plugin::NODE,
                Some(name),
                Top::Plugin(config.map(Box::new)),
            )
        }
        "input-shaper" | "pressure-advance" => {
            ctx.err_help(
                node.name().span().offset(),
                format!("`{raw_ty}` is not a top-level node"),
                Some(if raw_ty == "input-shaper" {
                    "write it inside an axis: `axis \"x\" { input-shaper \"mzv\" frequency=40 }`"
                } else {
                    "write it inside a toolhead's extruder: `toolhead \"t0\" { extruder { pressure-advance 0.04 } }`"
                }),
            );
            return None;
        }
        t if NOT_YET.contains(&t) => {
            ctx.err_help(
                node.name().span().offset(),
                format!("`{t}` is not supported yet (printer config format-version 1)"),
                Some(
                    "this format covers devices, steppers, endstops, kinematics, axes, homing, \
                     heaters, temperature sensors, fans, LEDs, toolheads and an eddy-current probe; macros come later",
                ),
            );
            return None;
        }
        "probe" => {
            ctx.err_help(
                node.name().span().offset(),
                "the node `probe` was renamed to `eddy-probe`".to_string(),
                Some("write `eddy-probe \"<name>\" bus=... { ... }`; `probe` is now only a general word (`probing`, `probe-offset` for a switch probe)".to_string()),
            );
            return None;
        }
        t => {
            kiseki_kdl::recorder::unknown_child(ctx, node, TOP_TYPES);
            ctx.err_help(
                node.name().span().offset(),
                format!("unknown node `{t}`"),
                Some(format!(
                    "{}top-level nodes are: {TOP_TYPES}",
                    did_you_mean(t, TOP_TYPES.split(", "))
                )),
            );
            return None;
        }
    };
    Some(Item {
        ty,
        name,
        top,
        origin,
    })
}

// ------------------------------------------------------------------ values

/// A number for messages: plain, or in exponent form when very large or
/// very small.
pub(crate) fn show(v: f64) -> String {
    if v != 0.0 && (v.abs() >= 1e7 || v.abs() < 1e-3) {
        format!("{v:e}")
    } else {
        format!("{v}")
    }
}

/// Sane ranges (min exclusive for positives, max inclusive) per value.
fn range(name: &str) -> (f64, f64) {
    match name {
        "rotation-distance" => (0.001, 10_000.0),
        "max-velocity" | "speed" | "second-speed" | "xy-speed" | "max-extrude-only-velocity" => {
            (0.0, 10_000.0)
        }
        "square-corner-velocity" | "instantaneous-velocity" => (0.0, 1_000.0),
        "filament-diameter" | "nozzle-diameter" => (0.01, 10.0),
        "max-extrude-cross-section" => (0.0, 100.0),
        "max-extrude-only-accel" => (0.0, 10_000_000.0),
        "max-accel" | "accel" => (0.0, 10_000_000.0),
        "run-current" | "max-current" => (0.0, 10.0),
        "retract" => (0.0, 1_000.0),
        _ => (-100_000.0, 100_000.0),
    }
}

fn positive(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<f64> {
    let v = child_f64(ctx, c)?;
    let n = c.name().value();
    let (lo, hi) = range(n);
    if v <= 0.0 || v < lo || v > hi {
        ctx.err(
            c.span().offset(),
            format!(
                "`{n}` must be a positive number up to {hi}{}, not {}",
                if lo > 0.0 {
                    format!(" and at least {lo}")
                } else {
                    String::new()
                },
                show(v)
            ),
        );
        return None;
    }
    Some(v)
}

fn number(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<f64> {
    let v = child_f64(ctx, c)?;
    let (lo, hi) = range(c.name().value());
    if !(lo..=hi).contains(&v) {
        ctx.err(
            c.span().offset(),
            format!("`{}` {} is outside {lo}..={hi}", c.name().value(), show(v)),
        );
        return None;
    }
    Some(v)
}

pub(crate) fn child_bool(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<bool> {
    shape(ctx, c, 1, &[], false);
    let e = arg(ctx, c, 0, "#true or #false")?;
    v_bool(ctx, e)
}

pub(crate) fn reference(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<Ref> {
    let s = v_str(ctx, e)?;
    let origin = ctx.origin(e.span().offset());
    match s.split_once(':') {
        Some((d, r)) if !d.is_empty() && !r.is_empty() => Some(Ref {
            device: d.to_string(),
            resource: r.to_string(),
            origin,
        }),
        _ => {
            ctx.err_help(
                e.span().offset(),
                format!("`{s}` is not a reference"),
                Some(
                    "references are `<device>:<resource>`, e.g. \"main:X\", \"main:EXP1.8\" or \
                     \"main:@PB9\"",
                ),
            );
            None
        }
    }
}

/// A `sensor=`: a reference, or the bare name of an `rtd` node (a [`Ref`]
/// without a device).
pub(crate) fn sensor_reference(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<Ref> {
    let name = e.value().as_string().filter(|s| !s.is_empty());
    match name.filter(|s| !s.contains(':')) {
        Some(s) => Some(Ref {
            device: String::new(),
            resource: s.to_string(),
            origin: ctx.origin(e.span().offset()),
        }),
        None => reference(ctx, e),
    }
}

// ------------------------------------------------------------------ nodes

fn device(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawDevice> {
    let board = match req(ctx, node, "board") {
        Some(e) => {
            let o = ctx.origin(e.span().offset());
            v_str(ctx, e).map(|b| (b, o))
        }
        None => None,
    };
    let mut d = RawDevice {
        name,
        board: (String::new(), Origin::default()),
        link: None,
        jumpers: Vec::new(),
        bootloader: None,
        flash_kib: None,
        host_loss_timeout: None,
        heat_without_watchdog: false,
        merge_tolerance: None,
        max_clock_uncertainty_us: None,
        firmware: FirmwareConfig::default(),
        bridge: None,
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        let cn = c.name().value();
        if cn != "jumper" && !once(ctx, &mut seen, c) {
            continue;
        }
        match cn {
            "link" => {
                shape(
                    ctx,
                    c,
                    1,
                    &[
                        "path",
                        "interface",
                        "id",
                        "id-suffix",
                        "previous-id",
                        "bitrate",
                        "baud",
                        "node-id",
                        "sim",
                    ],
                    false,
                );
                let lname = str_arg(ctx, c, 0, "the board link name (\"usb\", \"can\", ...)");
                let path = opt_str(ctx, c, "path");
                let iface = opt_str(ctx, c, "interface");
                let id = opt_str(ctx, c, "id");
                let previous_id = opt_str(ctx, c, "previous-id");
                let id_suffix = opt_str(ctx, c, "id-suffix");
                let bitrate = match prop(c, "bitrate") {
                    None => Some(None),
                    Some(e) => v_int::<u32>(ctx, e).map(Some),
                };
                let baud = match prop(c, "baud") {
                    None => Some(None),
                    Some(e) => v_int::<u32>(ctx, e).map(Some),
                };
                if let Some(e) = prop(c, "node-id") {
                    ctx.err(
                        e.span().offset(),
                        "`node-id=` is not used: a CAN device is named by its device id, `id=\"...\"` (node ids are assigned at every host start; `ks-device devices --can <interface>` lists the ids)",
                    );
                }
                let sim = opt_bool(ctx, c, "sim");
                match (
                    lname,
                    path,
                    iface,
                    id,
                    bitrate.zip(baud),
                    sim,
                    previous_id,
                    id_suffix,
                ) {
                    (
                        Some(lname),
                        Some(path),
                        Some(interface),
                        Some(id),
                        Some((bitrate, baud)),
                        Some(sim),
                        Some(previous_id),
                        Some(id_suffix),
                    ) => {
                        d.link = Some(RawLink {
                            name: lname,
                            path,
                            interface,
                            id,
                            id_suffix,
                            bitrate,
                            baud,
                            sim,
                            previous_id,
                            origin: ctx.origin(c.span().offset()),
                        });
                    }
                    _ => ok = false,
                }
            }
            "jumper" => {
                // `kiseki_board::parse_jumper_setting` checks the line
                // itself: `jumper "<name>" on|off` or `fitted=`.
                kiseki_kdl::recorder::shape(ctx, c, 2, &["fitted"], false);
                if let Some(e) = c.entries().iter().filter(|e| e.name().is_none()).nth(1) {
                    kiseki_kdl::recorder::enumeration(ctx, e, vec!["on".into(), "off".into()]);
                }
                let text = c.to_string();
                match kiseki_board::parse_jumper_setting(text.trim()) {
                    Ok((j, fitted)) => {
                        if d.jumpers.iter().any(|(n, _, _)| *n == j) {
                            ctx.err(c.span().offset(), format!("jumper `{j}` set twice"));
                        }
                        d.jumpers.push((j, fitted, ctx.origin(c.span().offset())));
                    }
                    Err(e) => {
                        ctx.err_help(
                            c.span().offset(),
                            format!("jumper setting: {e}"),
                            Some("write `jumper \"X-DIAG\" on` or `jumper \"X-DIAG\" off`"),
                        );
                        ok = false;
                    }
                }
            }
            "bridge" => {
                // `bridge "<board CAN link>" interface="<host interface>"`
                //; no `bitrate=`: the OS sets
                // the bridge's rate.
                // `bitrate` is listed so that it gets its own message below.
                shape(ctx, c, 1, &["interface", "bitrate"], false);
                if let Some(e) = prop(c, "bitrate") {
                    ctx.err_help(
                        e.span().offset(),
                        "`bridge` takes no `bitrate=`",
                        Some("the OS sets the bridge's bit rate (systemd-networkd or `ip link`, see the user guide); the toolhead's `link \"can\" bitrate=` must match it"),
                    );
                }
                let lname = str_arg(ctx, c, 0, "the board's CAN link to bridge (\"can\")");
                let iface = opt_str(ctx, c, "interface");
                match (lname, iface) {
                    (Some(_), Some(None)) => {
                        ctx.err_help(
                            c.span().offset(),
                            "`bridge` needs `interface=` (the host's name of the bridged bus)",
                            Some("e.g. `bridge \"can\" interface=\"can0\"`, the interface the toolhead's `link \"can\" interface=` names"),
                        );
                        ok = false;
                    }
                    (Some(link), Some(Some(interface))) => {
                        d.bridge = Some(crate::RawBridge {
                            link,
                            interface,
                            origin: ctx.origin(c.span().offset()),
                        });
                    }
                    _ => ok = false,
                }
            }
            "bootloader" => {
                shape(ctx, c, 1, &["offset"], false);
                let kind = str_arg(ctx, c, 0, "the bootloader kind");
                d.bootloader = match (kind.as_deref(), prop(c, "offset")) {
                    (Some("none"), None) => Some(Bootloader::None),
                    (Some(k), Some(e)) if k != "none" => {
                        v_int::<u32>(ctx, e).map(|offset| Bootloader::Kind {
                            kind: k.to_string(),
                            offset,
                        })
                    }
                    (Some("none"), Some(e)) => {
                        ctx.err(e.span().offset(), "`bootloader \"none\"` takes no offset");
                        None
                    }
                    (Some(k), _) => {
                        ctx.err_help(
                            c.span().offset(),
                            format!("bootloader \"{k}\" needs `offset=`"),
                            Some("write `bootloader \"none\"` if there is no bootloader"),
                        );
                        None
                    }
                    (None, _) => None,
                };
                ok &= d.bootloader.is_some();
            }
            "flash-kib" => {
                shape(ctx, c, 1, &[], false);
                d.flash_kib =
                    arg(ctx, c, 0, "the flash size in KiB").and_then(|e| v_pos_u32(ctx, e));
                ok &= d.flash_kib.is_some();
            }
            "heat-without-watchdog" => match child_bool(ctx, c) {
                Some(b) => d.heat_without_watchdog = b,
                None => ok = false,
            },
            "firmware" => match firmware(ctx, c) {
                Some(f) => d.firmware = f,
                None => ok = false,
            },
            "max-clock-uncertainty-us" => match child_f64(ctx, c) {
                Some(v)
                    if v.fract() == 0.0
                        && (f64::from(crate::CLOCK_UNCERTAINTY_MIN_US)
                            ..=f64::from(crate::CLOCK_UNCERTAINTY_MAX_US))
                            .contains(&v) =>
                {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    {
                        d.max_clock_uncertainty_us = Some(v as u32);
                    }
                }
                Some(v) => {
                    ctx.err(
                        c.span().offset(),
                        format!(
                            "`max-clock-uncertainty-us` must be a whole number of microseconds, {} to {}, not {}",
                            crate::CLOCK_UNCERTAINTY_MIN_US,
                            crate::CLOCK_UNCERTAINTY_MAX_US,
                            show(v)
                        ),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "merge-tolerance" => match number(ctx, c) {
                Some(v) if (0.0..=1.0).contains(&v) => d.merge_tolerance = Some(v),
                Some(v) => {
                    ctx.err(
                        c.span().offset(),
                        format!(
                            "`merge-tolerance` must be 0 to 1 microstep, not {}",
                            show(v)
                        ),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "host-loss-timeout" => {
                shape(ctx, c, 1, &[], false);
                d.host_loss_timeout = arg(ctx, c, 0, "the timeout in seconds, or \"off\"")
                    .and_then(|e| host_loss_timeout(ctx, e));
                ok &= d.host_loss_timeout.is_some();
            }
            _ => {
                unknown_child(ctx, "device", c, DEVICE_CHILDREN);
                ok = false;
            }
        }
    }
    d.board = board?;
    ok.then_some(d)
}

/// `firmware { ... }` of a device: the build options of its image.
fn firmware(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<FirmwareConfig> {
    shape(ctx, node, 0, &[], true);
    let mut f = FirmwareConfig {
        origin: Some(ctx.origin(node.span().offset())),
        ..FirmwareConfig::default()
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            ok = false;
            continue;
        }
        let origin = ctx.origin(c.span().offset());
        let one_of = |ctx: &mut Ctx<'_>, c: &KdlNode, words: &[&str]| -> Option<Setting<String>> {
            shape(ctx, c, 1, &[], false);
            let e = arg(ctx, c, 0, &format!("one of {}", words.join(", ")))?;
            kiseki_kdl::recorder::enumeration(
                ctx,
                e,
                words.iter().map(|w| w.to_string()).collect(),
            );
            let v = v_str(ctx, e)?;
            if !words.contains(&v.as_str()) {
                ctx.err_help(
                    e.span().offset(),
                    format!(
                        "`{}` \"{v}\": expected {}",
                        c.name().value(),
                        words.join(" or ")
                    ),
                    Some(did_you_mean(&v, words.iter().copied()).trim().to_string())
                        .filter(|s| !s.is_empty()),
                );
                return None;
            }
            Some(Setting {
                value: v,
                origin: ctx.origin(c.span().offset()),
            })
        };
        let list = |ctx: &mut Ctx<'_>, c: &KdlNode| -> Option<Setting<Vec<String>>> {
            shape(ctx, c, usize::MAX, &[], false);
            let mut v = Vec::new();
            let mut good = true;
            for e in c.entries().iter().filter(|e| e.name().is_none()) {
                match v_str(ctx, e) {
                    Some(s) if s.is_empty() || s.contains(',') => {
                        ctx.err(
                            e.span().offset(),
                            "a pin or stepper name has no `,` and is not empty",
                        );
                        good = false;
                    }
                    Some(s) if v.contains(&s) => {
                        ctx.err(e.span().offset(), format!("`{s}` is listed twice"));
                        good = false;
                    }
                    Some(s) => v.push(s),
                    None => good = false,
                }
            }
            if v.is_empty() && good {
                ctx.err_help(
                    c.span().offset(),
                    format!("`{}` needs at least one name", c.name().value()),
                    Some("leave the node out to use the default"),
                );
                return None;
            }
            good.then(|| Setting {
                value: v,
                origin: ctx.origin(c.span().offset()),
            })
        };
        let good = match c.name().value() {
            "watchdog" => {
                child_bool(ctx, c).map(|b| f.watchdog = Some(Setting { value: b, origin }))
            }
            "tick-in-ram" => {
                child_bool(ctx, c).map(|b| f.tick_in_ram = Some(Setting { value: b, origin }))
            }
            "step-output" => match c
                .entries()
                .iter()
                .find(|e| e.name().is_none())
                .filter(|e| e.value().as_string() == Some("precise-interrupt"))
            {
                // Removed (user decision 2026-12-20): a clear refusal, not
                // the enumeration's "expected ...".
                Some(e) => {
                    ctx.err_help(
                        e.span().offset(),
                        "`step-output \"precise-interrupt\"` is removed",
                        Some(
                            "use `step-output \"precise-ring\"` (STM32) or \
                             `\"burst\"`, and rebuild the image",
                        ),
                    );
                    None
                }
                None => one_of(
                    ctx,
                    c,
                    &["burst", "precise-dma", "precise-ring", "precise-pio"],
                )
                .map(|s| f.step_output = Some(s)),
            },
            "step-edges" => one_of(ctx, c, &["rising", "both"]).map(|s| f.step_edges = Some(s)),
            "hardware-pwm" => {
                child_bool(ctx, c).map(|b| f.hardware_pwm = Some(Setting { value: b, origin }))
            }
            "log" => child_bool(ctx, c).map(|b| f.log = Some(Setting { value: b, origin })),
            "fan-pwm" => {
                ctx.err_help(
                    c.name().span().offset(),
                    "unknown node `fan-pwm` in `firmware`",
                    Some(
                        "renamed `hardware-pwm` (user decision 2026-12-04): `hardware-pwm #true` \
                         (the default) is the old \"board\", `hardware-pwm #false` the old \"software\"",
                    ),
                );
                None
            }
            "status-pin" => child_str(ctx, c).map(|p| {
                f.status_pin = Some(Setting { value: p, origin });
            }),
            "spare-pins" => list(ctx, c).map(|s| f.spare_pins = Some(s)),
            "unused-motors" => list(ctx, c).map(|s| f.unused_motors = Some(s)),
            "socket-modules" => list(ctx, c).map(|s| f.socket_modules = Some(s)),
            "motor-groups" => list(ctx, c).map(|s| f.motor_groups = Some(s)),
            "comm-pin-idle" => list(ctx, c).map(|s| f.comm_pin_idle = Some(s)),
            _ => {
                // The list's "(board mode only)" notes are not names: the
                // recorder gets the bare names, the message stays.
                kiseki_kdl::recorder::unknown_child(
                    ctx,
                    c,
                    &FIRMWARE_CHILDREN.replace(" (board mode only)", ""),
                );
                let name = c.name().value();
                ctx.err_help(
                    c.name().span().offset(),
                    format!("unknown node `{name}` in `firmware`"),
                    Some(format!(
                        "{}`firmware` children are: {FIRMWARE_CHILDREN}",
                        did_you_mean(name, FIRMWARE_CHILDREN.split(", "))
                    )),
                );
                None
            }
        };
        ok &= good.is_some();
    }
    ok.then_some(f)
}

/// `host-loss-timeout`: seconds (1 to 86400) or `"off"`.
fn host_loss_timeout(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<HostLossTimeout> {
    use kiseki_proto::{HOST_TIMEOUT_MAX_MS, HOST_TIMEOUT_MIN_MS};
    let help = Some(
        "write seconds, e.g. `host-loss-timeout 5`, or `host-loss-timeout \"off\"` to never release",
    );
    kiseki_kdl::recorder::enumeration(ctx, e, vec!["off".into()]);
    if let KdlValue::String(s) = e.value() {
        if s == "off" {
            return Some(HostLossTimeout::Off);
        }
        ctx.err_help(
            e.span().offset(),
            format!("expected seconds or \"off\", found \"{s}\""),
            help,
        );
        return None;
    }
    let secs = v_finite(ctx, e)?;
    let ms = (secs * 1000.0).round();
    if !(f64::from(HOST_TIMEOUT_MIN_MS)..=f64::from(HOST_TIMEOUT_MAX_MS)).contains(&ms) {
        ctx.err_help(
            e.span().offset(),
            format!(
                "host-loss-timeout {secs} s is outside {} s to {} s (shorter would trip on ordinary gaps in host traffic)",
                HOST_TIMEOUT_MIN_MS / 1000,
                HOST_TIMEOUT_MAX_MS / 1000
            ),
            help,
        );
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(HostLossTimeout::Millis(ms as u32))
}

const MACHINE_CHILDREN: &str = "faulted-release-timeout, idle-timeout, realtime-priority, password";

/// `password "TEXT"` or `password #false` (passwords off: API tokens
/// only). `Some(None)` is off. The text is never put in a message.
fn password(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<Option<crate::Password>> {
    shape(ctx, c, 1, &[], false);
    let help = Some(
        "write `password \"TEXT\"`, or `password #false` to accept API tokens only (no password)",
    );
    let e = arg(ctx, c, 0, "a password or #false")?;
    match e.value() {
        KdlValue::Bool(false) => Some(None),
        KdlValue::String(s) if s.is_empty() => {
            ctx.err_help(e.span().offset(), "the password is empty", help);
            None
        }
        KdlValue::String(s) if kiseki_api::trim_entry(s) != s => {
            // Clients drop the spaces around what is entered (ASCII space,
            // tab, LF, FF, CR: `kiseki_api::ENTRY_SPACE`).
            ctx.err_help(
                e.span().offset(),
                "the password starts or ends with a space",
                help,
            );
            None
        }
        KdlValue::String(s) if kiseki_api::is_token_shaped(s) => {
            // A client sends 64 hex characters unchanged as a token, so
            // such a password could never log in.
            ctx.err_help(
                e.span().offset(),
                "a password of 64 hex characters looks like an API token: clients would send it unhashed",
                help,
            );
            None
        }
        KdlValue::String(s) => Some(Some(crate::Password::new(s))),
        _ => {
            ctx.err_help(e.span().offset(), "expected a password or #false", help);
            None
        }
    }
}

/// A `machine` timeout child: seconds (1 to 86400) or `"off"` (`Some(None)`).
fn timeout_or_off(
    ctx: &mut Ctx<'_>,
    c: &KdlNode,
    help: &str,
) -> Option<Option<std::time::Duration>> {
    shape(ctx, c, 1, &[], false);
    let help = Some(help);
    let e = arg(ctx, c, 0, "seconds or \"off\"")?;
    kiseki_kdl::recorder::enumeration(ctx, e, vec!["off".into()]);
    if let KdlValue::String(s) = e.value() {
        if s == "off" {
            return Some(None);
        }
        ctx.err_help(
            e.span().offset(),
            format!("expected seconds or \"off\", found \"{s}\""),
            help,
        );
        return None;
    }
    match v_finite(ctx, e) {
        Some(v) if (1.0..=86_400.0).contains(&v) => {
            Some(Some(std::time::Duration::from_secs_f64(v)))
        }
        Some(v) => {
            ctx.err_help(
                e.span().offset(),
                format!("{} {v} s is outside 1 s to 86400 s", c.name().value()),
                help,
            );
            None
        }
        None => None,
    }
}

fn machine(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawMachine> {
    let mut m = RawMachine::default();
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "faulted-release-timeout" => match timeout_or_off(
                ctx,
                c,
                "write seconds, e.g. `faulted-release-timeout 600`, or `faulted-release-timeout \"off\"` to keep the drivers enabled",
            ) {
                Some(t) => m.faulted_release = Some(t),
                None => ok = false,
            },
            "idle-timeout" => match timeout_or_off(
                ctx,
                c,
                "write seconds, e.g. `idle-timeout 1800`, or `idle-timeout \"off\"` to never release an idle machine",
            ) {
                Some(t) => m.idle_timeout = Some(t),
                None => ok = false,
            },
            "realtime-priority" => match child_bool(ctx, c) {
                Some(b) => m.realtime = Some(b),
                None => ok = false,
            },
            "password" => match password(ctx, c) {
                Some(p) => m.password = Some(p),
                None => ok = false,
            },
            _ => {
                unknown_child(ctx, "machine", c, MACHINE_CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(m)
}

/// A `stepper` node. With `bus_only` (a firmware build), only `motor=` and
/// the `driver` child are read (the SPI bus check,
/// `spi_bus::check_stepper_bus`); every other child is skipped unread.
fn stepper(ctx: &mut Ctx<'_>, node: &KdlNode, name: String, bus_only: bool) -> Option<RawStepper> {
    let motor = match req(ctx, node, "motor") {
        Some(e) => reference(ctx, e),
        None => None,
    };
    let mut s = RawStepper {
        name,
        motor: None,
        rotation_distance: None,
        full_steps: 200,
        microsteps: 16,
        invert: false,
        run_current: None,
        hold_fraction: 0.5,
        max_current: None,
        chopper: Chopper::StealthChop,
        interpolate: true,
        max_accel: None,
        module: None,
        spi_bus: None,
        written: Vec::new(),
        origin: ctx.origin(node.span().offset()),
        spots: kiseki_kdl::Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let off = c.span().offset();
        if bus_only && c.name().value() != "driver" {
            continue;
        }
        match c.name().value() {
            "rotation-distance" => {
                s.rotation_distance = positive(ctx, c);
                ok &= s.rotation_distance.is_some();
            }
            "full-steps-per-rotation" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "full steps per rotation").and_then(|e| v_pos_u32(ctx, e)) {
                    Some(v) if v <= 100_000 => s.full_steps = v,
                    Some(v) => {
                        ctx.err(off, format!("full-steps-per-rotation {v} is above 100000"));
                        ok = false;
                    }
                    None => ok = false,
                }
            }
            "microsteps" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "the microstep count").and_then(|e| v_int::<u16>(ctx, e)) {
                    Some(v) if v.is_power_of_two() && v <= 256 => s.microsteps = v,
                    Some(v) => {
                        ctx.err_help(
                            off,
                            format!("microsteps {v} is not supported"),
                            Some("use a power of two from 1 to 256"),
                        );
                        ok = false;
                    }
                    None => ok = false,
                }
            }
            "invert-direction" => match child_bool(ctx, c) {
                Some(b) => s.invert = b,
                None => ok = false,
            },
            "run-current" => {
                s.run_current = positive(ctx, c);
                ok &= s.run_current.is_some();
            }
            "max-current" => {
                s.max_current = positive(ctx, c);
                ok &= s.max_current.is_some();
            }
            "hold-fraction" => match number(ctx, c) {
                Some(v) if (0.0..=1.0).contains(&v) => s.hold_fraction = v,
                Some(v) => {
                    ctx.err(off, format!("hold-fraction {v} is not in 0..=1"));
                    ok = false;
                }
                None => ok = false,
            },
            "driver-mode" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "the driver mode").and_then(|e| {
                    v_enum(
                        ctx,
                        e,
                        &[
                            ("stealthchop", Chopper::StealthChop),
                            ("spreadcycle", Chopper::SpreadCycle),
                        ],
                    )
                }) {
                    Some(m) => s.chopper = m,
                    None => ok = false,
                }
            }
            "max-accel" => {
                s.max_accel = positive(ctx, c);
                ok &= s.max_accel.is_some();
            }
            "interpolate" => match child_bool(ctx, c) {
                Some(b) => s.interpolate = b,
                None => ok = false,
            },
            "driver" => {
                // `bus="<printer spi-bus>"`: the SPI bus of a TMC5160
                // (a soldered one, written `driver bus=...` without a
                // kind, or a `tmc5160` module).
                if let Some(e) = prop(c, "bus") {
                    match v_str(ctx, e) {
                        Some(b) => s.spi_bus = Some((b, ctx.origin(e.span().offset()))),
                        None => ok = false,
                    }
                }
                let kinded = c.entries().iter().any(|e| e.name().is_none());
                if !kinded && prop(c, "bus").is_some() {
                    shape(ctx, c, 0, &["bus"], false);
                } else {
                    match driver_module(ctx, c) {
                        Some(m) => {
                            if m.kind != crate::ModuleKind::Tmc5160
                                && let Some(e) = prop(c, "bus")
                            {
                                ctx.err_help(
                                    e.span().offset(),
                                    "`bus=` names the SPI bus of a TMC5160; this module has none",
                                    Some("remove `bus=`"),
                                );
                                ok = false;
                            }
                            s.module = Some(m);
                        }
                        None => ok = false,
                    }
                }
            }
            "endstop" => {
                ctx.err_help(
                    off,
                    format!("stepper `{}`: endstops belong to the axis now", s.name),
                    Some("move the line into the `axis` it homes, e.g. `axis \"x\" { endstop \"main:X-STOP\" trigger=\"low\"; ... }`"),
                );
                ok = false;
            }
            _ => {
                unknown_child(ctx, "stepper", c, STEPPER_CHILDREN);
                ok = false;
            }
        }
    }
    if !bus_only && s.rotation_distance.is_none() && !seen.iter().any(|n| n == "rotation-distance")
    {
        ctx.err_help(
            ctx.missing_at(node, "rotation-distance"),
            format!("stepper `{}` needs `rotation-distance`", s.name),
            Some("millimetres of travel per motor rotation, e.g. `rotation-distance 40` for a GT2 belt on a 20-tooth pulley"),
        );
        ok = false;
    }
    s.written = seen.iter().map(|n| n.to_string()).collect();
    s.motor = Some(motor?);
    ok.then_some(s)
}

/// `driver "tmc2209" sense-ohm=0.11 [address=0]`, `driver "tmc5160"
/// sense-ohm=0.075` or `driver "plain"`: the module in a board socket.
fn driver_module(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<crate::DriverModule> {
    shape(ctx, node, 1, &["sense-ohm", "address", "bus"], false);
    let kind = arg(
        ctx,
        node,
        0,
        "the module kind (\"tmc2209\", \"tmc5160\" or \"plain\")",
    )
    .and_then(|e| {
        v_enum(
            ctx,
            e,
            &[
                ("tmc2209", crate::ModuleKind::Tmc2209),
                ("tmc5160", crate::ModuleKind::Tmc5160),
                ("plain", crate::ModuleKind::Plain),
            ],
        )
    })?;
    if kind == crate::ModuleKind::Plain {
        for key in ["sense-ohm", "address"] {
            if let Some(e) = prop(node, key) {
                ctx.err(
                    e.span().offset(),
                    format!("a `plain` module (no register interface) has no `{key}`"),
                );
            }
        }
        return Some(crate::DriverModule {
            kind,
            sense_ohm: None,
            address: 0,
        });
    }
    let sense = match req(ctx, node, "sense-ohm") {
        Some(e) => match v_f64(ctx, e) {
            Some(v) if v.is_finite() && (0.01..=1.0).contains(&v) => Some(v),
            Some(v) => {
                ctx.err(
                    e.span().offset(),
                    format!("sense-ohm {v} is outside 0.01..=1.0 ohms, the range of stepper-module sense resistors (typically 0.075 to 0.22)"),
                );
                None
            }
            None => None,
        },
        None => None,
    };
    let address = match prop(node, "address") {
        None => Some(0),
        Some(e) if kind == crate::ModuleKind::Tmc5160 => {
            ctx.err(
                e.span().offset(),
                "a TMC5160 module has no `address`: its chip select (the socket's line) picks it"
                    .to_string(),
            );
            None
        }
        Some(e) => match v_int::<u8>(ctx, e) {
            Some(v) if v <= 3 => Some(v),
            None => None,
            Some(_) => {
                ctx.err(
                    e.span().offset(),
                    "address must be 0..=3 (the module's MS1/MS2 pins; 0 with the socket's MS jumpers open)".to_string(),
                );
                None
            }
        },
    };
    Some(crate::DriverModule {
        kind,
        sense_ohm: Some(sense?),
        address: address?,
    })
}

fn kinematics(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawKinematics> {
    let kind = arg(ctx, node, 0, "the kinematics (\"cartesian\" or \"corexy\")").and_then(|e| {
        v_enum(
            ctx,
            e,
            &[
                ("cartesian", KinematicsKind::Cartesian),
                ("corexy", KinematicsKind::CoreXy),
                // Test builds only (`kinematics::testing`).
                #[cfg(any(test, feature = "test-kinematics"))]
                (
                    "test-warp",
                    KinematicsKind::Test(crate::kinematics::testing::TestPreset::Warp),
                ),
                #[cfg(any(test, feature = "test-kinematics"))]
                (
                    "test-varying-x",
                    KinematicsKind::Test(crate::kinematics::testing::TestPreset::VaryingX),
                ),
            ],
        )
    });
    let mut k = RawKinematics {
        kind: KinematicsKind::Cartesian,
        max_velocity: None,
        max_accel: None,
        square_corner_velocity: None,
        roles: Vec::new(),
        kind_origin: ctx.origin(
            node.entries()
                .iter()
                .find(|e| e.name().is_none())
                .map_or(node.span().offset(), |e| e.span().offset()),
        ),
        spots: kiseki_kdl::Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "max-velocity" => {
                k.max_velocity = positive(ctx, c);
                ok &= k.max_velocity.is_some();
            }
            "max-accel" => {
                k.max_accel = positive(ctx, c);
                ok &= k.max_accel.is_some();
            }
            "square-corner-velocity" => {
                // 0 is allowed: stop at every corner.
                match number(ctx, c) {
                    Some(v) if (0.0..=1_000.0).contains(&v) => k.square_corner_velocity = Some(v),
                    Some(v) => {
                        ctx.err(
                            c.span().offset(),
                            format!(
                                "`square-corner-velocity` must be 0 to 1000 mm/s, not {}",
                                show(v)
                            ),
                        );
                        ok = false;
                    }
                    None => ok = false,
                }
            }
            // Refused by `refuse_old_extruder`.
            "e" => ok = false,
            r @ ("x" | "y" | "z" | "a" | "b") => {
                shape(ctx, c, usize::MAX, &["group"], false);
                let mut names = Vec::new();
                for (i, e) in c
                    .entries()
                    .iter()
                    .filter(|e| e.name().is_none())
                    .enumerate()
                {
                    let o = ctx.origin(e.span().offset());
                    match v_str(ctx, e) {
                        Some(n) => names.push((n, o)),
                        None => ok = false,
                    }
                    let _ = i;
                }
                // `group=`: a role of two or more steppers is a motor group
                // unless `group=#false` (docs/config.md, "Motor groups").
                let mut group = true;
                if let Some(g) = prop(c, "group") {
                    match v_bool(ctx, g) {
                        Some(_) if names.len() == 1 => {
                            ctx.err_help(
                                g.span().offset(),
                                format!("kinematics role `{r}`: `group=` on a role of one stepper"),
                                Some("a motor group is a role of two or more steppers; remove `group=`"),
                            );
                            ok = false;
                        }
                        Some(b) => group = b,
                        None => ok = false,
                    }
                }
                if names.is_empty() {
                    ctx.err_help(
                        c.span().offset(),
                        format!("role `{r}` names no stepper"),
                        Some("list the steppers that drive it, e.g. `z \"z-left\" \"z-right\"`"),
                    );
                    ok = false;
                }
                k.roles.push(RawRole {
                    role: r.to_string(),
                    toolhead: None,
                    label: format!("kinematics role `{r}`"),
                    steppers: names,
                    group,
                    origin: ctx.origin(c.span().offset()),
                });
            }
            _ => {
                // KIN_CHILDREN words the roles in prose: the recorder gets
                // the names, the message stays.
                kiseki_kdl::recorder::unknown_child(
                    ctx,
                    c,
                    "max-velocity, max-accel, square-corner-velocity, x, y, z, a, b",
                );
                let name = c.name().value();
                ctx.err_help(
                    c.name().span().offset(),
                    format!("unknown node `{name}` in `kinematics`"),
                    Some(format!(
                        "{}`kinematics` children are: {KIN_CHILDREN}",
                        did_you_mean(name, KIN_CHILDREN.split(", "))
                    )),
                );
                ok = false;
            }
        }
    }
    for need in ["max-velocity", "max-accel"] {
        if !seen.iter().any(|n| n == need) {
            ctx.err_help(
                ctx.missing_at(node, need),
                format!("`kinematics` needs `{need}`"),
                Some("toolhead limits in mm/s and mm/s^2, e.g. `max-velocity 300` and `max-accel 3000`"),
            );
            ok = false;
        }
    }
    k.kind = kind?;
    ok.then_some(k)
}

/// `input-shaper "<type>" frequency=<Hz> [damping=<ratio>]` in an axis.
pub(crate) fn input_shaper(
    ctx: &mut Ctx<'_>,
    c: &KdlNode,
) -> Option<(crate::ShaperConfig, Origin)> {
    shape(ctx, c, 1, &["frequency", "damping"], false);
    if let Some(e) = c.entries().iter().find(|e| e.name().is_none()) {
        kiseki_kdl::recorder::enumeration(ctx, e, vec!["zv".into(), "mzv".into(), "zvd".into()]);
    }
    let off = c.span().offset();
    let name = str_arg(ctx, c, 0, "the shaper type (zv, mzv, zvd)")?;
    let Some(kind) = crate::ShaperKind::from_name(&name) else {
        ctx.err_help(
            off,
            format!("unknown input shaper type `{name}`"),
            Some("types are: zv, mzv, zvd"),
        );
        return None;
    };
    let Some(f) = prop(c, "frequency") else {
        ctx.err_help(
            off,
            "`input-shaper` needs `frequency=<Hz>`",
            Some("the resonance to cancel, e.g. `input-shaper \"mzv\" frequency=40`"),
        );
        return None;
    };
    let frequency = v_finite(ctx, f)?;
    let damping = match prop(c, "damping") {
        Some(e) => v_finite(ctx, e)?,
        None => crate::SHAPER_DAMPING_DEFAULT,
    };
    let s = crate::ShaperConfig {
        kind,
        frequency,
        damping,
    };
    if let Err(m) = s.check() {
        ctx.err(off, m);
        return None;
    }
    Some((s, ctx.origin(off)))
}

/// `toolhead "<name>" [tool=<n>] { heater ..; part-fan ..; extruder { .. } }`.
fn toolhead(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawToolhead> {
    let mut t = RawToolhead {
        name,
        tool: None,
        heater: None,
        part_fan: None,
        extruder: None,
        origin: ctx.origin(node.span().offset()),
    };
    let mut ok = true;
    if let Some(e) = prop(node, "tool") {
        match v_int::<i64>(ctx, e) {
            Some(n) if (0..=99).contains(&n) => {
                t.tool = u8::try_from(n)
                    .ok()
                    .map(|n| (n, ctx.origin(e.span().offset())));
            }
            Some(n) => {
                ctx.err_help(
                    e.span().offset(),
                    format!("`tool={n}`: a tool number is 0 to 99"),
                    Some("`tool=` is the number G-code selects the toolhead by (`T0`)"),
                );
                ok = false;
            }
            None => ok = false,
        }
    }
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            n @ ("heater" | "part-fan") => {
                shape(ctx, c, 1, &[], false);
                let what = if n == "heater" {
                    "the heater name"
                } else {
                    "the fan name"
                };
                match str_arg(ctx, c, 0, what) {
                    Some(v) => {
                        let r = Some((v, ctx.origin(c.span().offset())));
                        if n == "heater" {
                            t.heater = r;
                        } else {
                            t.part_fan = r;
                        }
                    }
                    None => ok = false,
                }
            }
            "extruder" => {
                shape(ctx, c, 0, &[], true);
                t.extruder = extruder(ctx, c);
                ok &= t.extruder.is_some();
            }
            _ => {
                unknown_child(ctx, "toolhead", c, TOOLHEAD_CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(t)
}

/// `extruder { stepper ..; ... }` in a toolhead.
fn extruder(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawExtruder> {
    let mut x = RawExtruder {
        group: true,
        ..RawExtruder::default()
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let n = c.name().value();
        match n {
            "stepper" => {
                // As a kinematics role: two or more steppers are a motor
                // group unless `group=#false`.
                shape(ctx, c, usize::MAX, &["group"], false);
                for e in c.entries().iter().filter(|e| e.name().is_none()) {
                    let o = ctx.origin(e.span().offset());
                    match v_str(ctx, e) {
                        Some(n) => x.steppers.push((n, o)),
                        None => ok = false,
                    }
                }
                if let Some(g) = prop(c, "group") {
                    match v_bool(ctx, g) {
                        Some(_) if x.steppers.len() == 1 => {
                            ctx.err_help(
                                g.span().offset(),
                                "the extruder's `stepper`: `group=` on one stepper",
                                Some("a motor group is two or more steppers; remove `group=`"),
                            );
                            ok = false;
                        }
                        Some(b) => x.group = b,
                        None => ok = false,
                    }
                }
                if x.steppers.is_empty() {
                    ctx.err_help(
                        c.span().offset(),
                        "the extruder's `stepper` names no stepper",
                        Some("list the steppers that drive the filament, e.g. `stepper \"extruder\"`"),
                    );
                    ok = false;
                }
                x.stepper_origin = Some(ctx.origin(c.span().offset()));
            }
            "heater" => {
                let h = c
                    .entries()
                    .iter()
                    .find(|e| e.name().is_none())
                    .and_then(|e| e.value().as_string())
                    .unwrap_or("<heater>");
                ctx.err_help(
                    c.span().offset(),
                    "the extruder's heater is the toolhead's",
                    Some(format!("write `heater {h:?}` in the toolhead")),
                );
                ok = false;
            }
            "allow-cold-extrusion" => match child_bool(ctx, c) {
                Some(b) => x.allow_cold = Some(b),
                None => ok = false,
            },
            "min-extrude-temp" => match number(ctx, c) {
                Some(v) if (0.0..=500.0).contains(&v) => x.min_extrude_temp = Some(v),
                Some(v) => {
                    ctx.err(
                        c.span().offset(),
                        format!("`min-extrude-temp` must be 0 to 500 °C, not {}", show(v)),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "instantaneous-velocity" => match number(ctx, c) {
                Some(v) if (0.0..=1_000.0).contains(&v) => x.e_jump = Some(v),
                Some(v) => {
                    ctx.err(
                        c.span().offset(),
                        format!(
                            "`instantaneous-velocity` must be 0 to 1000 mm/s, not {}",
                            show(v)
                        ),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "pressure-advance" | "pressure-advance-smooth-time" => match number(ctx, c) {
                Some(v) => {
                    let r = if n == "pressure-advance" {
                        crate::check_pressure_advance(v, crate::PRESSURE_ADVANCE_SMOOTH_DEFAULT)
                    } else {
                        crate::check_pressure_advance(0.0, v)
                    };
                    match r {
                        Ok(()) if n == "pressure-advance" => x.pressure_advance = Some(v),
                        Ok(()) => x.pressure_advance_smooth_time = Some(v),
                        Err(m) => {
                            ctx.err(c.span().offset(), m);
                            ok = false;
                        }
                    }
                }
                None => ok = false,
            },
            "retraction" => {
                shape(ctx, c, 0, &[], true);
                x.retraction = retraction(ctx, c);
                ok &= x.retraction.is_some();
            }
            "max-velocity"
            | "max-accel"
            | "max-extrude-only-velocity"
            | "max-extrude-only-accel"
            | "filament-diameter"
            | "nozzle-diameter"
            | "max-extrude-cross-section" => {
                let v = positive(ctx, c);
                ok &= v.is_some();
                let slot = match n {
                    "max-velocity" => &mut x.max_velocity,
                    "max-accel" => &mut x.max_accel,
                    "max-extrude-only-velocity" => &mut x.max_only_velocity,
                    "max-extrude-only-accel" => &mut x.max_only_accel,
                    "filament-diameter" => &mut x.filament_diameter,
                    "nozzle-diameter" => &mut x.nozzle_diameter,
                    _ => &mut x.max_cross_section,
                };
                *slot = v;
            }
            _ => {
                unknown_child(ctx, "extruder", c, EXTRUDER_CHILDREN);
                ok = false;
            }
        }
    }
    x.origin = Some(ctx.origin(node.span().offset()));
    x.spots = kiseki_kdl::Spots::new(ctx, node);
    ok.then_some(x)
}

/// `retraction { length ..; speed ..; ... }` in a toolhead's `extruder`.
fn retraction(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<crate::RawRetraction> {
    let (mut length, mut speed, mut unretract_speed) = (None, None, None);
    let (mut extra, mut hop) = (0.0, 0.0);
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let n = c.name().value();
        // (lower bound inclusive?, lower, upper) per setting.
        let (incl, lo, hi) = match n {
            "length" => (false, 0.0, crate::RETRACT_LENGTH_MAX),
            "speed" | "unretract-speed" => (false, 0.0, 10_000.0),
            "unretract-extra-length" => (true, 0.0, crate::RETRACT_EXTRA_MAX),
            "z-hop" => (true, 0.0, crate::Z_HOP_MAX),
            _ => {
                unknown_child(ctx, "retraction", c, RETRACTION_CHILDREN);
                ok = false;
                continue;
            }
        };
        let Some(v) = child_f64(ctx, c) else {
            ok = false;
            continue;
        };
        if v > hi || v < lo || (!incl && v == lo) {
            let unit = if n.ends_with("speed") { "mm/s" } else { "mm" };
            let low = if incl { "0" } else { "above 0" };
            ctx.err(
                c.span().offset(),
                format!(
                    "retraction `{n}` must be {low} to {hi} {unit}, not {}",
                    show(v)
                ),
            );
            ok = false;
            continue;
        }
        match n {
            "length" => length = Some(v),
            "speed" => speed = Some(v),
            "unretract-speed" => unretract_speed = Some(v),
            "unretract-extra-length" => extra = v,
            _ => hop = v,
        }
    }
    for need in ["length", "speed"] {
        if !seen.iter().any(|n| n == need) {
            ctx.err_help(
                ctx.missing_at(node, need),
                format!("`retraction` needs `{need}`"),
                Some("e.g. `retraction { length 0.8; speed 35; }`"),
            );
            ok = false;
        }
    }
    if !ok {
        return None;
    }
    Some(crate::RawRetraction {
        length: length?,
        speed: speed?,
        unretract_speed,
        unretract_extra_length: extra,
        z_hop: hop,
    })
}

fn axis(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawAxis> {
    let mut a = RawAxis {
        name,
        min: None,
        max: None,
        max_velocity: None,
        max_accel: None,
        endstop: None,
        eddy_probe: None,
        load_cell: None,
        stall: None,
        homing: None,
        probe_offset: None,
        input_shaper: None,
        origin: ctx.origin(node.span().offset()),
        spots: kiseki_kdl::Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        if c.name().value() == "endstop" {
            // Three forms, each checked with its own shape below: the
            // recorder gets their union.
            kiseki_kdl::recorder::shape(
                ctx,
                c,
                1,
                &[
                    "trigger",
                    "pull",
                    "min-duration-us",
                    "eddy-probe",
                    "load-cell",
                    "stall",
                    "threshold",
                    "current",
                ],
                false,
            );
        }
        match c.name().value() {
            "position-min" => {
                a.min = number(ctx, c);
                ok &= a.min.is_some();
            }
            "position-max" => {
                a.max = number(ctx, c);
                ok &= a.max.is_some();
            }
            "max-velocity" => {
                a.max_velocity = positive(ctx, c);
                ok &= a.max_velocity.is_some();
            }
            "max-accel" => {
                a.max_accel = positive(ctx, c);
                ok &= a.max_accel.is_some();
            }
            "homing" => {
                shape(ctx, c, 0, &[], true);
                a.homing = homing(ctx, c);
                ok &= a.homing.is_some();
            }
            "endstop" if prop(c, "probe").is_some() && prop(c, "eddy-probe").is_none() => {
                ctx.err_help(
                    c.span().offset(),
                    "the property `probe=` of `endstop` was renamed to `eddy-probe=`".to_string(),
                    Some("write `endstop eddy-probe=\"<name>\"`".to_string()),
                );
                ok = false;
            }
            "endstop" if prop(c, "eddy-probe").is_some() => {
                // `endstop eddy-probe="<name>"`: home against a probe.
                shape(ctx, c, 0, &["eddy-probe"], false);
                let e = prop(c, "eddy-probe");
                match e.and_then(|e| v_str(ctx, e)) {
                    Some(n) => a.eddy_probe = Some((n, ctx.origin(c.span().offset()))),
                    None => ok = false,
                }
            }
            "endstop" if prop(c, "load-cell").is_some() => {
                // `endstop load-cell="<name>"`: home against the nozzle's
                // load cell (contact fitted from the force samples).
                shape(ctx, c, 0, &["load-cell"], false);
                match prop(c, "load-cell").and_then(|e| v_str(ctx, e)) {
                    Some(n) => a.load_cell = Some((n, ctx.origin(c.span().offset()))),
                    None => ok = false,
                }
            }
            "endstop" if prop(c, "stall").is_some() => {
                // `endstop stall="<stepper>" threshold=N`: sensorless homing
                // on that stepper's TMC2209 DIAG output.
                // `current=A`: optional run current of the axis's motors
                // for the homing (the threshold is tuned at it).
                shape(ctx, c, 0, &["stall", "threshold", "current"], false);
                let st = prop(c, "stall").and_then(|e| v_str(ctx, e));
                let cur = match prop(c, "current") {
                    None => Some(None),
                    Some(e) => match v_finite(ctx, e) {
                        Some(v) if v > 0.0 && v <= range("run-current").1 => Some(Some(v)),
                        Some(v) => {
                            ctx.err(
                                e.span().offset(),
                                format!(
                                    "homing `current` must be a positive number of amps up to {}, not {}",
                                    range("run-current").1,
                                    show(v)
                                ),
                            );
                            None
                        }
                        None => None,
                    },
                };
                let th = match req(ctx, c, "threshold") {
                    Some(e) => match v_int::<u32>(ctx, e) {
                        Some(v) if (1..=255).contains(&v) => Some(v as u8),
                        Some(v) => {
                            ctx.err(
                                e.span().offset(),
                                format!("threshold {v} is not in 1..=255 (the TMC2209 SGTHRS register; higher = more sensitive)"),
                            );
                            None
                        }
                        None => None,
                    },
                    None => None,
                };
                match (st, th, cur) {
                    (Some(stepper), Some(threshold), Some(current)) => {
                        a.stall = Some(crate::RawStall {
                            stepper,
                            threshold,
                            current,
                            origin: ctx.origin(c.span().offset()),
                        })
                    }
                    _ => ok = false,
                }
            }
            "endstop" => {
                a.endstop = endstop(ctx, c);
                ok &= a.endstop.is_some();
            }
            "probe-offset" => {
                // The Z switch probe's X/Y offset from the nozzle (probe
                // minus nozzle), for probing at a point (z-tilt).
                shape(ctx, c, 0, &["x", "y"], false);
                let x = prop(c, "x").map_or(Some(0.0), |e| v_finite(ctx, e));
                let y = prop(c, "y").map_or(Some(0.0), |e| v_finite(ctx, e));
                match (x, y) {
                    (Some(x), Some(y)) => {
                        a.probe_offset = Some((x, y, ctx.origin(c.span().offset())))
                    }
                    _ => ok = false,
                }
            }
            "input-shaper" => {
                a.input_shaper = input_shaper(ctx, c);
                ok &= a.input_shaper.is_some();
            }
            _ => {
                unknown_child(ctx, "axis", c, AXIS_CHILDREN);
                ok = false;
            }
        }
    }
    for need in ["position-min", "position-max"] {
        if !seen.iter().any(|n| n == need) {
            ctx.err(
                ctx.missing_at(node, need),
                format!("axis `{}` needs `{need}` (mm)", a.name),
            );
            ok = false;
        }
    }
    ok.then_some(a)
}

/// `trigger="low"|"high"` (required): the level is high.
fn trigger_level(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<bool> {
    let e = req(ctx, c, "trigger")?;
    v_enum(ctx, e, &[("high", true), ("low", false)])
}

/// `pull="none"|"up"|"down"`: `Some(None)` when not written.
fn pull(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<Option<Pull>> {
    match prop(c, "pull") {
        None => Some(None),
        Some(e) => v_enum(
            ctx,
            e,
            &[("none", Pull::None), ("up", Pull::Up), ("down", Pull::Down)],
        )
        .map(Some),
    }
}

/// `endstop "<device>:<input>" trigger="low"|"high" pull=... min-duration-us=...`
/// on an `axis`.
fn endstop(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<RawEndstop> {
    shape(ctx, c, 1, &["trigger", "pull", "min-duration-us"], false);
    let input = arg(ctx, c, 0, "the input reference").and_then(|e| reference(ctx, e));
    let trig = trigger_level(ctx, c);
    let pull = pull(ctx, c);
    let dur = match prop(c, "min-duration-us") {
        None => Some(0.0),
        Some(e) => match v_finite(ctx, e) {
            Some(v) if (0.0..=100_000.0).contains(&v) => Some(v),
            Some(v) => {
                ctx.err(
                    e.span().offset(),
                    format!("min-duration-us {v} is not in 0..=100000"),
                );
                None
            }
            None => None,
        },
    };
    Some(RawEndstop {
        input: input?,
        active_high: trig?,
        pull: pull?,
        min_duration_us: dur?,
    })
}

fn homing(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawHoming> {
    let mut h = RawHoming {
        direction: None,
        position: None,
        speed: None,
        second_speed: None,
        second_approach: None,
        retract: None,
        accel: None,
        xy: None,
        xy_speed: None,
        random_distance: None,
        hop: None,
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "direction" => {
                shape(ctx, c, 1, &[], false);
                h.direction = arg(ctx, c, 0, "\"min\" or \"max\"").and_then(|e| {
                    v_enum(ctx, e, &[("min", Direction::Min), ("max", Direction::Max)])
                });
                ok &= h.direction.is_some();
            }
            "position" => {
                h.position = number(ctx, c);
                ok &= h.position.is_some();
            }
            "speed" => {
                h.speed = positive(ctx, c);
                ok &= h.speed.is_some();
            }
            "second-speed" => {
                h.second_speed = positive(ctx, c);
                ok &= h.second_speed.is_some();
            }
            "second-approach" => match child_bool(ctx, c) {
                Some(b) => h.second_approach = Some(b),
                None => ok = false,
            },
            "retract" => {
                h.retract = positive(ctx, c);
                ok &= h.retract.is_some();
            }
            "accel" => {
                h.accel = positive(ctx, c);
                ok &= h.accel.is_some();
            }
            "xy-position" => {
                shape(ctx, c, 2, &[], false);
                let x = arg(ctx, c, 0, "the X position").and_then(|e| v_finite(ctx, e));
                let y = arg(ctx, c, 1, "the Y position").and_then(|e| v_finite(ctx, e));
                match (x, y) {
                    (Some(x), Some(y)) => h.xy = Some((x, y)),
                    _ => ok = false,
                }
            }
            "xy-speed" => {
                h.xy_speed = positive(ctx, c);
                ok &= h.xy_speed.is_some();
            }
            "random-distance" => {
                h.random_distance = number(ctx, c).filter(|v| {
                    let good = (0.0..=100.0).contains(v);
                    if !good {
                        ctx.err(
                            c.span().offset(),
                            format!("`random-distance` must be 0 to 100 mm, got {v}"),
                        );
                    }
                    good
                });
                ok &= h.random_distance.is_some();
            }
            "hop" => {
                h.hop = number(ctx, c);
                ok &= h.hop.is_some();
            }
            _ => {
                unknown_child(ctx, "homing", c, HOMING_CHILDREN);
                ok = false;
            }
        }
    }
    for need in ["direction", "speed"] {
        if !seen.iter().any(|n| n == need) {
            ctx.err(
                ctx.missing_at(node, need),
                format!("`homing` needs `{need}`"),
            );
            ok = false;
        }
    }
    ok.then_some(h)
}

#[cfg(test)]
mod tests {
    /// The list in messages names the macro node by its constant.
    #[test]
    fn top_types_name_the_macro_node() {
        assert!(
            super::TOP_TYPES
                .split(", ")
                .any(|t| t == crate::macros::NODE)
        );
    }
}
