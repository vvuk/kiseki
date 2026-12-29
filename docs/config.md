# Printer configuration and macros

The printer config (format 1, `crates/kiseki-config`): a key reference.
Each key gives its syntax, default and limits and links to the doc that
explains the mechanism. The user guide is
[user/03-printer-configuration.md](user/03-printer-configuration.md)
and its sub-pages, with every top-level node listed in
[user/03a-configuration-overview.md](user/03a-configuration-overview.md);
macros are explained in [user/12-macros.md](user/12-macros.md). Board
definition files are a separate format:
[board-definition.md](board-definition.md).

## Format 1

`ks-printer check FILE` loads, checks and summarises a file. A program
given no `--config` finds the printer config in `$KISEKI_CONFIG`, then
`$XDG_CONFIG_HOME/kiseki/printer.kdl` (`docs/user/06-running-kiseki.md`,
"Which printer config"). A config with no printer in it (no node, only
comments, or only `format-version` and includes that add nothing; the
file the installer creates) is one error, "no printer is configured
yet", whose help says to include a shipped printer config. `ks-printer
serve` reports such a file, and a file that is not there at all, as a
state of its own in which the config can be written over the API
("Editing the config over the API" below).

Examples:

| file | printer |
|---|---|
| `configs/printers/ender3-skr-mini-eddy.kdl` | the Ender 3: SKR Mini E3 V3.0 and a BTT Eddy USB, both on USB |
| `configs/printers/ender3-skr-mini-test-fixture.kdl` | simulator test fixture: cartesian, SKR Mini E3 V3.0 on USB, eddy probe on the SKR's EXP1 |
| `configs/printers/trident-manta-ebb36.kdl` | the Voron Trident: Manta M8P V2.0 (H723, CM5) on USB with TMC2209 socket modules, three Z motors, EBB36 toolhead on CAN with the Z probe, bed on HE0 through an SSR, X and Y homed sensorless. Its header lists what format 1 cannot express yet (the second toolhead, neopixels on the H723, CAN through the Manta) |
| `configs/printers/sovol-sv06-ace.kdl` | the Sovol SV06 ACE: cartesian, GD32F425 main board on the host's UART, two Z motors with Z tilt (VERIFY the lead-screw positions), X/Y sensorless, F103CB toolhead on USB with the probe trigger as the Z endstop, the bed's accelerometer (Y) on the SPI of the built-in host, the toolhead's (X) on its board |
| `configs/machines/deadender.kdl`, `configs/machines/bigfoot.kdl` | the owner's Ender 3 and Trident: each `include`s the representative config above and sets the values specific to that machine (device ids, probe offsets and Z homing position, eddy tuning, probing tolerances). Tuning from hardware tests goes here, so the representative configs stay fixed (saved data beside them is git-ignored); only a load check reads them |
| `configs/sim/trident-manta-extras.kdl` | test fixture: `include`s the Trident config and adds outputs and sensors that are not on the real printer (bound fans, the `chamber` and `bay` sensors, a case light) for the simulator tests; `configs/sim/trident-chamber-heat.kdl` adds a third heater on top |
| `configs/sim/trident-eddy.kdl` | test fixture: the Trident config with an eddy probe (LDC1612 on the EBB36's I2C header, 20 mm behind the nozzle) as the Z endstop instead of its switch probe, `probing { scan-height 3 }` and a `z-tilt` sized for the reading window: Z tilt with the eddy probe on the simulator (not a hardware config) |
| `configs/sim/sovol-sv08-eddy.kdl` | test fixture: `include`s the four-Z CoreXY of `configs/sim/sovol-sv08-burst-groups.kdl`, with an eddy probe (a BTT Eddy USB, 25 mm behind the nozzle) as the Z endstop: the quad gantry level with an eddy probe on the simulator (not a hardware config) |
| `configs/sim/corexy-4z-ebb36.kdl` | CoreXY, four Z motors on a simulator-only 7-port mainboard (`configs/sim/kiseki-sim-mainboard`), Z probe on the EBB36's `Probe` header on CAN |
| `configs/sim/sovol-zero-sim.kdl` | simulator-only model of a fast CoreXY (1,200 mm/s, 40,000 mm/s^2, 152 mm bed; USB main board, CAN toolhead), for host-speed measurements |

Units are mm, mm/s, mm/s^2, A unless the property name says otherwise.

```kdl
format-version 1
include "common.kdl"                  // before any other node; repeatable
remove stepper "z3"                   // removes a node the includes define (at any depth)

machine {                              // optional, machine-level settings
    faulted-release-timeout 600        // seconds (1 to 86400) or "off"; default 600
    idle-timeout 1800                  // seconds (1 to 86400) or "off"; default "off"
    realtime-priority #true            // relay threads ask for SCHED_FIFO; default #true
    password "kiseki"                  // the API password (default "kiseki"); #false: API tokens only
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
        step-output "burst"            // "burst" | "precise-ring" (EXPERIMENTAL, every STM32 and the GD32F425) | "precise-dma" (STM32H7 only) | "precise-pio" (RP2040 only, a board of at most four steppers)
        step-edges "rising"            // "rising" (default) | "both": every STEP edge is a step (step-output "burst" and "precise-dma" only; every driven motor needs a TMC2209 or TMC5160 on a register bus)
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
toolhead "t0" {                        // "Toolhead" below; tool=0 by default
    heater "hotend"                    // the heater melting its filament (required with an extruder)
    part-fan "part"                    // M106/M107 without P (optional; a manual fan)
    extruder {
        stepper "extruder"             // required: the stepper(s) driving the filament
        max-velocity 50                // filament mm/s in moves with X/Y/Z (default 50)
        max-accel 5000                 // filament mm/s^2 (default 5000)
        max-extrude-only-velocity 60   // retract/unretract/priming (default max-velocity)
        max-extrude-only-accel 5000    // (default max-accel)
        instantaneous-velocity 1       // filament speed step allowed at a junction (default 1)
        // pressure-advance 0.04       // s, off by default ("Pressure advance" below)
        filament-diameter 1.75         // default 1.75
        nozzle-diameter 0.4            // default 0.4
        max-extrude-cross-section 0.64 // mm^2 per mm of path (default 4 x nozzle^2)
        min-extrude-temp 170           // default 170 °C
        allow-cold-extrusion #false    // default #false, see below
        retraction { length 0.8; speed 35; }   // G10/G11 ("Firmware retraction" below)
    }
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
        xy-speed 50                   // Z only: speed of the move there (default: the slower of the X and Y homing speeds)
        hop 5                         // move the axis 5 mm toward position-max first
    }
}
bed-bounds {                          // optional: the printable area ("Bed bounds" below)
    min 0 0
    max 300 300
}
```

### Devices and links

Devices are named by their **device id**: the USB serial number, also
returned by the stable identify ([protocol.md](protocol.md) "Identify:
the stable part"). `ks-device devices [--can can0]` lists the ids present
(passive). Bring-up: [host-architecture.md](host-architecture.md) "State
machine".

| link form | meaning |
|---|---|
| `link "usb" id="<id>"` | finds `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00` (`-if01` for an image with a CAN bridge) |
| `link "usb" path="..." [id="..."]` | any serial path (USB or UART); `id=` checks the device |
| `link "uart" path="/dev/ttyS1" [id="..."] [baud=250000]` | a board's UART link: `path=` required (no discovery on a UART); `baud=` 57600..12000000, default 250000, opens the port at that rate (8N1, no flow control; a rate the port reports more than 2 % off is refused) and builds the image with it (`uart-baud`; the firmware refuses a rate its USART clock misses by more than 1 %, [fw/README.md](../fw/README.md) "UART link"). Every bring-up (start, reload, reconnect) first stays silent on the port for the longest host-loss timeout the board may run plus 2 s (7 s by default), so that a previous host's session has ended on the board ([protocol.md](protocol.md) "Stream framing"). `baud=` only on a UART link, `bitrate=` only on a CAN link |
| `link "can" interface="can0" id="<id>"` | both required; node ids are assigned by discovery at every start ([protocol.md](protocol.md) "CAN discovery"); `node-id=` is refused |
| `link "process"` | a board that is the Linux host itself (`mcu "linux"`, [board-definition.md](board-definition.md#a-sensor-on-the-linux-host)): the daemon starts the device as a process of its own (`kiseki-linux`) at every bring-up; takes no other property |
| `link "usb" sim=#true [id=]` | simulated device; reports `id=` or the device name |

* Whenever `id=` is given, bring-up checks the device reports it
  (`IdMismatch`). A configured CAN id that discovery did not find, or found
  twice, is a bring-up error listing the ids found; unconfigured CAN devices
  are notes. Two devices with one `id=` are a config error. Discovery is
  refused while another host is active unless `--force-can-reset`.
* Errors of a device whose board or link does not resolve are reported
  once. A board file with `simulated #true` is refused on a real link and
  by the firmware build.

| device key | values (default) | meaning |
|---|---|---|
| `bridge "<board CAN link>" interface="<if>"` | at most one | the image forwards that CAN link to the host as a gs_usb interface on the same USB device; devices whose `link "can" interface=` is `<if>` go through it |
| `max-clock-uncertainty-us` | 50..5000 µs (350) | largest clock-model uncertainty to start a move or a triggered move; above it 3 re-syncs, then a refusal, never a fault ([host-architecture.md](host-architecture.md) "Clock maintenance"). Raise it for a noisy link (the Eddy USB) |
| `merge-tolerance` | 0..1 µstep (0.25 on CAN, 0.1 on USB/UART) | how far a merged segment may deviate from the ideal trajectory (bounded, not accumulating); 0 = exact merging only ([host-architecture.md](host-architecture.md) "Queue-time guarantee") |
| `host-loss-timeout` | 1..86400 s or `"off"` (5) | without a host message this long the device stops motion and releases every driver ([protocol.md](protocol.md) "Host-loss watchdog") |
| `heat-without-watchdog` | `#true`/`#false` (`#false`) | accept an image built without the watchdog ([thermal.md](thermal.md)) |
| `jumper "<name>" on\|off` | | the board's jumper states |
| `bootloader`, `flash-kib` | | override the board file's |
| `firmware { }` | | image properties, "The `firmware` node" below |

* `bridge` rules (load errors): the device is on its USB link; the board
  has a CAN link of that name not sharing the USB link's pins; `interface=`
  is a Linux name (1 to 15 characters, no `/`, `:` or space); no two
  bridges name one interface; no `bitrate=` (the OS sets the rate; the
  toolhead's must agree). `cargo fw` derives `can-bridge "<link>"` and
  refuses a board without `hse-hz`, a CAN link on FDCAN other than FDCAN1,
  and pins shared with USB. Built for the STM32H723, STM32H743 and STM32H750; any
  other chip is refused by `cargo fw`, every real bring-up and `ks-printer
  check` without `--sim` (`kiseki_board::build_target::can_bridge_refusal`).
  Bring-up opens the bridging device first and waits up to 5 s for the
  interface ([host-architecture.md](host-architecture.md) "State machine").
* `host-loss-timeout`: the device boots with 5 s whatever the config says,
  so the setting holds only while a host has set it since the last reset.
  `"off"` keeps the motors holding when the host dies, but every bring-up
  by a new host releases the drivers anyway (setup, or the cleanup of a
  failed bring-up), so it holds only while no host connects.

### Board and include search

**Boards.** `board="<id>"` is a bare id (a `/`, `..` or `.board.kdl` is an
error), the stem of `<id>.board.kdl`. First match wins: each `--board-dir
DIR` in order; the config file's directory; `boards/` beside it;
`../boards/` from it; last, when the program runs from a release package
or a deploy tree, that tree's `configs/boards/`.

* Relative to the top config file as given (a symlinked config is
  searched beside the link), never the working directory, also for a
  device declared in an included file. A missing default directory is
  skipped; a missing `--board-dir`/`--include-dir` is an error.
* **Release package.** A program runs from a release package when the
  directory above its own `bin/` holds `fw/Cargo.toml` and `configs/` (the
  same rule by which `ks-fw` finds the tree it builds,
  `kiseki_config::search::package_root`; a symlink to the program
  counts, a copy does not). Then the package's `configs/` is the last
  include directory and its `configs/boards/` the last board directory,
  for every program that reads a printer config (`ks-printer`, `ks-fw`,
  `ks-device`). So `~/.config/kiseki/printer.kdl` can say
  `include "printers/sovol-zero.kdl"` and name the shipped boards with no
  option. The configs in `configs/sim/` name simulator boards that are
  in `configs/sim/`, not `configs/boards/`: including one needs
  `--board-dir <package>/configs/sim`.
* **Deploy tree.** A program in the `bin/` of a `scripts/deploy.sh` tree
  searches that tree's `configs/` the same way. The tree is told by the
  file `DEPLOY` and `configs/` above `bin/`
  (`kiseki_config::search::deploy_root`). It is a release package in no
  other respect: `ks-fw` builds and saves no images there, and the setup
  page may write a printer config kept in its `configs/`.
* A checkout (`cargo run`, `target/release/`) has no such
  default: a config outside the repository there needs `--board-dir
  <repo>/configs/boards` (and `--include-dir <repo>/configs`).
* A board's `based-on` id is looked for in the same list first, then
  beside the board file naming it (`docs/board-definition.md`, "Basing
  one board on another"): a board earlier in the list overrides a base of
  the same id further down or beside the board file, with a warning. The
  board hash does not depend on where a file was found, nor does the
  image build hash. A saved image's key holds the names and contents of
  the board files the build script reads (the chain, or the merged board
  when its base comes from the search), so another base gives another
  key; the key's `board` option is the id for a board of the tree `ks-fw`
  builds from, the file's path only for another one.
* Not found: the directories searched are listed with suggestions, those of
  the release package or deploy tree included. `ks-printer check` prints where each board
  came from (`(the release package's)` after a package board) and each
  of its bases (`based on <id>: <file>`), and notes a board or base
  shadowed further down the list.
* A simulator-only board (`simulated #true`) is refused on real links and
  by the firmware tool.

**Includes.** `include "<file>"` is a file name relative to the including
file, then each `--include-dir DIR`, then the directory above the
including file's, if that is a shipped `configs/` (named `configs`, with
`boards/`, `macros/`, `machines/` and `printers/` in it; its real name,
symbolic links followed, and above the link for a symlinked config file),
then the
`configs/` of the release package or deploy tree (above); absolute paths
are refused. So `include "printers/sovol-zero.kdl"` works in a file of
`configs/machines/` in a checkout too. Cycles and a depth above 16 are refused.
A file may be included once per config: a second `include` of the same
file, through another file too (`a.kdl` and `b.kdl` both including
`common.kdl`), is an error ("included a second time"; include each file
once). The daemon (`ks-printer serve`: at start, at each reload and for
the setup page's checks) reads at most 128 files and 8 MiB in one load,
board files included.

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
* The same node may be written more than once in one file. The later one
  merges into the earlier exactly as a later layer would, by the rules
  below: a second `z-tilt` block with `point`s replaces the first's set,
  a second `endstop ...` line replaces the first whole (so does a board
  header's `pin` line written again). A property written twice on one
  node is an error, also on a node a later one replaces or removes.
* Merge. A node with the identity of one already there merges into it:
  properties key by key, children recursively, new children appended. At
  the top level the identity is the type and, for the named types (list
  below), the name; `kinematics`, `probing`, `machine`, `z-tilt`,
  `quad-gantry-level`, `bed-mesh` and the other unnamed nodes by type alone. A block child
  without a name (a toolhead's `extruder`, its `retraction`, an axis'
  `homing`) merges the same way.
* A `gcode-macro` never merges. Written again, in a later layer or lower
  in the same file, it replaces the earlier one whole. With
  `rename-previous=` it goes after the earlier one and both stay ("Macros"
  below); a later plain `gcode-macro` of the name, or a `remove`, takes
  out all of them.
* Arguments. A node's arguments beyond its name may be left out
  (`kinematics { max-velocity 400 }` keeps `"corexy"`); given, they
  replace. A heater's `control` of another kind replaces the earlier one
  whole (`control "model"` over `control "bang-bang" { hysteresis 1 }`
  keeps no `hysteresis`); of the same kind, or with the kind left out, it
  merges child by child. Any other changed kind merges like anything
  else: the values of the old kind stay (stale kinematics roles) and are
  then ordinary errors, with a note naming the change; write `remove
  kinematics` before the new one to start afresh.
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
* An eddy probe's `calibration` never merges, since its values belong to
  one measurement. Written again, it replaces the earlier one whole.
* Keyed children are identified by their first argument as well: a
  device's `jumper`, a `stepper-mirror`'s `stepper`, a `z-tilt` `pivot`,
  a macro's `param`, a `resonance-test`'s `accel`. A plugin's options are
  children by name.
* List children replace as a set: the `point`s of a `z-tilt` or a
  `quad-gantry-level`, and a `sensor-type "points"` curve's `point`s. A layer that writes one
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
  those changes are lost. An empty block (`stepper-mirror {}`,
  its lines commented out) merges like any node: it changes nothing.
* Diagnostics name the file and line each value was written at, also
  those of the checks made after the parse (a `run-current` above
  `max-current`, a `max-target` not below `max-temp`, a homing speed
  above the axis limit, a z-tilt `max-correction` above `max-skew`, a
  bed-mesh fade span): of two values compared, the one written last.
  A value missing because a `remove` took it out is reported at the
  `remove`; a kinematics role the kind needs but nobody wrote, at the
  kind (`kinematics "cartesian"`). Checks about a node as a whole (two
  buses on the same wires, one accelerometer per device) stay at the
  node's first definition. A relative path (a macro's `gcode file=`, a
  plugin's `path=`) is relative to the file that wrote it.
* Warnings of the layering (a `remove` of the file's own node, a block
  skipped by `depends-on`) are shown by `ks-printer check` and the
  daemon; `cargo fw` does not print them.
* `ks-printer check --effective` prints the merged config (K-807): the
  merged tree as KDL, every line ending in `// file:line` of the node and,
  when they differ, of each argument or property written elsewhere
  (`max-velocity 250  // crankyfrank.kdl:56`). Strings are quoted, numbers
  keep their kind, a multi-line string (a macro body) is printed as a raw
  multi-line string. Only the reading and the merge run, so a config whose
  typed check fails is still printed (its errors on stderr). The text
  loads to the same typed config when saved beside the top file (tested
  for every config under `configs/`): a relative `path=` / `gcode file=`
  written in an included file in another directory is rewritten relative
  to the top file's directory. The saved data is merged in as the last
  layer (the header names it); `depends-on` lines and the blocks they
  skipped are not in the text. A top-level `remove` leaves no trace in
  the output. `ks-device board check
  --effective` does the same for a board file and its `based-on` chain
  (`Board::effective`); the renderer is `kiseki_kdl::effective`.

**Saved data** (user decisions 2026-12-15, K-864). For the top-level
config `<stem>.kdl` (the file `--config` names), `<stem>.saved-data.kdl`
beside it is loaded when it exists, as the last layer: after the top file
and all its includes, so its values win. It is an ordinary layer (it
needs `format-version 1`, may `remove`, is checked and diagnosed like any
file) except that it takes no `include`; an included file's own
`.saved-data.kdl` is not read. A file with no nodes (empty, or only comments)
counts as missing. Calibrations write their results there: the eddy
probe's map ("Eddy-current probe" below) and its tap's `sensitivity` and
`adjust`, a load cell's delay, a heater's
`control` and an axis' `input-shaper`. You never have to edit it, but may. Code: `crates/kiseki-config/src/saved_data.rs`.

* A result is one block: a top-level node of the config holding
  `depends-on` lines and the result's own children, e.g.
  `eddy-probe "eddy" { depends-on eddy-probe "eddy" { drive-current 15 };
  calibration { ... } }`. Saving a result replaces the block with the
  same node (type, and name for a named type) and the same result
  children (their types, `depends-on` aside); with none it is appended,
  and a missing file is created with a short header. When a user copied
  a block, the first is replaced and the later copies deleted (they would
  override it). The rest of the file stays byte for byte (its comments,
  layout, other blocks and a user's own lines; the comments above the
  replaced block stay too): the text is edited at the block's position.
  The write is atomic (a temporary file, fsync, rename, directory fsync).
  A file that is not valid KDL is never overwritten: the calibration is
  refused before it runs.
* A heater's `control` and an axis' `input-shaper` in the saved data win
  over the config's. To set one by hand, change it in the saved data, or
  delete its block there and write it in the config.
* Every value of the config (or its includes) that the saved data replaces
  with another gets a note naming where each is written:
  `PrinterConfig::overridden`, printed by `ks-printer check` and returned
  in the `output` of `config.reload`. It is no warning and stops nothing,
  the start prints none, and it quotes no value. A value the saved data
  only adds, repeats, or takes out whole (`remove control`) has no note.
  The value not used is not checked: a wrong one is an error only when it
  is used.
* The block of a heater is `heater "<name>" { depends-on heater "<name>";
  control ... }`, with `depends-on fan "<fan>"` as well when the model was
  measured with one. A `response` in a config's `control "model"` stays in
  force under a saved model, which does not write one. Saved are the
  figures as the text shows them, and in force at once is what the config
  loads with the block in it. A result with which the config would not
  load, or which a later block for the same heater overrides, is not saved
  and not used (`PrinterConfig::with_saved_control`, `with_saved_shaper`).
* Under `--sim` results go to `$TMPDIR/kiseki-sim-<stem>.saved-data.kdl`,
  never beside the real config (the real one is still read). That file is
  written, not read: a result is in force until a reload or restart.
* Saved data is a host file next to the config: it is not committed for
  the configs in this repository (`.gitignore`).

**`depends-on`** (user decisions 2026-12-15). `depends-on <path> [{
<values> }]` inside a block, in any layer of any file (printer configs
and board files alike), guards that block, the node whose children
include it:

* The block is used only when the node at `<path>` exists in the merged
  tree before the block applies, and, when a child block is given, has
  the values it names. Otherwise the whole block (its properties too) is
  skipped with a warning at the `depends-on` line (with a did-you-mean
  for a misspelt type or name, or the value found), and the result so far
  stays as it was. A skipped block stays in the file. A skipped
  calibration leaves the value of a lower layer in force, or the default.
  An eddy probe without a calibration in a lower layer is then not
  calibrated, and homing Z with it is refused. In an overlay a skipped
  eddy calibration has a further effect ("Overlays" below).
* `<path>` is always the full path from the top, type and key pairs:
  `depends-on toolhead "t0" extruder`, `depends-on device "main" jumper
  "X-DIAG"`, also inside a nested block. A word after a named type (or a
  keyed child, list above) is its name; every other word is a type.
* Values: each child of the `depends-on` block must match the child of
  that type (and key) at the path: its arguments when it gives any (all
  of them), each property it gives, its own block the same way. Only what
  it names is checked (`depends-on eddy-probe "probe" { drive-current 15
  }` does not look at the probe's other values). Numbers compare by value
  (`15` matches `15.0`). The arguments and properties on the node's own
  line (`kinematics "corexy"`, a probe's `bus=`) are not its children
  and cannot be named. A value the config does not write (a default,
  a board probe's) is not in the merged tree and cannot be named: a
  result records those another way (the eddy calibration's `settings`
  line).
* The `depends-on` lines are removed by the merge: the typed config
  never sees them. Several `depends-on` lines in one block must all hold.
  At the top level of a file, with properties, or without a path it is
  an error.
* **Order.** "Before the block applies" means the layers below (the
  includes, for saved data the whole config) and what this file wrote
  above the block, in the node being merged into too. In a user's own
  files this is the include order: a block in an included `a.kdl` that
  depends on a node which a later include `b.kdl`, or the including file,
  defines is skipped, since that node is not there yet when `a.kdl` is
  merged. Put the `depends-on` in the file that comes after the node it
  names (saved data always does).

### Kinematics and steppers

**Roles.** `kinematics` maps roles to freely named steppers: cartesian
`x`, `y`, `z`; CoreXY `a`, `b`, `z`. A role takes one or more steppers
(`z "z-left" "z-right"`, dual X `x "x1" "x2"`): several motors in
parallel. The extruder's steppers are not a role: a toolhead's `extruder
{ stepper "..." }` names them ("Toolhead" below). Every role is required
and every stepper drives exactly one role or one extruder; errors name
unknown steppers (did-you-mean), a stepper named twice (naming both
places), a missing or foreign role (CoreXY has no `x`), a stepper driving
nothing.

**Motor groups** (`kiseki-config` `motor_group`). A role of two or more
steppers is a motor group (user decision, `docs/decisions.md` "Motor
groups"): the role line is the declaration. The same holds for a toolhead
extruder's `stepper` line (its messages name `toolhead "t0" extruder`): two
extruder motors on it share one stream, and a dual-motor extruder with
different gearing needs `group=#false` there. `group=#false` on the role opts
out (its motors run as independent motors); `group=#true` is the default
written out; any `group=` on a role of one stepper is refused. Every
grouped role is checked, whatever the device's step output (the output
only decides whether the group is used: the device reports its groups at
bring-up); an opted-out role is checked as before. Errors, at the role's
line, each pointing to `group=#false`:

* members on more than one device: ``kinematics role `z`: its steppers
  form a motor group but are on devices `main` (z-left) and `aux`
  (z-right)``;
* unequal microsteps per mm, compared exactly as rationals (full steps x
  microsteps / rotation distance): ``kinematics role `z`: its steppers
  form a motor group but step differently: z-left 200 x 16 / 8 mm = 400
  per mm; z-right 200 x 32 / 4 mm = 1600 per mm`` (when two rates
  print alike, the message adds that they are not exactly equal: a
  decimal rotation distance such as 0.1 is not exact in binary);
* a member above motor index 7 of its device (the wire's motor masks are
  8 bits).

Two members on one DIR pin cannot occur: the pin check above refuses
any MCU pin used by two steppers, group or not (and the device's `join`
refuses members sharing a DIR pin with different inversion).

Allowed in a group: different `invert-direction`, drivers, currents,
chopper modes, and different microsteps with equal microsteps per mm.
The loaded config lists the groups (`PrinterConfig::motor_groups`):
role, device, members ordered by motor index (the first, the lowest
index, is the leader the device streams to, whatever the order on the
role line), the members' motor mask and the inversion mask relative to
the leader (a member whose `invert-direction` differs from the
leader's).

**Firmware.** Every step output carries groups: `precise-ring`,
`precise-dma`, `precise-pio` and `burst`, on every chip the firmware
builds. `cargo fw` derives the build option `motor-groups` for a device
with a group (`motor-groups "M3+M4+M5"`: board motor names, groups
separated by `,`, members by `+`, in board order; in the build hash),
and the image builds the group code and a limit per grouping. At most four groups
per device (refused naming them); the firmware view (`cargo fw`)
reads `kinematics` for this and derives what the full load does. Board
mode (test configs, `cargo fw build --board`) names groups in the
firmware node: `firmware { step-output "precise-ring"; motor-groups
"M3+M4+M5" "M1+M2"; }` (each argument a group of two or more motors 0
to 7, each motor once; refused outside board mode). The repo configs whose images carry a group: the Trident's
main board on burst and on precise-ring
(`configs/printers/trident-manta-ebb36-precise-ring.kdl`), the SV06
ACE's main board (its two Z) and
`configs/sim/sovol-sv08-burst-groups.kdl` (the SV08's F103 main board,
four Z on burst).

`ks-printer check` prints a note (never an error) for a role with
`group=#false` where a group would change the limit (precise-ring; burst
on a G0 or F103; not where the limit is one for every grouping, as burst
on an H7 or F4), with the rates in steps/s per motor from the firmware
build's own limits: ``note: kinematics role `z` (printer.kdl:85):
group=#false: 3 independent schedules on device `main`, limit 3 per tick
(30 000 steps/s); as a group: 13 (130 000)``.

Layering: `kinematics` merges by type, and a role line is a leaf child
replaced whole by a later layer. A layer that opts a role out restates the
whole line, `z "z1" "z2" "z3" group=#false`; `z group=#false` alone is a
role that names no stepper (an error). Nothing needs `remove`.

**CoreXY sign convention**: with motor travel in mm of belt, `a = x + y`,
`b = x - y`: +X turns A and B forward, +Y turns A forward and B back.
"Forward" is after `invert-direction`. A mirrored machine swaps the names
or inverts one motor (check with a short jog).

| kinematics key | default | meaning |
|---|---|---|
| `max-velocity`, `max-accel` | required | toolhead limits (mm/s, mm/s^2) |
| `square-corner-velocity` | 5 | speed of a 90° corner at `max-accel`; 0 stops at corners ([motion.md](motion.md) "Cornering model") |

| stepper key | default | meaning |
|---|---|---|
| `motor="<device>:<motor>"` | required | the board motor port |
| `rotation-distance` | required | mm per motor rotation, 0.001..10000 |
| `full-steps-per-rotation` | 200 | up to 100000 |
| `microsteps` | 16 | power of 2 up to 256 |
| `invert-direction` | `#false` | host-side direction |
| `max-accel` | none | mm/s^2 of the motor's own travel (a CoreXY belt moves up to √2 x the toolhead) |
| `run-current` | required on a TMC | RMS A; at most `max-current` and the chip's full scale |
| `hold-fraction` | 0.5 | hold current as a fraction of run |
| `max-current` | none | the motor's rating |
| `driver-mode` | `"stealthchop"` | or `"spreadcycle"` |
| `interpolate` | `#true` | TMC microstep interpolation |
| `driver "<kind>" ...` | | the module in a board socket, below |

**Checked against the board:** device, board, link and jumper names (with
did-you-mean); stepper and input resources, one motor per stepper, each MCU
pin used once; an endstop sharing its pin with a DIAG through a fitted
jumper (error; position unstated: warning); driver current only on a
TMC with a register interface and sense resistor; a homing position inside
the limits and a homing speed within the axis limit. TMC2209 full scale:
`0.325 V / (R + 0.02 Ohm) / sqrt 2` (1.768 A at 0.11 Ohm).

**Driver sockets** (`driver "socket"` in the board file). The stepper
names the module:

| module | properties | notes |
|---|---|---|
| `tmc2209` | `sense-ohm=` 0.01..1.0 (required), `address=` 0..3 (0) | on a socket with a `comm-pin`: configured over that line ([tmc2209.md](tmc2209.md)) |
| `tmc5160` | `sense-ohm=` (required), `bus="<spi-bus>"` (required) | only on a socket whose board entry names an SPI bus; the line is its chip select; `run-current` at most 0.325 V / sense-ohm / sqrt 2; no sensorless homing ([tmc5160.md](tmc5160.md)) |
| `plain` | none | STEP/DIR only (A4988, DRV8825, a TMC in standalone mode) |

* A module is a build fact: `cargo fw` puts it in the image's driver table
  (`socket-modules`, below), its motor is gated from boot, and bring-up
  sets it up and verifies it; a config whose modules differ from the
  image's fails the build-hash check. A module that does not answer fails
  bring-up naming the socket and what to check.
* A soldered TMC5160 (board `driver "tmc5160" { spi-bus cs= }`) names its
  declared bus with `driver bus="<spi-bus>"` (no kind). A soldered TMC2209
  on its own line (board `driver "tmc2209" { comm-pin address= }`) needs no
  `driver` line. Both take the stepper's current keys.
* Any other socket (no module, `plain`, no comm line) refuses the current
  keys and warns that the module's VREF potentiometer sets its current.
* Declaring the first `spi-bus` on a device changes its build hash (new
  image).

### Axes, endstops and homing

**Endstops belong to the axis** (`axis "x" { endstop ... }`), not to a
motor; an `endstop` in a `stepper` is refused. One endstop per axis;
several Z motors home together on it. Homing needs an endstop; an endstop
without homing is a warning. Mechanism: [host-architecture.md](host-architecture.md)
"Homing".

| axis key | default | meaning |
|---|---|---|
| `position-min`, `position-max` | required | soft limits, within ±100000 |
| `max-velocity`, `max-accel` | the kinematics' | the axis's own limits (mm/s, mm/s^2), on top of the toolhead's: a move slows until every axis is within its share. `max-accel` also limits the axis's velocity step at corners ([motion.md](motion.md) "Cornering model") |
| `endstop "<pin ref>" trigger="low\|high" [pull=] [min-duration-us=]` | | a switch input |
| `endstop stall="<stepper>" threshold=N [current=A]` | | sensorless homing (below) |
| `endstop eddy-probe="<name>"` | | Z only ("Eddy-current probe") |
| `endstop load-cell="<name>"` | | Z only: home and probe through that `load-cell` ("Load cell") |
| `probe-offset x= y=` | none | Z only: the switch probe's X/Y minus the nozzle's, for probing ("Z tilt", "Probing") |
| `input-shaper` | none | X/Y only ("Input shaping") |

| `homing` key | default | meaning |
|---|---|---|
| `direction` | required | `"min"` or `"max"`: which end the endstop is at |
| `position` | that end | axis position at the endstop |
| `speed` | required | first approach, mm/s |
| `second-speed` | speed / 5 | slow approach; an error with `second-approach #false` |
| `second-approach` | `#true` | `#false`: the fast trigger is the reference |
| `retract` | 5 | mm, up to 1000; back-offs are 2 x this |
| `accel` | the axis limit | |
| `xy-position X Y` | none | Z only: home Z there (inside the X/Y limits; needs X/Y homed) |
| `xy-speed` | the slower X/Y homing `speed` | Z only, with `xy-position`: mm/s of the move there; its acceleration is the smaller X/Y homing `accel` |
| `random-distance` | 0 | Z only, with `xy-position` and a load cell or an eddy probe's `tap`: mm, up to 100; how far from the nozzle's place at the homing spot the nozzle may touch the bed to home. The nozzle, and for a tap the coil, must reach the whole disc |
| `hop` | 5 for a Z with `direction "min"`, at most half its travel; else 0 | mm, signed (+ toward `position-max`), below the axis travel: the axis moves by it before a homing that includes it (below) |

**Hop** (`hop`): at the start of every homing that includes the axis
(`G28`, `G28 Z`, `ks home`, the API), before any axis of that homing
moves, each included axis with a `hop` other than 0 moves by it, Z first (so the
nozzle is lifted before any X/Y motion), then X, Y, at its homing
`speed` and `accel`. A homed axis moves to its position plus the hop,
clamped to its limits (no move at the limit). An unhomed axis moves the
hop blind, its motors alone, and stays unhomed: an axis already at the end
it hops toward drives into it for that distance. Positive is toward
`position-max`, so `hop 5` on Z lifts the nozzle on every kinematics. A
homing that is refused moves nothing, its hops included; a failure after a
hop moved leaves every axis unhomed. What can be found out before the hop is:
an endstop that cannot be read, a device clock too poor for the approach, an
eddy probe reading that is not plausible. Z tilt's own re-homing of Z does not
hop, and homing X or Y alone does not run Z's hop.

A Z that homes to `min` hops without being told to, so that a nozzle on the
plate is not dragged across it: 5 mm, or half the Z travel where that is
less. `hop 0` turns it off. The default and a written `hop` differ in one
thing, an unhomed Z. A written one lifts it at every homing. The default one
lifts it to 5 mm above where the first such hop found it and no higher,
until Z has its reference again, so homings that fail one after another do
not walk Z into its top. A homing cut short at the bed leaves Z low again,
and the next one lifts it. An unhomed Z that stands within the hop of its top
drives into it. Two limits of the default hop, after a homing that failed:

- Z that moves with the motors released is not noticed, whether it is turned
  by hand or sinks by its own weight. The next homing may then not lift it.
- Where Z was found is forgotten when the daemon restarts, so each restart
  allows one more lift.

The distance an approach may cover (the axis travel plus twice the `retract`,
or an eddy probe's `home-max-approach`) counts from where the axis stood before
the hop.

**Trigger inputs**: any pin the board breaks out: a board `input`
(`main:X-STOP`), a header pin (`main:EXP1.8`, `tool:Probe.1`) or a raw MCU
pin that is one of those (`main:@PC14`). Refused: a pin used on-board with
the chosen link (USB, SWD, buses, driver lines, steppers, heaters, fans,
LEDs), a pin the board file does not break out (describe it in a board
file `based-on` the vendor's), a DIAG pin by its `X.diag` name (use
`stall=`), the same MCU pin used twice.

**Pull**: `pull="up"|"down"|"none"` overrides the board's MCU pull for that
pin; the board's `external-pull=` resistor is a fact. An MCU pull against
the external one is a warning (they only form a divider). No pull at all
is a warning at load and bring-up, `endstops` marks the reading
meaningless, and homing refuses while such an input reads triggered.
Bring-up sends and verifies the effective pull. A switch on an input
that a driver's DIAG output also reaches is a warning: through a jumper
whose position is not stated (state it with `jumper "<name>" off`; fitted
is an error), or wired together on the board with no jumper (the switch
works against the driver's output; home sensorless instead).

**Sensorless homing** (`endstop stall="<stepper>" threshold=N`): homes on
that stepper's TMC2209 StallGuard DIAG output ([tmc2209.md](tmc2209.md)
"Sensorless homing", "Tuning the threshold"). `threshold` is SGTHRS
1..255 (higher = more sensitive), required, tuned with `STALLGUARD_TUNE
AXIS=`. A DIAG jumper on the way must be stated `on`. The stop covers
every motor of the axis; a SpreadCycle driver switches to StealthChop for
the move and back, the motors kept enabled. `current=A` sets every axis
motor's run current for the homing (hold follows `hold-fraction`); tune
`threshold` at that current. Z may home this way like X and Y. If a
register write of the chopper or current change fails part way, that
motor is released and the machine faults. Errors:

* no such stepper, or one that does not move the axis; no TMC2209 on its
  register line; a board that does not route that DIAG; one stepper as the
  stall stepper of two axes;
* `stall=` with another endstop on the axis, or without `homing`;
  `second-speed` or `second-approach #true`;
* a homing speed below 1 rev/s of the motor (StallGuard is enabled at
  half the homing speed, `STALL_ENABLE_FRACTION`, which must be at least
  `STALL_MIN_RPS` 0.5 rev/s; 40 mm/s on 40 mm pulleys);
* an acceleration distance `speed^2 / (2 accel)` not below `2 x retract`;
* `current=` not in (0, 10], above an axis motor's `run-current`,
  `max-current` or chip limit, or on an axis with a motor without a
  TMC2209 on its line.

```kdl
device "main" board="btt-octopus-v1.1-h723" { link "usb" id="..."; jumper "MOTOR0-DIAG" on; }
axis "x" {
    position-min 0; position-max 300
    endstop stall="belt-a" threshold=80 current=0.4   // tune on the machine
    homing { direction "max"; speed 50; retract 5; }
}
```

### Bed bounds

The printer's printable area, in nozzle X/Y. Optional, at most one. Code:
`crates/kiseki-config/src/bed_bounds.rs`.

```kdl
bed-bounds {
    min 0 0        // X Y of the front left corner (required)
    max 300 300    // X Y of the back right corner (required)
}
```

It is not a motion limit. Moves outside it stay allowed, up to the axes'
`position-min` and `position-max`, so the toolhead can still reach a purge
bucket or a tool dock beside the bed. The bed mesh keeps its own
`min` and `max`. `ks-printer check` prints the area.

Load errors: `min` or `max` missing, `min` not below `max` on both axes, a
corner outside the X or Y axis limits, a number that is not finite, an
unknown child. A layer that narrows the X or Y travel to less than an
included area must also give a smaller `bed-bounds`, or `remove
bed-bounds`. Layers merge corner by corner: a layer that writes only
`max` keeps the included `min`, and a corner written again replaces the
earlier one.

### The `machine` node

| key | values (default) | meaning |
|---|---|---|
| `faulted-release-timeout` | 1..86400 s or `"off"` (600) | release every driver after the machine has been Faulted this long; `recover` before cancels it ([host-architecture.md](host-architecture.md) "Faults") |
| `idle-timeout` | 1..86400 s or `"off"` (`"off"`) | once nothing has acted on the machine this long, release the motors (homing lost) and turn every heater and free fan off; a running or paused job, a command or queued motion keeps it from counting ([host-architecture.md](host-architecture.md) "Idle timeout") |
| `realtime-priority` | `#true` | relay threads ask for `SCHED_FIFO`; `--no-rt` also turns it off; never in the simulator ([host-architecture.md](host-architecture.md) "Link threads") |
| `password` | a string, or `#false` (`"kiseki"`) | the password of the daemon's TCP port, accepted wherever an API token is; `#false`: no password, API tokens only. Not empty, no space at either end, not 64 hex characters. Applied again at every config load (reload, SIGHUP); a change closes the connections opened with the old one ([06-running-kiseki.md](user/06-running-kiseki.md#access) "Access") |

### Toolhead

A toolhead is the assembly that lays down filament: its extruder, the
heater that melts the filament (with that heater's sensor) and its
part-cooling fan. `toolhead "<name>" [tool=<n>] { ... }` (keys in the
example above) puts it together from nodes named elsewhere: heaters, fans
and steppers stay top-level. A toolhead names no device: its parts may be
on the main board, on a toolhead board, or split.

* `tool=` is the number G-code selects the toolhead by (0 to 99), each
  number on one toolhead only. With one toolhead it may be left out (0);
  with two or more every toolhead needs it. A name of the form `t<n>` must
  match it (`toolhead "t2"` without `tool=2` is refused); the shipped
  configs use `t0`. The daemon API's id is `toolheads.t<n>` by this
  number, with the toolhead's name and its parts by id
  ([dev guide](dev/09-host.md#the-object-model)); `ks-moonraker` reports
  its heater as `extruder` ([Moonraker shim](user/16-fluidd-and-mainsail.md)).
* `heater "<heater>"`: required with an extruder. M104/M109 address it,
  whatever its name. The heater is of kind `hotend` unless it writes a
  kind; another written kind is refused, and so is a heater without
  `kind` whose name makes it the bed or the chamber (`bed`, `chamber`):
  write `kind "hotend"` in it if it really is the hotend. A heater
  belongs to at most one
  toolhead. A heater of kind `hotend` that no toolhead names loads with a
  warning (M104 cannot reach it).
* `part-fan "<fan>"`: optional. M106/M107 without `P` set it; without a
  `part-fan` they are refused (address a fan with `P<n>`), and a
  toolhead with an extruder but no `part-fan` loads with a warning. It
  must be a manual fan (no `heater`, `with-motors` or `cool`), of one
  toolhead.
* `extruder { ... }`: optional, at most one. `stepper "<s>" ["<s>" ...]
  [group=#false]` is required: the stepper(s) that drive the filament,
  two or more a motor group by the rules of a kinematics role ("Motor
  groups" above). Every other key is the extruder's: limits, pressure
  advance, filament and nozzle, retraction, `min-extrude-temp` (default
  170 °C). E is planned with X/Y/Z on any device. Without an extruder E
  moves are refused.
* A toolhead with neither a heater nor an extruder is refused.
* **One toolhead.** Tool changing is not built: a config with two or more
  toolheads is checked in full, then refused (`remove toolhead "<name>"`
  in a layer above takes the others out).
* **Older forms are refused**, each with the toolhead block to write
  built from the config's own names: role `e` in `kinematics`, a
  top-level `extruder` node, `heater` inside an extruder, and
  `min-extrude-temp` on a heater. The block names as `part-fan` the fan
  M106 without `P` drove in the older form: the manual fan named `part`,
  else the first manual fan. `ks-fw` refuses these forms too, but it
  does not check the toolhead rules above (two toolheads, an extruder
  without a heater): the daemon's load does.

Limits and safety:

* A move with X/Y/Z motion keeps the filament within `max-velocity` and
  `max-accel`; extrude-only moves use `max-extrude-only-*`. A move
  extruding more than `max-extrude-cross-section` mm^2 per mm of path is
  refused (catches E in mm^3).
* **Cold extrusion**: an E move is refused when queued unless the
  toolhead's heater reads at least the extruder's `min-extrude-temp`; a
  feeding move is also refused when the target was turned down below it
  with none queued again. `allow-cold-extrusion #true` bypasses (filament
  unloaded only). Mechanism: [host-architecture.md](host-architecture.md)
  "Thermal with continuous motion", [thermal.md](thermal.md) "Cold
  extrusion at queue time".

### G-code behaviour

M104/M140/M106/M107 take effect at their point of the print (queued);
M109/M190 flush the queue, set the target and wait; temperature readings
are instantaneous ([host-architecture.md](host-architecture.md) "Thermal
with continuous motion").

**Unknown G-code commands**: the default policy (`harmless`) skips, with
one note per name, only commands that can never affect motion, temperature
or safety: `M73`, `M117`, `M118`, `M300`, `M75`, `M77`, `M31`, `M115`,
`M110`, `SET_PRINT_STATS_INFO`. Any other unknown command stops the job.
`G10`/`G11` are built in (bare forms only; any word is a parse error), so
`warn` and `ignore=` never skip them. CLI `--unknown error` (every unknown
is an error), `ignore=M...` (adds names), `warn` (skips everything:
unsafe on a real printer). Supported commands:
[user/14b-supported-gcode.md](user/14b-supported-gcode.md).

### Value ranges

Refused outside: `rotation-distance` 0.001..10000 mm, velocities and
homing speeds up to 10000 mm/s, accelerations up to 1e7 mm/s^2, currents
up to 10 A, `retract` up to 1000 mm, positions within ±100000 mm,
`full-steps-per-rotation` up to 100000. A Z homing `xy-position` lies
inside the X and Y limits.

### One namespace per config

A name is not empty and contains no `.`, `:`, `@`, `"` or control
character (it becomes part of API ids and macro names,
`printer.heaters.bed.temp`). Every named top-level node shares one
namespace after layering: no two nodes may share a name whatever their
types (`name `x` is used twice: stepper "x" at p.kdl:15:1 and axis "x"
here`). The firmware view checks the same. Named types
(`parse.rs` `NAMED_TYPES`): `device`, `stepper`, `axis`, `heater`, `fan`,
`temperature-sensor`, `led`, `neopixel`, `i2c-bus`, `spi-bus`,
`eddy-probe`, `accelerometer`, `load-cell`, `emergency-stop`, `toolhead`,
`gcode-macro`, `plugin`. Singletons (`machine`, `kinematics`, `probing`,
`z-tilt`, `quad-gantry-level`, `bed-mesh`, `bed-bounds`, ...) and
children are not in it. Board objects live in the board's namespace
([board-definition.md](board-definition.md) "One namespace per board"),
referenced as `<device>:<name>`. A reference that finds the name on
another kind says what it found. The example configs name steppers
`stepper-x` etc., since axes take the letters.

### Device ids, `previous-id` and the `firmware` node

**`id=`** is the id the device has: the host finds and checks it, and
`cargo fw build --config <config> --device <name>` bakes it into the
image (not for `sim=#true`; without `id=` the image derives one from the
chip's unique ID). Renaming a board is changing `id=` and flashing.

**`previous-id="..."`** (needs `id=`, differs from it and from other
devices' ids and previous ids): the id before a rename. Never used to
connect; a device found under it (USB by id, CAN discovery, or Identify on
a `path=` link) is reported as running old firmware that must be rebuilt
and flashed.

**Chip-suffixed ids** (`id-suffix="chip"`, the only value): `id=` is
`<prefix>-xxxx`, `xxxx` the first four hex digits of the board's Katapult
CAN UUID (bytes 0 and 1 of `uid_hash`, low byte first, [protocol.md](protocol.md)
"uid_hash"). The image carries only the prefix and the flag, so identical
boards with identical configs share one image and build hash; each board
appends its suffix at start.

```kdl
device "tool0" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"
}
```

Rules: `id=` required, ending in `-` and four lowercase hex digits, the
prefix a valid id of at most 15 characters. The suffix is Katapult's UUID
(`--katapult-uuid`), or `ks-device --can can0 --id <id> identify` on a
running board. A chip without an informative id (simulator, all-0x00 or
all-0xFF bytes) reports `<prefix>-none`, which matches no config. Two
boards with one suffix (about 1 in 65536 per pair) are both refused at
bring-up.

**The `firmware` node** holds image properties nothing else in the config
says (keys in the example above; each optional, once; unknown keys are an
error with a suggestion; the host ignores the node at run time). Syntax is
checked on load; what depends on the board is checked by `cargo fw` with
the key's line. Other build options come from the config's facts: the
link, `bootloader`, `flash-kib`, `heat-without-watchdog`, the CAN
`bitrate=`, the declared buses, a `neopixel`, the steppers
([user/04-building-firmware.md](user/04-building-firmware.md),
[fw/README.md](../fw/README.md)). Every option is in the build hash; the
link kind, bootloader offset and `flash-kib` are in its must-match word
(changing one needs `--allow-link-change` or `--force-firmware-change` at
flash time; any other change is a note there and a refusal at startup
until reflashed). On an RP2040 the one bootloader
offset is `bootloader "katapult" offset=0x4000`, and only on a CAN link
([rp2040.md](rp2040.md) "Behind Katapult").

**An RP2040 device** derives its options as an STM32 one does (the
`neopixel` option included, so a device without one has `neopixel
"off"` in its hash). Its firmware node takes `watchdog`, `log`,
`step-output "burst"` or `"precise-pio"` (the PIO step output: refused
for a board with more than four steppers or an active-low STEP pin,
[rp2040.md](rp2040.md) "Precise step output"),
`unused-motors` and `hardware-pwm`; `tick-in-ram` is refused (the image
always runs from SRAM), and so are the STM32's precise step outputs,
`spare-pins` and `status-pin` (not built for an RP2040 yet):
[rp2040.md](rp2040.md). On a CAN link its image has no LED driver: a
`neopixel` on the device loads with a warning and stays dark.

**Options from the steppers** (in the build hash: a change of used motors
or modules needs a new image):

* `unused-motors`: every board motor no stepper uses, plus the node's own
  list, is inert in the image (ENABLE held inactive, never stepped). A
  device without steppers has no step path (precise step outputs refused).
  Board mode adds none (a bench image keeps every motor; `ks-device` drives
  only motors of such an image or of the config). Naming a used motor is
  an error. A motor past the eighth that no stepper uses is refused.
* `socket-modules`: the module of every socket a stepper configures, as
  `<socket>=<kind>[@<address>]` in board motor order
  (`M1=tmc2209,M3=tmc5160,M5=tmc2209@1`). Never written in a printer
  config (an error naming the `driver` line); board mode names them:
  `cargo fw build --board btt-manta-m8p-v2.0 --config-node 'firmware {
  socket-modules "M1=tmc2209" "M5=tmc2209@1" }'` (checked as a config's:
  a socket with a `comm-pin`, a `tmc5160` with its `spi-bus` declared,
  address 0..3, each socket once).
* `motor-groups`: the motor groups of a device (above,
  "Motor groups"), board motor names in board order
  (`M3+M4+M5,M1+M2`). Never written in a printer config (its groups are
  its kinematics roles); board mode names them in the firmware node.
* **Idle comm pins**, `comm-pin-idle "<socket>=<state>" ...`: the state from boot of the comm
  pin of a socket with no module (no stepper, `plain`, or an unused
  motor), one string per socket:

  | value | pin from boot |
  |---|---|
  | `pull-up` (default) | input, MCU pull-up |
  | `pull-down` | input, MCU pull-down |
  | `float` | input, no pull |
  | `untouched` | never configured by the image |
  | `low`, `high` | push-pull output at that level |

  Errors: a socket with a module, an unknown name or state, a duplicate, a
  pin the config claims elsewhere. `cargo fw` also refuses `low` and
  `pull-down` on a socket of the SPI bus the image opens (a fitted module
  would see its chip select asserted) and warns on `float`/`untouched`
  there. On a board with a pull-up resistor on the comm line
  (`pull-up-ohm=`, the Manta M8P's 470 ohm) `low` and `pull-down` are
  refused (13 mA through it; the others read high). A TMC2209 left in a
  `plain` socket sees the line on PDN_UART: `low` turns its standstill
  current reduction on. In the hash without `pull-up` entries.

### Z tilt

Levelling a bed carried by three or more Z lead screws, or a gantry
lifted at its two ends by two, each screw on its own stepper. Procedure,
divergence, undo, coarse steps and the eddy re-homing:
[host-architecture.md](host-architecture.md) "Z tilt". Point measurement:
"Probing" below. Code: `crates/kiseki-config/src/ztilt.rs`.

```kdl
axis "z" {
    endstop "tool:Probe.1" trigger="low"   // the switch probe is the Z endstop
    probe-offset x=0 y=25          // probe minus nozzle, mm (required with a switch probe)
    homing { direction "min"; speed 8; xy-position 150 150; }
}
z-tilt {
    pivot "z-front-left" -5 25     // per Z stepper: X Y of its screw (toolhead frame; may be outside the limits)
    pivot "z-rear" 150 330
    pivot "z-front-right" 305 25
    point 30 5                     // NOZZLE X/Y of each probe point
    point 150 270
    point 270 5
    tolerance 0.01                 // done when the heights agree within this (default 0.01)
    max-iterations 5               // correction rounds, 1..20 (default 5)
    max-correction 1               // per motor per round, mm (default 1)
    max-total-correction 2         // per motor over a run, mm (default 2)
    max-skew 2                     // racking cap (default max-total-correction)
    coarse #true                   // coarse steps for a need over max-correction (default #true)
}
```

Rules (load errors):

* **Pivots**: exactly one per Z stepper, only on Z steppers; at least two
  Z motors, on any devices (one is refused). With the eddy probe their
  coordinates enter the re-homing's predicted shift: measure them to a few
  mm (an error
  costs up to `max-total-correction x sum |delta w_i|` of the approach
  floor).
* **Points**: none twice, every nozzle point inside the X/Y limits. With
  three or more Z motors: at least max(3, Z motors) points, and the
  pivots and the probe points each span a triangle of at least 100 mm².
* **Two Z motors** (a gantry lifted at its two ends, as on a dual-Z bed
  slinger): the pivots at least 20 mm apart, and at least two probe
  points spread at least 20 mm along the line between the pivots. Only
  that line matters: give both pivots the same Y on a gantry along X (any
  Y the nozzle reaches; coarse steps park at their middle). The two
  motors tilt the gantry along that line only, so a slope of the bed
  across it (front to back on a gantry along X) stays; a bed mesh covers
  that. The probe points must keep that slope out of the correction:
  * on one line along the pivots (spread across it by at most 1 % of
    their spread along it; with a gantry along X, the same Y): a line
    fit. The slope across is not measured.
  * or spanning a plane: at least three points, spread at least 20 mm
    across the line, and not near one slanted line (the squared
    correlation of their positions along and across the line at most
    0.75). A plane fit, of which only the slope along the line corrects
    the gantry; the slope across it is measured and left out of the
    spread the run judges.

  Anything else is refused: two points on a diagonal, for example, cannot
  tell a slope along the line from one across it. The description says
  which of the two the points are. The corrections are equal and
  opposite, so the motors differ by twice the correction at either screw:
  a need over `max-correction` is within `max-skew` only where `max-skew`
  is more than twice `max-correction` (or earlier runs left the motors
  racked the other way); otherwise coarse steps cannot act, and the
  description says so.
* **Probe**: the Z endstop is a switch input (with `probe-offset`) or the
  eddy probe; Z homes toward `min` at an `xy-position`.
* `max-correction` at most `max-total-correction` and `max-skew`;
  `tolerance` not 0 and at least `sample-tolerance` (a level bed can read
  a spread up to that); `probe-speed` at most the homing speed and the Z
  limit.
* **Switch probe**: `lift` inside the Z limits and at least
  `max(max-skew, max-total-correction) + 1` above the homing `position`;
  `lift + max-skew <= position-max`. A descent goes at most to `position -
  max-correction - 0.5`; a first-round tilt within `max-correction` must
  not put a probe point deeper than that (the config computes the worst
  case; home Z nearer the pivots' middle or lower `max-correction`).
* **Coarse steps** need the nozzle able to reach the pivots' centre; else
  they are off and the description says why. With three pivots the
  largest need at one screw within `max-skew` is two thirds of it, with
  two pivots half of it.
* **`D_cap` note** (not an error): a bed within the caps can lie up to
  `D_cap` (`ZTiltConfig::cap_depth`) from the homing point's bed at a
  probe point; where that exceeds what one pass reads, the description
  says such a bed is refused at run time.

**Racking and headroom.** `max-skew` bounds how far apart all runs
together have driven the Z motors since they were last released (homing
keeps it; M84 or `disable` resets it, so with M84 in the end G-code the
cap is per print). Each screw is then up to `max-skew` above or below
logical Z: give every screw that much mechanical travel beyond
`position-min`..`position-max` (set `position-max` that much below the
true top); the config cannot know the mechanics. After a correction that
stopped part way, or when an enable finds motors on but not all as the
host left them (a host restart with the motors holding, a motor released
or moved behind the host, a driver reset), every run is refused until the
motors are released once. An `M17` with every motor on and as the host
left it keeps the count. Repeated
level-and-print cycles with a systematic error can walk the screws apart:
check by hand now and then.

**With the eddy probe** (`endstop eddy-probe=`; probe X/Y is point +
the probe's `offset`, no `probe-offset`):

```kdl
axis "z" {
    endstop eddy-probe="probe"
    homing { direction "min"; speed 5; retract 3; xy-position 150 100; }   // COIL X/Y
}
probing { scan-height 3; samples 2; sample-tolerance 0.01; }
```

* Every coil point inside the X/Y limits; `xy-position` required (homing
  in place is refused for Z tilt).
* **Clearance**: `scan-height + max-skew <= position-max`. With the travel
  guard on and covering the racking (`guard-slope` at least the largest
  racking, `max(max-skew, max-total-correction)`, over the pivots'
  narrowest width), nothing more; otherwise `scan-height >=
  max(max-skew, max-total-correction) + 1`, and the message names the
  `guard-slope` that would cover it.
* **The correction move** is not watched by the guard: the toolhead stays
  parked at `scan-height` while the Z motors move together. `scan-height`
  must be at least `H + 1`, `H` the highest the bed can stand under the
  parked nozzle for a first-round tilt within `max-correction` (at the
  level over the pivots' centre, at a probe point, or at the homing
  point). The same level widens `D` below when larger. The message names
  the `scan-height`, the calibration it needs, the `max-correction` that
  fits, and which point to move. The bound assumes the declared pivots.
  With two Z motors `H` also holds a slope of the bed across the pivot
  line, which the motors cannot change, of up to `probing { guard-slope
  }` (default 2.5 %, the slope the travel guard already assumes): that
  slope times how far the parked nozzle is from the homing point across
  the line. With points that span a plane the run measures that slope and
  refuses, before moving, a bed steeper than `guard-slope`. With points
  on one line it cannot measure it, and the bound holds only for a bed
  within it: a steeper bed narrows the clearance by the excess slope
  times that distance (5 % over 20 mm: 0.5 mm of the 1 mm margin).
* **Reading window**: `scan-height - D >= 0.5` and `scan-height + D <=
  calibrate { height }`, `D` how far a probe point's bed can lie from the
  homing point's for a first-round tilt within `max-correction`. The
  message gives `D` and the range that fits. `probe-at`'s window applies
  too (its `D` is `max-correction` without a `bed-mesh`).

### Quad gantry level

Levelling a gantry that hangs from four Z motors, one per corner, each on
its own stepper. The bed is fixed. The gantry can tilt, and it can also
twist, because its side rails move independently. The procedure and its
clearances are in [host-architecture.md](host-architecture.md) "Quad
gantry level". The G-code command is `QUAD_GANTRY_LEVEL`. Code:
`crates/kiseki-config/src/gantry_level.rs`.

```kdl
bed-bounds { min 0 0; max 350 350; }
quad-gantry-level {
    gantry-min -10 -10       // X Y of the front left corner; may be off the bed (required)
    gantry-max 360 360       // X Y of the back right corner (required)
    front-left "z1"          // lowest X, lowest Y (all four required)
    back-left "z2"           // lowest X, highest Y
    back-right "z3"          // highest X, highest Y
    front-right "z4"         // highest X, lowest Y
    margin 15                // how far inside the bed's corners the probe measures
    tolerance 0.02           // done when the four heights agree within this
    max-correction 1         // per corner, per round
    retries 10               // most corrections of one run
    travel-height 10         // Z of travel during the first pass
    max-depth 5              // first pass: how far off the expected bed a corner may be
}
```

| key | values (default) |
|---|---|
| `margin` | 0..200 mm (15) |
| `point X Y` | none, or exactly four |
| `tolerance` | above 0, up to 1 mm (0.02) |
| `max-correction` | above 0, up to 10 mm (1) |
| `retries` | 1..50 (10) |
| `travel-height` | above 0, up to 100 mm (10) |
| `max-depth` | 1..20 mm (5, or less for a switch probe that triggers low) |

`gantry-min` and `gantry-max` are where the motors carry the gantry, in
the coordinates of the nozzle. Measure them to a few millimetres. An error
there costs more rounds.

**Probe points.** Without `point` lines the probe measures `margin` inside
each corner of [`bed-bounds`](#bed-bounds). Where the toolhead cannot
bring the probe that far, it measures at the nearest place the probe
reaches, for X and Y separately. `ks-printer check` prints the four
points. A `point` line gives a place yourself. It is where the *probe*
measures; a `z-tilt` point is where the nozzle is. Four points replace all
the default ones, in any order, and `margin` is then unused. A layer that
writes `point`s replaces the included file's.

**Load errors:**

* a `z-tilt` in the same config, whichever file it comes from. When an
  included file has it, write `remove z-tilt` in yours.
* a number of Z motors other than four; a corner that is missing, that
  repeats a motor, or that names a stepper which does not drive Z
* `gantry-min` not below `gantry-max` on both axes
* no `bed-bounds` and no points
* a number of points other than none or four; two points in the same
  quarter of the gantry; a point outside `bed-bounds`, or one the probe
  cannot reach
* points less than half the gantry's width or depth apart, or too far from
  a rectangle: a small probe error would grow large at the corners
* `tolerance` below `probing { sample-tolerance }`
* `travel-height` less than `max-depth` plus 1 mm above the bed, or above
  the probe's trigger position when that is higher
* a `max-depth` too large for a switch probe's trigger height (the Z homing
  `position`). On a gantry out of level the bed under the nozzle can be
  higher than under the probe. The trigger height has to be at least
  `2 x max-depth x (offset x / gantry width + offset y / gantry depth) +
  0.1 mm`. Without a `max-depth` line the largest value that fits is used,
  up to 5 mm, and `ks-printer check` prints it. On a 350 mm printer a
  probe 25 mm behind the nozzle gets 5 mm from a trigger height of 0.8 mm
  on, and 2.9 mm at 0.5 mm. At 45 mm behind it gets 5 mm from 1.4 mm on,
  and 1.6 mm at 0.5 mm. Less than 1 mm is an error. Without a
  `position` the config loads, so that you can measure the trigger height,
  and `QUAD_GANTRY_LEVEL` is refused.
* `travel-height` plus `retries` times `max-correction` above Z's
  `position-max`
* a Z endstop that is not a probe, or Z homing that is not toward `min` at
  an `xy-position`. A switch-type probe, a load cell or an eddy probe can
  level a gantry, with the `probing` rules of `z-tilt`.

In the first pass `max-depth` holds in both directions: a bed that reads
more than `max-depth` above the expected one ends the run too.

**With an eddy probe** a `point` is where the coil measures, and what the
probe can reach follows from the coil's `offset` in `eddy-probe`. Only the
first pass goes down to look for the bed. The later ones read from
`scan-height`, or from twice the last correction plus 1 mm when that is
more. The search stops at `home-trigger-height` less 1.5 mm, and at least
0.3 mm, above the expected bed, so with the defaults it finds a bed down to
4.5 mm low. `ks-printer check` prints the real depth. These are load
errors as well, and `QUAD_GANTRY_LEVEL`'s parameters are held to the same
rules:

* a [reading window](#probing) or a guard height that does not fit, with
  `D` a quarter of `max-correction`, plus twice `sample-tolerance`, plus
  0.1 mm
* `2 x max-correction + 1 mm + D` above `calibrate { height }`: after such
  a correction the coil would be out of range. With `height 5` and the
  default `sample-tolerance`, `max-correction` can be up to 1.72 mm.
* a coil too far from the nozzle for the tilt that the first pass allows
  for: `retries` times `max-correction`, or `travel-height` when that is
  more. The guard height covers a gantry that is out by that much at every
  corner. It must stay 0.25 mm below the height at which the first pass
  reads (4 mm with `height 5` and `scan-height 3`), and 0.25 mm below
  `travel-height - max-depth`.
* without `bed-bounds`, a `point` outside the X and Y limits

### Probing

How the bed is measured at a point, for Z tilt, the quad gantry level, the
bed mesh and `probe-at` ([host-architecture.md](host-architecture.md)
"Probe at a point"). Optional node. Code: `crates/kiseki-config/src/probing.rs`.

| key | default | meaning |
|---|---|---|
| `speed` | 100 | X/Y travel between points, mm/s |
| `lift` | 5 | switch probe or load cell: Z of travel; each descent starts here |
| `scan-height` | 3 | eddy probe: the coil's Z for travel and readings (Z 0 = the bed under the coil at the homing point) |
| `probe-speed` | 5 | switch: descent speed; at most the Z homing speed and Z `max-velocity` (a load cell descends at its own `probe-speed`) |
| `samples` | 1 | descents or readings per point, 1..20 |
| `sample-retract` | 2 | switch: lift between samples |
| `sample-tolerance` | 0.01 | largest spread of one point's samples, mm |
| `settle-ms` | 50 | eddy: wait before reading |
| `dwell-ms` | 100 | eddy: one averaged reading |
| `guard-height` | per procedure | eddy travel guard distance, mm (0, 10], or `"off"` |
| `guard-slope` | 2.5 | eddy: bed slope (%) the guard covers, (0, 20] |

* `lift` is for a switch Z endstop, `scan-height` for an eddy one; the
  other, or both, is an error. `scan-height` is at most `position-max`.
  With the default calibration (`height 5`) and `D` 1 it lies in 1.5..4.
* Checked by the procedures that use it: Z homes toward `min` with an
  `xy-position`; `lift` inside the Z limits above the trigger `position`.

**Eddy reading window**: `scan-height - D
>= 0.5` and `scan-height + D <= calibrate { height }`, with each
procedure's `D`: the mesh's `max-range` (checked at load), Z tilt's own
(load), `probe-at` the mesh's `max-range`, else Z tilt's
`max-correction`, else 1 (checked when it runs, before motion).

**Eddy travel guard**: the coil watches the X/Y travel to each point, the
Z descent to `scan-height` and eddy Z homing's move to `xy-position`; a
travel stops, and the command is refused, when the bed comes within the
guard height of the nozzle. The guard height is the larger of
`guard-height` (default `min(1.0, (scan-height - D) / 2)`) and what
`guard-slope` needs for that move: X/Y `slope x (|offset| + v x t) +
0.1`, descent `slope x |offset| + v_z x t + 0.1` (`t` the time to stop:
0.011 s, and one conversion more for each of the eddy probe's
`trigger-samples` after the first; `v` the probing
`speed` or, for homing, its `xy-speed` (at most the kinematics'
`max-velocity`); `v_z` the Z homing
speed). Example, the Ender 3 with the Eddy USB (41.2 mm offset, 50 mm/s):
1.145 mm on X/Y, 1.186 on the descent. The guard height must stay at or
below `scan-height - D - 0.25` for every guarded move (refused with the
`scan-height` that would cover the slope). Errors: `guard-slope` with
`"off"`, with `offset 0 0` (use `guard-height`) or with a switch endstop.
`guard-height "off"` makes these plain moves: **nothing then protects the
nozzle from a bed out by more than the travel clearance**; use it only
for clips, screws or magnets that stop travels falsely.

**False stops.** The margin between the closest accepted bed
(`scan-height - D`) and the guard height is at least 0.25 mm. A bed
accepted at the edge of the window with a bump, clip or raised screw more
than that margin higher on the way to the next point stops the travel
there (the Ender 3 above: 0.355 mm on X/Y). Fixes: level the bed by hand
(the usual cause), remove the raised part, raise `scan-height` (each
0.1 mm adds 0.1 mm of margin), lower `guard-slope` (less cover) or `trigger-samples`, or
`guard-height "off"` for flush metal that reads raised.

### Live G-code offset

Limits of `SET_GCODE_OFFSET` and the `gcode_offset.*` API
(`crates/kiseki-config/src/gcode_offset.rs`):

```kdl
gcode-offset {
    max-change 0.5     // largest change of one command, per axis, mm (default 0.5; above 0, at most 1000)
}
```

No bound on the total offset; axis travel limits apply to every move.

### Exclude object

```kdl
exclude-object {
    retraction-correction #true    // default #true; #false turns the filament replay off
}
```

With `#true` the rejoin after a skipped stretch replays the change in the
file's retraction depth as one E-only move. With `#false` the part of it
from lines inside the excluded object's markers is not queued (at the
rejoin, the park before `G28`, before an arc, at the end of the file,
before `M18`/`M84`); changes after the end marker and between two excluded
objects still replay. E tracking, `G92`, X/Y/Z, the Z rise and the
firmware retraction (`G10`/`G11`, made real at the rejoin) are unchanged.
An unknown child is a load error. Code:
`crates/kiseki-config/src/exclude_object.rs`, `kiseki-gcode` `objects.rs`.

### Bed mesh

A grid of bed heights applied as Z compensation
([host-architecture.md](host-architecture.md) "Bed mesh"). Code:
`crates/kiseki-config/src/mesh.rs`.

```kdl
bed-mesh {
    min 30 30          // BED X/Y of the first corner (required): where the probe measures
    max 270 270        // the opposite corner (required)
    count 5 5          // points along X and Y, 2..100 each (default 5 5)
    max-range 1        // refuse a mesh with more than this between its high and low points, mm (default 1)
    fade-start 1       // full compensation at and below this logical Z (default 1)
    fade-end 10        // none at and above (default 10)
    tolerance 0.005    // long moves follow the mesh within this, mm (default 0.005, at most 0.1)
    below-min 1        // the Z motors may go this far below Z position-min over a low spot, mm (default max-range, 0..10)
    method "static"    // "static" stops at every point, "scan" reads each row in one move (default "static")
    scan-speed 50      // speed along a scanned row, mm/s (default 50)
}
```

* **Grid**: `min` below `max` on both axes; every point reachable by the
  probe (nozzle at `point - offset`: X within `position-min + ox ..
  position-max + ox`, likewise Y).
* **Z homing** on the probe (switch with `probe-offset`, eddy or load cell)
  at an `xy-position`; the mesh is zero where homing touched or read the bed,
  within `random-distance` of it.
* **Fade**: `fade-end` above `fade-start`, at most `position-max`; the
  span at least twice `max-range`.
* **Switch probe**: the `probing` checks, and `lift` at least `max-range +
  1` above the trigger position; a descent goes at most to `position -
  max-range - 0.5`.
* **Eddy probe**: the reading window with `D = max-range`.
* **Scanning** (`method "scan"`, `scan-speed`): eddy probe as the Z
  endstop only. What `BED_MESH_CALIBRATE METHOD=` does not name comes from
  `method`. Refused at load, when either key is set: `guard-height "off"`;
  a `scan-speed` at which a grid point at a row's end gets fewer than 10
  samples (at most `w x rate / 10`, `w` half the X spacing up to 5 mm,
  `rate` the probe's samples per second up to 266: 125 mm/s at 250); a
  guard height that the travel guard's rule does not allow at that speed.
  The same is checked before every scan
  ([eddy-probe.md](eddy-probe.md) "Bed mesh by scanning").
* A run over part of the region (`MESH_MIN`/`MESH_MAX`, `ADAPTIVE=1`) uses
  this spacing inside this region ([host-architecture.md](host-architecture.md)
  "Region of a run").
* Applied mesh: one needing more than `below-min` below `position-min` is
  refused. Applying keeps the logical position; `BED_MESH_CLEAR` keeps the
  motors still (logical Z changes, printed; refused outside the limits).
  Clear at or above `fade-end`, or home, before relative Z moves that must
  not see the step.

### Load cell

A load cell read by an HX711 on a device (`docs/load-cell.md`):

```kdl
load-cell "nozzle" from="toolhead:HX711" {
    direction "either"      // positive, negative or either
    threshold 34000         // counts from the tare
    limit 150000            // counts either way
    count 2                 // default 2
    tare-samples 8          // default 8
    tare-spread 2000        // counts
    probe-speed 2           // mm/s
    probe-accel 50          // mm/s^2, default 50
    max-overtravel 0.3      // mm, default 0.3
}
```

* `from` names the board's `load-cell`; at most one per device. Its rate is
  the board's `rate-sps`. Declaring the node builds the reader into that
  device's image (build option `load-cell`).
* `gain`: `a128` (default), `a64` or `b32` (channel B).
* `direction`: the sign of the reading minus the tare when the nozzle is
  pressed. `either` triggers on both signs; use it until the sign has been
  measured.
* `threshold`, `limit`: the trigger force and the force limit, counts from
  the tare (`limit` above `threshold`). `count`: filtered samples past the
  threshold in a row (1 to 16).
* `tare-samples`, `tare-spread`: how many samples at rest make the tare and
  how far they may spread (below `threshold`).
* `probe-speed`, `probe-accel`: the approach. The loader refuses a speed
  at which the Z axis can move more than `max-overtravel` before it stops:
  the longest time from an event at the nozzle to the stop (the trigger, a
  frozen reading, a silent chip), with the chip's settling time of four
  conversion periods as the sample delay if `sample-delay` is shorter,
  and 50 ms more when the Z motors are on another device than the cell
  (the stop then goes through the host). At 80 conversions per second
  with `count` 2 that is 87.5 ms on the cell's device and 137.5 ms on
  another, 0.26 mm and 0.41 mm at 3 mm/s; at 10 per second 700 ms and
  750 ms, so a slow cell needs a slow approach.
* `sample-delay`: the time from the force to a reading, s, by which
  samples are back-dated. The default is half a conversion period, an
  assumption until it is measured.

The daemon configures the load cell at bring-up and at every recover;
until then the device reads nothing (PD_SCK stays low). `LOAD_CELL_READ`
summarises its raw readings ([user/13b-load-cell.md](user/13b-load-cell.md)).
The readings of reads and approaches are on the monitor feed and in
recordings: the web's Load cell panel charts them
([monitor.md](monitor.md)). A sequence that holds the machine longer
than the tap's buffer (a bed mesh: about 25 s of readings) keeps only its
last readings there, with their tares; the rest are counted as lost
([load-cell.md](load-cell.md) "On the monitor").

**Homing and probing through the load cell** (`axis "z" { endstop
load-cell="nozzle" }`): every approach of Z homing and every probe descent
(`probe-at`, Z tilt, the bed mesh) runs at the load cell's `probe-speed`
and `probe-accel`, and the height is the contact fitted from the force
samples, not the trigger point ([load-cell.md](load-cell.md) "Homing and
probing"). The load cell measures at the nozzle: `probe-offset` is
refused, and `probing { lift }` is the height of travel and of each
descent's start.

```kdl
axis "z" {
    endstop load-cell="nozzle"
    homing {
        direction "min"     // required: toward the bed
        position 0          // Z at the contact
        speed 5             // the retracts; the approaches run at probe-speed
        retract 2           // the second approach starts this far above the bed
        xy-position 110 110
    }
}
```

* Homing makes two approaches: the first over the whole travel, the
  second, with a fresh tare, from `retract` above the bed; its contact is
  the reference. `second-approach #false` makes one; `second-speed` is
  refused (both run at `probe-speed`). When Z is homed and lower than
  `position + retract`, it first rises there.
* Every approach's start must leave the free air the contact fit needs:
  the travel to reach `probe-speed` at `probe-accel` (within the Z and
  kinematics limits) plus six readings at that speed, with a quarter to
  spare. The loader checks `retract` (with two approaches),
  `probing { lift }` above the homing `position`, and
  `probing { sample-retract }` (with `samples` above 1).
* `probe-speed` is at most the Z `max-velocity`.
* `LOAD_CELL_CALIBRATE_DELAY` measures `sample-delay` and saves it with
  the config's saved data (a `load-cell "<name>" { depends-on load-cell
  "<name>"; sample-delay ... }` block, skipped with a warning once the
  cell is renamed or removed); the next start loads it, and the speed
  check above uses it, naming the `sample-delay` and where it was written
  when it refuses.

### Emergency stop button

A button on any input of a device, such as the stop button of a display
panel wired to the board's EXP header:

```kdl
emergency-stop "knob" input="main:EXP1.3" trigger="high" pull="up"
```

* `input` names the pin as an endstop does ("Axes, endstops and homing":
  trigger inputs, pull and the warnings on them). A pin has one user.
* `trigger` is the level when pressed. A button that opens when pressed
  (normally closed) between the pin and GND, with a pull-up, is
  `trigger="high"`: a cut wire then stops the printer instead of silently
  disabling the button. A normally open button to GND is `trigger="low"`.
* Several buttons, on one device or on several, are several nodes.

The device samples the input itself, with no message from the host, and
acts once the level has held for 20 ms (`STOP_INPUT_MS`): it
stops its motion, turns its heaters off and latches `StopInput`
([protocol.md](protocol.md) "Inputs"). The host then halts every other
device and the daemon latches the stop as it does for `M112`. With the
host or the link down, only the button's own device stops at the press;
the others stop at their host-loss timeout, unless it is `off`. The motors stay enabled, as
after any emergency stop.

The watch starts at the end of the bring-up and lasts until the device
resets. A button held then faults the machine at once. A recover is
refused while a button reads pressed, and watches the buttons of a device
that has reset again.

A process device (`kiseki-linux`) has no inputs, so a button cannot be on
the host's own GPIO.

### Accelerometer and resonance test

For `resonance.check` and `resonance.measure`
([user/13e-accelerometer.md](user/13e-accelerometer.md#measuring-resonances),
[host-architecture.md](host-architecture.md) "Resonance excitation").

```kdl
spi-bus "accel" from="tool:SPI2-BUS"               // the bus the EBB36's ADXL345 is on: opened by the toolhead image
accelerometer "toolhead" from="tool:ADXL345" bus="accel"   // a board accelerometer (kind="adxl345" or "lis2dw12", on SPI)
resonance-test {
    accel "toolhead" axes="x y"   // which sensor measures which axis; repeatable
    max-accel 6000                // mm/s^2, > 0 and <= 50000; default the kinematics max-accel
    accel-per-hz 75               // mm/s^2 per Hz, 10 to 500; default 75: acceleration at a frequency = this x frequency, up to max-accel
    glide-distance 40             // mm from turn to turn, 5 to 200, or 0 (no glide); default 40: the axis travels slowly back and forth under the shaking
    glide-accel 400               // mm/s^2, 100 to 5000; default 400: the glide's highest acceleration, at its turns
    frequency-range 5 130         // Hz: 5 <= min < max <= min(150, sample-rate / 4); default 5 130
    sample-rate 1600              // 800, 1600 (default) or 3200 (not with a LIS2DW12 or a bit-banged bus: any on an RP2040, or shared with an rtd)
}
```

* `bus=` (required) names the declared `spi-bus` of the board bus the
  sensor's resource names (`from=` form only), on the same
  device, not the bus of the board's SPI drivers (one SPI bus per device).
  An `rtd` on the same wires names the same `spi-bus`.
  The node gives the `accelerometer` build option; without it the image
  has no accelerometer task ("this firmware image has no accelerometer").
* STM32G0, STM32F103 (SPI2, or a bit-banged bus) and RP2040; an STM32H7 or STM32F4
  device is refused by `cargo fw` and the host's image check. A sensor on
  the Linux host's own SPI (`link "process"`) needs no image; the daemon
  refuses the bring-up when its `/dev/spidev*` node is missing or not
  readable and writable.
* The chip is the board's: ADXL345 (800, 1600, 3200 Hz) or LIS2DW12 (800,
  1600). On a bit-banged board bus (`peripheral="none"`) 1600 Hz at most.
  No axis mapping: the measurement fits the orientation.
* What a run may change: `accel` any configured sensor; `max-accel` (the
  sweep's cap, replacing the kinematics' for the sweep; a stepper's still
  applies) only lower; `accel-per-hz`, `glide-distance`,
  `glide-accel` and `frequency-range` anything within their bounds
  above; `sample-rate` not.
  Out of range is refused, not clipped; so is a sweep under one microstep
  at the top of the band (an Ender-like 500 mm/s^2 at 80 steps/mm needs
  5470 for 130 Hz, 400 of it for the glide).
* The glide is checked for each run. Its top speed (0.85
  `sqrt(distance x accel)`) is at least twice `accel-per-hz / 8`, it makes
  at most a third of the sweep's lowest frequency in cycles per second, its
  acceleration is at most half of the run's cap, and it fits between the
  axis' limits from where the axis stands. A result is trusted only with
  a glide at least 8 times `accel-per-hz / 8` fast (`GLIDE_SPEED_SURE`):
  with the default glide, an `accel-per-hz` up to 107.
* At most one `accelerometer` per device, one sensor per axis. Refused:
  a board without that resource, another chip, an out-of-bound value, and
  CAN buses the streams would load above 50 % on average (summed per
  interface; one sensor: 3200 Hz needs 1 Mbit/s, 1600 Hz at least
  500 kbit/s). The device enforces 50 % for its own stream. **1600 Hz at
  1 Mbit/s is the CAN rate known to fit**; a stream above 25 % of its bus
  is accepted with a warning that it is expected to lose samples
  (counted), and a queued move may then fault with "clock model too poor":
  use the lower rate.
* Examples: `configs/sim/corexy-accel-ebb36.kdl` on the simulator, and
  `configs/printers/sovol-zero.kdl`.

### Analyser mirror pins (`stepper-mirror`)

Free pins that copy steppers' STEP and DIR lines, and a marker toggling at
each motion tick, for a logic analyser. One unnamed top-level node:

```kdl
stepper-mirror {
    motion-tick "main:EXP1.2"                              // optional
    stepper "belt-y" step="main:EXP1.7" dir="main:PRESSURE.6"
    stepper "stepper-z" step="main:EXP1.1" dir="main:EXP1.4"
    stepper "belt-x" dir="main:PRESSURE.5"                 // DIR only
}
```

* `stepper "<name>" step= dir=`: at least one of the two, each stepper
  once. Pins are header signal pins or MCU pins, each once, all on the
  steppers' device; claimed like any pin, and a pin the board uses with
  the chosen link is refused naming its user.
* A mirror is a push-pull output: connect nothing else to it.
* The mirror is set in the same BSRR write as the pin it copies, so a STEP
  mirror must be on the port of that motor's STEP pin, a DIR mirror on the
  port of its DIR pin (refused naming the port). With `step-output
  "precise-ring"` a STEP mirror may be on the port of any of the device's
  STEP pins, because each of its events writes every STEP port.
* The node gives the `step-mirror` build option (a normal image; in the
  build hash: changing it means a new image). On an RP2040 the mirror
  pins are GPIO0, GPIO1 and GPIO29 only (the SKR Pico's free header
  pins), and only those the board file has on a `header`: the Mellow Fly
  SHT36 V3 has none, because chips on the board use them. With a CAN link
  and `precise-pio` only the motion-tick marker can be mirrored.
* Layering: a later layer's node merges into the included one (its
  `stepper` entries keyed by name); `remove stepper-mirror` drops it. An
  empty `stepper-mirror {}` changes nothing over an included mirror and is
  no mirror on its own. In board mode `stepper` names a board motor.
* Free pins per port: [fw/README.md](../fw/README.md) "Mirror pins for a
  logic analyser".

### Input shaping

```kdl
axis "x" {
    input-shaper "mzv" frequency=40 damping=0.1
}
```

On `axis "x"` and `axis "y"` only (a top-level node is refused). Type
`zv`, `mzv` or `zvd`; `frequency` 5..500 Hz (required); `damping` 0..0.5
(0.1). The axis is the toolhead axis: on CoreXY both belts get both
shapers. What they do and their limits: [host-architecture.md](host-architecture.md)
"Input shaping and pressure advance". The frequency comes from a ringing
tower (`RINGING_TOWER`, `RINGING_RESULT`, `SHAPER_TOWER`:
[user/12-macros.md](user/12-macros.md) "Ringing tower"; leave `damping`
at 0.1 then) or an accelerometer measurement.

### Pressure advance

```kdl
toolhead "t0" {
    extruder {
        pressure-advance 0.04               // s (default 0: off)
        pressure-advance-smooth-time 0.04   // s (default 0.04)
    }
}
```

`pressure-advance` 0..2 s: mm of filament ahead per mm/s of filament
speed. `pressure-advance-smooth-time` 0.005..0.2 s: the averaging window.
Only filament fed during X/Y/Z moves is advanced. The advance is never
clipped: moves that turn the extruder are planned with room for it, so
printing moves and retractions run somewhat below their limits and
`instantaneous-velocity` is divided by `max(1, pressure-advance /
smooth-time)` ([host-architecture.md](host-architecture.md) "Limits: the
proofs"). On CoreXY with different X and Y shapers, moves are kept within
per-axis speeds (no cost below half the belt step limit).

Both are changeable at run time (`SET_INPUT_SHAPER`,
`SET_PRESSURE_ADVANCE`, `M900 K`), not written back
([host-architecture.md](host-architecture.md) "Settings").

### Firmware retraction

`G10` retracts and `G11` unretracts by the toolhead extruder's
`retraction` settings (ranges `RETRACT_LENGTH_MAX`, `RETRACT_EXTRA_MAX`, `Z_HOP_MAX` in
`crates/kiseki-config/src/lib.rs`):

```kdl
toolhead "t0" {
    extruder {
        retraction {
            length 0.8                  // mm of filament, required, above 0 to 50
            speed 35                    // mm/s, required, above 0, at most max-extrude-only-velocity
            unretract-speed 30          // mm/s (default: speed), at most max-extrude-only-velocity
            unretract-extra-length 0    // mm pushed on top of length (default 0, 0 to 10)
            z-hop 0.4                   // mm (default 0: no hop, 0 to 10)
        }
    }
}
```

* Without the block `G10`/`G11` stop the job with an error naming it (or
  the slicer setting). No `M207`/`M208`.
* `G10`: an extrude-only move of `-length` at `speed`, then a hop up by
  `z-hop` at the Z `max-velocity`. `G11`: the hop down, then `length +
  unretract-extra-length` at `unretract-speed`. Through the queue like
  `G1` (cold-extrusion guard, extrude-only limits; not advanced; not
  scaled by `M220`/`M221`). Idempotent.
* The G-code position does not include the hop (`M114`, `G92 Z`,
  `printer.toolhead.position.z`); E counts only the file's E words. While
  hopped, `G1 Z` and arcs run at their Z plus the hop (with the offset and
  mesh as usual); a move above the limits only because of the hop is
  refused with an error naming it. A hop needs Z homed.
* A refused `G10` leaves the state unretracted, a refused `G11` retracted.
  Whenever the machine drops queued motion (abort, stop, fault:
  `Machine::motion_drops`) the state is forgotten, the safe side (at most
  one missed unretraction).
* `G92 E` keeps the state; `G28` of Z, `Z_TILT_ADJUST`,
  `QUAD_GANTRY_LEVEL`, `BED_MESH_CALIBRATE`, `PROBE`,
  `LOAD_CELL_CALIBRATE_DELAY` and `FORCE_MOVE` of Z forget the hop;
  `M18`/`M84`, `M999` and every job's start and end forget both. The
  console and a job do not share the state.

### Heaters and fans

Mechanism, safety argument and sensor sources: [thermal.md](thermal.md).
User guide:
[user/03g-heaters-fans-and-lights.md](user/03g-heaters-fans-and-lights.md).

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    kind "hotend"         // "bed", "hotend", "chamber" or "other"; default: hotend for a toolhead's heater, else from the name
    sensor-type "epcos-b57560g104f"   // or semitec-104nt-4-r025h42g / -h43g, pt1000,
                                      // ntc-100k-3950, "beta" r25=100000 beta=3950,
                                      // "steinhart-hart" a= b= c=,
                                      // "points" { point 25 100000; point 150 1655; point 250 227.8; }
    max-temp 285          // required: hard limit; the device shuts the heater down at it (OverTemp)
    max-target 270        // required: highest target the host accepts; strictly below max-temp
    min-temp 0            // colder reads as an open sensor (default 0)
    max-power 1.0         // duty cap 0..1 (default 1)
    wattage 50            // W at full duty (default 50); a toolhead's heater: heat its filament takes away
    ptc #false            // a PTC heater: its power falls as it warms; `control "model"` then has `power-fall`
    pwm-period-ms 100     // time-proportioning period (default 100; SSR on mains: 1000)
    control "bang-bang" { hysteresis 2; lead 5; }  // default; `lead`: predictive switch-off, s
                                                   // (default 5 s for a hotend, 0 for the other kinds)
    // control "model" { gain 600; time-constant 220; dead-time 2; fan-loss 0.5; fan "part"; response 11; ambient 22; }
    // control "pid" { kp 0.17; ki 0.007; kd 0.3; }
    runaway {             // all optional; defaults hotend / bed (every kind but "hotend" takes the bed's)
        heating-window 20     // s: host "not heating" (60 for a bed)
        heating-rise 2        // °C
        hold-band 15          // °C below a reached target ... (10 bed)
        hold-time 30          // s ... for this long: "temperature lost" (60 bed)
        stuck-rise 10         // °C rise with the heater off: "stuck on"
        stuck-grace 20        // s after switching off before those rules run, and the rate window (60 bed)
        passive-ceiling 75    // °C: hottest the surroundings make this heater while off
        device-window 30      // s: device rule (default 30, bed 90)
        device-rise 2         // °C, converted at the flattest point of the curve
        jump 20               // °C per 250 ms report, converted at the steepest point
        stuck-time 60         // s of a bit-identical reading while on (frozen ADC), cannot be off
    }
}
fan "part" output="main:FAN0" { max-power 1.0; }
fan "hotend-fan" output="main:FAN1" { heater "hotend"; on-above 50; }   // heater-linked (on-duty 1)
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

* `kind` picks the safety defaults and bounds: `hotend` the hotend's,
  every other kind the bed's (runaway, bang-bang `lead`, the M109/M190
  wait: ±2 °C for 3 s within 10 min for a hotend, ±1.5 °C for 5 s within
  30 min otherwise). Without it a toolhead's heater is `hotend` ("Toolhead"
  above); for any other heater the exact name decides (`bed`, `hotend`,
  `chamber`; any other name is `other`). At most one `bed`; M140/M190
  address it, M104/M109 the toolhead's heater. The cold-extrusion minimum
  is the toolhead extruder's `min-extrude-temp`, not the heater's.
* `output` a board `heater`, `sensor` a board `thermistor` on the same
  device; the pull-up is the board's with its jumpers applied.
* `max-temp` 30..500, at least 10 °C above `min-temp`; `max-target`
  required, 0..500, strictly below `max-temp`.
* The sensor and pull-up must separate `min-temp` from `max-temp` and read
  `max-temp + 40` at least one ADC code hotter than `max-temp`. Warnings:
  worse than 1 °C per code at `max-temp`, a beta model above 150 °C, a
  `"points"` curve topping out below `max-temp`. A `"points"` or
  `"steinhart-hart"` curve must be monotonic over `min-temp..max-temp +
  40` (a negative `c` turns over: refused naming the turning point).
* `control "model"` needs `gain`, `time-constant`, `dead-time` (from
  calibration); `response` defaults to `max(time-constant / 20, 3 x
  dead-time)`; its `fan` must exist ([thermal.md](thermal.md)).
* `control "pid"` needs `kp` (0..2), `ki` (0..1) and `kd` (0..100), from
  `ks heater calibrate <heater> <°C> --pid`; `kp` at least 0.05 x `max-power`, `ki`
  not 0, `kp / ki` at most 3600 s, `kd / kp` at most 300 s. They are for a
  duty of 0..1 ([thermal.md](thermal.md)).
* **Runaway keys** have ranges and pair bounds that keep each rule able to
  fire and keep it quiet on healthy heaters; a value outside is refused
  with the range and values that load ([thermal.md](thermal.md) for the
  rules; "bed" is every kind but `hotend`):

  | key | range | why |
  |---|---|---|
  | `heating-window` | 12.5..600 s; at least max(10 s x rise, 10 s + 5 s x rise), bed max(30 s x rise, 30 s + 15 s x rise) | shorter trips at switch-on (sensor lag); the rate bound keeps the demanded rate at or below the default's |
  | `heating-rise` | 0.5..50 °C | 0 would never fire |
  | `hold-band` | 2..30 °C; `max-target - hold-band >= 30`; with bang-bang at least hysteresis + 2 | a lost heater must cool past the threshold |
  | `hold-time` | 5..600 s | |
  | `stuck-rise` | 10..50 °C | the bed warms an idle nozzle 10-15 °C |
  | `stuck-grace` | 10..300 s, at most 6 s per °C of `stuck-rise` | it is also the "stuck on" rate window |
  | (model control) | divergence window (longer of `heating-window`, 2 x `dead-time`) at most 4 s (bed 12 s) per °C of `stuck-rise` | |
  | `passive-ceiling` | 60..500 °C, at most `max-temp - stuck-rise` | an enclosure needs more; the default is lowered (with a warning) on a low `max-temp` |
  | `device-window` | 12.5..120 s, rate bound as `heating-window` | 120 s is the device cap (`MAX_RUNAWAY_WINDOW_MS`) |
  | `device-rise` | 0.5..12 °C, rate bound with `device-window` | |
  | `jump` | 5..100 °C, converted within a quarter of the ADC scale | |
  | `stuck-time` | 10..600 s | the device counts at most 2400 reports |

  The defaults meet every bound unless the heater rules them out (a bed
  `max-target` below 40 °C, hotend 45; hysteresis above 8, hotend 13; a
  model `dead-time` above 20 s, bed 60); the message names the default.
  Tested on simulated plants: `crates/kiseki-config/tests/runaway_corners.rs`.
* A bed that heats weakly near its maximum (K-783): close to its
  full-power equilibrium it rises slower than the defaults ask. Keep
  `max-target` well below it, or relax within the bounds, e.g.
  `heating-rise 1; heating-window 60` and `device-rise 1.5; device-window
  120`.
* A chamber heater needs `max-temp` at least the chamber's bed-warmed
  temperature + `stuck-rise`; an enclosed printer above about 50 °C should
  raise the hotend's `passive-ceiling` ([thermal.md](thermal.md) "Stuck
  on").

**Fan.** `output` a board `pwm-output`. Manual (`M106`) or one of
`heater`, `with-motors`, `cool`. M106/M107 without `P` set the toolhead's
`part-fan`; `M106 P<n>` the n-th manual fan. A bound fan (`with-motors`,
`cool`) cannot be set by M106 and does not count in `M106 P<n>`. Rules:
[thermal.md](thermal.md) "Bound fans".

* `max-power` is a hard limit on every path, host and device; every duty
  is a fraction of it (100 % is `max-power`).
* **Heater-linked** (`heater`, `on-above`, both needed): `on-duty` (0, 1],
  default 1, held while the heater is at or above `on-above` (or the set
  duty if higher). A duty that rounds to 0 is refused. The device enforces
  it too when the sensor is on the fan's device.
* **`with-motors`**: `duty` (1) while any of `steppers` (default every
  stepper) is enabled and `off-delay` s after (30, 0..3600), else
  `idle-duty` (0).
* **`cool "<sensor or heater>"`**: `target` required; off below `min-temp`
  (target - 10), `min-duty` (0.2) there rising to `max-duty` (1) at
  `target`, stopping below `min-temp - hysteresis` (2, 0.1..50); `kick`
  s at full duty on start (0, 0..10); `fault-duty` (1) without a reading;
  `max-temp` (optional, above `target`): a machine fault after 1 s at or
  above it. Refused: `min-temp` not below `target`, `min-duty` above
  `max-duty`, a band outside the sensor's range. With `max-duty` or
  `max-power` below 1 the device's full-speed backstop at `target + 5` is
  not armed. A sensor on another device gets 2 s for its first report; a
  reading older than 1 s counts as none.

**`temperature-sensor`**: a board `thermistor` without a heater;
`sensor-type` required; `min-temp` (-20, -100..100) and `max-temp` (150,
30..500, at least 10 above) bound plausible readings (outside: a warning,
never a fault).

**`led`**: a single-colour LED on its own board `pwm-output` (the board's
`led` resources are status LEDs, refused); `default` brightness 0..1 (0),
`max-power` (1). `SET_LED`. ([thermal.md](thermal.md) "LEDs")

**`neopixel`** ([thermal.md](thermal.md) "Addressable LEDs"): a WS2812B /
SK6812 chain on a board `neopixel` pin with a `timer=`:

```kdl
neopixel "<name>" output="<device>:<neopixel>" {
    count 30                   // required, 1..=1024
    color-order "GRB"          // "GRB" (default) | "RGB" | "GRBW" | "RGBW"
    max-brightness 1           // above 0, at most 1 (default 1)
    default 0 0 0              // r g b [w] (default off)
}
```

A white `default` needs a W order; one chain per pin. Bring-up checks the
device's frame buffer holds `count` x 3 (or 4) bytes (256 on the G0).
`SET_LED ... RED= GREEN= BLUE= [WHITE=]`.

**Common limits.** `max-power 0` (and `max-brightness 0`) is refused:
remove the node instead. A `fan` or `led` on a board output index 4 or
above is refused (the protocol addresses four switched outputs per
device).

### Eddy-current probe

A switch probe is a Z `endstop "<device>:<input>"` plus `probe-offset`;
everything specific to the LDC1612 probe is spelled `eddy-probe` (the
node, `endstop eddy-probe=`, its calibration saved in the config's saved
data, `ks eddy status|start|accept|abort`; the
old spellings `probe`, `endstop probe=` are refused naming the new ones).
Z has one endstop, so a printer with both kinds homes, meshes and tilts
with its Z endstop's kind. Design and procedure:
[eddy-probe.md](eddy-probe.md). Code: `crates/kiseki-config/src/eddy_probe.rs`.

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {   // two pins, or a board bus by from="main:I2C1-BUS"
    speed-khz 400             // 400 (default) or 100; set by the device at run time
    internal-pull-ups #false  // the MCU's pull-ups on SCL/SDA (default #false)
}
eddy-probe "eddy" bus="probe" {
    chip "ldc1612" address=0x2a channel=0   // required; address 0x2a or 0x2b, channel 0 or 1
    reference-clock "external" hz=12_000_000  // REQUIRED: "external" needs hz= (2..40 MHz); "internal": 43.4 MHz nominal
    fin-divider 2           // 1..15 (default 2): f_IN = f_coil / FIN below f_REF / 4
    fref-divider 1          // 1..1023 (default 1): f_REF = clock / FREF <= 35 MHz
    drive-current 15        // IDRIVE code 0..31 (default 15)
    sample-rate 250         // conversions/s, 10..2000 (RCOUNT 9..65535)
    settle-us 1000          // sensor settle time (default 1000)
    deglitch "10mhz"        // "1mhz", "3.3mhz", "10mhz" (default), "33mhz"
    trigger-samples 1       // consecutive samples past the threshold, 1..16 (default 1)
    offset x=0 y=0          // coil minus nozzle, mm (default 0 0)
    home-trigger-height 2   // mm, 1..10 (default 2): the device trigger's height
    safe-start-offset 1     // mm (default 1): homing lifts first below trigger + this
    home-max-approach 50    // mm, 1..1000, optional: tighter bound on the approach with Z unhomed, from where Z stood before its hop
    calibration-xy 117.5 117.5   // COIL X/Y of the calibration (default: Z homing xy-position)
    far-flags "amplitude-high"   // chip flags read as "far" (default; `far-flags` alone: all fatal)
    calibrate { height 5; step 0.1; settle-ms 50; dwell-ms 100; speed 2; }  // defaults
    tap { }                 // optional: allow METHOD=tap ("Tap" below)
}
axis "z" {
    endstop eddy-probe="eddy"
    homing { direction "min"; speed 5; retract 2; xy-position 117.5 117.5; }
}
```

#### Tap

`tap { ... }` allows homing Z and measuring the bed by touching it with the
nozzle ([eddy-probe.md](eddy-probe.md) "Tap", "Probing by tap"). Every setting has a default.
Do not set `hop 0` in Z's `homing` with it: a tap that is cut short can leave
the nozzle on the bed, and the hop lifts it before X and Y home. Homing X or Y
alone does not run Z's hop.

| setting | default | |
|---|---|---|
| `speed` | 3 | mm/s of the descent, 0.5 to 5 |
| `lift-speed` | 1 | mm/s of the first millimetre of the lift, 0.5 to 5 |
| `start-height` | 3 | mm above the expected contact, 1.5 to 5, at least 0.5 below `calibrate { height }`; a tap starts and ends here |
| `arm-height` | none | mm above the expected contact, at least 0.3: the trigger looks for the contact only below it. Without it, from where 0.35 s of the descent have passed |
| `max-press` | 0.25 | mm the descent may go below the expected contact, 0.05 to 0.5 |
| `sensitivity` | 800 | Hz the filtered signal must fall to count as the contact, 10 to 100 000 |
| `samples` | 3 | taps that must agree, 1 to 10 |
| `max-samples` | 5 | most taps of one run, up to 20 |
| `tolerance` | 0.02 | mm the taps used may lie apart, 0.001 to 0.2 |
| `adjust` | 0 | mm added to the contact height, -0.5 to 0.5 |
| `max-nozzle-temperature` | 150 | °C, 30 to 300; a tap is refused with the hotend's reading or target above it |

Refused at load: a trigger that would look from less than 0.3 mm above the
bed (`speed` too high for `start-height`), and a descent that begins to slow
down before the trigger can have seen the contact (`speed` too high for
`max-press` and Z's `max-accel`).

#### A probe the board declares

`eddy-probe "eddy" from="<device>:<board probe>" bus="<printer i2c-bus>" {
... }` takes the board probe's children ([board-definition.md](board-definition.md));
each child written replaces the board's of that name whole, others are
added. `bus=` is required and must name the `i2c-bus` declared on the
board probe's bus (`i2c-bus "ldc" from="eddy-usb:LDC-I2C-BUS"`); another bus
is refused. A board probe no config names is not built in.

```kdl
i2c-bus "ldc" from="eddy-usb:LDC-I2C-BUS" { speed-khz 100; }
eddy-probe "eddy" from="eddy-usb:LDC" bus="ldc" { drive-current 15; offset x=0 y=20; }
```

#### I2C buses

`i2c-bus` is two single-pin references on one device (`scl=`, `sda=`), or
a board bus `from="<device>:<board i2c-bus>"` (its wiring; pins next to it
refused). Children `speed-khz` (100 or 400; 400) and `internal-pull-ups`
(`#false`); on a board bus a child written replaces the board file's.

* One printer bus per board bus and per wire pair; one `i2c-bus` per
  device.
* The declaration opens the bus: `cargo fw` derives the `i2c-bus` build
  option (board bus name, or `@<scl>,@<sda>`); no declaration, no bus in
  the image. An unused declared bus is accepted and still built in.
* RP2040: a board bus by `from=` only. STM32F103: I2C2 only (PB10/PB11),
  never `internal-pull-ups #true`. STM32H7: none yet.
* The settings are applied by the device at run time (not in the build
  hash; before configuration it drives 400 kHz, pull-ups off); `ks config`
  shows them. The old probe forms (`sensor=`, `scl=`/`sda=`, `i2c-khz`,
  `i2c-internal-pull-ups`) are refused naming the new one.

#### SPI buses

A device's firmware opens an SPI bus only when the config declares it:

```kdl
spi-bus "drivers" from="main:SPI1-BUS"     // a board `spi-bus`: its wiring, hardware or bit-banged as the board says
// spi-bus "drivers" sck="main:@PA5" miso="main:@PA6" mosi="main:@PA7"   // pins: bit-banged
stepper "x" motor="main:MOTOR0" { driver "tmc5160" sense-ohm=0.075 bus="drivers"; }
stepper "y" motor="main:Y" { driver bus="drivers"; }   // a soldered TMC5160
```

* `from=` names any board SPI bus (pins next to it refused); the pin form
  is the wires of the board's driver SPI bus, bit-banged (other pins
  are refused naming the `from=` to write), or any free pins for a bus an
  `rtd` names. No children.
* One per board bus, per wire set and per device (one SPI bus per device:
  the drivers' or the accelerometer's), and one more that the device's
  `rtd` nodes name, on wires of its own. The accelerometer may name the
  rtds' bus; the wires then count as theirs
  ([thermal.md](thermal.md#rtd-converters)).
* Every TMC5160 and `accelerometer` names it with `bus=`; an undeclared
  or wrong bus, or `bus=` on a driver without SPI, is a load error and
  refused by `cargo fw`. An unnamed declared bus is accepted and opened.
* Build option `spi-bus`, or `rtd-bus` for the rtds' (board bus name, or
  `@<sck>,@<miso>,@<mosi>`);
  no declaration, no bus in the image.

#### Rules

* **One `eddy-probe`**, always naming its bus with `bus=`; the pins are
  claimed. A bus the firmware cannot drive is refused (`Bus`) at bring-up.
* **Chip settings**: `reference-clock` required; external 2..40 MHz
  (SNOSCY9A p. 6); f_REF <= 35 MHz and the RCOUNT range checked at load.
  `far-flags` names only `amplitude-high`; with none named, a start from about
  3 to 8 mm above the bed does not home, because the hop of Z lifts the coil to
  where the chip reports the flag: use `hop 0` or a small `hop` with it
  ([eddy-probe.md](eddy-probe.md)
  "Chip error flags").
* **Z endstop**: only on Z, `direction "min"`; `position`, `second-speed`
  and `second-approach` refused (one approach; the reading sets Z).
* **`xy-position` optional**: without it Z homes in place, refused unless
  X and Y are homed and the coil is inside the X/Y limits;
  `calibration-xy` is then required. Bed mesh, Z tilt and `probing` need
  `xy-position`.
* **Coil positions**: `xy-position` and `calibration-xy` are where the coil
  goes (the nozzle goes there minus `offset`); both points inside the X/Y
  limits.
* **Homing speed** at most `min(10, 0.25 x home-trigger-height / (L +
  (trigger-samples - 1) x t_C))` mm/s, `L` the worst-case stop latency (8
  ms at 400 kHz, about 10 to 12 ms at 100 kHz; [eddy-probe.md](eddy-probe.md)
  "Latency budget").
* **Heights**: `home-trigger-height + safe-start-offset` within `calibrate
  { height }`; `home-max-approach` above `home-trigger-height`
  ([eddy-probe.md](eddy-probe.md) "Approach bounds").

#### Calibration

Saved by the calibration run (`ks eddy start`, then `accept`) in the
config's saved data (`<stem>.saved-data.kdl`, "Saved data" above),
never hand-written; the configs in this repository commit none. The
block:

```kdl
eddy-probe "eddy" {
    depends-on eddy-probe "eddy" {           // the chip settings the config writes
        chip "ldc1612" address=42 channel=0
        reference-clock "external" hz=12000000
        drive-current 15
    }
    calibration {
        settings "ldc1612 address=0x2a channel=0 clock=external hz=12000000 fin-divider=2 fref-divider=1 drive-current=15 rcount=3000"
        frequency-range 3004980.1 3062101.7  // Hz
        height-range 0.0 5.0                 // mm
        coefficients 2.5 1.9 ...             // Chebyshev, degree 9 (10 values)
        rms 0.0009                           // fit residuals, mm
        max-residual 0.0025
        point 0.0 3062101.7                  // the calibration points: height mm, frequency Hz
        point 0.1 3059876.2
    }
}
```

`depends-on` records the chip settings of `chip`, `reference-clock`,
`fin-divider`, `fref-divider`, `drive-current` and `sample-rate` that the
config writes, as merged: change one and the block is skipped with a
warning (not calibrated, Z homing refuses until the run is repeated). The
`settings` line records all of them with their defaults and a board
probe's values (`from=`); a calibration whose `settings` differ from the
config's is not used either, with a warning at its line naming both.

A `calibration` replaces one from a lower layer whole. Without a block it
means that the probe is not calibrated, as when there is none. A damaged
block is a load error at its line: a value missing or not a number, a map
that is not monotonic. An empty block has every value missing.

The former
`<stem>.eddy-probe.kdl` file and the `calibration "<file>"` option are
gone (K-864): the option is an error, and an old file beside the config
gets a warning that it is no longer read; calibrate again.

## Macros

User guide: [user/12-macros.md](user/12-macros.md).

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
| `gcode-macro "NAME"` | top-level, named (one namespace); upper-case name, not a `G`/`M`/`T` number, not a built-in command or control word; `rename-previous="NAME"` overrides what has the name so far, also a built-in command ([Overriding](#overriding)); `restore-modes=#false` keeps the modes the body sets (default: `G90`/`G91` and `M82`/`M83` restored when it ends); `visible=#false` (default `#true`) and `group="name"` (non-empty string, default none): hints for front ends, listed by `macros.list`, no effect on calling |
| `description "..."` | optional, once |
| `param "NAME" type="number\|bool\|string" [default=] [min=] [max=] [required=] [description=]` | upper-case name; `default` a value of the type or `"{expr}"` (reads `printer.` names only; for a number or bool parameter one whole expression of that type, for a string parameter a template of text and expressions, always a string); no default = required (`required=#true` states it, a load error with `default`); `min`/`max` for numbers: a number or one whole `"{expr}"`, evaluated at load, reading only what the config fixes (axis and kinematics limits, a heater's `max_target` and `min_extrude_temp`, a toolhead's diameters; `docs/user/12-macros.md`); `description` a hint for front ends. A call's value may be quoted: `T="Hello World"`, escapes `\"` and `\\`; a quoted value is a string, refused for a number or bool parameter (`docs/user/12-macros.md`); in a body a call's values are handed over as values, quoted or not. A quoted `LET` value is a string template (`LET s="a {x}"`). In a body and a string `default`, `{{` and `}}` are literal braces and a lone `}` is a load error |
| `gcode "..."` or `gcode file="rel/path.gcode"` | the body: a (multi-line, raw) KDL string, common indentation removed, or a file relative to this config file; exactly once |

The whole config is built first; then every body is compiled against it
(`crates/kiseki-config/src/macros/`): expressions parsed and
type-checked, `printer.` names resolved against the object model's
schema and the objects this config gives
([dev/09-host.md](dev/09-host.md) "The object model"), blocks matched,
command words checked (built-in, harmless or a macro), the parameters of a
call checked, the call graph searched for recursion, locals checked to be
set on every path before they are read, a `*` outside `{}` in a command
line refused.
Every problem is a config error with the body's file, real line and
column. A macro named like a one-word `ks` console command
(`PAUSE`) loads with a warning. `file=` is resolved against the config
file's directory; an absolute path or `..` is accepted.

### Overriding

`gcode-macro "FOO" rename-previous="FOO_OLD"` takes the name `FOO` from what
has it at that point of the merged config, and that is called `FOO_OLD` from
there on:

* The `gcode-macro "FOO"` before it, in a lower layer or above it in the
  same file. It is no longer `visible`.
* Else the built-in command `FOO`, numbered (`G28`) or extended
  (`SET_FAN_SPEED`). Its new name takes the command's own syntax
  (`G28_BASE X Y`).
* Else it is an error. A plugin's command cannot be overridden, and neither
  can the commands in `FIXED_COMMANDS`
  (`crates/kiseki-config/src/macros/mod.rs`): the moves `G0` to `G3`,
  `G90`, `G91`, `G92`, `M82`, `M83`, `M112`, `EXCLUDE_OBJECT` and its
  markers `EXCLUDE_OBJECT_DEFINE`, `_START` and `_END`. The host reads these
  in a print file before the print, or must not depend on a macro for them.

The new name follows a macro name's rules and shares the config's one
namespace. Overrides stack: each renames the one before it. Every line that
says `FOO`, in a file, on the console, in a batch, in any macro and from a
plugin, calls the last one. The typed API methods (`machine.home`,
`fan.set`) are not G-code and run the built-in operation.

`{args}` is a name in the body of such a macro: the arguments of the call
that the macro does not declare as a `param`. A bare `{args}` in a line with
`KEY=VALUE` arguments hands each on as it was given, except one the line
writes out itself (`FOO_OLD {args} SPEED=1`). Elsewhere it is their text. A
macro whose body names `{args}` takes more arguments than it declares: over
a macro that macro's parameters, typed, checked and readable as its own;
over a built-in command any argument, which the command checks when it
gets it. Without `{args}` it takes its own parameters only.

A call of an overridden numbered command has letters for arguments
(`G28 X Y10`): the letter is the parameter's name, and a `bool` parameter
is true when the letter is there. It may be written as `KEY=VALUE` too, as
front ends write a macro's call.

### Reading a line

`{}` and control lines exist in macro bodies only. A print file, a batch
and the console may call a macro, and `{` there is ordinary text, so no
existing file changes its meaning.

One lexer (`crates/kiseki-config/src/macros/line.rs`) reads every line,
from a body, a file or the console. In a body, the arguments of a call
(`KEY=VALUE`) are evaluated and handed over as values. They are never
written out as text and read again, so a string keeps its spaces and
quotes. A classic line (`G1 X{x}`, `M117 {msg}`) is a text template: its
values are filled in and the text is parsed as usual. A substituted value
with a control character in it is refused in both.

Evaluation is incremental with live state: each line's expressions are
evaluated when that line runs.
Queued versus instantaneous: `printer.toolhead.position.*` is the queued view,
`printer.toolhead.live_position.*` the instantaneous one; temperatures, targets and
fan duties are instantaneous (a target set by a queued `M104` is seen
once it has executed).

## Plugins

A plugin is a directory with a manifest and a program. The daemon checks
the manifest when the config loads, starts the program and runs the
plugin's commands through it.

```kdl
plugin "shaketune" path="~/kiseki-plugins/shaketune" {
    results-to-keep 20
}
```

| node | form |
|---|---|
| `plugin "name" path="dir"` | top-level, named (one namespace; `remove plugin "name"` as any named node); the name is the manifest's `plugin` name (lower-case letters, digits, `_`; not the first segment of an API method such as `machine` or `job`, and not `ext` or `hosts`); `path` the plugin's directory, relative to the file that declares the node, `~/` for the home directory, or absolute; it holds `plugin.kdl`, a regular file of at most 1 MiB; it is read once, after the layering |
| children `<option> <value>` | one per option the manifest declares (written again, the later one replaces), of its type and inside its `min`/`max`; an option without a `default` must be given; an unknown option is an error that lists the plugin's options |

The manifest, `<path>/plugin.kdl` (its errors name that file):

| node | form |
|---|---|
| `plugin "name" version="..." api=N license="..."` | once, required: all four; `api` inside the daemon's range (0 to 0 today) |
| `extension python="module"` or `extension exec="path"` | once, optional, exactly one of the two (`exec` a program, relative to the plugin's directory; `python` is read but not supported yet: its commands fail); required when the manifest has a `command`, `method` or `object` |
| `needs "word" ...` | once, optional: `motion`, `excite`, `stream:accel`, `files`, `driver-registers`, `driver-write`, `stage`, `overlay`; any other word or a repeated one is an error. What the plugin may call: `motion` every method that changes the machine (sessions, G-code, heaters, fans, jobs), `excite` `resonance.measure`, `stream:accel` `accel.record`, `accel.data`, `stream.open` and `stream.close`, `files` `ext.data_dir`; `driver-registers` `driver.reg.read`, `driver-write` `driver.reg.write` but no reading (a microstep table written with it can heat a motor more than the sine wave of its `run-current` does, and stays in the driver until the motor supply is off: [host-architecture.md](host-architecture.md#driver-registers)); reads and `estop` need no word; `setup.*`, `machine.recover`, `session.reconnect`, `config.reload` and `files.delete` are refused to every plugin. A line of G-code that does what another word is for needs that word beside `motion`: `SET_TMC_FIELD` needs `driver-write`, `STALLGUARD_TUNE` needs `driver-registers`, `LOAD_CELL_CALIBRATE_DELAY` needs `overlay`, and `M999` is refused to every plugin. Only the lines the plugin sends itself are looked at. A plugin with `motion` may also call a macro of the printer config, start a print file and call another plugin's command, and what these do is not checked against its own words: the macro and the file are the owner's, and the other plugin needs the words for what it does |
| `command "NAME" [group=] [visible=] [during-job=] { description "..."; param ... }` | a G-code command: named as a macro (upper case, not a built-in, a control word or a command the G-code layer skips such as `SET_PRINT_STATS_INFO`), its `param` children exactly as a `gcode-macro`'s; no body; `during-job=#true` (default `#false`): it moves nothing and may run while a job prints ([Commands during a print](#commands-during-a-print)) |
| `method "verb" class="read\|queued"` | an API method `<plugin>.<verb>` (verb: lower-case words joined by `.`); declared only, not served |
| `object { field "name" type="number\|bool\|string" }` | once: the fields of `ext.<plugin>`; a macro reads them as `printer.ext.<plugin>.<field>`, typed; the plugin's program sets them, and they are `null` until it does and whenever it does not run; `stages` is taken (the daemon's own, for a plugin with stages) |
| `option "name" type="number\|bool\|string" [default=] [min=] [max=]` | what the config node may set (kebab-case name; `min`/`max` for numbers; the default inside them) |
| `stage "name" kind="motor-offset" lib="path" { control "name" default= min= max= }` | a motion stage (needs `stage` in `needs`): `lib` is a shared library, relative to the plugin's directory; at most 8 controls, numbers the plugin can change while the printer prints; the daemon loads it when it starts the extension, so a stage of a plugin without one is never loaded. See [Writing a motion stage](#writing-a-motion-stage) |

At load, with no plugin code run: a plugin command named like a macro,
or like another plugin's command, is an error naming both; a macro call
to a plugin command is checked like a call to a macro (unknown key, a
quoted value for a number or bool, a literal of the wrong type or out of
range, a required parameter missing); `printer.ext.<plugin>.<field>` is
typed from the manifest's `object`, and a field it does not declare is
an error (a plugin without an `object`, and an extension the config does
not name, keep the old rule: any key, read as a string). `ks-printer
check` prints each plugin, whether its program can be started, what it
needs in words, its commands, methods, stages and options; `macros.list` lists its commands beside the
macros, with `plugin` set, and with `during_job` for those that run during a
print.

A program that is missing or not executable is no config error, because
the config may be checked on another computer. The daemon reports it in the
event log, and the plugin's commands fail with the reason. It is the same
with the library of a stage: `ks-printer check` says when the file is
missing, and never loads it. When the daemon cannot load it, the event log
says why, the plugin's commands work, and the stage cannot be configured.

### Running a plugin

The daemon starts the program when it starts itself, and runs it as its own
user. Installing a plugin is trusting it as any other program: `needs`
limits what it may ask of the printer, not what it may do on the computer.

It gets the environment of the daemon, with every variable that is set
there.

What the program prints appears in the event log, together with the entries
it makes there itself: up to 100 at once and one per second after that. The
rest is dropped, so that it does not push out other events. If the program
exits or hangs, its
command fails, the motion comes to a planned stop and the machine stays
ready. The heaters that the command turned up go off. The daemon starts the
program again after 1 s, then after 2, 4 and 8 s, and gives up after the
fifth failure within 10 minutes. A config reload, or the API method
`ext.restart` with the plugin's name, starts it afresh. `ext.restart` also
makes the daemon run a program that you have just built again. It is
refused while the plugin runs a command. A command that is called while the
program is starting waits for it, up to 5 s.

When the program ends, the daemon also kills the programs it started. If
the daemon itself is killed, a plugin written with `kiseki-ext` does that.
A program that has left the plugin's process group stays in either case. So
do the programs that a plugin in another language started, unless it ends
them itself.

### Commands during a print

In a print file, a plugin's command waits for the motion before it to end,
and the toolhead stands still until it is done. The console refuses it
while a job prints or is paused.

A command declared with `during-job=#true` promises to move nothing. It
runs while the job prints or is paused, from the file, from a macro and from
the console, and the motion goes on. Kiseki keeps it to the promise. While
such a command runs, its plugin

* may read everything that it may read otherwise, write to the log, set
  controls of its motion stages (`stage.set`) and fields of its object
  (`ext.state.set`), use its data directory and call `estop`;
* may not move, home, wait for the motion, run a line of G-code or record a
  sensor. These fail with the code `forbidden`;
* may not change a heater or fan, control the job, open a session or put a
  stage on a motor or take it off. These fail with the code `busy`, and work
  again after the command.

**When it acts.** A control that is set from a print file changes with the
first move after the line, exactly. From the console it changes with the
next move that is handed to the motors, about 0.3 s later. When a long move
is under way, it runs to its end first. Everything else that such a command
does in a file happens when the line is read, up to about 2 s before the
nozzle is there, and more when the moves are long.

With input shaping the change comes at the end of the move before it, where
that move's shaped motion has not quite run out. When two controls are set
separately, each keeps its own place: a change of one from the console does
not bring forward a change of the other that is still queued. A cancelled job
leaves the values set last, also those whose place it had not reached.

**A slow command.** The print does not stop for such commands, however many
there are. While the toolhead moves, a command may take the *spare* time less
0.1 s, 1 s at most. Spare is the motion that is queued beyond the next 0.25 s,
without the slowing down at its end. Before the toolhead starts to move, at
the start of the print and after every standstill, all commands together may
hold it back for 0.1 s.

In a print file, a command that has not answered by then, or whose plugin does
not run or is still starting, is skipped and the print goes on. After one that
ran out of time, the next ones are skipped without being called until 0.5 s
are spare or the toolhead starts anew from rest. With less than 0.12 s
spare, a command is skipped as well. So a line behind each of many short moves
must be answered faster than a move takes, or some of them are skipped. If a
plugin of the config has such a command, a job begins to move with 0.2 s more
motion queued.

Skipped means skipped: whatever the command asks for afterwards is refused
with the code `cancelled`, in this print and in a later one. A control that it
had set before then holds, and the warning says so. Until its program has
answered, its other `during-job` commands are skipped too. A program made with
`kiseki-ext` always answers. When another one does not, the event log says so
when a later line is skipped for it, 10 s or more afterwards: call one of the
plugin's commands while nothing prints, which may fail once, or restart the
plugin with `ext.restart`. The event log also has
the first skipped line and after that a number now and then. At the end of
the job, the log and the job's output say how many lines were skipped of
which command.

With nothing in motion the limit is 5 s for each command. In a macro that the
console runs during a print, a slow command is skipped in the same way. One
that is typed in the console fails instead, and can be tried again.

**An error.** An error that the plugin returns, or a wrong parameter, fails
the print as any line does. So does a call that breaks the promise, unless the
program handles the refusal. A command in a file also fails or is skipped
while a client's session or another plugin's command is open ("session N is
open").

### Writing a plugin in Rust

The crate `kiseki-ext` (`crates/kiseki-ext`, MPL-2.0) is the program's
side. Its documentation describes sessions, cancelling and time.
`examples/plugins/lag-compensation` is a complete plugin to copy, and
[Writing a plugin](user/15-writing-a-plugin.md) walks through it.

1. Make a cargo project of your own that depends on the crate, in the
   version of your daemon:

   ```toml
   [dependencies]
   kiseki-ext = { path = "/path/to/kiseki/crates/kiseki-ext" }
   ```

2. In `main`, call `Printer::connect("tune", ...)` with the manifest's
   name, then `serve` with a function that runs the commands. A plugin that
   also does something of its own, such as setting a value again after
   every homing, calls `next_command_until` in a loop instead, as the
   example does.
3. Build it with `cargo build --release` on the printer's computer, or for
   its architecture.
4. Put `plugin.kdl` in a directory, copy the program to the path that
   `exec=` names and make it executable. If `exec=` names a shell script
   that starts the program, its last line must be `exec /path/to/program`:
   otherwise what the plugin started stays when the daemon is killed.
5. Name the directory with a `plugin` node in the printer config, and look
   at it with `ks-printer check`.

The program must take the time from `Printer::now` and wait with
`Printer::sleep`. It may compute for 10 s between two calls while it has a
session, which a command always has, and for 60 s otherwise. After that the
daemon takes it for hung and kills it. A computation that was under way when
a command arrived keeps its 60 s, and the command waits. After 10 s of
waiting the event log says that the plugin is still busy.

Outside a command the plugin moves the machine in a session of its own,
`Printer::session`. Opening one fails with the code `busy` when a command
of the plugin was called first. Serve the command and try again. While the
plugin has a session, `gcode.run` and every other call that waits in the
command queue is refused with the same code, because it would wait for the
session to end. Use the session's own calls, such as `Printer::gcode`,
which is answered when the line is accepted. Without a session,
`gcode.run` (through `Printer::call`) is answered only when the motion of
the line has ended.

A program that keeps something about where a motor stands keeps the
stepper's `reference_epoch` with it: the field changes whenever the motor
is enabled, released, homed or stopped by a fault. It must not be kept in a
file: the numbers start over with the daemon. `Printer::read_driver_register` gives it
together with a register of the driver
([host-architecture.md](host-architecture.md#driver-registers)).

#### Recording a sensor

With `needs "stream:accel"`, `Printer::open_stream` samples an accelerometer
of the config while the session moves. `Printer::move_to` returns a handle,
and `Printer::move_times` tells for it when the move starts and ends and
which part of it has a constant speed. Samples and moves have one clock,
that of `Printer::now`:

```rust
p.idle()?;
let source = "accelerometers.toolhead".to_string();
let of = StreamOpenParams { source, ..Default::default() };
let (samples, lost) = p.with_stream(of, |p, s| {
    let h = p.move_to(Move { x: Some(150.0), feed: 60.0, ..Default::default() })?;
    let t = p.move_times(h)?;
    // Each is a time in s, then g along the axes of the chip.
    p.cruise_samples(s, &t)
})?;
```

`with_stream` closes the stream also when the closure fails.
`Printer::open_stream` and `close_stream` do the two halves by themselves; a
`Stream` that is dropped is closed before the session's next operation.
`Printer::gcode_moves` runs a line of G-code or a macro and returns a handle
for all its moves. `Printer::positions_at` gives the toolhead and every motor
at any past time, also while they speed up or slow down
([Where the toolhead was](user/15-writing-a-plugin.md#where-the-toolhead-was)).

- A stream opens only at rest and only in a session that is not a print's.
  It runs for 120 s at most and ends with the session, whatever ends that.
- While it is open the machine makes plain moves and dwells of that session
  and nothing else. Homing, probing, bed mesh and Z tilt, a resonance
  measurement, driver registers and putting a stage on a motor are refused.
  So is turning the motors on or off. Close the stream first. A stage's
  controls can be set, and at rest a stage can be taken off.
- On a CAN bus the samples may take a quarter of the bus, because the
  device's clock is measured over the same bus. That is 1600 Hz at 1 Mbit/s
  and 800 Hz at 500 kbit/s. A higher rate is refused, and the refusal names
  the rate that fits.
- The first samples come about a second after the opening, because their
  times have to be fitted. `align_ms` bounds the error of a sample's time
  against the motion's. See [How good the times are](#how-good-the-times-are).
- The motion never waits for the plugin. A plugin that computes for longer
  than about two seconds without a call loses samples, and `close_stream`
  says how many.
- The constant part of a move leaves out what the input shaper smears into
  it, so every motor turns at a constant speed there. A short move has none,
  and an arc has none. Of several moves in one handle it is the longest
  straight part.
- `cruise.position` is where the motors have the toolhead at `cruise.start`,
  and `cruise.motors` gives each motor's microsteps there and its speed. At
  the time `t` of the constant part a motor is at
  `usteps + speed * (t - start)`. The count is that of
  `steppers.<name>.usteps`, so a reading of the driver's table position
  (MSCNT) taken before the stream gives the electrical angle. It holds while
  `reference_epoch` is the same. What a motion stage adds to a motor is not in
  it: with a stage on, add the stage's own offset.
- A move that a stop cut short has `cut_short` set and the times of what was
  made of it.

#### How good the times are

A sample's time is the instant at which the chip had it ready. The chip only
says how many samples it holds when the device reads it, so the daemon fits
the chip's real rate to those reads. Measured in the simulator, as the
largest error of any sample:

| chip's rate | largest error |
|---|---|
| 0.25 % or more off its nominal rate | 0.2 ms |
| within 0.2 % of it, 3200 Hz | 0.25 ms |
| within 0.2 % of it, 1600 Hz | 0.45 ms |
| within 0.2 % of it, 800 Hz | 0.75 ms |

A chip close to its nominal rate is always read at the same point of its
period, and nothing tells which. That leaves up to about half a period, and
the error can change by as much during a stream. `align_ms` allows half a
period and up to 0.35 ms more for it. A sample lost in the chip's buffer or on
the way does not shift the later ones.

Between counting the chip's samples and reading the first, the device needs
some time that nothing shows, and every sample's time is late by it. The
table leaves it out. `align_ms` allows 0.14 ms for it, which is an estimate.

The fit follows a rate that changes by up to 0.02 % a second. A LIS2DW12 at
rest was seen to change that fast for about 2 s. A chip that changes faster
can be further off than `align_ms` says.

On CAN the difference between the two directions of the bus comes on top,
because a clock measurement cannot see it. The simulator delays only what the
device sends, which adds 0.25 ms at 1 Mbit/s and 0.5 ms at 500 kbit/s. That
is more than a real bus should have. `align_ms` includes it.

The chip's own filter delays the acceleration before all this. That delay is
in no figure here, `align_ms` included, and the datasheets of the ADXL345
(Rev. 0) and the LIS2DW12 (DS11811 Rev 9) do not give it. It is constant for a
rate. A plugin that needs the phase at a motor's angle can remove it by
measuring in both directions, or against an offset it knows, for example one
that its own stage adds.

#### Keeping something

`Printer::data_dir` (`needs "files"`) gives the plugin a directory of its
own, `plugins/<name>` in the printer's data directory (`plugins-sim/<name>`
with `--sim`). What is to outlast the program goes there: Kiseki never
deletes it.

`Printer::set_state` sets the fields that the manifest's `object` declares.
A value of another type is refused, and so are a number that is not finite
and a field that is not declared.
The values are gone when the program ends, for whatever reason, so set them
again when it starts. They may take 16 KiB together, and 20 calls a second
are accepted.

A program in another language speaks the same protocol, which
[chapter 9 of the developer guide](dev/09-host.md#sessions-and-extension-hosts)
describes. It must exit when its standard input ends.

### Writing a motion stage

A *motion stage* adds a small position offset to a motor while the printer
prints. It is a function from the motor's commanded position and speed to
an offset in microsteps. A plugin that has one consists of two pieces that
share no memory: the stage in a shared library, which the daemon loads,
and the plugin's program, which decides when the stage is on which motor
and with what data.

The library runs inside the daemon, on the thread that feeds the motors. A
panic in it is caught and stops the print. A crash in it, such as an
invalid memory access, ends the daemon.

1. Make a library that depends on `kiseki-stage` (`crates/kiseki-stage`,
   MPL-2.0). It can be a cargo project of its own, or the `src/lib.rs` of
   the program's, as in `examples/plugins/lag-compensation`. The
   `crate-type` is then `["cdylib", "rlib"]`, so that the program can use
   its types:

   ```toml
   [lib]
   crate-type = ["cdylib"]

   [dependencies]
   kiseki-stage = { path = "/path/to/kiseki/crates/kiseki-stage" }
   ```

   Do not set `panic = "abort"` in its profile: the build stops there,
   because a panic could not be caught. A crate that forbids `unsafe_code`
   must lower that to `deny`, because the export macro contains some.
2. Implement `MotorOffset` (the offset, and the limits it promises to keep)
   and `FromParams` (an instance from the bytes your program sends), and
   write `export_motor_offset!(YourType);`. The crate's documentation has a
   complete example, the units and the signs. The offset must be exactly 0
   where the speed is 0.
3. Build it with `cargo build --release` for the printer's computer and
   copy the `.so` file to the path that `lib=` names. Declare it in
   `plugin.kdl`:

   ```kdl
   needs "motion" "stage"
   stage "lead" kind="motor-offset" lib="lib/liblead.so" {
       control "gain" default=1.0 min=0.0 max=1.5
   }
   ```

4. In the program, call `Printer::configure_stage` with the stage's name,
   the stepper's name, the bytes and the values of controls. After a new
   build of the library, `ext.restart` loads it.

Link everything that the library needs into it, or install it where the
system's linker looks. The daemon loads a copy of the file from memory, so
a library that looks for others beside itself (`$ORIGIN`) does not find
them. The daemon loads one library at a time: one whose static constructor
does not return keeps every other plugin with a stage from starting.

**When to configure.** The daemon installs a stage only when nothing
moves and nothing is queued, so call `Printer::idle` first. Otherwise, and
while a resonance is measured or an accelerometer recorded, the call fails
with the code `busy` and may be tried again later. The motors must be
enabled, except for a stage that does not use the position. The codes
`state` and `fault` mean that the machine is not up, or that its motors are
released: try again when its state is another one. Any other refusal stays
the same until something is changed. The daemon checks the stage before it
installs it, which takes up to about 4 s per motor, and refuses one that
breaks its promise, takes too much time, or
needs more segments than the motor has to spare. The refusal lists what
the stage needs and what is available for each band of speeds.
`steppers.<name>.stage_segment_rate` in the object model has the
available number beforehand, and `steppers.<name>.stage_max_rate` the
largest `max_rate` that the motor accepts.

Parameters may depend on where the motor stands, for example on its
driver's microstep counter. Give `configure_stage` the stepper's
`reference_epoch` from the moment of the measurement then. The stage is
refused if the motor was enabled, released or homed since; measure again
and repeat the call. The daemon itself refuses a stage when that happens
while the stage is made and checked.

The last argument of `configure_stage` is a tag: up to 64 bytes in your own
words, for example the value that the stage was made with, or a hash of the
parameters. The state gives it back with the stage. A program that starts
again and finds its stage in force can so tell which one it is.

A stage that uses the position stops being applied when the motor's position
reference changes: when the motor is enabled, released or homed, or after a
fault. The state then says why (`muted`), and the stage stays off until the
program configures it again.

A stage whose offset depends on the speed alone should say so: return
`false` from `MotorOffset::uses_position`. The daemon then passes 0 for
every position, and installs the stage also while the motors are released.
The stage goes on after a homing, a release or a fault, also in the middle
of a print. Only a violation takes it off. The stage must not work the
position out for itself, for example by adding up the velocity: the daemon
cannot see that, and the sum is wrong after a homing. Homing itself runs
without an offset, as for every stage. Such a stage needs no
`reference_epoch`. If the program gives one all the same, it is compared
when the call comes, and not again.

The daemon does not remember a stage: after it starts, and after a config
reload with changes, no stage is installed. The event log says when a stage
goes on a motor, when it is taken off, and when and why an applied one is
off.

For a stage that uses the position the program can do both by watching the
objects `toolhead` and `ext.<plugin>` and configuring the stage when it
finds it missing or muted. That works between prints. During a print it does
not, because the queue is seldom empty. A print whose start homes the
printer must then call a command of the plugin after the homing, best in the
start macro, and the command configures the stage.

**During a print.** `Printer::set_stage` changes controls at any time. The
change takes effect from the next move that the daemon hands to the
motors, about 0.3 s later, or from the line of the print file when a command
with `during-job` makes it ([Commands during a
print](#commands-during-a-print)). The state has the values set last, also
before they take effect. A stage keeps working when the program
ends, and the program finds it in `Printer::stages` when it starts again.

`ext.<plugin>.stages` lists each stage with `error` (why it is not loaded)
and, for each motor it is on, its `tag`, `uses_position`, `muted`, the `controls`,
`held_back` (the share of the motion in which the motor's queue had no room
for the offset), `violations` and `last_violation`. The last two start again
when another stage is put on the motor. `gone` lists the motors that the
stage was on and is not any more, with who took it off (`by`): `plugin` for
the plugin itself, `client` for the owner of the printer (below), `machine`
when the machine ended with it. The owner's `stage.clear` is noted as `client`
also when the stage is not on the motor at that moment, because the plugin may
be about to put it back. (When the plugin's `stage.configure` is already on
its way at that moment, it comes last and the stage is on: look at
`motors` afterwards.) `client` stays over a new start of the
machine or the plugin, until the plugin configures the stage again. The
daemon forgets it when it ends. A plugin that keeps its stages in place by
itself should leave a motor with `client` alone until it is asked. After a
violation, which is an
offset beyond the promised limits or a panic, the print stops as failed and
the stage is muted.

**Without the program.** When the plugin's program has ended for good (the
daemon gives up after five crashes), its stage still works. The owner of the
printer can take it off with the API method `stage.clear`, which needs the
names of the plugin, the stage and the motor (`plugin`, `stage`, `motor`)
from a client that is not a plugin. As for the plugin itself, nothing may
move or be queued: pause a print first, and it goes on without the stage
when you resume it. The event log says which client took the stage off, and
the plugin finds it in `gone`. A
plugin cannot take off another plugin's stage.

A stage cannot be put on a motor of a motor group, on one that turns with
the extruder, or on a motor that has another stage.

## Editing the config over the API

The daemon reads, checks and writes the printer config, the files it
includes and the user's own board files through the `setup.*` methods
of its API (`crates/kiseki-printer/src/setup.rs`, wire types in
`kiseki_api::setup`). They are for a setup page; the printer page never
writes a config.

**The config's state.** `state.get` (`config.kind`, `config.diagnostics`)
and `setup.state` say how the config stands:

| kind | when | the daemon |
|---|---|---|
| `missing` | there is no config file | serves the API and the web pages, drives nothing |
| `empty` | the file has no printer in it | the same |
| `errors` | the file does not load | the same |
| `ok` | it loaded | runs the printer |

The summary is `config-error` in the first three. `ks-printer serve`
with no `--config`, no `$KISEKI_CONFIG` and no XDG file takes
`$XDG_CONFIG_HOME/kiseki/printer.kdl` as its config, starts in
`missing`, and the first write creates the file and its directory. A
file named with `--config` or `$KISEKI_CONFIG` that is not there is
`missing` too, with `named` set and a message to check the path: a new
printer written from the page goes to exactly that path. With no config
the daemon listens as it always does (`0.0.0.0:8780` unless `--listen`
says otherwise), so the default password opens the setup page to the
network until a password or token is set; `setup.state` then has
`default_password` set and the page warns.
Each *diagnostic* has `severity`, the `file` id (below; `null` for a
file the API does not know), the `path`, a 1-based `line` and `col`
(`null` for a problem with the whole file), `message` and `help`. The
older `errors` list of text stays beside it. A written config takes
effect with `config.reload`, whose result carries the diagnostics too.

**File ids.** A client names a file by id, never by path:

| id | file | written |
|---|---|---|
| `printer` | the daemon's config file (through a symbolic link, the file it names, wherever it is) | yes, unless it is in a shipped directory (below) |
| `include:<path>` | a `.kdl` file at a relative path of plain names, looked for in the config's directory, then the other places an `include` in it is looked for; never the printer config itself, a file in the user board directory or one in the data directory | only in the config's directory |
| `board:<id>` | the board file the board search finds (`<id>`: letters, digits, `.`, `-`, `_`) | only in `boards/` beside the config (the *user board directory*), and only when no `--board-dir` or the config's directory has the id first |
| `template:<name>` | `printers/<name>.kdl` in an include directory | never |

A path that leads outside the config's directory, symbolic links
followed, is refused. A shipped file is read, never
written: a file below the release package; below a `--board-dir` or
`--include-dir` that lies apart from the config's directory; and below
`printers/` of an `--include-dir` that contains the config's directory
(a config run straight from the repository's `configs/printers/` with
`--include-dir configs` is read-only here). A search directory inside
the config's directory, the user board directory, or one that contains
the config's directory (`--include-dir ~`) leaves the config and its
includes writable. An `include:` file found in an include directory
outside the config's directory is not written. A user board with the id of
a shipped one hides it; `setup.files` lists the hidden file as
`shadows`.

A draft's `include` (in `setup.validate` and in a write's check) reads
only the config's directory, the include and board directories, a
shipped `configs/` directly above the config's or an include directory,
and files the saved config reads already. One load, at start, at a reload or
of drafts, reads at most 128 files and 8 MiB; a file included a second
time in one config is an error. Text from a client or a file is
refused before parsing when it nests deeper than 32 levels or would
make the KDL parser recurse deeply (a long chain of `/-`, a block
comment of many parts): an error, never a crash of the daemon. A `/-`
inside a part already commented out with `/-` is refused too (the parser
reads some commented-out parts twice, so nesting them doubled its time
per level): comment out the outer part only, or use `//`. What is
accepted parses in time linear in its length, at most about 3 µs a byte
in a release build (1.4 s for a 512 KiB file of `/-` entries, the
slowest kind measured).

**Methods.**

| method | does |
|---|---|
| `setup.state` | the config's kind and diagnostics as `state.get` has them (the config that runs; after a reload that failed, still the one loaded before, with the failed load's diagnostics in `load_errors`), `changed` (the config or a file it includes changed on disk since the running config loaded: saved, not applied), `named`, the summary, whether files may be written now (`writable`, `why_not`), the user board directory, whether `ks-fw` is available, `default_password` (the default password opens the daemon's network port) |
| `setup.files` | the config, the includes it reads, every board the search finds and the templates, each with id, kind, path, whether it is written, whether it exists, size and SHA-256 |
| `setup.read` | a file's text and hash, or one of its backups (`backup`). With `from`, the id of an including file, `id` is `include:<name as written there>`: the file is looked for as the loader does, and `info.id` is the id of the one found |
| `setup.validate` | loads the config (target `printer` or an include) or a board (`board:<id>`) with *drafts*, texts by file id read in place of the files, and answers whether it loads, the diagnostics, and for a config the devices with their derived firmware options, the axes and the heaters; for a board that loads, `board`: its chip with the chip's build facts (as `setup.chips`), the cargo profile for its flash size, the flash size, bootloader and image offset, the links, the board hash (16 hex digits) and each MCU pin it names with its users (as the board's pin-conflict check names them) and the header pins wired to it. A draft of a file that is not there yet counts as there. An include the config does not read is checked as KDL alone, with a warning saying so. Nothing is written or driven. |
| `setup.write` | writes a file (below) |
| `setup.delete` | deletes a user board or an include in the config's directory, with the hash last read; backed up first; never the printer config |
| `setup.backups` | a file's backups, newest first |
| `setup.outline` | the nodes of KDL text, each with its name, arguments, properties, children and the byte ranges of each; or the first syntax error |
| `setup.edit` | applies edits to KDL text and answers the new text |
| `setup.schema` | the schema of printer configs or board files (below, "The schema") |
| `setup.board_resources` | what a printer config can name on a board: its MCU and links, stepper sockets with their drivers, heaters, fans, thermistors, inputs, outputs, LEDs, buses, headers |
| `setup.chips` | the chips a firmware is built for (the build table), each with its family, firmware crate, Rust target, chip feature and build feature, the profile rule, and why it cannot be the USB-to-CAN bridge or run USB and CAN at once |
| `setup.chip_pins` | for a chip name (at most 64 printable characters), what Kiseki's chip tables know: its build facts, the pin names Kiseki accepts for it, the pins with known functions (timer channels with their alternate function and, for each, why the firmware does not drive it for a `pwm-output` or a `neopixel` line when it does not, and a build option that takes it; an RP2040's PWM slice channel, its USB pins), whether that is the whole pin list (an RP2040's only), the timers the firmware keeps for itself, the sources, and what the tables do not know (the chip's pins, ADC inputs, peripheral pins; for a chip no firmware is built for, whether it has the pins of its die's table). Nothing is filled in beyond the tables. |
| `setup.firmware.status` | per device of the config file on disk: board, chip, resolved bootloader, link, the flash methods (`ks-fw`'s choice first, then the alternatives), the build hash the config implies with the derived options, the build hash the device reported when last brought up (`running`, from the running session or from a bring-up refused for that device) and whether it `matches` (and `mismatch_allowed` when the session came up with another build under `--allow-firmware-mismatch`), whether an image for the build is saved, and a CAN device's interface and bit rate; and whether the daemon has a `ks-fw` (`--fw-tool`, or a release package's or deploy tree's), the deploy tree it runs from (`deploy`) and each device's image there by name (`deployed_image`), the daemon's search directories, the release and its saved-image directory, the daemon's data directory (`KISEKI_DATA` for a hand-run `ks-fw`), and whether this computer looks able to build (`cargo` on the `PATH`, the firmware sources present). A config that does not load gives no devices and its first error. Per device, `flash_refusal`: why the daemon cannot flash it itself (`null` when it can); and `flash_job`, the flash job running or the last one. |
| `setup.flash.plan` | runs `ks-fw flash --dry-run` for a device of the config file on disk and answers its output (`plan`), its exit status, whether it succeeded (`ok`), the method and `plan_hash`, a hash of the device, the method and the plan; `busy` while a flash job runs |
| `setup.flash.start` | flashes a device as a job, with the `plan_hash` the user confirmed; answered with the job once the tool runs, or with the refusal: `state` while printing, paused or applying a config, `refused` for a heater with a target, above 50 C or with no reading, a method the daemon does not drive, a failed dry run or a session end a device did not confirm, `busy` while another job runs or images are being imported, `conflict` when the plan changed, `cancelled` when a cancel, an emergency stop or the daemon's stop came before the tool started ([Flashing from the Setup page](user/05-flashing.md#flashing-from-the-setup-page)) |
| `setup.flash.job` | the flash job (running, or the last one) and its output from line `since` on: `lines`, `next` (the line to ask from next) and `dropped` (lines no longer kept; the last 2000 are). The job's `board` says, once it has ended, what it left the board in: `untouched`, `not-written` (its old image intact, it may wait in its bootloader), `partial`, `unknown` (treat as `partial`) or `flashed`. Job ids name the daemon run, so none is used twice |
| `setup.flash.cancel` | cancels a job before its tool starts; `refused` once the daemon has decided to start it |

**Writes.** A write carries the text and `base_hash`, the hash of the
text the edit started from (`null` for a new file). When the file on
disk has another hash, the write fails with `conflict`, and the error's
`data` holds the file's text and hash as they are. The text is checked
as `setup.validate` checks it; one that does not load is written only
with `allow_errors`, and otherwise refused with `bad-request` and the
diagnostics in `data`. The file is written to a temporary file created
anew in the same directory (never through a link already at its name),
synced and renamed over the old one, so a power loss leaves the old
file or the new one. The file keeps the old file's mode; a new file is
`0600` (owner only: a config can hold the password). The old content
goes to `<data>/state/<printer>/config-backups/<file id>/` (mode
`0700`, each backup `0600`), named by a sequence number and the UTC
time; the 20 made last are kept, by the number, so a clock that is
wrong (a board without a real-time clock before NTP) never removes the
backup just made. A file is at most 512 KiB. Writes and deletes are
refused (`state`) while a job prints, is paused or is starting, since
the next reload would load the changed file; the check is made again
just before the file changes, and a `job.start` that arrives while a
file is written is refused ("start the job again in a moment").
While a flash job runs they are refused with `busy`.

**Edits.** `setup.edit` keeps the text the source of truth. An edit
changes only the bytes it is about; comments (also in a block that
holds nothing else), blank lines, the line endings (CRLF kept) and the
formatting of every other entry stay. Node paths are child indices from
the top: `[3, 0]` is the first child of the fourth top-level node, and a
slash-dashed node has no index.

| op | does |
|---|---|
| `set-prop` | replaces a property's `key=value` in place, or adds it after the node's last entry |
| `remove-prop` | removes the property and the space before it |
| `set-arg` | replaces an argument; `index` equal to the count adds one |
| `set-child-value` | sets the first argument of a child such as `microsteps 16`, adding the child last when there is none |
| `add-node` | inserts one node's KDL text at `index` (`null`: last) with the indentation of its siblings; a node without a child block gets one |
| `remove-node` | removes a node with its line when it is alone on it |
| `move-node` | removes a node and inserts it under `to_parent` (a path as before the move) at `index` (its position after) |

A value is a JSON string, number, boolean or null, or `{"raw": "40.0"}`
for KDL text written as it is. A number arrives as JSON gives it, so
`40` is written `40`; a float that must stay a float is sent raw. A raw
value must be exactly one KDL value (no comment, `;`, line continuation
or second entry after it). The text must parse before the edits and
after each one, or the edits are refused as a whole (`bad-request`).

## Overlays

Some settings depend on what is on the printer at the moment, such as the
build plate. An *overlay* is a named set of settings on top of the config.
This section assumes the layering rules under "Board and include search"
above.

```kdl
overlay "plate-smooth" {
    alias "Smooth PEI Plate"
    eddy-probe "probe" { calibration; }
}
```

An overlay holds `alias` lines and top-level nodes of the config, written
as an including file writes them, with only the values that change. The
config is loaded as if the `overlay` nodes were not there;
`ks-printer check --overlay` applies them. A running printer cannot load
one.

**Names.** An alias is another name for the overlay, for example the name
the slicer uses. The names and aliases of all overlays must differ from
each other, without regard to case, so an alias cannot repeat its own
overlay's name either. A name or alias is not empty and has no `*`, no
control characters and no spaces around it. `saved-data` is reserved. A config has at most 64
overlays.

**What an overlay can set.** Only settings marked *overridable* in the
schema ("The schema" below). Anything else is an error when the config
loads, at its file and line, whether or not the overlay is used.

| setting | in an overlay |
|---|---|
| `eddy-probe` `calibration` | The calibration of the probe for this plate. Without a block (`calibration;`) the probe is not calibrated, and homing Z with it is refused. |

The node that holds the setting must be in the config: an overlay cannot
add one. `remove` is refused inside an overlay.

**Several blocks of one name.** An overlay may be written in several
places, for example in an included file and in the file that includes it.
The name must then be spelled the same. The blocks are kept apart and
applied one after another, in the order of the files. `remove overlay
"<name>"` removes all blocks written before it.

**`depends-on`** inside a node of an overlay is checked when the overlay
is applied, against the config with the overlays before it. When it does
not hold, only the block it stands in is skipped.

A skipped block that holds a `calibration` also takes the calibration
below it out of force: that one belongs to another plate, and homing Z
with it could drive the nozzle into the bed. The probe is then not
calibrated, unless a block applied later brings a calibration that fits.
The warning says so. It makes no difference whether the `depends-on`
stands in the `eddy-probe` block or in the `calibration` itself.

**Order.** Overlays apply after the config, its includes and its saved
data, in the order they are asked for. Of two that set the same value, the
later one wins. A `calibration` with a block after a `calibration` without
one gives a calibrated probe. The saved data itself takes no `overlay`
nodes.

**Checks.** When the config loads, each overlay is applied alone and the
whole result is checked like any config. An error or a warning that the
config does not have by itself starts with the overlay's name. Firmware
builds do not read overlays, and overlays change no image.

`ks-printer check` lists the overlays. `--overlay <name>`, which may be
repeated, checks the config with those overlays, in that order. With
`--effective` it prints that config. `--effective` alone prints the
`overlay` nodes as written, at the end of the text.

In the code, `PrinterConfig::with_overlays` gives the config with a list
of overlays. It computes from the config as it was loaded and leaves that
unchanged (`crates/kiseki-config/src/overlay.rs`).

## The schema

The vocabulary of this format is also kept as data, in the schema files
`crates/kiseki-config/schema/*.schema.kdl` (one per topic; the format
is described in `crates/kiseki-kdl/src/schema.rs`). Each node type has
its parent, how often it may appear, one line of help, a link to its
section here, its arguments, properties and value children with type,
unit, default, allowed words and range, and an example.
`overridable=#true` on a node, a property or a value marks what an overlay
may set ("Overlays" above); on a node it covers everything in it. The Setup
web page builds its forms, tree and catalogue from it (API method
`setup.schema`).

The parser stays the authority; the schema is the guidance. Tests in
`kiseki-config` hold the two together: every node, property and argument
of the configs in `configs/` is in the schema; while those configs and a
document built from every example load, the parser's checks record the
properties, argument counts, children and enum words they allow at each
node path, and these must equal the schema's; every setting marked
overridable is one the parser knows; every example reaches the
parser without a vocabulary error; `repeat` equals the merge rules; and
every doc link names a heading that exists. Help text and units are not
machine-checked. A change to the vocabulary changes the schema in the
same commit, or these tests fail.

## Not built

Conditionals are not built
([extensions-proposal.md](proposals/extensions-proposal.md) section 5).
Probe offsets, the Z endstop's position and the bed mesh are not saved in
the saved data.
There is no compatibility with Klipper's `printer.cfg`.

