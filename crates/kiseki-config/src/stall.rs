// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `endstop stall="<stepper>" threshold=N`: sensorless homing on a TMC2209's
//! StallGuard4 DIAG output (docs/tmc2209.md "Sensorless homing").

use crate::{Axis, DeviceConfig, EndstopConfig, Errs, Origin, Pull, RawStall, StepperConfig};

/// Sensorless (stall) homing of one axis.
#[derive(Clone, Debug, PartialEq)]
pub struct StallConfig {
    /// Index in [`crate::PrinterConfig::steppers`] of the stepper whose DIAG
    /// output is the trigger. The stop still covers every motor of the axis.
    pub stepper: usize,
    /// `SGTHRS` (1..=255): a stall is signalled when `SG_RESULT <= 2 x
    /// SGTHRS` (datasheet Rev. 1.09 section 5.3, p. 29). Higher = more
    /// sensitive. Must be tuned on the machine.
    pub threshold: u8,
    /// `current=A`: RMS run current of every motor of the axis (CoreXY: A
    /// and B) for the homing, restored to each motor's `run-current`
    /// afterwards; `None` homes at the run current. The current changes the
    /// StallGuard reading (datasheet Rev. 1.09 section 11.4, p. 59), so the
    /// threshold is tuned at this current.
    pub current: Option<f64>,
    /// The board jumper that joins DIAG to the input, if the board has one
    /// (must be fitted).
    pub jumper: Option<String>,
}

/// Lowest motor speed at which StallGuard drives DIAG, rev/s (PROPOSED):
/// the speed `STALL_ENABLE_FRACTION x homing speed` (TCOOLTHRS) must be at
/// least this, so the homing speed at least 1 rev/s. The datasheet (Rev.
/// 1.09 section 11.5, p. 59): "Very low motor velocities (for many motors
/// well below one revolution per second) generate low back EMF and make the
/// measurement unstable".
pub const STALL_MIN_RPS: f64 = 0.5;

/// Fraction of the homing speed above which StallGuard drives DIAG
/// (TCOOLTHRS is the TSTEP of this speed, datasheet Rev. 1.09 p. 29): DIAG
/// stays gated off while the homing move accelerates through the low
/// speeds. PROPOSED 2026-11-27.
pub const STALL_ENABLE_FRACTION: f64 = 0.5;

/// Resolve a stall endstop: the DIAG route on the board (driver `diag` pin,
/// its jumper, the input on the same pin) becomes the axis's trigger input
/// (active high, no debounce: DIAG is a pulse, datasheet p. 59).
pub(crate) fn resolve_stall(
    e: &mut Errs,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    devices: &[DeviceConfig],
    steppers: &[StepperConfig],
    ax: Axis,
    rs: &RawStall,
    _warnings: &mut Vec<kiseki_kdl::Diagnostic>,
) -> Option<(EndstopConfig, StallConfig)> {
    let o = &rs.origin;
    let Some(si) = steppers.iter().position(|s| s.name == rs.stepper) else {
        e.at(
            o,
            format!(
                "axis {ax}: `stall=\"{}\"`: no such stepper{}",
                rs.stepper,
                e.found(&rs.stepper, "stepper")
            ),
            Some(format!(
                "{}steppers: {}",
                kiseki_kdl::did_you_mean(&rs.stepper, steppers.iter().map(|s| s.name.as_str())),
                steppers
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        );
        return None;
    };
    let s = &steppers[si];
    if !s.role.moves(ax) {
        e.at(
            o,
            format!(
                "axis {ax}: stepper `{}` (role {}) does not move axis {ax}",
                s.name,
                s.role.name()
            ),
            None,
        );
        return None;
    }
    if s.driver.is_none() {
        e.at(
            o,
            format!(
                "axis {ax}: stepper `{}` has no TMC2209 configured over UART: StallGuard needs one",
                s.name
            ),
            Some(
                "a soldered TMC2209 on a driver bus, or `driver \"tmc2209\" sense-ohm=...` in a socket with a UART line"
                    .into(),
            ),
        );
        return None;
    }
    let dev = &devices[s.motor.device];
    let b = &dev.board;
    let Some(diag) = b
        .steppers()
        .find(|(r, _)| r.name == s.motor.name)
        .and_then(|(_, st)| st.driver.as_ref())
        .and_then(|d| d.diag.clone())
    else {
        e.at(
            o,
            format!(
                "axis {ax}: board `{}` does not route the DIAG output of stepper {} to the MCU",
                b.id, s.motor.name
            ),
            Some("use a switch endstop for this axis".into()),
        );
        return None;
    };
    if let Some(j) = &diag.jumper {
        match dev.choices.jumpers.get(j) {
            Some(true) => {}
            Some(false) => {
                e.at(
                    o,
                    format!(
                        "axis {ax}: the DIAG of stepper {} reaches the MCU only through jumper {j}, set `off` in device `{}`",
                        s.motor.name, dev.name
                    ),
                    Some(format!("fit the jumper and write `jumper \"{j}\" on`")),
                );
                return None;
            }
            None => {
                e.at(
                    o,
                    format!(
                        "axis {ax}: the DIAG of stepper {} reaches the MCU only through jumper {j}: state that it is fitted",
                        s.motor.name
                    ),
                    Some(format!(
                        "fit the jumper on the board and write `jumper \"{j}\" on` in device `{}`",
                        dev.name
                    )),
                );
                return None;
            }
        }
    }
    let resolved = match b.resolve(&dev.choices) {
        Ok(r) => r,
        Err(m) => {
            e.at(o, format!("axis {ax}: {m}"), None);
            return None;
        }
    };
    let table = resolved.input_table();
    let Some(index) = table.iter().position(|t| t.pin == diag.pin) else {
        e.at(
            o,
            format!(
                "axis {ax}: the DIAG pin {} of stepper {} is not an input of board `{}`",
                diag.pin.as_str(),
                s.motor.name,
                b.id
            ),
            None,
        );
        return None;
    };
    if index >= 32 {
        e.at(
            o,
            format!("axis {ax}: DIAG input index {index} beyond 32"),
            None,
        );
        return None;
    }
    // A Z axis carries the bed or gantry and may drop while a motor is
    // released (bean ksk-cibe). Without `current=` the homing releases only
    // the DIAG stepper, and only to switch it from SpreadCycle to
    // StealthChop and back (a StealthChop one keeps its bring-up setup,
    // StallGuard settings included, and is not released): refused.
    if ax == Axis::Z
        && rs.current.is_none()
        && s.driver
            .as_ref()
            .is_some_and(|d| d.chopper == crate::Chopper::SpreadCycle)
    {
        e.at(
            o,
            format!(
                "axis {ax}: sensorless homing on stepper `{}` is not supported: it prints in SpreadCycle and would be released for the switch to StealthChop (StallGuard works only there) and again for the switch back after Z is homed, and the axis can drop while unpowered",
                s.name
            ),
            Some(format!(
                "home Z on a switch or probe, or run stepper `{}` in `driver-mode \"stealthchop\"` (then nothing is released)",
                s.name
            )),
        );
        return None;
    }
    if let Some(i) = rs.current {
        if ax == Axis::Z {
            // Every motor of the axis is released for the current change
            // (the device refuses register writes on an enabled motor), the
            // restore after Z is marked homed included: a Z axis carries
            // the bed or gantry and may drop while released. Refused until
            // that is decided (bean ksk-cibe).
            e.at(
                o,
                format!(
                    "axis {ax}: homing `current={i}` on a Z stall axis is not supported: each Z motor would be released for the current change and the axis can drop while unpowered"
                ),
                Some("remove `current=` from the Z endstop (Z homes at the run current)".into()),
            );
            return None;
        }
        if !homing_current_ok(e, o, steppers, ax, i) {
            return None;
        }
    }
    let slot = &table[index];
    claim(
        e,
        o,
        s.motor.device,
        diag.pin.as_str(),
        format!("the stall endstop of axis {ax}"),
    );
    Some((
        EndstopConfig {
            device: s.motor.device,
            name: slot.name.clone(),
            index: index as u8,
            // DIAG is a push-pull output (pin table: DO): no MCU pull.
            pull: Pull::None,
            pull_from_config: true,
            external_pull: slot.external_pull,
            active_high: true,
            min_duration_us: 0.0,
        },
        StallConfig {
            stepper: si,
            threshold: rs.threshold,
            current: rs.current,
            jumper: diag.jumper.clone(),
        },
    ))
}

/// `current=A` of axis `ax`: every motor of the axis gets it for the homing,
/// so each needs a TMC2209 on UART and `A` at most its `run-current`, its
/// `max-current` and the driver's limit for its sense resistor. False
/// (errors reported) if not.
fn homing_current_ok(
    e: &mut Errs,
    o: &Origin,
    steppers: &[StepperConfig],
    ax: Axis,
    i: f64,
) -> bool {
    let mut ok = true;
    for s in steppers.iter().filter(|s| s.role.moves(ax)) {
        let Some(d) = &s.driver else {
            e.at(
                o,
                format!(
                    "axis {ax}: homing `current={i}`: stepper `{}` moves axis {ax} but has no TMC2209 configured over UART, so its current cannot be set for the homing",
                    s.name
                ),
                Some("remove `current=`, or give every motor of the axis a UART driver".into()),
            );
            ok = false;
            continue;
        };
        // Above the run current a homing gains nothing (StallGuard needs
        // no more current to see the stall) and the axis only hits its end
        // harder.
        if i > d.run_current {
            e.at(
                o,
                format!(
                    "axis {ax}: homing `current={i}` is above stepper `{}`'s run-current {} A: a homing current is for homing gentler than printing, never harder",
                    s.name, d.run_current
                ),
                Some(format!(
                    "use at most {} A (or remove `current=` to home at the run current)",
                    d.run_current
                )),
            );
            ok = false;
        }
        let hw = crate::tmc2209_max_current(d.sense_ohm);
        if i > hw {
            e.at(
                o,
                format!(
                    "axis {ax}: homing `current={i}` is above the TMC2209's {hw:.3} A with stepper `{}`'s {} Ohm sense resistor",
                    s.name, d.sense_ohm
                ),
                None,
            );
            ok = false;
        }
        if let Some(m) = d.max_current
            && i > m
        {
            e.at(
                o,
                format!(
                    "axis {ax}: homing `current={i}` is above stepper `{}`'s max-current {m} A",
                    s.name
                ),
                None,
            );
            ok = false;
        }
    }
    ok
}
