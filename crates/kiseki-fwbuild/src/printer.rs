// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer-config mode: one device of a printer config becomes the build
//! options of its image (`docs/firmware-build-proposal.md` sections 2 to 4).
//!
//! The config is read with [`PrinterConfig::load_firmware`]: the devices, the
//! eddy probe's bus and the `neopixel` nodes, nothing else, so a config whose
//! measured values are still PLACEHOLDERs builds (the measuring needs the
//! firmware). The derivation, [`derive`], is a pure function of that view; the
//! board-dependent checks of the `firmware` node, [`check_stm32`], call the
//! firmware build script's own functions (`kiseki-fw-support`), so the two
//! cannot disagree about what a pin or a motor name may be.

use crate::args::Args;
use crate::plan::{Plan, Where, assemble, board_option_value, target_of};
use kiseki_board::build_options::{BuildOptions, OptionKey};
use kiseki_board::build_target::ChipFamily;
use kiseki_board::model::Bootloader;
use kiseki_board::{Board, DeviceChoices};
use kiseki_config::eddy_probe::EddyProbeBusConfig;
use kiseki_config::{
    DeviceConfig, FirmwareConfig, FirmwareView, LoadOptions, PrinterConfig, Setting, Transport,
};
use kiseki_kdl::Origin;
use std::path::{Path, PathBuf};

/// Where a generic flag's meaning lives in a printer config, for the message
/// that refuses the flag.
fn config_home(key: OptionKey) -> &'static str {
    match key {
        OptionKey::Link => "the device's `link \"<name>\"` child",
        OptionKey::Bootloader => "the device's `bootloader` child",
        OptionKey::FlashKib => "the device's `flash-kib` child",
        OptionKey::DeviceId => "the `id=` of the device's `link`",
        OptionKey::CanBitrate => "the `bitrate=` of the device's CAN `link`",
        OptionKey::EddyProbe => "the top-level `eddy-probe` node (`sensor=` or `scl=`/`sda=`)",
        OptionKey::EddyProbeKhz => "`i2c-khz` in the `eddy-probe` node",
        OptionKey::EddyProbePullups => "`i2c-internal-pull-ups` in the `eddy-probe` node",
        OptionKey::HeatWithoutWatchdog => "the device's `heat-without-watchdog` child",
        OptionKey::Neopixel => "a `neopixel` node on the device (on iff there is one)",
        OptionKey::Watchdog => "`watchdog` in the device's `firmware` node",
        OptionKey::TickInRam => "`tick-in-ram` in the device's `firmware` node",
        OptionKey::StepOutput => "`step-output` in the device's `firmware` node",
        OptionKey::StatusPin => "`status-pin` in the device's `firmware` node",
        OptionKey::SparePins => "`spare-pins` in the device's `firmware` node",
        OptionKey::UnusedMotors => "`unused-motors` in the device's `firmware` node",
        OptionKey::FanPwm => "`fan-pwm` in the device's `firmware` node",
        _ => "the config",
    }
}

/// An origin as `file:line`.
fn at(o: &Origin) -> String {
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

/// Why a device has nothing to build, if so: a simulated board or a `sim`
/// link.
pub fn refuse_unbuildable(d: &DeviceConfig) -> Result<(), String> {
    if d.board.info.simulated {
        return Err(format!(
            "device `{}` is on board {}, which is marked `simulated #true`: it describes no \
             real hardware (simulator only) and has no firmware ({})",
            d.name,
            d.board.id,
            at(&d.origin)
        ));
    }
    if matches!(d.link.transport, Transport::Sim) {
        return Err(format!(
            "device `{}` has a `sim=#true` link: it is a simulated device, there is no firmware \
             to build ({})",
            d.name,
            at(&d.link.origin)
        ));
    }
    Ok(())
}

/// The options the config assigns to device `index`: a pure function of the
/// loaded view (the proposal's inventory, section 2.1, destination (b)).
pub fn derive(view: &FirmwareView, index: usize) -> Result<Derived, String> {
    let d = &view.devices[index];
    let family = target_of(&d.board)?.family;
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
    // The config's `link id=` is the id the image reports (DECIDED
    // 2026-12-01); no id: the image derives its own from the chip UID. Its
    // form was checked by the config loader (with the file and line).
    if let Some(id) = &d.link.device_id {
        out.set(
            OptionKey::DeviceId,
            id.clone(),
            format!("id= of {link_node}"),
        );
    }
    if let Some(bitrate) = d.can_bitrate {
        out.set(
            OptionKey::CanBitrate,
            bitrate.to_string(),
            format!("bitrate= of {link_node} (default 1000000)"),
        );
    }

    // Eddy probe: the bus is built only for a device a probe is on.
    let probe = view.eddy_probe.as_ref().filter(|p| p.device == index);
    let probe_node =
        |p: &kiseki_config::FirmwareProbe| format!("eddy-probe \"{}\" ({})", p.name, at(&p.origin));
    match (probe, family) {
        (Some(p), ChipFamily::G0) => {
            let spec = match (&p.bus, &p.pin_refs) {
                (EddyProbeBusConfig::Board { name, .. }, _) => name.clone(),
                (EddyProbeBusConfig::Pins { .. }, Some((a, b))) => format!("{a},{b}"),
                (EddyProbeBusConfig::Pins { scl, sda }, None) => format!("{scl},{sda}"),
            };
            out.set(
                OptionKey::EddyProbe,
                spec,
                format!("bus of {}", probe_node(p)),
            );
        }
        (Some(p), ChipFamily::H7) => {
            return Err(format!(
                "device `{}`: {} is on an STM32H723 device: the eddy probe bus is built for the STM32G0 \
                 only so far (bean ksk-19g5)",
                d.name,
                probe_node(p)
            ));
        }
        (Some(p), ChipFamily::Rp2040) => {
            // The RP2040 image drives the board's first `i2c-bus`.
            let first = d
                .board
                .buses
                .iter()
                .find(|b| matches!(b.kind, kiseki_board::model::BusKind::I2c { .. }))
                .map(|b| b.name.as_str());
            match &p.bus {
                EddyProbeBusConfig::Board { name, .. } if Some(name.as_str()) == first => {}
                _ => {
                    return Err(format!(
                        "device `{}`: {}: an RP2040 image drives the board's first i2c-bus ({}); \
                         name that bus with `sensor=\"{}:{}\"`",
                        d.name,
                        probe_node(p),
                        first.unwrap_or("none"),
                        d.name,
                        first.unwrap_or("<bus>")
                    ));
                }
            }
        }
        // G0 without a probe: the bus is off (the generic default would be the
        // board's first i2c-bus; DECIDED 2026-12-01). Other families have no
        // probe bus to turn off, and the build refuses the option there.
        (None, ChipFamily::G0) => out.set(
            OptionKey::EddyProbe,
            "off",
            format!("no eddy-probe on device \"{}\"", d.name),
        ),
        (None, _) => {}
    }
    if let Some(p) = probe {
        let from = probe_node(p);
        out.set(
            OptionKey::EddyProbeKhz,
            p.i2c_khz.to_string(),
            format!("i2c-khz of {from} (default 400)"),
        );
        out.set(
            OptionKey::EddyProbePullups,
            if p.i2c_internal_pull_ups {
                "internal"
            } else {
                "external"
            },
            format!("i2c-internal-pull-ups of {from} (default #false)"),
        );
    }

    if !rp {
        // The LED chain driver is built only when a `neopixel` is on the device.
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
    let stm32_only = |s: Option<&Origin>, what: &str| -> Result<(), String> {
        match s {
            Some(o) if rp => Err(format!(
                "device `{}`: `{what}` does not apply to an RP2040 image ({}); the firmware node of \
                 an RP2040 device takes `watchdog` only",
                d.name,
                at(o)
            )),
            _ => Ok(()),
        }
    };
    stm32_only(fw.tick_in_ram.as_ref().map(|s| &s.origin), "tick-in-ram")?;
    stm32_only(fw.step_output.as_ref().map(|s| &s.origin), "step-output")?;
    stm32_only(fw.status_pin.as_ref().map(|s| &s.origin), "status-pin")?;
    stm32_only(fw.spare_pins.as_ref().map(|s| &s.origin), "spare-pins")?;
    stm32_only(
        fw.unused_motors.as_ref().map(|s| &s.origin),
        "unused-motors",
    )?;
    stm32_only(fw.fan_pwm.as_ref().map(|s| &s.origin), "fan-pwm")?;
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
    if let Some(s) = &fw.unused_motors {
        set_fw(
            &mut out,
            OptionKey::UnusedMotors,
            s.value.join(","),
            &s.origin,
        );
    }
    if let Some(s) = &fw.fan_pwm {
        set_fw(&mut out, OptionKey::FanPwm, s.value.clone(), &s.origin);
    }
    Ok(out)
}

/// The checks of the firmware build script that depend on the board, run
/// here with its own functions so a bad `firmware` node is an error with the
/// config's file and line instead of a build script failure. (The build script
/// stays the last word: timers, budgets and the rest are checked there.)
pub fn check_stm32(d: &DeviceConfig, derived: &Derived) -> Result<(), String> {
    use kiseki_fw_support::tables;
    let family = target_of(&d.board)?.family;
    if family == ChipFamily::Rp2040 {
        return Ok(());
    }
    let g0 = family == ChipFamily::G0;
    let fw: &FirmwareConfig = &d.firmware;
    let fail =
        |o: &Origin, what: String| -> String { format!("device `{}`: {what} ({})", d.name, at(o)) };
    if let Some(s) = &fw.tick_in_ram
        && s.value
        && !g0
    {
        return Err(fail(
            &s.origin,
            format!(
                "`tick-in-ram #true`: tick-in-ram is implemented for the STM32G0 only (board {}); \
                 write `tick-in-ram #false` or leave it out",
                d.board.id
            ),
        ));
    }
    if let Some(s) = &fw.step_output
        && s.value == "timed"
        && !g0
    {
        return Err(fail(
            &s.origin,
            format!(
                "`step-output \"timed\"` is built for the STM32G0 only (board {}); leave it out",
                d.board.id
            ),
        ));
    }
    let choices = DeviceChoices {
        link: d.choices.link.clone(),
        bootloader: d.choices.bootloader.clone(),
        flash_kib: d.choices.flash_kib,
        jumpers: Default::default(),
    };
    let device = d
        .board
        .resolve(&choices)
        .map_err(|e| format!("device `{}`: board {}: {e}", d.name, d.board.id))?;
    let status = fw.status_pin.as_ref();
    let led_pin = match (d.board.status_led(), status) {
        (_, Some(s)) => Some(
            tables::status_pin(&device, &s.value)
                .map_err(|e| {
                    fail(
                        &s.origin,
                        format!("`status-pin`: board {}: {e}", d.board.id),
                    )
                })?
                .pin,
        ),
        (Some((_, o)), None) => Some(o.pin.to_string()),
        (None, None) => {
            return Err(format!(
                "device `{}`: board {} has no `led`: set `status-pin \"<pin>\"` in its firmware node \
                 to choose a blink pin",
                d.name, d.board.id
            ));
        }
    };
    let status_only = (d.board.status_led().is_none() || status.is_some())
        .then_some(led_pin.as_deref())
        .flatten();
    let spare: Vec<&str> = fw
        .spare_pins
        .as_ref()
        .map(|s| s.value.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let mut res = tables::resources(&device, &spare, status_only).map_err(|e| {
        let o = fw
            .spare_pins
            .as_ref()
            .map(|s| &s.origin)
            .unwrap_or(&d.origin);
        fail(o, format!("board {}: {e}", d.board.id))
    })?;
    let unused: Vec<&str> = fw
        .unused_motors
        .as_ref()
        .map(|s| s.value.iter().map(String::as_str).collect())
        .unwrap_or_default();
    tables::park_motors(&mut res, &unused).map_err(|e| {
        let o = fw
            .unused_motors
            .as_ref()
            .map(|s| &s.origin)
            .unwrap_or(&d.origin);
        fail(o, format!("`unused-motors`: board {}: {e}", d.board.id))
    })?;
    // The probe bus, with the spare pins and the motors settled as the build
    // script does.
    if g0 {
        let get = |k: OptionKey| derived.options.iter().find(|(o, _, _)| *o == k);
        if let Some((_, spec, from)) = get(OptionKey::EddyProbe) {
            tables::eddy_probe_bus(&device, Some(spec), &mut res)
                .map_err(|e| format!("device `{}`: {from}: board {}: {e}", d.name, d.board.id))?;
        }
        let khz = get(OptionKey::EddyProbeKhz).map(|o| o.1.as_str());
        let pu = get(OptionKey::EddyProbePullups).map(|o| o.1.as_str());
        if khz.is_some() || pu.is_some() {
            tables::eddy_probe_bus_mode(khz, pu)
                .map_err(|e| format!("device `{}`: {e}", d.name))?;
        }
    }
    Ok(())
}

/// The load options of the tool: the repository's board directories (the
/// simulator-only boards too, so a config that uses one loads and is then
/// refused for what it is).
fn load_options(repo: &Path) -> LoadOptions {
    LoadOptions {
        board_dirs: vec![repo.join("configs/boards"), repo.join("configs/sim")],
    }
}

/// `cargo build-fw <printer.kdl> [--device NAME]`.
pub fn plan_printer(args: &Args, at_: &Where) -> Result<Plan, String> {
    // The config is the one source: generic flags are refused.
    if let Some((k, _)) = args.options.iter().find(|(k, _)| !k.is_bench()) {
        return Err(format!(
            "--{} is a generic-board option: in printer-config mode it comes from {} (the config is \
             the one source; edit it or an `include`/`replace` layer)",
            k.file_name(),
            config_home(*k)
        ));
    }
    let file = {
        let p = PathBuf::from(&args.input);
        if p.is_absolute() { p } else { at_.cwd.join(p) }
    };
    if !file.is_file() {
        return Err(format!("no printer config {}", file.display()));
    }
    let view = PrinterConfig::load_firmware(&file, &load_options(&at_.repo))
        .map_err(|e| format!("printer config {} does not load:\n{e}", file.display()))?;
    let names: Vec<&str> = view.devices.iter().map(|d| d.name.as_str()).collect();
    let index = match &args.device {
        Some(n) => view
            .devices
            .iter()
            .position(|d| d.name == *n)
            .ok_or_else(|| {
                format!(
                    "no device `{n}` in {}: {}devices: {}",
                    file.display(),
                    kiseki_kdl::did_you_mean(n, names.iter().copied()),
                    names.join(", ")
                )
            })?,
        None if view.devices.len() == 1 => 0,
        None => {
            return Err(format!(
                "{} has {} devices: say which one with `--device <name>` (devices: {})",
                file.display(),
                view.devices.len(),
                names.join(", ")
            ));
        }
    };
    let d = &view.devices[index];
    refuse_unbuildable(d)?;
    let derived = derive(&view, index)?;
    check_stm32(d, &derived)?;

    let mut options = BuildOptions::empty();
    let board_value = board_option_value(&d.board, &d.board_file, &at_.repo);
    options.set(OptionKey::Board, board_value);
    let mut sources = vec![format!(
        "board          <- device \"{}\" board= ({})",
        d.name,
        at(&d.origin)
    )];
    for (k, v, from) in &derived.options {
        options.set(*k, v.clone());
        sources.push(format!("{:<14} <- {from}", k.file_name()));
    }
    for (k, v) in &args.options {
        options.set(*k, v.clone());
        sources.push(format!("{:<14} <- --set {}", k.file_name(), k.file_name()));
    }
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let choices = DeviceChoices {
        link: Some(d.link.name.clone()),
        bootloader: d.choices.bootloader.clone(),
        flash_kib: d.choices.flash_kib,
        jumpers: Default::default(),
    };
    let board: &Board = &d.board;
    assemble(
        args,
        at_,
        d.board_file.clone(),
        board,
        options,
        &choices,
        Some(format!("{stem}-{}", d.name)),
        sources,
    )
}
