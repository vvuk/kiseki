# 3. Printer configuration

This chapter explains how you describe a printer to Kiseki. It introduces
the ideas behind the config file, shows how to check one, and then works
through a complete example. Read [Getting started](01-getting-started.md)
first; it shows a config in use on the simulator.

The chapter teaches the file by example. Every node and value is listed
in the reference, [`docs/config.md`](../config.md), and the format of the
board files in [`docs/board-definition.md`](../board-definition.md).

## The ideas

A *printer config* is one text file that describes one printer: its
controller boards, its motors and axes, its heaters, fans and probes. It
is written in [KDL](https://kdl.dev), a small language of named nodes
with values, properties and child blocks:

```kdl
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
}
```

Every Kiseki program that works with a printer reads this file: the
daemon `ks-printer`, the firmware tool `ks-fw` and the device tool
`ks-device`. The firmware for each board is built from it too, so the
file is the single description of the machine.

A *device* is one controller board that runs Kiseki firmware and talks to
the host: a mainboard, a toolhead board, a probe on its own USB cable. A
printer has one device or several. The config gives each device a name of
your choosing, such as `main` or `tool`, and says how the host reaches it.

A *board file* describes one kind of board: its chip, its connectors and
what is wired to each, all under the names printed on the board. The
board file for the BTT SKR Mini E3 V3.0 says that the connector labelled
`X` is a stepper driver and that `HE0` is a heater output. Board files
come with Kiseki, in `configs/boards/`; you seldom write one. A device in
the printer config names its board file, and the rest of the config then
uses the board's names.

A thing on a board is named `<device>:<name>`. With a device called
`main` on an SKR Mini E3, `main:X` is the X stepper socket, `main:HE0` the
hotend heater output and `main:X-STOP` the X endstop input. A pin of a
header is named by the header and the pin number, `main:EXP1.4`. A pin
can also be named by the chip's own name for it, `main:@PC14`, but it
must still be one that the board file describes.

A config can *include* another file and change only what differs. The
example configs that come with Kiseki describe a model of printer; your
own file includes one and adds what belongs to your machine, such as its
device ids and its probe offsets. Calibration results are kept in a
third file, the *saved data*, which Kiseki writes beside yours.
[Sharing settings between configs](#sharing-settings-between-configs)
explains the rules.

The loader is strict. A node or property it does not know is an error,
not something it skips, so a misspelt name never goes unnoticed. Units
are millimetres, mm/s, mm/s² and amperes, unless a name says otherwise
(`max-clock-uncertainty-us`, `speed-khz`).

## Checking a config

`ks-printer check` loads a config, checks it against its board files and
prints what it understood. It opens no device, so you can run it anywhere:

```sh
ks-printer check --config configs/printers/ender3-skr-mini-test-fixture.kdl
```

```text
printer configs/printers/ender3-skr-mini-test-fixture.kdl: Cartesian kinematics, max velocity 200 mm/s, max accel 2000 mm/s^2
  machine: release drivers after 600 s Faulted, real-time relay priority requested
  device main: board btt-skr-mini-e3-v3.0 (hash fbf2727d8f331277), link usb (USB device `replace-with-your-id`), host-loss timeout 5 s, image build hash 015c094438d244a6
    board file: configs/printers/../boards/btt-skr-mini-e3-v3.0.board.kdl
  stepper stepper-x (x): main:X (motor 0), 80.000 usteps/mm, TMC2209 0.58 A
  ...
  axis X: 0..235 mm, max 200 mm/s, 2000 mm/s^2, endstop main:X-STOP (input 0) trigger high pull none (board default), homes Min at 0 (50 mm/s then 5 mm/s, retract 5 mm)
  ...
  heater hotend: main:HE0 (heater 1), sensor main:TH0 (ADC 0) ntc-100k-3950 on 4700 Ω pull-up, 0..275 °C, bang-bang ±2 °C, 0.41 °C/code at max-temp
  ...
```

Read the summary line by line against your machine. It shows the values
Kiseki will use, including the defaults you did not write: the steps per
millimetre of each stepper, the endstop's polarity, the heater's
temperature resolution.

The exit status is 0 when the config loads and 1 when it has errors. An
error gives the file, line and column, and a suggestion where it can:

```text
bad.kdl:43:5: error: unknown node `rotation-distanc` in `stepper`
  help: did you mean `rotation-distance`? `stepper` children are: rotation-distance, full-steps-per-rotation, ...
bad.kdl:88:13: error: endstop `main:HE0`: `HE0` is a heater, not an input
  help: usable inputs on board `btt-skr-mini-e3-v3.0`: X-STOP, Y-STOP, Z-STOP, ...
bad.kdl:195:1: error: heater `hotend`: max-target 290 must be strictly below max-temp 275
```

Warnings, such as the note that a beta-only thermistor model is
inexact at high temperatures, do not stop the load.

Some things can be checked only when the printer is brought up: that a
device with the configured id is present, that it runs firmware built for
this config, that every motor and input exists, and that each stepper
driver answers.

## The example configs

Kiseki comes with configs for the printers it has been used on:

| file | machine |
|---|---|
| `configs/printers/ender3-skr-mini-test-fixture.kdl` | The example of this chapter. An Ender 3 style printer with an SKR Mini E3 V3.0 and an eddy probe wired to the SKR. No real printer is built this way; it is the config to try things on. |
| `configs/printers/ender3-skr-mini-eddy.kdl` | A real Ender 3: an SKR Mini E3 V3.0, and a BTT Eddy USB as a second device that homes Z. |
| `configs/printers/trident-manta-ebb36.kdl` | A real Voron Trident: a Manta M8P V2.0 on USB with three Z motors, an EBB36 toolhead on CAN with the Z probe, sensorless homing on X and Y. |
| `configs/printers/sovol-zero.kdl` | A real Sovol Zero. Its main board is on USB and is also the host's CAN interface; the toolhead board is on CAN with the hotend, the X endstop, an accelerometer and the eddy probe that homes Z. |

The configs in `configs/sim/` describe machines that exist only on the
simulator. They show features the real configs do not use:

| file | machine |
|---|---|
| `configs/sim/trident-manta-extras.kdl` | The Trident with extra fans, sensors and a case light. |
| `configs/sim/trident-eddy.kdl` | The Trident with an eddy probe on the EBB36 as its Z endstop, for Z tilt with an eddy probe. |
| `configs/sim/corexy-4z-ebb36.kdl` | A CoreXY printer with four Z motors and an EBB36 toolhead. |
| `configs/sim/sovol-zero-sim.kdl` | A fast CoreXY printer (1200 mm/s). |

[Hardware status](14-hardware-status.md) says which of these printers
have printed. Values that you must check on your own machine before the
first run are marked `VERIFY` in the files.

### Your own printer's file

Keep your printer's config in a file of its own that includes the
example closest to it, and write there only what differs. The directory
`configs/machines/` holds three such files: `deadender.kdl` (an Ender 3),
`bigfoot.kdl` (a Trident) and `crankyfrank.kdl` (a Sovol Zero). Each
includes a config from `configs/printers/` and gives the values that
belong to one machine, such as device ids, probe offsets and the Z homing
position:

```kdl
include "../printers/trident-manta-ebb36.kdl"
axis "z" {
    homing { position -0.2; }
}
```

The `axis "z"` node here merges into the included one. It changes the
homing position and leaves every other value of the axis as it was.

When you calibrate, Kiseki saves the results beside your top file, in its
saved data: `deadender.kdl` gets `deadender.saved-data.kdl`. The saved
data is loaded last, after the file and all its includes, so its values
win. The reference describes it under "Saved data" in
[`docs/config.md`](../config.md).

With a [release package](01-getting-started.md#installing-from-a-release-package)
installed, your printer's file is `~/.config/kiseki/printer.kdl`. Every
program reads that file when you give it no `--config`, and the installer
creates it empty. The programs of a package also find the package's own
configs and board files by themselves, so your file names a shipped
config by its path inside the package's `configs/` directory:

```kdl
format-version 1
include "printers/sovol-zero.kdl"
device "main" { link "usb" id="my-board-id"; }
```

Your file lives outside the package, so an upgrade never touches it.
Until it describes a printer, `ks-printer check` says "no printer is
configured yet".

## A worked example

This section goes through
`configs/printers/ender3-skr-mini-test-fixture.kdl`, a cartesian printer
with one SKR Mini E3 V3.0 board. The snippets are taken from the file,
some of them shortened; the file itself has comments on every value you
must check.

### Devices and links

```kdl
format-version 1

device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="replace-with-your-id"
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}
```

Every config starts with `format-version 1`.

`device` gives the device its name, `main`, and names its board file.
From here on the file refers to the board's connectors as `main:<name>`.

`link` says how the host reaches the device:

| link | meaning |
|---|---|
| `link "usb" id="<device id>"` | USB, found by its device id |
| `link "usb" path="/dev/serial/by-id/..."` | a serial port, by its path |
| `link "can" interface="can0" id="<device id>"` | CAN, through a Linux SocketCAN interface, found by its device id |
| `link "usb" sim=#true` | a simulated device |

The *device id* is a name you choose for the board. It is built into the
board's firmware ([Building firmware](04-building-firmware.md)), and the
host finds the board by it. `ks-device devices` lists the ids of the
boards connected to the computer. When you change an id, add
`previous-id="<old id>"` to the link. A board that still runs the old
firmware is then reported as needing new firmware, not as missing.

`jumper` states the position of a jumper on the board. On the SKR Mini
E3 a jumper can connect each endstop input to the stepper driver's stall
output, which sensorless homing uses. With switches as endstops the
jumpers must be off, and the config says so. The board file lists the
jumpers a board has.

A device has a few more settings:

| setting | meaning |
|---|---|
| `host-loss-timeout` | Seconds without word from the host before the device stops and releases its motors: 1 to 86400, or `"off"`. The default is 5. See [Safety and limits](02-safety-and-limits.md). |
| `max-clock-uncertainty-us` | Moves and homing wait, and are then refused, while the host's estimate of this board's clock is less certain than this many microseconds: 50 to 5000, default 350. Raise it for a board on a noisy link. |
| `heat-without-watchdog #true` | Allows heating with a firmware image built without the watchdog. |
| `firmware { }` | Options of the board's firmware image; see [Building firmware](04-building-firmware.md). |
| `bridge "can" interface="can0"` | The board carries a CAN bus to the host; see [A mainboard as the CAN adapter](#a-mainboard-as-the-can-adapter). |
| `bootloader`, `flash-kib` | Replace the board file's bootloader and flash size, for a board whose bootloader differs from the usual one. |
| `merge-tolerance` | How far the host may simplify a board's motion; see [`docs/config.md`](../config.md). |

Several identical boards, such as the toolheads of a toolchanger, can
share one firmware image; see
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

`kinematics` names the machine's geometry and gives the steppers their
*roles*. A cartesian printer has the roles `x`, `y` and `z`. A CoreXY
printer has `a`, `b` and `z`, where `a = x + y` and `b = x - y`. The role
`e` is the extruder. Stepper names are free, but must differ from every
other name in the file, so the examples call them `stepper-x` and so on.
Every stepper takes exactly one role.

`max-velocity` and `max-accel` limit the toolhead, in mm/s and mm/s².

In a `stepper`:

* `motor=` is the board's stepper socket.
* `rotation-distance` is the travel in mm for one turn of the motor. A
  GT2 belt on a 20-tooth pulley gives 40.
* `microsteps` is the driver's microstepping, 16 by default.
* `run-current` is the driver's RMS current in amperes. It may not exceed
  `max-current`, which you set to the motor's rating.
* `invert-direction` turns the motor the other way. Check it with a short
  jog before the first homing.

The SKR Mini E3 has its TMC2209 drivers soldered on, and the board file
says so. On a board with driver sockets, such as the Octopus or the
Manta, also name the module that is plugged in, with its sense resistor:
`driver "tmc2209" sense-ohm=0.11`.

#### Several motors on one role

A role can take several steppers, `z "z-left" "z-right"`. They form a
*motor group*: the host always gives them the same steps. A group's
steppers must be on one device and have the same microsteps per mm, that
is full steps × microsteps ÷ rotation distance. They may differ in
`invert-direction`, driver and current. A config that breaks these rules
is refused.

To run the motors as independent motors instead, without those rules,
write `group=#false` on the role: `z "z-left" "z-right" group=#false`.
This holds for every role. Two extruder motors with different gearing on
one `e` role need it too.

Only the `precise-ring` step output sends a group as one stream of steps,
and `ks-fw` builds the group into that device's image. On every other
step output the motors of a group run as independent motors, so nothing
changes for them. `ks-printer check` notes a group that its device's step
output does not use, and gives the step rates either way.

### The extruder

```kdl
extruder {
    max-velocity 50
    max-accel 3000
    max-extrude-only-velocity 40
    max-extrude-only-accel 3000
    instantaneous-velocity 1
    filament-diameter 1.75
    nozzle-diameter 0.4
    // pressure-advance 0.04
    retraction {
        length 5
        speed 35
    }
}
```

The extruder's motor is the stepper with the `e` role. The `extruder`
node holds its limits. `max-velocity` and `max-accel` apply while the
extruder turns during a printing move, and the `max-extrude-only-` pair
during a retraction or a purge.

**Cold extrusion.** Kiseki refuses to extrude while the hotend is below
its `min-extrude-temp`, 170 °C unless the heater says otherwise, or once
its target has been turned down below that temperature.
[Safety and limits](02-safety-and-limits.md) describes the rule
in full. `allow-cold-extrusion #true` on the extruder turns the check
off, for running the extruder with no filament loaded.

**Pressure advance** pushes the extruder ahead of the filament speed, by
`pressure-advance` seconds times that speed. It is off unless you set it.
Typical values are 0.02 to 0.08 for a direct drive extruder and 0.3 to 1
for a bowden tube. While it is on, moves run slightly below the
extruder's limits to leave room for it.
`pressure-advance-smooth-time` (0.04 s by default) is the window over
which the advance is averaged. You can change both at run time with
`SET_PRESSURE_ADVANCE` or `M900`.

**Firmware retraction.** The `retraction` block says what `G10` and `G11`
do, for a slicer that retracts with them:

* `G10` pulls back `length` mm of filament at `speed`, then raises Z by
  `z-hop` (default 0, no hop).
* `G11` lowers Z again and pushes back `length` plus
  `unretract-extra-length` (default 0) at `unretract-speed` (default
  `speed`).

`length` and `speed` are required. Both speeds may be at most
`max-extrude-only-velocity`, `length` at most 50 mm, and
`unretract-extra-length` and `z-hop` at most 10 mm. G-code cannot change
these values; there is no `M207`. Without the block, `G10` and `G11`
stop the job with an error: add the block, or turn firmware retraction
off in the slicer.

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
    // input-shaper "mzv" frequency=40 damping=0.1
}
```

`position-min` and `position-max` are the axis's travel limits. An axis
can also have its own `max-velocity` and `max-accel` below the
kinematics' limits; the example's Z axis has `max-velocity 5`.

An axis homes against one *endstop*, of one of three kinds:

| endstop | homes against |
|---|---|
| `endstop "main:X-STOP" trigger="high"` | A switch on a board input. Any input the board breaks out will do: a named input, a header pin (`main:EXP1.8`) or a raw pin (`main:@PC14`). `pull="up"` or `"down"` sets the chip's pull resistor. |
| `endstop stall="stepper-x" threshold=80` | The stall output of the stepper's TMC2209: sensorless homing, below. |
| `endstop eddy-probe="eddy"` | An eddy-current probe. Z only. |

`trigger` is the input level that means "pressed". Check it before the
first homing: the console's `endstops` command shows `open` for a released
switch and `TRIGGERED` for a pressed one. With the polarity the wrong way
round, homing either refuses because the switch "stays triggered" or
drives the axis into the far end of its travel.

`homing` says how the axis finds its endstop. `direction` is the end the
endstop is at. The axis approaches at `speed`, backs off by `retract`,
and approaches again at `second-speed` for an exact reading.
`second-approach #false` skips the second approach. For Z, `xy-position`
is the point the toolhead moves to before Z homes, which is where a probe
must be over the bed. With an eddy probe and no `xy-position`, Z homes
wherever the toolhead stands, so the coil must already be over the bed.
A bed mesh needs `xy-position`.

**Input shaping** reduces ringing on X and Y. `input-shaper` takes the
type, `zv`, `mzv` or `zvd` (`mzv` is a good default), the axis's
resonant frequency in Hz, and the damping ratio, which defaults to 0.1.
Homing and probing moves are never shaped. To find the frequency, print
the ringing tower described in [Macros](12-macros.md); its
`RINGING_RESULT` command prints the `input-shaper` line for you. With an
accelerometer you can measure it instead; see
[Measuring resonances](09-calibration.md#measuring-resonances).
`SET_INPUT_SHAPER` changes the shaper at run time. A change made inside a
print job lasts until the job ends.

### Sensorless homing

Sensorless homing uses the TMC2209's stall detection as the endstop. The
driver signals a stall when the carriage reaches the end of the axis.

```kdl
device "main" board="btt-octopus-v1.1-h723" { link "usb" id="..."; jumper "MOTOR0-DIAG" on; }
axis "x" {
    position-min 0
    position-max 300
    endstop stall="belt-a" threshold=80 current=0.4
    homing { direction "max"; speed 50; retract 5; }
}
```

A jumper that connects the driver's stall output to the board must be
stated `on`. `threshold` is the stall sensitivity, 1 to 255; higher is
more sensitive. It depends on the motor current, so tune it at the
current you home with. `current=` lowers the current of every motor of
the axis while it homes, both belt motors on a CoreXY printer, which also
softens the knock at the end. It may not exceed the motors' `run-current`.
Sensorless homing takes no `second-speed`.

However homing ends, `run-current` is restored. If restoring it fails,
the machine faults, and after `recover` it needs a `reload` before the
motors can be enabled.

Z can home this way too. The current and the driver's mode change with
the motors kept on. Only when a driver write fails part way is that motor
switched off at once, and the machine faults. A Z axis without a brake
can then drop, as after any fault.

**Finding a threshold.** `STALLGUARD_TUNE AXIS=X` moves the axis at the
homing speed and current, reads the driver's stall value during the
move, and prints the lowest, highest and mean readings with a suggested
`threshold`, a quarter of the lowest reading. Home a few times at that
value and adjust it. The axis is unhomed afterwards.

`DISTANCE=` gives the length of the move as a signed distance in mm. On
a homed axis it is optional, and the default is half the axis length,
away from the homing end. On an unhomed axis it is required: Kiseki does
not know where the carriage is, and only the configured `threshold` would
stop the move at an end. If you lowered the threshold to get readings,
the carriage can run into the end and grind there, and the readings mean
nothing. Position the carriage by hand and give a short `DISTANCE` well
inside the free travel.

The command works for soldered drivers and for driver modules in
sockets. Every motor of the axis must be on the same board as the
driver's stall input. On a CoreXY printer, `AXIS=X` and `AXIS=Y` each
read their own `stall=` stepper while both belt motors turn.

### The eddy probe

An *eddy-current probe* measures the distance to a metal bed with a coil,
without touching it. Kiseki supports the LDC1612 sensor. In the example
the probe is wired to the SKR's `EXP1` header and is Z's endstop:

```kdl
axis "z" {
    position-min 0
    position-max 250
    endstop eddy-probe="eddy"
    max-velocity 5
    max-accel 100
    homing {
        direction "min"
        speed 5
        retract 2
        xy-position 117.5 117.5
    }
}

i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {
    speed-khz 400
}

eddy-probe "eddy" bus="probe" {
    chip "ldc1612" address=0x2a channel=0
    reference-clock "external" hz=12_000_000
    fin-divider 2
    fref-divider 1
    drive-current 15
    sample-rate 250
    deglitch "10mhz"
    offset x=0 y=0
    home-trigger-height 2
    far-flags "amplitude-high"
    calibrate { height 5; step 0.1; speed 2; }
}
```

`i2c-bus` declares the bus the sensor is on, by its two pins. The
firmware is built for these pins, and the board refuses any other bus. A
board's firmware opens only the buses the config declares. The bus speed,
400 kHz by default or 100 kHz for a coil board without pull-up resistors,
and `internal-pull-ups`, which turns on the chip's weak pull-ups, are set
at run time and need no new firmware.

In the `eddy-probe` node, `chip` gives the sensor's I2C address and
channel, and `reference-clock` the frequency of the clock on the coil
board. `offset` is the position of the coil's centre relative to the
nozzle. `home-trigger-height` is the height above the bed at which Z
homing stops. `calibrate` sets the range and the steps of the
calibration, which you run once before Z can home; see
[Calibrating the eddy probe](09-calibration.md#calibrating-the-eddy-probe).
The other values, and the reasoning behind them, are in
[`docs/eddy-probe.md`](../eddy-probe.md).

### Heaters

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 275
    max-target 260
    min-temp 0
    min-extrude-temp 170
    control "bang-bang" { hysteresis 2; }
}
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "ntc-100k-3950"
    max-temp 120
    max-target 110
    control "bang-bang" { hysteresis 1; }
}
```

A heater joins a heater output and a thermistor input of the board.

* `max-temp` is the temperature at which the device shuts the heater
  down. `max-target` is the highest target Kiseki accepts, and must be
  below `max-temp`. A reading below `min-temp` counts as a broken sensor.
* `sensor-type` names the thermistor. It is a part name that Kiseki
  knows, such as `ntc-100k-3950` or `epcos-b57560g104f`, or a model with
  parameters: `"beta"`, `"steinhart-hart"` or `"points"`. A beta model is
  exact only near its reference temperatures, and the check warns about
  it. `"points"` takes three measured pairs of temperature and
  resistance. The resistance may fall with temperature, as in a
  thermistor, or rise with it, as in the RTD-like sensor of the Sovol
  Zero's hotend. Above the highest point the readings are extrapolated,
  and a `max-temp` above it gives a warning; check the readings up there
  against a reference thermometer.
* `control` is `"bang-bang"`, which switches the heater fully on and off
  around the target, or `"model"`, which regulates from a model of the
  heater. `ks heater calibrate` measures the model's parameters.

G-code addresses heaters by their role. `M104` and `M109` set the heater
named `hotend` or, without one, the first heater with a
`min-extrude-temp`. `M140` and `M190` set the bed: the heater named `bed`,
or the one marked `kind "bed"`. The `kind` node, `"hotend"`, `"bed"`,
`"chamber"` or `"other"`, also picks the safety limits a heater gets; a
heater named `hotend`, `bed` or `chamber` needs none.

**Runaway rules.** Both the host and the device watch every heater. One
of their rules is that a heater at full power must warm up: the host
wants a bed to rise at least `heating-rise` within `heating-window`
(2 °C in 60 s by default), and the device at least `device-rise` within
`device-window` (2 °C in 90 s). Close to the most it can reach at full
power, a healthy bed rises more slowly than that. An Ender-like bed held
at 100 to 110 °C can therefore fault with "not heating", or the device's
`HeatingStalled`, although nothing is wrong, more so with the part fan
on. If that happens, keep `max-target` well below what the bed reaches at
full power, or ask for less rise per window:

```kdl
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "ntc-100k-3950"
    max-temp 120
    max-target 110
    control "bang-bang" { hysteresis 1; }
    runaway {
        heating-rise 1        // °C ...
        heating-window 60     // ... in 60 s: 1 °C/min instead of 2
        device-rise 1.5       // °C ...
        device-window 120     // ... in 120 s, the device's longest window
    }
}
```

The check refuses values too lenient to catch a fault. For a bed, the
shortest window it accepts for a rise is the longer of two times: 30 s
for each °C of the rise, or 30 s plus 15 s for each °C. A rise of 1 °C
therefore needs a window of at least 45 s, and a rise of 2 °C at least
60 s. A rise is at least 0.5 °C, and `device-window` is at most 120 s.
The error gives values that load. A slower rule costs time when something
is really wrong: a heater at full power whose reading does not follow,
because its thermistor came loose, is caught later. Keep the device's
rule the more lenient of the two, since it is the backstop, and relax
only the heater that needs it. Every `runaway` key and its bounds are
listed under "Heaters and fans" in [`docs/config.md`](../config.md).

### Fans, sensors and LEDs

```kdl
fan "part" output="main:FAN0"
fan "hotend-fan" output="main:FAN1" {
    heater "hotend"
    on-above 50
}
```

A fan without a block is set by G-code, `M106` and `M107`. `M106`
without `P` sets the fan named `part`, or without one the first fan that
G-code may set. The second fan here follows the hotend: it runs whenever
the hotend is above 50 °C, and the device enforces that by itself.

| node | what it is |
|---|---|
| `fan "f" output=...` | A fan set by `M106`. |
| `fan "f" output=... { heater "hotend"; on-above 50 }` | On while the heater is above 50 °C. `on-duty 0.6` holds it at 60 % instead of full speed; a higher `M106` still wins. |
| `fan "f" output=... { max-power 0.8 }` | The most the fan is ever driven at, on every path. Every duty you set or see is a fraction of it: 100 % is `max-power`. |
| `fan "f" output=... { with-motors { duty 1.0; idle-duty 0; off-delay 30 } }` | On while the stepper drivers are enabled, and for `off-delay` seconds after. `steppers "..."` limits it to some steppers. |
| `fan "f" output=... { cool "bay" { target 45; min-temp 35; min-duty 0.3 } }` | Keeps a sensor below a target: off below `min-temp`, full speed at `target`. |
| `temperature-sensor "bay" sensor="main:T2" { sensor-type "..." }` | A thermistor without a heater. |
| `led "case" output="main:FAN3" { default 0 }` | A single-colour LED on a PWM output, set with `SET_LED BRIGHTNESS=`. |
| `neopixel "strip" output="main:Neopixel1" { count 10 }` | A chain of WS2812B or SK6812 LEDs, set with `SET_LED RED= GREEN= BLUE=`. |

The example ends its outputs with an LED chain:

```kdl
neopixel "strip" output="main:Neopixel1" {
    count 10
    color-order "GRB"
    max-brightness 0.5
    default 0 0 0.2
}
```

`color-order` is `GRB`, `RGB`, `GRBW` or `RGBW`. `max-brightness` caps
every channel, and so the current the chain draws. `default` is the
colour set when the host connects. A device holds up to 85 RGB or 64 RGBW
LEDs. Addressable LEDs work only on STM32G0 boards, such as the SKR Mini
E3. The EBB36 is an STM32G0 too, but its image has no room for the LED
code within the firmware's size budget.

A device has 4 PWM outputs, which its fans and single-colour LEDs share:
the first four `pwm-output` entries of its board file. A fan or LED on a
later output is refused when the config loads. A device also takes at
most 4 heaters and 4 thermistors. A PWM output runs on hardware PWM when the board file gives it a timer channel,
as FAN0 to FAN2 of the SKR Mini E3 and FAN0 to FAN3 of the Octopus H723
have; otherwise it runs on 100 Hz software PWM. Heaters always use
software PWM.

### Probing and the bed mesh

```kdl
probing {
    speed 100
    scan-height 2.5
    samples 2
    settle-ms 50
    dwell-ms 100
    sample-tolerance 0.01
}

bed-mesh {
    min 20 20
    max 215 215
    count 5 5
    max-range 1
    fade-start 1
    fade-end 10
    tolerance 0.005
}
```

`probing` holds the settings that every probing procedure shares: the
bed mesh, Z tilt and the single-point `probe-at`. `speed` is the travel
speed between points, and `samples` and `sample-tolerance` say how many
readings each point takes and how far they may differ.

The height of travel depends on the kind of probe that is the Z endstop,
and you write the setting for yours:

* An eddy probe uses `scan-height`, the coil's height above the bed for
  travel and for the readings; nothing descends. The default is 3. With
  the default calibration height of 5 mm, `scan-height` must lie between
  1.5 and 4 mm, so that every reading falls inside the calibration.
* A switch probe uses `lift`, the height it travels at and starts each
  descent from. The default is 5.

Writing the other one, or both, is an error. Each procedure checks that
its readings stay inside the calibration: the bed mesh and Z tilt when
the config loads and again when they run, `probe-at` when it runs.

`bed-mesh` defines the grid of points on the bed, in bed coordinates,
where the coil reads. `max-range` refuses a mesh whose highest and lowest
points differ by more. Between `fade-start` and `fade-end` the
compensation fades out, so that the upper layers of a print are flat.
How to run it: [Z tilt and bed mesh](09-calibration.md#z-tilt-and-bed-mesh).

**The travel guard.** With an eddy probe, the coil watches the bed while
the toolhead travels between points. A travel stops, and the command is
refused, when the bed comes closer to the nozzle than a *guard height*.
Two `probing` settings shape it. `guard-slope` is the bed slope it must
cover, in percent, 2.5 by default. `guard-height` is the nearest the bed
may come, in mm. Each move uses the larger of the two. The defaults need
no line in the config.

If your `scan-height` cannot cover the slope, the config is refused and
the message says which `scan-height` would. For the Ender 3 with the
Eddy USB, 2.5 % fits `scan-height 2.5`, and 3 % needs 2.65.
`guard-height "off"` turns the guard off and leaves the nozzle
unprotected against a bed that is out of level. Use it only when clips,
screws or magnets under the sheet stop the travels falsely.

### Z tilt

A printer whose bed rides on three or more Z lead screws, each with its
own motor, can level the bed by turning the motors separately. The
`z-tilt` node gives the position of each screw, its *pivot*, and the
points to probe. `trident-manta-ebb36.kdl` has an example with a switch
probe, and `configs/sim/trident-eddy.kdl` one with an eddy probe. How to
run it: [Z tilt and bed mesh](09-calibration.md#z-tilt-and-bed-mesh).

With a switch probe, the probe touches the bed at each point. With an
eddy probe, it reads each point without touching, at `scan-height`, and
the coil measures at the point plus the probe's `offset`. Z must then
home at an `xy-position`.

Three limits in `z-tilt` bound what Z tilt may do. `max-correction` is
the most it moves one motor in one round, `max-total-correction` the
most it moves one motor over a whole run, and `max-skew` caps the
*racking*, how far the screws may stand out of level with each other.
The Trident's config sets them to 2, 4 and 4 mm. Every limit and its
default is under "Z tilt" in [`docs/config.md`](../config.md).

#### A bed far off level

A bed that needs more than `max-correction` at one screw is levelled in
*coarse steps*, as long as its whole need stays within
`max-total-correction` and `max-skew`. With three pivots that is at most
two thirds of `max-skew` at one screw. The coarse steps park the nozzle
over the middle of the pivots, which must lie inside the X and Y limits;
otherwise coarse steps are off, and the check's summary says why.
`coarse #false` in `z-tilt` turns them off. If your limits allow a bed
that one probing pass cannot read, the summary says so as well; such a
bed is refused when you run Z tilt.

#### Z tilt with an eddy probe

An eddy probe reads the bed from a fixed height, so the config checks
that every reading Z tilt can meet stays inside the probe's calibration.
When a check fails, its message names the values that would fit. The
rules are listed under "Z tilt" and "Probing" in
[`docs/config.md`](../config.md); what follows explains them.

* A bed tilted by up to `max-correction` must read inside the
  calibration. When it would not, the message gives the range of
  `scan-height` that fits.
* A bed racked by up to `max-skew` needs no extra height while the
  travel guard covers it: the guard stops a travel that meets a high
  bed. It covers racking when `guard-slope` is at least the slope that
  `max-skew` gives the bed across the narrowest width of the pivots:
  0.56 % for the simulated Trident and 1.13 % for the real Trident,
  both inside the default 2.5 %. When the guard is off, or does not
  cover it, `scan-height` must be at least `max-skew` + 1 mm.
* While Z tilt turns its motors, the toolhead waits at `scan-height`
  over a probe point, and the guard does not watch that move. The
  config checks that the bed cannot rise to within 1 mm of the nozzle
  there.

The real Trident's limits fit a 5 mm calibration at `scan-height 3`
with the guard on. With the guard off they need `scan-height 5` and a
calibration to about 6.4 mm, or 7 mm without a `bed-mesh`.

Measure each pivot's X and Y to within a few millimetres: move the coil
over each screw and read the position. After levelling, Z tilt homes Z
again from a bed shift that it predicts from the pivots. If the coil
failed at that moment, pivots 10 mm off would cost about 0.1 mm of the
0.5 mm safety margin above the bed (0.2 mm with the Trident's limits),
and more at a homing point outside the triangle of the pivots. A bed
that bends, instead of tilting as a rigid plate, is not covered.

### Live G-code offset

```kdl
gcode-offset { max-change 0.5; }
```

`max-change` is the largest change, in mm, that one `SET_GCODE_OFFSET`
or `ks offset` may make to one axis. The default is 0.5 mm. The example
does not write the node.

### Excluding an object

```kdl
exclude-object { retraction-correction #true; }
```

When a print skips an
[excluded object](11-supported-gcode.md#object-labels-and-excluding-an-object),
Kiseki replays the file's retractions around the skipped part, so that
the filament ends up retracted or not, as the file expects. This is the
default, with or without the node.

`retraction-correction #false` turns the replay off for the retractions
inside the skipped object. Leave it on unless the replay misbehaves with
your slicer's output. Without it, a missing unretraction under-extrudes
the start of the next object, a missing retraction oozes during the
travel, and a mismatch repeated on every layer can move the filament a
little further each time until the print fails.

## A second device: the BTT Eddy USB

The BTT Eddy USB is an eddy probe on a board of its own, an RP2040 with
an LDC1612 sensor and a thermistor beside the coil, on its own USB
cable. It runs Kiseki firmware as a second device that does nothing but
probe. When Z homes, the host passes the probe's trigger on to the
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

i2c-bus "ldc-i2c" from="eddy:LDC-I2C"

eddy-probe "probe" from="eddy:LDC" bus="ldc-i2c" {
    fin-divider 2
    fref-divider 1
    drive-current 15
    sample-rate 250
    deglitch "10mhz"
    offset x=-40 y=-10
    home-trigger-height 2
    calibration-xy 117.5 117.5
    far-flags "amplitude-high"
    calibrate { height 5; step 0.1; speed 2; }
}

temperature-sensor "coil" sensor="eddy:TH0" { sensor-type "ntc-100k-3950"; }
```

The board file already describes the probe, `LDC`, and its I2C bus,
`LDC-I2C`. `from="eddy:LDC"` takes the probe's settings from there, and
each child you write replaces the board's value. The bus must still be
declared and named with `bus=`, because the device opens only a bus the
config declares. To change the bus speed or the pull-ups, put them on
that same `i2c-bus` node; do not add a second one:

```kdl
i2c-bus "ldc-i2c" from="eddy:LDC-I2C" { speed-khz 100; internal-pull-ups #true; }
```

Keep both dividers as shown. With this board's 12 MHz clock and a coil
near 3.1 MHz, `fin-divider 1` is outside the sensor's limits, and the
check does not warn about it. Copy `sample-rate`, `deglitch` and
`far-flags` from the example too. [`docs/eddy-probe.md`](../eddy-probe.md)
explains them.

The thermistor beside the coil reads about 11 °C above room temperature
for a reason not yet known; [Hardware status](14-hardware-status.md)
advises against relying on it.

To finish the device:

* build and flash its firmware with `--device eddy`; see
  [Building firmware](04-building-firmware.md) and
  [Flashing](05-flashing.md#rp2040-rom-bootloader-btt-eddy-usb);
* calibrate the probe; see
  [Calibrating the eddy probe](09-calibration.md#calibrating-the-eddy-probe).

## A mainboard as the CAN adapter

A toolhead board on CAN needs a CAN interface on the host. That can be a
USB CAN adapter, such as a candleLight, or the mainboard itself: a
mainboard on USB can carry the toolhead's CAN bus to the host, so that no
separate adapter is needed. The board then appears twice on USB, once as
the Kiseki device and once as a CAN interface that Linux names `can0`,
the same kind of interface a candleLight gives.

This works on STM32H723 and STM32H750 mainboards whose board file has a
CAN link: the BTT Manta M8P V2.0, the BTT Octopus V1.1 with the H723, and
the Sovol Zero's main board. It has been used on the Sovol Zero. It has
not yet been tested on the Manta or the Octopus; keep a USB CAN adapter
at hand when you first try it there.

From `configs/printers/sovol-zero.kdl`:

```kdl
device "main" board="sovol-zero-main" {
    link "usb" id="zero-main"
    bridge "can" interface="can0"
}
device "toolhead" board="sovol-zero-toolhead" {
    link "can" interface="can0" id="zero-toolhead" bitrate=1000000
}
```

`bridge "can"` names the board's CAN link, whose pins and transceiver
the board file gives. `interface=` is the host's name for the bridged
bus, the same name the devices behind it give in their own
`interface=`. The bridge has no `bitrate=`: the operating system sets the
bus rate, as the next section shows. The toolhead's `bitrate=` and its
firmware must use that same rate.

A bridge is accepted when:

* the bridging device is on its USB link;
* its board has a CAN link of that name, on pins other than the USB
  pins;
* the chip is an STM32H7;
* no other bridge has the same interface name.

`ks-fw build --device main` builds the bridge into the image, and
`ks-fw plan` shows it as `can-bridge "can"`.

When the printer starts, the host opens `main` first and waits up to 5 s
for `can0` to come up. It accepts `can0` only when it is `main`'s own
bridge: a candleLight or another board that happens to be called `can0`
is refused, and the error names what was found. When `can0` does not
come up and `main` is the reason, the error says so: for example, `main`
runs an image without the bridge, does not answer, or is locked out by
its boot check.

`ks-device devices` lists the bridges it finds:

```text
CAN bridges: 1 interface(s)
  can0  up    bridge of id zero-main
```

### Setting up the interface so that it survives a reset

A new `can0` appears each time the mainboard connects to USB again: at a
reset, after a flash, when it enters Katapult, and at a USB hub reset.
Each new interface starts down, with no bit rate and a transmit queue of
10 frames. A one-off `ip link set can0 up type can bitrate 1000000` is
therefore lost at the next reset. Let systemd-networkd set the interface
up instead; it applies the settings every time the interface appears.
Create two files:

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

Then run `sudo systemctl enable --now systemd-networkd`. After a reset
of the board, `ip -details link show can0` shows `UP`, `bitrate 1000000`
and `qlen 128` without any step by hand.

> **Note:** this setup, and the variants under
> [Bridge details](#bridge-details), have not yet been tested on a
> printer: neither the udev properties the `.link` file matches nor a
> boot without a carrier. If the `.link` file does not take effect, match
> on `Driver=gs_usb` instead of `Property=`; that form matches a
> candleLight too.

**While the interface is gone**, because the mainboard reset or its cable
was pulled, the toolhead's link is lost. The machine faults with
"device `toolhead` link lost", as it does when a candleLight is unplugged,
and the toolhead's own host-loss timeout stops it and turns its heaters
off. To recover, restart the machine with `ks reconnect` or from the web
page; the restart waits for the new `can0` as above. The daemon never
changes the interface itself, because it has no rights to administer the
network.

### Bridge details

**The start-up check.** At every start the host:

1. opens the bridging device, `main`, first;
2. waits up to 5 s for `can0` to exist and be up;
3. checks that `can0` belongs to `main`, by the USB device's strings in
   sysfs: the manufacturer must be `Kiseki` and the serial number
   `main`'s id;
4. runs CAN discovery, as with any adapter.

**The board on USB.** A bridge image's Kiseki serial port is
`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if01`, not `-if00`,
because the CAN interface is USB interface 0. The host, `ks-device` and
the flash tool find either name by the device id. A bridge image presents
the USB id `1d50:606f`, which Linux's `gs_usb` driver knows, so no udev
rule is needed to bind the driver. Every other Kiseki image presents
`1209:0001`. Kiseki never identifies its boards by these ids, only by the
strings.

**What the two files do**, from the systemd 259 manual pages
`systemd.link(5)`, `systemd.network(5)` and
`systemd-networkd-wait-online.service(8)`:

* udev applies a `.link` file when the device is added. The first
  matching file in lexical order wins, and the manual recommends a name
  prefix below 70. `Property=` matches udev properties, and
  `TransmitQueueLength=` sets the queue length.
* The `.network` file sets the bit rate with `[CAN] BitRate=`. With no
  `ActivationPolicy=`, networkd brings the link up. Leave `RestartSec=`
  unset: the bridge recovers from bus-off by itself.
* `RequiredForOnline=no` keeps `can0` from holding up the boot. Without
  it, networkd counts a CAN interface as required for "online", and a
  `can0` without a carrier, as when the toolhead is off, would hold back
  `network-online.target` until the wait for it times out. With it,
  networkd still brings `can0` up, and the wait ignores it. Kiseki waits
  for `can0` itself at every start.

**Without networkd**, a udev rule on the same match can run
`ip link set <if> txqueuelen 128 type can bitrate 1000000 up`, or
ifupdown's `allow-hotplug` can do the same.

**Two CAN interfaces**, such as a bridge and a candleLight, or two
bridges: give each a name of its own in its `.link` file, with `Name=`
beside the match, and use that name in `interface=`. For example, match
`Property=ID_SERIAL_SHORT=trident-manta` and set `Name=canmanta`. The
manual warns against names the kernel hands out itself, such as `can1`.
An interface name has at most 15 characters.

```ini
# /etc/systemd/network/05-canmanta.link
[Match]
Property=ID_VENDOR=Kiseki ID_SERIAL_SHORT=trident-manta
Type=can

[Link]
Name=canmanta
TransmitQueueLength=128
```

Only the first matching `.link` file applies. The files for single
boards must sort before a general one such as `10-kiseki-can.link`, as
`05-canmanta.link` does, or the general one must go, since
`Property=ID_VENDOR=Kiseki` matches every Kiseki bridge. Each file needs
its own `TransmitQueueLength=128`. The `.network` file must match the new
names, as `Name=canmanta canlight`, or there must be one `.network` file
per name; otherwise the renamed interface never gets its bit rate and
stays down.

## Sharing settings between configs

A config can begin with `include` lines. The nodes of the including file
then merge into the included ones, so a variant of a printer is a small
file on top of a shared one:

```kdl
include "../printers/trident-manta-ebb36.kdl"
device "main" { link "usb" id="trident-manta"; }
axis "z" {
    homing { position -0.25; }
    remove probe-offset
}
remove stepper "z3"
```

The rules, in short:

* A node merges into an included node of the same type and name: its
  properties replace the included ones key by key, and its children
  merge in the same way. A one-line child such as `link` or `endstop`
  replaces the included line whole.
* `remove <type> [<name>]` takes a node out, at the top level or inside
  another node.
* A property cannot be removed on its own. To drop an included
  `eddy-probe "probe" from=...`, write `remove eddy-probe "probe"` and
  then the new node.
* The same node may be written twice in one file. The later one merges
  into the earlier in the same way.
* An included file is looked for beside the including file, then in each
  `--include-dir DIR`, and last, for a program run from a release
  package, in the package's `configs/`.
* Errors name the file and line that wrote the value, also when it came
  from an included file.

The rules in full are under "Board and include search" in
[`docs/config.md`](../config.md).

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

The output is itself a config: saved beside the original, it loads to
the same printer. `ks-device board check --effective FILE` does the same
for a board file and the board files it is based on.

## Board files

A board file, `configs/boards/<id>.board.kdl`, describes one board: its
chip, links, stepper drivers, heater and fan outputs, thermistor inputs,
headers and jumpers. The firmware build and the host both read it. The
file name is the board's id, and a config names the board by that id,
`board="btt-skr-mini-e3-v3.0"`. The format is described in
[`docs/board-definition.md`](../board-definition.md).

A board file is looked for in this order:

1. each `--board-dir DIR`, in the order given;
2. the config's own directory;
3. `boards/` beside the config, then `../boards/`;
4. for a program run from a release package, the package's
   `configs/boards/`.

The configs in `configs/printers/` therefore find `configs/boards/` by
themselves, and so does any config used with a release package. A config
kept outside a checkout, used with programs built in that checkout, needs
`--board-dir <repo>/configs/boards`. `ks-printer check` prints where it
found each board file.

`ks-device board check FILE` loads a board file and prints what it
describes:

```sh
ks-device board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl
```

Kiseki has firmware for these boards: `btt-skr-mini-e3-v3.0`,
`btt-ebb36-v1.2`, `btt-octopus-v1.1-h723`, `btt-manta-m8p-v2.0`,
`btt-eddy-usb`, `sovol-zero-main` and `sovol-zero-toolhead`. Board files
also exist for the Octopus V1.1 with an F407, F429 or F446, and for the
Sovol SV06 ACE, but there is no firmware for those chips.
