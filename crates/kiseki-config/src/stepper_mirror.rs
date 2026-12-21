// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `stepper-mirror`: free pins that copy steppers' STEP and DIR lines and
//! a marker that toggles at each motion tick, for a logic analyser
//! (`docs/config.md` "stepper-mirror", `fw/README.md` "Mirror pins for a
//! logic analyser"). The device sets a mirror in the same register write
//! as the pin it copies, so a mirror must be on that pin's GPIO port;
//! except a STEP mirror on a device built with `step-output
//! "precise-ring"`, which may be on the port of any STEP pin of the
//! device's steppers (its ring event writes a word per STEP port,
//! `docs/proposals/h7-precise-ring-proposal.md` decision 7). Derived into the
//! image's `step-mirror` build option.

use crate::{Errs, Origin, Ref, parse};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const CHILDREN: &str = "motion-tick, stepper";

/// The pins an RP2040 image may drive as mirrors: GPIO0, GPIO1 (Pi
/// header) and GPIO29 (servo header), the SKR Pico's only free GPIOs
/// (`docs/proposals/rp2040-motion-proposal.md`, decision 5). On another
/// board, only those of them its file has on a `header`: the rest may be
/// another chip's output (the Mellow Fly SHT36 V3's all are).
pub const RP2040_MIRROR_PINS: [&str; 3] = ["GPIO0", "GPIO1", "GPIO29"];

/// One stepper's mirrors.
#[derive(Clone, Debug, PartialEq)]
pub struct StepperMirror {
    /// The printer stepper's name.
    pub stepper: String,
    /// Its motor index on the device.
    pub motor: u8,
    /// MCU pin copying STEP.
    pub step: Option<String>,
    /// MCU pin copying DIR.
    pub dir: Option<String>,
    /// Where the line is.
    pub origin: Origin,
}

/// A resolved `stepper-mirror` with at least one pin.
#[derive(Clone, Debug, PartialEq)]
pub struct StepperMirrorConfig {
    /// The device every pin is on.
    pub device: usize,
    /// MCU pin toggled at each motion tick's entry.
    pub motion_tick: Option<String>,
    /// The steppers' mirrors, in the order written.
    pub steppers: Vec<StepperMirror>,
    /// Where the node is.
    pub origin: Origin,
}

impl StepperMirrorConfig {
    /// The `step-mirror` build option: `<marker>,<motor 0>,<motor 1>,...`
    /// in motor order (`-` for none, `<step>/<dir>`, `-/<dir>`), up to the
    /// last motor with a mirror.
    pub fn option_value(&self) -> String {
        let last = self.steppers.iter().map(|s| s.motor).max();
        let mut out = vec![self.motion_tick.clone().unwrap_or_else(|| "-".into())];
        if let Some(last) = last {
            for m in 0..=last {
                let e = self.steppers.iter().find(|s| s.motor == m);
                out.push(match e.map(|s| (&s.step, &s.dir)) {
                    Some((Some(s), None)) => s.clone(),
                    Some((Some(s), Some(d))) => format!("{s}/{d}"),
                    Some((None, Some(d))) => format!("-/{d}"),
                    _ => "-".into(),
                });
            }
        }
        out.join(",")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RawEntry {
    stepper: String,
    step: Option<Ref>,
    dir: Option<Ref>,
    origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawStepperMirror {
    motion_tick: Option<Ref>,
    entries: Vec<RawEntry>,
    origin: Origin,
}

/// Parse `stepper-mirror { motion-tick "<pin>"; stepper "<name>" step="<pin>" dir="<pin>" }`.
/// An empty block is no mirror. Layered, it merges like any node: an
/// empty one over an included mirror changes nothing (`remove
/// stepper-mirror` drops that).
pub(crate) fn stepper_mirror(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawStepperMirror> {
    let mut m = RawStepperMirror {
        motion_tick: None,
        entries: Vec::new(),
        origin: ctx.origin(node.span().offset()),
    };
    let mut ok = true;
    let mut tick_seen = false;
    for c in children(node) {
        let off = c.span().offset();
        match c.name().value() {
            "motion-tick" => {
                shape(ctx, c, 1, &[], false);
                if tick_seen {
                    ctx.err(off, "duplicate `motion-tick`");
                    ok = false;
                    continue;
                }
                tick_seen = true;
                match arg(ctx, c, 0, "the marker pin (`<device>:<pin>`)")
                    .and_then(|e| parse::reference(ctx, e))
                {
                    Some(r) => m.motion_tick = Some(r),
                    None => ok = false,
                }
            }
            "stepper" => {
                shape(ctx, c, 1, &["step", "dir"], false);
                let Some(name) = str_arg(ctx, c, 0, "the stepper's name") else {
                    ok = false;
                    continue;
                };
                let step = prop(c, "step").and_then(|e| parse::reference(ctx, e));
                let dir = prop(c, "dir").and_then(|e| parse::reference(ctx, e));
                if prop(c, "step").is_none() && prop(c, "dir").is_none() {
                    ctx.err_help(
                        off,
                        format!("stepper-mirror: stepper `{name}` names no mirror pin"),
                        Some("give `step=\"<device>:<pin>\"`, `dir=\"<device>:<pin>\"` or both"),
                    );
                    ok = false;
                    continue;
                }
                if (prop(c, "step").is_some() && step.is_none())
                    || (prop(c, "dir").is_some() && dir.is_none())
                {
                    ok = false;
                    continue;
                }
                m.entries.push(RawEntry {
                    stepper: name,
                    step,
                    dir,
                    origin: ctx.origin(off),
                });
            }
            _ => {
                unknown_child(ctx, "stepper-mirror", c, CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(m)
}

/// A pin's GPIO port letter (`PD8` -> `D`).
fn port(pin: &str) -> Option<char> {
    pin.strip_prefix('P')?.chars().next()
}

/// Resolve the `stepper-mirror` node: `steppers` are the config's
/// resolved steppers as (name, device, motor index) (board mode: the
/// board's motors), `written` every stepper name the config has (one that
/// failed to resolve has its own error, none is added here). Every pin on one device, a
/// single free MCU pin (claimed), on its stepper's STEP or DIR port
/// (a precise-ring device's STEP mirror: on any of its steppers' STEP
/// ports), listed once; each stepper once. `None`: no node, an empty one, or an
/// error (reported).
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    steppers: &[(&str, usize, u8)],
    written: &[String],
    raw: Option<RawStepperMirror>,
    e: &mut Errs,
) -> Option<StepperMirrorConfig> {
    let raw = raw?;
    if raw.motion_tick.is_none() && raw.entries.is_empty() {
        return None;
    }
    let errors = e.0.len();
    let mut failed = false;
    let mut device: Option<(usize, Origin)> = None;
    let mut seen: Vec<String> = Vec::new();
    // One pin reference: its device (the same for all), a single MCU pin,
    // listed once.
    let mut pin_of = |e: &mut Errs, r: &Ref, what: &str| -> Option<(usize, String)> {
        let di = find_dev(e, r)?;
        match &device {
            Some((d, o)) if *d != di => {
                e.at(
                    &r.origin,
                    format!(
                        "stepper-mirror {what}: `{}:{}` is on device `{}`, the node's other pins on `{}` ({})",
                        r.device,
                        r.resource,
                        devices[di].name,
                        devices[*d].name,
                        crate::firmware_options::at(o)
                    ),
                    Some("one device per `stepper-mirror`: its image drives the mirrors".into()),
                );
                return None;
            }
            Some(_) => {}
            None => device = Some((di, r.origin.clone())),
        }
        let b = &devices[di].board;
        let pin = match b.lookup(&r.resource) {
            Ok(t) => match t.pin() {
                Some(p) => p.as_str().to_string(),
                None => {
                    e.at(
                        &r.origin,
                        format!(
                            "stepper-mirror {what}: `{}` is not a single MCU pin",
                            r.resource
                        ),
                        Some("name a header signal pin (`EXP1.7`) or an MCU pin (`@PD8`)".into()),
                    );
                    return None;
                }
            },
            Err(m) => {
                e.at(&r.origin, format!("stepper-mirror {what}: {m}"), None);
                return None;
            }
        };
        // Pins the board uses with this link (link, SWD, buses, every
        // resource but a header's signal pins) are the firmware build's
        // refusal too: say it here, at `check`.
        let user = match b.resolve(&devices[di].choices) {
            Ok(dev) => kiseki_board::model::Pin::parse(&pin).and_then(|p| dev.pin_user(&p)),
            Err(_) => None,
        };
        if let Some(user) = user {
            e.at(
                &r.origin,
                format!(
                    "stepper-mirror {what}: MCU pin {pin} is used on board {} by {user}",
                    b.id
                ),
                Some("a mirror needs a free pin: a header signal pin nothing else uses".into()),
            );
            return None;
        }
        if seen.contains(&pin) {
            e.at(
                &r.origin,
                format!("stepper-mirror {what}: MCU pin {pin} is listed twice"),
                Some("each mirror needs a pin of its own".into()),
            );
            return None;
        }
        seen.push(pin.clone());
        Some((di, pin))
    };
    let motion_tick = match &raw.motion_tick {
        Some(r) => pin_of(e, r, "motion-tick").map(|(di, p)| {
            claim(e, &r.origin, di, &p, "stepper-mirror motion-tick".into());
            p
        }),
        None => None,
    };
    let mut out: Vec<StepperMirror> = Vec::new();
    let names: Vec<&str> = steppers.iter().map(|s| s.0).collect();
    for en in &raw.entries {
        let Some(&(_, sdev, motor)) = steppers.iter().find(|s| s.0 == en.stepper) else {
            if written.contains(&en.stepper) {
                // Its own error says why it did not resolve.
                failed = true;
                continue;
            }
            e.at(
                &en.origin,
                format!("stepper-mirror: no stepper named `{}`", en.stepper),
                Some(format!(
                    "{}steppers: {}",
                    did_you_mean(&en.stepper, names.iter().copied()),
                    names.join(", ")
                )),
            );
            continue;
        };
        if out.iter().any(|o| o.stepper == en.stepper) {
            e.at(
                &en.origin,
                format!("stepper-mirror: stepper `{}` is listed twice", en.stepper),
                Some("give its step= and dir= on one line".into()),
            );
            continue;
        }
        let board = &devices[sdev].board;
        let Some((res, bs)) = board.steppers().nth(usize::from(motor)) else {
            continue;
        };
        let mut pins = [None, None];
        for (slot, (r, what, real)) in pins.iter_mut().zip([
            (&en.step, "step", &bs.step.pin),
            (&en.dir, "dir", &bs.dir.pin),
        ]) {
            let Some(r) = r else { continue };
            let label = format!("stepper `{}` {what}", en.stepper);
            let Some((di, p)) = pin_of(e, r, &label) else {
                continue;
            };
            if di != sdev {
                e.at(
                    &r.origin,
                    format!(
                        "stepper-mirror {label}: `{}:{}` is on device `{}`, the stepper's motor on `{}`",
                        r.device, r.resource, devices[di].name, devices[sdev].name
                    ),
                    Some("a mirror is driven by the device that drives the motor".into()),
                );
                continue;
            }
            let upper = what.to_ascii_uppercase();
            // precise-ring: a STEP mirror on another STEP port of the
            // device (the ports of its steppers' STEP pins).
            let ring = devices[sdev]
                .firmware
                .step_output
                .as_ref()
                .is_some_and(|s| s.value == "precise-ring");
            let other_step_port = ring
                && what == "step"
                && steppers
                    .iter()
                    .filter(|s| s.1 == sdev)
                    .filter_map(|s| board.steppers().nth(usize::from(s.2)))
                    .any(|(_, b)| port(b.step.pin.as_str()) == port(&p));
            if port(&p) != port(real.as_str()) && !other_step_port {
                e.at(
                    &r.origin,
                    format!(
                        "stepper-mirror {label}: MCU pin {p} is not on port {} of the motor's {upper} pin \
                         ({}:{} {upper} is {real})",
                        port(real.as_str()).unwrap_or('?'),
                        devices[sdev].name,
                        res.name
                    ),
                    Some(format!(
                        "the device sets a mirror in the same register write as {upper}, so it must be a \
                         free pin of port {}{}; a motor without one cannot have this mirror",
                        port(real.as_str()).unwrap_or('?'),
                        if ring && what == "step" {
                            " or of another STEP port of the device (precise-ring)"
                        } else {
                            ""
                        }
                    )),
                );
                continue;
            }
            claim(e, &r.origin, di, &p, format!("stepper-mirror {label}"));
            *slot = Some(p);
        }
        let [step, dir] = pins;
        out.push(StepperMirror {
            stepper: en.stepper.clone(),
            motor,
            step,
            dir,
            origin: en.origin.clone(),
        });
    }
    if failed || e.0.len() != errors {
        return None;
    }
    let (device, _) = device?;
    // An RP2040 image mirrors on the three header pins it keeps free for
    // the analyser only: GPIO0 and GPIO1 (Pi header), GPIO29 (servo
    // header) (docs/proposals/rp2040-motion-proposal.md, decision 5), and
    // only those the board has on a header (`Board::on_header`).
    let board = &devices[device].board;
    let chip = &board.mcu.chip;
    if kiseki_board::build_target::build_target(chip)
        .is_some_and(|t| t.family == kiseki_board::build_target::ChipFamily::Rp2040)
    {
        let pins = motion_tick
            .iter()
            .chain(out.iter().flat_map(|s| s.step.iter().chain(s.dir.iter())));
        let bad: Vec<&String> = pins
            .filter(|p| !RP2040_MIRROR_PINS.contains(&p.as_str()) || !board.on_header(p.as_str()))
            .collect();
        if !bad.is_empty() {
            e.at(
                &raw.origin,
                format!(
                    "stepper-mirror: device `{}` is an RP2040: {} cannot be a mirror pin",
                    devices[device].name,
                    bad.iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Some(format!(
                    "an RP2040 image mirrors on {} only, and only on those board {} has on a header \
                     (another may be driven by a chip on the board)",
                    RP2040_MIRROR_PINS.join(", "),
                    board.id
                )),
            );
            return None;
        }
    }
    Some(StepperMirrorConfig {
        device,
        motion_tick,
        steppers: out,
        origin: raw.origin,
    })
}
