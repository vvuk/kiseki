# 7. Thermal

Heaters, fans and temperature sensors follow the same split as motion:
knowledge on the host, enforcement that must not depend on the host on the
device. The device works entirely in raw ADC units and never computes a
temperature; the host converts, controls and decides limits.

Everything in this chapter runs on the simulator. On hardware, the SKR in
the Ender 3 has held the hotend at 200 °C and the bed at 60 °C on
bang-bang with the watchdog on (hardware tests 52 and 55, chapter 12) and
has run its fans and LEDs through prints; the
model-based controller, runaway detection and the thermal faults are
still owed (hwtest 53, 54 partly done, 56 to 61).

Reference: [`docs/thermal.md`](../thermal.md), which holds the full safety
argument, the sensor sources and the controller details.

## The loop

```mermaid
sequenceDiagram
    participant A as Device: ADC task
    participant D as Device: thermal chore
    participant H as Host: machine thermal
    A->>D: latest conversion per channel
    D->>D: sum 16 samples, check limits
    D-->>H: ThermalReport (raw sums, duties) every 250 ms
    H->>H: raw to degrees C, controller, monitor
    H->>D: heater/set (duty, deadline = report tick + 2 s)
    D->>D: PWM the output until the deadline
```

* The firmware's ADC task (`adc.rs`, thread mode) converts every board
  thermistor once per millisecond and publishes the latest values. The motion
  interrupt never touches the ADC.
* The thermal chore (`kiseki_fw_core::thermal::ThermalCore`, in H) samples
  each channel 16 times per report period (`OVERSAMPLE`) and sums them. Four
  times a second (`REPORT_HZ`) it checks every configured heater's limits on
  the sums and publishes a `ThermalReport`.
* The host (`kiseki_machine::heater`, driven by
  `kiseki_machine::peripherals`) converts the sums to temperatures with the
  sensor model, runs one controller step per report, and sends the duty as
  a `kiseki/heater/set` topic with a deadline 2 s after the report's
  device tick (`HOLD`).
* The device applies the duty by software time-proportioning (heaters with a
  configurable period, 100 ms by default; PWM outputs at 100 Hz, `PWM_OUTPUT_HZ`) and
  sets the output to 0 when the deadline passes without a fresh command.
  A `pwm-output` whose board-file entry names a timer channel
  (`pwm="TIM15_CH2"`) is instead driven by that timer's hardware PWM (see
  "Hardware PWM" below); heaters are always software.

Thermal control runs in every machine state, including during homing and
long moves: reports are kept in their own queue in the host `Client`
(`Client::take_thermal`) and processed by every wait loop.

## Device side

Code: [`crates/kiseki-fw-core/src/thermal.rs`](../../crates/kiseki-fw-core/src/thermal.rs)
(`ThermalCore`, `Pwm`, `check`, the `Thermal` HAL trait); tests in
`tests_thermal.rs`.

A heater is **inert until configured**. `kiseki/heater/cfg` (`HeaterConfig`)
binds it to an ADC channel and gives the raw limits the host computed from
the sensor model: hot limit, plausible range, largest jump between reports,
stuck-reading count and a runaway rule. Only then does the device accept
`heater/set`.

The device-side rules, all in raw units:

| rule | fault | what it catches |
|---|---|---|
| reading at or beyond the hot limit | `OverTemp` | control bug, wrong target |
| reading outside the plausible range | `SensorRange` | open or shorted sensor |
| reading changed too much between reports | `SensorJump` | loose contact |
| high duty for the rule's window without the reading rising | `HeatingStalled` | sensor off the block, heater disconnected |
| reading bit-identical for too long while heating | `SensorStuck` | frozen ADC |
| no new conversion in two reports | `SensorStale` | ADC task stalled |
| command deadline passed | `HeaterDeadline` (warning; output to 0) | host or link gone |

Every fault of severity `StopMotion` or above, from any source, turns every
heater off and **disarms** it: commands are refused until the host configures
the heater again, even after `kiseki/fault/clear`. A stale command arriving
after a clear therefore does nothing.

A configured heater's limits can only be tightened (`WouldWeaken`).
Loosening needs `kiseki/heater/release`, accepted only while the heater is
off. The device caps what a host may configure: command hold at most 3 s
(`HEATER_MAX_HOLD_MS`), runaway window at most 120 s, and so on.

A board's switched PWM-capable outputs are generic (`pwm-output` in the
board file, `kiseki/pwm/*` on the wire); `fan` and `led` are printer-config
roles placed on one. A fan can be linked to a heater (`FanLink` in
`PwmConfig`): the device forces its output on while that heater's sensor
reads above a threshold, whatever the host does. This is the heat-sink fan
rule.

## Host side

| piece | where |
|---|---|
| sensor curves: datasheet tables, beta, Steinhart-Hart, measured points, PT1000; the ADC divider | [`crates/kiseki-thermal/src/sensor.rs`](../../crates/kiseki-thermal/src/sensor.rs) `Curve`, `Divider` |
| controllers | `control.rs`: `Controller` trait, `BangBang`, `ModelController` |
| model identification from a recorded heat-up | `model.rs` `fit` |
| host-side runaway monitor in degrees | `monitor.rs` `Monitor`, `Alarm` |
| simulated plant | `plant.rs` `Plant` |
| config nodes `heater`, `fan`, `temperature-sensor`, `led` | `crates/kiseki-config/src/thermal.rs` |
| heater control and runaway monitor | `crates/kiseki-machine/src/heater.rs` |
| the report loop, fans, sensors, LEDs, all-off | `crates/kiseki-machine/src/peripherals.rs` |
| waits, calibration | `crates/kiseki-machine/src/machine.rs` |

Two controllers exist. **Bang-bang** switches full power around the target
with a hysteresis band. The **model** controller uses a first-order thermal
model (gain, time constant, dead time, optional fan loss) and is calibrated
from a recorded step response. The host's monitor adds the rules that need
temperatures and the target: not heating, temperature lost, falling while
heating, stuck on, and for the model controller a divergence check.

On any machine fault the host sends duty 0 to every heater before it halts
the devices. The device's deadline is the backstop if that message is lost.

Thermal control runs in every machine state, not only in `Ready`, so a
heated print and a heat wait behave the same on the simulator as they would
on hardware.

**Bound fans and sensors** (host rules; `docs/thermal.md`
"Bound fans"). A fan is manual (`M106`), heater-linked (`heater` +
`on-above`), or bound to one rule that sets its duty and refuses manual
commands:

* `fan { with-motors }`: on while any motor is enabled (an
  electronics-bay fan), with a delay after the motors are released;
* `fan { cool }`: keeps a `temperature-sensor` (a thermistor with no
  heater) below a target with a proportional band; failing to cool is
  never a fault.

**Single-colour LEDs** (`led "name" output="main:FAN0"`, G-code `SET_LED`)
drive a board `pwm-output` as a dimmable light (`docs/thermal.md` "LEDs").

## The hazard argument in brief

The primary requirement: a heater must not run away whatever the host, the
link or the control algorithm do. The full table (hazard, mechanism, where,
time bound) is in `docs/thermal.md`, "Safety argument". The shape of it:

| if this fails | this still holds |
|---|---|
| the host crashes or hangs | every heater command expires; output off within about 2 s |
| the link drops | USB disconnect: off at once. Silent loss: the deadline, then the host-loss timeout |
| the control loop computes a wrong duty | device hot limit; host refuses targets above `max-target` |
| the sensor fails | device range, jump, stale and stalled-heating rules |
| the firmware panics or faults | panic and fault handlers force heater pins inactive; watchdog resets |
| the motion interrupt dies | watchdog; the supervisor forces pins safe after 100 ms |
| the executor hangs | watchdog; the motion interrupt turns heaters off after 300 ms |
| the chip resets | pins are high impedance until the first instructions of `main` drive them inactive; heaters start unconfigured |
| the image has no watchdog | fw-core refuses to configure any heater |

**Not covered:** a shorted MOSFET or welded relay. The device can only fault
and call `Thermal::power_cutoff`, which drives nothing yet (bean ksk-jlm3).
A thermal fuse or the user's power switch is the only protection there.

## The watchdog and heating

Every image has the independent watchdog on, every chip and bootloader
(user decision 2026-12-03, ksk-6yzp). Hardware test 45 showed on the SKR
that the watchdog does not survive the reset into Katapult; the EBB36
(test 88) and the Octopus H723 (test 110) are not measured. A printer
config turns it off for bench work with `firmware { watchdog #false; }`.
Without the watchdog fw-core refuses `kiseki/heater/cfg` with `NoWatchdog`.

So **an image built without the watchdog cannot heat.** Two switches must both be
set to override: the build variable `KISEKI_HEAT_WITHOUT_WATCHDOG=1` and
`heat-without-watchdog #true` on the device in the printer config. The
simulator reports a watchdog, so simulated printers heat.

## Hardware PWM

Where a `pwm-output` pin is on a timer channel the firmware can use, the board file
says so (`pwm-output "FAN2" pin="PB15" active-low=#false pwm="TIM15_CH2"`, optional
`pwm-hz=`, default 100). `kiseki-board` checks the channel against its chip
table (`src/timers.rs`, from the datasheet); the firmware build
(`kiseki_fw_support::tables::hw_pwm`) refuses timers the firmware uses
itself and generates the set-up, the compare store and the safe-state writes
into `board.rs`.

```text
host PwmSet duty ──> fw-core ThermalCore::run (thermal chore)
                        │ software PWM: Pwm::advance -> set_pwm_output(on/off) per sample
                        └ hardware PWM: set_pwm_output_duty(duty) on change + every ADC sample
                                         │
                       BoardHal: compare = duty x period / 65 535 -> TIMx.CCRy (preloaded)
force_safe_levels / all_off ──> hw_pwm_safe(): CCR 0 + update event (inactive at once)
```

The host sees no difference: same wire, duty scale and reports; a
heater-linked fan is forced to full the same way; faults, host loss and
session end leave PWM outputs alone on both paths. A timer keeps running
through a hang (an output keeps its duty); a reset stops it. Board pins and the
measurement plan: `docs/thermal.md` "PWM outputs: hardware timer or software", hardware test #174.

## Addressable LEDs

Not thermal, but they live beside the fans and single-colour LEDs. The
host turns colours into frame bytes (colour order, brightness cap) and
sends them as 32-byte chunks into a staging buffer; the last chunk
latches the frame (`LedWrite::show`), so the device never shows half a
frame, and a newer frame replaces one still waiting. fw-core's
`led.rs` (link context, thread mode) sequences frames and the 500 µs
reset gap; the G0 driver (`fw/kiseki-fw-stm32/src/neopixel.rs`) runs a
timer in PWM mode with DMA reloading the compare register once per bit,
with no interrupt, so the motion interrupt only loses bus cycles while a
frame is on the wire. The simulator decodes the encoder's waveform
against the WS2812B and SK6812 windows. Details: `docs/thermal.md`
"Addressable LEDs".

## Bench images

The bench measurement image (`bench-stream`, chapter 10) never writes a
heater or PWM output pin and refuses every heater and PWM output configuration
(`ThermalError::Bench`). The thermal chore still runs so that its cost is
measured.

## Invariants

| invariant | why |
|---|---|
| the device never computes a temperature | sensor knowledge stays on the host; device rules stay simple and testable |
| a heater is off unless configured, armed, commanded and inside its deadline | no state reachable by omission leaves a heater on |
| any latched fault disarms every heater | a motion fault must not leave heating unattended |
| limits can only tighten while configured | a host bug cannot loosen safety at run time |
| ADC sampling is never in the motion interrupt | conversion time must not cost step timing |
| heater and PWM output pins are inactive from the first instructions of `main` | a hang during start-up must not heat |
