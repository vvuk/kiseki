# 5. Printer configuration

> **Hardware status:** loading and checking configs, and running the example
> printers, was done on the simulator while writing this page. One config,
> `configs/printers/ender3-hwtest.kdl`, has brought up a real machine (the
> SKR in an Ender 3, 2026-11-30: drivers set up, X and Y homed, no heater);
> nothing else here has run on hardware.

A printer is described by one KDL file. It names the devices, says which
board each one is, and describes steppers, axes, heaters and the rest in
terms of the names printed on those boards.

Full reference: [`docs/config.md`](../config.md) (every node, default and
rule). Board files: [`docs/board-definition.md`](../board-definition.md).

## Checking a config

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl config
```

This loads the file, validates it against the board files and prints what it
understood. Nothing is connected. From the example:

```text
printer configs/printers/ender3-skr-mini.kdl: Cartesian kinematics, max velocity 200 mm/s, max accel 2000 mm/s^2
  machine: release drivers after 600 s Faulted, real-time relay priority requested
  device main: board btt-skr-mini-e3-v3.0 (hash 583d05fa6f9f6104), link usb (USB device `replace-with-your-id`), host-loss timeout 5 s, image build hash a64d6258a34481a8
  stepper stepper-x (x): main:X (motor 0), 80.000 usteps/mm, TMC2209 0.58 A
  stepper stepper-y (y): main:Y (motor 1), 80.000 usteps/mm, TMC2209 0.58 A
  stepper stepper-z (z): main:Z (motor 2), 400.000 usteps/mm, inverted, TMC2209 0.58 A
  stepper extruder (e): main:E (motor 3), 93.023 usteps/mm, TMC2209 0.58 A
  axis X: 0..235 mm, max 200 mm/s, 2000 mm/s^2, endstop main:X-STOP (input 0) trigger high pull none (board default), homes Min at 0 (50 mm/s then 5 mm/s, retract 5 mm)
  axis Z: homes against probe eddy
  heater hotend: main:HE0 (heater 1), sensor main:TH0 (ADC 0) ntc-100k-3950 on 4700 Ω pull-up, 0..275 °C, bang-bang ±2 °C, 0.41 °C/code at max-temp
  fan hotend-fan: main:FAN1 (fan 1), on with heater hotend above 50 °C
```

A board is named by its bare id (`board="btt-skr-mini-e3-v3.0"`), never a path. It
is looked for, first match wins, in each `--board-dir DIR` (repeatable, in the order
given), then the config file's own directory, then `boards/` beside the config file,
then `../boards/` from it (the examples in `configs/printers/` find their boards
that way). The defaults are relative to the config file, not to the directory you
run the command in. A config kept outside the repository needs
`--board-dir <repo>/configs/boards`. `include "file"` is a relative file name,
resolved beside the file that contains it, then in each `--include-dir DIR`;
absolute paths are refused. `kiseki-cli --config FILE config` prints the file each
board came from and notes a board id found in more than one directory (the first one
is used).

## The examples

| file | machine |
|---|---|
| `configs/printers/ender3-skr-mini.kdl` | cartesian bed-slinger, one SKR Mini E3 V3.0 on USB, Z homed with an eddy probe |
| `configs/printers/ender3-hwtest.kdl` | the config of the 2026-11-30 hardware session on that Ender 3: X/Y endstops, thermistors as `temperature-sensor`s, **no heater**, Z enabled but never homed |
| `configs/printers/ender3-heat-hwtest.kdl` | the same machine with heaters (a layer over `ender3-hwtest.kdl`): hotend and bed as `heater`s, FAN0 bound to the hotend, first-run targets at most 220 / 70, bang-bang; the default Katapult image refuses to heat until the watchdog test (45) passes; not run on hardware (hardware tests 51-61, 63) |
| `configs/printers/ender3-eddy-usb-hwtest.kdl` | the `ender3-hwtest.kdl` machine plus the BTT Eddy USB as a second device on its own USB cable (probe and coil thermistor read only, the probe not mounted, no Z homing); brought up on hardware 2026-12-02 (hardware tests 213, 214, 217, 218) |
| `configs/printers/ender3-eddy-hwtest.kdl` | first-run config for the eddy probe on that Ender 3; **does not load as committed** until its `PLACEHOLDER` values are measured (hardware tests 190 to 195) |
| `configs/sim/corexy-4z-ebb36.kdl` | CoreXY with four Z motors on a simulator-only mainboard, extruder and Z probe on an EBB36 toolhead on CAN |
| `configs/printers/trident-octopus-ebb36.kdl` | Voron Trident style: Octopus V1.1 H723 on USB with TMC2209 socket modules, three Z motors, EBB36 toolhead on CAN, sensorless X and Y |
| `configs/sim/sovol-zero-sim.kdl` | SIMULATOR-ONLY model of a fast CoreXY (1,200 mm/s, 40,000 mm/s^2, 152 mm bed), 3-motor main board on USB, extruder toolhead on CAN; for host-speed measurements, not a real board |

Each carries comments marking every value that must be verified on the real
machine before first use.

## A worked example

The following is `configs/printers/ender3-skr-mini.kdl`, shortened. Units are mm,
mm/s, mm/s² and amperes unless a name says otherwise.

### Format and devices

```kdl
format-version 1

device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="replace-with-your-id"
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}
```

`device` gives a device a name of your choice (`main`) and its board (the
file `configs/boards/btt-skr-mini-e3-v3.0.board.kdl`). Everything else refers to
board resources as `main:<name>`.

`link` says how to reach it:

| form | meaning |
|---|---|
| `link "usb" id="<device id>"` | USB, found by the device id (`kiseki-cli devices` lists it) |
| `link "usb" path="/dev/serial/by-id/..."` | a serial port by path |
| `link "can" interface="can0" id="<device id>"` | CAN, found by discovery |
| `link "usb" sim=#true` | a simulated device (needs `--sim`) |

`jumper` states the position of a jumper the board file declares, where it
matters. Here the endstop inputs share pins with the drivers' stall outputs
through jumpers that must be removed for mechanical switches.

Optional device settings: `host-loss-timeout` (seconds, or `"off"`; default
5; `"off"` holds the drivers only while no host connects: every later
bring-up, successful or failed after it started the board, releases them,
an unbraked Z drops), `heat-without-watchdog #true`, `merge-tolerance`, `max-clock-uncertainty-us`
(microseconds, default 350: how uncertain the host's model of this board's clock may be
before homing or a move is refused with "try again"; raise it for a board whose homing
is refused that way), and overrides of the
board file's `bootloader` and `flash-kib`.

The `id=` is also the id `cargo build-fw` bakes into the firmware image built for
this device (see [Building firmware](02-building-firmware.md)); change it and flash
the new image to rename a board. After a rename add `previous-id="<the old id>"`:
the host never uses a device under the old id, but when the board is not found
under the new one and one answering to the old one is plugged in, it reports an
error that this board has old firmware and must be rebuilt and flashed for this
device, instead of only "not found" (on a `path=` link the host sends Identify to
find that out, and nothing else). A device node may also
have a `firmware { }` child with the options of its image (`watchdog`,
`tick-in-ram`, `step-output`, `status-pin`, `spare-pins`, `unused-motors`,
`fan-pwm`; all optional): see [Building firmware](02-building-firmware.md). Not run
on hardware.

### Kinematics and steppers

```kdl
kinematics "cartesian" {
    max-velocity 200
    max-accel 2000
    x "stepper-x"     // stepper names: unique in the config, so not "x" (the axis)
    y "stepper-y"
    z "stepper-z"
    e "extruder"
}

stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
    run-current 0.58
    max-current 0.8
    invert-direction #false
}
```

Stepper names are free. `kinematics` maps **roles** to steppers: cartesian
has `x`, `y`, `z`; CoreXY has `a`, `b`, `z`; `e` is the extruder. A role can
take several steppers (`z "z-left" "z-right"`). Every stepper must be mapped
exactly once.

`rotation-distance` is millimetres of travel per motor rotation.
`run-current` is the RMS current for a TMC2209 and is required for one;
`max-current` is the motor's rating and bounds it. On a board with driver
sockets the stepper also says which module is fitted: `driver "tmc2209"
sense-ohm=0.11`.

For CoreXY the sign convention is `a = x + y`, `b = x - y` in belt travel.

### The extruder

```kdl
extruder {
    max-velocity 50
    max-accel 3000
    max-extrude-only-velocity 40
    instantaneous-velocity 1
    filament-diameter 1.75
    nozzle-diameter 0.4
}
```

Limits for filament motion. A real machine refuses to extrude while the
hotend is below `min-extrude-temp` (170 °C by default);
`allow-cold-extrusion #true` turns that off and is meant for an unloaded
extruder.

**Pressure advance** (simulator only so far) is off unless you set it:

```kdl
extruder {
    pressure-advance 0.04               // seconds; 0 = off
    pressure-advance-smooth-time 0.04   // seconds; the default
}
```

The extruder then runs ahead of the planned filament position by
`pressure-advance` times the filament speed, which evens out the line
where the toolhead speeds up and slows down. Typical values are 0.02 to
0.08 for a direct drive and 0.3 to 1 for a bowden tube; the right one comes
from a calibration print. Retractions are not advanced. The extruder's
limits always hold: while advance is on, moves leave room for it, so
printing moves and retractions run a little below `max-velocity` and
`max-extrude-only-velocity` (for example 41 of 50 and 35 of 40 mm/s at
0.05 on the Ender example) and thick lines accelerate more slowly; the
advance itself is never cut short. Change it while printing with `SET_PRESSURE_ADVANCE ADVANCE=0.05`
or `M900 K0.05` (chapter 7).

### Axes, endstops and homing

```kdl
axis "x" {
    position-min 0
    position-max 235
    endstop "main:X-STOP" trigger="high"
    homing {
        direction "min"
        speed 50
        second-speed 5
        retract 5
    }
}
```

Endstops belong to the axis, not to a motor. Three kinds:

| form | homes against |
|---|---|
| `endstop "main:X-STOP" trigger="high" [pull="up"]` | a switch or probe on any free input pin the board breaks out (a board `input`, a header pin such as `main:EXP1.8`, or a raw pin `main:@PC14`) |
| `endstop stall="stepper-x" threshold=80` | sensorless: the named stepper's TMC2209 stall output |
| `endstop eddy-probe="eddy"` | the eddy probe |

`trigger` is the electrical level that means "triggered". **Check it before
the first homing** with the `endstops` command
([Running a print](06-running-a-print.md)): a wrong polarity makes homing
refuse, or drive the axis into its far end.

`homing` gives the direction, the fast speed, the slow second approach, the
retract distance, and for Z an `xy-position` to home at. With an eddy
probe `xy-position` is optional: without it `home z` homes where the
toolhead is and never moves X or Y (X and Y must be homed and the coil,
toolhead plus the probe `offset`, inside the X/Y limits; otherwise it
refuses); give the probe `calibration-xy` then. A bed mesh needs
`xy-position`.
`second-approach #false` uses a single approach.

**Input shaping** (simulator only so far) reduces the ringing a resonance
of the frame leaves after corners. It is off unless you add a shaper to an
axis:

```kdl
axis "x" {
    ...
    input-shaper "mzv" frequency=40 damping=0.1
}
```

The type is `zv` (shortest, needs an accurate frequency), `mzv` (a good
default) or `zvd` (longest, most tolerant, rounds corners most).
`frequency` is the resonance of that axis in Hz, measured on your printer
(for now from the ripple spacing of a test print: speed divided by
spacing); `damping` defaults to 0.1. X and Y only. Change it at run time
with `SET_INPUT_SHAPER AXIS=X TYPE=mzv FREQUENCY=42` (chapter 7). Homing
and probing moves are never shaped. On a CoreXY printer with different
shapers on X and Y, the X and Y speeds are each limited so that a belt
motor never exceeds its step rate; that only matters when `max-velocity`
is set above half of what the belt motors can step.

### Probe, heaters, fans

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {
    speed-khz 400            // the default; 100 for a coil board without pull-ups
    internal-pull-ups #false // the default; #true turns on the MCU's weak pull-ups
}

eddy-probe "eddy" bus="probe" {
    chip "ldc1612" address=0x2a channel=0
    reference-clock "external" hz=12_000_000
    drive-current 15
    sample-rate 250
    offset x=0 y=0
    home-trigger-height 2
    calibrate { height 5; step 0.1; speed 2; max-descent 20; }
}

heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 275
    max-target 260
    min-extrude-temp 170
    control "bang-bang" { hysteresis 2; }
}
fan "part" output="main:FAN0"
fan "hotend-fan" output="main:FAN1" {
    heater "hotend"
    on-above 50
}
```

* A board that carries its own probe (the BTT Eddy USB) declares it in its
  board file; name it with `from=` instead of the pins:
  `eddy-probe "eddy" from="eddy-usb:LDC" { offset x=0 y=20; ... }`
  (device `eddy-usb`: names are unique within a config). The board
  gives `chip` and `reference-clock` (any you write replaces the board's)
  and its bus with its clock and pull-ups; to change those, write
  `i2c-bus "ldc" from="eddy-usb:LDC-I2C" { speed-khz 100; }` (each child you write
  replaces the board's). `from=` cannot be combined with `bus=`.
  Simulator only so far.
* The bus clock and pull-ups are set by the device when the probe is
  configured: changing them needs no new firmware. The old spellings on
  the probe (`sensor=`, `scl=`/`sda=`, `i2c-khz`, `i2c-internal-pull-ups`)
  are refused with the new form.
* The probe's I2C pins must be the ones the firmware was built for
  (`KISEKI_EDDY_PROBE`, [Building firmware](02-building-firmware.md)); the device
  refuses another bus.
* `max-temp` is the hard limit at which the *device* shuts the heater down.
  `max-target` is the highest target the host accepts and must be strictly
  below it.
* `sensor-type` is a built-in part name, or `"beta"`, `"steinhart-hart"` or
  `"points"` with parameters. A beta-only model is only accurate near its
  reference temperatures; the loader warns about it.
* `control` is `"bang-bang"` or `"model"`. The model controller needs
  parameters from a calibration run.
* A fan with a `heater` link runs whenever that heater is above `on-above`.
  The device enforces this on its own, whatever the host does.
* A fan with `with-motors` runs while the stepper drivers are enabled, for
  an electronics-bay fan: `fan "controller" output="main:FAN2" {
  with-motors { duty 1.0; idle-duty 0; off-delay 30; } }`. All four
  settings are optional (`steppers "stepper-x" "stepper-y"` limits it to some steppers;
  default every stepper). It runs whenever the motors hold, also outside a
  print, keeps running for `off-delay` seconds after they are released,
  and cannot be set with M106. It follows the drivers themselves: if the
  host program is restarted while the drivers still hold, the fan is on
  from the start. If the host program dies the fan keeps its last state
  (the device releases the drivers after `host-loss-timeout`, 5 s unless
  you set another). Simulator only so far.
* A `temperature-sensor "bay" sensor="main:T2" { sensor-type "ntc-100k-3950" }`
  reads a thermistor input that has no heater (chamber, electronics bay).
  It is shown, and a fan can be told to keep it cool:
  `fan "bay-fan" output="main:FAN1" { cool "bay" { target 45; min-temp 35;
  min-duty 0.3; } }` is off below 35 °C, runs at 30 % at 35 °C and
  reaches 100 % at 45 °C. If the fan cannot hold the target the
  temperature simply stays higher: that never stops a print. A failed
  sensor gives a warning and the fan at full speed (a sensor on another
  board gets 2 s to report first, and a reading that stops updating for 1 s
  counts as failed). `max-duty` is a hard cap: with it below 1 the board
  does not force the fan to full speed when the host is gone, and the
  temperature may settle above the target. Only if you add
  `max-temp` to the `cool` block does a reading above it stop the
  machine. Such a fan cannot be set with M106. Simulator only so far; the
  chip's own temperature sensor cannot be used yet.
* `led "case" output="main:FAN3" { default 0 }` is a single-colour LED or
  LED strip wired to one of the board's fan outputs (it needs an output of
  its own). `default` is its brightness when the host connects. Switch it
  with `SET_LED BRIGHTNESS=1` (0 to 1; add `LED=case` when there are
  several). It keeps its state through faults and when the host exits.
  The board's own status LED belongs to the firmware and cannot be used.
  `max-power 0` (here and on `fan` and `heater`) is an error, not a way to
  disable the node: remove the node. A board supplies four switched
  outputs per device; fans and LEDs on a fifth or sixth (the Octopus's
  FAN4 and FAN5) are refused when the config loads.
  Simulator only so far.
* `neopixel "strip" output="main:Neopixel1" { count 10; color-order "GRB"; max-brightness 0.5; default 0 0 0.2; }`
  is an addressable LED strip (WS2812B or SK6812) on the board's neopixel
  header. `count` (required) is the number of LEDs; `color-order` is
  `GRB` (default, most WS2812B and SK6812 strips), `RGB`, `GRBW` or
  `RGBW` (SK6812RGBW); `max-brightness` (default 1) scales every colour
  and so the current the strip draws: check the strip's current at full
  white against your 5 V supply; `default` is the colour (red green blue
  and, for RGBW, white, each 0 to 1) when the host connects. Set it with
  `SET_LED RED=1 GREEN=0.5` (all LEDs; add `LED=strip` when there are several neopixels), `INDEX=3` (one LED,
  counted from 1) or `RANGE=1-4`. The firmware holds up to 85 RGB or 64
  RGBW LEDs (checked when the machine starts). It keeps its colours
  through faults and when the host exits. Supported on the SKR Mini E3
  V3.0 by default; the EBB36 needs a firmware built with
  a `neopixel` node on that device (`cargo build-fw <printer.kdl> --device NAME` then builds the driver; see Building firmware); not yet on the
  Octopus (H723). Simulator only so far.
* The G-code layer finds the tool heater as the one named `hotend` and the
  bed as the one named `bed`; the part fan is the fan named `part`.
* How a fan output is switched is the board's and the firmware's business,
  not the printer config's: a fan output whose board file names a timer
  channel runs on hardware PWM (fine duty steps; frequency from the board
  file's `pwm-hz`, default 100 Hz), every other on the device's software
  PWM (100 Hz, 50 duty steps, 12.5 in a timed-step image). Today: SKR Mini
  E3 V3.0 FAN0 to FAN2 hardware (FAN0 and FAN1 share one frequency); EBB36 both fans software;
  Octopus H723 FAN0 to FAN3 hardware. To put the part fan on a hardware
  channel, wire it to such an output. Not yet verified on hardware
  (test 174). Heaters are always software PWM.

### Z tilt, probing and bed mesh

```kdl
probing {
    speed 100
    lift 2.5
    samples 2
    sample-tolerance 0.01
}
bed-mesh {
    min 20 20
    max 215 215
    count 5 5
    max-range 1
    fade-start 1
    fade-end 10
}
```

`probing` holds what every probing procedure shares. `bed-mesh` defines the
grid and the fade. `z-tilt` (see `configs/printers/trident-octopus-ebb36.kdl`) lists
each Z motor's pivot position and the probe points.

## Layering

A config may start with `include "common.kdl"` lines and then `remove` or
replace nodes the includes defined, so a machine variant can be a small file
on top of a shared one. Details: `docs/config.md`.

## Validation errors

The loader is strict: unknown nodes and properties are errors, so typos are
caught. Every message carries file, line and column, and where it can, a
suggestion. Examples produced by breaking the example file:

```text
bad.kdl:43:5: error: unknown node `rotation-distanc` in `stepper`
  help: did you mean `rotation-distance`? `stepper` children are: rotation-distance, full-steps-per-rotation, ...

bad.kdl:49:13: error: board `btt-skr-mini-e3-v3.0` has no stepper `YY`
  help: did you mean `Y`? steppers on this board: X, Y, Z, E

bad.kdl:37:7: error: kinematics role `y`: no stepper named `yy`
  help: did you mean `y`? steppers: x, y, z, extruder

bad.kdl:88:13: error: endstop `main:HE0`: `HE0` is a heater, not an input
  help: usable inputs on board `btt-skr-mini-e3-v3.0`: X-STOP, Y-STOP, Z-STOP, ...

bad.kdl:195:1: error: heater `hotend`: max-target 290 must be strictly below max-temp 275
  help: max-temp is the hard limit where the device shuts down; try `max-target 265`

bad.kdl:20:15: error: board `btt-skr-mini-e3-v3` not found; directories searched, in order: /home/me/printer, /home/me/printer/boards (does not exist), /home/me/boards (does not exist)
  help: did you mean `btt-skr-mini-e3-v3.0`? add a directory with `--board-dir DIR`
```

Warnings do not stop the load. The example prints one:

```text
configs/printers/ender3-skr-mini.kdl:195:1: warning: heater `hotend`: a beta-only sensor model is exact only near its reference temperatures; expect several °C error at 275 °C
  help: prefer a datasheet table type or `sensor-type "points"` with three measured points
```

Some things can only be checked against the device, at bring-up: the device
id, the device build hash (the firmware was built from this board file for
this link with the firmware options this config asks for), that every motor and input the config uses exists, and that each
driver answers.

## Board files in brief

A board file, `configs/boards/<id>.board.kdl`, describes one board once, for
everyone: the MCU, flash size and bootloader, the links, each stepper's
pins and driver, heaters, fans, thermistors with their pull-up values,
inputs with their pull resistors, headers and jumpers. The board id is the
file name.

```kdl
stepper "X" connector="XM" {
    step "PB13"; dir "PB12"; enable "PB14" active-low=#true
    driver "tmc2209" {
        uart-bus "TMC" address=0
        sense-ohm 0.11
        diag "PC0" jumper="X-DIAG"
    }
}
heater "HE0" pin="PC8" connector="E0" active-low=#false
thermistor "TH0" pin="PA0" pullup-ohm=4700
```

The same file is used by the firmware build and by the host. `kiseki-cli
board check <file>` validates one and prints its resources and hashes. A
board file can be derived from another with `based-on`, which is how a
board mod or a variant with a different chip is described.

Board files in the repository: `btt-skr-mini-e3-v3.0`, `btt-ebb36-v1.2`,
`btt-eddy-usb` (RP2040, a probe-only device), `btt-octopus-v1.1` with its
`-h723`, `-f407`, `-f429` and `-f446` variants (the F4 variants have no
firmware support yet). Simulator-only boards are in `configs/sim/`.

## Not yet

Config overlays written by the host, conditionals, macros, and configuring
through an API are design only (`docs/config.md`).
