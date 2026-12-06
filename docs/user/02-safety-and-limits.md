# 8. Safety and limits

> **Read this before connecting a motor or a heater.** The mechanisms below
> are implemented and tested on the simulator; few have been exercised on
> a real board ([Hardware status](11-hardware-status.md)). Do not run a
> real print on the strength of these documents. Keep a hand on the power
> switch.

## What the firmware protects against

### Motion

| situation | reaction |
|---|---|
| power-on, reset | every driver enable driven inactive by the first instructions; nothing energised until the host asks |
| a driver whose current was never set | its motor cannot be enabled or moved |
| the host stops feeding a moving motor | `QueueUnderrun`: all motion stops |
| a segment out of order, late or malformed | refused or faulted; motion stops |
| too many steps for a tick, or the motion interrupt late three ticks in a row | `Late`: all motion stops |
| the motion interrupt so slow it would starve USB | the overrun guard makes every output safe and latches `TickOverrun` until reset; the link keeps working |
| any fault | all motion stops, queues are discarded, the fault latches until cleared |

A halt or motion fault **keeps the drivers enabled**, so Z keeps holding.
Stops are immediate, without deceleration.

### Host loss

| situation | reaction |
|---|---|
| USB unplugged or the port closed | motion and heaters stop at once; drivers stay enabled |
| the host dies, hangs or is killed | after the host-loss timeout (5 s default) motion stops and **every driver is released** |
| a CAN cable pulled | the heater deadlines (2 s) and the host-loss timeout act |
| something keeps reading (a monitor) | reads never restart the timer; only commands and a printer session's own keep-alive do |
| Ctrl-C on `kiseki-printer` | the job is cancelled or the line aborted, then the shutdown halts every device, turns heaters off and **releases the motors**; a second Ctrl-C is an emergency stop |

Consequences:

* A released Z without a brake **drops**: at the end of every one-shot
  `kiseki-printer` run, on `disable`/`M84`, on `reconnect` and changed
  `reload`, 5 s after the host dies, when flashing, and 10 minutes after a
  fault (`faulted-release-timeout`). Nothing parks it; support it yourself.
* With `host-timeout off` (or `host-loss-timeout "off"`) motors hold until
  the next host connects; any bring-up releases them.
* One Kiseki program owns a board at a time (lock files in
  `$XDG_RUNTIME_DIR/kiseki`, for root `/run/lock/kiseki`, or
  `KISEKI_LOCK_DIR`). Programs of different users, `sudo` included, do not
  see each other's locks. A second computer on the same CAN bus is not
  stopped.

### Heat

| situation | reaction |
|---|---|
| power-on, reset | heater and PWM outputs driven inactive by the first instructions |
| heater never configured | cannot be switched |
| the host stops sending | every heater command carries a deadline (2 s, at most 3 s); the output goes to 0 |
| reading at or above `max-temp` | `OverTemp`: all heaters off |
| sensor open, shorted, jumping, stale or stuck | all heaters off |
| heater on, temperature not rising | `HeatingStalled`: all heaters off |
| any latched fault | every heater off and disarmed until configured again |
| hotend warm, host gone | the fan bound to the hotend is forced on by the device |
| panic or processor fault | heater, PWM output, enable and STEP pins forced inactive |
| the motion interrupt dies / the supervisor hangs | outputs safe after 100 ms / heaters off after 300 ms |
| extruding with a cold hotend | refused below `min-extrude-temp` |
| extruding after the hotend target was dropped below `min-extrude-temp` (`M104 S0`, `TURN_OFF_HEATERS`, a fault then `recover`) while the nozzle is still hot | a machine fault (cold extrusion, `recover` needed); set a target at or above `min-extrude-temp` again (`M104`/`M109`) first; a standby target below it still faults |

### The watchdog and heating

A hardware watchdog (500 ms) resets a hung chip. It is **on in every
image**, every board and bootloader. The reset into Katapult stops it on
the SKR Mini E3 V3.0 (measured); on the EBB36 and the Octopus H723 this is
not measured yet, and if it did not stop there, Katapult would be reset
during a flash (power-cycle and flash again). `firmware { watchdog #false }`
on the device builds an image without it, for bench work only.

Without a watchdog the firmware **refuses to configure any heater**.
Heating without one needs both `heat-without-watchdog #true` on the device
in the config (which also goes into the image) and accepting that a
complete firmware hang is then covered by nothing. **Never leave such a
machine unattended.**

### Recovery

* A failed boot check or a lock-out (overrun, priorities, internal error)
  leaves the board with outputs safe and its link up: it can be identified
  and reflashed.
* An application that does not start: double-press reset into Katapult
  (if built with it), or the ROM bootloaders ([Flashing](05-flashing.md)).

## What is not protected against

* **A shorted heater switch.** A MOSFET failed closed keeps heating. Only a
  thermal fuse and your own power switch help.
* **A driver that resets alone** (motor supply dip): it returns to
  power-on defaults and the firmware still believes it configured.
* **Crashes into the frame.** A wrong endstop polarity or motor direction
  drives an axis into its end; only a homed machine checks limits.
  `FORCE_MOVE` checks nothing.
* **A wrong Z direction or rotation distance.** Every probe bound is in the
  millimetres the config believes. Check both before the first probe homing.
* **A probe that never triggers** (no metal under the coil, too much drive
  current): Z homing is not stopped by distance before the end of the Z
  travel; the motor current limits the force. Check `eddy status` reads a
  height above the bed on a new setup and watch the first homings.
* **The probe at another temperature**: nothing compensates drift.
* **A motion tick that never returns** is caught only by the watchdog.
* **Stack overflow** in the firmware is not detected.
* **Burst steps.** Steps are emitted back to back at the start of each
  motion tick, not spread across it.
* **No authentication** on the daemon's port or the telemetry socket. Keep
  them on loopback ([page 9](06-running-kiseki.md#access)).

## Limits

| limit | value |
|---|---|
| motion tick | 10 kHz on the STM32G0 (SKR Mini, EBB36), 20 kHz on the H723, 5 kHz with the experimental timed steps |
| step rate per motor | SKR Mini 120 000 steps/s (12 per tick), EBB36 250 000, H723 estimated 320 000 |
| segment queue per motor | 64 |
| stop groups per device | 2 |
| heaters, PWM outputs (fans and LEDs), thermistors per device | 4 each |
| tools | one |
| kinematics | cartesian, CoreXY |
| links | USB, classic CAN up to 1 Mbit/s; one link per image |
| boards with firmware | SKR Mini E3 V3.0, EBB36 CAN V1.2, Octopus V1.1 H723, BTT Eddy USB (RP2040, probe only) |

## Before real hardware

Follow the hardware tests in order (beans titled `hwtest NNN: ...`, setup
in [`docs/hardware-test-queue.md`](../hardware-test-queue.md)): boot and
USB, signals without motors, and the output polarity of each heater (a
multimeter before the heater is connected, or a short, watched heat pulse
with the thermistor). Verify every `VERIFY` value of the example config.
