# 3h. Probes and bed levelling

This page describes how a printer measures its bed: the `probing` node
that says how one point is measured, and the procedures built on it,
`bed-mesh`, `z-tilt` and `quad-gantry-level`. Read [Motion](03f-motion.md) first; a probe is
the endstop of the Z axis. The snippets come from
`configs/printers/ender3-skr-mini-test-fixture.kdl` unless the text says
otherwise.

## Kinds of probe

Z has one endstop, and a printer homes, meshes and levels with the one
kind of probe that its Z axis names. Each kind has a page that says how
to set it up:

| probe | in `axis "z"` | page |
|---|---|---|
| an eddy-current probe, which measures the distance to a metal bed without touching it | `endstop eddy-probe="..."` | [Eddy probe](13a-eddy-probe.md) |
| a load cell, which feels the nozzle touch the bed | `endstop load-cell="..."` | [Load cell](13b-load-cell.md) |
| a switch that the bed triggers | `endstop "main:..."` with a `probe-offset` | [Endstops and switch probes](13c-endstops-and-switch-probes.md#a-switch-probe) |

## Probing

```kdl
probing {
    speed 100
    scan-height 2.5
    samples 2
    settle-ms 50
    dwell-ms 100
    sample-tolerance 0.01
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
* A switch probe or a load cell uses `lift`, the height it travels at and
  starts each descent from. The default is 5.

Writing the other one, or both, is an error. Each procedure checks that
its readings stay inside the calibration: the bed mesh and Z tilt when
the config loads and again when they run, `probe-at` when it runs.

With an eddy probe, the coil also watches the bed during the travels and
stops one that would come too close. `guard-slope` and `guard-height`
set how close; see
[The eddy travel guard](13a-eddy-probe.md#the-eddy-travel-guard).

## Bed mesh

```kdl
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

`bed-mesh` defines the grid of points on the bed, in bed coordinates,
where the probe reads. `min` and `max` are two opposite corners of the
grid, and `count` the number of points along X and Y. `max-range`
refuses a mesh whose highest and lowest points differ by more. Between
`fade-start` and `fade-end` the compensation fades out, so that the
upper layers of a print are flat. With an eddy probe, `method "scan"`
reads each row in one move ([Scanning the
bed](11-calibration.md#scanning-the-bed)).

A bed mesh needs Z to home on the probe at an `xy-position`. The mesh is
zero where homing found the bed: at that point, or within `random-distance`
of it. How to run it:
[Z tilt and bed mesh](11-calibration.md#z-tilt-and-bed-mesh).

## Z tilt

A printer whose bed rides on three or more Z lead screws, each with its
own motor, can level the bed by turning the motors separately. A printer
whose X gantry is lifted at its two ends by two Z motors, each on its own
driver, can make the gantry parallel to the bed the same way. The
`z-tilt` node gives the position of each screw, its *pivot*, and the
points to probe:

```kdl
z-tilt {
    pivot "z-front-left" -52.12 -32.11
    pivot "z-rear" 150.66 344.10
    pivot "z-front-right" 351.20 -33.17
    point 10 40
    point 150 240
    point 290 40
    tolerance 0.025
    max-iterations 5
    ...
}
```

There is one `pivot` for each Z stepper, by the stepper's name, and at
least as many `point` lines as Z motors. This example is from
`trident-manta-ebb36.kdl`, with a switch probe, `sovol-sv06-ace.kdl` one
with two Z motors, and `configs/sim/trident-eddy.kdl` one with an eddy
probe.

With two Z motors only the gantry's tilt along its length is corrected.
If the bed itself slopes from front to back, or is twisted, that stays;
a bed mesh covers it. Give both pivots the same Y, and put the probe
points on one line along the gantry, at that Y or any other, with one
near each end. Points at different Y are refused unless there are three
or more that span the bed front to back as well (at least 20 mm). Z tilt
then also measures the bed's front-to-back slope, leaves it out of the
correction, and with an eddy probe refuses a slope steeper than
`guard-slope` (2.5 % by default). How to run it:
[Z tilt and bed mesh](11-calibration.md#z-tilt-and-bed-mesh).

With a switch probe or a load cell, the probe touches the bed at each
point. With an eddy probe, it reads each point without touching, at `scan-height`, and
the coil measures at the point plus the probe's `offset`. Z must then
home at an `xy-position`.

Three limits in `z-tilt` bound what Z tilt may do. `max-correction` is
the most it moves one motor in one round, `max-total-correction` the
most it moves one motor over a whole run, and `max-skew` caps the
*racking*, how far the screws may stand out of level with each other.
The Trident's config sets them to 2, 4 and 4 mm. Every limit and its
default is under "Z tilt" in [`docs/config.md`](../config.md).

### A bed far off level

A bed that needs more than `max-correction` at one screw is levelled in
*coarse steps*, as long as its whole need stays within
`max-total-correction` and `max-skew`. With three pivots that is at most
two thirds of `max-skew` at one screw, and with two pivots half of it:
with `max-skew` at twice `max-correction` or less, as in
`sovol-sv06-ace.kdl`, two motors take no coarse steps, and the summary
says so. The coarse steps park the nozzle over the middle of the pivots,
which must lie inside the X and Y limits; otherwise coarse steps are
off, and the check's summary says why.
`coarse #false` in `z-tilt` turns them off. If your limits allow a bed
that one probing pass cannot read, the summary says so as well; such a
bed is refused when you run Z tilt.

### Z tilt with an eddy probe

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
  there. With two Z motors that check also allows for the bed sloping
  across the gantry by up to `guard-slope`. With probe points at more
  than one Y, Z tilt measures that slope and refuses a steeper bed before
  turning the motors. With every point at one Y it cannot, so level the
  bed itself front to back to within that slope.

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

## Quad gantry level

Some CoreXY printers have a fixed bed and a gantry that hangs from four Z
motors, one at each corner. Such a gantry can tilt, and it can also twist,
with two opposite corners high and the other two low. The
`quad-gantry-level` node describes it. It takes the place of `z-tilt`; a
config with both is refused.

```kdl
bed-bounds {
    min 0 0
    max 350 350
}
quad-gantry-level {
    gantry-min -10 -10
    gantry-max 360 360
    front-left "z1"
    back-left "z2"
    back-right "z3"
    front-right "z4"
}
```

`gantry-min` and `gantry-max` are the front left and the back right corner
of the gantry, at the places where the motors carry it. Give them in the
same coordinates as the nozzle's X and Y. They may lie outside the bed.
Measure them to within a few millimetres.

The next four lines name the Z stepper at each corner. Front is where Y is
lowest, left is where X is lowest. Before the first homing, run
`STEPPER_BUZZ STEPPER=z1` for each of the four: that motor's own corner
must go up first, then down.

The probe measures near each corner of the bed, 15 mm inside
[`bed-bounds`](03f-motion.md#bed-bounds). `margin` changes that distance.
Where the toolhead cannot bring the probe so far out, it measures at the
nearest place it can reach. `ks-printer check` prints the four points. To
choose them yourself, write four `point X Y` lines. A `point` here is where
the probe measures.

These settings have defaults that suit most printers:

| setting | default | meaning |
|---|---|---|
| `tolerance` | 0.02 mm | The run is done when the four heights agree within this. It cannot be smaller than `sample-tolerance` in `probing`. |
| `max-correction` | 1 mm | The most one corner moves in one correction. |
| `retries` | 10 | The most corrections in one run. |
| `travel-height` | 10 mm | How high the nozzle travels before the bed has been measured. |
| `max-depth` | 5 mm, less for a switch probe that triggers low | How far off the expected bed a corner may be at first. |

If your gantry sags further than `max-depth` while the motors are off,
level it roughly by hand before you home, or raise `max-depth`, and
`travel-height` with it. `travel-height` has to be at least 1 mm more than
`max-depth`, counted from the height at which the probe triggers.

A gantry further out than `max-depth` can bring the nozzle to the bed
when the probe triggers low. So if you see that it sags that far, level it
roughly by hand first.

On a gantry far out of level the bed under the nozzle can be higher than
under the probe. A switch probe that triggers low would then find the bed
after the nozzle does. So a `max-depth` that is too large for the probe's
trigger height is refused, and the message says how much fits. Without a
`max-depth` line Kiseki chooses what fits, up to 5 mm. `ks-printer check`
prints it. Such a probe also needs its
[trigger height](13c-endstops-and-switch-probes.md#setting-the-trigger-height),
the `position` of the Z homing, before it can level.

A switch probe, a load cell or an eddy probe can level a gantry. An eddy
probe takes less time. It goes down to look for the bed once at each
point. After that it follows the bed at `scan-height` and reads each point
as it arrives.

With an eddy probe the probe points are where the coil goes. When the coil
is far from the nozzle, a large `retries`, `max-correction` or
`travel-height` is refused when the config is loaded: on a gantry that far
out of level the nozzle could reach the bed before the coil sees it. The
message says which setting to lower.

How to run it:
[Quad gantry level](11-calibration.md#quad-gantry-level). Every rule is
under "Quad gantry level" in [`docs/config.md`](../config.md).
