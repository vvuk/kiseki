# Printer configuration and macros

Status: implemented: format-version 1 with devices, steppers, endstops,
kinematics, axes, homing, heaters, fans, the extruder (motion) and
`include`/`remove` (`crates/kiseki-config`, "Format 1" below). DESIGN, NOT
IMPLEMENTED: conditionals, overlays, configuring through the API, macros.
Board definition files are separate:
[board-definition.md](board-definition.md), `crates/kiseki-board`.

## Format 1 (implemented, PROPOSED vocabulary)

`kiseki-printer --config FILE check` loads, checks and summarises a file.
Examples: `configs/printers/ender3-skr-mini-test-fixture.kdl` (cartesian, SKR Mini E3 V3.0 on
USB), `configs/sim/corexy-4z-ebb36.kdl` (CoreXY, four Z motors on a
simulator-only 7-port mainboard `configs/sim/kiseki-sim-mainboard`,
Z probe on the EBB36's `Probe` header pin on CAN).
`configs/printers/trident-octopus-ebb36.kdl` (Voron Trident: Octopus V1.1 H723 on USB
with TMC2209 socket modules, three Z motors, EBB36 toolhead on CAN with the
Z probe, X and Y homed sensorless on the A/B modules' DIAG; its header lists
what a Trident needs that format 1 cannot express yet: neopixels on the H723 ksk-zp13 (the EBB36's needs `KISEKI_NEOPIXEL=board`), CAN through the
Octopus ksk-pg52/ksk-no9u).
`configs/sim/sovol-zero-sim.kdl`: simulator-only model of a fast CoreXY (1,200 mm/s, 40,000 mm/s^2, 152 mm bed; USB main board, CAN toolhead), for host-speed measurements.

Units are mm, mm/s, mm/s^2, A unless the property name says otherwise.

```kdl
format-version 1
include "common.kdl"                  // before any other node; repeatable
remove "stepper" "z3"                 // removes a node the includes define

machine {                              // optional, machine-level settings
    faulted-release-timeout 600        // seconds (1 to 86400) or "off"; default 600
    realtime-priority #true            // relay threads ask for SCHED_FIFO; default #true
}
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="q0eysk1s87ex"              // USB by device id
    // link "usb" path="/dev/serial/by-id/..."  // serial (USB, UART) by path [id="..." to check]
    // link "can" interface="can0" id="toolhead" // CAN by device id
    // link "usb" sim=#true [id="..."]          // simulated device
    jumper "X-DIAG" off
    bootloader "katapult" offset=0x2000        // optional overrides
    flash-kib 512
    host-loss-timeout 5                // seconds (1 to 86400) or "off"; default 5
    heat-without-watchdog #false       // accept an image built with KISEKI_HEAT_WITHOUT_WATCHDOG=1
    firmware {                         // optional: the image `cargo build-fw` builds for this device
        watchdog #true                 // the independent watchdog (default: on in every image)
        tick-in-ram #true              // motion tick code in RAM (default: board file, then G0 on, H7 off)
        step-output "burst"            // "burst" | "timed" (EXPERIMENTAL, STM32G0 only)
        status-pin "PB9"               // status LED pin (board without `led`, or to free SWD)
        spare-pins "IO.1" "EXP1.3"     // header pins as host toggle pins 0, 1, ...
        unused-motors "MOTOR7"         // steppers kept inert
        fan-pwm "board"                // "board" | "software"
    }
}
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    square-corner-velocity 5           // cornering, mm/s (default 5; 0 = stop at corners)
    e "extruder"                       // optional: the extruder stepper
    a "belt-a"                         // roles -> steppers (names are free)
    b "belt-b"
    z "z-left" "z-right"               // several motors per role
}
stepper "belt-a" motor="main:X" {
    rotation-distance 40              // required
    full-steps-per-rotation 200       // default 200
    microsteps 16                     // default 16, power of 2 up to 256
    invert-direction #false           // host-side direction
    run-current 0.8                   // required for a TMC2209 on UART
    hold-fraction 0.5                 // default 0.5
    max-current 1.2                   // motor rating: run-current must not exceed it
    driver-mode "stealthchop"         // or "spreadcycle"
    interpolate #true
}
stepper "extruder" motor="tool:E" { rotation-distance 5.7; run-current 0.5; }
stepper "z1" motor="octo:MOTOR2" {     // a board driver socket (`driver "socket"`):
    rotation-distance 8
    driver "tmc2209" sense-ohm=0.11    // the module plugged in (kind, sense resistor,
    run-current 0.8                    //   address=0 default); configured over the
}                                      //   socket's own line like a soldered TMC2209
extruder {                             // limits; the stepper is role `e` in `kinematics`
    max-velocity 50                    // filament mm/s in moves with X/Y/Z (default 50)
    max-accel 5000                     // filament mm/s^2 (default 5000)
    max-extrude-only-velocity 60       // retract/unretract/priming (default max-velocity)
    max-extrude-only-accel 5000        // (default max-accel)
    instantaneous-velocity 1           // filament speed step allowed at a junction (default 1)
    // pressure-advance 0.04           // s, off by default ("Pressure advance" below)
    filament-diameter 1.75             // default 1.75
    nozzle-diameter 0.4                // default 0.4
    max-extrude-cross-section 0.64     // mm^2 per mm of path (default 4 x nozzle^2)
    heater "hotend"                    // the heater melting its filament (default: the one named `hotend`)
    min-extrude-temp 170               // default: the heater's min-extrude-temp, else 170 °C
    allow-cold-extrusion #false        // default #false, see below
}
axis "x" {
    position-min 0
    position-max 300
    max-velocity 300                  // default: the kinematics limit
    max-accel 3000
    endstop "main:X-STOP" trigger="low" pull="up" min-duration-us=100
    homing {
        direction "max"               // which end the endstop is at
        position 300                  // axis position at the endstop (default: that end)
        speed 60
        second-speed 10               // default speed / 5
        // second-approach #false     // single approach (no second-speed then)
        retract 5                     // default 5
        accel 1000                    // default: the axis limit
        xy-position 150 150           // Z only: home Z there
    }
}
```

Rules (all PROPOSED unless noted):

* **Steppers have free names** (user decision 2026-11-26, bean ksk-icy8).
  The `kinematics` node maps roles to steppers: cartesian `x`, `y`, `z`;
  CoreXY `a`, `b`, `z`. Each role takes one or more stepper names (several
  motors in parallel: `z "z-left" "z-right"`, dual X `x "x1" "x2"`); every
  role of the kinematics is required, every stepper must be mapped exactly
  once. Errors: unknown stepper (with did-you-mean), a stepper mapped twice,
  a missing role (with a suggestion), a role the kinematics does not have
  (CoreXY has no `x` role), a stepper that drives no role.
* **CoreXY sign convention**: with motor travel in mm of belt, `a = x + y`
  and `b = x - y`. In words: moving the head toward +X turns both A and B
  forward by the same amount; moving toward +Y turns A forward and B
  backward; running A alone moves the head diagonally toward +X+Y, B
  alone toward +X-Y. "Forward" is the motor's positive direction after
  `invert-direction`. A machine built as the mirror image swaps the two
  names, or inverts one motor (check with a short jog after homing).
* **Endstops belong to the axis**, not to a motor (on CoreXY the X endstop
  is not "on" motor A): `axis "x" { endstop ... }`. An `endstop` inside a
  `stepper` is refused with that hint. Per-motor settings (mechanics,
  driver) stay on `stepper`; limits, homing and the trigger input on
  `axis`. One endstop per axis; several Z motors home together on it and
  stop on the same motion tick. Room is left, not built, for per-motor Z
  endstops (one input per Z stepper). Sensorless homing: see
  `endstop stall=` below. Homing needs an endstop; an endstop without
  homing is a warning.
* **Trigger inputs** (user decision 2026-11-26, bean blt-hrs4): any free
  pin the board file breaks out: a board `input` resource (`main:X-STOP`),
  a header pin (`main:EXP1.8`, `main:Z-PROBE.2`, `tool:Probe.1`) or a raw
  MCU pin that is one of those (`main:@PC14`). Refused with a clear error:
  a pin used on-board with the chosen link (USB, SWD, buses, driver
  UART, stepper pins, heaters, fans, LEDs, ...; crystal pins are not
  modelled: the board file does not name them, so only a header that
  wrongly lists one could expose it), an MCU pin the board file
  does not break out (describe it in a board file `based-on` the vendor
  one), another resource kind, a stepper DIAG pin by its `X.diag` name (use
  `endstop stall=`), and the same
  MCU pin used twice in the config (by two axes, or by an axis and
  another use). The device numbers these pins in its input table (see
  [board-definition.md](board-definition.md)).
* **Pull** (user decision 2026-11-26): `pull="up"|"down"|"none"` on the
  endstop overrides the board file's default MCU pull for that pin (board
  `pull=`, default none). The board's *external* pull resistor
  (`external-pull=`) is a fact and cannot be overridden. An MCU pull
  against the external one (down against up) is allowed with a warning:
  the two only form a divider (STM32 internal pull about 40 kOhm against
  e.g. a 10K board pull-up: the open line rests near 3.3 V x 40 / 50 =
  2.6 V, still high), which shifts the bias and does no harm (in a board
  file the same contradiction is an error). No pull at all (none on the
  board, `pull="none"`) is a warning at load and again at bring-up, and
  `endstops` marks the reading as meaningless, because an open switch or
  open-collector probe then floats; homing refuses to start while such
  an input reads triggered. Bring-up sends the effective pull to the
  device (`kiseki/input/cfg`) and verifies it; `endstops` shows it.
* **Single approach** (user decision 2026-11-26, bean ksk-wvv1):
  `second-approach #false` in `homing` leaves out the retract and slow
  second approach; the fast approach's trigger tick is the reference,
  followed by the final retract (pre-check and back-off as before). Default
  `#true`. `second-speed` together with `#false` is an error. The whole
  homing plan is still validated before any motion.
* **Sensorless homing** (PROPOSED 2026-11-27, beans blt-mupm, ksk-mted):
  `endstop stall="<stepper>" threshold=N` instead of a switch input homes
  the axis on that stepper's TMC2209 StallGuard4 DIAG output. The input is
  the board input on the stepper's `diag` pin (board file); a DIAG jumper on
  the way must be stated fitted (`jumper "MOTOR0-DIAG" on`; `off` or
  unstated is an error naming the jumper), and the config summary repeats
  that it must be fitted. `threshold` is SGTHRS, 1..=255, higher = more
  sensitive, required, tuned on the machine (hardware test 138). Errors: no
  such stepper (did-you-mean), a stepper that does not move the axis, no
  TMC2209 on UART, a board that does not route that DIAG (e.g. the
  EBB36), one stepper as the stall stepper of two axes, a homing speed
  under which StallGuard would be enabled (at `STALL_ENABLE_FRACTION` =
  0.5 x the homing speed) below 0.5 rev/s of the motor (`STALL_MIN_RPS`;
  so at least 1 rev/s homing speed, 40 mm/s on 40 mm pulleys), an
  acceleration distance of the homing move (`speed^2 / (2 accel)`) not
  below `2 x retract` (the early-stall back-off), `second-speed` or
  `second-approach #true` (one approach), both `stall=` and another
  endstop on the axis, no `homing`. The stop
  covers every motor of the axis (CoreXY: A and B; either motor's DIAG
  sees an X or a Y stall). Drivers in `driver-mode "spreadcycle"` switch to
  StealthChop for the homing move and back. Details:
  [tmc2209.md](tmc2209.md) "Sensorless homing".

  ```kdl
  device "main" board="btt-octopus-v1.1-h723" { link "usb" id="..."; jumper "MOTOR0-DIAG" on; }
  axis "x" {
      position-min 0; position-max 300
      endstop stall="belt-a" threshold=80     // VERIFY: tune on the machine
      homing { direction "max"; speed 50; retract 5; }
  }
  ```
* **`machine` node** (optional, at most once): `faulted-release-timeout`
  (bean ksk-5w78; user decision 2026-11-26: default 600 s = 10 minutes):
  after the machine has been Faulted that long, every driver on every
  reachable device is released; `recover` before that cancels it; `status`
  shows the pending release; `"off"` keeps the drivers enabled until the
  user acts. `realtime-priority` (bean ksk-56x5, default `#true`): the
  relay threads ask for `SCHED_FIFO` and fall back silently without the
  privilege; `#false` or `kiseki-cli --no-rt` turns it off; the simulator
  never asks (granting the privilege: [development.md](development.md)).
* Devices are named by their **device id** (DECIDED 2026-11-26; the id is
  the USB serial number and is returned by the stable identify, see
  protocol.md "Identify: the stable part"). `kiseki-device devices [--can
  can0]` lists the ids present (passive: it changes nothing on the bus).
  * USB: `id="<id>"` finds `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`
    (bean blt-ftxm); or `path=` (any serial path, also UART), optionally
    with `id=` to check. UART takes `path=`.
  * CAN: `interface="can0" id="<id>"`, both required. Node ids are not
    user-facing: the host resets and assigns them by discovery at every
    start (protocol.md "CAN discovery"); it refuses when another host is
    active on the bus unless `--force-can-reset`. Two devices with the
    same `id=` are a config error. `node-id=` is refused with that
    explanation. No debug override is kept (the fixed node-0 pair stays
    available in `kiseki-device --can` / `kiseki-sim --tx-id` only).
  * Whenever `id=` is given (always for CAN and USB-by-id), bring-up checks
    the identified device reports that id (`MachineError::IdMismatch`).
    A configured CAN id that discovery did not find, or found twice, is a
    bring-up error naming the device and listing the ids found; CAN devices
    not in the config are listed as notes and ignored.
  * Simulated devices report `id=` if given, else the device name.
* **Steppers have free names** (user decision 2026-11-26, bean ksk-icy8).
  The `kinematics` node maps roles to steppers: cartesian `x`, `y`, `z`;
  CoreXY `a`, `b`, `z`. Each role takes one or more stepper names (several
  motors in parallel: `z "z-left" "z-right"`, dual X `x "x1" "x2"`); every
  role of the kinematics is required, every stepper must be mapped exactly
  once. Errors: unknown stepper (with did-you-mean), a stepper mapped twice,
  a missing role (with a suggestion), a role the kinematics does not have
  (CoreXY has no `x` role), a stepper that drives no role.
* **CoreXY sign convention**: with motor travel in mm of belt, `a = x + y`
  and `b = x - y`. In words: moving the head toward +X turns both A and B
  forward by the same amount; moving toward +Y turns A forward and B
  backward; running A alone moves the head diagonally toward +X+Y, B
  alone toward +X-Y. "Forward" is the motor's positive direction after
  `invert-direction`. A machine built as the mirror image swaps the two
  names, or inverts one motor (check with a short jog after homing).
* **Endstops belong to the axis**, not to a motor (on CoreXY the X endstop
  is not "on" motor A): `axis "x" { endstop ... }`. An `endstop` inside a
  `stepper` is refused with that hint. Per-motor settings (mechanics,
  driver) stay on `stepper`; limits, homing and the trigger input on
  `axis`. One endstop per axis; several Z motors home together on it and
  stop on the same motion tick. Room is left, not built, for per-motor Z
  endstops (one input per Z stepper). Sensorless homing: see
  `endstop stall=` below. Homing needs an endstop; an endstop without
  homing is a warning.
* **Trigger inputs** (user decision 2026-11-26, bean blt-hrs4): any free
  pin the board file breaks out: a board `input` resource (`main:X-STOP`),
  a header pin (`main:EXP1.8`, `main:Z-PROBE.2`, `tool:Probe.1`) or a raw
  MCU pin that is one of those (`main:@PC14`). Refused with a clear error:
  a pin used on-board with the chosen link (USB, SWD, buses, driver
  UART, stepper pins, heaters, fans, LEDs, ...; crystal pins are not
  modelled: the board file does not name them, so only a header that
  wrongly lists one could expose it), an MCU pin the board file
  does not break out (describe it in a board file `based-on` the vendor
  one), another resource kind, a stepper DIAG pin by its `X.diag` name (use
  `endstop stall=`), and the same
  MCU pin used twice in the config (by two axes, or by an axis and
  another use). The device numbers these pins in its input table (see
  [board-definition.md](board-definition.md)).
* **Pull** (user decision 2026-11-26): `pull="up"|"down"|"none"` on the
  endstop overrides the board file's default MCU pull for that pin (board
  `pull=`, default none). The board's *external* pull resistor
  (`external-pull=`) is a fact and cannot be overridden. An MCU pull
  against the external one (down against up) is allowed with a warning:
  the two only form a divider (STM32 internal pull about 40 kOhm against
  e.g. a 10K board pull-up: the open line rests near 3.3 V x 40 / 50 =
  2.6 V, still high), which shifts the bias and does no harm (in a board
  file the same contradiction is an error). No pull at all (none on the
  board, `pull="none"`) is a warning at load and again at bring-up, and
  `endstops` marks the reading as meaningless, because an open switch or
  open-collector probe then floats; homing refuses to start while such
  an input reads triggered. Bring-up sends the effective pull to the
  device (`kiseki/input/cfg`) and verifies it; `endstops` shows it.
* **Single approach** (user decision 2026-11-26, bean ksk-wvv1):
  `second-approach #false` in `homing` leaves out the retract and slow
  second approach; the fast approach's trigger tick is the reference,
  followed by the final retract (pre-check and back-off as before). Default
  `#true`. `second-speed` together with `#false` is an error. The whole
  homing plan is still validated before any motion.
* **`machine` node** (optional, at most once): `faulted-release-timeout`
  (bean ksk-5w78; user decision 2026-11-26: default 600 s = 10 minutes):
  after the machine has been Faulted that long, every driver on every
  reachable device is released; `recover` before that cancels it; `status`
  shows the pending release; `"off"` keeps the drivers enabled until the
  user acts. `realtime-priority` (bean ksk-56x5, default `#true`): the
  relay threads ask for `SCHED_FIFO` and fall back silently without the
  privilege; `#false` or `kiseki-cli --no-rt` turns it off; the simulator
  never asks (granting the privilege: [development.md](development.md)).
* **Extruder** (PROPOSED vocabulary): the extruder's stepper is role `e`
  in `kinematics` (optional for every kinematics; several steppers in
  parallel allowed, a stepper mapped twice is an error as for any role);
  the optional `extruder` node holds its limits (defaults without it); an
  `extruder` node without an `e` role is an error; `stepper` inside
  `extruder` is refused with that hint. E is the fourth pose coordinate, synchronised with X/Y/Z by the
  planner (any device; the EBB36 toolhead is the normal case). A move with
  X/Y/Z motion is limited so the filament stays within `max-velocity` and
  `max-accel`; extrude-only moves use the `max-extrude-only-*` pair; a move
  extruding more than `max-extrude-cross-section` mm^2 of filament per mm
  of path is refused (catches E in mm^3). **Cold extrusion** (user
  decision: 170 °C, per extruder): an E move is refused when queued unless
  the extruder's `heater` reads at least `min-extrude-temp` now (heat with
  M109 first); without a heater it is refused; `allow-cold-extrusion #true`
  bypasses (only with the filament unloaded); a simulated printer without
  the extruder's heater allows it. A named heater that is not configured
  is an error.
* **Queued vs instantaneous thermal state** (G-code): heater targets and
  fan speeds are queued state: M104/M140/M106/M107 take effect at their
  point of the print (print time), not when the reader passes them;
  M109/M190 flush the queue (M400), set the target and wait; temperature
  readings (M105, the cold-extrusion guard) are instantaneous.
* **`max-clock-uncertainty-us`** (device node, whole microseconds 50 to
  5000; default 350, user decision 2026-12-02): the largest uncertainty of
  this device's clock model with which it may start a move or take part in
  a triggered move (homing, probing). Above it the host re-syncs the clock
  (3 times), then refuses the operation ("try again"); it never faults the
  machine. Raise it for a device whose link gives a noisier clock exchange
  (the BTT Eddy USB measured 190 to 390 µs on hardware, the SKR 75 µs);
  the uncertainty enters the trigger reference of a homing move (350 µs
  at 5 mm/s is 1.75 µm), not a probe homing's final Z, which comes from a
  stationary reading.
* **`merge-tolerance`** (device node, microsteps 0 to 1; default 0.25 for a
  device on a CAN link (user decision 2026-11-27), 0.1 on USB/UART
  (PROPOSED)): how far a merged segment of this device's motors may deviate
  from the ideal trajectory (bounded, not accumulating). 0 keeps exact
  merging only. As path deviation: Ender 3 example X/Y 80 µstep/mm: 1.25
  µm, Z 400 µstep/mm: 0.25 µm, E 93 µstep/mm: 1.1 µm of filament; CoreXY
  example belts 80 µstep/mm: 1.25 µm of belt each, Z 0.25 µm, E on the CAN
  toolhead 561 µstep/mm at 0.25 µstep: 0.45 µm of filament.
* **Stepper `max-accel`** (optional, mm/s^2 of the motor's own travel):
  limits every move by that motor's share; on CoreXY a belt moves up to √2
  times the toolhead on a diagonal, which the per-axis limits do not see.
* **Unknown G-code commands** (user decision 2026-11-27): the default
  policy (`harmless`, library and CLI) skips, with one note per name, only
  commands that can never affect motion, temperature or safety: `M73`
  (progress), `M117`, `M118` (display/host text), `M300` (beep), `M75`,
  `M77` (print timer), `M31` (print time), `M115` (firmware info), `M110`
  (line number), `EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START`,
  `EXCLUDE_OBJECT_END` (object labels), `SET_PRINT_STATS_INFO`. Any other
  unknown command stops the job. Never on the list, until implemented:
  `M104`, `M109`, `M140`, `M190`, `M106`, `M107`, `M201`-`M205`, `G2`/`G3`,
  `G10`/`G11`, `M600`, `M486` (object cancel), `T<n>`. CLI `--unknown
  error` (every unknown is an error), `ignore=M...` (adds names), `warn`
  (skips everything: UNSAFE on a real printer, for slicer files on the
  simulator).
* **Cornering**: `square-corner-velocity` is the speed of a 90° corner at
  the toolhead `max-accel`; the planner derives a junction deviation from
  it ([motion.md](motion.md), "Cornering model"). 0 stops at every corner.
* `host-loss-timeout` (per device, PROPOSED 2026-11-27): after this many
  seconds without a message from the host the device stops motion and
  releases every driver (user decision: release on host loss, configurable,
  can be off, default on). `"off"` = never release (an unbraked Z keeps
  holding when the host dies, but so does everything else). 1 s minimum
  (ordinary traffic gaps), 24 h maximum. Applied and verified at machine
  bring-up; the device boots with 5 s whatever the config says, so the
  setting is in force only while a host has set it since the last reset.
  Per motor (hold Z, release X/Y): not yet, bean blt-vpu7.
  A bring-up by a new host, successful or failed after its first pass,
  releases every driver: a successful one releases the configured
  steppers during setup, a failed one halts and releases every motor on
  every board it had started (the whole image, also motors the config
  does not name). So an unbraked Z drops either way, and `"off"` holds
  only while no host connects (ksk-qung).
* Board and include search (user decision 2026-12-01). `board="<id>"` is a
  bare board id, never a path (a `/`, `..` or `.board.kdl` in it is an
  error); the id is the file stem of `<id>.board.kdl`. First match wins:
  (1) each `--board-dir DIR`, in the order given; (2) the config file's own
  directory; (3) `boards/` beside the config file; (4) `../boards/` from
  the config file's directory. The defaults are relative to the config
  file, never to the working directory; a directory that does not exist is
  skipped (a `--board-dir` or `--include-dir` given on the command line that
  is not a readable directory is an error). The config file's directory is
  that of the path as given: a config reached through a symbolic link to the
  file is searched beside the link, not beside its target. Boards are
  searched relative to the top config file, also for a device declared in
  an included file in another directory (use `--board-dir`). There is no other built-in directory (a config kept outside the
  repository needs `--board-dir <repo>/configs/boards`). The board hash
  does not depend on where the file was found. A board's `based-on "<id>"`
  is looked for beside that board file only (so a derived board and its
  base share a directory, and the firmware build script, which loads the
  resolved file, finds the same base as the host). A board not
  found lists the directories searched in order (missing ones marked) and
  suggests ids found there; `kiseki-printer --config F check` prints the file
  each board was loaded from and notes a board id that also exists further
  down the list (a `--board-dir` copy shadowing the stock board; a note,
  not an error). `include "<file>"` is a full file name, relative to the
  file that contains it, then each `--include-dir DIR` in the order given;
  absolute paths are refused (layering unchanged). The examples in
  `configs/printers/` find boards through `../boards`; those in
  `configs/sim/` find the simulator-only boards in their own directory and
  real ones through `../boards`. A real-hardware config can still name a
  simulator-only board: its `simulated #true` mark is what counts, the
  host refuses to open real links for it ("use it only with the
  simulator") and the firmware tool refuses to build it.
* Checked against the board: device, board, link and jumper names (with
  did-you-mean), stepper and input resources, each MCU pin used once, an
  endstop sharing its pin with a driver DIAG through a fitted jumper
  (error; jumper position unstated: warning), driver current only on a
  TMC2209 with UART and sense resistor, run-current required there and at
  most max-current, a stepper `driver "<module>"` only on a board socket.
  Kinds: `tmc2209` (`sense-ohm=` required, 0.01..=1.0 ohm, the range of
  stepper-module sense resistors; `address=` 0..=3, default 0) and `plain`
  (no register interface: A4988, DRV8825, any module in STEP/DIR mode; no
  properties). A `tmc2209` module on a socket with a `comm-pin` is
  configured over that line (2026-11-28, PROPOSED; bring-up attaches it,
  `kiseki/driver/attach`, then sets it up and verifies as a soldered
  TMC2209): `run-current` required, `max-current`, `hold-fraction`,
  `driver-mode`, `interpolate` apply, the comm pin is claimed, a module that
  does not answer fails bring-up naming the socket and what to check
  (UART jumpers, motor supply, kind, address). Every other socket (no
  module named, `plain`, or no comm line) refuses those keys, not ignores
  them, and gives a load-time warning that its current is set by the
  module's VREF potentiometer and is not controlled or checked by Kiseki
  (shown with the other config warnings by `kiseki-printer ... check` and at bring-up),
  one motor per stepper, homing position inside the
  limits, homing speed within the axis limit, the kinematics role mapping.
* Includes: the same whole-node replace / explicit remove rules as board
  `based-on` (shared code in `crates/kiseki-kdl`); relative to the
  including file; cycles and depth > 16 refused; each include is a layer
  on the earlier ones, then the file's own removes and nodes.
* Value ranges (refused outside): `rotation-distance` 0.001..10000 mm,
  velocities and homing speeds up to 10000 mm/s, accelerations up to 1e7
  mm/s^2, currents up to 10 A, `retract` up to 1000 mm, positions within
  +-100000 mm, `full-steps-per-rotation` up to 100000. `run-current` must
  not exceed the TMC2209's full scale with the board's sense resistor
  (`0.325 V / (R + 0.02 Ohm) / sqrt 2`, 1.768 A for 0.11 Ohm). A Z homing
  `xy-position` must lie inside the X and Y limits.
* Errors of a device whose board or link does not resolve are reported
  once, not again for every stepper that refers to it.
* A board file with `simulated #true` (in `board { }`) describes no real
  hardware: the firmware build refuses it and the host refuses it on a
  real link (only `--sim` uses it).
* `probe-offset x= y=` (Z only, PROPOSED 2026-11-28): the switch probe's
  X/Y offset from the nozzle, for probing at a point (`z-tilt`). Homing
  `xy-position` stays the nozzle's position.
* Reserved for later format versions (refused as "not supported yet"):
  `macro`.

### One namespace per config (DECIDED by the user 2026-12-02, ksk-xnrj)

Every named top-level node of a printer config shares one namespace, so
a name alone says which object it is. After include/replace/remove
layering (a node of the same type and name in a later layer replaces the
earlier one and is one node; a `remove` frees the name), no two nodes may
share a name, whatever their types. A clash is refused at the later node,
naming both nodes with their file and line (`name `x` is used twice:
stepper "x" at p.kdl:15:1 and axis "x" here`).

The firmware view (`cargo build-fw`) reads only some node types, but it keeps
every other named node by name, so the same check refuses the same clashes there.

The inventory (`crates/kiseki-config/src/parse.rs` `NAMED_TYPES`):
`device`, `stepper`, `axis`, `heater`, `fan`, `temperature-sensor`,
`led`, `neopixel`, `i2c-bus`, `eddy-probe`. Not in it: the singleton
nodes (`machine`, `kinematics`, `extruder`, `probing`, `z-tilt`,
`bed-mesh`) and children (a kinematics role, a `homing` block). Macros
(design only, "Macros" below) would join it when they are built.
Board objects are not in the config's namespace: they live in the
board's (`docs/board-definition.md` "One namespace per board") and are
referenced as `<device>:<name>`.

A reference resolves by name alone and still checks the kind: a
reference that finds the name on another kind says what it found
(`kinematics role `x`: no stepper named `x` (`x` is an axis)`, `board
`btt-skr-mini-e3-v3.0` has no stepper `SPI1-BUS` (`SPI1-BUS` is a
spi-bus)`). Since axes are named by their letter, the example configs
name their steppers `stepper-x`, `stepper-y`, `stepper-z` (PROPOSED
convention); the Eddy USB bench config's probe is `eddy-probe "probe"`
(its device is `eddy`).

### Device ids, `previous-id` and the `firmware` node (ksk-i0s8)

The `id=` of a device's `link` is the id the device has. The host finds and checks
the device by it, and `cargo build-fw <config> --device <name>` bakes it into
the image as the device id (not for a `sim=#true` link; without `id=`
the image derives its id from the chip's unique ID). Renaming a board is
therefore changing `id=` and flashing the new image.

`previous-id="..."` (same form as `id=`, needs `id=`, not the same, not another
device's id) names the id the board had before a rename. It is never part of the
image and the host never connects to or uses a device found under it; when the device is
not found under `id=` but one under `previous-id=` is present (USB by id, CAN
discovery) or answers Identify with it, the host reports an error that this board has old
firmware and must be rebuilt and flashed for this device (text in
`docs/firmware-build-proposal.md`, "Slice 3 as built"). On a `path=` link the id is only
known from the Identify reply, so the host opens the port and sends Identify, and nothing
more, before refusing it. Two devices may not share a `previous-id`.

`firmware { ... }` holds the properties of the device's image that nothing else in
the config says (every key optional, each once; strict like the rest: an unknown key
is an error with a suggestion; the host ignores the node at run time). Syntax
(words, `#true`/`#false`, non-empty name lists) is checked on load; what depends on the
board (a pin free on the board, a stepper that exists, G0-only options) is checked
by `cargo build-fw` with the firmware build script's own functions, with the line of
the key. The other build options come from facts the config already has: the link,
`bootloader`, `flash-kib`, `heat-without-watchdog`, the CAN `bitrate=`, the
`eddy-probe`'s bus pins, and a `neopixel` on the
device (the bus's `speed-khz` and `internal-pull-ups` are not build options: the
device applies them at run time, user decision 2026-12-02) (see `docs/user/02-building-firmware.md`).

### Z tilt (PROPOSED, 2026-11-28, ksk-o3tw)

Levelling of a bed (or gantry) carried by three or more Z lead screws, each
on its own Z stepper: probe with the switch-type Z probe, fit the bed
plane, move each Z motor alone by the plane's height at its pivot, repeat
(procedure: [host-architecture.md](host-architecture.md), "Z tilt"). Code:
`crates/kiseki-config/src/ztilt.rs`.

```kdl
axis "z" {
    endstop "tool:Probe.1" trigger="low"   // the switch probe is the Z endstop
    probe-offset x=0 y=25          // probe minus nozzle, mm (required with z-tilt; 0 0 for Tap)
    homing { direction "min"; speed 8; xy-position 150 150; }
}
z-tilt {
    pivot "z-front-left" -5 25     // per Z stepper: X Y where its screw carries the bed
    pivot "z-rear" 150 330         //   (toolhead frame; may be outside the X/Y limits)
    pivot "z-front-right" 305 25
    point 30 5                     // NOZZLE X/Y of each probe point (probe at + offset)
    point 150 270
    point 270 5
    tolerance 0.01                 // done when the points' heights agree within this (default 0.01; >= the probing sample-tolerance)
    max-iterations 5               // correction rounds (1..20, default 5)
    max-correction 1               // per motor per round, mm (default 1)
    max-total-correction 2         // per motor over a run, mm (default 2)
    max-skew 2                     // Z motors' accumulated corrections may differ by this (default max-total-correction)
}
```

How each point is probed (travel speed, lift, descent speed, samples) is
the shared `probing` node (below, "Probing").

Rules: every Z stepper has exactly one `pivot`, and only Z steppers; at
least three Z motors (two-motor Z is refused for now); at least
max(3, Z motors) points; the pivots and the probe X/Y (point + offset) each
span a triangle of at least 100 mm² (else "on one line"); no point twice;
every point (nozzle) inside the X/Y limits; the Z endstop is a switch
input (not `stall=`, not `probe=`: the eddy probe is refused for now) and
Z homes toward `min` with an `xy-position`; `probe-offset` is required
(only on Z, only with such an endstop); `lift` (of `probing`) inside the Z limits and
at least the larger of `max-skew` and `max-total-correction` plus 1 mm
above the homing `position` (the 1 mm covers the plane's extrapolation to
probe points outside the pivot triangle; approximate), and `lift +
max-skew` at most `position-max`; `probe-speed` at most the homing speed
and the Z limit; `max-correction` at most `max-total-correction` and at
most `max-skew`; `tolerance` not 0 and at least `sample-tolerance` (a
point's samples agree within `sample-tolerance`, so its mean is known to
about half that and a level bed can read a spread of up to
`sample-tolerance`: a smaller tolerance might never be reached). The Z
motors may be on any devices (the probe's stop is relayed to them like a
homing stop). A probe descent goes at most to `position - max-correction
- 0.5` mm: a dead probe presses the bed into the nozzle by at most
`max-correction + 0.5` mm (a point that low would need more than
`max-correction` at a screw, refused anyway).

**Racking and headroom.** `max-skew` bounds how far apart the Z motors
can be driven by every run together since the motors were last released
(the corrections accumulate across runs; homing keeps them). A run whose
next round would take max - min of the accumulated corrections past it is
refused before moving; releasing the motors (M84, `disable`) resets the
count (the next run measures the bed afresh), and so does nothing else.
Each lead screw is then at most about `max-skew` above or below the
logical Z, so every Z screw needs `max-skew` of mechanical travel beyond
`position-min`..`position-max` at both ends; set `position-max` that much
below the true top. The config checks only `lift + max-skew <=
position-max` (the probing height); the mechanical travel is not known to
it.

The count is also unknown, and every run refused until the motors have
been released once, after a correction or undo that stopped part way (a
fault mid-move) and when the Z motors were already enabled when the host
enabled them (a host restart with the motors holding): their racking
cannot be known then. Releasing the motors resets the cap, so with an end
G-code that sends M84 the cap is per print, not per machine lifetime;
that is accepted (released screws can be turned by hand anyway). What
still bounds each print's levelling is `max-total-correction` per run and
the first round's `max-correction` refusal of a bed far off level;
repeated print and level cycles with a systematic error can still walk the
screws apart over many prints, so check the bed by hand now and then.

Config check: a first-round tilt of up to `max-correction` at every screw
must not put a probe point deeper below the homing point than `max-correction`
plus 0.5 mm (the descent floor), or a healthy probe would report "did not
trigger"; the config computes the worst case over the allowed tilts and
refuses it (home Z nearer the middle of the pivots or lower
`max-correction`).

### Probing (PROPOSED, 2026-11-28, ksk-lddy)

How the bed is measured at a point, for Z tilt and the bed mesh alike.
Code: `crates/kiseki-config/src/probing.rs`. Optional: without the node
the defaults apply. The probe's X/Y offset from the nozzle stays with the
probe: `probe-offset x= y=` on axis Z for a switch probe, `offset` in
`eddy-probe` for the eddy probe.

```kdl
probing {
    speed 100              // travel between points, mm/s (default 100)
    lift 5                 // Z for travel; switch: each descent starts here; eddy: the readings' height (default 5)
    probe-speed 5          // switch: descent speed (default 5; at most the Z homing speed and the Z limit)
    samples 1              // per point: descents (switch) or readings (eddy), 1..20 (default 1)
    sample-retract 2       // switch: lift between samples (default 2)
    sample-tolerance 0.01  // largest spread of one point's samples, mm (default 0.01)
    settle-ms 50           // eddy: wait after arriving before reading (default 50)
    dwell-ms 100           // eddy: length of one averaged reading (default 100)
}
```

Checked by the procedures that use it (Z tilt, bed mesh with a switch
probe): Z homes toward `min` with an `xy-position` and `probe-offset` is
given; `lift` inside the Z limits above the trigger `position`;
`probe-speed` at most the homing speed and the Z `max-velocity`.

### Live G-code offset (2026-12-03, ksk-d1rt)

Limits of `SET_GCODE_OFFSET` and the `gcode_offset.*` API
([gcode-offset-proposal.md](gcode-offset-proposal.md)). Code:
`crates/kiseki-config/src/gcode_offset.rs`.

```kdl
gcode-offset {
    max-change 0.5     // largest change of one command, per axis, mm (default 0.5; above 0, at most 1000)
}
```

No bound on the total offset (user decision); axis travel limits still
apply to every move.

### Bed mesh (PROPOSED, 2026-11-28, ksk-lddy)

A grid of bed heights measured with the Z probe and applied as Z
compensation during motion (procedure and maths:
[host-architecture.md](host-architecture.md), "Bed mesh"). Code:
`crates/kiseki-config/src/mesh.rs`.

```kdl
bed-mesh {
    min 30 30          // BED X/Y of the first corner (required): where the probe measures
    max 270 270        // the opposite corner (required)
    count 5 5          // points along X and Y, 2..20 each (default 5 5)
    max-range 1        // refuse a mesh with more than this between its high and low points, mm (default 1)
    fade-start 1       // full compensation at and below this logical Z (default 1)
    fade-end 10        // none at and above (default 10)
    tolerance 0.005    // long moves follow the mesh within this, mm (default 0.005, at most 0.1)
    below-min 1        // the Z motors may go this far below Z position-min over a low spot, mm (default max-range, 0..10)
}
```

Rules: `min` below `max` on both axes; every grid point reachable by the
probe: with the probe offset `(ox, oy)` (probe minus nozzle) the nozzle
goes to `point - offset`, so the reachable region is `X position-min +
ox .. position-max + ox`, the same for Y; the error states it. Z homes on
the probe (a switch probe as the Z endstop with `probe-offset`, or
`endstop eddy-probe=`) at an `xy-position` (the mesh is zero there).
`fade-end` above `fade-start`, at most `position-max`, and the fade span
at least twice `max-range` (motor Z then rises steadily with logical Z
through the fade). Switch probe: the `probing` checks above, and `lift` at
least `max-range + 1` mm above the trigger position (a high spot must not
reach the probe while travelling); a descent goes at most to `position -
max-range - 0.5`. Eddy probe: `lift` is the height of the readings, and
`lift - max-range >= 0.5` and `lift + max-range <=` the calibrated height
(`calibrate { height }`), so every reading of an acceptable mesh lies
inside the calibration.

When a measured mesh is applied: a mesh whose lowest point would take the
Z motors more than `below-min` below `position-min` (at the lowest logical
Z) is refused, nothing applied. Applying keeps the logical position (Z
moves at the last point by the mesh there times the fade, so M114 and a
following relative `G91 G1 Z..` see the same Z as before G29); clearing
(`BED_MESH_CLEAR`) keeps the motors still, so the logical Z changes by the
compensation where the toolhead stands (printed); it is refused where that
Z would be outside `position-min`..`position-max` (raise Z first). Clear at or above
`fade-end`, or home, before relative Z moves that must not see the step.

### Input shaping (DECIDED by the user 2026-11-30, ksk-flk6)

```kdl
axis "x" {
    ...
    input-shaper "mzv" frequency=40 damping=0.1
}
```

One optional child of `axis "x"` and `axis "y"` (refused on Z). The
argument is the type: `zv`, `mzv` or `zvd`
([host-architecture.md](host-architecture.md), "Input shaping and pressure
advance", for what they are). `frequency` (Hz, required, 5 to 500) is the
resonance of that axis, `damping` its damping ratio (0 to 0.5, default
0.1). Without the node the axis is not shaped. The axis is the toolhead
axis, whatever the kinematics: on CoreXY both belt motors get both axes'
shapers. There is no measurement tool yet: the frequency comes from a
ringing test print (hwtest 177). A top-level `input-shaper`
node is refused with a hint.

### Pressure advance (DECIDED by the user 2026-11-30, ksk-flk6)

```kdl
extruder {
    ...
    pressure-advance 0.04               // s (default 0: off)
    pressure-advance-smooth-time 0.04   // s (default 0.04)
}
```

`pressure-advance` (0 to 2 s) is the time by which the extruder leads:
mm of filament ahead per mm/s of filament speed. `pressure-advance-smooth-time`
(0.005 to 0.2 s) is the window over which the filament speed is averaged
for the advance term. Only filament fed during moves with X/Y/Z motion is
advanced; retractions and other extrude-only moves are not. While advance
is on, every move that turns the extruder is planned with room for the
advance term, so that `max-velocity`, `max-extrude-only-velocity`, both
accelerations and the step rate hold for any path (the advance is never
clipped): printing moves and retractions run somewhat below their
configured limits (with 0.05 s and the default smooth time on the Ender
example: 41.3 of 50 mm/s and 35.2 of 40 mm/s), lines thicker than
`nozzle-diameter²` in cross-section accelerate more slowly, and
`instantaneous-velocity` is divided by
`max(1, pressure-advance / pressure-advance-smooth-time)` and reduced
further into moves shorter than the smooth time
([host-architecture.md](host-architecture.md), "Limits: the proofs"). The
value comes from a calibration print (hwtest 178).

On a CoreXY printer with different shapers on X and Y, moves are also
kept within per-axis speeds whose sum is the belt motors' step limit; it
costs nothing unless `max-velocity` is above half of that limit.

Both can be changed at run time (`SET_INPUT_SHAPER`,
`SET_PRESSURE_ADVANCE`, `M900 K`) and are not written back to the file. A
pressure advance change applies to the moves queued after it without
stopping the toolhead when the run under way can take it, slowing the
toolhead at that point just enough to keep the extruder's speed step
within `instantaneous-velocity` (see
[host-architecture.md](host-architecture.md), "Settings"); a shaper change,
and an advance change the run cannot take, waits for queued motion to end
(a command that changes nothing does not wait).

### Heaters and fans (PROPOSED, 2026-11-27)

Design, safety argument and sensor sources: [thermal.md](thermal.md).

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "epcos-b57560g104f"   // or semitec-104nt-4-r025h42g / -h43g, pt1000,
                                      // ntc-100k-3950, "beta" r25=100000 beta=3950,
                                      // "steinhart-hart" a= b= c=,
                                      // "points" { point 25 100000; point 150 1655; point 250 227.8; }
    max-temp 285          // required: hard limit; the device shuts the heater down at it (OverTemp)
    max-target 270        // required: highest target the host accepts; strictly below max-temp
    min-temp 0            // colder reads as an open sensor (default 0)
    max-power 1.0         // duty cap 0..1 (default 1)
    pwm-period-ms 100     // time-proportioning period (default 100; SSR on mains: 1000)
    min-extrude-temp 170  // cold-extrusion minimum of an extruder using this heater (the extruder's own wins)
    control "bang-bang" { hysteresis 2; lead 5; }  // default; `lead`: predictive switch-off, s
                                                   // (default 5 s, beds 0; set it to the sensor lag)
    // control "model" { gain 600; time-constant 220; dead-time 2; fan-loss 0.5; fan "part"; response 11; ambient 22; }
    //   recommended for hotends; `ambient`: the ambient the model refers to (calibration prints it)
    runaway {             // all optional; defaults hotend / bed (max-temp <= 150 °C)
        heating-window 20     // s: host "not heating" (60 for a bed)
        heating-rise 2        // °C
        hold-band 15          // °C below a reached target ... (10 bed)
        hold-time 30          // s ... for this long: "temperature lost" (60 bed)
        stuck-rise 10         // °C rise with the heater off: "stuck on"
        stuck-grace 20        // s after switching off before that rule runs (60 bed)
        device-window 30      // s: device rule (default 1.5 x heating-window), 1..120 (device cap)
        device-rise 2         // °C, converted at the flattest point of the curve
        jump 20               // °C per 250 ms report, converted at the steepest point
        stuck-time 60         // s of a bit-identical reading while on (frozen ADC), 0.25..600, cannot be off
    }
}
fan "part" output="main:FAN0" { max-power 1.0; }
fan "hotend-fan" output="main:FAN1" { heater "hotend"; on-above 50; }   // heater-linked
fan "controller" output="main:FAN2" {                                   // motor-linked
    with-motors { steppers "stepper-x" "stepper-y"; duty 1.0; idle-duty 0; off-delay 30; }
}
temperature-sensor "bay" sensor="main:T2" { sensor-type "ntc-100k-3950"; min-temp -20; max-temp 150; }
fan "bay-fan" output="main:FAN1" {                                      // temperature-controlled
    cool "bay" { target 45; min-temp 35; min-duty 0.2; max-duty 1.0; hysteresis 2; kick 0; fault-duty 1.0; }
}
led "case" output="main:FAN3" { default 0; max-power 1.0; }             // LED strip on a switched output
```

Rules: `output` must be a board `heater` (fan: a board `fan`), `sensor` a
board `thermistor` **on the same device** (the device binds them; refused
otherwise); each MCU pin once; the pull-up is the board's, with its
`jumper` children applied from the device's jumper states (unstated:
warning, assumed not fitted); `max-temp` 30..500, at least 10 °C above
`min-temp`; `max-target` required, 0..500 and strictly below `max-temp`
(no built-in relation between the two; a missing one is refused with a
suggestion 10 °C below `max-temp`); a sensor/pull-up that cannot separate the two is refused;
warnings: resolution worse than 1 °C per ADC code at `max-temp` (12-bit
assumed; the device's own bits are used at bring-up), a beta-only model
above 150 °C. `control "model"` needs `gain`, `time-constant`,
`dead-time` (from `calibrate`); `response` defaults to
`max(time-constant / 20, 3 x dead-time)`; its `fan` must exist. A
heater-linked fan needs both `heater` and `on-above`; it runs at full
power while that heater is at or above the temperature (host rule; the
device enforces it too when the heater's sensor is on the fan's device).
A `with-motors` fan (names and defaults DECIDED by the user 2026-11-30; [thermal.md](thermal.md)
"Bound fans") runs at `duty` (default 1) while any of its `steppers`
(default: every stepper; unknown names refused) is enabled and for
`off-delay` seconds after (default 30, 0..3600), else at `idle-duty`
(default 0); all children optional (`with-motors` alone is valid). A fan
has at most one of `heater`, `with-motors` and `cool`; a bound fan cannot
be set by M106 and does not count in `M106 P<n>`.
A `temperature-sensor` (DECIDED by the user 2026-11-30) is a board `thermistor` read without a
heater: `sensor-type` required (as for a heater), `min-temp` (default -20,
-100..100) and `max-temp` (default 150, 30..500, at least 10 °C above)
bound the plausible readings (outside: a sensor-fault warning, never a
machine fault); its name may not be a heater's; each thermistor once. A
`cool "<sensor or heater>"` fan (DECIDED by the user 2026-11-30) keeps that reading at or below
`target` (required): off below `min-temp` (default `target - 10`),
`min-duty` (default 0.2) there rising linearly to `max-duty` (default 1)
at `target`, stopping again below `min-temp - hysteresis` (default 2,
0.1..50), `kick` seconds at full duty on each start (default 0, 0..10),
`fault-duty` (default 1) while the sensor has no reading, optional
`max-temp` (above `target`; a machine fault at or above it for 1 s;
default: none, it never stops the machine). Refused: `min-temp` not below
`target`, `min-duty` above `max-duty`, a band reaching outside the
sensor's `min-temp..max-temp`, an unknown sensor name. With `max-duty` or
the fan's `max-power` below 1 the device's full-speed backstop at
`target + 5 °C` is not armed (it ignores both caps and has no
hysteresis); the caps are hard. A sensor on another device than the fan
gets 2 s for its device's first report, and a reading not refreshed for 1
s counts as no reading. `max-temp`'s 1 s counts time with readings, at
most 0.5 s per reading.
An `led` (DECIDED by the user 2026-11-30; [thermal.md](thermal.md) "LEDs") is a single-colour
LED or strip on a board `fan` output of its own (the board's `led`
resources are the firmware's status LEDs and are refused): `default`
(0..1, default 0) is the brightness set when the host connects,
`max-power` (default 1) the duty at brightness 1. Set with `SET_LED`.
`max-power 0` is refused on `led`, `fan` and `heater` alike (DECIDED by the user 2026-11-30; it
used to drop the node without a message): remove the node to disable it.
A `fan` or `led` on a board output with index 4 or above (the Octopus's
FAN4 and FAN5) is refused at load: the protocol addresses four switched
outputs per device (bean ksk-jf0j).
A `neopixel` (DECIDED by the user 2026-11-30; [thermal.md](thermal.md) "Addressable LEDs") is an
addressable LED chain (WS2812B / SK6812) on a board `neopixel` pin that
has a `timer=`: `neopixel "<name>" output="<device>:<neopixel>" { count
<1..=1024>; color-order "GRB"|"RGB"|"GRBW"|"RGBW"; max-brightness
<(0,1]>; default <r> <g> <b> [<w>]; }` (`count` required; defaults GRB,
1, off). A white `default` value needs a W order; `max-brightness 0` is
refused like `max-power 0`; an `led` and a `neopixel` may not share a
name; one chain per board pin. At bring-up the device must report the
chain and a frame buffer of at least `count` x 3 (or 4) bytes (256 on
the G0: 85 RGB / 64 RGBW LEDs), else the machine does not start, naming
the LEDs that fit. Set with `SET_LED ... RED= GREEN= BLUE= [WHITE=]`.
The runaway numbers are checked at load against the device's own caps
(kiseki-proto `MAX_RUNAWAY_WINDOW_MS`, `MAX_STUCK_REPORTS`,
`MAX_JUMP_DIVISOR`: `jump` converted at the steepest point of the curve
must stay within a quarter of full scale), with a message naming the
rule. A device node may say `heat-without-watchdog #true` (see
[thermal.md](thermal.md)).

### Eddy-current probe (PROPOSED, 2026-11-27, ksk-g84e)

"Probe" is the general word: a switch probe (Klicky, Tap, an inductive switch) is
the Z `endstop "<device>:<input>"` plus `probe-offset`; the settings shared by
every kind are `probing`, `z-tilt` and `bed-mesh`. Everything specific to the
LDC1612 eddy-current probe is spelled `eddy-probe`: the top-level node below,
the `endstop eddy-probe="<name>"` property, the calibration file
`<config stem>.eddy-probe.kdl`, and the `eddy-probe` and `eddy-probe-calibrate`
commands of the standalone `kiseki-cli machine` (removed in slice 6 of
`docs/binaries-proposal.md`; today `kiseki-cli eddy status|start|accept|abort`). The old spellings (`probe "<name>"`,
`endstop probe=`) are refused with a message that names the new ones. Axis Z has
one endstop, so a printer that declares both kinds homes Z, meshes and tilts
with the kind that is its Z endstop; an `eddy-probe` node whose Z endstop is a
switch is still configured for its own commands. Choosing the mesh/tilt probe
independently is bean ksk-a23a.

Design, chip facts, latency budget and the user procedure:
[eddy-probe.md](eddy-probe.md). Code: `crates/kiseki-config/src/probe.rs`.

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {   // two pins (header pins / `@PB8`), or a board bus:
// i2c-bus "probe" from="main:I2C1" {                   // a board `i2c-bus` by name
    speed-khz 400             // bus clock: 400 (default) or 100; set by the device at run time
    internal-pull-ups #false  // the MCU's pull-ups on SCL/SDA (default #false); at run time
}
eddy-probe "eddy" bus="probe" {           // the printer bus above
    chip "ldc1612" address=0x2a channel=0   // required; address 0x2a or 0x2b, channel 0 or 1
    reference-clock "external" hz=12_000_000  // REQUIRED, no default: "external" needs hz= (2..40 MHz); "internal": 43.4 MHz nominal
    fin-divider 2           // 1..15 (default 2): f_IN = f_coil / FIN must stay below f_REF / 4
    fref-divider 1          // 1..1023 (default 1): f_REF = clock / FREF <= 35 MHz
    drive-current 15        // IDRIVE code 0..31 (default 15)
    sample-rate 250         // conversions/s, 10..2000 (RCOUNT = round((f_REF / rate - 4) / 16), 9..65535)
    settle-us 1000          // sensor settle time (default 1000)
    deglitch "10mhz"        // "1mhz", "3.3mhz", "10mhz" (default), "33mhz"
    trigger-samples 1       // consecutive samples past the threshold, 1..16 (default 1)
    offset x=0 y=0          // coil minus nozzle, mm (default 0 0)
    home-trigger-height 2   // mm, 1..10 (default 2): the device trigger's height
    safe-start-offset 1     // mm (default 1): homing lifts first below trigger + this
    home-max-approach 50    // mm, 1..1000, optional (default unset: the Z travel plus 2 x retract): a tighter bound on the approach with Z unhomed (PROPOSED)
    calibration-xy 117.5 117.5   // COIL X/Y of the calibration (default: Z homing xy-position; required without one)
    far-flags "amplitude-high"   // chip flags tolerated as "far" (default; `far-flags` alone: all fatal; only this one allowed)
    calibration "ender3-skr-mini-test-fixture.eddy-probe.kdl"   // default `<config stem>.eddy-probe.kdl`, next to the config
    calibrate { height 5; step 0.1; settle-ms 50; dwell-ms 100; speed 2; }  // defaults
}
axis "z" {
    endstop eddy-probe="eddy"    // instead of an endstop input
    homing { direction "min"; speed 5; retract 2; xy-position 117.5 117.5; }
}
```

**A probe the board declares** (board file `eddy-probe "<name>" bus=...`,
`docs/board-definition.md`; ksk-m73k): `eddy-probe "eddy"
from="<device>:<board probe>" { ... }` takes the board probe's bus and its
children (`chip`, `reference-clock`), and the bus's `speed-khz` and
`internal-pull-ups` from the board's `i2c-bus`. `from=` is exclusive with
`bus=` (the wiring is not overridable). Each child the printer node writes replaces the board's child
of that name whole (`reference-clock "external" hz=20_000_000` replaces the
board's `reference-clock`, no property merge); the other children are
added. A board child's error names the board file's line. A board probe no
printer config names is not compiled into a printer-config image and is
invisible to the machine.

```kdl
i2c-bus "ldc" from="eddy-usb:LDC-I2C" {   // the Eddy USB's bus (device "eddy-usb"): its settings overridden
    speed-khz 100                     // replaces the board's 400; internal-pull-ups stays the board's
}
eddy-probe "eddy" from="eddy-usb:LDC" {   // the Eddy USB's probe (configs/boards/btt-eddy-usb.board.kdl)
    drive-current 15
    offset x=0 y=20
}
```

**I2C buses** (`i2c-bus`, ksk-i5di; node and child names PROPOSED): a bus
the printer config names. Either two pins on one device, `scl=` and `sda=`
(any single-pin reference, like other raw-pin uses), or a board `i2c-bus`
by `from="<device>:<board i2c-bus>"` (its number among the board's
`i2c-bus` nodes goes to the device; the wiring is the board's and
`scl=`/`sda=` next to `from=` are refused). Children: `speed-khz` (100 or
400, default 400) and `internal-pull-ups` (`#true`/`#false`, default
`#false`); on a board bus each child the printer writes replaces the board
file's, a child it does not write keeps the board file's value, then the
default. At most one printer bus per board bus. The device applies both
at run time when the probe is configured (user decision 2026-12-02; the
image holds only the pins, the build hash none of the settings; before
any configuration it drives 400 kHz with its internal pull-ups off). The
old forms on the probe (`sensor=`, `scl=`/`sda=`, the children `i2c-khz`
and `i2c-internal-pull-ups`, also in a board file's probe) are refused
with the new one (PROPOSED: one way to say each thing).

Rules: one `eddy-probe`; it names its bus with `bus="<printer i2c-bus>"`
or takes its board probe's bus by `from=` (with the settings of a printer
`i2c-bus` that names that board bus, if one does); the bus pins are
claimed like every other pin use; one wire pair has one `i2c-bus` (a second node on the same pins, or on the pins of a board bus however written, is refused) and an `i2c-bus` no probe uses is accepted silently (user decision 2026-12-02); `kiseki-cli config` shows the clock and pull-ups in force; the firmware decides whether it can
drive the chosen bus (it refuses `Bus` at bring-up otherwise). The derived register values are checked at load (f_REF <= 35
MHz, RCOUNT range). `endstop eddy-probe=` only on Z, with `direction "min"` and
`xy-position` optional (user decision 2026-12-02: without it Z homes in
place, no X/Y move, refused unless X/Y are homed and the coil, toolhead
plus `offset`, lies inside the X/Y limits; `calibration-xy` is then
required; bed mesh, Z tilt and `probing` still need `xy-position`);
`position`, `second-speed` and `second-approach`
are refused (one approach; the probe's reading sets Z); the homing speed
must be at most `min(10, 0.25 x home-trigger-height / (L + (trigger-samples
- 1) x t_C))` mm/s with L the worst-case stop latency (8 ms on a 400 kHz
bus, about 10.1 ms at 100 kHz with a 10 µs bit, up to about 12 ms with slow rise; eddy-probe.md, "Latency budget");
the bus's `speed-khz` sets the latency bound (eddy-probe.md, "Firmware");
`home-trigger-height + safe-start-offset` must lie within
`calibrate { height }`; `home-max-approach`, when set, must be above
`home-trigger-height` (eddy-probe.md, "Approach bounds"); an external
`reference-clock` must be 2..40 MHz (SNOSCY9A p. 6). For probe homing `xy-position` and `calibration-xy`
are where the **coil** goes (the nozzle goes there minus `offset`); error
if the coil point or the nozzle point is outside the X/Y limits (fix round;
was a warning about the nozzle-based point). `reference-clock` is required.
`far-flags` names only `amplitude-high`; any other chip flag is an error
("stays fatal", eddy-probe.md, "Chip error flags").

**Calibration file** (generated by the calibration run, written
atomically; never hand-written, never committed: `/printers/*.eddy-probe.kdl`
is ignored): one `eddy-probe-calibration "<eddy-probe>" format-version=1` node with
`settings` (the chip settings it was made with), `frequency-range`,
`height-range`, `coefficients` (Chebyshev, degree 9), `rms`,
`max-residual` and the `points`. Loaded strictly with the config: a
missing file means "not calibrated" (Z homing refuses); a file made with
other chip settings (address, channel, clock, dividers, IDRIVE, RCOUNT) is
a warning and Z homing refuses until it is re-run; a damaged file is a load
error.

## Format

- KDL, with includes and conditional sections driven by values defined in
  the config.
- Includes use the same whole-node replace / explicit remove rules as board
  files.
- Expression language for config conditions and macros: OPEN, to be
  compared (small typed expression language, minijinja, Rhai, Lua, macros
  as host extensions) when macros are designed.
- No compatibility with Klipper `printer.cfg`.

## Ownership: user files vs overlays

- The host never rewrites user config files.
- Machine-written overlay files hold calibration results, runtime changes and
  front-end changes.
- Overlays win over user files. Each overlay entry records the base value it
  was made against.
- If the user later edits that base value: warn, and the user chooses either
  to delete the overlay entry or to update its recorded base.
- Every effective value carries provenance (which file / overlay set it).

## Configuring through the API

- Fully configurable through the front-end API starting from a blank config,
  including adding and removing sections.
- Rich schemas for every section; an explicit unconfigured state.
- Named sections (several instances of one kind).
- Transactional changes (apply all or nothing).
- Each setting is either live-changeable or requires reconfigure; schemas
  say which.
- Export of the effective config.

## Macros

- Both Python macros and Klipper-style G-code macros with Jinja-type
  templates.
- No Klipper macro compatibility.
- **Incremental evaluation with live state.** A macro is not rendered to text
  once at its start. It is evaluated command by command, and each command sees
  variable and printer state as it is at that moment, including changes made by
  earlier commands in the same macro. (Klipper expands the whole template
  against a snapshot taken when the macro starts; Kiseki does not.)
- **Queued versus instantaneous state** (decided 2026-11-25). Motion state
  (position, velocity, acceleration and the like) has two views:
  - *Queued* (the default): the state once everything queued before this
    command has run. For position, that is where the toolhead will be when
    this command executes.
  - *Instantaneous*: the state right now, while earlier motion may still be
    in progress. Available explicitly.

  Measured values such as temperatures and other sensor readings only have an
  instantaneous view. A macro that needs a reading taken after earlier motion
  has physically finished must wait for the queue to drain first.
  PROPOSED, not confirmed: the same split applies to any state that queued
  commands set (fan speed, heater target), not only to motion state.

## OPEN

- Exact KDL schema for printer config beyond format 1 (extruders, probes,
  macros); format 1 vocabulary itself (heaters and fans included) is PROPOSED.
- Conditionals in the config.
- Overlay file layout and naming.
- Expression language (undecided; see the list above).
