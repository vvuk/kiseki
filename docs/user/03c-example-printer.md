# 3c. An example printer configuration

This page goes through one printer config from top to bottom:
`configs/printers/ender3-skr-mini-eddy.kdl`. It describes a real
printer, an Ender 3 with a BTT SKR Mini E3 V3.0 mainboard and a BTT Eddy
USB probe on the toolhead. The printer has two devices, four motors, two
heaters, two fans and a probe, which makes it a fair model for most
machines. Read
[Boards and printers](03-printer-configuration.md#boards-and-printers)
first, and
[An example board configuration](03b-example-board.md) for the names
this config uses.

Each section below shows a part of the file and says what it does. The
later pages of the chapter describe every node in full, and each section
ends with a link to the one that applies. The file itself has a comment
on every value that was measured on the printer or that you must check
on your own; most of those comments are left out here.

## The printer

The Ender 3 is a cartesian printer. One motor moves the toolhead along
X, one moves the bed along Y, and one raises the gantry in Z. A fourth
drives the extruder. All four are plugged into the SKR Mini E3, which
also switches the hotend, the bed and two fans, and reads the X and Y
endstop switches.

The probe is a separate board. The BTT Eddy USB carries its own chip and
an eddy-current sensor, and has its own USB cable to the host. It runs
Kiseki firmware as a second device that does nothing but measure the
distance to the bed. The printer has no Z endstop switch: Z homes
against the probe.

```mermaid
flowchart LR
    H["host<br>ks-printer"]:::host
    M["device main<br>SKR Mini E3 V3.0"]:::device
    E["device eddy<br>BTT Eddy USB"]:::device
    H -- USB --- M
    H -- USB --- E
    M --- X["4 motors, 2 heaters,<br>2 fans, 2 endstops"]
    E --- P["eddy-current sensor,<br>coil thermistor"]
```

## The first line

```kdl
format-version 1
```

Every config starts with this line. A file that included another config
would have its `include` lines next. This one stands alone.

## The machine

```kdl
machine {
    faulted-release-timeout "off"
}
```

`machine` holds the settings of the printer as a whole. Most printers
leave the node out. This one changes one default: a faulted machine
normally releases its motors after 600 seconds, and with `"off"` this
printer keeps them energised until you act.

More: [Machine settings](03e-devices-and-links.md#machine-settings).

## The devices

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="jv4d97r6md1r"
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}

device "eddy" board="btt-eddy-usb" {
    link "usb" id="eddy"
    max-clock-uncertainty-us 350
}
```

There is one `device` node for each board. The first gives the SKR Mini
E3 the name `main`, and the second gives the probe the name `eddy`. The
names are yours to choose. The rest of the file uses them as the first
half of every reference: `main:X`, `eddy:TH0`.

`board=` names the board file, without its directory or its
`.board.kdl` ending.

`link` says how the host reaches the device. Both boards are on USB. The
`id=` is the *device id*, a name that is built into the board's firmware
and by which the host finds the board, whichever USB port it is plugged
into. Every board of a printer has an id of its own.

The three `jumper` lines state how the jumpers on the SKR are set. Each
of those jumpers would connect a stepper driver's stall output to an
endstop input. This printer homes X and Y on switches and does not use
stall detection, so the jumpers are off, and the config says so.

`max-clock-uncertainty-us` sets how well the host must know a board's
clock before it starts a move or a homing. The line writes out the
default, 350 microseconds, so that it is at hand: this board's USB link
is the noisier of the two, and the value is the one to raise if homing
is ever refused with a message that the clock model of device `eddy` is
too poor.

More: [Devices and links](03e-devices-and-links.md).

## Kinematics

```kdl
kinematics "cartesian" {
    max-velocity 50
    max-accel 500
    x "stepper-x"
    y "stepper-y"
    z "stepper-z"
}
```

`kinematics` says what kind of machine this is and gives each stepper
its *role*. On a cartesian printer the roles are `x`, `y` and `z`. The
extruder's motor is not here: the toolhead names it. The names on the right are the `stepper` nodes that
follow.

`max-velocity` and `max-accel` limit the toolhead, in mm/s and mm/s².
No move runs faster, whatever the G-code asks for. The values here are
low, as suits the first runs of a printer.

More: [Kinematics](03f-motion.md#kinematics).

## The steppers

```kdl
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
    run-current 0.58
    max-current 0.8
    invert-direction #true
}
stepper "stepper-z" motor="main:Z" {
    rotation-distance 8
    microsteps 16
    run-current 0.58
    max-current 0.8
    invert-direction #false
}
stepper "extruder" motor="main:E" {
    rotation-distance 33.5
    microsteps 16
    run-current 0.65
    max-current 0.8
    invert-direction #true
}
```

A `stepper` describes one motor. `motor="main:X"` puts it on the driver
that the SKR's board file calls `X`. The file has a fourth stepper,
`stepper-y`, which is the same as `stepper-x` on `main:Y`.

`rotation-distance` is how far the axis travels for one turn of the
motor, in mm. The X and Y belts run on 20-tooth pulleys with a 2 mm
pitch, which gives 40. This printer's Z is driven by a belt through a
5:1 reduction, which gives 8. For the extruder the value is the length
of filament fed per turn, and it was found by measuring 100 mm of
filament.

`run-current` is the motor's current in amperes. The board file says
that the SKR's drivers are TMC2209s with 0.11 Ω sense resistors, so
Kiseki can set the current itself and the config needs no more than the
number. `max-current` is the motor's rating, and Kiseki refuses a
`run-current` above it.

`invert-direction` turns the motor the other way. It depends on how the
motor is wired, and is found by trying: jog each axis a short way before
the first homing and see which way it moves.

More: [Steppers](03f-motion.md#steppers).

## The toolhead

```kdl
toolhead "t0" {
    heater "hotend"
    part-fan "fan2"
    extruder {
        stepper "extruder"
        max-velocity 10
        max-accel 500
        max-extrude-only-velocity 10
        max-extrude-only-accel 500
        instantaneous-velocity 1
        filament-diameter 1.75
        nozzle-diameter 0.4
        min-extrude-temp 170
    }
}
```

The toolhead puts together the parts that print: the heater that melts
the filament, the fan that cools the print, and the extruder. The heater
and the fan are nodes of their own, further down; the toolhead names
them. `M104` sets the toolhead's heater, and `M106` without `P` its part
fan, here `fan2`.

The `extruder` block names the extruder's motor, the stepper `extruder`,
and holds its limits: one pair for the filament's speed during a printing
move, and one pair for a move that only extrudes or retracts.
`min-extrude-temp` is the temperature below which Kiseki refuses to
extrude. This block is also where pressure advance and firmware
retraction are set. The example uses neither.

More: [The toolhead](03f-motion.md#the-toolhead).

## The axes

```kdl
axis "x" {
    position-min 0
    position-max 235
    endstop "main:X-STOP" trigger="high"
    homing {
        direction "min"
        speed 10
        second-speed 2
        retract 5
    }
}
```

An `axis` describes one direction of the toolhead's travel. It is named
`x`, `y` or `z`. `position-min` and `position-max` are the limits of
travel, and Kiseki refuses a move beyond them.

`endstop` names the switch the axis homes against: the input that the
board file calls `X-STOP`. `trigger="high"` says that the input reads
high when the switch is pressed.

`homing` says how the axis finds its endstop. The X endstop is at the
low end of the axis, `direction "min"`. The axis approaches it at
10 mm/s, backs off 5 mm, and approaches again at 2 mm/s for an exact
reading. The Y axis is written the same way, with `main:Y-STOP`.

The endstop belongs to the axis, not to a stepper. On a printer with two
Z motors, both stop on the one Z endstop.

The Z axis differs:

```kdl
axis "z" {
    position-min 0
    position-max 250
    endstop eddy-probe="probe"
    max-velocity 5
    max-accel 100
    homing {
        direction "min"
        speed 5
        retract 2
        xy-position 117.5 117.5
    }
}
```

Its endstop is not an input but the eddy probe named `probe`, which is
declared further down. The axis has limits of its own, `max-velocity 5`
and `max-accel 100`, far below the toolhead's.

`xy-position` is where the probe's coil goes before Z homes. After X and
Y have homed, the toolhead stands in a corner with the coil off the bed,
so Z homing first moves the coil over the middle of the bed.

More: [Axes](03f-motion.md#axes), [Endstops](03f-motion.md#endstops)
and [Homing](03f-motion.md#homing).

## The probe

```kdl
i2c-bus "ldc-i2c" from="eddy:LDC-I2C-BUS"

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
    calibrate {
        height 5
        step 0.1
        speed 2
    }
}

probing {
    speed 50
    scan-height 2.5
}
```

These three nodes set up the probe.

The Eddy USB's board file already describes the sensor, under the name
`LDC`, and the I2C bus it is on, `LDC-I2C-BUS`. The config takes both with
`from=`. The bus must be declared even though the board file knows it: a
device's firmware opens only the buses that the config declares.

In the `eddy-probe` node, the first five lines are settings of the
sensor chip, and they are the right ones for this board. `offset` is
where the coil sits relative to the nozzle: 40 mm to the left and 10 mm
in front. `home-trigger-height` is the height above the bed at which the
probe stops the Z descent; Z then backs off by `retract`. `calibration-xy` and the `calibrate` block say where and
over what range of heights the probe is calibrated, which you do once
before Z can home.

`probing` holds the settings for measuring the bed at a point. With an
eddy probe the toolhead travels with the coil at `scan-height` above the
bed and reads the height there, without descending.

This config has no `bed-mesh` node, so the printer measures single
points but does not compensate for an uneven bed.

More: [The eddy probe](03h-probes-and-bed-levelling.md#the-eddy-probe),
[A probe on its own board](03h-probes-and-bed-levelling.md#a-probe-on-its-own-board-the-btt-eddy-usb)
and [Probing](03h-probes-and-bed-levelling.md#probing).

## The heaters

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "epcos-b57560g104f"
    min-temp 0
    max-temp 275
    max-target 220
    control "bang-bang" { hysteresis 2; }
}
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "epcos-b57560g104f"
    min-temp 0
    max-temp 120
    max-target 70
    control "bang-bang" { hysteresis 1; }
}
```

A `heater` joins a heater output of a board to a thermistor input of the
same board. The toolhead names `hotend`, so `M104` sets it and it gets
the safety limits of a hotend. The name `bed` matters: `M140` sets the
heater called `bed`, with a bed's limits.

`sensor-type` names the thermistor. The pull-up resistor it is read
through comes from the board file.

The three temperatures are the heater's limits. `max-temp` is where the
board itself shuts the heater down. `max-target` is the highest target
Kiseki accepts, and must be below `max-temp`. A reading below `min-temp`
counts as a broken sensor. The targets here are low, for first runs.

`control "bang-bang"` switches the heater fully on and off around the
target, 2 °C either side for the hotend. It needs no tuning, which makes
it the method to start with.

```kdl
temperature-sensor "coil" sensor="eddy:TH0" {
    sensor-type "ntc-100k-3950"
}
```

A `temperature-sensor` is a thermistor without a heater. This one is the
thermistor beside the probe's coil, on the second device.

More: [Heaters](03g-heaters-fans-and-lights.md#heaters).

## The fans

```kdl
fan "fan0" output="main:FAN0" {
    heater "hotend"
    on-above 50
}
fan "fan2" output="main:FAN2"
```

A `fan` puts a fan on one of a board's PWM outputs. The first is the
fan that cools the hotend's heat sink. It is bound to the hotend: it
runs whenever the hotend is above 50 °C, and the board enforces that by
itself. The second has no block, so G-code sets it with `M106` and
`M107`. It is the part cooling fan: the toolhead names it as its
`part-fan`, so `M106` without `P` sets it.

More: [Fans](03g-heaters-fans-and-lights.md#fans).

## The macros

```kdl
gcode-macro "PA_TOWER" group="calibration" {
    description "Pressure-advance tower: single-wall square, advance rises with Z"
    param "START" type="number" default=0 min=0 max=2 description="Pressure advance at the first layer, s"
    ...
    gcode """
        ...
        """
}
```

The rest of the file, more than half of its lines, is macros. A
`gcode-macro` defines a G-code command of your own: its name, its
parameters and a body of G-code. This file defines `PA_TOWER`, which
prints a test tower for tuning pressure advance, and the commands of
the ringing tower, which finds the frequencies for input shaping.

A config needs no macros. The ringing-tower macros work on any printer,
and you can copy them into your own config as they stand. The defaults
of `PA_TOWER` suit a bowden extruder.

More: chapter 12, [Macros](12-macros.md).

## What the config leaves out

The file has no node for several things that Kiseki supports, because
this printer does not have them or does not use them yet: a bed mesh, Z
tilt, input shaping, pressure advance, firmware retraction, LEDs, an
accelerometer. A node that is absent turns its feature off. The
[overview](03a-configuration-overview.md) lists them all.

## Checking it

`ks-printer check` loads the config and its board files, and prints what
it understood:

```sh
ks-printer check --config configs/printers/ender3-skr-mini-eddy.kdl
```

```text
printer configs/printers/ender3-skr-mini-eddy.kdl: Cartesian kinematics, max velocity 50 mm/s, max accel 500 mm/s^2
  machine: release drivers after never Faulted, real-time relay priority requested
  device main: board btt-skr-mini-e3-v3.0 (hash 5177c7892f5dcbef), link usb (USB device `jv4d97r6md1r`), host-loss timeout 5 s, image build hash 015c094436e09981
    board file: configs/printers/../boards/btt-skr-mini-e3-v3.0.board.kdl
  device eddy: board btt-eddy-usb (hash 0078a7bd5489a25a), link usb (USB device `eddy`), host-loss timeout 5 s, image build hash 01a4144012d1698e
    board file: configs/printers/../boards/btt-eddy-usb.board.kdl
  stepper stepper-x (x): main:X (motor 0), 80.000 usteps/mm, inverted, TMC2209 0.58 A
  ...
  axis X: 0..235 mm, max 50 mm/s, 500 mm/s^2, endstop main:X-STOP (input 0) trigger high pull none (board default), homes Min at 0 (10 mm/s then 2 mm/s, retract 5 mm)
  ...
  axis Z: homes against eddy probe probe
  eddy-probe probe: ldc1612 at 0x2a channel 0 on eddy:LDC-I2C-BUS (SCL GPIO21, SDA GPIO20), 400 kHz, internal pull-ups off, f_REF 12000000 Hz, 250.0 samples/s (RCOUNT 3000), trigger at 2 mm, homing speed limit 10.00 mm/s, coil offset X-40 Y-10
  heater hotend: main:HE0 (heater 1), sensor main:TH0 (ADC 0) epcos-b57560g104f on 4700 Ω pull-up, 0..275 °C, bang-bang ±2 °C, 0.53 °C/code at max-temp
  ...
  fan fan0: main:FAN0 (fan 0), on with heater hotend above 50 °C
  fan fan2: main:FAN2 (fan 2)
```

The summary shows what the two files add up to. The line for
`stepper-x` gives 80 microsteps per mm, worked out from the rotation
distance and the microsteps. The line for the hotend shows the 4700 Ω
pull-up, which the config never mentions: it comes from the board file.

[Checking a config](03d-your-own-printers-file.md#checking-a-config)
explains the command and its errors.

## Making it your own

To run this config on your own Ender 3, do not edit the file. Write a
file of your own that includes it and gives what differs on your
machine, which is at least the device ids:

```kdl
format-version 1
include "printers/ender3-skr-mini-eddy.kdl"

device "main" { link "usb" id="my-ender"; }
device "eddy" { link "usb" id="my-eddy"; }
eddy-probe "probe" { offset x=-38 y=-12; }
```

[Your own printer's file](03d-your-own-printers-file.md) explains how
such a file works. The next steps are to build the firmware for each
device ([Building firmware](04-building-firmware.md)), write it to the
boards ([Flashing](05-flashing.md)) and calibrate the probe
([Calibration](09-calibration.md)).
