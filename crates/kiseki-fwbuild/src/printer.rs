// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer-config mode: one device of a printer config becomes the build
//! options of its image.
//!
//! The config is read with [`PrinterConfig::load_firmware`]: the devices, the
//! declared buses and their users' bus facts, and the `neopixel` nodes,
//! nothing else, so a config whose
//! measured values are still PLACEHOLDERs builds (the measuring needs the
//! firmware). The derivation, [`derive`], is a pure function of that view; the
//! board-dependent checks of the `firmware` node, [`check_stm32`], call the
//! firmware build script's own functions (`kiseki-fw-support`), so the two
//! cannot disagree about what a pin or a motor name may be.

use crate::args::Args;
use crate::plan::{Plan, Where, assemble, board_option_value, target_of};
use kiseki_board::build_options::{BuildOptions, OptionKey};
use kiseki_board::build_target::ChipFamily;
use kiseki_board::{Board, DeviceChoices};
use kiseki_config::FirmwareView;
pub use kiseki_config::firmware_options::{Derived, at, derive};
use kiseki_config::{DeviceConfig, FirmwareConfig, LoadOptions, PrinterConfig, Transport};
use kiseki_kdl::Origin;
use std::path::{Path, PathBuf};

/// Why a device has nothing to build, if so: a simulated board, a `sim`
/// link or a process of the host.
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
    if matches!(d.link.transport, Transport::Process) {
        return Err(format!(
            "device `{}` is a process of the Linux host that ks-printer starts itself: there is \
             no firmware to build or flash ({})",
            d.name,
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

/// The checks of the firmware build script that depend on the board, run
/// here with its own functions so a bad `firmware` node is an error with the
/// config's file and line instead of a build script failure. (The build script
/// stays the last word: timers, budgets and the rest are checked there.)
pub fn check_stm32(d: &DeviceConfig, derived: &Derived) -> Result<(), String> {
    resolve_stm32(d, derived).map(|_| ())
}

/// [`check_stm32`], returning the tables the build script resolves for the
/// device (the driver table among them; `None` for a device that is no
/// STM32), so tests can compare them with the simulator's.
pub fn resolve_stm32(
    d: &DeviceConfig,
    derived: &Derived,
) -> Result<Option<kiseki_fw_support::tables::Resources>, String> {
    use kiseki_fw_support::tables;
    let family = target_of(&d.board)?.family;
    if family == ChipFamily::Rp2040 {
        return Ok(None);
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
        && s.value == "precise-dma"
        && family != ChipFamily::H7
    {
        return Err(fail(
            &s.origin,
            format!(
                "`step-output \"precise-dma\"` is built for the STM32H7 only (board {}){}; leave it out",
                d.board.id,
                if g0 {
                    ": the STM32G0's DMA cannot reach the GPIO ports (RM0444 Rev 6 pp. 58-59), \
                     use `step-output \"precise-ring\"`"
                } else {
                    ""
                }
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
        // No `led` and no `status-pin`: the image has no status LED.
        (None, None) => None,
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
    // The unused motors as derived (the firmware node's and the motors no
    // stepper uses), as the build script parks them.
    let derived_unused = derived
        .options
        .iter()
        .find(|(k, _, _)| *k == OptionKey::UnusedMotors);
    let unused: Vec<&str> = derived_unused
        .map(|(_, v, _)| v.split(',').collect())
        .unwrap_or_default();
    tables::park_motors(&mut res, &unused).map_err(|e| {
        let o = fw
            .unused_motors
            .as_ref()
            .map(|s| &s.origin)
            .unwrap_or(&d.origin);
        fail(o, format!("`unused-motors`: board {}: {e}", d.board.id))
    })?;
    // Motor groups (precise-ring, precise-dma, burst on an STM32; derived): the build script's group
    // table, refused here with the role's file and line.
    if let Some((_, v, from)) = derived
        .options
        .iter()
        .find(|(k, _, _)| *k == OptionKey::MotorGroups)
    {
        tables::motor_groups(&res.motors, v)
            .map_err(|e| format!("device `{}`: {from}: board {}: {e}", d.name, d.board.id))?;
    }
    // precise-dma: at most five ports with STEP or DIR pins of the driven
    // motors, and no hardware PWM or LED chain on its timers (the build
    // script's checks).
    if let Some(s) = &fw.step_output
        && s.value == "precise-dma"
    {
        tables::precise_dma(&res)
            .and_then(|_| tables::precise_dma_timers(&res))
            .map_err(|e| {
                fail(
                    &s.origin,
                    format!("`step-output \"precise-dma\"`: board {}: {e}", d.board.id),
                )
            })?;
    }
    // precise-ring: at most five STEP ports (an event's words; the build
    // script's check; mirrors are checked there).
    if let Some(s) = &fw.step_output
        && s.value == "precise-ring"
    {
        tables::precise_ring_bits(&res, &[]).map_err(|e| {
            fail(
                &s.origin,
                format!("`step-output \"precise-ring\"`: board {}: {e}", d.board.id),
            )
        })?;
    }
    // Burst on the G0 and the F103: a limit of 0 (not one step per tick
    // fits the period with the driven motors on their STEP ports) is
    // refused, as the build script refuses it, with its message.
    let burst = fw.step_output.as_ref().is_none_or(|s| s.value == "burst");
    let burst_chip = match family {
        ChipFamily::G0 => Some((kiseki_fw_support::step::BurstChip::G0, "G0_BURST_COST")),
        ChipFamily::F1 => Some((kiseki_fw_support::step::BurstChip::F1, "F1_BURST_COST")),
        _ => None,
    };
    if burst && let Some((chip, cost)) = burst_chip {
        let ports = tables::step_ports(&res).len() as u32;
        let driven = res.motors.iter().filter(|m| !m.unused).count() as u32;
        if kiseki_fw_support::step::max_steps_per_tick(chip, ports, driven) == Some(0) {
            return Err(format!(
                "device `{}`: board {}: burst step output: a motion tick with {driven} motors on {ports} STEP ports at one step per tick does not fit ({cost}; kiseki_fw_support::step::max_steps_per_tick)",
                d.name, d.board.id
            ));
        }
    }
    // The buses, with the spare pins and the motors settled as the build
    // script does: the accelerometer and its SPI bus, the drivers' bus, the
    // I2C bus, the accelerometer's pins, then a bus that is only opened.
    let get = |k: OptionKey| derived.options.iter().find(|(o, _, _)| *o == k);
    let err =
        |from: &str, e: String| format!("device `{}`: {from}: board {}: {e}", d.name, d.board.id);
    let spi = get(OptionKey::SpiBus);
    let spec = spi.map(|(_, v, _)| v.as_str());
    // The firmware's chip family (an STM32 here: the RP2040 returned above).
    let Some(fam) = kiseki_fw_support::chip::Family::of_chip(&d.board.mcu.chip) else {
        return Ok(None);
    };
    // Socket lines: the STM32H7, the STM32F4, the STM32F103 high-density
    // parts, and one on PA12 on the F103CB (the build script's check).
    tables::socket_lines(&res, &d.board.mcu.chip).map_err(|e| {
        let o = fw
            .unused_motors
            .as_ref()
            .map(|s| &s.origin)
            .unwrap_or(&d.origin);
        fail(o, format!("board {}: {e}", d.board.id))
    })?;
    // F1: no bus on the SWD pins (the build script's check, with the
    // config's file and line).
    if fam == kiseki_fw_support::chip::Family::F1 {
        for (kind, key) in [
            ("spi-bus", OptionKey::SpiBus),
            ("i2c-bus", OptionKey::I2cBus),
        ] {
            if let Some((_, v, from)) = get(key) {
                let pins =
                    tables::bus_option_pins(&d.board, kind, Some(v)).map_err(|e| err(from, e))?;
                tables::f1_swd_bus_pins(&format!("{kind} `{v}`"), &pins)
                    .map_err(|e| err(from, e))?;
            }
        }
    }
    let accel = match get(OptionKey::Accelerometer) {
        Some((_, a, from)) => tables::spi_bus_accelerometer(&d.board, &res, spec, Some(a))
            .map_err(|e| err(from, e))?,
        None => None,
    };
    // As the build script: no driver bus without the option or beside the
    // accelerometer (soldered SPI drivers then parked, socket SPI off).
    let spi_from = spi.map_or("the board's drivers", |(_, _, from)| from.as_str());
    tables::select_driver_spi(
        &d.board,
        &mut res,
        if accel.is_none() { spec } else { None },
    )
    .map_err(|e| err(spi_from, e))?;
    let f1 = fam == kiseki_fw_support::chip::Family::F1;
    if (g0 || f1)
        && let Some((_, spec, from)) = get(OptionKey::I2cBus)
        && let Some(bus) =
            tables::eddy_probe_bus(&device, Some(spec), &mut res, fam).map_err(|e| err(from, e))?
        && f1
        && tables::stm32f1_i2c_parts(&bus.periph).is_none()
    {
        // The F103 builds I2C2 only (K-553). `tables::eddy_probe_bus`
        // already offers only I2C2 on the F1 (`STM32F103_I2C`), so this
        // cannot fire today: a guard against a later table entry the
        // build script has no parts for.
        return Err(err(
            from,
            format!(
                "board {}: i2c-bus on {}: the STM32F103 firmware builds the eddy probe bus on I2C2 only",
                d.board.id, bus.periph
            ),
        ));
    }
    // The accelerometer's bus and pins (the G0 and the F1; the H7 is
    // refused by the config before this).
    if let (Some(a), Some((_, _, from))) = (&accel, spi) {
        tables::accelerometer(&device, a, &mut res, fam).map_err(|e| err(from, e))?;
    }
    if let Some((_, _, from)) = spi
        && accel.is_none()
    {
        tables::driver_spi(&mut res, fam).map_err(|e| err(from, e))?;
    }
    // The driver table (the build script's resolver): the socket modules on
    // usable sockets, every route built for this chip.
    let (modules, modules_from) = match get(OptionKey::SocketModules) {
        Some((_, v, from)) => (
            kiseki_board::build_options::parse_socket_modules(v).map_err(|e| err(from, e))?,
            from.as_str(),
        ),
        None => (Vec::new(), "the board's drivers"),
    };
    tables::driver_table(&d.board, &mut res, &modules, fam).map_err(|e| err(modules_from, e))?;
    // The comm pins of module-less sockets (`comm-pin-idle`); the warnings
    // are the build script's to print.
    if let Some((_, v, from)) = get(OptionKey::CommPinIdle) {
        let idle = kiseki_board::build_options::parse_comm_pin_idle(v).map_err(|e| err(from, e))?;
        tables::comm_pin_idle(&d.board, &mut res, &idle, spec).map_err(|e| err(from, e))?;
    }
    if let Some((_, _, from)) = spi {
        tables::spi_bus_open(&d.board, &mut res, spec, accel.is_some(), fam)
            .map_err(|e| err(from, e))?;
    }
    Ok(Some(res))
}

/// The load options of the tool: exactly the host's, the `--board-dir` and
/// `--include-dir` directories (relative to the working directory) and the
/// `configs/` of the release package or deploy tree searched last, so a
/// config resolves its boards and includes as it does for `ks-printer`
/// (daemon and one-shots). A config that names a simulator-only board loads and is then
/// refused for what it is.
fn load_options(cwd: &Path, boards: &[String], includes: &[String]) -> LoadOptions {
    LoadOptions::for_program(
        boards.iter().map(|d| cwd.join(d)).collect(),
        includes.iter().map(|d| cwd.join(d)).collect(),
    )
}

/// The printer config INPUT names, loaded: its absolute path and view.
fn load(args: &Args, at_: &Where) -> Result<(PathBuf, FirmwareView), String> {
    let file = {
        let p = PathBuf::from(&args.input);
        if p.is_absolute() { p } else { at_.cwd.join(p) }
    };
    if !file.is_file() {
        return Err(format!("no printer config {}", file.display()));
    }
    let view = PrinterConfig::load_firmware(
        &file,
        &load_options(&at_.cwd, &args.board_dirs, &args.include_dirs),
    )
    .map_err(|e| format!("printer config {} does not load:\n{e}", file.display()))?;
    Ok((file, view))
}

/// A device of the config as `build`, `plan` and `clippy` without
/// `--device` see it (K-761).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EveryDevice {
    /// The device's name.
    pub name: String,
    /// Why it has nothing to build (a simulated board, a `sim` link, a process of the host), or
    /// is not reached by `flash`, `backup` and `restore` ([`by_hand`]), if
    /// so: it is skipped.
    pub skip: Option<String>,
    /// Skipped although it has firmware: the user has to flash it.
    pub by_hand: bool,
}

/// Why `ks-fw flash` cannot reach the device, and how to flash it by hand:
/// an RP2040 on a CAN link (`kiseki_flash` refuses it by itself).
fn by_hand(d: &DeviceConfig) -> Option<String> {
    let rp2040 = kiseki_board::build_target::ChipFamily::of_chip(&d.board.mcu.chip)
        == Some(kiseki_board::build_target::ChipFamily::Rp2040);
    (rp2040 && matches!(d.link.transport, Transport::Can { .. })).then(|| {
        format!(
            "device `{0}` is an RP2040 on CAN, which this program does not reach. To flash it: \
             `cargo fw build --config <printer config> --device {0}`, hold BOOT while plugging the board into USB, \
             and copy the .uf2 file to the drive that appears (docs/user/05-flashing.md)",
            d.name
        )
    })
}

/// Every device of the printer config INPUT, in the config's order.
pub fn every_device(args: &Args, at_: &Where) -> Result<Vec<EveryDevice>, String> {
    let (_, view) = load(args, at_)?;
    Ok(view
        .devices
        .iter()
        .map(|d| {
            let nothing = refuse_unbuildable(d).err();
            let hand = match (&nothing, &args.flash) {
                (None, Some(_)) => by_hand(d),
                _ => None,
            };
            EveryDevice {
                name: d.name.clone(),
                by_hand: hand.is_some(),
                skip: nothing.or(hand),
            }
        })
        .collect())
}

/// `e` with `device \`name\`: ` in front unless it names the device already.
pub fn naming(name: &str, e: String) -> String {
    if e.starts_with(&format!("device `{name}`")) {
        e
    } else {
        format!("device `{name}`: {e}")
    }
}

/// The plans of every device of the printer config INPUT (K-761), in the
/// config's order, each made as `--device <name>` makes it; `None` for a
/// skipped device. All are made before anything builds, so a config error
/// stops them all; a config with no buildable device is an error.
pub fn plan_every(args: &Args, at_: &Where) -> Result<Vec<(EveryDevice, Option<Plan>)>, String> {
    let devices = every_device(args, at_)?;
    if devices.iter().all(|d| d.skip.is_some()) {
        let why: Vec<String> = devices.iter().filter_map(|d| d.skip.clone()).collect();
        return Err(format!(
            "no device of {} {}:\n{}",
            args.input,
            if devices.iter().any(|d| d.by_hand) {
                "can be reached"
            } else {
                "has firmware to build"
            },
            why.join("\n")
        ));
    }
    let mut plans = Vec::new();
    for d in devices {
        let p = match d.skip {
            Some(_) => None,
            None => {
                let mut one = args.clone();
                one.device = Some(d.name.clone());
                Some(crate::plan::plan(&one, at_).map_err(|e| naming(&d.name, e))?)
            }
        };
        plans.push((d, p));
    }
    Ok(plans)
}

/// `cargo fw build --config <printer.kdl> [--device NAME]`: one device (without
/// `--device` the config's only one; `build`, `plan` and `clippy` without
/// `--device` go through [`every_device`] instead).
pub fn plan_printer(args: &Args, at_: &Where) -> Result<Plan, String> {
    let (file, view) = load(args, at_)?;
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
                "{} has {} devices: say which one with `--device <name>` (devices: {}; \
                 `build`, `plan` and `clippy` without --device cover them all)",
                file.display(),
                view.devices.len(),
                names.join(", ")
            ));
        }
    };
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = view.devices[index].name.clone();
    plan_view(args, at_, &view, index, format!("{stem}-{name}"))
}

/// The plan of device `index` of a loaded view (both modes): the derived
/// options, the board checks, the cargo command and the flash facts.
pub fn plan_view(
    args: &Args,
    at_: &Where,
    view: &FirmwareView,
    index: usize,
    copy_name: String,
) -> Result<Plan, String> {
    let d = &view.devices[index];
    refuse_unbuildable(d)?;
    let derived = derive(view, index)?;
    check_stm32(d, &derived)?;

    let mut options = BuildOptions::empty();
    let build_board = crate::plan::build_board(&d.board_file, &d.board_search, at_)?;
    let board_value = board_option_value(&d.board, &build_board.file, &at_.repo);
    options.set(OptionKey::Board, board_value);
    let mut sources = vec![format!(
        "board          <- device \"{}\" board= ({})",
        d.name,
        at(&d.origin)
    )];
    if !d.shadowed_boards.is_empty() {
        sources.push(format!(
            "note: {}",
            kiseki_config::search::shadow_note(&d.board.id, &d.board_file, &d.shadowed_boards)
        ));
    }
    for b in &d.board.bases {
        sources.push(format!(
            "based on {}: {}{}",
            b.id,
            b.file.display(),
            if b.beside() {
                ""
            } else {
                " (from the board search)"
            }
        ));
        if !b.shadowed.is_empty() {
            let others: Vec<String> = b.shadowed.iter().map(|p| p.display().to_string()).collect();
            sources.push(format!(
                "note: base board `{}` also exists in {}; using {}",
                b.id,
                others.join(", "),
                b.file.display()
            ));
        }
    }
    for (k, v, from) in &derived.options {
        options.set(*k, v.clone());
        sources.push(format!("{:<14} <- {from}", k.file_name()));
    }
    for (k, v) in &args.options {
        if let Some((_, _, from)) = derived.options.iter().find(|o| o.0 == *k) {
            return Err(format!(
                "--set {}={v}: the config gives `{}` already ({from}); change the config or drop --set",
                k.file_name(),
                k.file_name()
            ));
        }
        options.set(*k, v.clone());
        sources.push(format!("{:<14} <- --set {}", k.file_name(), k.file_name()));
    }
    let board: &Board = &d.board;
    let mut plan = assemble(
        args,
        at_,
        build_board,
        board,
        options,
        Some(copy_name),
        sources,
    )?;
    plan.flash.device = Some(d.name.clone());
    plan.flash.id = d.link.device_id.clone();
    plan.flash.previous_id = d.link.previous_id.clone();
    plan.flash.chip_suffix = d.link.chip_suffix;
    plan.flash.bridge = d.bridge.as_ref().map(|b| b.interface.clone());
    plan.flash.config_path = match &d.link.transport {
        Transport::Serial { path } => Some(path.clone()),
        _ => None,
    };
    if let Transport::Can {
        interface, bitrate, ..
    } = &d.link.transport
    {
        plan.flash.can_interface = Some(interface.clone());
        plan.flash.can_bitrate = Some(*bitrate);
    }
    Ok(plan)
}
