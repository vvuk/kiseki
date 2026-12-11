# 7. Thermal

Heaters, fans and temperature sensors follow the same split as motion. The
host holds the knowledge, and the device enforces whatever must not depend
on the host. The device works entirely in raw ADC units and never computes
a temperature. The host converts readings, runs the controllers and
decides the limits.

The reference is [`docs/thermal.md`](../thermal.md), which holds the full
safety argument, the sensor sources and the controller details.
[Chapter 12](12-status.md) says which parts have run on hardware.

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

1. **Sample.** The firmware's ADC task (`adc.rs`, thread mode) converts
   every board thermistor once per millisecond and publishes the latest
   values. The motion interrupt never touches the ADC.
2. **Check and report.** The thermal chore
   (`kiseki_fw_core::thermal::ThermalCore`, in H) sums 16 samples of each
   channel per report period. Four times a second it checks the limits of
   every configured heater on the sums and publishes a `ThermalReport`.
3. **Control.** The host (`kiseki_machine::heater`, driven by
   `kiseki_machine::peripherals`) converts the sums to temperatures with
   the sensor model and runs one controller step per report. It sends the
   duty as a `kiseki/heater/set` topic with a deadline 2 s after the
   report's device tick.
4. **Apply.** The device applies the duty by software time-proportioning,
   with a period of 100 ms by default. When the deadline passes without a
   fresh command, it sets the output to 0.

Thermal control runs in every machine state, including during homing and
long moves. Thermal reports have their own queue in the host `Client`
(`Client::take_thermal`), and every wait loop processes them.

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

While a heater is on, its limits can only be tightened (`WouldWeaken`);
the duty carries on. A heater that is off takes a new configuration in
place of the old one: its state is reset first, as if it had never been
configured (fresh runaway, jump, stuck and stale checks), then the new
limits apply and arm it. So a looser config needs no board reset, even
when the device kept the previous session's configuration (K-628). Reconfiguring an off heater
restarts its sensor checks. Over CAN, a daemon restarted within the
heater's last command hold (at most 3 s) can still see `WouldWeaken` at
bring-up, because the heater is on until its deadline.

The device caps what a host may configure: command hold at most 3 s
(`HEATER_MAX_HOLD_MS`), runaway window at most 120 s, and so on.

A board's switched outputs are generic: `pwm-output` in the board file and
`kiseki/pwm/*` on the wire. `fan` and `led` are roles that the printer
config places on such an output.

A fan can be linked to a heater (`FanLink` in `PwmConfig`). The device
then holds the fan at least at the link's duty (the fan's `on-duty` x
`max-power`) while that heater's sensor reads above a threshold, whatever
the host does. This is the rule for a hotend's heat-sink fan.
`PwmConfig::max_duty` (the fan's or LED's `max-power`) caps every duty
of the output on the device, commanded or held.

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

**Bound fans.** A fan is manual (`M106`), linked to a heater as above, or
bound to one host rule that sets its duty and refuses manual commands:

* `fan { with-motors }` is on while any motor is enabled, with a delay
  after the motors are released. It suits an electronics-bay fan.
* `fan { cool }` keeps a `temperature-sensor` below a target with a
  proportional band. Failing to cool is never a fault.

**Single-colour LEDs** (`led` in the config, `SET_LED` in G-code) drive a
`pwm-output` as a dimmable light.

## The hazard argument in brief

The primary requirement is that a heater must not run away, whatever the
host, the link or the control algorithm do. The full table is in "Safety
argument" in `docs/thermal.md`. In outline:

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

**Not covered:** a shorted MOSFET or a welded relay. The device can only
fault and call `Thermal::power_cutoff`, which drives nothing yet. A
thermal fuse or the user's power switch is the only protection.

## The watchdog and heating

Every image has the independent watchdog on. A printer config turns it off
for bench work with `firmware { watchdog #false; }`. Without the watchdog,
fw-core refuses `kiseki/heater/cfg` with `NoWatchdog`, so **an image built
without the watchdog cannot heat.**

Overriding this takes `heat-without-watchdog #true` on the device in the
printer config, which also sets the matching build option of the image.
The simulator reports a watchdog, so simulated printers heat.

## Hardware PWM

A `pwm-output` normally runs on 100 Hz software PWM. If its pin is on a
timer channel that the firmware can use, the board file can say so:

```kdl
pwm-output "FAN2" pin="PB15" active-low=#false pwm="TIM15_CH2"
```

The output is then driven by that timer's hardware PWM, at `pwm-hz`
(default 100). `kiseki-board` checks the channel against its table of the
chip's timers, and the firmware build refuses timers that the firmware
uses itself. Heaters always use software PWM.

The host sees no difference: the wire messages, the duty scale and the
reports are the same, and a heater-linked fan is forced on the same way.
One difference matters for safety. A hardware timer keeps running through
a firmware hang, so the output keeps its duty until the watchdog resets
the chip.

See "PWM outputs: hardware timer or software" in `docs/thermal.md`.

## Addressable LEDs

Addressable LEDs are not thermal, but they are handled beside the fans and
single-colour LEDs.

* The host turns colours into frame bytes, applying the colour order and
  the brightness cap, and sends them in 32-byte chunks into a staging
  buffer on the device.
* The last chunk latches the frame, so the device never shows half a
  frame. A newer frame replaces one that is still waiting.
* fw-core's `led.rs` sequences the frames in thread mode.
* The G0 driver (`fw/kiseki-fw-stm32/src/neopixel.rs`) runs a timer in PWM
  mode, with DMA reloading the compare register once per bit. It needs no
  interrupt, so it costs the motion interrupt only bus cycles.

See "Addressable LEDs" in `docs/thermal.md`.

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
| limits can only tighten while the heater is on | a host bug cannot loosen safety while it heats; an off heater takes a new configuration outright |
| ADC sampling is never in the motion interrupt | conversion time must not cost step timing |
| heater and PWM output pins are inactive from the first instructions of `main` | a hang during start-up must not heat |
