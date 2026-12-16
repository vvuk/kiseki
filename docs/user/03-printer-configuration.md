# 3. Printer configuration

A printer is described by one [KDL](https://kdl.dev) file. The file names
the printer's devices, says which board each one is, and describes the
steppers, axes, heaters and everything else using the names printed on
those boards.

This chapter walks through an example. The complete reference is
[`docs/config.md`](../config.md).

## Checking a config

```sh
ks-printer check --config configs/printers/ender3-skr-mini-test-fixture.kdl
```

```text
printer configs/printers/ender3-skr-mini-test-fixture.kdl: Cartesian kinematics, max velocity 200 mm/s, max accel 2000 mm/s^2
  device main: board btt-skr-mini-e3-v3.0 (hash fbf2727d8f331277), link usb (USB device `replace-with-your-id`), host-loss timeout 5 s, image build hash 015c094438d244a6
    board file: configs/printers/../boards/btt-skr-mini-e3-v3.0.board.kdl
  stepper stepper-x (x): main:X (motor 0), 80.000 usteps/mm, TMC2209 0.58 A
  axis X: 0..235 mm, max 200 mm/s, 2000 mm/s^2, endstop main:X-STOP (input 0) trigger high pull none (board default), homes Min at 0 (50 mm/s then 5 mm/s, retract 5 mm)
  heater hotend: main:HE0 (heater 1), sensor main:TH0 (ADC 0) ntc-100k-3950 on 4700 Ω pull-up, 0..275 °C, bang-bang ±2 °C, 0.41 °C/code at max-temp
  ...
```

`check` loads the file, validates it against the board files and prints a
summary. It opens no device. The exit code is 0 if the config loads and 1
if it has errors.

### Validation errors

Unknown nodes and properties are errors. Every message gives the file,
line and column, and a suggestion where one is possible:

```text
bad.kdl:43:5: error: unknown node `rotation-distanc` in `stepper`
  help: did you mean `rotation-distance`? `stepper` children are: rotation-distance, full-steps-per-rotation, ...
bad.kdl:88:13: error: endstop `main:HE0`: `HE0` is a heater, not an input
  help: usable inputs on board `btt-skr-mini-e3-v3.0`: X-STOP, Y-STOP, Z-STOP, ...
bad.kdl:195:1: error: heater `hotend`: max-target 290 must be strictly below max-temp 275
```

Warnings do not stop the load. A few things can be checked only when the
printer is brought up: the device id, the firmware's build hash, that
every motor and input exists, and that each driver answers.

## The example configs

| file | machine |
|---|---|
| `configs/printers/ender3-skr-mini-test-fixture.kdl` | An example for the simulator, not a real printer: Ender 3 style, SKR Mini E3 V3.0, an eddy probe wired to the SKR. |
| `configs/printers/ender3-skr-mini-eddy.kdl` | A real Ender 3: SKR Mini E3 V3.0 plus a BTT Eddy USB as a second device that homes Z. |
| `configs/printers/trident-manta-ebb36.kdl` | A real Voron Trident: Manta M8P V2.0 on USB, three Z motors, an EBB36 toolhead on CAN with the Z probe, sensorless X and Y. |
| `configs/printers/sovol-zero.kdl` | A real Sovol Zero: its H750 main board on USB as the host's CAN interface, the F103 toolhead on CAN with the hotend, the X endstop, the LIS2DW12 and the LDC1612 eddy probe (Z homes on it). Not a printing config yet: the extruder (its TMC2209 on the toolhead's PA12 line) and the eddy probe have not run on hardware, and the probe is not calibrated. |
| `configs/sim/trident-manta-extras.kdl` | The Trident plus simulator-only fans, sensors and a case light. |
| `configs/sim/trident-eddy.kdl` | The Trident with an eddy probe on the EBB36's I2C header as the Z endstop instead of its switch probe: Z tilt with the eddy probe on the simulator (a test fixture, not a hardware config). |
| `configs/sim/corexy-4z-ebb36.kdl` | Simulator only: CoreXY, four Z motors, EBB36 toolhead. |
| `configs/sim/sovol-zero-sim.kdl` | Simulator only: a fast CoreXY (1200 mm/s). |

Values that you must check on the real machine are marked `VERIFY` in
these files.

`configs/machines/` holds three configs of individual printers,
`deadender.kdl` (an Ender 3), `bigfoot.kdl` (a Trident) and
`crankyfrank.kdl` (a Sovol Zero). Each one
`include`s the matching config above and gives only the values that
belong to that one machine: device ids, probe offsets, the Z homing
position. A node given in the including file merges into the included node
of the same type and name, so it needs only the values that change:

```kdl
include "../printers/trident-manta-ebb36.kdl"
axis "z" {
    homing { position -0.2; }
}
```

Keep your own printer the same way: include an example, give only the
values you tune, and calibrate there. Calibration results are saved
beside the top file in its saved data (`deadender.saved-data.kdl`),
loaded after it and its includes; see [the config reference](../config.md)
"Saved data".

With a [release package](01-getting-started.md#installing-from-a-release-package)
installed, your printer's file is `~/.config/kiseki/printer.kdl` (the
file every program reads when given no `--config`; the installer
creates it empty). The programs of the package also look for included
files in the package's `configs/` and for boards in its
`configs/boards/`, so the file names a shipped config by its path there:

```kdl
format-version 1
include "printers/sovol-zero.kdl"
device "main" { link "usb" id="my-board-id"; }
```

Your file stays outside the package, so an upgrade never touches it. Until
it configures a printer, `ks-printer check` says "no printer is
configured yet".

## A worked example

The sections below go through
`configs/printers/ender3-skr-mini-test-fixture.kdl`, shortened. Units are
mm, mm/s, mm/s² and amperes unless a name says otherwise.

### Devices and links

```kdl
format-version 1

device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="replace-with-your-id"
    jumper "X-DIAG" off
}
```

`device` gives a device a name (`main`) and says which board it is. The
rest of the file refers to things on that board as `main:<name>`.

`link` says how the host reaches the device:

| link | meaning |
|---|---|
| `link "usb" id="<device id>"` | USB, found by its device id |
| `link "usb" path="/dev/serial/by-id/..."` | a serial port, by path |
| `link "can" interface="can0" id="<device id>"` | CAN (Linux SocketCAN), found by discovery |
| `link "usb" sim=#true` | a simulated device |

The device id is your choice. It is built into the firmware for this
device (see [Building firmware](04-building-firmware.md)), and
`ks-device devices` lists the ids of connected boards. If you change
an id, add `previous-id="<old id>"`. The host can then tell you that the
board needs new firmware, instead of reporting it as not found.

`jumper` states the position of a jumper that the board file declares.
Here it says that the X endstop input is not connected to the driver's
stall output.

Other device settings:

| setting | meaning |
|---|---|
| `host-loss-timeout` | Seconds without the host before the device stops and releases its motors. Default 5; `"off"` disables it. See [Safety and limits](02-safety-and-limits.md#host-loss). |
| `max-clock-uncertainty-us` | Homing and moves are refused with "try again" while the host's estimate of this board's clock is less certain than this. Default 350. |
| `heat-without-watchdog #true` | Allows heating with a firmware image built without the watchdog. |
| `firmware { }` | Options of the firmware image. See [Building firmware](04-building-firmware.md). |
| `bootloader`, `flash-kib`, `merge-tolerance` | See [`docs/config.md`](../config.md). |

Several identical boards, such as the toolheads of a toolchanger, can
share one firmware image. See
[Identical boards with one image](05-flashing.md#identical-boards-with-one-image-toolchangers).

### Kinematics and steppers

```kdl
kinematics "cartesian" {
    max-velocity 200
    max-accel 2000
    x "stepper-x"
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

`kinematics` assigns steppers to roles. Cartesian has `x`, `y` and `z`.
CoreXY has `a`, `b` and `z`, where `a = x + y` and `b = x - y`. `e` is the
extruder. A role can take several steppers (`z "z-left" "z-right"`), and
every stepper must be assigned exactly once.

A role with several steppers is a **motor group**: its motors always get
the same steps, so a device whose step output supports it (only
`precise-ring`) sends them one step stream: `cargo fw` builds the group
into that device's image. `ks-printer check` says when a group is not
used by its device's step output, with the rates either way. A group's steppers must be on one device and have the same
microsteps per mm (full steps x microsteps / rotation distance); they may
differ in `invert-direction`, driver and current. Otherwise the config is
refused, whatever the step output. To run the motors as independent
motors instead (and lift those rules), write `group=#false` on the role:
`z "z-left" "z-right" group=#false`. This holds for every role, `e`
too (two extruder motors with different gearing need `group=#false`).
On every other step output a group
runs as independent motors anyway; nothing changes there.

In a `stepper`:

* `rotation-distance` is the travel in mm for one turn of the motor.
* `run-current` is the TMC2209's RMS current. It may not exceed
  `max-current`.
* On a board with driver sockets, also name the module:
  `driver "tmc2209" sense-ohm=0.11`.

### The extruder

```kdl
extruder {
    max-velocity 50
    max-accel 3000
    max-extrude-only-velocity 40
    instantaneous-velocity 1
    filament-diameter 1.75
    nozzle-diameter 0.4
    pressure-advance 0.04               // seconds; 0 or absent = off
    pressure-advance-smooth-time 0.04
    retraction {                        // firmware retraction: G10 / G11
        length 0.8                      // mm, required
        speed 35                        // mm/s, required
        // unretract-speed 35           // mm/s, default: speed
        // unretract-extra-length 0     // mm, default 0
        // z-hop 0.4                    // mm, default 0 (no hop)
    }
}
```

**Cold extrusion.** Extrusion is refused while the hotend is below its
`min-extrude-temp` (170 °C by default). It is also refused once the
hotend's target has been turned down below that minimum (`M104 S0`,
`TURN_OFF_HEATERS`, or a fault followed by `M999`), even while the
nozzle is still hot: set a target again (`M109 S<temp>`) to extrude.
Retracting still works. If the target is turned down by a line already
queued ahead of an extruding move, that move cannot be refused in
advance; it stops the machine with a fault when it is about to run.
`allow-cold-extrusion #true` turns the check off, for running an extruder
with no filament loaded.

**Pressure advance** moves the extruder ahead by `pressure-advance` times
the filament speed. Typical values are 0.02 to 0.08 for direct drive and
0.3 to 1 for a bowden tube. While it is on, moves run slightly below the
extruder's limits to leave room for it. Change it at run time with
`SET_PRESSURE_ADVANCE` or `M900`.

**Firmware retraction.** The `retraction` block defines what `G10` and
`G11` do. `G10` pulls back `length` mm at `speed`, then raises Z by
`z-hop`. `G11` lowers Z and pushes back `length` plus
`unretract-extra-length` at `unretract-speed`. Limits: both speeds may be
at most `max-extrude-only-velocity`, `length` at most 50 mm, and
`unretract-extra-length` and `z-hop` at most 10 mm. The values cannot be
changed with G-code (there is no `M207`).

Without the block, `G10` and `G11` stop the job with an error. Either add
the block or turn firmware retraction off in the slicer.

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
    input-shaper "mzv" frequency=40 damping=0.1   // optional
}
```

An axis homes against one of three kinds of endstop:

| endstop | homes against |
|---|---|
| `endstop "main:X-STOP" trigger="high" [pull="up"]` | A switch on any free input: a named board input, a header pin (`main:EXP1.8`) or a raw pin (`main:@PC14`). |
| `endstop stall="stepper-x" threshold=80 [current=0.4]` | The stall output of the stepper's TMC2209 (sensorless homing). |
| `endstop eddy-probe="eddy"` | The eddy probe. |

`trigger` is the input level that means "triggered". **Check it before the
first homing**: the `endstops` command shows `open` for a released switch
and `TRIGGERED` for a pressed one. A wrong polarity drives the axis into
its end.

`homing` also accepts `second-approach #false` and, for Z, `xy-position`,
the point the toolhead moves to before Z homes. With an eddy probe and no
`xy-position`, Z homes wherever the toolhead is, so the coil must already
be over the bed. A bed mesh requires `xy-position`.

`input-shaper` applies to X and Y. The types are `zv`, `mzv` (a good
default) and `zvd`. `frequency` is the axis's resonance in Hz, and
`damping` defaults to 0.1. Homing and probing moves are never shaped.

To find the frequency, print the
[ringing tower](09-macros.md#ringing-tower): `RINGING_RESULT` prints this
line for you. The tower has not been printed on hardware yet. With an
accelerometer, [measuring resonances](06-running-kiseki.md#measuring-resonances)
is meant to replace the tower (simulator only so far).

Change the shaper at run time with `SET_INPUT_SHAPER`. A change made
inside a print job ends with the job.

### Sensorless homing

The stall `threshold` depends on the motor current, so tune it at the
current you home with.

`current=` on the endstop lowers the current of every motor of the axis
(both belt motors on CoreXY) while homing, which also softens the knock at
the end. It may not exceed the motors' `run-current`. However homing ends,
`run-current` is restored. If the restore fails the machine faults; after
`recover` it then needs a `reload` before the motors can be enabled.

Z can also homes sensorlessly like X and Y, in either `driver-mode` and with or
without `current=`: the current and the chopper change with the motors
kept on. Only if a driver write fails part way is that motor switched off
at once, and the machine faults, so a Z axis without a brake can drop in
that rare case, as after any fault.

**Finding a threshold.** `STALLGUARD_TUNE AXIS=X` moves the axis at the
homing speed and current, reads the driver's StallGuard value during the
move, and prints the lowest, highest and mean reading with a suggested
`threshold` (a quarter of the lowest reading). Home a few times at that
value and adjust. The axis is unhomed afterwards.

`DISTANCE=` gives the move as a signed distance in mm. On a homed axis it
is optional, and the default is half the axis length, away from the homing
end.

On an unhomed axis `DISTANCE` is required. Kiseki does not know where the
carriage is, and only the configured `threshold` stops the move at an end.
If you lowered the threshold to get readings, the move can run into the
end, the motor grinds there, and the readings are not valid. So position
the carriage by hand and pass a short `DISTANCE` that is well inside the
free travel.

The command works for soldered drivers and for driver modules in sockets
(Octopus, Manta). Every motor of the axis must be on the same board as the
DIAG input. On CoreXY, `AXIS=X` and `AXIS=Y` each read their own `stall=`
stepper while both belt motors turn.

### Eddy probe

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {
    speed-khz 400            // default; 100 for a coil board without pull-ups
    internal-pull-ups #false // default; #true turns on the MCU's weak pull-ups
}

eddy-probe "eddy" bus="probe" {
    chip "ldc1612" address=0x2a channel=0
    reference-clock "external" hz=12_000_000
    drive-current 15
    sample-rate 250
    offset x=0 y=0
    home-trigger-height 2
    calibrate { height 5; step 0.1; speed 2; }
}
```

The probe's I2C pins must be the ones the firmware was built with; the
device refuses any other bus. The bus speed and pull-ups are applied at
run time and need no new firmware.

### Heaters

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 275
    max-target 260
    min-extrude-temp 170
    control "bang-bang" { hysteresis 2; }
}
```

* `max-temp` is the temperature at which the device shuts the heater
  down. `max-target` is the highest target that is accepted, and must be
  below `max-temp`.
* `sensor-type` is a built-in part name, or `"beta"`, `"steinhart-hart"`
  or `"points"` with parameters. A beta-only model gives a warning.
  `"points"` takes three measured points (temperature, resistance) of a
  sensor whose resistance falls with temperature (an NTC thermistor) or
  rises with it (an RTD-like sensor, as on the Sovol Zero's hotend).
  Above the highest point the readings are extrapolated: a `max-temp`
  above it gives a warning; check the readings up there against a
  reference thermometer.
* `control` is `"bang-bang"` or `"model"`. The parameters of the model
  come from `ks heater calibrate`.
* G-code expects fixed names: the tool heater is `hotend`, the bed is
  `bed`, and the part-cooling fan is `part`.

**A bed that heats weakly near its maximum.** While a heater is on at
full power, the host's "not heating" rule wants it to rise at least
`heating-rise` within `heating-window` (a bed: 2 °C per 60 s), and the
device's own rule at least `device-rise` within `device-window` (a bed:
2 °C per 90 s). Close to the most it can reach at full power a healthy
bed rises slower than that. An Ender-like bed held at 100-110 °C, more
so with the part fan on, can therefore fault with "not heating" (or the
device's `HeatingStalled`) although nothing is wrong. If that happens,
either keep `max-target` well below what the bed reaches at full power,
or ask for less rise per window:

```kdl
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "ntc-100k-3950"
    max-temp 120
    max-target 110
    control "bang-bang" { hysteresis 1; }
    runaway {
        heating-rise 1        // °C ...
        heating-window 60     // ... per 60 s: 1 °C/min instead of 2
        device-rise 1.5       // °C ...
        device-window 120     // ... per 120 s (the device's longest window)
    }
}
```

The config check refuses a pair that is too strict for a bed (at least
30 s per °C, and at least 30 s + 15 s per °C) and its help gives values
that load; `heating-rise` and `device-rise` are at least 0.5 °C,
`device-window` at most 120 s. The price of a slower rule is a later
fault when a bed's thermistor has come loose: a heater at full power
whose reading does not follow it is caught after a longer time. Keep the
device's rule the more lenient of the two (it is the backstop), and
relax only the bed that needs it. The full table of `runaway` keys and
their bounds is in the reference (`docs/config.md`, "Heaters").

### Fans, sensors and LEDs

```kdl
fan "part" output="main:FAN0"
fan "hotend-fan" output="main:FAN1" {
    heater "hotend"
    on-above 50
}
```

| node | what it is |
|---|---|
| `fan "f" output=...` | A fan set by `M106`. |
| `fan "f" output=... { heater "hotend"; on-above 50 }` | On while the heater is above 50 °C. The device enforces this by itself. Add `on-duty 0.6` to hold it at 60 % instead of full (a fraction of `max-power`, above 0 up to 1, default 1); a higher M106 still wins. |
| `fan "f" output=... { max-power 0.8 }` | The most the fan is ever driven at, on every path, the heater link included; the device enforces it too. Every fan duty you set or see (M106, `SET_FAN`, the web pages) is a fraction of it: 100 % is `max-power`. |
| `fan "f" output=... { with-motors { duty 1.0; idle-duty 0; off-delay 30 } }` | On while the stepper drivers are enabled (optionally only `steppers "..."`). |
| `fan "f" output=... { cool "bay" { target 45; min-temp 35; min-duty 0.3 } }` | Keeps a sensor below a target: off below `min-temp`, full speed at `target`. |
| `temperature-sensor "bay" sensor="main:T2" { sensor-type "..." }` | A thermistor without a heater. |
| `led "case" output="main:FAN3" { default 0 }` | A single-colour LED on a PWM output, set with `SET_LED BRIGHTNESS=`. |
| `neopixel "strip" output="main:Neopixel1" { count 10; color-order "GRB"; max-brightness 0.5; default 0 0 0.2 }` | A WS2812B or SK6812 chain, set with `SET_LED RED= GREEN= BLUE=`. Orders: `GRB`, `RGB`, `GRBW`, `RGBW`. Up to 85 RGB or 64 RGBW pixels. Not available on the H723 boards. |

Fans and LEDs together can use at most four PWM outputs per device. An
output runs on hardware PWM if the board file gives it a timer channel
(SKR Mini FAN0 to FAN2, Octopus H723 FAN0 to FAN3), and otherwise on 100 Hz
software PWM. Heaters always use software PWM.

### Z tilt, probing and bed mesh

```kdl
probing { speed 100; lift 5; samples 2; sample-tolerance 0.01; }
bed-mesh { min 20 20; max 215 215; count 5 5; max-range 1; fade-start 1; fade-end 10; }
```

`probing` holds the settings every probing procedure shares. The height
the probe travels at depends on the probe that is the Z endstop: `lift`
for a switch probe (the Z it travels at and starts each descent from,
default 5), `scan-height` for the eddy probe (the coil's height above the
bed for travel and for the readings, nothing descends; default 3). Use the
one for your probe: the other, or both, is a config error. With the eddy
probe and the default `calibrate { height 5 }`, `scan-height` must lie in
1.5..4 (the readings must stay inside the calibration). Each procedure
checks the range for its own reach: the bed mesh and Z tilt when the
config loads and again when they run, `probe-at` only when it runs,
before moving. The example above is for a switch probe; with
the eddy probe write `scan-height 2.5` instead of `lift 5`. `bed-mesh`
defines the grid and the fade heights. `z-tilt` lists the pivot of each Z
motor and the probe points; `trident-manta-ebb36.kdl` has an example.

With the eddy probe, `probing` also sets the **travel guard** (see
[chapter 6](06-running-kiseki.md) and the
[config reference](../config.md#probing)): `guard-slope` (percent,
default 2.5) is the bed slope it must cover, `guard-height` (mm) the
closest the bed under the coil may come before a travel stops; per move
the larger of the two counts. The defaults need no line in the config.
If a slope cannot be covered at your `scan-height`, the config is
refused and the message says which `scan-height` would cover it (the
Ender 3 with the Eddy USB: 2.5 % fits `scan-height 2.5`, 3 % needs
2.65). `guard-height "off"` turns the guard off and leaves the nozzle
unprotected against a bed that is out; use it only if clips, screws or
magnets under the sheet stop the moves falsely.

Z tilt works with a switch probe or with the eddy probe as the Z endstop
(see `configs/sim/trident-eddy.kdl`). With the eddy probe the points are
read without touching the bed, at `probing { scan-height }`, and the coil
measures at point + the probe's `offset`. Z must home at an
`xy-position` (where the coil goes), and the config checks that every
reading of a bed tilted by up to `max-correction` stays inside the
calibration (`scan-height` plus or minus a depth worked out from the pivots must
stay within 0.5 mm .. `calibrate { height }`). If it refuses, the message
gives the `scan-height` range that fits. With the travel guard on (the
default) a racked bed meeting the probe during a travel is a guard stop,
not a crash, so `scan-height` need not clear the racking, as long as
`guard-slope` covers the slope that racking gives the bed (`max-skew`, or
`max-total-correction` if larger, divided by the narrowest width of the
pivots: 0.56 % for the simulated
Trident, 1.13 % with the real Trident's `max-skew 4`, both inside the
default 2.5 %). If it does not cover it, or with `guard-height "off"`,
`scan-height` must also be at least `max-skew` + 1 mm, and the message
says which `guard-slope` or `max-skew` would avoid that
([config reference](../config.md#z-tilt)). One move is not watched by the
guard: while Z tilt turns its Z motors (all together, in one move) the toolhead waits at
`scan-height` over a probe point, and each correction leaves the bed level
at its height over the middle of the pivots. With the Z homing
`xy-position` far from the middle of the pivots that can be well above the
bed at the homing point, so the config also checks that `scan-height`
clears it by 1 mm (with the guard on or off), and says which
`scan-height`, `max-correction`, homing position or probe point would
fit. The real
Trident's limits (`max-correction 2`, `max-total-correction 4`, `max-skew
4`) fit a 5 mm calibration at `scan-height 3` with the guard on (the
correction move needs at least 2.4); with it off they need `scan-height 5`
and a calibration to about 6.4 mm (7 mm without a `bed-mesh`).

A bed needing more than `max-correction` at a screw is levelled in
coarse steps as long as its whole need stays within `max-total-correction`
and `max-skew` (with three pivots that is at most two thirds of
`max-skew` at one screw); `coarse #false` in `z-tilt` turns that off. The
steps park the nozzle over the middle of the pivots, which must lie
inside the X/Y limits (otherwise coarse steps are off and the config's
description says why). If your limits allow a bed that one probing pass
cannot read, the description says so too; such a bed is refused when you
run it. See [chapter 6](06-running-kiseki.md#z-tilt-and-bed-mesh).

With the eddy probe, measure each Z stepper's `pivot` X/Y to within a few
mm (move the coil over each screw and read the position). After the
corrections Z tilt re-homes from a bed shift it predicts from the pivots;
pivots 10 mm off cost about 0.1 mm (0.2 mm with the Trident's limits) of
the 0.5 mm safety margin above the bed if the coil fails at that moment
(more at a homing point outside the pivot triangle). A bed that flexes
instead of tilting rigidly is not covered.

### Live G-code offset

```kdl
gcode-offset { max-change 0.5; }
```

`max-change` is the largest change, in mm, that one `SET_GCODE_OFFSET` or
`ks offset` may make to one axis. The default is 0.5 mm.

### Excluding an object

```kdl
exclude-object { retraction-correction #true; }
```

When a print skips an
[excluded object](08-supported-gcode.md#object-labels-and-excluding-an-object),
Kiseki replays the file's retraction around the skipped part, so the
filament ends retracted or not as the file expects. This is the default,
with or without the node.

`#false` turns the replay off for the retraction moves inside the skipped
object's markers. Leave it on unless the replay misbehaves with your
slicer's output. With it off, a missing deretraction under-extrudes the
start of the next object, a missing retraction oozes on the travel, and a
mismatch repeated on every layer can move the filament a little further
each time until the print fails.

## A second device: the BTT Eddy USB

The Eddy USB is an RP2040 board with an LDC1612 sensor and a coil
thermistor, on its own USB cable. It runs Kiseki firmware as a probe-only
device. When Z homes, the host relays the probe's trigger to the
mainboard. From `configs/printers/ender3-skr-mini-eddy.kdl`:

```kdl
device "eddy" board="btt-eddy-usb" {
    link "usb" id="eddy"
    max-clock-uncertainty-us 350
}

axis "z" {
    endstop eddy-probe="probe"
    homing { direction "min"; speed 5; retract 2; xy-position 117.5 117.5; }
    ...
}

i2c-bus "ldc-i2c" from="eddy:LDC-I2C"   // the probe's bus: declared, so the eddy device opens it

eddy-probe "probe" from="eddy:LDC" bus="ldc-i2c" {
    fin-divider 2           // coil near 3.1 MHz, above f_REF / 4 at divider 1
    fref-divider 1          // f_REF 12 MHz
    drive-current 15
    offset x=-40 y=-10
    home-trigger-height 2
    calibration-xy 117.5 117.5
    calibrate { height 5; step 0.1; speed 2; }
}

temperature-sensor "coil" sensor="eddy:TH0" { sensor-type "ntc-100k-3950"; }
```

The board file already declares the probe (`LDC`) and its I2C bus
(`LDC-I2C`). `from="eddy:LDC"` takes the probe's settings, and any child
node you write replaces the board's value. The bus must still be declared
and named with `bus=`: the device opens only a bus the config declares. To
change the bus speed or pull-ups, put them on that same `i2c-bus` node (do
not add a second one):

```kdl
i2c-bus "ldc-i2c" from="eddy:LDC-I2C" { speed-khz 100; internal-pull-ups #true; }
```

**Keep both dividers as shown.** With this board's 12 MHz clock and a coil
near 3.1 MHz, `fin-divider 1` is outside the sensor's limits, and the
config loader does not warn about it. The example file also sets
`sample-rate`, `deglitch` and `far-flags`; copy those too. The background
is in [`docs/eddy-probe.md`](../eddy-probe.md).

Next steps for this device:

* build and flash its firmware with `--device eddy`; see
  [Building firmware](04-building-firmware.md) and
  [Flashing](05-flashing.md#rp2040-rom-bootloader-btt-eddy-usb),
* calibrate the probe; see
  [Calibrating the eddy probe](06-running-kiseki.md#calibrating-the-eddy-probe).

## A mainboard as the CAN adapter

**Not run on hardware yet.** The host side described here is built and
tested on the simulator, and the firmware that makes the mainboard a CAN
adapter is built (STM32H7 boards: the Manta M8P V2.0, the Octopus V1.1
H723, the Sovol Zero main board), but none of it has run on a real board
(hardware tests 316 to 322; the Sovol Zero's 347, 348 and 353). Keep a USB CAN adapter (candleLight) at hand until they pass.

A mainboard on USB whose board file has a CAN link (the BTT Manta M8P
V2.0 or the Sovol Zero main board; STM32H723 and STM32H750 boards only) can carry the toolhead's CAN bus to the host itself.
No separate USB CAN adapter is needed. The board then shows up twice on
USB: once as the Kiseki device, and once as a CAN interface that Linux
names `can0`, the same kind of interface a candleLight gives.

```kdl
device "main" board="btt-manta-m8p-v2.0" {
    link "usb" id="trident-manta"
    bridge "can" interface="can0"
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="trident-ebb36-7572" id-suffix="chip"
}
```

`bridge "can"` names the board's CAN link (the pins and transceiver from
the board file). `interface=` is the host's name for the bridged bus: the
`interface=` of the devices behind it. There is no `bitrate=`: the
operating system sets the bus rate (below). The toolhead's
`link "can" bitrate=` and its firmware must use the same rate.

The rules: the bridging device is on its USB link; its board has the named
CAN link, on pins other than the USB pins; the chip is an STM32H7; one
bridge per interface name. `cargo fw build --device main` builds the
bridge into the image (`can-bridge "can"` in `cargo fw plan`).

What the host does at every start:

1. It opens the bridging device (`main`) first.
2. It waits up to 5 s for `can0` to exist and be up.
3. It checks that `can0` belongs to `main`. It reads the USB device's
   strings in sysfs: manufacturer `Kiseki`, serial = `main`'s id. A
   candleLight or another board named `can0` is refused, and the error
   names what was found.
4. Then CAN discovery runs as with any adapter.

If `can0` does not come up and `main` itself is the reason, the error
names that. Examples: `main` runs an image without the bridge, does not
answer, or is locked out by its boot check.

A bridge image's Kiseki serial port is
`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if01`, not `-if00`: the
CAN interface is USB interface 0. The host, `ks-device` and the flash
tool find either name by the device id. A bridge image presents the USB
id `1d50:606f`, the id Linux's `gs_usb` driver knows. So no udev rule is
needed to bind the driver. Every other Kiseki image presents `1209:0001`.
Kiseki never identifies its boards by these ids, only by the strings.

`ks-device devices` lists the bridges it finds:

```
CAN bridges: 1 interface(s)
  can0  up    bridge of id trident-manta
```

### Setting up the interface so that it survives a reset

A new `can0` appears every time the mainboard re-enumerates: at a reset,
a reflash, Katapult, and a USB hub reset. Each new interface starts down,
with no bit rate and a transmit queue of 10. A one-off
`ip link set can0 up type can bitrate 1000000` is lost at the next reset.
Let systemd-networkd set it up instead. It applies the settings every
time the interface appears:

```ini
# /etc/systemd/network/10-kiseki-can.link
[Match]
Property=ID_VENDOR=Kiseki
Type=can

[Link]
TransmitQueueLength=128
```

```ini
# /etc/systemd/network/80-kiseki-can.network
[Match]
Name=can0

[CAN]
BitRate=1M

[Link]
RequiredForOnline=no
```

Then `sudo systemctl enable --now systemd-networkd`. After a reset of the
board, `ip -details link show can0` shows `UP`, `bitrate 1000000` and
`qlen 128` without any manual step.

Sources: the systemd 259 manual pages `systemd.link(5)` and
`systemd.network(5)`.

* `.link` files are applied by udev when the device is added. The first
  matching file in lexical order wins, and the manual recommends a prefix
  below 70. `Property=` matches udev properties (since version 243).
  `TransmitQueueLength=` sets the queue length (since version 248).
* `.network` files: `[CAN] BitRate=` (since version 239). With no
  `ActivationPolicy=`, networkd brings the link up (the default `up`).
  Leave `RestartSec=` unset: the bridge recovers from bus-off itself.
* `[Link] RequiredForOnline=no`: without it a CAN interface counts as
  required for "online", at operational state `carrier` (the CAN case
  since version 256; the default is `yes` when `ActivationPolicy=` is not
  set). `systemd-networkd-wait-online.service` waits for every link it
  knows and networkd manages (`systemd-networkd-wait-online.service(8)`).
  So a `can0` that is present without carrier, for example with the
  toolhead off, would hold back `network-online.target` until the wait
  times out. With `no`, networkd still brings `can0` up, and the wait
  ignores it. Kiseki waits for `can0` itself at every start.

UNVERIFIED (hwtest 316): which udev properties the bridge's interface
carries. If the `.link` does not match, match on `Driver=gs_usb` instead
of `Property=`. That form also matches a candleLight. Also UNVERIFIED
(hwtest 316): that `systemd-networkd-wait-online` neither waits for a
`can0` that is absent at boot (the mainboard off) nor, with
`RequiredForOnline=no`, for one that is present without carrier. This is
read from the manual pages, not tried.

Without networkd, a udev rule on the same match can run
`ip link set <if> txqueuelen 128 type can bitrate 1000000 up`, or ifupdown's
`allow-hotplug` can do the same. Neither is tested.

**Two CAN interfaces** (a bridge and a candleLight, or two bridges): give
each a name of its own in its `.link` file, with `Name=` next to the
match, and put that name in `interface=`. Example: match
`Property=ID_SERIAL_SHORT=trident-manta` and set `Name=canmanta`. The
manual warns against names the kernel itself hands out, such as `can1`.
Interface names have at most 15 characters. Three more things:

* Only the first matching `.link` file (in lexical order) applies. The
  per-board files must sort before a generic one such as
  `10-kiseki-can.link` (for example `05-canmanta.link`), or the generic
  one must go, since `Property=ID_VENDOR=Kiseki` matches every Kiseki
  bridge. Each per-board file needs its own `TransmitQueueLength=128`.
* The `.network` file must match the new names, or the renamed
  interface never gets its bit rate and stays down: `Name=canmanta
  canlight` (a space-separated list), or one `.network` file per name.
* UNTESTED: this recipe as a whole (hwtest 316). The match on
  `ID_SERIAL_SHORT` rests on the udev properties above, which are
  UNVERIFIED.

```ini
# /etc/systemd/network/05-canmanta.link
[Match]
Property=ID_VENDOR=Kiseki ID_SERIAL_SHORT=trident-manta
Type=can

[Link]
Name=canmanta
TransmitQueueLength=128
```

**While the interface is gone** (the mainboard reset, or its cable was
pulled), the toolhead's link is lost. The machine faults with
"device `tool` link lost", the same as when a candleLight is unplugged.
The toolhead's own host-loss timeout stops it and turns its heaters off.
Recover by restarting the machine (`ks reconnect`, or the web
page). The restart waits for the new `can0` as above. The daemon never
changes the interface itself: it has no network administration rights.

## Sharing settings between configs

A config can begin with `include "common.kdl"` lines; its own nodes then
merge into the included ones, and `remove <type> [<name>]` takes a node
out, at the top level or inside another (`axis "z" { remove probe-offset
}`). A variant of a printer is then a small file on top of a shared one.
The same node
may also be written twice in one file: the later one merges into the
earlier in the same way.
A property cannot be removed on its own: to drop the included
`eddy-probe "probe" from=...`, write `remove eddy-probe "probe"` and then
the new node. Errors name the file and line that wrote the value, also
when the node came from the included file.
An included file is looked for beside the including file, then in each
`--include-dir DIR`. The rules in full: [`docs/config.md`](../config.md),
"Includes".

To see what the files add up to, `ks-printer check --effective` prints
the merged config, each line with the file and line that wrote it:

```text
$ ks-printer check --config configs/machines/crankyfrank.kdl --effective
...
kinematics "corexy" {  // ../printers/sovol-zero.kdl:64
    max-velocity 250  // crankyfrank.kdl:56
    max-accel 15000  // crankyfrank.kdl:57
    square-corner-velocity 5  // ../printers/sovol-zero.kdl:67
...
```

The output is a config itself: saved beside the original it loads to the
same printer. `ks-device board check --effective FILE` does the same for
a board file and its `based-on` chain.

## Board files

A board file, `configs/boards/<id>.board.kdl`, describes one board: its
chip, links, stepper drivers, heater and fan outputs, thermistor inputs,
headers and jumpers. The firmware build and the host both read it. The
file name is the board's id, and a config names a board by that id
(`board="btt-skr-mini-e3-v3.0"`). The format is described in
[`docs/board-definition.md`](../board-definition.md).

A board file is looked for in each `--board-dir DIR`, then in the config's
own directory, then in `boards/` and `../boards/` beside it, and last,
for a program run from a release package, in the package's
`configs/boards/`. The examples in `configs/printers/` therefore find
`configs/boards/` by themselves, and so does a config anywhere used with
a release package. A config kept outside a checkout, used with programs
built in that checkout, needs `--board-dir <repo>/configs/boards`.
`ks-printer check` prints where each board file was found.

Boards with firmware: `btt-skr-mini-e3-v3.0`, `btt-ebb36-v1.2`,
`btt-octopus-v1.1-h723`, `btt-manta-m8p-v2.0` and `btt-eddy-usb`. Board
files also exist for the Octopus V1.1 with an F407, F429 or F446, but
there is no firmware for those chips.
