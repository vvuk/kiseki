# Printer configuration and macros

Printer config format 1 is implemented by `crates/kiseki-config`: devices,
steppers, kinematics, axes, endstops and homing, the extruder, heaters,
fans, sensors, LEDs, probing, Z tilt, bed mesh, input shaping, pressure
advance, the eddy-current probe, `gcode-macro` nodes ("Macros" below) and
`include`/`remove`. Conditionals, overlays and configuring through the API
are design only ("Design, not implemented" at the end). Board definition files are a
separate format: [board-definition.md](board-definition.md),
`crates/kiseki-board`.

## Format 1

`ks-printer check FILE` loads, checks and summarises a file. A program
given no `--config` finds the printer config in `$KISEKI_CONFIG`, then
`$XDG_CONFIG_HOME/kiseki/printer.kdl` (`docs/user/06-running-kiseki.md`,
"Which printer config").

Examples:

| file | printer |
|---|---|
| `configs/printers/ender3-skr-mini-eddy.kdl` | the Ender 3 that runs on hardware: SKR Mini E3 V3.0 and a BTT Eddy USB, both on USB |
| `configs/printers/ender3-skr-mini-test-fixture.kdl` | simulator test fixture: cartesian, SKR Mini E3 V3.0 on USB, eddy probe on the SKR's EXP1 |
| `configs/printers/trident-manta-ebb36.kdl` | the Voron Trident (a tool changer; one toolhead declared, at present toolhead 1): Manta M8P V2.0 (H723, CM5 on the board) on USB with TMC2209 socket modules, three Z motors, EBB36 toolhead on CAN with the Z probe, bed on HE0 through an SSR, X and Y homed sensorless; pins, currents and positions are the printer's. Its header lists what it needs that format 1 cannot express yet (the second toolhead, neopixels on the H723, ksk-zp13, while the EBB36's needs `neopixel "board"`; CAN through the Manta, ksk-no9u). Its Manta image builds (H723 thermistors on ADC1, ksk-eipv) and has never run |
| `configs/machines/deadender.kdl`, `configs/machines/bigfoot.kdl` | the owner's Ender 3 and Trident: each `include`s the representative config above and sets the values specific to that machine (device ids, probe offsets and Z homing position, eddy tuning, probing tolerances). Calibrations and tuning from hardware tests go here, so the tested configs stay fixed; only a load check reads them |
| `configs/sim/trident-manta-extras.kdl` | test fixture: `include`s the Trident config and adds outputs and sensors that are not on the real printer (bound fans, the `chamber` and `bay` sensors, a case light) for the simulator tests; `configs/sim/trident-chamber-heat.kdl` adds a third heater on top |
| `configs/sim/trident-eddy.kdl` | test fixture: the Trident config with an eddy probe (LDC1612 on the EBB36's I2C header, 20 mm behind the nozzle) as the Z endstop instead of its switch probe, `probing { scan-height 3 }` and a `z-tilt` sized for the reading window: Z tilt with the eddy probe on the simulator (not a hardware config) |
| `configs/sim/corexy-4z-ebb36.kdl` | CoreXY, four Z motors on a simulator-only 7-port mainboard (`configs/sim/kiseki-sim-mainboard`), Z probe on the EBB36's `Probe` header on CAN |
| `configs/sim/sovol-zero-sim.kdl` | simulator-only model of a fast CoreXY (1,200 mm/s, 40,000 mm/s^2, 152 mm bed; USB main board, CAN toolhead), for host-speed measurements |

Units are mm, mm/s, mm/s^2, A unless the property name says otherwise.

```kdl
format-version 1
include "common.kdl"                  // before any other node; repeatable
remove stepper "z3"                   // removes a node the includes define (at any depth)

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
    heat-without-watchdog #false       // accept an image built with heat-without-watchdog "1"
    firmware {                         // optional: the image `cargo fw` builds for this device
        watchdog #true                 // the independent watchdog (default: on in every image)
        tick-in-ram #true              // motion tick code in RAM (default: board file, then G0 on, H7 off)
        step-output "burst"            // "burst" | "precise-interrupt" (EXPERIMENTAL, STM32G0 only) | "precise-ring" (EXPERIMENTAL, STM32G0 and STM32H7, not run on hardware) | "precise-dma" (STM32H7 only; run on the Sovol Zero's H750 only)
        status-pin "PB9"               // status LED pin (optional: a board without `led` has no status LED; or to free SWD)
        spare-pins "IO.1" "EXP1.3"     // header pins as host toggle pins 0, 1, ...
        unused-motors "MOTOR7"         // steppers kept inert (besides those no stepper uses, always inert)
        hardware-pwm #true             // hardware PWM where a pwm-output names a timer channel (default); #false: all software
        log #true                      // defmt logging over RTT (default: off when the flash after the bootloader offset is 128 KiB or less, on above)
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
    retraction { length 0.8; speed 35; }   // G10/G11 ("Firmware retraction" below)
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

The vocabulary is PROPOSED unless a rule says it was decided.

### Devices and links

Devices are named by their **device id** (DECIDED 2026-11-26; the id is
the USB serial number and is returned by the stable identify, see
protocol.md "Identify: the stable part"). `ks-device devices [--can
can0]` lists the ids present (passive: it changes nothing on the bus).
* USB: `id="<id>"` finds `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`,
  or `-if01` for an image with a CAN bridge (bean blt-ftxm; both suffixes,
  `kiseki_link::owner::usb_id_of`); or `path=` (any serial path, also UART), optionally
  with `id=` to check. UART takes `path=`.
* CAN: `interface="can0" id="<id>"`, both required. Node ids are not
  user-facing: the host resets and assigns them by discovery at every
  start (protocol.md "CAN discovery"); it refuses when another host is
  active on the bus unless `--force-can-reset`. Two devices with the
  same `id=` are a config error. `node-id=` is refused with that
  explanation. No debug override is kept (the fixed node-0 pair stays
  available in `ks-device --can` / `ks-sim --tx-id` only).
* Whenever `id=` is given (always for CAN and USB-by-id), bring-up checks
  the identified device reports that id (`MachineError::IdMismatch`).
  A configured CAN id that discovery did not find, or found twice, is a
  bring-up error naming the device and listing the ids found; CAN devices
  not in the config are listed as notes and ignored.
* Simulated devices report `id=` if given, else the device name.

**`bridge "<board CAN link>" interface="<if>"`** (device node, at most one;
user decision 2026-12-08): the device's
image forwards the board's CAN link to the host as a gs_usb CAN interface
on the same USB device; the devices whose `link "can" interface=` is
`<if>` are reached through it. Rules (load errors, with file and line): the
device is on its USB link; the board has a CAN link of that name whose pins
are not the USB link's; `interface=` is a Linux interface name (1 to 15
characters, no `/`, `:` or white space); no two bridges name one interface;
no `bitrate=` (the OS sets the bridge's rate; the toolhead's `bitrate=` and
firmware must agree with it). `cargo fw` derives `can-bridge "<link>"`
(`can-bridge`, in the build hash) and refuses a board without
`hse-hz`; the firmware build script refuses a CAN link on FDCAN other than
FDCAN1 and pins shared with the USB link
(`kiseki_fw_support::chip::can_bridge_link`). The bridge firmware exists
for the STM32H723 (slice 2, ksk-dkgu) and the STM32H750 (the Sovol Zero,
ksk-px0s), neither run on hardware: a bridge on any other chip (an
STM32G0, F1 or the RP2040) is refused by
`cargo fw` (`plan` too), by every real bring-up and by
`ks-printer check` without `--sim`
(`firmware_options::refuse_unbuilt`), with the reason the firmware build
scripts give (one rule: `kiseki_board::build_target::can_bridge_refusal`);
the simulator takes it. Bring-up opens the
bridging device first, waits up to 5 s for the interface to exist and be
up, and checks in sysfs that its USB device has manufacturer `Kiseki` and
serial = the bridging device's id (`kiseki_machine::bridge`); a missing
interface names a failed bridging device (no answer, wrong id, an image
not built for the config, a boot-check lockout) as the cause.

**`max-clock-uncertainty-us`** (device node, whole microseconds 50 to
5000; default 350, user decision 2026-12-02): the largest uncertainty of
this device's clock model with which it may start a move or take part in
a triggered move (homing, probing). Above it the host re-syncs the clock
(3 times), then refuses the operation ("try again"); it never faults the
machine. Raise it for a device whose link gives a noisier clock exchange
(the BTT Eddy USB measured 190 to 390 µs on hardware, the SKR 75 µs);
the uncertainty enters the trigger reference of a homing move (350 µs
at 5 mm/s is 1.75 µm), not a probe homing's final Z, which comes from a
stationary reading.

**`merge-tolerance`** (device node, microsteps 0 to 1; default 0.25 for a
device on a CAN link (user decision 2026-11-27), 0.1 on USB/UART
(PROPOSED)): how far a merged segment of this device's motors may deviate
from the ideal trajectory (bounded, not accumulating). 0 keeps exact
merging only. As path deviation: Ender 3 example X/Y 80 µstep/mm: 1.25
µm, Z 400 µstep/mm: 0.25 µm, E 93 µstep/mm: 1.1 µm of filament; CoreXY
example belts 80 µstep/mm: 1.25 µm of belt each, Z 0.25 µm, E on the CAN
toolhead 561 µstep/mm at 0.25 µstep: 0.45 µm of filament.

`host-loss-timeout` (per device, PROPOSED 2026-11-27): after this many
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

Errors of a device whose board or link does not resolve are reported
once, not again for every stepper that refers to it.

A board file with `simulated #true` (in `board { }`) describes no real
hardware: the firmware build refuses it and the host refuses it on a
real link (only `--sim` uses it).

### Board and include search

User decision 2026-12-01.

**Boards.** `board="<id>"` is a bare board id, never a path (a `/`, `..`
or `.board.kdl` in it is an error); the id is the file stem of
`<id>.board.kdl`. The first match wins:

1. each `--board-dir DIR`, in the order given;
2. the config file's own directory;
3. `boards/` beside the config file;
4. `../boards/` from the config file's directory.

* The defaults are relative to the config file, never to the working
  directory. The config file's directory is that of the path as given: a
  config reached through a symbolic link is searched beside the link, not
  beside its target.
* A default directory that does not exist is skipped; a `--board-dir` or
  `--include-dir` given on the command line that is not a readable
  directory is an error.
* Boards are searched relative to the top config file, also for a device
  declared in an included file in another directory (use `--board-dir`).
* There is no other built-in directory: a config kept outside the
  repository needs `--board-dir <repo>/configs/boards`.
* The board hash does not depend on where the file was found.
* A board's `based-on "<id>"` is looked for beside that board file only, so
  a derived board and its base share a directory, and the firmware build
  script, which loads the resolved file, finds the same base as the host.
* A board that is not found lists the directories searched in order
  (missing ones marked) and suggests ids found there. `ks-printer
  check F` prints the file each board was loaded from and notes a
  board id that also exists further down the list (a `--board-dir` copy
  shadowing the stock board; a note, not an error).
* The examples in `configs/printers/` find boards through `../boards`;
  those in `configs/sim/` find the simulator-only boards in their own
  directory and real ones through `../boards`.
* A real-hardware config can still name a simulator-only board: its
  `simulated #true` mark is what counts. The host refuses to open real
  links for it ("use it only with the simulator") and the firmware tool
  refuses to build it.

**Includes.** `include "<file>"` is a full file name, looked for relative
to the file that contains it, then in each `--include-dir DIR` in the order
given; absolute paths are refused.

Cycles and a depth above 16 are refused.

**Layering** (user decisions 2026-12-14; the same rule as a board's
`based-on`, shared code in `crates/kiseki-kdl` module `merge`). Each file
is read and checked alone (KDL syntax, `format-version`, `include`), then
the files' node trees are merged, then the merged document is parsed and
checked once. So an including file gives only the values it changes:

```kdl
include "../printers/trident-manta-ebb36.kdl"
device "main" { link "usb" id="trident-manta"; }   // only the link
axis "z" {
    homing { position -0.25; }                     // only the homing position
    remove probe-offset                            // a child taken out
}
remove stepper "z3"
```

* Order. The includes come first, in order (each with its own includes
  before it), then the file's nodes in file order. A definition merges
  into the result so far, a `remove` removes from it.
* Merge. A node with the identity of one already there merges into it:
  properties key by key, children recursively, new children appended. At
  the top level the identity is the type and, for the named types (list
  below), the name; `kinematics`, `extruder`, `probing`, `machine`,
  `z-tilt`, `bed-mesh` and the other unnamed nodes by type alone.
* Arguments. A node's arguments beyond its name may be left out
  (`kinematics { max-velocity 400 }` keeps `"corexy"`); given, they
  replace. A changed kind merges like anything else: the values of the
  old kind stay (stale kinematics roles, a `control "model"` over
  `control "bang-bang" { hysteresis 1 }` keeping `hysteresis`) and are
  then ordinary errors, with a note naming the change; write `remove
  control` (or `remove kinematics`) before the new one to start afresh.
* A property cannot be removed on its own: remove the node and write it
  again. Optional properties of a merged node stay when not written again
  (`eddy-probe "probe" from=`, a heater's `output=`, a device's
  `board=`): a probe on other wiring is `remove eddy-probe "probe"`
  followed by the new node.
* Leaf children. A child written without a block (`endstop ...
  trigger= pull=`, `input-shaper "mzv" frequency=`, `link`, `driver`,
  `xy-position`, `spare-pins`) is one value: the layer's replaces the
  earlier one whole (a `pull=` not written again is gone). A child with a
  block (`homing {}`, `retraction {}`, `firmware {}`, `calibrate {}`,
  `runaway {}`) merges recursively.
* Keyed children are identified by their first argument as well: a
  device's `jumper`, a `stepper-mirror`'s `stepper`, a `z-tilt` `pivot`,
  a macro's `param`, a `resonance-test`'s `accel`. A plugin's options are
  children by name.
* List children replace as a set: a `z-tilt`'s `point`s and a
  `sensor-type "points"` curve's `point`s. A layer that writes one
  writes them all.
* `remove <type> [<name>]`, at the top level or inside a block
  (`axis "z" { remove probe-offset }`, `device "main" { remove jumper
  "M1-DIAG" }`, `remove stepper-mirror`). The type may be bare or quoted;
  the name is given for a named or keyed node and left out otherwise (a
  mismatch is an error); for a list it removes the whole set. Removing
  something that is not there at that point is an error.
* `remove heater "bed"` then `heater "bed" {...}` defines the node anew
  (nothing of the included one stays). A `remove` after the same file's
  own definition removes it with a warning (to disable a node for a
  while); after the same file changed an included node, the warning says
  those changes are lost. The same node twice in one file is an error
  unless a `remove` comes between. An empty block (`stepper-mirror {}`,
  its lines commented out) merges like any node: it changes nothing.
* Diagnostics name the file and line each value was written at, also
  those of the checks made after the parse (a `run-current` above
  `max-current`, a `max-target` not below `max-temp`, a homing speed
  above the axis limit): of two values compared, the one written last.
  A value missing because a `remove` took it out is reported at the
  `remove`. A relative path (a macro's `gcode file=`, a plugin's `path=`)
  is relative to the file that wrote it; the eddy probe's `calibration`
  file is the exception: it lives next to the top config.
* Warnings of the layering (a `remove` of the file's own node) are shown
  by `ks-printer check` and the daemon; `cargo fw` does not print them.

### Kinematics and steppers

**Steppers have free names** (user decision 2026-11-26, bean ksk-icy8).
The `kinematics` node maps roles to steppers: cartesian `x`, `y`, `z`;
CoreXY `a`, `b`, `z`. Each role takes one or more stepper names (several
motors in parallel: `z "z-left" "z-right"`, dual X `x "x1" "x2"`); every
role of the kinematics is required, every stepper must be mapped exactly
once. Errors: unknown stepper (with did-you-mean), a stepper mapped twice,
a missing role (with a suggestion), a role the kinematics does not have
(CoreXY has no `x` role), a stepper that drives no role. (Designed, not
built: a role of several steppers becomes a motor group, with new
errors and a `group=#false` opt-out:
[motor-groups-proposal.md](proposals/motor-groups-proposal.md).)

**CoreXY sign convention**: with motor travel in mm of belt, `a = x + y`
and `b = x - y`. In words: moving the head toward +X turns both A and B
forward by the same amount; moving toward +Y turns A forward and B
backward; running A alone moves the head diagonally toward +X+Y, B
alone toward +X-Y. "Forward" is the motor's positive direction after
`invert-direction`. A machine built as the mirror image swaps the two
names, or inverts one motor (check with a short jog after homing).

**Stepper `max-accel`** (optional, mm/s^2 of the motor's own travel):
limits every move by that motor's share; on CoreXY a belt moves up to √2
times the toolhead on a diagonal, which the per-axis limits do not see.

**Cornering**: `square-corner-velocity` is the speed of a 90° corner at
the toolhead `max-accel`; the planner derives a junction deviation from
it ([motion.md](motion.md), "Cornering model"). 0 stops at every corner.

**Checked against the board:**

* device, board, link and jumper names (with did-you-mean);
* stepper and input resources, one motor per stepper, each MCU pin used
  once;
* an endstop sharing its pin with a driver DIAG through a fitted jumper
  (error; jumper position unstated: warning);
* driver current only on a TMC2209 with UART and sense resistor;
  `run-current` required there and at most `max-current`;
* the kinematics role mapping, a homing position inside the limits and a
  homing speed within the axis limit.

**Driver sockets.** A stepper `driver "<module>"` is allowed only on a
board socket. Kinds:

* `tmc2209`: `sense-ohm=` required, 0.01..=1.0 ohm (the range of
  stepper-module sense resistors); `address=` 0..=3, default 0.
* `tmc5160`: `sense-ohm=` required (as above); no `address=` (its chip
  select picks it). Only on a socket whose board entry names an SPI bus
  (`driver "socket" { comm-pin ...; spi-bus ... }`: the Octopus and the
  Manta M8P sockets); the socket's line is then its SPI chip select.
  `run-current` at most the chip's full scale, 0.325 V / sense-ohm /
  sqrt 2 (3.06 A with 0.075 ohm). Sensorless homing (`endstop stall=`) and
  the homing `current=` are refused on a TMC5160 stepper (not built).
  Its SPI bus must be declared (`spi-bus`, "SPI buses" below) and named:
  `driver "tmc5160" sense-ohm=0.075 bus="drivers"`; otherwise the config
  is refused, naming the `spi-bus` to declare. Declaring the first
  `spi-bus` on a device changes its build hash: it needs a new image
  (bring-up says so). [tmc5160.md](tmc5160.md).
* `plain`: no register interface (A4988, DRV8825, any module in STEP/DIR
  mode); no properties.

A soldered TMC5160 (board `driver "tmc5160" { spi-bus cs= }`) takes the same
stepper keys as a soldered TMC2209 (`run-current` required, `max-current`,
`hold-fraction`, `driver-mode`, `interpolate`); its sense resistor comes from
the board file. It names its declared SPI bus with `driver bus="<spi-bus>"`
(a `driver` node without a kind: the board says which chip it is).

A soldered TMC2209 on its own line (board `driver "tmc2209" { comm-pin
"PA6" address=3; sense-ohm 0.150 }`: the Sovol Zero main board's Z) is
configured like one on a `uart-bus`: no `driver` line in the printer
config (address and sense resistor are the board's; a module line there
is an error), `run-current` required, the same other keys. The image's
driver table holds it with the board's address (gated from boot);
bring-up sets it up over its line; the line's pin is claimed.

A `tmc2209` module on a socket with a `comm-pin` is configured over that
line. The module is a build fact: `cargo fw` puts it in the image's
driver table (`socket-modules` below), so its motor is
gated from boot, and bring-up sets it up and verifies it like a soldered
TMC2209 (a config whose modules differ from the image's is refused by the
build-hash check: rebuild the image). `run-current` is
required, `max-current`, `hold-fraction`, `driver-mode` and `interpolate`
apply, and the comm pin is claimed. A module that does not answer fails
bring-up, naming the socket and what to check (UART jumpers, motor supply,
kind, address).

Every other socket (no module named, `plain`, or no comm line) refuses
those keys rather than ignoring them, and gives a load-time warning that
its current is set by the module's VREF potentiometer and is not controlled
or checked by Kiseki (shown with the other config warnings by
`ks-printer check ...` and at bring-up).

### Axes, endstops and homing

**Endstops belong to the axis**, not to a motor (on CoreXY the X endstop
is not "on" motor A): `axis "x" { endstop ... }`. An `endstop` inside a
`stepper` is refused with that hint. Per-motor settings (mechanics,
driver) stay on `stepper`; limits, homing and the trigger input on
`axis`. One endstop per axis; several Z motors home together on it and
stop on the same motion tick. Room is left, not built, for per-motor Z
endstops (one input per Z stepper). Sensorless homing: see
`endstop stall=` below. Homing needs an endstop; an endstop without
homing is a warning.

**Trigger inputs** (user decision 2026-11-26, bean blt-hrs4): any free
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

**Pull** (user decision 2026-11-26): `pull="up"|"down"|"none"` on the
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

**Single approach** (user decision 2026-11-26, bean ksk-wvv1):
`second-approach #false` in `homing` leaves out the retract and slow
second approach; the fast approach's trigger tick is the reference,
followed by the final retract (pre-check and back-off as before). Default
`#true`. `second-speed` together with `#false` is an error. The whole
homing plan is still validated before any motion.

**Sensorless homing** (PROPOSED 2026-11-27, beans blt-mupm, ksk-mted):
`endstop stall="<stepper>" threshold=N` instead of a switch input homes
the axis on that stepper's TMC2209 StallGuard4 DIAG output. The input is
the board input on the stepper's `diag` pin (board file). A DIAG jumper on
the way must be stated fitted (`jumper "MOTOR0-DIAG" on`; `off` or
unstated is an error naming the jumper), and the config summary repeats
that it must be fitted. `threshold` is SGTHRS, 1..=255, higher = more
sensitive, required, tuned on the machine (hardware test 138);
`STALLGUARD_TUNE AXIS=<axis>` reads SG_RESULT during a move at the homing
speed and suggests one ([tmc2209.md](tmc2209.md) "Tuning the threshold").

The stop covers every motor of the axis (CoreXY: A and B; either motor's
DIAG sees an X or a Y stall). Drivers in `driver-mode "spreadcycle"` switch
to StealthChop for the homing move and back. Details:
[tmc2209.md](tmc2209.md) "Sensorless homing".

`current=A` (optional, bean ksk-9dz8): RMS run current, in amps, of
**every motor of the axis** for the homing (CoreXY: A and B, since both
drive the move and both hit the end), restored to each motor's
`run-current` afterwards; the hold current follows at the same
`hold-fraction`. Without it the axis homes at the run current. The motor
current changes the StallGuard reading (TMC2209 datasheet Rev. 1.09, 11.4,
p. 59), so `threshold` is only valid at the current it was tuned at: tune
it with `current=` set, and change neither afterwards. It sits on the
`endstop stall=` line because it belongs to the threshold; a switch
endstop takes none (unknown property). Validated like `run-current`:
above 0 (and at most 10), at most each axis motor's `max-current` and the
TMC2209's limit for its sense resistor, and every motor of the axis needs
a TMC2209 on UART. It may not be above any axis motor's `run-current`:
StallGuard needs no more current to see the stall, and a higher current
only makes the axis hit its end harder (equal is accepted).

A Z axis may home sensorlessly like X and Y, with a DIAG stepper in
either `driver-mode` and with or without `current=` (bean ksk-cibe; the
user lifted the refusals on 2026-12-06). With `xy-position` it homes
there (X and Y homed first), as with a switch. The homing changes the
chopper and the current with
every motor kept enabled (ksk-k5sd; [tmc2209.md](tmc2209.md) "Changing the
drive of an enabled motor"), so the bed or gantry stays held. One rare
failure path remains, handled as any driver fault (user decision
2026-12-07): a register write
of that change that is lost or fails after the first write leaves the
driver between two settings, so that one motor is released at once and
the machine faults (every motor is then released after
`faulted-release-timeout`, as on any fault). On a Z axis that drops when
unpowered, the bed or gantry can fall in that case.

Errors:

* no such stepper (did-you-mean), or a stepper that does not move the
  axis;
* no TMC2209 on UART, or a board that does not route that DIAG (e.g. the
  EBB36);
* one stepper as the stall stepper of two axes;
* both `stall=` and another endstop on the axis, or no `homing`;
* `second-speed` or `second-approach #true` (there is one approach);
* a homing speed too low: StallGuard is enabled at
  `STALL_ENABLE_FRACTION` = 0.5 x the homing speed, which must be at least
  0.5 rev/s of the motor (`STALL_MIN_RPS`), so the homing speed is at
  least 1 rev/s (40 mm/s on 40 mm pulleys);
* an acceleration distance of the homing move (`speed^2 / (2 accel)`) not
  below `2 x retract` (the early-stall back-off).
* `current=` not above 0, above an axis motor's `run-current`,
  `max-current` or its TMC2209's limit, or with a motor of the axis that
  has no TMC2209 on UART.

```kdl
device "main" board="btt-octopus-v1.1-h723" { link "usb" id="..."; jumper "MOTOR0-DIAG" on; }
axis "x" {
    position-min 0; position-max 300
    endstop stall="belt-a" threshold=80 current=0.4   // VERIFY: tune on the machine
    homing { direction "max"; speed 50; retract 5; }
}
```

`probe-offset x= y=` (Z only, PROPOSED 2026-11-28): the switch probe's
X/Y offset from the nozzle, for probing at a point (`z-tilt`). Homing
`xy-position` stays the nozzle's position.

### The `machine` node

**`machine` node** (optional, at most once): `faulted-release-timeout`
(bean ksk-5w78; user decision 2026-11-26: default 600 s = 10 minutes):
after the machine has been Faulted that long, every driver on every
reachable device is released; `recover` before that cancels it; `status`
shows the pending release; `"off"` keeps the drivers enabled until the
user acts. `realtime-priority` (bean ksk-56x5, default `#true`): the
relay threads ask for `SCHED_FIFO` and fall back silently without the
privilege; `#false` or `ks-printer serve --no-rt` turns it off; the simulator
never asks (granting the privilege: [development.md](development.md)).

### Extruder

**Extruder** (PROPOSED vocabulary): the extruder's stepper is role `e`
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
M109 first); a move that feeds filament is also refused when the heater's
target was turned down below `min-extrude-temp` (`M104 S0`,
`TURN_OFF_HEATERS`, a fault) and none is queued again (set a target with
M109; `docs/thermal.md`, "Cold extrusion at queue time"); without a heater it is refused; `allow-cold-extrusion #true`
bypasses (only with the filament unloaded); a simulated printer without
the extruder's heater allows it. A named heater that is not configured
is an error.

### G-code behaviour

**Queued vs instantaneous thermal state** (G-code): heater targets and
fan speeds are queued state: M104/M140/M106/M107 take effect at their
point of the print (print time), not when the reader passes them;
M109/M190 flush the queue (M400), set the target and wait; temperature
readings (M105, the cold-extrusion guard) are instantaneous.

**Unknown G-code commands** (user decision 2026-11-27): the default
policy (`harmless`, library and CLI) skips, with one note per name, only
commands that can never affect motion, temperature or safety: `M73`
(progress), `M117`, `M118` (display/host text), `M300` (beep), `M75`,
`M77` (print timer), `M31` (print time), `M115` (firmware info), `M110`
(line number), `SET_PRINT_STATS_INFO`. The object labels
`EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START`, `EXCLUDE_OBJECT_END` were
on this list until they became built-in commands (exclude object, user
decision 2026-12-06). Any other
unknown command stops the job. Never on the list, until implemented:
`M104`, `M109`, `M140`, `M190`, `M106`, `M107`, `M201`-`M205`, `G2`/`G3`,
`M600`, `M486` (object cancel), `T<n>`. `G10` and `G11` are implemented
(firmware retraction, below): the bare forms only; `G10` or `G11` with any
word (`G10 P1 L2 X0`, `G10 S1`) is a parse error under every policy, so it
never retracts by accident. Being known commands, they are not skipped by
`warn` or `ignore=G10,G11` (a behaviour change: they were before); without
a `retraction` block the job stops at the first one. CLI `--unknown
error` (every unknown is an error), `ignore=M...` (adds names), `warn`
(skips everything: UNSAFE on a real printer, for slicer files on the
simulator).

### Value ranges

Value ranges (refused outside): `rotation-distance` 0.001..10000 mm,
velocities and homing speeds up to 10000 mm/s, accelerations up to 1e7
mm/s^2, currents up to 10 A, `retract` up to 1000 mm, `retraction`
values as listed under "Firmware retraction", positions within
+-100000 mm, `full-steps-per-rotation` up to 100000. `run-current` must
not exceed the TMC2209's full scale with the board's sense resistor
(`0.325 V / (R + 0.02 Ohm) / sqrt 2`, 1.768 A for 0.11 Ohm). A Z homing
`xy-position` must lie inside the X and Y limits.

`gcode-macro "NAME" [restore-modes=#false] [visible=#false] [group="..."] { description; param ...; gcode }`:
an extended G-code macro ("Macros" below).

### One namespace per config

Decided by the user 2026-12-02 (ksk-xnrj).

A name is not empty and contains no `.`, `:`, `@`, `"` or control
character: the reference syntax uses the first three, and a name becomes
part of an API object id (`heaters.bed`) and of a macro name
(`printer.heaters.bed.temp`; `docs/proposals/api-object-model-proposal.md` section
3.1). Anything else is refused at load.

Every named top-level node of a printer config shares one namespace, so
a name alone says which object it is. After layering (a node of the same
type and name in a later layer merges into the earlier one and is one
node; a `remove` frees the name), no two nodes may
share a name, whatever their types. A clash is refused at the later node,
naming both nodes with their file and line (`name `x` is used twice:
stepper "x" at p.kdl:15:1 and axis "x" here`).

The firmware view (`cargo fw`) reads only some node types, but it keeps
every other named node by name, so the same check refuses the same clashes there.

The inventory (`crates/kiseki-config/src/parse.rs` `NAMED_TYPES`):
`device`, `stepper`, `axis`, `heater`, `fan`, `temperature-sensor`,
`led`, `neopixel`, `i2c-bus`, `spi-bus`, `eddy-probe`, `gcode-macro`. Not in it: the
singleton nodes (`machine`, `kinematics`, `extruder`, `probing`, `z-tilt`,
`bed-mesh`) and children (a kinematics role, a `homing` block).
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

### Device ids, `previous-id` and the `firmware` node

Bean ksk-i0s8.

The `id=` of a device's `link` is the id the device has. The host finds and checks
the device by it, and `cargo fw build --config <config> --device <name>` bakes it into
the image as the device id (not for a `sim=#true` link; without `id=`
the image derives its id from the chip's unique ID). Renaming a board is
therefore changing `id=` and flashing the new image.

`previous-id="..."` (same form as `id=`, needs `id=`, not the same, not another
device's id) names the id the board had before a rename. It is never part of the
image and the host never connects to or uses a device found under it; when the device is
not found under `id=` but one under `previous-id=` is present (USB by id, CAN
discovery) or answers Identify with it, the host reports an error that this board has old
firmware and must be rebuilt and flashed for this device On a `path=` link the id is only
known from the Identify reply, so the host opens the port and sends Identify, and nothing
more, before refusing it. Two devices may not share a `previous-id`.

**Chip-suffixed ids** (bean ksk-mxnz, user decision 2026-12-05). Identical
boards (a toolchanger's toolheads) can run one image:

```kdl
device "tool0" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"
}
```

`id-suffix="chip"` (the only value) says that `id=` is `<prefix>-xxxx`, where
`xxxx` is the board's chip suffix: the first four hex digits of its Katapult
CAN UUID as Katapult prints it (UUID `1c5d71fffcd7` gives `1c5d`; in Kiseki's
terms bytes 0 and 1 of `uid_hash`, low byte first, `docs/protocol.md`
"uid_hash"). The image is built with the prefix and the suffix flag only
(`device-id "trident-ebb36"`, `device-id-suffix "chip"`), so every device with
the same prefix, board and other options gets the same image and the same
build hash (the steppers count among the options: a motor no stepper uses is
left unused and the socket modules are built in, so two toolheads share an
image only when their configs use the same motors with the same modules); each board appends its own suffix at start (USB serial number and
identify alike). The host finds and checks the full id, as for any `id=`.
Rules, each an error on load with the line: `id=` is required, it must end in
`-` and four lowercase hex digits, the prefix is a valid id of at most 15
characters (so the full id fits 20). `previous-id=` works as usual (a board
moving from a plain id to a chip-suffixed one). Board mode takes the same
link node (`--config-node 'link "can" interface="can0" id="trident-ebb36-7572"
id-suffix="chip"'`).

The suffix is known before the first flash: Katapult's UUID of the board
(what Katapult's query lists, the value `--katapult-uuid` takes), or, for a
board already running Kiseki, `ks-device --can can0 --id <id> identify`
(`Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d)`). A board reports
`<prefix>-none` with a chip-suffixed image when its chip id tells it from no
other chip: no id at all (`uid_hash` 0; only the simulator), or an id of all
0x00 or all 0xFF bytes (an erased or unreadable id; an RP2040 whose flash
unique id cannot be read keeps zeros). Factory STM32 UIDs are never like that.
`-none` is not hex, so it never matches a config, and the board shows up under
that name (`kiseki_proto::identity::uid_hash_is_informative`).
Two boards whose chips give the same suffix (about 1 in 65536 per pair) answer
with one full id: bring-up refuses both with a message that names the
collision; build one with another prefix or a plain id.

`firmware { ... }` holds the properties of the device's image that nothing else in
the config says (every key optional, each once; strict like the rest: an unknown key
is an error with a suggestion; the host ignores the node at run time). Syntax
(words, `#true`/`#false`, non-empty name lists) is checked on load; what depends on the
board (a pin free on the board, a stepper that exists, G0-only options) is checked
by `cargo fw` with the firmware build script's own functions, with the line of
the key. The other build options come from facts the config already has: the link,
`bootloader`, `flash-kib`, `heat-without-watchdog`, the CAN `bitrate=`, the
`eddy-probe`'s bus pins, and a `neopixel` on the
device (the bus's `speed-khz` and `internal-pull-ups` are not build options: the
device applies them at run time, user decision 2026-12-02) (see `docs/user/04-building-firmware.md`).
Every option is in the image's build hash; the link kind, `bootloader`
(its offset) and `flash-kib` are also in the hash's must-match word
, so changing one
of them needs `--allow-link-change` or `--force-firmware-change` when the
board is flashed, while any other option change is a note there and a
refusal at startup until the board is reflashed. A `flash-kib` or a
bootloader offset that is not in the word's tables shares one "other" code
with every such value, so a change between two of them is only a note at
flash time (still a refusal at startup). On an RP2040 device a bootloader
offset is refused: its image starts at the beginning of flash.

**Steppers and the image** (driver table slice 1; user decisions
2026-12-08). Two build options come from the steppers:

* `unused-motors`: every board stepper (motor 0 to 7) that no config stepper
  uses is left unused in the image (an inert slot: ENABLE held inactive,
  never stepped, reported unavailable), together with the `firmware` node's
  own `unused-motors`, in board order. A device without steppers has all its
  motors unused (its image has no step path; `step-output "precise-interrupt"`, `"precise-ring"` and
  `"precise-dma"` are refused there). Board mode (`cargo fw build --board <board>`) adds none: a
  bench image keeps every motor, and `ks-device` can drive a motor only
  in such an image (or one whose config uses it). `unused-motors` naming a
  motor a stepper uses is an error at that line (both `ks-printer check`
  and `cargo fw`). A motor past the eighth (index 8 and up; the device
  reports availability in an 8-bit mask) that no stepper uses is refused by
  `cargo fw` and the host's expected-hash derivation: give it a stepper
  or build a board-mode image (no repo board has more than 8 motors).
* `socket-modules`: the register-bus module of every socket a stepper
  configures (`driver "tmc2209"` on a socket with a `comm-pin`, `driver
  "tmc5160"` on a socket with a `comm-pin` and an `spi-bus`), as
  `<socket>=<kind>[@<address>]` in board motor order (`M1=tmc2209,M3=tmc5160,M5=tmc2209@1`;
  address 0 is not written). `plain` modules and sockets without a module
  are not listed. The image's per-motor driver table is built from the board
  file and this list; `cargo fw` refuses what the table cannot hold
  (a TMC5160 module whose socket's SPI bus the device does not declare, a
  line on a chip other than the STM32H7), with the source of the option.
* `comm-pin-idle`: the state of the comm pin of a socket no module uses
  (no module on its stepper, a `plain` one, or no stepper at all), from
  boot for the life of the image; see below.
  Every entry's motor is gated from boot until bring-up has configured
  it; there is no run-time attach (slice 3).

Both are in the build hash, so a config whose modules or used motors change
needs a new image (the host's build-hash check says so at bring-up).
`socket-modules` is never written in a printer config's `firmware` node
(an error naming the stepper `driver` line instead); board mode, which has
no steppers, names the modules there:

```sh
cargo fw build --board btt-manta-m8p-v2.0 \
    --config-node 'firmware { socket-modules "M1=tmc2209" "M5=tmc2209@1" }'
```

Each board-mode entry is checked as a config's module: the name is a board
socket with a `comm-pin`, a `tmc5160` needs the socket's `spi-bus` (and the
bus declared, `--config-node 'spi-bus "drivers" from="main:MOT-SPI"'`), a
TMC2209 address is 0 to 3, each socket once.

**Idle comm pins** (`comm-pin-idle`, driver table slice 2b; user decision
2026-12-08). A socket's comm pin (`comm-pin` in the board file: its UART
line or its SPI module's chip select) with no module is an input with the
MCU's pull-up from boot. `firmware { comm-pin-idle "M2=low" "M6=float" }`
(printer config and board mode alike) sets another state per socket, by
its board stepper name:

| value | pin from boot |
|---|---|
| `pull-up` (default) | input, MCU pull-up |
| `pull-down` | input, MCU pull-down |
| `float` | input, no pull |
| `untouched` | never configured by the image: whatever state reset or the bootloader left (analog at reset on most pins; the debug pins have other reset states) |
| `low`, `high` | push-pull output at that level |

Each socket once, only a socket with a `comm-pin` and no module (an unused
motor's included; a soldered driver's line is not a socket and stays
pulled up). Entries naming a socket that a stepper's `driver` or
`socket-modules` gives a module, an unknown name or state, a duplicate, and
a comm pin another part of the config claims are errors at the key's line
(`ks-printer check` and `cargo fw` give the same text; the
duplicate check of the name list reads `"M2=low,M3=high"` in one string as
one entry, so give one string per socket). `cargo fw` adds the checks
that need the image: on a socket whose SPI bus is the one the image opens
(`spi-bus`, whether named by the board bus or by the same wires given as
pins; an accelerometer's bus counts), `low` and `pull-down` are refused (a
fitted SPI module would see its chip select asserted and answer every
datagram on the bus), and `float` and `untouched` give a warning (a
module's chip select has no pull of its own). The warning is printed by the
build of the image (`cargo fw build`), not by `cargo fw plan`
or `ks-printer check`. The option is in the build hash in board motor
order with `pull-up` entries left out, so writing the default changes
nothing.

**Boards with a pull-up on the comm line.** A board file can declare a
resistor on the MCU side of a socket's line (`comm-pin "PC13"
pull-up-ohm=470`; the Manta M8P: 470 ohm to 3.3 V on every socket, behind a
level shifter with another 806 ohm to 5 V on the module side). Such a
resistor overpowers the MCU's 25 to 55 kOhm pull-down, so `pull-down`,
`float` and `untouched` all read high, and driving the line low sinks about
13 mA through it for the life of the image (the Manta's M1 line is a
backup-domain pin specified only to 3 mA). So on such a board `low` and
`pull-down` are refused, in `ks-printer check` and `cargo fw`,
with an error naming the resistor and the board file, and only `pull-up`
and `high` have an effect (the others are accepted and read high).

**A module that is fitted but not configured.** The idle state reaches
whatever sits in the socket. A TMC2209 left in a socket whose stepper says
`plain` or has no stepper has its line on PDN_UART: `low` turns its
standstill current reduction on, `high` and `pull-up` leave it off (no
contention: the chip never transmits unless addressed). A fitted SPI module
on a socket whose bus the image does not open is selected by `low` and
drives its SDO onto the board's MISO wire.

### Z tilt### Z tilt

Vocabulary PROPOSED 2026-11-28 (ksk-o3tw).

Levelling of a bed (or gantry) carried by three or more Z lead screws, each
on its own Z stepper: probe with the Z probe (a switch-type probe, or the
eddy probe, below), fit the bed plane, move each Z motor alone by the plane's height at its pivot, repeat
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
    coarse #true                   // coarse steps for a need over max-correction (default #true)
}
```

How each point is probed (travel speed, `lift` or `scan-height`, descent
speed, samples) is the shared `probing` node (below, "Probing").

Rules:

* **Pivots.** Every Z stepper has exactly one `pivot`, and only Z steppers
  have one. At least three Z motors (two-motor Z is refused for now). The
  Z motors may be on any devices: the probe's stop is relayed to them like
  a homing stop.
* **Pivot coordinates matter with the eddy probe.** The re-homing after
  corrections starts from a predicted bed shift at the homing point, which
  uses the pivots. A pivot error costs up to `max-total-correction x sum
  |delta w_i|` of the 0.5 mm approach floor if the coil then fails (for
  example 0.1 mm with pivots 10 mm off, T 2, homing at the middle; 0.2 mm
  with the real Trident's T 4; more at a homing point outside the pivot
  triangle).
  Measure the pivot coordinates to within a few mm, for example by
  moving the coil to each screw with the eddy probe. A bed that flexes
  is not covered; a rigid non-flat bed is.
* **Points.** At least max(3, Z motors) points, none twice, every point
  (nozzle) inside the X/Y limits. The pivots and the probe X/Y (point +
  offset) each span a triangle of at least 100 mm² (else "on one line").
* **Probe.** The Z endstop is a switch input (not `stall=`) or the eddy
  probe (`eddy-probe=`, "With the eddy probe" below). Z homes toward `min`
  with an `xy-position`. With a switch input `probe-offset` is required
  (only on Z, only with such an endstop).
* **`lift`** (of `probing`, switch probe) is inside the Z limits and at least the larger
  of `max-skew` and `max-total-correction` plus 1 mm above the homing
  `position`; the 1 mm covers the plane's extrapolation to probe points
  outside the pivot triangle (approximate). `lift + max-skew` is at most
  `position-max`.
* **`probe-speed`** is at most the homing speed and the Z limit.
* **`max-correction`** is at most `max-total-correction` and at most
  `max-skew`.
* **`tolerance`** is not 0 and at least `sample-tolerance`. A point's
  samples agree within `sample-tolerance`, so its mean is known to about
  half that and a level bed can read a spread of up to `sample-tolerance`:
  a smaller tolerance might never be reached.
* **Descent floor** (switch probe). A probe descent goes at most to
  `position - max-correction - 0.5` mm: a dead probe presses the bed into
  the nozzle by at most `max-correction + 0.5` mm (a point that low would
  need more than `max-correction` at a screw, refused anyway).

**Coarse steps** (built on the simulator). A bed whose fitted plane needs more than
`max-correction` at a screw, but whose whole need stays within
`max-total-correction` and `max-skew`, is levelled in coarse steps of at
most `max-correction` (the plane's own direction, scaled), at most
`ceil(max-total-correction / max-correction) + 1` of them, each with the
nozzle parked over the pivots' centre and followed by a pass checked
against what the declared pivots predict; then Z is homed again and the
normal rounds run. `coarse #false` turns them off: the run then refuses
as without coarse steps (per stepper `max-correction` first, then
`max-total-correction`, then `max-skew`, in the same words, "level it by
hand first"), and a `max-correction` refusal before anything moved also
names the turn by hand at each screw.
They are also off, with the reason in the config's description, when the
nozzle cannot reach the pivots' centre (outside the X/Y limits). No other
setting: everything derives from the caps, the pivots, the points and the
probing height. With three pivots the largest need at one screw within
`max-skew` is two thirds of `max-skew` (the corrections sum to zero).

Config check (both probes, a note, not an error): a bed within the caps
can lie up to `D_cap` from the homing point's bed at a probe point
(`ZTiltConfig::cap_depth`, fresh motors). Where that exceeds what one pass
reads (eddy: `scan-height` minus the guard height on the near side, the
calibration's top minus `scan-height` on the far side; switch:
`max-correction + 0.5`, the descent floor), the config's description says
so: such a bed is refused at run time (level it by hand). No repo config
has the note (the Trident's `D_cap` is 1.70 mm with the real limits, 0.85
with the eddy fixture's).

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
still bounds each print's levelling is `max-total-correction` per run
(coarse steps included) and, with `coarse #false`, the first round's
`max-correction` refusal of a bed far off level;
repeated print and level cycles with a systematic error can still walk the
screws apart over many prints, so check the bed by hand now and then.

Config check (switch probe): a first-round tilt of up to `max-correction`
at every screw must not put a probe point deeper below the homing point
than `max-correction` plus 0.5 mm (the descent floor), or a healthy probe
would report "did not trigger"; the config computes the worst case over
the allowed tilts and refuses it (home Z nearer the middle of the pivots or
lower `max-correction`).

**With the eddy probe** (bed probing slice b, ksk-61mc; rules PROPOSED).
The probe measures
with stationary readings at `probing { scan-height }`, so there is no
descent and no descent floor; instead:

```kdl
axis "z" {
    endstop eddy-probe="probe"
    homing { direction "min"; speed 5; retract 3; xy-position 150 100; }   // COIL X/Y
}
eddy-probe "probe" bus="probe-bus" { ...; offset x=0 y=20; calibrate { height 5; } }
probing { scan-height 3; samples 2; sample-tolerance 0.01; }
z-tilt { ...; point 10 40; ...; max-correction 1; max-total-correction 2; max-skew 2; }
```

* The probe X/Y of a point is point + the eddy probe's `offset` (the coil
  centre); there is no `probe-offset`. Every coil point must lie inside
  the X/Y limits too (the only bed geometry known; a coil off the bed
  reads far and is refused, but not over a clip or an edge).
* Z homes toward `min` on the eddy probe at an `xy-position` (required:
  the heights are relative to the bed there, and Z is homed there again
  after the corrections). Homing in place is refused for Z tilt.
* **Clearance:** `scan-height + max-skew` at most `position-max`. With
  the travel guard on (the default; "Eddy travel guard" under "Probing")
  and the racking covered by it, the travels need no more: a bed that
  comes close during a travel is a guard stop, not a crash (the
  correction move is not a travel: next bullet). The racking is covered
  when `guard-slope` is at least the slope the largest racking (`max-skew`,
  or `max-total-correction` if larger) gives the bed over the pivots: that
  racking divided by the pivots' narrowest width (for three pivots the
  triangle's smallest altitude), the same slope everywhere on the bed,
  inside or outside the pivot triangle. Otherwise (the guard off, or
  `guard-slope` below that slope) `scan-height` must also be at least the
  larger of `max-skew` and `max-total-correction` plus 1 mm above Z 0
  (the bed at the homing point), as for the switch probe's `lift` with Z
  0 for the trigger position; the message then names the `guard-slope`
  that would cover the racking and the racking `guard-slope` covers.
  Simulated eddy Trident: 2 mm over 355.5 mm is 0.56 %, inside the
  default 2.5 %, so `scan-height` may go down to what the reading window
  and the guard rule allow (1.94, set by its bed mesh; eddy travel guard
  slice 3).
* **The correction move** (every eddy config, the guard on or off): while
  the Z motors move together (one move, one profile) the toolhead stays
  parked at `scan-height` over a probe point, and the travel guard does
  not watch it. Every
  correction leaves the bed level at its height over the pivots' centre
  (the corrections sum to zero), which lies further from the homing
  point's the further the homing point is from that centre. So
  `scan-height` must be at least `H + 1` mm, `H` the highest the bed can
  stand under the parked nozzle for a first-round tilt of up to
  `max-correction` at every screw: at that level, or under the nozzle at
  a probe point or at the homing point before the correction
  (`max-total-correction` and `max-skew` do not change it). The same
  level widens `D` of the reading window and the guard rule (next
  bullet) when it is the larger, so the rounds after a correction read and
  travel inside them. Simulated eddy Trident: `H` 0.69 mm at a probe point
  (the homing point is next to the pivots' centre), `scan-height` at least
  1.70; with the real Trident's limits 1.39, at least 2.40. A homing point
  in a bed corner far from close-set pivots can need much more; the
  message names the `scan-height` (and the calibration it needs), the
  `max-correction` that fits, and what to move: the homing point toward
  the pivots' centre where the peak is the level after a correction, the
  probe point toward the homing point where the peak is at that point.
  Each value it names loads on its own: the `scan-height` is also what
  the reading window, the guard rule and (where it applies) the travel
  clearance need, the `max-correction` also keeps the window and the guard
  rule at the current `scan-height`. The bound relies on the motors
  moving together: moved one at a time, the bed outside the pivots'
  triangle could pass above both its start and its end. The bound takes the pivots as declared
  (bean ksk-yieg).
* **Reading window:** `scan-height - D >= 0.5` and `scan-height + D <= calibrate {
  height }`, with `D` the worst case of the descent-floor check above (how
  far a probe point's bed can lie from the homing point's for a first-round
  tilt of up to `max-correction` at every screw, measured from the coil's
  homing point; the bound is symmetric). Every reading of such a bed then
  lies inside the calibration; a bed beyond it is refused at run time
  ("level it by hand first"). The message gives `D` and the `scan-height`
  range that fits, or the calibration height needed when none does. The
  simulated eddy Trident has `D` 0.69 mm (scan-height 3 in 0.5..5).
* The eddy reading window of `probe-at` and the mesh ("Eddy reading
  window" below) applies as well. Without a `bed-mesh` its `D` is
  `max-correction`, which can be larger than Z tilt's own `D` (then it
  sets the calibration height); with a mesh it is `max-range`.
* **The real Trident's limits** (`max-correction 2`, `max-total-correction
  4`, `max-skew 4`) with an eddy coil (numbers for the fixture's geometry,
  coil 20 mm behind the nozzle, homing at X150 Y100): their racking, 4 mm
  over 355.5 mm, is 1.13 %, inside the guard's default 2.5 %, so with the
  guard on no clearance applies: Z tilt's `D` is 1.39 mm and the
  `probe-at` window without a `bed-mesh` has `D` = `max-correction` 2, so
  `scan-height 3` with the 5 mm calibration fits both (the guard heights,
  0.81 and 0.68 mm, stay below 1.36 and 0.75). With `guard-height "off"`
  the clearance needs `scan-height >= 5`, and then `calibrate { height }`
  at least 6.39 mm, 7 mm without a `bed-mesh` (6 with a mesh of
  `max-range 1`): lower the limits (`1.5 / 3 / 3`: scan-height 4) or
  calibrate the coil higher (whether a real coil reads usefully that far
  is a hardware question: in the simulator's model the sensitivity at
  6.4 mm is about a fifth of that at 3 mm).
* **Re-homing after the corrections:** Z stays homed and its reference is
  shifted by the bed shift the corrections predict under the coil's homing
  point (the plane through the pivots' applied corrections there); the
  homing's approach floor (`home-trigger-height - 1.5 mm`, at least 0.3 mm)
  then bounds it, a failing coil included. If it fails Z is left unhomed
  and the message lists the corrections that stay applied.

### Probing

Vocabulary PROPOSED 2026-11-28 (ksk-lddy).

How the bed is measured at a point, for Z tilt and the bed mesh alike.
Code: `crates/kiseki-config/src/probing.rs`. Optional: without the node
the defaults apply. The probe's X/Y offset from the nozzle stays with the
probe: `probe-offset x= y=` on axis Z for a switch probe, `offset` in
`eddy-probe` for the eddy probe.

```kdl
probing {
    speed 100              // travel between points, mm/s (default 100)
    lift 5                 // switch probe: Z for travel, each descent starts here (default 5)
    // scan-height 3       // eddy probe instead: the coil's Z for travel and for the readings (default 3)
    probe-speed 5          // switch: descent speed (default 5; at most the Z homing speed and the Z limit)
    samples 1              // per point: descents (switch) or readings (eddy), 1..20 (default 1)
    sample-retract 2       // switch: lift between samples (default 2)
    sample-tolerance 0.01  // largest spread of one point's samples, mm (default 0.01)
    settle-ms 50           // eddy: wait after arriving before reading (default 50)
    dwell-ms 100           // eddy: length of one averaged reading (default 100)
    guard-height 1         // eddy: travel guard distance, mm, or "off" (default per procedure)
    guard-slope 2.5        // eddy: bed slope the travel guard covers, % (default 2.5)
}
```

**`lift` or `scan-height`** (user decision 2026-12-06, bean ksk-yrhe):
the one Z of travel between points, named after what it means for the
probe that is the Z endstop.

* `lift`: a switch probe (or no probe). The Z the probe travels at and
  starts each descent from. Default 5.
* `scan-height`: the eddy probe as the Z endstop (`endstop eddy-probe=`).
  The coil's Z (in the frame Z homing set: Z 0 is the bed under the coil
  at the homing point) for travel between points and for the stationary
  readings; nothing lifts or descends. Default 3: inside the reading
  window of the default calibration (`calibrate { height 5 }`) for the
  default depth of 1 mm (1.5..4), and the smallest height that keeps Z
  tilt's travel clearance with the default `max-total-correction` 2 (which
  applies only with the travel guard off or not covering the racking:
  "Z tilt" above).
* Both in one `probing` node is an error. `lift` with an eddy Z endstop
  is an error (use `scan-height`), `scan-height` without one is an error
  (use `lift`). A message about the default `scan-height` says that it
  is the default.

Checked by the procedures that use it (Z tilt, bed mesh with a switch
probe): Z homes toward `min` with an `xy-position` and `probe-offset` is
given; `lift` inside the Z limits above the trigger `position`;
`probe-speed` at most the homing speed and the Z `max-velocity`.

**Eddy reading window.** With the eddy probe as the Z endstop the readings
at `scan-height` must stay inside the calibration for a bed up to `D` mm
higher or lower than at the homing point: `scan-height - D >= 0.5` and
`scan-height + D <= calibrate { height }`. The lower bound is also the
clearance of X/Y travel, which happens at `scan-height`. Each procedure
has its own `D`, the same at config load and when it runs (before any
motion):

* the bed mesh: its `max-range` (checked at load, below);
* Z tilt: its own `D` for the geometry (checked at load, "Z tilt" above);
* `probe-at`: the bed mesh's `max-range`, else Z tilt's `max-correction`,
  else 1 mm. Not checked at load: `probe-at` refuses a `scan-height`
  outside its window when it runs, before any motion.

**Eddy travel guard** (`guard-height`, `guard-slope`;
slices 1
and 2; PROPOSED names and default). With the eddy probe as the Z endstop
the coil watches the low travels: the X/Y travel to each point, the Z
descent to `scan-height` before it, and eddy Z homing's move to the Z
`xy-position` (which is also Z tilt's travel back to the homing point).
A travel stops, and the command is refused, when the bed under the coil
comes within the **guard height** of the nozzle's level. Per move the
guard height is the larger of two figures:

* the **distance**, `guard-height` mm; default `min(1.0, (scan-height -
  D) / 2)` with the procedure's own `D` (the eddy probe's homing move
  uses the `probe-at` `D`);
* what the **slope** `guard-slope` (percent, default 2.5) needs, so the
  nozzle stays off a bed tilted by up to that slope in any direction: the
  bed under the nozzle can be `slope x |offset|` closer than under the
  coil whichever way the toolhead moves. For an X/Y move `slope x
  (|offset| + v x 0.011) + 0.1` mm, `|offset|` the distance from nozzle to
  coil (the eddy probe's `offset`), `v` the move's speed (the probing
  `speed` for a bed measurement's travel, the kinematics' `max-velocity`
  for eddy Z homing's move); for the Z descent `slope x |offset| + v_z x
  0.011 + 0.1`, `v_z` the speed Z moves down at: the Z homing `speed`,
  else Z's `max-velocity` (an eddy Z endstop always has a `homing` block,
  so in practice its `speed`). The same in every direction
  ("The slope rule and coverage").
  Ender 3 with the Eddy USB (41.2 mm, 50 mm/s): 1.145 mm on every X/Y
  move, 1.186 on the descent.

**False stops.** The guard height also sets how much a bed may rise
between two points before a travel stops although every point would be
accepted. The closest a measurement accepts the bed under the coil is
`scan-height - D`; the guard stops at `g`; the difference, `scan-height -
D - g` (at least 0.25 mm, the rule above), is the margin. A bed accepted
right at the edge of the window (`D` above the homing point) with a bump,
clip or raised screw head more than the margin higher somewhere on the
way to the next point stops the travel there. Such a stop names a bed
about `scan-height - g` higher than at the homing point, more than `D`,
at a coil X/Y between two points. The Ender 3 with the Eddy USB
(`scan-height 2.5`, `D` 1): the X/Y travels stop at 1.145 mm, 0.355 mm
below the closest accepted reading of 1.5 mm (the descent at 1.186 mm,
0.314 mm). What to change: level the bed by hand so it is not near the
edge of the window (the usual cause); remove the raised part; raise
`scan-height` (every 0.1 mm adds 0.1 mm of margin, within the
calibration); or lower `guard-slope`, which lowers `g` where the slope
decides it, at the cost of less cover; `guard-height "off"` only for
flush metal that reads as raised.

Setting one replaces only its own default. The guard height must stay at
or below `scan-height - D - 0.25` (else it would stop over a bed the
procedure accepts), for `guard-height` and for the slope's need of every
guarded move (the X/Y travel, eddy Z homing's move, the descent, each at
its own speed). A config
that breaks it is refused, with the `scan-height` that would cover the
slope (or the `calibrate { height }` it would need) and the most slope
the given `scan-height` covers. Checked at load for Z tilt and the bed
mesh, and for `probe-at` when neither is configured; at run time before
any motion as the reading window. Errors: `guard-height` not in (0, 10]
and not `"off"`, `guard-slope` not in (0, 20], `guard-slope` with
`"off"`, `guard-slope` when the coil is at the nozzle (`offset 0 0`:
use `guard-height`), either with a switch Z endstop.

`guard-height "off"` turns the guard off: every one of these travels is
a plain move again, and **nothing then protects the nozzle from a bed
that is out by more than the travel clearance**: a screw turned by hand,
a bed knocked after homing, raised metal under the coil. Use it only for
a bed whose clips, screws or magnets stop the travels falsely.

So a printer whose `scan-height` fits Z tilt's window loads and levels even
if `probe-at` would refuse it, and the hint a load error gives names
heights that procedure accepts. The travel guard's rule is checked the
same way, so `probe-at` can likewise load and be refused at run time
when its depth (the mesh's `max-range`, else Z tilt's `max-correction`)
differs from the depth the procedures were checked with. Separately, `scan-height` is at most
`position-max`, checked at load for every eddy Z endstop. With the default
calibration and `D` 1, `scan-height` lies in 1.5..4 (e.g. `probing {
scan-height 2.5 }`).

### Live G-code offset

Added 2026-12-03 (ksk-d1rt).

Limits of `SET_GCODE_OFFSET` and the `gcode_offset.*` API. Code:
`crates/kiseki-config/src/gcode_offset.rs`.

```kdl
gcode-offset {
    max-change 0.5     // largest change of one command, per axis, mm (default 0.5; above 0, at most 1000)
}
```

No bound on the total offset (user decision); axis travel limits still
apply to every move.

### Exclude object

Added 2026-12-06 (ksk-iro8).

How a skipped object of a print file is left.
Code: `crates/kiseki-config/src/exclude_object.rs`; the G-code layer reads
it from the machine's config (`Interpreter`, `objects.rs`).

```kdl
exclude-object {
    retraction-correction #true    // default #true; #false turns the filament replay off
}
```

With `#true` (also with the node or the child absent) the rejoin after a
skipped stretch replays the change in the file's retraction depth as one
E-only move. With `#false` the part of it that comes from lines inside the excluded
object's markers (up to its `EXCLUDE_OBJECT_END`, or the `START` of
another object) is not queued, at the rejoin, at the park before `G28` of
every axis, before an arc, at the end of the file and before `M18`/`M84`.
Retraction changes made after the end marker (the E-only or Z-only lines
that join the open stretch up to the next X/Y move) and between two
excluded objects still replay. Everything else
is unchanged: the file's G-code E in both E modes and `G92` (the next
real move's E delta is right), X/Y/Z tracking, the Z rise and the folded
travel, and the firmware retraction (`G10`/`G11`) reconciliation. That
last one is modal state like a position, not a correction: a `G10` or
`G11` that ran inside the stretch is made real at the rejoin (with its hop
and its E), so a later `G11` in the file still does what the file means.
Strict KDL: an unknown child, a value that is not `#true`/`#false`, a
repeated child or a repeated node is a load error.

### Bed mesh

Vocabulary PROPOSED 2026-11-28 (ksk-lddy).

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

Rules:

* **Grid.** `min` is below `max` on both axes. Every grid point must be
  reachable by the probe: with the probe offset `(ox, oy)` (probe minus
  nozzle) the nozzle goes to `point - offset`, so the reachable region is
  `X position-min + ox .. position-max + ox`, and the same for Y; the
  error states it.
* **Z homing.** Z homes on the probe (a switch probe as the Z endstop with
  `probe-offset`, or `endstop eddy-probe=`) at an `xy-position`; the mesh
  is zero there.
* **Fade.** `fade-end` is above `fade-start` and at most `position-max`,
  and the fade span is at least twice `max-range` (motor Z then rises
  steadily with logical Z through the fade).
* **Switch probe.** The `probing` checks above, and `lift` at least
  `max-range + 1` mm above the trigger position (a high spot must not
  reach the probe while travelling). A descent goes at most to `position -
  max-range - 0.5`.
* **Eddy probe.** `scan-height` is the height of the readings;
  `scan-height - max-range >= 0.5` and `scan-height + max-range <=` the calibrated height (`calibrate {
  height }`), so every reading of an acceptable mesh lies inside the
  calibration.

`min`, `max` and `count` also set the point spacing for a run that
measures only part of the region (`BED_MESH_CALIBRATE MESH_MIN= MESH_MAX=`
or `ADAPTIVE=1`): its grid lies inside this region at exactly this
spacing, so the checks above cover it too (host-architecture.md, "Region
of a run").

When a measured mesh is applied: a mesh whose lowest point would take the
Z motors more than `below-min` below `position-min` (at the lowest logical
Z) is refused, nothing applied. Applying keeps the logical position (Z
moves at the last point by the mesh there times the fade, so M114 and a
following relative `G91 G1 Z..` see the same Z as before G29); clearing
(`BED_MESH_CLEAR`) keeps the motors still, so the logical Z changes by the
compensation where the toolhead stands (printed); it is refused where that
Z would be outside `position-min`..`position-max` (raise Z first). Clear at or above
`fade-end`, or home, before relative Z moves that must not see the step.

### Accelerometer and resonance test

Read by the resonance measurement (`resonance.check`, `resonance.measure`;
simulator only, [user/06-running-kiseki.md](user/06-running-kiseki.md#measuring-resonances)).
The firmware reads the sensor since slice 5 (never run on hardware). The accelerometer names the declared `spi-bus` it
is on (`bus=`, required; user decision 2026-12-08): the board bus the
sensor's board resource names, by `from=` (the sensor is read with
hardware SPI, so the pin form is refused), on the same device, and not the
bus of the board's SPI drivers (one SPI bus per device; bean ksk-lcxp).
That declaration is the device's `spi-bus` build option (`spi-bus`,
"SPI buses" below). The `accelerometer` node itself gives the build option
`accelerometer` (`accelerometer`, the board resource's name and
nothing about the bus): only with it does the image contain the
accelerometer task (user decision 2026-12-08). A declared bus without the node is opened
and nothing reads it. STM32G0 and STM32F103 devices only (the F103 build
accepts SPI2 only, the Sovol Zero toolhead's LIS2DW12: the firmware build
refuses another bus, the host check does not look at which): an `accelerometer` on an STM32H7
or RP2040 device is refused by `cargo fw` and by the host's image
check ("the accelerometer is read by the STM32G0 and STM32F103 firmware
only so far"). An image built without it answers a request
for the sensor with "this firmware image has no accelerometer". The real
printer configs do not declare one yet (the Trident's EBB36 has one: add
the two lines below and reflash the toolhead).

```kdl
spi-bus "accel" from="tool:SPI2"               // the bus the EBB36's ADXL345 is on: opened by the toolhead image
accelerometer "toolhead" from="tool:ADXL345" bus="accel"   // a board accelerometer (kind="adxl345" or "lis2dw12", on SPI)
resonance-test {
    accel "toolhead" axes="x y"   // which sensor measures which axis; repeatable
    max-accel 6000                // mm/s^2, > 0 and <= 50000; default the kinematics max-accel
    frequency-range 5 130         // Hz: 5 <= min < max <= min(150, sample-rate / 4); default 5 130
    sample-rate 1600              // 800, 1600 (default) or 3200 (not with a LIS2DW12)
}
```

The chip is the board's (`kind=` of its `accelerometer` resource): the
ADXL345 (800, 1600, 3200 Hz) or the ST LIS2DW12 (800 and 1600 Hz; a
`sample-rate 3200` with a LIS2DW12 declared is refused). There is no axis
mapping: the measurement fits the sensor's orientation, however it is
mounted.

What the measurement does with each value:

| value | use | a run may |
|---|---|---|
| `accel NAME axes=` | picks the sensor for the axis. Without it the run must name a sensor | name any configured accelerometer (`accel`), whatever `axes` says |
| `max-accel` | the sweep's acceleration cap; it replaces the kinematics `max-accel` for the sweep only. A stepper's own `max-accel` still applies | only lower it (`max_accel`) |
| `frequency-range` | the swept band | only narrow it (`f_min`, `f_max`) |
| `sample-rate` | the sensor's rate; also bounds the band to a quarter of it | not change it |

A value outside those is refused, not clipped. A sweep too small for the
motors at the top of the band (less than one microstep) is refused too: an
Ender-like `max-accel` of 500 with 80 steps/mm needs `max-accel` 5070 for
130 Hz.

At most one `accelerometer` per device; an axis is measured by one sensor.
Refused with a message: a board without that `accelerometer` resource, a
chip other than `adxl345` or `lis2dw12` or not on SPI, a value out of bounds, and CAN
buses the streams would load above 50 % on average (10 frames of 125 bits,
the average frame, per 8 samples; with worst-case bit stuffing a batch is
4.8 % more: 52.4 % at the limit). The streams of every accelerometer on
one CAN interface count together. One sensor: 3200 Hz needs 1 Mbit/s,
1600 Hz at least 500 kbit/s; two sensors on one 1 Mbit/s bus: 1600 Hz at
most. The device enforces the same 50 % for its own stream whoever asks
(`kiseki/accel/cfg` refuses the rate); it bounds only its own stream, so two
devices driven past this summed check (a client that bypasses the config)
can together fill the bus. **1600 Hz at 1 Mbit/s is the CAN rate known to
fit** the firmware's CAN transmit path; a stream above 25 % of its bus
(3200 Hz at 1 Mbit/s, 1600 Hz at 500 kbit/s) is accepted with a warning
that it is expected to lose samples (counted, never silently) until slice
5 measures the path on hardware. That expectation comes from the
simulator's CAN model, which is deliberately pessimistic (two frame times
per frame), not from measurements; the real figures need slice 5's hardware
test. Above the known fit on CAN a queued move, on any board, faults the
machine with "clock model too poor" while the stream runs: this is accepted
behaviour, and the remedy is the lower rate. The
breakout form (`kind= spi-bus= cs=` in the config) is not built.
`configs/sim/corexy-accel-ebb36.kdl` is the simulator example.

### Analyser mirror pins (`stepper-mirror`)

Free pins that copy steppers' STEP and DIR lines, and a marker that
toggles at each motion tick, so a logic analyser can watch a real print
(K-631; built and checked on the host, not run on hardware: hwtest in
the Sovol Zero plan). One top-level node, unnamed:

```kdl
stepper-mirror {
    motion-tick "main:EXP1.2"                              // optional
    stepper "belt-y" step="main:EXP1.7" dir="main:PRESSURE.6"
    stepper "stepper-z" step="main:EXP1.1" dir="main:EXP1.4"
    stepper "belt-x" dir="main:PRESSURE.5"                 // DIR only
}
```

- `motion-tick "<device>:<pin>"`: toggles at the entry of every motion
  tick (burst and timed output alike), at most once.
- `stepper "<name>" step= dir=`: the printer stepper whose STEP and/or DIR
  line the pin copies; at least one of the two; each stepper once.
- Pins are references as elsewhere: a header signal pin (`main:EXP1.7`)
  or an MCU pin (`main:@PD8`), each a single MCU pin, every pin once
  across the node, all on one device (the device whose image drives
  them), and on the same device as the steppers' motors. Each is claimed
  like any other pin: a pin another node uses is refused ("used twice").
  A pin the board itself uses with the chosen link is refused too, with
  its user named (the link, SWD, a board bus, and every board resource
  but a header's signal pins: inputs, LEDs, neopixel outputs, heaters,
  thermistors, a motor's pins), whether or not the config uses that
  resource: the firmware build would refuse it, and `check` says so
  first.
- Connect nothing to a mirror pin but the analyser: a mirror is a
  push-pull output and fights anything else that drives the line (on the
  Sovol Zero unplug the display from EXP1 and the pressure sensor from
  PRESSURE).
- The device sets a mirror in the same register write (BSRR) as the pin
  it copies, so a STEP mirror must be on the GPIO port of that motor's
  STEP pin, a DIR mirror on the port of its DIR pin. A motor with no free
  pin on that port cannot have the mirror: on the Sovol Zero main board X
  STEP is PE1 and no header pin is on port E, so X can mirror DIR (PD7)
  only. The refusal names the port and the motor's pin.
- Except with `step-output "precise-ring"` on the device: its step
  events carry a BSRR word for each STEP port, so a STEP mirror may be on
  the port of any STEP pin of the device's steppers (K-774,
  `docs/proposals/h7-precise-ring-proposal.md` decision 7). On the Sovol Zero X's
  STEP can then be mirrored on PA10 (`main:EXP1.3`, port A of Z's STEP):
  it is set in the same event as X's STEP, in port A's write, so it shows
  X's step timing but not port E's own edge. DIR mirrors keep the rule
  above.
- STM32 devices only (an RP2040 device is refused by the config load,
  so by `check`).
- The node gives the device's `step-mirror` build option
  (`<marker>,<motor 0>,<motor 1>,...` in board motor order; `-` for none,
  `<step>/<dir>`, `-/<dir>`): a normal image, not a bench one. The image's
  build hash carries it, so the host expects the image with these mirrors
  and refuses one without (and the reverse). Changing the node means a new
  image.
- Layering: a later layer's `stepper-mirror` merges into the included
  one (its `stepper` entries keyed by name); `remove stepper-mirror` drops
  it. An empty `stepper-mirror {}` (its lines commented out, say) merges
  like any node: over an included mirror it changes nothing, and on its
  own it is no mirror.
- Board mode (`cargo fw build --board <board> --config-node`): there are
  no printer steppers there, so `stepper` names a board motor (`"Y"`).

Free header pins per port on the Sovol Zero main board, and the SKR Mini
E3 V3.0 table, are in [fw/README.md](../fw/README.md) "Mirror pins for a
logic analyser". No repo config carries a `stepper-mirror`.

### Input shaping

Decided by the user 2026-11-30 (ksk-flk6).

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
shapers. A top-level `input-shaper` node is refused with a hint.

The frequency comes from a ringing tower: the Ender 3 and Trident configs
ship `RINGING_TOWER`, which prints bands at known speeds with shaping
off, and `RINGING_RESULT AXIS=X|Y BAND=n N=ripples D=mm V_MIN= V_MAX= BANDS=` (the
tower prints the line with its own values), which turns the
ripples measured on a wall (the back wall for Y, a side wall for X)
into the frequency and this line; `SHAPER_TOWER` compares settings around
it ([user/09-macros.md](user/09-macros.md) "Ringing tower"; simulator
only, not yet printed: hwtests 287, 288). `damping` is not measured by
the tower: leave 0.1. An accelerometer measurement gives frequency and
damping (simulator only: "Accelerometer and resonance test" above).

### Pressure advance

Decided by the user 2026-11-30 (ksk-flk6).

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

### Firmware retraction

`G10` retracts and `G11` unretracts by the extruder's `retraction`
settings (ksk-gbh4). Decided by the user 2026-12-06: the block syntax
and the ranges and defaults below (`RETRACT_LENGTH_MAX`,
`RETRACT_EXTRA_MAX` and `Z_HOP_MAX` in `crates/kiseki-config/src/lib.rs`).
PROPOSED (not yet decided by the user): the hop speed (the Z axis
`max-velocity`; there is no `z-hop-speed`) and the refusal without a
block.

```kdl
extruder {
    max-extrude-only-velocity 40
    retraction {
        length 0.8                  // mm of filament, required, above 0 to 50
        speed 35                    // mm/s, required, above 0, at most max-extrude-only-velocity
        unretract-speed 30          // mm/s (default: speed), at most max-extrude-only-velocity
        unretract-extra-length 0    // mm pushed on top of length (default 0, 0 to 10)
        z-hop 0.4                   // mm (default 0: no hop, 0 to 10)
    }
}
```

Without a `retraction` block `G10` and `G11` are refused with an error
naming it (the job stops), so a slicer set to firmware retraction is
noticed at the first one instead of printing without retractions. This is
a behaviour change for existing configs: before firmware retraction was
built, `G10`/`G11` were unknown commands, which `--unknown warn` and
`ignore=G10,G11` skipped (the print then ran with no retractions). Now
they are known commands, so neither policy skips them, and a file that
uses them needs either a `retraction` block in `extruder` or firmware
retraction turned off in the slicer (the error says both).

- `G10`: an extrude-only move of `-length` at `speed`, then, with a hop,
  a Z-only move up by `z-hop` at the Z axis `max-velocity`. `G11`: with a
  hop, Z down by it first, then an extrude-only move of
  `length + unretract-extra-length` at `unretract-speed`. They go through
  the print-time queue as any `G1`: the cold-extrusion guard, the
  extrude-only limits, lookahead and the pressure advance rule for
  extrude-only moves (none) apply unchanged; `M220`/`M221` do not scale
  them.
- Idempotent: `G10` while retracted and `G11` while not are no-ops.
- The G-code position does not change: the job's E (absolute or
  relative, `M82`/`M83`, `G92 E`) counts only its own `E` words, and
  `M114`, `G92 Z` and the macro `printer.toolhead.position.z` leave the hop out.
- While hopped, an absolute `G1 Z` goes to that Z plus the hop and a
  relative one adds to the hopped height: the hop stays until `G11`
  lowers it. The hop and the live G-code offset add up; a bed mesh
  applies to the hopped Z as to any move.
- Arcs (`G2`/`G3`) while hopped follow the same rule: the arc starts from
  the logical position (without the hop) and every chord's Z carries the
  hop. An arc without `Z` stays at the hopped height; one with an
  absolute or relative `Z` (a helix) ends at that Z plus the hop and runs
  on the helix raised by the hop. The arc's up-front limit check includes
  the hop, so an arc whose Z plus the hop is outside the limits is refused
  before any chord is queued, with the same error naming the hop.
- A hop needs Z homed (else `G10` is refused before anything moves) and
  is limit-checked like any move: refused above the Z limit, the
  retraction already queued stays (retracted, no hop).
- While hopped, a `G1 Z` that is inside the limits without the hop can be
  refused above them; the error names the hop and the machine Z with the
  hop included (`the move ends at machine Z 6.200 with the 0.4 mm z-hop
  of G10 included, above the axis limits 0..6; it fits without the hop,
  which stays until G11`). A move refused for any other reason (below the
  minimum, or above the maximum even without the hop) gets the plain
  limit error. Nothing is queued and the state stays.
- A refused `G10` (cold extruder) leaves the state unretracted; a refused
  `G11` unretract leaves it retracted (the hop, if lowered, is gone).
- Queued motion dropped while the machine stays Ready (an abort during a
  dwell, a motion stop) or by a fault: a queued `G10` or `G11` may then
  never have run, so the state (retraction and hop) is forgotten whenever
  the machine reports a drop (`Machine::motion_drops` moved), whichever
  command or caller got the error. That is the safe side: the nozzle is at
  or above the logical Z (`M114` then includes a hop that did run, as after
  `G28 Z`) and the next `G11` does nothing, so nothing lowers Z by a hop
  that never ran or pushes filament that was never pulled back. The drop
  count also moves when an abort only cuts short a dwell with nothing
  queued behind it, and on any fault even with an empty queue; a `G10`
  that already ran is then forgotten as well. The cost is at most one
  missed unretraction (under-extrusion), or a second retraction if the
  dropped command was a `G11`. In a job the runner queues an arc chord by
  chord without going through the per-command check, so the arc makes the
  same check when it begins and around every chord: no chord is computed
  from a hop forgotten in between.
- `G92 E` keeps the retraction state (slicers reset E while retracted).
  `G28` of Z, `Z_TILT_ADJUST`, `BED_MESH_CALIBRATE` and `FORCE_MOVE` of Z
  forget the hop (Z has a new frame; `G11` then only unretracts). `M18`/
  `M84` and `M999` forget both. Every job starts unretracted and its end
  (done, cancelled, failed) forgets both: the filament and Z stay where
  the job left them. The daemon console and a job do not share the state:
  a console `G10` before a job is not undone by the job's first `G11`
  (which does nothing), and after a job that ended retracted a console
  `G10` retracts again. Slicer start code primes the nozzle, so this does
  not matter in practice; `G11` on the console before starting a job
  avoids it.
- Hop moves are not layers in the job's layer count.

The values are fixed by the config; there is no `M207`/`M208` to change
them at run time.

### Heaters and fans

Vocabulary PROPOSED 2026-11-27.

Design, safety argument and sensor sources: [thermal.md](thermal.md).

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    kind "hotend"         // "bed", "hotend", "chamber" or "other"; default from the name
                          // (heater "bed" -> "bed", "hotend", "chamber"; any other name -> "other")
    sensor-type "epcos-b57560g104f"   // or semitec-104nt-4-r025h42g / -h43g, pt1000,
                                      // ntc-100k-3950, "beta" r25=100000 beta=3950,
                                      // "steinhart-hart" a= b= c=,
                                      // "points" { point 25 100000; point 150 1655; point 250 227.8; }
                                      //   (three points; falling = NTC, rising = RTD-like, thermal.md)
    max-temp 285          // required: hard limit; the device shuts the heater down at it (OverTemp)
    max-target 270        // required: highest target the host accepts; strictly below max-temp
    min-temp 0            // colder reads as an open sensor (default 0)
    max-power 1.0         // duty cap 0..1 (default 1)
    pwm-period-ms 100     // time-proportioning period (default 100; SSR on mains: 1000)
    min-extrude-temp 170  // cold-extrusion minimum of an extruder using this heater (the extruder's own wins)
    control "bang-bang" { hysteresis 2; lead 5; }  // default; `lead`: predictive switch-off, s
                                                   // (default 5 s for a hotend, 0 for the other kinds; set it to the sensor lag)
    // control "model" { gain 600; time-constant 220; dead-time 2; fan-loss 0.5; fan "part"; response 11; ambient 22; }
    //   recommended for hotends; `ambient`: the ambient the model refers to (calibration prints it)
    runaway {             // all optional; defaults hotend / bed (by `kind`: every kind but "hotend" takes the bed's); ranges below
        heating-window 20     // s: host "not heating" (60 for a bed); 12.5..600, and at least
                              // max(10 s x rise, 10 s + 5 s x rise) (bed: 30 s, 30 s + 15 s; table below)
        heating-rise 2        // °C; 0.5..50
        hold-band 15          // °C below a reached target ... (10 bed); 2..30, see the table
        hold-time 30          // s ... for this long: "temperature lost" (60 bed); 5..600
        stuck-rise 10         // °C rise with the heater off: "stuck on" (within stuck-grace s, or
                              // above a held target, or above passive-ceiling; thermal.md "Stuck on"); 10..50
        stuck-grace 20        // s after switching off before those rules run, and the rate window
                              // (60 bed); 10..300, at most 6 s per °C of stuck-rise
        passive-ceiling 75    // °C: hottest the surroundings make this heater while off (hotend and
                              // bed); 60..500 and at most max-temp - stuck-rise; raise it in a warm enclosure
        device-window 30      // s: device rule (default 30, bed 90), 12.5..120 (device cap), as heating-window
        device-rise 2         // °C, converted at the flattest point of the curve; 0.5..12
        jump 20               // °C per 250 ms report, converted at the steepest point; 5..100
        stuck-time 60         // s of a bit-identical reading while on (frozen ADC), 10..600, cannot be off
    }
}
fan "part" output="main:FAN0" { max-power 1.0; }
fan "hotend-fan" output="main:FAN1" { heater "hotend"; on-above 50; }   // heater-linked
                                         // (on-duty 1: the duty held above on-above, of max-power)
fan "controller" output="main:FAN2" {                                   // motor-linked
    with-motors { steppers "stepper-x" "stepper-y"; duty 1.0; idle-duty 0; off-delay 30; }
}
temperature-sensor "bay" sensor="main:T2" { sensor-type "ntc-100k-3950"; min-temp -20; max-temp 150; }
fan "bay-fan" output="main:FAN1" {                                      // temperature-controlled
    cool "bay" { target 45; min-temp 35; min-duty 0.2; max-duty 1.0; hysteresis 2; kick 0; fault-duty 1.0; }
}
led "case" output="main:FAN3" { default 0; max-power 1.0; }             // LED strip on a PWM output
```

**Heater.**

* `kind` says what the heater heats: `"bed"`, `"hotend"`, `"chamber"` or
  `"other"` (user decision 2026-12-14, K-792). Without it the name
  decides, exactly: `bed`, `hotend` and `chamber` give that kind, any
  other name (`extruder`, `Bed`, `chamber_heat`) gives `other`. The kind
  picks the safety defaults and bounds: `hotend` the hotend's, every
  other kind the bed's (runaway defaults and bounds below, bang-bang
  `lead`, the M109/M190 wait: ±2 °C for 3 s within 10 min for a hotend,
  ±1.5 °C for 5 s within 30 min for the others). At most one heater is
  of kind `bed`; a second is refused. M140/M190 address the heater of
  kind `bed`, whatever its name (a heater named `bed` with another
  `kind` is not the bed); M104/M109 the heater named `hotend`, else the
  first with `min-extrude-temp` (no other name: `extruder` is not
  found; [08-supported-gcode.md](user/08-supported-gcode.md)).
* A heater that is evidently a hotend, because it has
  `min-extrude-temp` or is the heater of `extruder { heater "..." }`,
  but has no `kind` and a name other than `hotend` (`nozzle`,
  `extruder`, `Hotend`) is refused: it would silently get the bed's
  runaway limits (a 60 s "not heating" window, not 20 s). Name it
  `hotend` or write `kind "hotend"`; to accept the bed's limits, write
  the kind explicitly (`kind "other"`). An explicit `kind` is never
  refused by this check (user decision 2026-12-14, K-792). The runaway
  "too strict" refusal of a heater not of kind `hotend` also suggests
  `kind "hotend"`.
* `output` must be a board `heater` and `sensor` a board `thermistor` **on
  the same device** (the device binds them; refused otherwise). Each MCU
  pin is used once.
* The pull-up is the board's, with its `jumper` children applied from the
  device's jumper states (unstated: a warning, assumed not fitted).
* `max-temp` is 30..500 and at least 10 °C above `min-temp`. `max-target`
  is required, 0..500 and strictly below `max-temp`; there is no built-in
  relation between the two, and a missing one is refused with a suggestion
  10 °C below `max-temp`.
* A sensor and pull-up that cannot separate `min-temp` from `max-temp` is
  refused, as is one whose reading at `max-temp` + 40 °C (the end of the
  device's valid range) is not at least one ADC code hotter than at
  `max-temp`. Warnings: a resolution worse than 1 °C per ADC code at
  `max-temp` (12 bits assumed; the device's own bits are used at
  bring-up), a beta-only model above 150 °C, and a `"points"` curve
  whose highest point is below `max-temp` (extrapolated readings; also
  for a `temperature-sensor`).
* `control "model"` needs `gain`, `time-constant` and `dead-time` (from
  `calibrate`); `response` defaults to `max(time-constant / 20, 3 x
  dead-time)`; its `fan` must exist.
* A `"points"` or `"steinhart-hart"` curve must give one temperature per
  resistance over `min-temp`..`max-temp` + 40 °C (the device's range
  end; a `temperature-sensor`: `min-temp`..`max-temp`). A Steinhart-Hart
  fit with a negative `c` turns over: past its turning point a larger
  resistance reads hotter again (the Sovol Zero's stock bed points, 25 °C
  100000 Ω, 50 °C 18085.4 Ω, 100 °C 5762.6 Ω, turn over at 25 °C, so an
  open sensor would read hot). Such a curve is refused with a message
  naming the points (or coefficients) and the turning point; measure
  points spread over the range in use, or use a table type.
* Every `runaway` key has a range (inclusive), and some pairs a bound
  between them, that keep each rule able to fire and keep it from firing
  on the healthy and idle heaters of the plant test below. A value
  outside is refused with a message naming the heater, the key (or "the
  default" key when it is not set) and the range, and a help saying why
  with values that load (rounded to 0.1 on the safe side; a pair written
  exactly at a bound loads). A value of 0, or a very large one, used to
  switch a host rule off without saying so; a very small one faulted a
  healthy or idle heater. "Bed" in the table is every `kind` but
  `hotend`: `bed`, `chamber` and `other` take the bed's defaults and
  bounds, `hotend` the hotend's (K-792):

  | key | range | why |
  |---|---|---|
  | `heating-window` | 12.5..600 s, and the rate bound below | at switch-on the reading keeps falling for the sensor's lag (hotend about 2 s, bed 5-10 s), so a short window trips a healthy heater; longer leaves a heater at full power for over 10 min before the host's rule sees it |
  | `heating-rise` | 0.5..50 °C; `heating-window` at least max(10 s x rise, 10 s + 5 s x rise), a bed max(30 s x rise, 30 s + 15 s x rise) | at 0 any wobble of the reading restarts the window: "not heating" never fires. `S x rise` keeps the demanded rate at or below the default's (2 °C per 20 s, bed 60 s): a heater heating slower at full power, as a bed does close to its target, trips a stricter one. `L + S/2 x rise` leaves room for the lag at switch-on: 1 °C in 30 s, inside the rate, tripped a healthy simulated bed. The defaults sit on both lines; the shortest window is 12.5 s (bed 37.5 s) for 0.5 °C |
  | `hold-band` | 2..30 °C; `max-target` - `hold-band` at least 30 °C; with bang-bang at least the hysteresis + 2 °C | below 2 °C a healthy hold trips. The rule counts below target - `hold-band`, and a lost heater cools to room temperature: above 30 °C, or with a threshold below 30 °C at `max-target`, a low target's threshold is at room temperature and "temperature lost" never fires. Bang-bang switches on at target - hysteresis and the reading dips a little further (sensor lag, under 1 °C on the simulated plants) |
  | `hold-time` | 5..600 s | shorter trips on a disturbance; longer leaves a lost heater on for over 10 min before the host's rule sees it |
  | `stuck-rise` | 10..50 °C | the bed warms an idle nozzle about 10-15 °C; with a smaller rise the rate rule faults it whenever its window is long against the nozzle's time constant; above 50 °C the "stuck on" rules come late |
  | `stuck-grace` | 10..300 s, and at most 6 s per °C of `stuck-rise` | also the window of the "stuck on" rate rule: a shorter window never sees a rise of `stuck-rise`. A step ΔT of the surroundings faults the rule if ΔT (1 - e^(-window/τ)) reaches `stuck-rise`: a nozzle warmed 15 °C by the bed (τ 90 s) faulted at 12 s per °C, not at 6 (the bed default's 10 °C/min). 300 s is 6 s x 50 °C |
  | (model control) | the model divergence window (the longer of `heating-window` and 2 x `dead-time`) at most 4 s (bed 12 s) per °C of `stuck-rise` | that rule faults a measured rise `stuck-rise` above the model's prediction; the model cools towards its `ambient`, so in a room 13 °C warmer than that, with the nozzle warmed 15 °C by the bed, the simulated small hotend faulted at 6 s per °C, not at 4 |
  | `passive-ceiling` | 60..500 °C, and at most `max-temp` - `stuck-rise` | the hottest the surroundings make the heater while it is off, with a margin: an open printer in a 35 °C room with the nozzle warmed 15 °C by the bed reaches 50 °C, and a ceiling of 50 faulted it on sensor noise. An enclosure needs more (default 75; see below) |
  | `device-window` | 12.5..120 s, and the rate bound as `heating-window` | 120 s is the device's cap (kiseki-proto `MAX_RUNAWAY_WINDOW_MS`) |
  | `device-rise` | 0.5..12 °C, and the rate bound as `heating-rise` with `device-window` | at 0 the device's runaway rule never fires; a larger rise needs a window past the device's 120 s |
  | `jump` | 5..100 °C, and converted at the curve's steepest point within a quarter of the ADC's full scale (`MAX_JUMP_DIVISOR`) | a small hotend heating at full power moves up to about 2 °C per 250 ms report, so below 5 °C a heat-up can trip it; above, a loose contact goes unseen |
  | `stuck-time` | 10..600 s | the device faults a bit-identical reading held this long with the heater on: shorter can catch a quiet ADC at a steady hold (a judgement, not measured: the old lower end of 0.25 s faulted on two equal reports); cannot be off; the device counts at most 2400 reports (`MAX_STUCK_REPORTS`, 600 s at fw-core's 4 reports/s) |

  The defaults (hotend / bed) are inside every range and meet every
  bound between keys, except where the heater itself rules them out: a
  bed with `max-target` below 40 °C (hotend 45 °C) needs a smaller
  `hold-band`, a bang-bang hysteresis above 8 °C (bed; 13 °C hotend) a
  wider one, and a model with `dead-time` above 20 s (bed 60 s) a larger
  `stuck-rise`; the message then names the default.

  What is tested (`tests/runaway_corners.rs`, kiseki-config): the rate
  bound of "not heating" and of the device rule walked along its whole
  line (every rise of the key's range, 0.25 °C steps to 4 °C then 1 °C,
  at the shortest window accepted for it), and the other keys at their
  strictest accepted values, on five simulated plants (two hotends,
  three beds) at two targets each with bang-bang ±2 and ±10 and model
  control: heat-up, hold, a part fan switching on, cool-down, no fault.
  Idle, the strictest accepted stuck-on pairs and the lowest ceiling,
  with bang-bang and model control (model `ambient` 22 °C): an enclosure
  warming 1 °C/min to 45 °C, a nozzle warmed 10 °C by the bed, a 35 °C
  room with the nozzle warmed 10 or 15 °C, no fault. The values the
  reviews found faulting do fault there. The test shows that these
  scenarios do not fault, not that no printer can: first-order plants
  with a first-order sensor lag, ±0.1 °C noise from one seed, no ADC
  quantisation, the device rules emulated in °C, a few fixed
  surroundings. Not covered: a bed held close to its full-power
  equilibrium trips "not heating" even with the defaults (K-783; the
  simulated Ender-like bed at 100 °C with the part fan on, or 110 °C
  without); surroundings hotter than the passive ceiling need it raised.
* A bed that heats weakly near its maximum (K-783, documented, not
  changed; user decision 2026-12-15): close to its full-power
  equilibrium a healthy bed rises slower than the defaults ask (2 °C per
  60 s on the host, 2 °C per 90 s on the device). Keep `max-target` well
  below that equilibrium, or relax both rules within the bounds above,
  for example `heating-rise 1; heating-window 60` (1 °C/min; the bound
  for 1 °C is 45 s) and `device-rise 1.5; device-window 120` (the bound
  for 1.5 °C is 52.5 s; 120 s is the device's cap). The check refuses a
  stricter pair and names values that load. A slower rule faults a
  heater whose sensor came loose later; the device rule stays the more
  lenient backstop. User guide: 03, "Heaters".
* `stuck-grace` is at least 10 s: it is also the window of the "stuck on"
  rate rule, and a shorter window never sees a rise, which would switch
  that rule off. `passive-ceiling` is at most `max-temp` - `stuck-rise`, so
  the rule can fire before the device's cut-off; the default 75 °C is
  lowered to that bound on a heater with a low `max-temp` (a chamber
  heater at `max-temp` 80 gets 70) with a warning naming the heater and
  the new ceiling, an explicit value above it is refused. A lowered
  default may be below the 60 °C lower end (it is not refused: the
  heater's `max-temp` leaves no room); an explicit value cannot be. A
  chamber heater therefore needs `max-temp` at least the temperature the
  bed warms the chamber to + `stuck-rise`, or the rule faults it while
  it is off. An enclosed printer whose chamber passes about 50 °C should
  raise the hotend's `passive-ceiling` ([thermal.md](thermal.md) "Stuck
  on").
* A device node may say `heat-without-watchdog #true` (see
  [thermal.md](thermal.md)).

**Fan.** `output` must be a board `pwm-output`. A fan is manual (`M106`) or has at
most one of `heater`, `with-motors` and `cool`. A fan with `with-motors`
or `cool` (a bound fan) cannot be set by M106 and does not count in
`M106 P<n>`; a heater-linked fan can be set like a manual one.

* **Heater-linked** (`heater` and `on-above`, both needed): held at
  `on-duty` while that heater is at or above the temperature, or at the
  set duty if that is higher. `on-duty` is a fraction of the fan's
  `max-power`, above 0 up to 1 (default 1: the fan at `max-power`); 0,
  a product `on-duty` x `max-power` that rounds to a device duty of 0
  (below 1/65 535), and `on-duty` without `heater` are refused. A host rule; the device enforces
  it too when the heater's sensor is on the fan's device, with the host
  gone as well.
* **`max-power`** (user decision 2026-12-11) is a hard limit on every path
  of a fan, the heater link included, on the host and on the device (the
  host sends it as the output's `max_duty`): every duty of the fan (M106,
  `SET_FAN`, `fan.set`, a rule's, `on-duty`) is a fraction of it, and
  the API, macros and displays report duties the same way (100 % is
  `max-power`).
* **`with-motors`** (names and defaults decided by the user 2026-11-30;
  [thermal.md](thermal.md) "Bound fans"): runs at `duty` (default 1) while
  any of its `steppers` is enabled (default: every stepper; unknown names
  refused) and for `off-delay` seconds after (default 30, 0..3600), else
  at `idle-duty` (default 0). All children are optional; `with-motors`
  alone is valid.
* **`cool "<sensor or heater>"`** (decided by the user 2026-11-30): keeps
  that reading at or below `target` (required).
  * Off below `min-temp` (default `target - 10`); `min-duty` (default 0.2)
    there, rising linearly to `max-duty` (default 1) at `target`; stopping
    again below `min-temp - hysteresis` (default 2, 0.1..50).
  * `kick`: seconds at full duty on each start (default 0, 0..10).
    `fault-duty` (default 1): the duty while the sensor has no reading.
  * `max-temp` (optional, above `target`): a machine fault at or above it
    for 1 s. Without it the fan never stops the machine. The 1 s counts
    time with readings, at most 0.5 s per reading.
  * Refused: `min-temp` not below `target`, `min-duty` above `max-duty`, a
    band reaching outside the sensor's `min-temp..max-temp`, an unknown
    sensor name.
  * With `max-duty` or the fan's `max-power` below 1, the device's
    full-speed backstop at `target + 5 °C` is not armed (it has no
    hysteresis and would fight the cap); the caps are hard.
  * A sensor on another device than the fan gets 2 s for its device's
    first report, and a reading not refreshed for 1 s counts as no
    reading.

**`temperature-sensor`** (decided by the user 2026-11-30): a board
`thermistor` read without a heater. `sensor-type` is required, as for a
heater. `min-temp` (default -20, -100..100) and `max-temp` (default 150,
30..500, at least 10 °C above) bound the plausible readings; outside them
is a sensor-fault warning, never a machine fault. Its name may not be a
heater's, and each thermistor is used once.

**`led`** (decided by the user 2026-11-30; [thermal.md](thermal.md)
"LEDs"): a single-colour LED or strip on a board `pwm-output` of its own.
The board's `led` resources are the firmware's status LEDs and are
refused. `default` (0..1, default 0) is the brightness set when the host
connects, `max-power` (default 1) the duty at brightness 1. Set with
`SET_LED`.

**`neopixel`** (decided by the user 2026-11-30; [thermal.md](thermal.md)
"Addressable LEDs"): an addressable LED chain (WS2812B / SK6812) on a
board `neopixel` pin that has a `timer=`:

```kdl
neopixel "<name>" output="<device>:<neopixel>" {
    count 30                   // required, 1..=1024
    color-order "GRB"          // "GRB" (default) | "RGB" | "GRBW" | "RGBW"
    max-brightness 1           // above 0, at most 1 (default 1)
    default 0 0 0              // r g b [w] (default off)
}
```

A white `default` value needs a W order. An `led` and a `neopixel` may not
share a name; one chain per board pin. At bring-up the device must report
the chain and a frame buffer of at least `count` x 3 (or 4) bytes (256 on
the G0: 85 RGB or 64 RGBW LEDs), else the machine does not start, naming
the LEDs that fit. Set with `SET_LED ... RED= GREEN= BLUE= [WHITE=]`.

**Limits common to these nodes.**

* `max-power 0` is refused on `led`, `fan` and `heater` alike, and
  `max-brightness 0` on `neopixel` (decided by the user 2026-11-30):
  remove the node to disable it.
* A `fan` or `led` on a board output with index 4 or above (the Octopus's
  FAN4 and FAN5) is refused at load: the protocol addresses four switched
  outputs per device (bean ksk-jf0j).

### Eddy-current probe

Vocabulary PROPOSED 2026-11-27 (ksk-g84e).

"Probe" is the general word. A switch probe (Klicky, Tap, an inductive
switch) is the Z `endstop "<device>:<input>"` plus `probe-offset`; the
settings shared by every kind are `probing`, `z-tilt` and `bed-mesh`.
Everything specific to the LDC1612 eddy-current probe is spelled
`eddy-probe`: the top-level node below, the `endstop eddy-probe="<name>"`
property, the calibration file `<config stem>.eddy-probe.kdl` and the
`ks eddy status|start|accept|abort` commands. The old spellings
(`probe "<name>"`, `endstop probe=`) are refused with a message that names
the new ones.

Axis Z has one endstop, so a printer that declares both kinds homes Z,
meshes and tilts with the kind that is its Z endstop; an `eddy-probe` node
whose Z endstop is a switch is still configured for its own commands.
Choosing the mesh and tilt probe independently is bean ksk-a23a.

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

#### A probe the board declares

A board file may declare the probe (`eddy-probe "<name>" bus=...`,
[board-definition.md](board-definition.md); ksk-m73k). `eddy-probe "eddy"
from="<device>:<board probe>" bus="<printer i2c-bus>" { ... }` takes the
board probe's children (`chip`, `reference-clock`). Its bus is still
declared and named (user decision 2026-12-08: a device opens a bus only
when the config declares it): `bus=` must name the printer `i2c-bus`
declared on the board probe's bus (`i2c-bus "ldc" from="eddy-usb:LDC-I2C"`),
whose `speed-khz` and `internal-pull-ups` apply (the board's where it
writes none). Without `bus=` the probe is refused with the two lines to
write; a `bus=` naming another bus is refused (the wiring is not
overridable). Each child the printer node writes replaces the board's child
of that name whole (`reference-clock "external" hz=20_000_000` replaces the
board's `reference-clock`, no property merge); the other children are
added. A board child's error names the board file's line. A board probe no
printer config names is not compiled into a printer-config image and is
invisible to the machine.

```kdl
i2c-bus "ldc" from="eddy-usb:LDC-I2C" {   // the Eddy USB's bus (device "eddy-usb"): its settings overridden
    speed-khz 100                     // replaces the board's 400; internal-pull-ups stays the board's
}
eddy-probe "eddy" from="eddy-usb:LDC" bus="ldc" {   // the Eddy USB's probe (configs/boards/btt-eddy-usb.board.kdl) on that bus
    drive-current 15
    offset x=0 y=20
}
```

#### I2C buses

Bean ksk-i5di; node and child names PROPOSED. An `i2c-bus` is a bus the
printer config names. It is either:

* two pins on one device, `scl=` and `sda=` (any single-pin reference,
  like other raw-pin uses), or
* a board `i2c-bus` by `from="<device>:<board i2c-bus>"`. Its number among
  the board's `i2c-bus` nodes goes to the device; the wiring is the
  board's, and `scl=`/`sda=` next to `from=` are refused.

Children: `speed-khz` (100 or 400, default 400) and `internal-pull-ups`
(`#true`/`#false`, default `#false`). On a board bus each child the
printer writes replaces the board file's; a child it does not write keeps
the board file's value, then the default.

* At most one printer bus per board bus, and one `i2c-bus` per wire pair:
  a second node on the same pins, or on the pins of a board bus however
  written, is refused.
* One `i2c-bus` per device (the firmware drives one I2C bus, the eddy
  probe's).
* An `i2c-bus` no probe uses is accepted silently (user decision
  2026-12-02), and it is built into the device's image all the same: the
  declaration is what opens it.
* **Build option.** `cargo fw` derives the device's `i2c-bus` build
  option (`i2c-bus`) from the declaration alone: the board bus name,
  or `@<scl>,@<sda>`. No declaration, no option: the image never clocks,
  configures or takes the pins of an I2C bus (there is no default bus).
  An RP2040 device takes a board bus by `from=` only; an STM32F103
  device I2C2 only (SCL PB10, SDA PB11; K-553), and never with
  `internal-pull-ups #true` (refused: the F103 has no pull-up on an I2C
  pin; the bus needs resistors on the board or the probe); an STM32H7
  device (bean ksk-19g5) none yet. Until 2026-12-08 the option was `eddy-probe`
  (`KISEKI_EDDY_PROBE`), read from the probe.
* The device applies both settings at run time when the probe is
  configured (user decision 2026-12-02). The image holds only the pins,
  and the build hash none of the settings; before any configuration the
  device drives 400 kHz with its internal pull-ups off.
* `ks config` shows the clock and pull-ups in force.
* The old forms on the probe (`sensor=`, `scl=`/`sda=`, the children
  `i2c-khz` and `i2c-internal-pull-ups`, also in a board file's probe) are
  refused with a message naming the new one.

#### SPI buses

User decision 2026-12-08 ([decisions.md](decisions.md)): a device's
firmware opens an SPI bus only when the printer config declares it. An
`spi-bus` mirrors an `i2c-bus`:

```kdl
spi-bus "drivers" from="main:SPI1"     // a board `spi-bus` by name: its wiring, hardware or bit-banged as the board says
// spi-bus "drivers" sck="main:@PA5" miso="main:@PA6" mosi="main:@PA7"   // pins: bit-banged
stepper "x" motor="main:MOTOR0" {
    driver "tmc5160" sense-ohm=0.075 bus="drivers"   // a TMC5160 module in a socket on that bus
}
stepper "y" motor="main:Y" {
    driver bus="drivers"                             // a soldered TMC5160 (no kind: the board says it)
}
```

* **Forms.** `from="<device>:<board spi-bus>"` names a board bus (the
  wiring is the board's; `sck=`/`miso=`/`mosi=` next to it are refused),
  or three single-pin references on one device, bit-banged. No children.
* **One per board bus and per device.** At most one printer bus per board
  bus, one per wire set, and one per device (the firmware has one SPI bus:
  the drivers' or the accelerometer's; bean ksk-lcxp for both).
* **Any board bus.** `from=` may name any SPI bus of the board, whether
  or not anything on it is used (EBB36 `SPI1`, the PT100 amplifier's).
* **The pin form** is only the wires of the board's driver SPI bus (the
  `spi-bus` its TMC5160 and socket entries name), bit-banged instead of
  the board's hardware SPI. The firmware has no bit-banged master for
  anything else, so other pins are refused, naming the `from=` to write.
* **Named by its users.** Every TMC5160 (soldered, or a module in a
  socket on the bus) names the declared bus with `bus=`, as does an
  `accelerometer`; a TMC5160 whose bus is not declared, a `bus=` naming
  no declared bus or another bus, and `bus=` on a driver without SPI are
  errors at load, and `cargo fw` refuses them too (it reads each
  stepper's motor and driver for this check, nothing else of it).
* **An `spi-bus` nothing names** is accepted silently, as an unused
  `i2c-bus` is, and still opens the bus in the image: the declaration is
  what opens it.
* **Build option.** `cargo fw` derives the device's `spi-bus` build
  option (`spi-bus`) from the declaration: the board bus name, or
  `@<sck>,@<miso>,@<mosi>`. No declaration, no option: the image never
  clocks, configures or takes the pins of the bus. A declared bus that no
  driver or accelerometer task uses is clocked, configured and its pins
  taken, with no transfers and no chip select driven.

#### Rules

* **One `eddy-probe`.** It names its bus with `bus="<printer i2c-bus>"`,
  always (a board probe by `from=` too, on the bus declared on the board
  probe's bus). The bus pins are
  claimed like every other pin use. The firmware decides whether it can
  drive the chosen bus; it refuses `Bus` at bring-up otherwise.
* **Chip settings.** `reference-clock` is required; an external one must
  be 2..40 MHz (SNOSCY9A p. 6). The derived register values are checked at
  load (f_REF <= 35 MHz, the RCOUNT range). `far-flags` names only
  `amplitude-high`; any other chip flag is an error ("stays fatal",
  eddy-probe.md, "Chip error flags").
* **Z endstop.** `endstop eddy-probe=` is allowed only on Z, with
  `direction "min"`. `position`, `second-speed` and `second-approach` are
  refused: there is one approach, and the probe's reading sets Z.
* **`xy-position` is optional** (user decision 2026-12-02). Without it Z
  homes in place, with no X/Y move; that is refused unless X and Y are
  homed and the coil (toolhead plus `offset`) lies inside the X/Y limits,
  and `calibration-xy` is then required. Bed mesh, Z tilt and `probing`
  still need `xy-position`.
* **Coil positions.** For probe homing, `xy-position` and `calibration-xy`
  are where the **coil** goes; the nozzle goes there minus `offset`. It is
  an error if the coil point or the nozzle point is outside the X/Y
  limits.
* **Homing speed.** At most `min(10, 0.25 x home-trigger-height / (L +
  (trigger-samples - 1) x t_C))` mm/s, with L the worst-case stop latency:
  8 ms on a 400 kHz bus, about 10.1 ms at 100 kHz with a 10 µs bit, up to
  about 12 ms with slow rise (eddy-probe.md, "Latency budget"). The bus's
  `speed-khz` sets the latency bound (eddy-probe.md, "Firmware").
* **Heights.** `home-trigger-height + safe-start-offset` must lie within
  `calibrate { height }`. `home-max-approach`, when set, must be above
  `home-trigger-height` (eddy-probe.md, "Approach bounds").

#### Calibration file

Generated by the calibration run and written atomically; never
hand-written, never committed (`/printers/*.eddy-probe.kdl` is ignored).
It holds one `eddy-probe-calibration "<eddy-probe>" format-version=1` node
with `settings` (the chip settings it was made with), `frequency-range`,
`height-range`, `coefficients` (Chebyshev, degree 9), `rms`,
`max-residual` and the `points`. It is loaded strictly with the config:

* a missing file means "not calibrated" (Z homing refuses);
* a file made with other chip settings (address, channel, clock, dividers,
  IDRIVE, RCOUNT) is a warning, and Z homing refuses until the calibration
  is re-run;
* a damaged file is a load error.

## Macros

Built (slice 1 of [extensions-proposal.md](proposals/extensions-proposal.md),
section 4; user guide:
[docs/user/09-macros.md](user/09-macros.md)).

```kdl
gcode-macro "PA_TOWER" {
    description "..."
    param "START" type="number" default=0 min=0 max=2
    param "X" type="number" default="{(printer.config.axes.x.min + printer.config.axes.x.max) / 2}"
    gcode """
        ...extended G-code...
        """
}
```

| node | form |
|---|---|
| `gcode-macro "NAME"` | top-level, named (one namespace); upper-case name, not a `G`/`M`/`T` number, not a built-in command or control word; `restore-modes=#false` keeps the modes the body sets (default: `G90`/`G91` and `M82`/`M83` restored when it ends, ASSUMED); `visible=#false` (default `#true`) and `group="name"` (non-empty string, default none): hints for front ends, listed by `macros.list`, no effect on calling |
| `description "..."` | optional, once |
| `param "NAME" type="number\|bool\|string" [default=] [min=] [max=] [required=] [description=]` | upper-case name; `default` a value of the type or `"{expr}"` (reads `printer.` names only; for a number or bool parameter one whole expression of that type, for a string parameter a template of text and expressions, always a string); no default = required (`required=#true` states it, a load error with `default`); `min`/`max` for numbers; `description` a hint for front ends. A call's value may be quoted: `T="Hello World"`, escapes `\"` and `\\`; a quoted value is a string, refused for a number or bool parameter (`docs/user/09-macros.md`); in a body a call's values are handed over as values, quoted or not. A quoted `LET` value is a string template (`LET s="a {x}"`). In a body and a string `default`, `{{` and `}}` are literal braces and a lone `}` is a load error |
| `gcode "..."` or `gcode file="rel/path.gcode"` | the body: a (multi-line, raw) KDL string, common indentation removed, or a file relative to this config file; exactly once |

The whole config is built first; then every body is compiled against it
(`crates/kiseki-config/src/macros/`): expressions parsed and
type-checked, `printer.` names resolved against the object model's
schema and the objects this config gives (every field of every object;
`docs/proposals/api-object-model-proposal.md` section 9, "As built: OM1b"), blocks matched, command words checked
(built-in, harmless or a macro), the parameters of a call checked, the
call graph searched for recursion, locals checked to be set on every
path before they are read, a `*` outside `{}` in a command line refused.
Every problem is a config error with the body's file, real line and
column. A macro named like a one-word `ks` console command
(`PAUSE`) loads with a warning. `file=` is resolved against the config
file's directory; an absolute path or `..` is accepted.

Evaluation is incremental with live state, as intended since
2026-11-25: each line's expressions are evaluated when that line runs.
Queued versus instantaneous: `printer.toolhead.position.*` is the queued view,
`printer.toolhead.live_position.*` the instantaneous one; temperatures, targets and
fan duties are instantaneous (a target set by a queued `M104` is seen
once it has executed).

## Plugins

Slice P1a of [plugin-interface-proposal.md](proposals/plugin-interface-proposal.md)
(section 3): the manifest is read and checked; no
plugin code runs yet, so every plugin command fails "plugin NAME is not
running".

```kdl
plugin "shaketune" path="~/kiseki-plugins/shaketune" {
    results-to-keep 20
}
```

| node | form |
|---|---|
| `plugin "name" path="dir"` | top-level, named (one namespace; `remove plugin "name"` as any named node); the name is the manifest's `plugin` name (lower-case letters, digits, `_`; not the first segment of an API method such as `machine` or `job`, and not `ext`); `path` the plugin's directory, relative to the file that declares the node, `~/` for the home directory, or absolute; it holds `plugin.kdl`, a regular file of at most 1 MiB; it is read once, after the layering |
| children `<option> <value>` | one per option the manifest declares, at most once, of its type and inside its `min`/`max`; an option without a `default` must be given; an unknown option is an error that lists the plugin's options |

The manifest, `<path>/plugin.kdl` (its errors name that file):

| node | form |
|---|---|
| `plugin "name" version="..." api=N license="..."` | once, required: all four; `api` inside the daemon's range (0 to 0 today) |
| `extension python="module"` or `extension exec="path"` | once, optional, exactly one of the two (`exec` relative to the plugin's directory; neither is started yet); required when the manifest has a `command`, `method` or `object` |
| `needs "word" ...` | once, optional: `motion`, `excite`, `stream:accel`, `files`, `driver-registers`, `stage`, `overlay`; any other word or a repeated one is an error |
| `command "NAME" [group=] [visible=] { description "..."; param ... }` | a G-code command: named as a macro (upper case, not a built-in, a control word or a command the G-code layer skips such as `SET_PRINT_STATS_INFO`), its `param` children exactly as a `gcode-macro`'s; no body |
| `method "verb" class="read\|queued"` | an API method `<plugin>.<verb>` (verb: lower-case words joined by `.`); declared only, not served |
| `object { field "name" type="number\|bool\|string" }` | once: the fields of `ext.<plugin>`; a macro reads them as `printer.ext.<plugin>.<field>`, typed |
| `option "name" type="number\|bool\|string" [default=] [min=] [max=]` | what the config node may set (kebab-case name; `min`/`max` for numbers; the default inside them) |
| `stage "name" kind="motor-offset" lib="path" { control "name" default= min= max= }` | a motion stage, checked only (needs `stage` in `needs`); nothing loads it |

At load, with no plugin code run: a plugin command named like a macro,
or like another plugin's command, is an error naming both (PROPOSED, pending the user: `docs/proposals/plugin-interface-proposal.md` section 3); a macro call
to a plugin command is checked like a call to a macro (unknown key, a
quoted value for a number or bool, a literal of the wrong type or out of
range, a required parameter missing); `printer.ext.<plugin>.<field>` is
typed from the manifest's `object`, and a field it does not declare is
an error (a plugin without an `object`, and an extension the config does
not name, keep the old rule: any key, read as a string). `ks-printer
check` prints each plugin, what it needs in words, its commands,
methods, stages and options; `macros.list` lists its commands beside the
macros, with `plugin` set.

## Design, not implemented

Nothing below this heading is built.

### Format and conditionals

- Conditional sections driven by values defined in the config (includes
  and their merge rule are built: "Includes" above).
- Expression language for config conditions: the macro expression
  language of [extensions-proposal.md](proposals/extensions-proposal.md) section 4
  (built for macros) is PROPOSED for conditionals (4.9).
- No compatibility with Klipper `printer.cfg`.

### Ownership: user files vs overlays

- The host never rewrites user config files.
- Machine-written overlay files hold calibration results, runtime changes and
  front-end changes.
- Overlays win over user files. Each overlay entry records the base value it
  was made against.
- If the user later edits that base value: warn, and the user chooses either
  to delete the overlay entry or to update its recorded base.
- Every effective value carries provenance (which file / overlay set it).

### Configuring through the API

- Fully configurable through the front-end API starting from a blank config,
  including adding and removing sections.
- Rich schemas for every section; an explicit unconfigured state.
- Named sections (several instances of one kind).
- Transactional changes (apply all or nothing).
- Each setting is either live-changeable or requires reconfigure; schemas
  say which.
- Export of the effective config.

### Open

- The KDL schema for what format 1 does not cover (overlays). The
  format 1 vocabulary itself is PROPOSED where the sections above say so.
- Conditionals in the config.
- Overlay file layout and naming.
- Expression syntax for config conditionals (the macro language of
  extensions-proposal.md section 4.3 is built; 4.9).
