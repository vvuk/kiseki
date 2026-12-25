# 14a. Safety and limits

This chapter says what Kiseki does to keep a printer safe, what it cannot
protect against, and the limits of the firmware. Read it before you
connect a motor or a heater to a board running Kiseki.

Kiseki is an early project, so stay near the printer while it runs.
Printing unattended also needs a thermal fuse or another hardware cut-off
on every heater, as with any firmware.
[Hardware status](14e-hardware-status.md) lists the state of each board and
feature.

## Faults

When a device detects a problem it raises a *fault*. A fault stops all
motion on that device at once, without slowing down, and discards the
queued motion. It stays *latched*, refusing new motion and heating, until
it is cleared: `ks recover` (or `M999`) clears it once you have dealt
with the cause. The host reacts to a fault on one device by stopping
every device of the printer and turning every heater off.

Most faults keep the motor drivers enabled, so that every axis holds its
position. The few that release the drivers are named below.

## What the firmware protects against

The firmware enforces these rules by itself, whatever the host does.

### Motion

| situation | reaction |
|---|---|
| power-on or reset | Every driver is disabled from the first instructions. Nothing is energised until the host asks. |
| a driver whose current was never set | Its motor can be neither enabled nor moved. |
| the host stops feeding a moving motor | Fault `QueueUnderrun`. |
| a motion segment that arrives out of order, late or malformed | It is refused, or the device faults. |
| more steps in one motion tick than the board can make, or three ticks in a row that overrun their time | Fault `Late`. |
| the motion interrupt running so long that it starves the rest of the firmware | Every output is forced safe, drivers released, and the fault `TickOverrun` stays latched until the board is reset. The link keeps working, so you can still read and reflash the board. |

### Host loss

The device watches for its host. It treats the host as lost when the
link closes, and when it has heard no command for the *host-loss
timeout*: 5 seconds by default, set per device with `host-loss-timeout`
in the printer config.

| situation | reaction |
|---|---|
| USB unplugged, or the port closed (also when the host program is killed) | Motion and heaters stop at once. The drivers stay enabled. If the host does not come back within the host-loss timeout, every driver is released. |
| the host program hangs | Each heater turns off within about 2 seconds, when its last command expires. At the host-loss timeout motion stops and every driver is released. |
| a CAN cable is pulled | CAN gives the device no event, so the heater deadlines and the host-loss timeout act, as for a host that hangs. |
| Ctrl-C or SIGTERM to `ks-printer serve` | The running job is cancelled, every device is halted, the heaters are turned off and the motors are released. A second Ctrl-C ends the program at once. Each device then reacts as to a closed port, or, on CAN, as to a host that hangs. |
| Ctrl-C to a one-shot `ks-printer run` or `exec` | The job is cancelled, or the command aborted. A second Ctrl-C is an emergency stop. At the end the motors are released. |

Only commands restart the host-loss timer: the host's own keep-alive,
motion, heater and fan commands, and other messages that set something.
A program that merely reads a device, however often, does not. A
monitor left polling a board cannot keep a dead host's motors and
heaters energised.

With `host-loss-timeout "off"`, the motors hold until a host connects
again, and that host's bring-up releases them.

The motors are released:

* at the end of every one-shot `ks-printer` command;
* on `ks disable` or `M84`;
* on `ks reconnect`, and on a `ks reload` that changed the config;
* at the host-loss timeout;
* when a board is flashed, which resets it;
* 10 minutes after the printer faulted, unless you recover it first
  (`faulted-release-timeout` in the `machine` node);
* after the printer has been idle for `idle-timeout` in the `machine`
  node, when you set one; the heaters and free fans go off with them
  ([Releasing an idle printer](03e-devices-and-links.md#releasing-an-idle-printer));
* for one motor at once, when a change of its driver's settings fails
  part way (as in homing or `STALLGUARD_TUNE`). The printer then faults.

Only one Kiseki program can own a board at a time. Kiseki tracks this
with lock files in `$XDG_RUNTIME_DIR/kiseki`, in `/run/lock/kiseki` for
root, or in `$KISEKI_LOCK_DIR` when that is set. Programs run by
different users use different directories, so the locks do not stop two
users from driving the same printer.

### Heat

| situation | reaction |
|---|---|
| power-on or reset | Heater and fan outputs are driven inactive from the first instructions. Before those, for a few milliseconds after the reset, the pins float and only the board's pull-down resistor holds a heater off. |
| a heater the host never configured | It cannot be switched on. |
| the host stops sending | Every heater command carries a deadline of 2 seconds, which the device caps at 3. When it passes, the output goes to 0. |
| a reading at or above `max-temp` | Fault `OverTemp` within 250 ms: all heaters off. |
| a sensor that reads open or shorted, jumps by more than 20 °C between readings, or stops updating | A sensor fault within half a second: all heaters off. |
| a sensor whose reading is frozen while its heater is on | A sensor fault after 60 seconds (`stuck-time`). |
| a heater at 90 % power or more whose reading does not rise by 2 °C (`device-rise`) | Fault `HeatingStalled` after 30 seconds for a hotend, 90 for a bed (`device-window`). |
| any latched fault | Every heater is off, and stays off until the host configures it again. A heater command that arrives late does nothing. |
| a fan linked to a heater (`heater` and `on-above` on the fan) | The device keeps the fan running whenever that heater reads above `on-above`, with or without the host. |
| a firmware panic or processor fault | Heater, fan, driver enable and STEP pins are forced inactive at once, which also releases the motors. The watchdog then resets the chip. |
| the motion interrupt stops | The firmware's supervisor forces every output safe within about 150 ms. |
| the supervisor stops while the motion interrupt runs | Every heater is off within about 350 ms. |

The host adds checks that need the target temperature: a heater that
does not heat, a reading that falls while the heater works at full
power, a temperature that drops well below a target it had reached, and,
with model-based control, a heater that behaves differently from its
calibrated model. Each faults the printer and turns every heater off. A
heater that needs only somewhat more or less power than its model says
gives a warning in the event log instead, and the print goes on: check its
sensor.
They react within a few seconds to a few minutes, depending on the
rule and the heater. Their settings are in the `runaway` node
of each heater ([Runaway rules](03g-heaters-fans-and-lights.md#runaway-rules)).

**Cold extrusion.** The host refuses to extrude below the extruder's
`min-extrude-temp`, 170 °C by default, read on the toolhead's heater. It
also refuses once the hotend's target has been lowered below that
temperature, by `M104 S0`, `TURN_OFF_HEATERS` or a fault followed by
`recover`, even while the nozzle is still hot. A print job then ends as
failed at that line. Set a target at or above `min-extrude-temp` again
before you extrude. A retraction needs only a hot enough reading, so the
retraction in a file's end G-code still runs after `M104 S0`. If the target
drops while extruding moves are already queued, as with an `M104 S0` in the
middle of a file, those moves stop with a fault instead.

### The watchdog

A hardware watchdog resets a chip that stops responding for 500 ms. It is
on in every image. `firmware { watchdog #false }` on a device builds an
image without it, for bench work.

An image without a watchdog refuses to heat, because a firmware that
hangs with a heater on would otherwise leave it on. To heat without a
watchdog anyway, set `heat-without-watchdog #true` on the device: the
image is then built to heat, and the daemon accepts it and warns at
every bring-up. If the firmware hangs on such a machine, a heater can
stay on at full power, so stay with the printer while it heats.

### Recovery

A board that fails a check at boot, or locks itself out after an
internal error, keeps its outputs safe and its link up. You can still
identify it and flash it.

If the firmware does not start at all, double-press the reset button to
enter Katapult, if the board has it, or use the chip's ROM bootloader.
[Flashing](05-flashing.md) explains both.

## What is not protected against

* **A heater switch that fails shorted.** A MOSFET or relay that has
  failed closed keeps heating, and nothing in software can switch it
  off. The host notices a heater that warms while it should be off and
  faults the printer: a full short of a hotend within about 25 seconds,
  a partial short later or not at all. The heater goes on heating all
  the same, until a thermal fuse or the power switch cuts it off.
* **A sensor that reads wrong but plausibly,** such as the wrong
  `sensor-type` in the config, a wrong pull-up resistor or a thermistor half
  out of its bore. With model-based control the host may notice after a few
  minutes, but only a large error: the nozzle can be about 70 °C hotter than
  a reading of 200 °C, for as long as the heater is on, without a fault. The
  margin grows with the temperature: about 90 °C at 260 °C and 100 °C at 285
  °C. Filament being fed can hide more. A hotend is given 5 minutes at a
  target before this check begins, and again after a change of more than 15
  °C, a bed 10, because the metal around it is still warming up. A target
  that keeps changing that much every few minutes keeps the check off. With
  bang-bang or PID control nothing notices. Check every sensor at room
  temperature, and the hotend against a separate thermometer.
* **Overshoot past `max-temp`.** `max-temp` limits the reading, not the
  heater block. When a sensor comes loose from a hot block, the block
  goes on heating until a rule sees the fault, and a real thermistor in
  air cools slowly, which delays that.
* **A driver that resets by itself,** for example after a dip in the
  motor supply. It returns to its power-on defaults while the firmware
  believes it is still configured.
* **Crashes into the frame.** A wrong endstop polarity or motor
  direction drives an axis into its end. Travel limits are checked only
  on a homed machine, and `FORCE_MOVE` checks nothing.
* **A wrong Z direction or rotation distance.** Every probing limit is
  in the millimetres the config believes in. Check both before the first
  homing with a probe.
* **An eddy probe that never triggers,** for example with no metal under
  the coil. Z homing then stops only at the end of the Z travel, and only
  the motor current limits the force. On a new printer, check that
  `ks eddy status` reads a plausible height, and watch the first homings.
* **A motion tick that never returns.** Only the watchdog catches it.
* **A stack overflow in the firmware.** On the SKR Mini, EBB36, Octopus,
  Manta, Sovol Zero main board and Eddy USB it is not detected, and it
  overwrites the firmware's data. On the Sovol Zero toolhead the stack
  is placed so that an overflow faults instead: outputs off, device
  halted, then a reset by the watchdog. `ks-fw` checks every toolhead
  image it builds for functions whose stack frames are too large to be
  caught this way, and refuses to build one it cannot check. An image
  flashed with `ks-fw flash --elf`, or a saved image, is not checked
  again. The details are in [`fw/README.md`](../../fw/README.md).
* **A failed fan.** Kiseki has no fan speed sensing.
* **Access from the network.** The daemon's port listens on every
  address of the printer's computer by default. On an address other than
  loopback it needs the printer config's password or an API token for
  everything, the emergency stop included, except an
  [upload from a slicer](06a-access-in-detail.md#uploads-from-a-slicer):
  anyone on your network can start a print. The password is `kiseki`
  until you set your own, and the daemon warns while it is. With the
  default password, a malicious web page opened in a browser on your
  network can reach the printer and control it, so set your own. With the
  password turned off, the daemon refuses to start without a token.
  There is no encryption: the password, as a hash, and tokens cross the
  network in the clear. They keep out accidents and casual access on a
  network you trust, not someone who can watch the traffic.
  `ks-printer replay` has no authentication at all. Keep the port on
  loopback, with `--listen 127.0.0.1`, where that matters
  ([Access](06-running-kiseki.md#access)).
  Without a login, you can still stop the printer with SIGUSR1 to the
  daemon, through its Unix socket, or with the power switch.

## Limits

| limit | value |
|---|---|
| motion tick | 10 kHz on the STM32G0, STM32F103, STM32F4 and GD32F425; 20 kHz on the STM32H7. With the experimental `precise-ring` step output: 5 kHz on the STM32G0 and STM32F103, 10 kHz on the STM32H7, the STM32F4 and the GD32F425. |
| step rate per motor | SKR Mini 120 000 steps/s; EBB36 250 000; Sovol Zero main board, with its `precise-dma` step output, 420 000; Octopus H723 with `burst` about 320 000 (an estimate). With `precise-ring` on the eight-motor boards, all eight motors moving: 10 000, enough for tests but not for printing. |
| segment queue per motor | 64 |
| stop groups per device | 2 |
| heaters, thermistors and PWM outputs per device | 4 heaters, 4 thermistors, and 4 PWM outputs that fans and single-colour LEDs share |
| tools | 1 |
| kinematics | cartesian, CoreXY |
| links | USB, or classic CAN up to 1 Mbit/s; one link per image |
| boards with firmware | BTT SKR Mini E3 V3.0, BTT EBB36 CAN V1.2, BTT Octopus V1.1 (H723), BTT Manta M8P V2.0, Sovol Zero main board and toolhead, BTT Eddy USB (probe only) |

## Before real hardware

Bring a new machine up in steps:

1. Boot each board and check that it identifies itself to the host.
2. Check the signals with no motors connected.
3. Check the polarity of each heater output, either with a multimeter
   before the heater is connected, or with a short heat pulse that you
   watch while reading the thermistor.
4. Check every value marked `VERIFY` in the shipped config against your
   machine.

The project's own hardware tests follow the same order; their setup is in
[`docs/hardware-test-queue.md`](../hardware-test-queue.md).
