# 2. Safety and limits

> **Read this before connecting a motor or a heater.** The protections
> below are implemented and tested on the simulator. Few have been
> exercised on a real board; see [Hardware status](14-hardware-status.md).
> Do not leave a printer running Kiseki unattended, and keep a hand on the
> power switch.

## What the firmware protects against

When the firmware detects a problem it raises a *fault*. A fault stops all
motion at once, without deceleration, discards queued motion and stays
latched until it is cleared.

### Motion

| situation | reaction |
|---|---|
| power-on or reset | Every driver is disabled from the first instructions. Nothing is energised until the host asks. |
| a driver whose current was never set | Its motor cannot be enabled or moved. |
| the host stops feeding a moving motor | Fault `QueueUnderrun`. |
| a motion segment arrives out of order, late or malformed | It is refused, or a fault is raised. |
| too many steps in one tick, or the motion interrupt runs late three ticks in a row | Fault `Late`. |
| the motion interrupt is so slow that it would starve USB | Every output is made safe and `TickOverrun` latches until the board is reset. The link keeps working. |

A halt or a motion fault **keeps the drivers enabled**, so Z keeps holding.

### Host loss

| situation | reaction |
|---|---|
| USB unplugged, or the port closed | Motion and heaters stop at once. Drivers stay enabled. |
| the host dies or hangs | After the host-loss timeout (5 s by default) motion stops and **every driver is released**. |
| a CAN cable is pulled | The heater deadlines (2 s) and the host-loss timeout act. |
| Ctrl-C on `ks-printer` | The job is cancelled, every device is halted, heaters are turned off and **the motors are released**. A second Ctrl-C is an emergency stop. |

Only commands and the printer's own keep-alive restart the host-loss
timer. A program that merely reads, such as a monitor, does not.

Motors are released:

* at the end of every one-shot `ks-printer` run,
* on `disable` or `M84`,
* on `reconnect`, and on a `reload` that changed the config,
* 5 s after the host dies,
* when flashing,
* 10 minutes after a fault (`faulted-release-timeout`).
* at once, the one motor concerned, when a driver setting change fails
  part way (homing, `STALLGUARD_TUNE`); the machine faults.

With the host-loss timeout turned off (`host-loss-timeout "off"`), motors
hold until the next host connects. Any bring-up then releases them.

Only one Kiseki program can own a board at a time. Ownership is tracked
with lock files in `$XDG_RUNTIME_DIR/kiseki` (`/run/lock/kiseki` for root,
or `KISEKI_LOCK_DIR`). (This won't catch multiple users trying to run
Kiseki at the same time.)

### Heat

| situation | reaction |
|---|---|
| power-on or reset | Heater and PWM outputs are inactive from the first instructions. |
| a heater that was never configured | It cannot be switched on. |
| the host stops sending | Every heater command carries a deadline (2 s, at most 3 s). When it passes, the output goes to 0. |
| a reading at or above `max-temp` | Fault `OverTemp`: all heaters off. |
| a sensor that is open, shorted, jumping, stale or stuck | All heaters off. |
| a heater is on and the temperature does not rise | Fault `HeatingStalled`: all heaters off. |
| any latched fault | Every heater is off and stays disarmed until configured again. |
| the hotend is warm and the host is gone | The device forces the hotend's fan on. |
| a panic or processor fault | Heater, PWM, enable and STEP pins are forced inactive. |
| the motion interrupt dies | Outputs are safe after 100 ms. |
| the firmware's supervisor hangs | Heaters are off after 300 ms. |
| extruding with a cold hotend | Refused below `min-extrude-temp`. |

Dropping the hotend target below `min-extrude-temp` while the nozzle is
still hot (`M104 S0`, `TURN_OFF_HEATERS`, or a fault followed by `recover`)
and then extruding is refused, even though the nozzle is hot; a print
job ends failed at that line. Set a target at or above `min-extrude-temp`
again first. When the target drops while extruding moves are already
queued (an `M104 S0` mid-stream, or the target set to 0 from elsewhere
during a print), those moves stop with a machine fault instead.

### The watchdog

A hardware watchdog resets a chip that hangs for 500 ms. It is on in every
image. `firmware { watchdog #false }` on a device builds an image without
it, for bench work only.

By default, a watchdog is required to enable any heater, as a safety precaution.
To enable heaters anyway, you can set `heat-without-watchdog #true` on the device.
**Never leave such a machine unattended, as a firmware hang may result in a
runaway heater.**

### Recovery

A board that fails a boot check, or locks itself out after an internal
error, keeps its outputs safe and its link up. It can still be identified
and reflashed.

If the firmware does not start at all, double-press reset to enter
Katapult (if configured), or use the chip's ROM bootloader. See [Flashing](05-flashing.md).

## What is not protected against

* **A shorted heater switch.** A MOSFET that failed closed keeps heating.
  Only a thermal fuse and your power switch help.
* **A driver that resets on its own**, for example after a dip in the
  motor supply. It returns to its power-on defaults while the firmware
  still believes it is configured.
* **Crashes into the frame.** A wrong endstop polarity or motor direction
  drives an axis into its end. Limits are checked only on a homed machine,
  and `FORCE_MOVE` checks nothing.
* **A wrong Z direction or rotation distance.** Every probing bound is in
  the millimetres the config believes in. Check both before the first
  probe homing.
* **An eddy probe that never triggers**, for example with no metal under the
  coil. Z homing then stops only at the end of the Z travel, and only the
  motor current limits the force. On a new setup, check that `eddy status`
  reads a plausible height and watch the first homings.
* **A motion tick that never returns.** Only the watchdog catches it.
* **A stack overflow in the firmware.** On the SKR, EBB36, Octopus, Manta,
  Sovol Zero main board and Eddy USB it is not detected: it overwrites the
  firmware's data first. On the Sovol Zero toolhead (STM32F103) the stack
  sits below the data, so an overflow faults instead: outputs off, the
  device halts and the watchdog resets it (not yet run on hardware). This
  relies on an overflow's first write landing in the 2032 bytes just
  below the chip's RAM. `cargo fw` checks every image it builds for
  the toolhead, the one you flash included: no function may lower the
  stack by more than 1536 bytes (448 without saving registers first), and
  an image it cannot check this way is not built. It checks each
  function's own frame, not how deep calls nest; the depth is limited
  separately by a link check that keeps at least 5 KiB of stack. An image
  flashed with `flash --elf` (or a saved image) is not checked again.
* **Access from the network.** On an address that is not loopback the
  daemon's port needs the printer config's password or an API token for
  everything, the emergency stop included. The password is `kiseki` until
  you set your own (the daemon warns while it is); with the password
  turned off the daemon refuses to start without a token. Both travel in
  clear text (no TLS; a password as its hash): they keep out accidents
  and casual access on a trusted network, not someone watching the
  traffic. `ks-printer replay`
  has no authentication at all. Keep both on loopback where that matters; see
  [Running Kiseki](06-running-kiseki.md#access). Without a login or a
  client, the printer is stopped by SIGUSR1, the Unix socket, the
  firmware's own limits and the power switch.

## Limits

| limit | value |
|---|---|
| motion tick | 10 kHz on the STM32G0 (SKR Mini, EBB36), 20 kHz on the STM32H7 (H723, H750), 5 kHz on the STM32G0 with the experimental precise-interrupt or precise-ring step output, 10 kHz on the STM32H7 with precise-ring |
| step rate per motor | SKR Mini 120 000 steps/s, EBB36 250 000, H723 about 320 000 (estimated); with the experimental precise-ring step output on the STM32H7: Sovol Zero main board about 140 000 (refitted to hardware measurements), the eight-motor boards (Octopus, Manta, all eight motors moving) 10 000 (estimated; usable for tests, not for printing) |
| segment queue per motor | 64 |
| stop groups per device | 2 |
| heaters, PWM outputs (fans and LEDs), thermistors per device | 4 of each |
| tools | 1 |
| kinematics | cartesian, CoreXY |
| links | USB, or classic CAN up to 1 Mbit/s; one link per image |
| boards with firmware | SKR Mini E3 V3.0, EBB36 CAN V1.2, Octopus V1.1 H723, Manta M8P V2.0, BTT Eddy USB (RP2040, probe only) |

## Before real hardware

Bring a new machine up in steps:

1. Boot the board and check that it identifies over USB.
2. Check the signals with no motors connected.
3. Check the polarity of each heater output, either with a multimeter
   before the heater is connected or with a short, watched heat pulse while
   reading the thermistor.
4. Verify every value marked `VERIFY` in the example config against your
   machine.

The project's own hardware tests follow the same order; their setup is in
[`docs/hardware-test-queue.md`](../hardware-test-queue.md).
