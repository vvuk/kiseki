# 8. Safety and limits today

> **Read this before connecting a motor or a heater.** Kiseki's safety
> mechanisms are implemented and tested **on the simulator**. Almost none of
> them has been exercised on real hardware. This page says what the firmware
> is designed to protect against, and then, plainly, what has not been
> validated. Do not run a real print on the strength of these documents.

## The state of validation

| | status |
|---|---|
All "run on hardware" rows are the SKR Mini E3 V3.0, most of them from one
session in an Ender 3 on 2026-11-30 with `configs/printers/ender3-hwtest.kdl`.

| | status |
|---|---|
| a board boots, enumerates on USB, answers `identify` | **run on hardware** |
| the motion tick's cost measured with an image that cannot move motors | **run on hardware** |
| stepper drivers configured over UART and read back | **run on hardware** |
| a motor driven by Kiseki | **run on hardware**: X and Y moved, X/Y/Z/E enabled and holding; **Z and E never moved** |
| an endstop read, an axis homed | **run on hardware**: X and Y homed once each; Z never homed; the eddy probe never run |
| G-code motion | **run on hardware**: one 40 mm XY square, no extrusion |
| a thermistor read, a fan switched | **run on hardware**: both thermistors at room temperature; two fans by ear |
| a heater switched | **never** |
| any safety reaction below observed on a board | **never**, except that the motion-tick overrun condition was seen (before the guard existed) and USB enumeration was restored by the fixes |
| the daemon, the flash tool (`cargo build-fw --flash`), device ownership locks against a real board | **never** |
| the EBB36, Octopus H723 and Eddy USB (RP2040) firmware | **never run at all** |
| a print | **never** |

The tests still owed are beans titled `hwtest NNN: ...` (`beans list -S
hwtest`; common setup in
[`docs/hardware-test-queue.md`](../hardware-test-queue.md)); results are
recorded inside the beans.

## What the firmware is designed to protect against

Each row is implemented in the device logic and covered by simulator tests.
"Verified on hardware" is the last column, and it is short.

### Motion

| situation | designed reaction | verified on hardware |
|---|---|---|
| power-on, reset | every driver enable is driven inactive by the first instructions of the firmware; no motor is energised until the host asks | no (test 20) |
| a driver whose current was never set | a motor with a TMC2209 cannot be enabled or moved until the host has configured the driver since this boot | no |
| the host stops feeding a moving motor | the device raises `QueueUnderrun` and stops all motion | no |
| a segment out of order, late or malformed | refused or faulted; motion stops | no |
| more steps in a tick than the board can emit | the steps are emitted, then the motor faults (`Late`) and all motion stops | no |
| the motion interrupt takes too long while moving | `Late` after three ticks in a row; motion stops | no |
| the motion interrupt takes so long it would starve USB | the overrun guard forces every output safe, latches `TickOverrun` until reset, and stops running the device, so the link keeps working | no (test 149) |
| a fault of any kind | all motion stops, queues are discarded, the fault latches until the host clears it | no |

A halt and a motion fault **keep the drivers enabled**, so a Z axis keeps
holding. Stops are immediate, without deceleration.

### Host loss

| situation | designed reaction | verified on hardware |
|---|---|---|
| USB unplugged or the port closed | motion stops at once; heaters off at once; drivers stay enabled | no (test 41) |
| the host process dies, hangs or is killed | nothing is heard for the host-loss timeout (5 s by default): motion stops and **every driver is released** | no (test 40) |
| a CAN cable pulled | no event exists on CAN; the heater deadlines (2 s) and the host-loss timeout act | no (test 81) |
| the host is alive but only reads (a monitor polling `clock` or status) | reads never restart the host-loss timer; only commands and a printer session's own lifeline (`kiseki/host/alive`, every 250 ms) do, so a dead host's motors are released even while something polls the board | no (test 228) |
| Ctrl-C on `kiseki-cli` | `machine` and `gcode`: the CLI halts every device (motion stopped, heaters off) and exits with the motors still enabled; the devices' host-loss timeout releases them (5 s by default; never with `host-timeout off`). A `machine` command list that ends normally releases every motor at once. `print`: the job is cancelled (motion stopped, heaters off) and the motors stay enabled until the host-loss timeout releases them | no (tests 43, 68) |

**Consequences to know about:**

* A released Z axis without a brake **drops**. After the host is gone for
  5 s, or after `disable`, nothing holds it.
* Between two `kiseki-device` commands a motor holds only if the next command
  arrives within the timeout, and only a command that changes something
  counts: reads (`clock`, `position`, `inputs`, `driver status`, ...)
  never keep a motor energised, however often they run.
* With `host-timeout off` (or `host-loss-timeout "off"` in the printer
  config) motors stay energised until told otherwise or until a reset,
  but only while no new host connects: a bring-up by a new host
  (`kiseki-cli --config`, a daemon start or retry) releases every driver,
  and so does one that fails after it has started a board. A successful
  one releases the configured steppers during setup; a failed one halts
  every board it had started and releases every motor on that board's
  image, also motors the config does not name. An unbraked Z drops either
  way.
* One program owns a board at a time: a second Kiseki program (another
  daemon, any `kiseki-device` or `kiseki-cli` command) is refused before it sends anything,
  with `... is in use by another Kiseki process (pid N, kiseki-printer);
  stop that process ...`. Stop the owner first (or send the command to
  the daemon). The lock lives in your own `$XDG_RUNTIME_DIR/kiseki`
  (for root `/run/lock/kiseki`; `KISEKI_LOCK_DIR` changes it, for every
  process alike; programs of different users do not see each other's
  locks, page 9) and goes away when the owner exits
  or is killed. The owner keeps the board under every name: a program
  that opens `/dev/ttyACM0` is refused if the board behind it is owned by
  its USB id, also while the owner's port is closed (the board unplugged
  or reset, the daemon between retries, an interactive `kiseki-cli
  --config ... machine` session). It does not stop a second computer on
  the same CAN bus or a program that is not Kiseki (simulator and pty
  only; hardware test 227). Simulated devices (`kiseki-sim`) take no lock.
* A machine left in the faulted state releases its drivers after 10 minutes
  (`faulted-release-timeout`).

### Heat

| situation | designed reaction | verified on hardware |
|---|---|---|
| power-on, reset | heater and fan outputs are driven inactive by the first instructions; before that the pins float and only the board's own resistors hold the switches off | no (tests 20, 61) |
| heater never configured | it cannot be switched at all | no |
| the host stops sending | every heater command carries a deadline (2 s; the device allows at most 3 s); the output goes to 0 when it passes | no (test 54) |
| reading at or above `max-temp` | `OverTemp`: all heaters off | no (test 57) |
| sensor open, shorted or jumping | `SensorRange` or `SensorJump`: all heaters off | no (test 53) |
| heater on, temperature not rising | `HeatingStalled` after the configured window: all heaters off | no (test 56) |
| the temperature reading stops updating | `SensorStale`, `SensorStuck`: all heaters off | no |
| any latched fault, including a motion fault | every heater off and **disarmed** until the host configures it again | no |
| hotend warm, host gone | a fan linked to the hotend is forced on by the device while the hotend reads warm | no (test 60) |
| firmware panic or processor fault | handlers force heater, fan, enable and STEP pins inactive; a fan on a hardware PWM timer has its timer output set inactive in the same step | no (tests 22, 174) |
| the firmware hangs | a fan on a hardware PWM timer keeps running at its last duty (the timer runs on its own) until a reset; a heater never runs on a timer | no (test 174) |
| the motion interrupt dies | the supervisor forces the outputs safe after 100 ms | no |
| the supervisor hangs | the motion interrupt turns heaters off after 300 ms | no |
| extrusion with a cold hotend | a real machine refuses to extrude below `min-extrude-temp` | no |

### The watchdog, and why default images do not heat

An independent hardware watchdog (500 ms) resets the chip if the firmware
hangs. It is **off by default** in every image today, because every board
file assumes the Katapult bootloader and it has not been verified that
resetting into Katapult stops a running watchdog (hardware test 45).

Without a watchdog the firmware **refuses to configure any heater**. A
default image can move motors but cannot heat. Heating without a watchdog
needs two deliberate switches, the build option
`--config-node 'heat-without-watchdog #true'` (the variable `KISEKI_HEAT_WITHOUT_WATCHDOG=1`) and `heat-without-watchdog #true` in the
printer config, and then a complete firmware hang is covered by nothing.
**Never leave such a machine unattended.**

### Recovery

| situation | designed behaviour | verified on hardware |
|---|---|---|
| a boot check fails (crystal, timer clock, USB supply, RAM code) | the board comes up locked out, with its link working, so it can be identified and reflashed | no (test 156) |
| the firmware locks itself out (overrun, priorities, internal error) | as above: outputs safe, link up, `bootloader` still works | no |
| the application does not start at all | a double press of reset enters Katapult, if Katapult was built with that option | not recorded |
| a debug session left the core halted at reset | clear the vector catch or power-cycle ([Flashing](03-flashing.md)) | from the SKR Mini bring-up |

## What is not protected against

These are gaps in the design as built, not missing tests.

* **A shorted heater switch.** A MOSFET that fails closed, or a welded
  relay, keeps heating whatever the firmware does. The firmware can only
  fault and report; no output is bound to cut the power. A thermal fuse on
  the heater and your own power switch are the only protection.
* **A driver that resets alone.** If the motor supply dips while the
  controller stays up, a TMC2209 returns to its power-on defaults, whose
  current is undefined on these boards, and the firmware still believes it
  is configured. Nothing polls for this.
* **Crashes into the frame.** Stops are immediate, and homing with a wrong
  endstop polarity or motor direction drives an axis into its end. Only the
  axis limits of a *homed* machine prevent out-of-range moves.
* **The probe at the wrong temperature.** The eddy probe's reading drifts
  with temperature and nothing compensates (by decision: calibrate and
  home at whatever temperature you choose); Z can be off by a large
  fraction of a millimetre between the two.
* **An axis that drops when the motors release.** A belted or geared Z
  falls onto the bed whenever the drivers release: at the end of every
  `kiseki-cli machine` run, on `disable`, 5 s after the program dies, and
  10 minutes after a fault (unless `faulted-release-timeout "off"`).
  Nothing parks it first (bean ksk-p09v); support the carriage yourself.
* **A wrong Z direction or rotation distance.** Every probe bound is in
  the millimetres the config believes; lifts before an approach are
  blind. Check both with a ruler before the first probe homing.
* **A probe that never triggers.** With no metal under the coil, or too much
  drive current, the probe reports "far" all the way down. With Z unhomed
  nothing stops Z homing by distance before the end of the Z travel: the
  nozzle reaches the bed (the motors' current limits the force; user
  decision 2026-12-02, so that Z homes from any height, 200 mm and more).
  A reading that is in range but does not follow the bed is stopped at
  least half the trigger height above it. Check `eddy-probe` reads a
  height a few mm above the bed on a new setup, and watch the first
  homings (simulator only so far).
* **A single motion tick that never returns** is caught only by the
  watchdog, which is off by default.
* **Stack overflow** in the firmware is not detected.
* **Step timing.** Steps are emitted back to back in a burst at the start
  of each motion tick (100 us on STM32G0 boards, 50 us on the H723), not
  spread across it. The SKR Mini's motion tick was lowered to 10 kHz so
  that four motors fit; the limit at 10 kHz is a prediction from bench
  measurements at 20 kHz, not yet confirmed on the board.
* **An unauthenticated telemetry socket.** Keep it on the loopback address.

## Limits today

| limit | value |
|---|---|
| motion tick | 10 kHz on STM32G0 boards (SKR Mini, EBB36), 20 kHz on the Octopus H723 (5 kHz in an experimental STM32G0 build with timed steps, `--config-node 'firmware { step-output "timed" }'`) |
| step rate per motor | SKR Mini (four motors) 140 000 steps/s, EBB36 250 000: predicted from bench measurements, not yet confirmed at 10 kHz; Octopus H723 320 000: estimate |
| segment queue per motor | 64 |
| stop groups per device | 2 |
| heaters, fans, thermistors per device | 4 each |
| toggle pins per device | none on a default image |
| tools | one |
| kinematics | cartesian, CoreXY |
| links | USB, classic CAN at up to 1 Mbit/s; one link per firmware image |
| boards with firmware | SKR Mini E3 V3.0, EBB36 CAN V1.2, Octopus V1.1 H723, BTT Eddy USB (RP2040, probe only) |
| host | one process per session (`kiseki-cli`), or the daemon and its API ([page 9](09-daemon.md); real devices not yet run on hardware), without authentication |

## If you bring up real hardware anyway

The project's own order of work is the hardware test queue: it starts with
boot and USB, measures signals on a logic analyser with no motor connected,
checks output polarities with a multimeter before any heater is connected,
and reaches a first heated print only at entry 65. Follow it in order. Every
example printer config marks the values that must be verified on the machine
with `VERIFY`. Keep a hand on the power switch.
