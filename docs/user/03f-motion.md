# 3f. Motion

This page describes the nodes that make the printer move: `kinematics`,
which names the machine's geometry; `stepper`, one for each motor;
`toolhead`, with its extruder; and `axis`, with its endstop, its homing and its input
shaper. Read
[Boards and printers](03-printer-configuration.md#boards-and-printers)
first. The snippets come from
`configs/printers/ender3-skr-mini-test-fixture.kdl` unless the text says
otherwise.

Three kinds of node work together here, and it helps to keep them apart:

* A *stepper* is a motor on a driver. It knows how far the motor moves
  its load per turn, and nothing about the printer's shape.
* The *kinematics* say how the steppers combine to move the toolhead,
  by giving each stepper a role.
* An *axis* is a direction the toolhead moves in: X, Y or Z. It has
  travel limits and an endstop. On a cartesian printer each axis has a
  stepper of its own. On a CoreXY printer the X and Y axes are moved by
  two belt motors together, and neither motor belongs to one axis.

## Kinematics

```kdl
kinematics "cartesian" {
    max-velocity 200
    max-accel 2000
    x "stepper-x"
    y "stepper-y"
    z "stepper-z"
}
```

`kinematics` names the machine's geometry and gives the steppers their
*roles*. A cartesian printer has the roles `x`, `y` and `z`. A CoreXY
printer has `a`, `b` and `z`, where `a = x + y` and `b = x - y`. The
extruder's motor has no role here: the toolhead names it
([The toolhead](#the-toolhead)). Stepper names are free, but must differ from every
other name in the file, so the examples call them `stepper-x` and so on.
Every stepper takes exactly one role.

`max-velocity` and `max-accel` limit the toolhead, in mm/s and mm/s².
`square-corner-velocity` is the speed at which the toolhead takes a
90° corner, 5 mm/s by default.

## Steppers

```kdl
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
    run-current 0.58
    max-current 0.8
    invert-direction #false
}
```

In a `stepper`:

* `motor=` is the board's stepper driver.
* `rotation-distance` is the travel in mm for one turn of the motor. A
  GT2 belt on a 20-tooth pulley gives 40.
* `microsteps` is the driver's microstepping, 16 by default.
* `run-current` is the driver's RMS current in amperes. It may not exceed
  `max-current`, which you set to the motor's rating.
* `invert-direction` turns the motor the other way. Check it with a short
  jog before the first homing.

A motor with other than 200 full steps per turn gives
`full-steps-per-rotation`. `hold-fraction` is the current of a motor at
rest as a fraction of `run-current`, 0.5 by default. `driver-mode` is
`"stealthchop"`, the default, or `"spreadcycle"`. Every key and its
range is under "Kinematics and steppers" in
[`docs/config.md`](../config.md).

### Driver modules in sockets

The SKR Mini E3 has its TMC2209 drivers soldered on, and the board file
says so. On a board with driver sockets, such as the Octopus or the
Manta, the board file cannot know what is plugged in. The stepper names
the module, with its sense resistor:

```kdl
stepper "z1" motor="main:MOTOR2" {
    rotation-distance 8
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
```

| module | meaning |
|---|---|
| `driver "tmc2209" sense-ohm=0.11` | A TMC2209 module. Kiseki sets its current over the socket's own line. |
| `driver "tmc5160" sense-ohm=0.075 bus="drivers"` | A TMC5160 module on an SPI bus, which the config declares with [`spi-bus`](03e-devices-and-links.md#buses). It cannot home sensorless. |
| `driver "plain"` | A driver with STEP and DIR only. Its current is set on the module, and the stepper takes no current keys. |

The modules are built into the device's firmware. After you change one,
build and flash the image again.

### Several motors on one role

A role can take several steppers, `z "z-left" "z-right"`. They form a
*motor group*: the host always gives them the same steps. A group's
steppers must be on one device and have the same microsteps per mm, that
is full steps × microsteps ÷ rotation distance. They may differ in
`invert-direction`, driver and current. A config that breaks these rules
is refused.

To run the motors as independent motors instead, without those rules,
write `group=#false` on the role: `z "z-left" "z-right" group=#false`.
This holds for every role, and for the extruder's `stepper` line in the
toolhead: two extruder motors with different gearing need it too.

Only the `precise-ring` step output sends a group as one stream of steps,
and `ks-fw` builds the group into that device's image. On every other
step output the motors of a group run as independent motors, so nothing
changes for them. `ks-printer check` notes a group that its device's step
output does not use, and gives the step rates either way.

## The toolhead

```kdl
toolhead "t0" {
    heater "hotend"
    part-fan "part"
    extruder {
        stepper "extruder"
        max-velocity 50
        max-accel 3000
        max-extrude-only-velocity 40
        max-extrude-only-accel 3000
        instantaneous-velocity 1
        filament-diameter 1.75
        nozzle-diameter 0.4
        min-extrude-temp 170
        // pressure-advance 0.04
        retraction {
            length 5
            speed 35
        }
    }
}
```

The toolhead is the part that lays down filament: its extruder, the
heater that melts the filament and the fan that cools the print. It
names the heater and the fan, which are written as their own nodes
([Heaters, fans and lights](03g-heaters-fans-and-lights.md)), and holds
the extruder.

* `heater` is the hotend. `M104` and `M109` set it, whatever its name.
  An extruder needs one.
* `part-fan` is the fan that `M106` and `M107` set when they have no
  `P`. It is optional; without it, `M106` needs `P`. It must be a fan you
  set by hand, not one that a heater or the motors switch.
* A toolhead may have a number, `tool=0`; with one toolhead it is 0 and
  can be left out. Name it `t0`, or any name; a name like `t2` must match
  its number.

A config holds one toolhead. Kiseki does not change tools yet, so a
config with a second toolhead is refused; `remove toolhead "name"` in
your printer's file takes one out of a config you include.

A role `e` in `kinematics`, or an `extruder` node of its own outside a
toolhead, is refused, with the `toolhead` block to write instead built
from your config's names (its heater, its extruder stepper and its part
fan).

### The extruder

`stepper` names the extruder's motor (two names for an extruder driven
by two motors). The other settings are its limits. `max-velocity` and
`max-accel` apply while the extruder turns during a printing move, and
the `max-extrude-only-` pair during a retraction or a purge.

### Cold extrusion

Kiseki refuses to extrude while the toolhead's heater is below the
extruder's `min-extrude-temp`, 170 °C unless you set it, or once the
heater's target has been turned down below that temperature.
[Safety and limits](02-safety-and-limits.md) describes the rule
in full. `allow-cold-extrusion #true` on the extruder turns the check
off, for running the extruder with no filament loaded.

### Pressure advance

Pressure advance pushes the extruder ahead of the filament speed, by
`pressure-advance` seconds times that speed. It is off unless you set it.
Typical values are 0.02 to 0.08 for a direct drive extruder and 0.3 to 1
for a bowden tube. While it is on, moves run slightly below the
extruder's limits to leave room for it.
`pressure-advance-smooth-time` (0.04 s by default) is the window over
which the advance is averaged. You can change both at run time with
`SET_PRESSURE_ADVANCE` or `M900`. To find the value, print the
[pressure-advance tower](12-macros.md#pressure-advance-tower).

### Firmware retraction

The `retraction` block says what `G10` and `G11` do, for a slicer that
retracts with them:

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

## Axes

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

A printer has three `axis` nodes, named `x`, `y` and `z`.
`position-min` and `position-max` are the axis's travel limits. An axis
can also have its own `max-velocity` and `max-accel` below the
kinematics' limits; the example's Z axis has `max-velocity 5`.

## Endstops

An axis homes against one *endstop*, of one of three kinds:

| endstop | homes against |
|---|---|
| `endstop "main:X-STOP" trigger="high"` | A switch on a board input. Any input the board breaks out will do: a named input, a header pin (`main:EXP1.8`) or a raw pin (`main:@PC14`). `pull="up"` or `"down"` sets the chip's pull resistor. |
| `endstop stall="stepper-x" threshold=80` | The stall output of the stepper's TMC2209: [sensorless homing](#sensorless-homing). |
| `endstop eddy-probe="eddy"` | An [eddy-current probe](03h-probes-and-bed-levelling.md#the-eddy-probe). Z only. |

The endstop is written in the axis, not in a stepper. An axis with
several motors homes all of them against its one endstop.

`trigger` is the input level that means "pressed". Check it before the
first homing: the console's `endstops` command shows `open` for a released
switch and `TRIGGERED` for a pressed one. With the polarity the wrong way
round, homing either refuses because the switch "stays triggered" or
drives the axis into the far end of its travel.

## Homing

`homing` says how the axis finds its endstop. `direction` is the end the
endstop is at. The axis approaches at `speed`, backs off by `retract`,
and approaches again at `second-speed` for an exact reading.
`second-approach #false` skips the second approach. `position` is the
axis position at the endstop, when that is not the end of the travel.

For Z, `xy-position` is the point the toolhead moves to before Z homes,
which is where a probe must be over the bed. With an eddy probe and no
`xy-position`, Z homes wherever the toolhead stands, so the coil must
already be over the bed. A bed mesh needs `xy-position`.
The move there runs at `xy-speed`, by default the slower of X's and Y's
homing speeds.

`hop` moves the axis before every homing that includes it, before
anything else of that homing moves. `hop 5` on Z lifts the nozzle 5 mm
first, so a nozzle resting on the plate is not dragged across it while X
and Y home and the toolhead travels to `xy-position`. When Z is homed the
lift stops at `position-max`. When Z is not homed the lift is blind: a Z
already at the top of its travel drives into its end for those 5 mm.

## Sensorless homing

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
switched off at once, and the machine faults.

### Finding a threshold

`STALLGUARD_TUNE AXIS=X` moves the axis at the homing speed and current,
reads the driver's stall value during the move, and prints the lowest,
highest and mean readings with a suggested `threshold`, a quarter of the
lowest reading. Home a few times at that value and adjust it. The axis
is unhomed afterwards.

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

## Input shaping

Input shaping reduces ringing on X and Y. It is set in the axis:

```kdl
axis "x" {
    input-shaper "mzv" frequency=40 damping=0.1
}
```

`input-shaper` takes the type, `zv`, `mzv` or `zvd` (`mzv` is a good
default), the axis's resonant frequency in Hz, and the damping ratio,
which defaults to 0.1. Homing and probing moves are never shaped.

To find the frequency, print the ringing tower described in
[Macros](12-macros.md#ringing-tower); its `RINGING_RESULT` command
prints the `input-shaper` line for you. With an accelerometer you can
measure it instead; see
[Measuring resonances](09-calibration.md#measuring-resonances).
`SET_INPUT_SHAPER` changes the shaper at run time. A change made inside a
print job lasts until the job ends.
