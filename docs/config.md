# Printer configuration and macros

Status: implemented: format-version 1 with devices, steppers, endstops,
kinematics, axes, homing and `include`/`remove` (`crates/bullet-config`,
"Format 1" below). DESIGN, NOT IMPLEMENTED: conditionals, overlays,
configuring through the API, macros, heaters/fans/extruders. Board definition files are separate:
[board-definition.md](board-definition.md), `crates/bullet-board`.

## Format 1 (implemented, PROPOSED vocabulary)

`bullet-cli --config FILE config` loads, checks and summarises a file.
Examples: `printers/ender3-skr-mini.kdl` (cartesian, SKR Mini E3 V3.0 on
USB), `printers/corexy-4z-ebb36.kdl` (CoreXY, four Z motors on a
simulator-only 7-port mainboard `printers/boards/bullet-sim-mainboard`,
Z sensor on an EBB36 on CAN). Units are mm, mm/s, mm/s^2, A unless the
property name says otherwise.

```kdl
format-version 1
include "common.kdl"                  // before any other node; repeatable
remove "stepper" "z3"                 // removes a node the includes define

device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" path="/dev/serial/by-id/..."   // serial (USB, UART) links
    // link "can" interface="can0" node-id=1  // CAN links
    // link "usb" sim=#true                   // simulated device
    jumper "X-DIAG" off
    bootloader "katapult" offset=0x2000        // optional overrides
    flash-kib 512
    host-loss-timeout 5                // seconds (1 to 86400) or "off"; default 5
}
kinematics "corexy" { max-velocity 300; max-accel 3000; }
stepper "x" motor="main:X" {
    rotation-distance 40              // required
    full-steps-per-rotation 200       // default 200
    microsteps 16                     // default 16, power of 2 up to 256
    invert-direction #false           // host-side direction
    run-current 0.8                   // required for a TMC2209 on UART
    hold-fraction 0.5                 // default 0.5
    max-current 1.2                   // motor rating: run-current must not exceed it
    driver-mode "stealthchop"         // or "spreadcycle"
    interpolate #true
    endstop "main:X-STOP" trigger="low" min-duration-us=100
}
axis "x" {
    position-min 0
    position-max 300
    max-velocity 300                  // default: the kinematics limit
    max-accel 3000
    homing {
        direction "max"               // which end the endstop is at
        position 300                  // axis position at the endstop (default: that end)
        speed 60
        second-speed 10               // default speed / 5
        retract 5                     // default 5
        accel 1000                    // default: the axis limit
        xy-position 150 150           // Z only: home Z there
    }
}
```

Rules (all PROPOSED unless noted):

* **Stepper names are axis names**: `x`, `y`, `z`, plus digits for more
  motors on the same axis (`z1`, `z2`, ...; dual-motor X as `x1`). For
  CoreXY, stepper `x` is motor A (moves `x + y`) and `y` motor B (`x -
  y`). Extruders (`e...`) are refused as "not supported yet".
* **The endstop is on the stepper named after the axis** (DECIDED form
  `endstop "main:X-STOP" trigger="low"` from the board-definition
  example); further motors of the axis (`z1`...) take none. Limits and
  homing are per `axis`. Homing needs an endstop; an endstop without
  homing is a warning.
* **Endstops must be board `input` resources** (the firmware numbers only
  those as trigger inputs); a header pin (`tool:Probe.1`) or raw pin is
  refused with that explanation (bean for header/raw-pin inputs).
* `link "usb" path=` replaces the board-definition example's `serial=`
  (USB serial number): the host does not enumerate USB devices; the
  `/dev/serial/by-id/` path contains the serial number.
* CAN `node-id=N` (0..=63): host sends on `0x100 + 2N`, device on
  `0x101 + 2N` (N = 0 is today's default pair; no CAN firmware yet).
* `host-loss-timeout` (per device, PROPOSED 2026-11-27): after this many
  seconds without a message from the host the device stops motion and
  releases every driver (user decision: release on host loss, configurable,
  can be off, default on). `"off"` = never release (an unbraked Z keeps
  holding when the host dies, but so does everything else). 1 s minimum
  (ordinary traffic gaps), 24 h maximum. Applied and verified at machine
  bring-up; the device boots with 5 s whatever the config says, so the
  setting is in force only while a host has set it since the last reset.
  Per motor (hold Z, release X/Y): not yet, bean blt-vpu7.
* Board files are looked up as `<id>.board.kdl` in the config's
  directory, its `boards/` subdirectory, then `--boards DIR` (the CLI adds
  `./boards`).
* Checked against the board: device, board, link and jumper names (with
  did-you-mean), stepper and input resources, each MCU pin used once, an
  endstop sharing its pin with a driver DIAG through a fitted jumper
  (error; jumper position unstated: warning), driver current only on a
  TMC2209 with UART and sense resistor, run-current required there and at
  most max-current, one motor per stepper, homing position inside the
  limits, homing speed within the axis limit, CoreXY needs `x` and `y`.
* Includes: the same whole-node replace / explicit remove rules as board
  `based-on` (shared code in `crates/bullet-kdl`); relative to the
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
* Reserved for later format versions (refused as "not supported yet"):
  `heater`, `fan`, `extruder`, `probe`, `macro`, `led`, `neopixel`,
  `temperature-sensor`, `input-shaper`, `pressure-advance`.

## Format

- KDL, with includes and conditional sections driven by values defined in
  the config.
- Includes use the same whole-node replace / explicit remove rules as board
  files.
- One expression language for config conditions and macros: minijinja.
  PROPOSED.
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
  against a snapshot taken when the macro starts; Bullet does not.)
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

- Exact KDL schema for printer config beyond format 1 (heaters, fans,
  extruders, probes, macros); format 1 vocabulary itself is PROPOSED.
- Conditionals in the config.
- Overlay file layout and naming.
- Expression language (minijinja PROPOSED).
