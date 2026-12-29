# 13c. Endstops and switch probes

An *endstop* is what an axis moves against to find its position. The
simplest one is a switch. A *switch probe* is a switch that the bed
triggers, such as a nozzle that presses on a sensor, or a probe pin on a
lever. It homes Z like any endstop, and it can also measure the bed.

This page covers both. How an axis approaches its endstop is set in the
axis's [`homing`](03f-motion.md#homing).

## What you need

A switch, or a sensor with a switching output, on an input of one of the
printer's boards. Any input that the board breaks out will do. The
switch may be on another board than the motors it stops.

A probe that needs a command before it can be used, such as a servo arm
or a BLTouch, is not supported.

## An endstop switch

The endstop belongs to the axis, not to a stepper. An axis with several
motors homes all of them against its one endstop.

```kdl
axis "x" {
    endstop "main:X-STOP" trigger="high"
    ...
}
```

| part | meaning |
|---|---|
| `"main:X-STOP"` | The input: one the board file names, a header pin (`main:EXP1.8`) or a chip pin (`main:@PC14`). |
| `trigger=` | The level that means "pressed", `"high"` or `"low"`. |
| `pull=` | Optional: `"up"` or `"down"` turns on a pull resistor in the chip, for a switch on a pin that has none on the board. |

No firmware needs to be built when you add or change a switch.

### Checking it

Check every switch before the first homing. In the web interface, open the
**Advanced** view of the Toolhead panel, hold a switch down and press
**Read** beside **Endstops**. In a terminal:

```sh
ks endstops
```

```text
endstop X (main:X-STOP, MCU pull none (board default), board pull up): low -> open
endstop Y (main:Y-STOP, MCU pull none (board default), board pull up): low -> open
```

Hold each switch down in turn and read again. The switch you press must show
`TRIGGERED`, and the others `open`. If it is the other way round, change
`trigger`. If nothing changes, the switch is on another input or a wire is
broken.

With the wrong `trigger`, homing either refuses to start, because the
switch "stays triggered", or drives the axis into the far end of its
travel.

On some boards a jumper connects an endstop input to a stepper driver.
For a switch the jumper must be off, and the config must say so; see
[Jumpers](03e-devices-and-links.md#jumpers).

## A switch probe

A switch probe is the endstop of the Z axis with a `probe-offset` beside
it. This is from `configs/printers/trident-manta-ebb36.kdl`, whose nozzle
is the probe:

```kdl
axis "z" {
    endstop "tool:ENDSTOP-PB6" trigger="high"
    probe-offset x=0 y=0
    homing {
        direction "min"
        position -0.2
        speed 5
        second-speed 2
        retract 3
        xy-position 150 100
    }
}
```

| setting | what it means |
|---|---|
| `probe-offset x= y=` | Where the probe is relative to the nozzle, in mm. Without it Z homes, but the bed mesh, Z tilt and `probe-at` do not work. |
| `position` | Where Z is at the moment the switch triggers. |
| `xy-position` | Where the toolhead goes before Z homes. The probe must be over the bed there. |

### Setting the trigger height

`position` is the number to get right. Here the switch closes 0.2 mm
after the nozzle touches the bed, so it triggers at Z −0.2, and Z 0 is
the touch. For a probe that triggers before the nozzle reaches the bed,
`position` is positive: the height of the nozzle at that moment.

To find it:

1. Home Z, then lower the nozzle in small steps, with the jog buttons of the
   Toolhead panel, until a sheet of paper just drags under it. The nozzle is
   now one paper thickness, about 0.1 mm, above the bed.
2. Compare the Z position shown with that thickness. If it shows 0.25,
   the bed is 0.15 mm higher than Kiseki believes. If it shows −0.05, the
   bed is 0.15 mm lower.
3. Correct `position` by the difference: subtract 0.15 in the first case,
   add 0.15 in the second. Then reload the config and home again.

Z cannot go below the axis's `position-min`, so set that a little below
`position`. The Trident's is −0.5.

For a last correction while a first layer prints, use the Z offset in the
**Live tune** panel, which sets the
[live G-code offset](14b-supported-gcode.md#the-live-g-code-offset). To keep
it, change `position` by the opposite amount: an offset of −0.05 means that
you add 0.05.

> **Warning:** Set the offset back to 0 with `SET_GCODE_OFFSET Z=0` after
> you change `position`. It survives a reload, and otherwise the
> correction counts twice, which can press the nozzle into the bed.

### Measuring the bed

With a `probe-offset`, [Z tilt](11-calibration.md#z-tilt),
[the bed mesh](11-calibration.md#bed-mesh) and
[`probe-at`](11-calibration.md#measuring-one-point) lower the probe onto
the bed at each point. These settings of the
[`probing`](03h-probes-and-bed-levelling.md#probing) node apply:

| setting | default | what it means |
|---|---|---|
| `lift` | 5 mm | The height of the travels between points. Every descent starts here. |
| `probe-speed` | 5 mm/s | The speed of the descent. It may not exceed the Z homing speed. |
| `samples` | 1 | How many times each point is measured. |
| `sample-tolerance` | 0.01 mm | How far the measurements of one point may differ. |

To see how well a probe repeats, set `samples` to 5 and run `ks probe-at`
a few times. It prints each measurement and their spread.

## Commands

| command | what it does |
|---|---|
| `ks endstops` | Shows the state of every endstop now. |
| `G28`, `ks home` | Homes the axes against their endstops. |
| `ks probe-at X Y`, `PROBE` | Measures the bed at one point. |
| `Z_TILT_ADJUST` | Levels the bed with the Z motors. |
| `QUAD_GANTRY_LEVEL` | Levels a gantry that hangs from four Z motors. |
| `BED_MESH_CALIBRATE` | Measures the bed mesh. |

## When something goes wrong

| what you see | what to do |
|---|---|
| The switch "stays triggered" | `trigger` is the wrong way round, the switch is stuck, or its wire is broken. Check with `ks endstops`. |
| The axis "does not back off again" | The switch still reads triggered after an earlier homing backed off. Check it as above. If the axis really is on its switch, move it off by hand or with `FORCE_MOVE`, then home. |
| The axis runs into the end of its travel | The switch did not trigger. Use `ks estop`, then check the wiring and `trigger`. |
| The axis moves away from the switch | `direction` in `homing` or `invert-direction` in the stepper is wrong. |
| `ks endstops` says that a reading means nothing | The input has no pull resistor. Add `pull="up"` or `pull="down"`. |
| The samples of a point differ by more than `sample-tolerance` | The probe is loose or dirty, or it needs a slower `probe-speed`. Raise the tolerance only if the probe cannot do better. |
| The first layer is too high or too low everywhere | Correct `position`. |
