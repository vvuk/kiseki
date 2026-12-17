# 3h. Probes and bed levelling

This page describes how a printer measures its bed: the two kinds of
probe, the `probing` node that says how one point is measured, and the
two procedures built on it, `bed-mesh` and `z-tilt`. Read
[Motion](03f-motion.md) first; a probe is the endstop of the Z axis.
The snippets come from
`configs/printers/ender3-skr-mini-test-fixture.kdl` unless the text says
otherwise.

## Kinds of probe

Kiseki knows two kinds of probe, and the Z axis homes against one of
them.

An *eddy-current probe* measures the distance to a metal bed with a
coil, without touching it. It has a node of its own, `eddy-probe`, and
the Z axis names it with `endstop eddy-probe="..."`.

A *switch probe* is a switch that closes when it touches the bed, such
as a nozzle that presses on a sensor or a probe pin on a lever. It is an
ordinary endstop on a board input, and has no node of its own.

Z has one endstop, so a printer homes, meshes and levels with the one
kind of probe that its Z axis names.

## The eddy probe

Kiseki supports the LDC1612 sensor. In the test config the probe is
wired to the SKR's `EXP1` header and is Z's endstop:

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

`i2c-bus` declares the bus the sensor is on, by its two pins; see
[Buses](03e-devices-and-links.md#buses).

In the `eddy-probe` node, `chip` gives the sensor's I2C address and
channel, and `reference-clock` the frequency of the clock on the coil
board. `offset` is the position of the coil's centre relative to the
nozzle. `home-trigger-height` is the height above the bed at which the
probe stops the Z descent; Z then backs off by `retract`. `calibrate` sets the range and the steps of the
calibration, which you run once before Z can home; see
[Calibrating the eddy probe](09-calibration.md#calibrating-the-eddy-probe).
The other values, and the reasoning behind them, are in
[`docs/eddy-probe.md`](../eddy-probe.md).

A printer has one `eddy-probe`.

## A probe on its own board: the BTT Eddy USB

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
    calibrate { height 5; step 0.1; speed 2; }
}

temperature-sensor "coil" sensor="eddy:TH0" { sensor-type "ntc-100k-3950"; }
```

The board file already describes the probe, `LDC`, and its I2C bus,
`LDC-I2C-BUS`. `from="eddy:LDC"` takes the probe's settings from there, and
each child you write replaces the board's value. The bus must still be
declared and named with `bus=`, because the device opens only a bus the
config declares. To change the bus speed or the pull-ups, put them on
that same `i2c-bus` node; do not add a second one:

```kdl
i2c-bus "ldc-i2c" from="eddy:LDC-I2C-BUS" { speed-khz 100; internal-pull-ups #true; }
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

## A switch probe

A switch probe is written as the Z axis's endstop, on the board input
its switch is wired to, with a `probe-offset` beside it. From
`configs/printers/trident-manta-ebb36.kdl`, whose nozzle is the probe:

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

`probe-offset` is the position of the probe relative to the nozzle, in
mm. The bed mesh and Z tilt need it, to know where on the bed each
reading was taken. `position` is the Z position at the moment the switch
closes. Here the switch closes 0.2 mm after the nozzle touches the bed,
so the trigger is at −0.2 and Z 0 is the touch.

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
* A switch probe uses `lift`, the height it travels at and starts each
  descent from. The default is 5.

Writing the other one, or both, is an error. Each procedure checks that
its readings stay inside the calibration: the bed mesh and Z tilt when
the config loads and again when they run, `probe-at` when it runs.

### The travel guard

With an eddy probe, the coil watches the bed while the toolhead travels
between points. A travel stops, and the command is refused, when the bed
comes closer to the nozzle than a *guard height*. Two `probing` settings
shape it. `guard-slope` is the bed slope it must cover, in percent, 2.5
by default. `guard-height` is the nearest the bed may come, in mm. Each
move uses the larger of the two. The defaults need no line in the
config.

If your `scan-height` cannot cover the slope, the config is refused and
the message says which `scan-height` would. For the Ender 3 with the
Eddy USB, 2.5 % fits `scan-height 2.5`, and 3 % needs 2.65.
`guard-height "off"` turns the guard off and leaves the nozzle
unprotected against a bed that is out of level. Use it only when clips,
screws or magnets under the sheet stop the travels falsely.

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
upper layers of a print are flat.

A bed mesh needs Z to home on the probe at an `xy-position`. The mesh is
zero at that point. How to run it:
[Z tilt and bed mesh](09-calibration.md#z-tilt-and-bed-mesh).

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
[Z tilt and bed mesh](09-calibration.md#z-tilt-and-bed-mesh).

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
