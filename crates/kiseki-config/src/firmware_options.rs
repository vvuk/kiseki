// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware options a printer config assigns to one device: the
//! derivation behind `cargo fw build --config <printer.kdl>` and, folded into the
//! image's build hash ([`expected_build_hash`]), the host's check that a
//! device runs an image built for this config
//!. One function
//! for both, so the two cannot drift.

use crate::{FirmwareView, Setting};
use kiseki_board::build_options::{BuildOptions, OptionKey, log_default};
use kiseki_board::build_target::{ChipFamily, build_target};
use kiseki_board::model::Bootloader;
use kiseki_kdl::Origin;

/// Board steppers a `precise-pio` image can drive: PIO0's four state
/// machines (`kiseki_fw_support::pio_run::MAX_MOTORS` in the firmware
/// workspace, which this crate cannot depend on).
pub const PRECISE_PIO_MAX_STEPPERS: usize = 4;

/// An origin as `file:line`.
pub fn at(o: &Origin) -> String {
    format!("{}:{}", o.file.display(), o.line)
}

/// The options derived for one device, with where each came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Derived {
    /// `(option, value, where it came from)`, in the order derived.
    pub options: Vec<(OptionKey, String, String)>,
}

impl Derived {
    fn set(&mut self, key: OptionKey, value: impl Into<String>, from: impl Into<String>) {
        self.options.push((key, value.into(), from.into()));
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

/// The one refusal of what the config describes but no firmware can be
/// built for: a `bridge` node on a device whose chip has no bridge
/// firmware (`kiseki_board::build_target::can_bridge_refusal`, the rule the
/// firmware build scripts read too: the STM32H723 and the STM32H750). Called by `cargo fw` and by the derivation (so no
/// image claims a bridge it lacks), by the host's bring-up of real devices
/// (so no host waits for an interface that cannot appear) and by
/// `ks-printer check` without `--sim`. The simulator takes the node on
/// any chip.
pub fn refuse_unbuilt(d: &crate::DeviceConfig) -> Result<(), String> {
    let Some(b) = &d.bridge else {
        return Ok(());
    };
    match kiseki_board::build_target::can_bridge_refusal(&d.board.mcu.chip) {
        None => Ok(()),
        Some(why) => Err(format!(
            "device `{}`: bridge \"{}\" ({}): {why} (board {})",
            d.name,
            b.link,
            at(&b.origin),
            d.board.id
        )),
    }
}

/// Whether an image on a chip of `family` with step output `output`
/// (`None`: the default, burst) carries motor groups: precise-ring,
/// precise-dma (one render per group, `kiseki_fw_support::dma_group`),
/// and burst on an STM32 (the fan-out at the flush,
/// `kiseki_fw_support::burst_group`). precise-pio and the RP2040's burst
/// run a group ungrouped.
pub fn carries_motor_groups(family: ChipFamily, output: Option<&str>) -> bool {
    match output.unwrap_or("burst") {
        "precise-ring" | "precise-dma" => true,
        "burst" => family != ChipFamily::Rp2040,
        _ => false,
    }
}

/// The options the config assigns to device `index`: a pure function of the
/// loaded view (the proposal's inventory, section 2.1, destination (b)).
pub fn derive(view: &FirmwareView, index: usize) -> Result<Derived, String> {
    let d = &view.devices[index];
    let family = build_target(&d.board.mcu.chip)
        .ok_or_else(|| {
            format!(
                "board {}: mcu \"{}\" has no firmware crate",
                d.board.id, d.board.mcu.chip
            )
        })?
        .family;
    let rp = family == ChipFamily::Rp2040;
    let fw = &d.firmware;
    let mut out = Derived::default();
    let device_node = format!("device \"{}\" ({})", d.name, at(&d.origin));
    let link_node = format!("link \"{}\" ({})", d.link.name, at(&d.link.origin));

    out.set(OptionKey::Link, d.link.name.clone(), link_node.clone());
    match &d.choices.bootloader {
        Some(Bootloader::None) => out.set(
            OptionKey::Bootloader,
            "none",
            format!("bootloader of {device_node}"),
        ),
        Some(Bootloader::Kind { kind, offset }) => out.set(
            OptionKey::Bootloader,
            format!("{kind}@{offset:#x}"),
            format!("bootloader of {device_node}"),
        ),
        None => {}
    }
    if let Some(k) = d.choices.flash_kib {
        out.set(
            OptionKey::FlashKib,
            k.to_string(),
            format!("flash-kib of {device_node}"),
        );
    }
    // The RP2040 image starts at the beginning of flash (the ROM boots
    // it): a bootloader offset is refused here, with the config's place,
    // as at build time (K-622 review finding 1).
    if rp
        && !d.board.info.simulated
        && !matches!(d.link.transport, crate::Transport::Sim)
        && let Ok(dev) = d.board.resolve(&d.choices)
        && dev.mcu.app_offset() != 0
    {
        return Err(format!(
            "{device_node}: board {}: an RP2040 image starts at the beginning of flash; a \
             bootloader offset ({:#x}) is not built (use `bootloader \"none\"`)",
            d.board.id,
            dev.mcu.app_offset()
        ));
    }
    // The config's `link id=` is the id the image reports (DECIDED
    // 2026-12-01); no id: the image derives its own from the chip UID. Its
    // form was checked by the config loader (with the file and line).
    // With `id-suffix="chip"` the image carries the prefix and the suffix
    // flag only, never the suffix: every device of one prefix (and the same
    // other options) gets the same image (user decision 2026-12-05).
    match (&d.link.device_id, d.link.chip_suffix) {
        (Some(id), true) => {
            let (prefix, _) =
                kiseki_proto::identity::split_chip_suffixed_id(id).ok_or_else(|| {
                    format!(
                        "device `{}`: `id=\"{id}\"` with `id-suffix=\"chip\"` is not `<prefix>-xxxx` ({})",
                        d.name,
                        at(&d.link.origin)
                    )
                })?;
            out.set(
                OptionKey::DeviceId,
                prefix,
                format!("prefix of id= of {link_node}"),
            );
            out.set(
                OptionKey::DeviceIdSuffix,
                "chip",
                format!("id-suffix= of {link_node}"),
            );
        }
        (Some(id), false) => out.set(
            OptionKey::DeviceId,
            id.clone(),
            format!("id= of {link_node}"),
        ),
        (None, _) => {}
    }
    if let Some(bitrate) = d.can_bitrate {
        out.set(
            OptionKey::CanBitrate,
            bitrate.to_string(),
            format!("bitrate= of {link_node} (default 1000000)"),
        );
    }
    if let Some(baud) = d.uart_baud {
        out.set(
            OptionKey::UartBaud,
            baud.to_string(),
            format!(
                "baud= of {link_node} (default {})",
                kiseki_board::build_options::UART_BAUD_DEFAULT
            ),
        );
    }

    // CAN bridge: the board's CAN link as a
    // gs_usb interface beside the USB link. No bit rate: the OS sets it.
    if let Some(b) = &d.bridge {
        let node = format!("bridge \"{}\" ({})", b.link, at(&b.origin));
        // The firmware build scripts' own rule (one definition).
        refuse_unbuilt(d)?;
        if d.board.mcu.hse_hz.is_none() {
            return Err(format!(
                "device `{}`: {node}: board {} declares no crystal (`hse-hz`), which the bridge's \
                 CAN clock runs from",
                d.name, d.board.id
            ));
        }
        out.set(OptionKey::CanBridge, b.link.clone(), node);
    }

    // I2C bus (the eddy probe's): opened only by the image of a device the
    // config declares an `i2c-bus` on (user decision 2026-12-08), from the
    // declaration alone; an unused declared bus is built in. No
    // declaration, no option: the image leaves every I2C block and its
    // pins alone. The loader allows one per device.
    for b in view.i2c_buses.iter().filter(|b| b.device == index) {
        let node = format!("i2c-bus \"{}\" ({})", b.name, at(&b.origin));
        match family {
            ChipFamily::G0 => {}
            ChipFamily::H7 | ChipFamily::F4 => {
                return Err(format!(
                    "device `{}`: {node} is on an {} device: the I2C bus (the eddy probe's) is built \
                     for the STM32G0, the STM32F103 and the RP2040 only so far",
                    d.name,
                    if family == ChipFamily::H7 {
                        "STM32H7"
                    } else {
                        "STM32F4"
                    }
                ));
            }
            // The F103 builds I2C2 (the firmware build checks the
            // peripheral; K-553). Its GPIO has no pull-up on an
            // open-drain or alternate-function pin (RM0008 Rev 21, Table
            // 20, p. 161): a bus that asks for the internal pull-ups would
            // run without them.
            ChipFamily::F1 => {
                if b.internal_pull_ups {
                    return Err(format!(
                        "device `{}`: {node}: `internal-pull-ups` on an STM32F103 device: its I2C pins have \
                         no internal pull-ups (the GPIO has none in open-drain or alternate-function mode); \
                         the bus needs pull-up resistors on the board or the probe",
                        d.name
                    ));
                }
            }
            ChipFamily::Rp2040 => {
                if b.board_bus.is_none() {
                    return Err(format!(
                        "device `{}`: {node}: an RP2040 image drives a board i2c-bus by name, not pins; \
                         write `i2c-bus \"{}\" from=\"{}:<board i2c-bus>\"`",
                        d.name, b.name, d.name
                    ));
                }
            }
        }
        out.set(OptionKey::I2cBus, b.option_value(), node);
    }
    // The bus's clock and pull-ups are not build options: the device sets
    // them at run time from the configuration (user decision 2026-12-02).

    // Accelerometer: the image has the accelerometer task only with an
    // `accelerometer` node on the device (user decision 2026-12-08). The
    // option names the board resource and no bus: the bus is the `spi-bus`
    // option's. The STM32G0 and STM32F103 firmware read one (the F103 on
    // SPI2 only: the firmware build checks the bus).
    if let Some(a) = view.accelerometers.iter().find(|a| a.device == index) {
        if !matches!(family, ChipFamily::G0 | ChipFamily::F1) {
            return Err(format!(
                "device `{}`: accelerometer \"{}\" ({}) is on an {} device: the accelerometer is read by the \
                 STM32G0 and STM32F103 firmware only so far; \
                 an image would claim a sensor it cannot read",
                d.name,
                a.name,
                at(&a.origin),
                match family {
                    ChipFamily::Rp2040 => "RP2040",
                    ChipFamily::F4 => "STM32F4",
                    _ => "STM32H7",
                }
            ));
        }
        out.set(
            OptionKey::Accelerometer,
            a.resource.clone(),
            format!("accelerometer \"{}\" ({})", a.name, at(&a.origin)),
        );
    }

    // Load cell: the image has the HX711 reader only with a `load-cell`
    // node on the device. Every STM32 family builds it (two GPIOs); the
    // RP2040 image has no reader.
    if let Some(l) = view.load_cells.iter().find(|l| l.device == index) {
        if rp {
            return Err(format!(
                "device `{}`: load-cell \"{}\" ({}) is on an RP2040 device: the RP2040 image has no load-cell reader",
                d.name,
                l.name,
                at(&l.origin)
            ));
        }
        out.set(
            OptionKey::LoadCell,
            l.resource.clone(),
            format!("load-cell \"{}\" ({})", l.name, at(&l.origin)),
        );
    }

    // SPI bus: opened (clocked, configured, its pins taken) only by the
    // image of a device the config declares an `spi-bus` on (user decision
    // 2026-12-08), from the declaration alone, whether or not anything on
    // the config uses it. No declaration, no option: the image
    // leaves the bus and its pins alone, and its build hash stays what it
    // was. The loader allows one per device.
    for b in view.spi_buses.iter().filter(|b| b.device == index) {
        let node = format!("spi-bus \"{}\" ({})", b.name, at(&b.origin));
        if rp {
            return Err(format!(
                "device `{}`: {node} is on an RP2040 device: the RP2040 image has no SPI bus",
                d.name
            ));
        }
        out.set(OptionKey::SpiBus, b.option_value(), node);
    }

    // The LED chain driver is built only when a `neopixel` is on the
    // device. Derived on every chip (an RP2040 too, user decision 4 of
    // 2026-12-16: one rule for every chip).
    let neo = view.neopixels.iter().find(|n| n.device == index);
    match neo {
        Some(n) => out.set(
            OptionKey::Neopixel,
            "board",
            format!("neopixel \"{}\" ({})", n.name, at(&n.origin)),
        ),
        None => out.set(
            OptionKey::Neopixel,
            "off",
            format!("no neopixel on device \"{}\"", d.name),
        ),
    }
    if d.heat_without_watchdog {
        out.set(
            OptionKey::HeatWithoutWatchdog,
            "1",
            format!("heat-without-watchdog of {device_node}"),
        );
    }

    // The `firmware` node.
    let node = |what: &str, o: &Origin| format!("{what} ({})", at(o));
    let set_fw = |out: &mut Derived, key: OptionKey, v: String, o: &Origin| {
        out.set(
            key,
            v,
            node(&format!("{} of the firmware node", key.file_name()), o),
        );
    };
    if let Some(Setting { value, origin }) = &fw.watchdog {
        set_fw(&mut out, OptionKey::Watchdog, on_off(*value).into(), origin);
    }
    // An RP2040 image runs wholly from SRAM and has the burst or the
    // precise-pio step output (docs/rp2040.md); the other options apply as
    // on the STM32.
    if rp {
        if let Some(s) = &fw.tick_in_ram {
            return Err(format!(
                "device `{}`: `tick-in-ram` ({}) does not apply to an RP2040 image: it always runs \
                 from SRAM; remove it",
                d.name,
                at(&s.origin)
            ));
        }
        // Not built in kiseki-fw-rp yet (`cargo fw build` refuses them
        // too): refuse here rather than only at the build.
        if let Some(s) = &fw.status_pin {
            return Err(format!(
                "device `{}`: `status-pin` ({}) is not built in kiseki-fw-rp yet (docs/rp2040.md); remove it",
                d.name,
                at(&s.origin)
            ));
        }
        if let Some(s) = &fw.spare_pins {
            return Err(format!(
                "device `{}`: `spare-pins` ({}) is not built in kiseki-fw-rp yet (docs/rp2040.md); remove it",
                d.name,
                at(&s.origin)
            ));
        }
        if let Some(s) = fw
            .step_output
            .as_ref()
            .filter(|s| s.value != "burst" && s.value != "precise-pio")
        {
            return Err(format!(
                "device `{}`: `step-output \"{}\"` ({}) is built for the STM32 only; an RP2040 image \
                 has `step-output \"burst\"` or `\"precise-pio\"`",
                d.name,
                s.value,
                at(&s.origin)
            ));
        }
    } else if let Some(s) = fw.step_output.as_ref().filter(|s| s.value == "precise-pio") {
        return Err(format!(
            "device `{}`: `step-output \"precise-pio\"` ({}) is built for the RP2040 only (board {}); \
             leave it out",
            d.name,
            at(&s.origin),
            d.board.id
        ));
    }
    if let Some(s) = &fw.tick_in_ram {
        set_fw(
            &mut out,
            OptionKey::TickInRam,
            on_off(s.value).into(),
            &s.origin,
        );
    }
    if let Some(s) = &fw.step_output {
        set_fw(&mut out, OptionKey::StepOutput, s.value.clone(), &s.origin);
    }
    if let Some(s) = &fw.status_pin {
        set_fw(&mut out, OptionKey::StatusPin, s.value.clone(), &s.origin);
    }
    if let Some(s) = &fw.spare_pins {
        set_fw(&mut out, OptionKey::SparePins, s.value.join(","), &s.origin);
    }
    // Unused motors: the firmware node's, and every motor no stepper uses
    // (inert in the image, user decision 2026-12-08; not in board mode,
    // whose bench image keeps every motor), in board order. Only motors
    // 0..7 can be left unused (the 8-bit availability mask on the wire):
    // a motor past them that no stepper uses is refused rather than left
    // live (no repo board has more than 8 motors). Names that are no board
    // stepper are kept, after the rest, for `cargo fw` to refuse.
    let all_unused = {
        let written: &[String] = fw.unused_motors.as_ref().map_or(&[], |s| &s.value);
        let mut derived = Vec::new();
        let mut list = Vec::new();
        for (i, (r, _)) in d.board.steppers().enumerate() {
            let free = !view.board_mode
                && !view
                    .motors_used
                    .iter()
                    .any(|&(di, m)| di == index && usize::from(m) == i);
            if free && i >= 8 {
                return Err(format!(
                    "device `{}`: motor `{}` (board motor {}) is used by no stepper, and an image \
                     leaves only the board's first 8 motors unused (the device's 8-bit motor \
                     availability mask): give it a stepper or build a board-mode image",
                    d.name,
                    r.name,
                    i + 1
                ));
            }
            if written.contains(&r.name) {
                list.push(r.name.clone());
            } else if free {
                list.push(r.name.clone());
                derived.push(r.name.clone());
            }
        }
        let all_unused = list.len() == d.board.steppers().count();
        let unknown: Vec<String> = written
            .iter()
            .filter(|w| !list.contains(w))
            .cloned()
            .collect();
        list.extend(unknown);
        let from = match (&fw.unused_motors, derived.is_empty()) {
            (Some(s), true) => node("unused-motors of the firmware node", &s.origin),
            (Some(s), false) => format!(
                "{} and motors no stepper uses ({})",
                node("unused-motors of the firmware node", &s.origin),
                derived.join(", ")
            ),
            (None, _) => format!("motors no stepper uses ({})", derived.join(", ")),
        };
        if !list.is_empty() {
            out.set(OptionKey::UnusedMotors, list.join(","), from);
        }
        all_unused
    };
    // Precise step output times the steps of driven motors: with none, the
    // image has no step path to time.
    if let Some(s) = &fw.step_output
        && s.value != "burst"
        && all_unused
    {
        return Err(format!(
            "device `{}`: `step-output \"{}\"` ({}) on a device whose image drives no motor \
             (no stepper uses one): remove it",
            d.name,
            s.value,
            at(&s.origin)
        ));
    }
    // precise-pio runs one PIO0 state machine per board stepper, indexed
    // by the stepper's place on the board whether a config uses it or not
    // (`kiseki-fw-rp` `pio_step`), so it takes a board of at most four
    // steppers; its program drives STEP high for a step, so every STEP pin
    // of the board is active high. `kiseki-fw-rp`'s build.rs refuses the
    // same two cases with the same words (the backstop for an options file
    // made by hand).
    if let Some(s) = fw.step_output.as_ref().filter(|s| s.value == "precise-pio") {
        if let Some((r, _)) = d.board.steppers().find(|(_, m)| m.step.active_low) {
            return Err(format!(
                "device `{}`: `step-output \"precise-pio\"` ({}): board {} has an active-low STEP \
                 pin (stepper `{}`), which the PIO program does not drive; use `step-output \
                 \"burst\"`",
                d.name,
                at(&s.origin),
                d.board.id,
                r.name
            ));
        }
        let n = d.board.steppers().count();
        if n > PRECISE_PIO_MAX_STEPPERS {
            return Err(format!(
                "device `{}`: `step-output \"precise-pio\"` ({}): board {} has {n} steppers, more \
                 than {PRECISE_PIO_MAX_STEPPERS} (one PIO0 state machine each, used or not); use \
                 `step-output \"burst\"`",
                d.name,
                at(&s.origin),
                d.board.id
            ));
        }
    }
    // Motor groups (`docs/proposals/motor-groups-proposal.md` section 3,
    // `docs/proposals/step-output-consolidation-proposal.md` section 4):
    // only on a device whose step output carries them (precise-ring,
    // precise-dma, and burst on an STM32: `carries_motor_groups`); on
    // every other output a
    // group runs ungrouped and the image's options stay as without it.
    // Board order: groups by leader, members by motor index.
    let carries = carries_motor_groups(family, fw.step_output.as_ref().map(|s| s.value.as_str()));
    let mut groups: Vec<&crate::FirmwareMotorGroup> = view
        .motor_groups
        .iter()
        .filter(|g| g.device == index && !g.motors.is_empty())
        .collect();
    groups.sort_by_key(|g| g.motors.iter().min().copied());
    if view.board_mode
        && !carries
        && let Some(g) = groups.first()
    {
        return Err(format!(
            "device `{}`: {} ({}): motor groups are built for `step-output \"burst\"` on an STM32, \
             `step-output \"precise-ring\"` and `step-output \"precise-dma\"` only; set one of \
             them in the firmware node, or delete the groups",
            d.name,
            g.what,
            at(&g.origin)
        ));
    }
    if carries && !groups.is_empty() {
        if groups.len() > kiseki_proto::MAX_MOTOR_GROUPS {
            return Err(format!(
                "device `{}`: {} motor groups on one device ({}); an image carries at most {} \
                 (its limit table has an entry per grouping): add `group=#false` to the roles \
                 that need no group",
                d.name,
                groups.len(),
                groups
                    .iter()
                    .map(|g| format!("{} at {}", g.what, at(&g.origin)))
                    .collect::<Vec<_>>()
                    .join(", "),
                kiseki_proto::MAX_MOTOR_GROUPS
            ));
        }
        let names: Vec<String> = d.board.steppers().map(|(r, _)| r.name.clone()).collect();
        let value = groups
            .iter()
            .map(|g| {
                g.motors
                    .iter()
                    .map(|&m| names.get(usize::from(m)).cloned().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .collect::<Vec<_>>()
            .join(",");
        let from = groups
            .iter()
            .map(|g| format!("{} ({})", g.what, at(&g.origin)))
            .collect::<Vec<_>>()
            .join(", ");
        out.set(OptionKey::MotorGroups, value, from);
    }
    // Socket modules (the driver table): the steppers' register-bus modules, or board mode's
    // `firmware { socket-modules }`, in board motor order.
    let modules: Vec<&crate::FirmwareModule> = view
        .socket_modules
        .iter()
        .filter(|m| m.device == index)
        .collect();
    if !modules.is_empty() {
        use kiseki_board::build_options::{SocketModule, render_socket_modules};
        let mut entries: Vec<(u8, SocketModule)> = modules
            .iter()
            .map(|m| {
                (
                    m.motor,
                    SocketModule {
                        motor: m.socket.clone(),
                        kind: m.kind,
                        address: m.address,
                    },
                )
            })
            .collect();
        entries.sort_by_key(|e| e.0);
        let value = render_socket_modules(&entries.into_iter().map(|e| e.1).collect::<Vec<_>>());
        let from = if view.board_mode {
            let o = &modules[0].origin;
            node("socket-modules of the firmware node", o)
        } else {
            format!(
                "the steppers' `driver` modules ({})",
                modules
                    .iter()
                    .map(|m| format!("{}: {}", m.socket, at(&m.origin)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        out.set(OptionKey::SocketModules, value, from);
    }
    // Idle comm pins (section 2.4): the firmware node's entries in board
    // motor order, the default `pull-up` ones dropped (one spelling, one
    // hash). The loads have refused what they can check.
    if let Some(s) = &fw.comm_pin_idle {
        use kiseki_board::build_options::{parse_comm_pin_idle, render_comm_pin_idle};
        let mut entries: Vec<(usize, (String, kiseki_board::build_options::CommPinIdle))> =
            Vec::new();
        for item in &s.value {
            for (motor, state) in parse_comm_pin_idle(item).map_err(|e| {
                format!(
                    "device `{}`: `comm-pin-idle` ({}): {e}",
                    d.name,
                    at(&s.origin)
                )
            })? {
                let i = d.board.motor_index(&motor).ok_or_else(|| {
                    format!(
                        "device `{}`: `comm-pin-idle` ({}): board {} has no stepper `{motor}`",
                        d.name,
                        at(&s.origin),
                        d.board.id
                    )
                })?;
                entries.push((usize::from(i), (motor, state)));
            }
        }
        entries.sort_by_key(|e| e.0);
        let value = render_comm_pin_idle(&entries.into_iter().map(|e| e.1).collect::<Vec<_>>());
        if !value.is_empty() {
            out.set(
                OptionKey::CommPinIdle,
                value,
                node("comm-pin-idle of the firmware node", &s.origin),
            );
        }
    }
    if let Some(s) = &fw.hardware_pwm {
        set_fw(
            &mut out,
            OptionKey::HardwarePwm,
            on_off(s.value).into(),
            &s.origin,
        );
    }
    // Analyser mirrors (`stepper-mirror`, K-631): the `step-mirror`
    // option of the device they are on, in any image (not only a bench
    // one). Its build hash term is the one `--set step-mirror` adds, so
    // the host expects exactly this image ([`expected_build`]).
    // On an RP2040 the loads allow only the mirror pins GPIO0, GPIO1 and
    // GPIO29 (`stepper_mirror.rs`).
    if let Some(m) = view.stepper_mirror.as_ref().filter(|m| m.device == index) {
        out.set(
            OptionKey::StepMirror,
            m.option_value(),
            format!("stepper-mirror ({})", at(&m.origin)),
        );
    }
    // Logging: always stated, so the build hash says whether the image logs
    // (the default depends on the writable window, the chip's flash after
    // the bootloader's offset).
    let flash_kib = match d.board.resolve(&d.choices) {
        Ok(r) => r.mcu.window_kib(),
        Err(_) => {
            let mut m = d.board.mcu.clone();
            m.flash_kib = d.choices.flash_kib.unwrap_or(m.flash_kib);
            if let Some(b) = &d.choices.bootloader {
                m.bootloader = b.clone();
            }
            m.window_kib()
        }
    };
    match &fw.log {
        Some(s) => set_fw(&mut out, OptionKey::Log, on_off(s.value).into(), &s.origin),
        None => out.set(
            OptionKey::Log,
            on_off(log_default(flash_kib)),
            format!(
                "default for a {flash_kib} KiB writable window (firmware node: `log #true` to log)"
            ),
        ),
    }
    Ok(out)
}

/// What the host expects a device's image to report as its build hash, and
/// the facts needed to say why a different value is a different image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedBuild {
    /// Board and link only (`Device::build_hash`; the board hash if the
    /// board cannot be resolved): what an image built before the options
    /// were hashed reports.
    pub base: u64,
    /// The base with no firmware option set but the resolved `log`: what a
    /// hand build in `fw/` with no options reported (before user decision
    /// 2026-12-08 removed that path; images on a board may still).
    pub no_options: u64,
    /// The hash the config implies: the base with the options the config
    /// derives folded in. Equal to `base` for a device that has nothing to
    /// build (a simulated board, a `sim` link), which `cargo fw`
    /// refuses.
    pub hash: u64,
    /// The firmware-shaping options the config derives, as the canonical
    /// text hashed (one `name "value"` per line; empty when `derived` is
    /// `false` or none applies).
    pub options: String,
    /// Whether the options could be derived (`false`: nothing to build).
    pub derived: bool,
    /// Why the config cannot be built as firmware (`derive` refused it, for
    /// instance an eddy probe on an STM32H7 device); `None` for a device
    /// with nothing to build (simulated board, `sim` link) too.
    pub error: Option<String>,
}

/// The expected build of device `index` of a view.
pub fn expected_build(view: &FirmwareView, index: usize) -> ExpectedBuild {
    let d = &view.devices[index];
    let resolved = d.board.resolve(&d.choices);
    let base = resolved
        .as_ref()
        .map_or_else(|_| d.board.hash(), |r| r.build_hash());
    // A direct build hashes its resolved `log` (the build scripts'
    // `with_resolved_log`), the default for the writable window.
    let window = resolved
        .as_ref()
        .map_or_else(|_| d.board.mcu.window_kib(), |r| r.mcu.window_kib());
    let no_options = BuildOptions::empty().with_resolved_log(window).map_or_else(
        |_| BuildOptions::empty().build_hash(base),
        |o| o.build_hash(base),
    );
    let unbuildable = d.board.info.simulated || matches!(d.link.transport, crate::Transport::Sim);
    match derive(view, index) {
        Ok(derived) if !unbuildable => {
            let mut opts = BuildOptions::empty();
            for (k, v, _) in &derived.options {
                opts.set(*k, v.clone());
            }
            // The image hash: the plain build hash, with the term of the
            // one bench option a config derives (`step-mirror`) when set.
            let mut options = opts.shaping_text();
            if let Some(m) = opts.get(OptionKey::StepMirror) {
                options.push_str(&format!("step-mirror \"{m}\"\n"));
            }
            ExpectedBuild {
                base,
                no_options,
                hash: opts.image_build_hash(base, &[]),
                options,
                derived: true,
                error: None,
            }
        }
        r => ExpectedBuild {
            base,
            no_options,
            hash: base,
            options: String::new(),
            derived: false,
            error: r.err().filter(|_| !unbuildable),
        },
    }
}

impl crate::PrinterConfig {
    /// The firmware view of a loaded config: what
    /// [`PrinterConfig::load_firmware`](crate::PrinterConfig::load_firmware)
    /// reads, taken from the full load.
    pub fn firmware_view(&self) -> FirmwareView {
        FirmwareView {
            file: std::path::PathBuf::new(),
            devices: self.devices.clone(),
            eddy_probe: self.eddy_probe.as_ref().map(|p| crate::FirmwareProbe {
                device: p.device,
                name: p.name.clone(),
                bus: p.bus.clone(),
                pin_refs: p.pin_refs.clone(),
                origin: p.origin.clone(),
            }),
            load_cells: self.load_cells.clone(),
            neopixels: self
                .neopixels
                .iter()
                .map(|n| crate::FirmwareNeopixel {
                    device: n.device,
                    name: n.name.clone(),
                    origin: n.origin.clone(),
                })
                .collect(),
            accelerometers: self.accelerometers.clone(),
            spi_buses: self.spi_buses.clone(),
            i2c_buses: self.i2c_buses.clone(),
            socket_modules: {
                let mut v: Vec<crate::FirmwareModule> = self
                    .steppers
                    .iter()
                    .filter_map(|st| {
                        let board = &self.devices[st.motor.device].board;
                        let kiseki_board::model::ResourceKind::Stepper(bs) =
                            &board.resource(&st.motor.name)?.kind
                        else {
                            return None;
                        };
                        let (kind, address, _) = crate::socket_tmc(st.module.as_ref(), bs)?;
                        Some(crate::FirmwareModule {
                            device: st.motor.device,
                            motor: st.motor.index,
                            socket: st.motor.name.clone(),
                            kind: crate::build_option_kind(kind)?,
                            address,
                            origin: st.origin.clone(),
                        })
                    })
                    .collect();
                v.sort_by_key(|m| (m.device, m.motor));
                v
            },
            motors_used: self
                .steppers
                .iter()
                .map(|st| (st.motor.device, st.motor.index))
                .collect(),
            board_mode: false,
            stepper_mirror: self.stepper_mirror.clone(),
            motor_groups: self
                .motor_groups
                .iter()
                .map(|g| crate::FirmwareMotorGroup {
                    device: g.device,
                    motors: {
                        let mut m: Vec<u8> = g
                            .members()
                            .iter()
                            .filter_map(|&i| self.steppers.get(i))
                            .map(|s| s.motor.index)
                            .collect();
                        m.sort_unstable();
                        m
                    },
                    what: g.label.clone(),
                    origin: g.origin.clone(),
                })
                .collect(),
        }
    }

    /// The build device `index` is expected to run ([`expected_build`]).
    pub fn expected_build(&self, index: usize) -> ExpectedBuild {
        expected_build(&self.firmware_view(), index)
    }
}
