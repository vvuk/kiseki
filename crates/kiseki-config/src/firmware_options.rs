// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware options a printer config assigns to one device: the
//! derivation behind `cargo build-fw <printer.kdl>` and, folded into the
//! image's build hash ([`expected_build_hash`]), the host's check that a
//! device runs an image built for this config
//! (`docs/firmware-build-proposal.md`, sections 2 to 4 and 6). One function
//! for both, so the two cannot drift.

use crate::eddy_probe::EddyProbeBusConfig;
use crate::{FirmwareView, Setting};
use kiseki_board::build_options::{BuildOptions, OptionKey, log_default};
use kiseki_board::build_target::{ChipFamily, build_target};
use kiseki_board::model::Bootloader;
use kiseki_kdl::Origin;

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

/// Whether firmware with the CAN bridge exists (`docs/can-bridge-proposal.md`
/// slice 2, bean ksk-dkgu). While it does not, [`refuse_unbuilt`] refuses a
/// device's `bridge` node for anything real (an image build, a bring-up on
/// hardware); the simulator and the derivation take it, so the host side is
/// tested. Slice 2 sets this to `true` (and may then remove the refusal).
pub const CAN_BRIDGE_FIRMWARE: bool = false;

/// The one refusal of what the config describes but no firmware builds yet:
/// a `bridge` node while [`CAN_BRIDGE_FIRMWARE`] is `false`. Called by
/// `cargo build-fw` (so no image claims a bridge it lacks), by the host's
/// bring-up of real devices (so no host waits for an interface that cannot
/// appear) and by `kiseki-printer check` without `--sim`. The firmware
/// build scripts refuse `KISEKI_CAN_BRIDGE` on their own
/// (`kiseki_fw_support::chip::can_bridge_refusal`), for a build in `fw/`
/// that does not come through `cargo build-fw`.
pub fn refuse_unbuilt(d: &crate::DeviceConfig) -> Result<(), String> {
    match &d.bridge {
        Some(b) if !CAN_BRIDGE_FIRMWARE => Err(format!(
            "device `{}`: `bridge \"{}\" interface=\"{}\"` ({}): the CAN bridge firmware is not \
             built yet (bean ksk-dkgu, docs/can-bridge-proposal.md), so no image has the bridge; \
             until it lands, remove the `bridge` node and reach the bus through a USB CAN adapter",
            d.name,
            b.link,
            b.interface,
            at(&b.origin)
        )),
        _ => Ok(()),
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

    // CAN bridge (docs/can-bridge-proposal.md): the board's CAN link as a
    // gs_usb interface beside the USB link. No bit rate: the OS sets it.
    if let Some(b) = &d.bridge {
        let node = format!("bridge \"{}\" ({})", b.link, at(&b.origin));
        if family != ChipFamily::H7 {
            return Err(format!(
                "device `{}`: {node}: the CAN bridge firmware is built for the STM32H7 only \
                 (board {} is {})",
                d.name, d.board.id, d.board.mcu.chip
            ));
        }
        if d.board.mcu.hse_hz.is_none() {
            return Err(format!(
                "device `{}`: {node}: board {} declares no crystal (`hse-hz`), which the bridge's \
                 CAN clock runs from",
                d.name, d.board.id
            ));
        }
        out.set(OptionKey::CanBridge, b.link.clone(), node);
    }

    // Eddy probe: the bus is built only for a device a probe is on.
    let probe = view.eddy_probe.as_ref().filter(|p| p.device == index);
    let probe_node =
        |p: &crate::FirmwareProbe| format!("eddy-probe \"{}\" ({})", p.name, at(&p.origin));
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
                "device `{}`: {} is on an STM32H7 device: the eddy probe bus is built for the STM32G0 \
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
                         put the probe on that bus with `i2c-bus \"<bus>\" from=\"{}:{}\"` and `bus=\"<bus>\"`",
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
    // The bus's clock and pull-ups are not build options: the device sets
    // them at run time from the configuration (user decision 2026-12-02).

    // Accelerometer: its driver is built only into the image of the device
    // that carries it (user decision 5 of the resonance measurement). No
    // option for a device without one: its build hash stays what it was.
    if let Some(a) = view.accelerometers.iter().find(|a| a.device == index) {
        let node = format!("accelerometer \"{}\" ({})", a.name, at(&a.origin));
        match family {
            ChipFamily::G0 => out.set(
                OptionKey::Accelerometer,
                a.resource.clone(),
                format!("from= of {node}"),
            ),
            ChipFamily::H7 | ChipFamily::Rp2040 => {
                return Err(format!(
                    "device `{}`: {node} is on an {} device: the accelerometer is read by the STM32G0 \
                     firmware only so far (docs/resonance-measurement-proposal.md slice 7); \
                     an image would claim a sensor it cannot read",
                    d.name,
                    if rp { "RP2040" } else { "STM32H7" }
                ));
            }
        }
    }

    // SPI bus: opened (clocked, configured, its pins taken) only by the
    // image of a device the config declares an `spi-bus` on (user decision
    // 2026-12-08). No declaration, no option: the image leaves the bus and
    // its pins alone, and its build hash stays what it was. The loader
    // allows one per device.
    for b in view.spi_buses.iter().filter(|b| b.device == index) {
        out.set(
            OptionKey::SpiBus,
            b.option_value(),
            format!("spi-bus \"{}\" ({})", b.name, at(&b.origin)),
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
    stm32_only(fw.hardware_pwm.as_ref().map(|s| &s.origin), "hardware-pwm")?;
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
    if let Some(s) = &fw.hardware_pwm {
        set_fw(
            &mut out,
            OptionKey::HardwarePwm,
            on_off(s.value).into(),
            &s.origin,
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
    /// direct `fw/` build with no `KISEKI_*` variables reports.
    pub no_options: u64,
    /// The hash the config implies: the base with the options the config
    /// derives folded in. Equal to `base` for a device that has nothing to
    /// build (a simulated board, a `sim` link), which `cargo build-fw`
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
            ExpectedBuild {
                base,
                no_options,
                hash: opts.build_hash(base),
                options: opts.shaping_text(),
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
        }
    }

    /// The build device `index` is expected to run ([`expected_build`]).
    pub fn expected_build(&self, index: usize) -> ExpectedBuild {
        expected_build(&self.firmware_view(), index)
    }
}
