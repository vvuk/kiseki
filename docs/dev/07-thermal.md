# 7. Thermal

This chapter explains how Kiseki heats and cools: how temperatures are
read, how heaters are controlled, what keeps a heater safe when something
fails, and how fans, other switched outputs and LEDs are driven. Read
[chapter 3](03-wire-protocol.md) for messages and faults and
[chapter 5](05-firmware-architecture.md) for the firmware's execution
contexts first.

The reference is [`docs/thermal.md`](../thermal.md). It holds the full
safety argument, the sources of the sensor curves and the controller
details. [Chapter 12](12-status.md) says which parts have run on a
printer.

## The split

Thermal work is divided as motion is. The host holds the knowledge. The
device enforces whatever must not depend on the host.

The device never computes a temperature. It reads its ADC, sums the
readings and compares the sums with limits given to it in raw ADC units.
The host owns the sensor model: it turns raw sums into degrees, runs the
controllers, and computes the raw limits it hands to the device. This
keeps the device's rules few and simple enough to test exhaustively, and
keeps every sensor table on one side.

## The loop

```mermaid
sequenceDiagram
    participant A as Device: ADC task
    participant D as Device: thermal chore
    participant H as Host: machine peripherals
    A->>D: latest conversion per channel
    D->>D: sum 16 samples, check limits
    D-->>H: ThermalReport (raw sums, duties) every 250 ms
    H->>H: degrees C, controller, monitor
    H->>D: heater/set (duty, deadline = report tick + 2 s)
    D->>D: switch the output until the deadline
```

1. **Sample.** A thread-mode task in the firmware
   (`fw/kiseki-fw-stm32/src/adc.rs`, shared with the RP2040 image)
   converts every board thermistor once a millisecond and publishes the
   latest value of each channel with a sequence number. The conversion
   never runs in the motion interrupt.
2. **Check and report.** The thermal chore is part of the housekeeping
   core H (`crates/kiseki-fw-core/src/house.rs`, `ThermalCore` in
   `thermal.rs`), which runs in the motion interrupt's rotation of
   housekeeping chores. It reads the latest value of each channel 64
   times a second and sums 16 of them. Four times a second it checks
   every configured heater against its limits and, while a host is
   listening, publishes a `ThermalReport`. A value the chore has already
   taken counts as missing, so a stalled ADC task shows up as a stale
   sensor.
3. **Control.** The host (`kiseki_machine::heater`, driven by
   `kiseki_machine::peripherals`) converts each sum to degrees and runs
   one controller step per report. It sends the duty on
   `kiseki/heater/set` with a deadline 2 s after the report's device tick
   (`heater::HOLD`).
4. **Apply.** The device switches the heater by software
   time-proportioning, with a period of 100 ms unless the config says
   otherwise (`pwm-period-ms`). When the deadline passes without a fresh
   command, it sets the output to 0.

Thermal control runs in every machine state, during homing and long
moves too. Thermal reports have their own queue in the host `Client`
(`Client::take_thermal`), and every wait loop of the machine processes
them.

## Heaters on the device

Code: `crates/kiseki-fw-core/src/thermal.rs` (`ThermalCore`, `check`,
the `Thermal` board trait) and `house.rs`; tests in `tests_thermal.rs`.

### Configuring and arming

A heater is inert until the host configures it. The request
`kiseki/heater/cfg` (`HeaterConfig`) binds the heater to an ADC channel
and gives it raw limits computed from the sensor model:

* the hot limit;
* the plausible range of the reading;
* the largest change allowed between two reports;
* how many reports the reading may stay bit-identical while heating;
* a runaway rule: a minimum duty, a window and the rise expected within
  it;
* the largest duty and the switching period.

The device refuses a configuration that would be meaningless or too
loose. The command hold is at most 3 s (`HEATER_MAX_HOLD_MS`), the
runaway window at most 120 s (`MAX_RUNAWAY_WINDOW_MS`), the stuck count
at most 2400 reports and the jump at most a quarter of the ADC's range.
It also refuses any heater configuration when no hardware watchdog runs
(see "The watchdog and heating" below) and while a fault is latched.

A successful configuration *arms* the heater. Only an armed heater
accepts `heater/set`. Every command carries a deadline. The device caps
it at 3 s from the moment the command arrives, whatever the host asked
for.

### The rules

Each report period, the device checks every configured heater on its raw
sum, in this order:

| rule | fault | what it catches |
|---|---|---|
| two reports in a row with a missed or failed conversion | `SensorStale` | ADC task stalled |
| reading outside the plausible range | `SensorRange` | open or shorted sensor |
| reading at or beyond the hot limit | `OverTemp` | control bug, wrong target |
| reading changed too much since the last report | `SensorJump` | loose contact |
| reading bit-identical for too many reports while the heater is on | `SensorStuck` | frozen ADC |
| duty at or above the rule's minimum for the rule's window without the expected rise | `HeatingStalled` | sensor off the block, heater disconnected |

Each of these latches a fault of severity `StopMotion` with the heater
as its source. `OverTemp` also calls `Thermal::power_cutoff`, which no
board drives yet.

A command deadline that passes is not a fault in that sense. The device
sets the output to 0 and reports a `HeaterDeadline` warning, which latches
nothing.

### Faults disarm every heater

Every fault of severity `StopMotion` or above, from any source, turns
every heater off and disarms it (`ThermalCore::heaters_off`). So do the
host-loss timeout, a link disconnect, entering the bootloader and a
stalled firmware supervisor. A disarmed heater refuses commands until the
host configures it again; clearing the fault with `kiseki/fault/clear` is
not enough. A command that was delayed in flight and arrives after the
clear therefore does nothing.

### Reconfiguring

While a heater is on, a new configuration may only tighten its limits.
One that would loosen any of them is refused with `WouldWeaken`, and the
heater carries on with its duty and its checks.

A heater that is off takes a new configuration outright. Its state is
reset as if it had never been configured: fresh runaway, jump, stuck and
stale checks. So a looser config needs no board reset, even when the
device still holds the configuration of a previous session.

One case still meets `WouldWeaken`. Over CAN, a daemon that restarts
within the heater's last command hold (at most 3 s) can find the heater
still on at bring-up.

## What the host adds

The host runs everything that needs a temperature or a target.

**Controllers** (`kiseki_thermal::control`). *Bang-bang* switches full
power around the target with a hysteresis band. The *model* controller
uses a first-order thermal model (gain, time constant, dead time, an
optional fan loss), calibrated from a heat-up and holds at two
temperatures (`kiseki_thermal::tune::ModelTune`, run by `heater
calibrate`). *PID*
(`kiseki_thermal::pid`) takes its gains from a relay oscillation around
the target (`RelayTune`, run by `heater calibrate --pid`).

**The runaway monitor** (`kiseki_thermal::monitor`, `Monitor` and
`Alarm`) works in degrees and knows the target. It raises an alarm when
the heater is not heating, when the temperature is lost after reaching
the target, when it falls while the heater runs hard, when it rises with
the heater off, and for the model controller when the measurement
diverges from the model or the hold duty is far from it. The last two wait
while the metal around the heater still warms up ("Heat soak" in
`docs/thermal.md`). An alarm faults
the machine.

**Target limits.** The host refuses a target above the heater's
`max-target`. On a real printer it refuses to extrude while the tool
heater is below `min-extrude-temp` (`ExtrusionGuard` in
`kiseki-machine`).

**Thread health** (`kiseki_machine::health`). The host sends heater duty
only while the machine's motion and service threads are alive. A panic
in host code becomes a machine fault, not a silent thread death.

**Faults.** On any machine fault the host sends duty 0 to every heater
before it halts the devices. The device's deadline is the backstop if
that message is lost.

## When the host goes away

The device needs nothing from the host to turn a heater off. Three
mechanisms overlap:

1. **The command deadline.** A heater runs only until the deadline of
   its last command, which the host sets 2 s after the report it answers
   and the device caps at 3 s. A host that crashes, hangs or stops
   sending leaves every heater off within about 2 s.
2. **A link disconnect.** When the link reports the host gone (the USB
   port closed, DTR dropped), the device turns every heater off and
   disarms it at once.
3. **The host-loss timeout.** When no message arrives from the host for
   the configured timeout (5 s by default), the device halts, turns
   every heater off and disarms it. If anything was running, it also
   raises `HostLost` and releases the motors
   ([chapter 3](03-wire-protocol.md)).

A heater turned off this way stays off. The next host must configure it
again before it can heat.

## What still holds when something fails

The primary requirement is that a heater must not run away, whatever the
host, the link or the control algorithm does. The full argument is in
"Safety argument" in `docs/thermal.md`. In outline:

| if this fails | this still holds |
|---|---|
| the host crashes or hangs | every heater command expires; output off within about 2 s |
| the link drops | a disconnect: off at once; a silent loss: the deadline, then the host-loss timeout |
| the control loop computes a wrong duty | the device's hot limit; the host refuses targets above `max-target` |
| the sensor fails | the device's range, jump, stuck, stale and stalled-heating rules |
| the firmware panics or faults | the panic and fault handlers force heater pins inactive; the watchdog resets |
| the motion interrupt stops | the watchdog; the supervisor forces heater, output and driver pins safe 100 to 150 ms later (a 100 ms limit, checked every 50 ms) |
| the executor hangs | the watchdog; the motion interrupt turns heaters off 300 to 350 ms later (a 300 ms limit, checked every 50 ms) |
| the chip resets | pins are high impedance until the first instructions of `main` drive them inactive; heaters start unconfigured |
| the image has no watchdog | fw-core refuses to configure any heater |

The two stall limits are `MOTION_STALL_MS` and `SUPERVISOR_STALL_MS` in
`fw/kiseki-fw-support/src/stall.rs`.

Nothing covers a heater switch that fails on, such as a shorted MOSFET
or a welded relay. The device can only fault and call
`Thermal::power_cutoff`, and no output is bound to it yet. A thermal fuse
or the printer's power switch is the only protection.

## The watchdog and heating

Every image runs the independent watchdog. A printer config can turn it
off for bench work with `firmware { watchdog #false; }`. Without the
watchdog, fw-core refuses `kiseki/heater/cfg` with `NoWatchdog`, so an
image built without the watchdog cannot heat.

The override is `heat-without-watchdog #true` on the device in the
printer config, which also sets the matching build option of the image.
The simulator reports a watchdog, so simulated printers heat.

## Fans and other switched outputs

A board's switched outputs are generic. The board file declares each as
a `pwm-output`, and the wire addresses it on `kiseki/pwm/*`. A device
drives at most four. `fan` and `led` are roles that the printer config
gives such an output.

`kiseki/pwm/cfg` (`PwmConfig`) carries two things the device enforces by
itself:

* **A duty cap.** `PwmConfig::max_duty`, the fan's or LED's `max-power`,
  caps every duty of the output, commanded or held.
* **A link to a sensor** (`FanLink`). While the linked sensor reads past
  a raw threshold, the device holds the output at least at the link's
  duty, whatever the host commands.

The host uses the link in two cases, and only when the sensor is on the
same device as the fan:

* a heater-linked fan (a hotend's heat-sink fan) is held at `on-duty` x
  `max-power` while the heater's sensor reads at or above `on-above`;
* a `cool` fan is held at full duty once its sensor reads 5 °C above the
  target (`COOL_BACKSTOP_ABOVE_TARGET_C` in `peripherals.rs`). This
  backstop is armed only when the fan can run at full duty (`max-duty`
  and `max-power` both 1).

### Fan rules on the host

A fan is manual (`M106`) or follows one host rule:

* **Heater-linked** (`heater`, `on-above`). The host holds the fan at
  least at `on-duty` while the heater is at or above `on-above`, and
  `M106` can still raise it. This host rule is what covers a sensor on
  another device.
* **`with-motors`**. The fan runs while any of its steppers is enabled,
  and for `off-delay` seconds after they are released. It suits an
  electronics-bay fan.
* **`cool`**. The fan keeps a `temperature-sensor` or a heater's sensor
  below a target with a proportional band (`kiseki_thermal::cooling`).
  The law has no integrator and needs no tuning. Failing to cool is never
  a fault; only an explicitly configured `max-temp` faults the machine.

A `with-motors` or `cool` fan is *bound*: `M106` cannot set it. The rules
and their settings are in [`docs/thermal.md`](../thermal.md) and
[`docs/config.md`](../config.md).

### Hardware PWM

A `pwm-output` normally runs on 100 Hz software PWM, switched by the
thermal chore. If its pin is on a timer channel the firmware can use, the
board file can say so:

```kdl
pwm-output "FAN2" pin="PB15" active-low=#false pwm="TIM15_CH2"
```

The output is then driven by that timer's hardware PWM at `pwm-hz`
(default 100). All channels of one timer share one frequency.
`kiseki-board` checks the channel against its table of the chip's timers,
and the firmware build refuses timers that the firmware uses itself.
Heaters always use software PWM.

The host sees no difference: the messages, the duty scale and the reports
are the same, and a linked fan is held the same way. One difference
matters for safety. A hardware timer keeps running through a firmware
hang, so the output keeps its duty until the watchdog resets the chip.

The choice of timer and its limits are in `docs/thermal.md`.

## LEDs

A **single-colour LED** (`led` in the config, `SET_LED` in G-code) is a
`pwm-output` driven as a dimmable light.

**Addressable LEDs** are not thermal, but they are handled beside the
fans:

* The host (`kiseki_machine::neopixel`) turns colours into frame bytes,
  applying the colour order and the brightness cap, and sends them in
  32-byte chunks into a staging buffer on the device.
* The last chunk latches the frame, so the device never shows half a
  frame. A newer frame replaces one that is still waiting.
* fw-core's `led.rs` sequences the frames in thread mode.
* The STM32G0 driver (`fw/kiseki-fw-stm32/src/neopixel.rs`) runs a timer
  in PWM mode, with DMA reloading the compare register once per bit. It
  needs no interrupt, so it costs the motion interrupt only bus cycles.

The chain configuration and the frame format are in `docs/thermal.md`.

## Bench images

The bench measurement image (`bench-stream`,
[chapter 10](10-simulator-and-tests.md)) never writes a heater or PWM
output pin. It refuses every heater and PWM output configuration with
`ThermalError::Bench`. The thermal chore still runs, so that its cost is
measured.

## Where the code is

| piece | where |
|---|---|
| device rules, software PWM, reports | `crates/kiseki-fw-core/src/thermal.rs`, `house.rs` |
| ADC task | `fw/kiseki-fw-stm32/src/adc.rs` |
| stall cross-checks | `fw/kiseki-fw-support/src/stall.rs` |
| sensor curves: datasheet tables, beta, Steinhart-Hart, measured points, PT1000; the ADC divider | `crates/kiseki-thermal/src/sensor.rs` (`Curve`, `Divider`) |
| controllers | `crates/kiseki-thermal/src/control.rs` (`Controller`, `BangBang`, `ModelController`) |
| PID control and its calibration | `crates/kiseki-thermal/src/pid.rs` (`Pid`, `RelayTune`) |
| model identification | `crates/kiseki-thermal/src/model.rs` (`fit`) |
| runaway monitor | `crates/kiseki-thermal/src/monitor.rs` (`Monitor`, `Alarm`) |
| the `cool` fan law | `crates/kiseki-thermal/src/cooling.rs` |
| simulated plant | `crates/kiseki-thermal/src/plant.rs` (`Plant`) |
| config nodes `heater`, `fan`, `temperature-sensor`, `led` | `crates/kiseki-config/src/thermal.rs` |
| heater control and monitoring | `crates/kiseki-machine/src/heater.rs` |
| the report loop, fans, sensors, LEDs, the all-off | `crates/kiseki-machine/src/peripherals.rs` |
| host thread health | `crates/kiseki-machine/src/health.rs` |
| waits and calibration | `crates/kiseki-machine/src/machine.rs` |

## Invariants

| invariant | why |
|---|---|
| the device never computes a temperature | sensor knowledge stays on the host; the device's rules stay simple and testable |
| a heater is off unless configured, armed, commanded and inside its deadline | no state reached by omission leaves a heater on |
| any latched fault of `StopMotion` or above disarms every heater | a motion fault must not leave heating unattended |
| limits only tighten while the heater is on | a host bug cannot loosen safety while it heats |
| ADC conversion never runs in the motion interrupt | conversion time must not cost step timing |
| heater and output pins are inactive from the first instructions of `main` | a hang during start-up must not heat |
