# 9. Calibration

A printer described correctly in its config still has a few numbers that
only a measurement can give: how quickly each heater warms, what the eddy
probe reads at each height, how the bed lies under the nozzle, and at
what frequency each axis rings. This chapter describes the measurements
Kiseki makes for you. It assumes that the daemon is running and that you
know the `ks` command ([Running Kiseki](06-running-kiseki.md)).

## What to calibrate, and in what order

Not every printer needs every procedure. Take them in this order, and
skip the ones that do not apply:

1. **Heaters**, if you want the model controller for a heater. Run
   [`heater calibrate`](#heaters) once per heater, with the heater cold.
2. **The eddy probe**, if Z homes with one. The probe cannot home Z until
   it is [calibrated](#calibrating-the-eddy-probe).
3. **Z tilt**, if the bed is carried by three or more Z motors, or the
   gantry by two. Run
   [`Z_TILT_ADJUST`](#z-tilt-and-bed-mesh) at the start of each print.
4. **Bed mesh**, if the bed is not flat enough to print without one. Run
   [`BED_MESH_CALIBRATE`](#bed-mesh) at the start of a print, after Z
   tilt.
5. **Input shaping**, with an accelerometer if the printer has one
   ([Measuring resonances](#measuring-resonances)); otherwise with the
   ringing tower.
6. **Pressure advance**, with the pressure-advance tower.

The ringing tower and the pressure-advance tower are test prints made by
macros, and [Macros](12-macros.md) describes both.

Of the procedures in this chapter, only the eddy probe calibration has
been tested on a printer so far.
[Hardware status](14-hardware-status.md) records the others.

The procedures differ in where their result goes. The eddy probe
calibration is saved by the printer, in the config's *saved data*: a file
`<printer>.saved-data.kdl` beside the printer config, loaded after it, so
that its values win. Under `--sim` the file is
`$TMPDIR/kiseki-sim-<printer>.saved-data.kdl` instead. You never have to
edit it, though you may. The other procedures print a line or a block of
config text, and you paste it into your config yourself. The
[config reference](../config.md#board-and-include-search), "Saved data",
describes the file in full.

Most of these procedures can also be run from the **Calibrate** tab of the
web interface ([The Calibrate tab](07-web-interface.md#the-calibrate-tab)).

## Heaters

*What it is for.* A heater controlled by a model holds its temperature
more closely than bang-bang control, and lets Kiseki notice a sensor that
reads wrong. The model needs four figures for the heater: its gain, its
time constant, the lag of its sensor and, optionally, how much a fan
cools it. `heater calibrate` measures them.

*What you need.* A cold heater, a target temperature at or below the
heater's `max-target`, and, if a fan blows on the heater, the name of that
fan. The fan must be one you set by hand: a fan driven by a `with-motors`
or `cool` rule, or linked to a heater, is refused.

*The steps.*

```sh
ks heater calibrate hotend 210 part
```

The calibration takes several minutes and prints each phase as it
starts. It reads the starting temperature for 5 s, heats at full power to
60 % of the way to the target, lets the heater coast for half the heating
time, then holds that level for at least 60 s. With a fan named, it holds
the level once more with the fan at full. The safety rules of the
firmware and the host stay active throughout.

*Reading the result.* At the end it prints the block for the config. On
the simulated Ender 3:

```text
calibrating hotend at 210 °C (several minutes; abort ends it with the heater off)
[heater-calibrate] heater-calibrate: measuring the starting temperature (5 s)
[heater-calibrate] heater-calibrate: start 22.0 °C; heating at full power to 134.8 °C
[heater-calibrate] heater-calibrate: reached 134.8 °C after 50 s; coasting
[heater-calibrate] heater-calibrate: holding 134.8 °C for 60 s
[heater-calibrate] heater-calibrate: holding 134.8 °C for 60 s with the fan at full
done in 195 s (778 samples, rms 0.039 °C/s); put this in heater "hotend":
    control "model" { gain 607; time-constant 230; dead-time 1.7; fan-loss 0.51; ambient 22; fan "part"; }
```

`gain` is how far above room temperature, in °C, full power would hold
the heater. `time-constant` is how quickly it responds, in seconds, and
`dead-time` is the lag of its sensor, in seconds. `fan-loss` is how much
more heat the heater loses with the fan at full than in still air: 0.51
means 51 % more. `rms` says how closely the model follows the measured
heating rate.

*Keeping it.* Paste the `control "model"` line into the heater's node in
your config, then `ks reload`. The result is not saved for you.

*What it refuses.* A heater that is not cold and steady is refused with
"calibration needs a steady reading to start from (let the heater cool
down)". A target above `max-target`, an unknown fan and a fan set by a
rule are refused before anything heats. While the calibration runs, its
heater and its fan cannot be set by any other command. `ks abort` ends it
and leaves the heater off. A fault or an emergency stop ends it too.
[`docs/thermal.md`](../thermal.md), "Calibration (model identification)",
describes the fit.

## Calibrating the eddy probe

*What it is for.* An eddy probe measures the distance to the bed as a
frequency. The calibration records the frequency at each height above the
bed, so that the probe can home Z and measure the bed. It must be done
before the first Z homing, and again whenever the probe's chip settings
in the config change.

*What you need.* X and Y homed, and the nozzle clean: you will lower it
until it just touches the bed.

*The steps.* You mark Z = 0 by hand, and the printer does the rest.

```sh
ks home x y            # turns the motors on first if they are released
ks eddy start          # moves the coil to the calibration X/Y; Z is not homed
ks force-move z=-5     # move down ...
ks force-move z=-0.6   # ... until the nozzle just touches the bed
ks eddy accept         # this position is Z = 0: sweep, fit, save
ks home z
```

`eddy start` moves the toolhead to the config's `calibration-xy` and opens
a *calibration session*. `eddy accept` takes the present position as
Z = 0. The printer then lifts Z to the top of the calibrated range (5 mm
by default) and reads the probe at every 0.1 mm on the way down. It fits
a curve to the readings and saves it.

> **Warning:** `force-move` moves blind. Each move goes exactly as far as
> you type, and nothing stops it at the bed. Use small steps near the bed.

*Reading the result.*

```text
this position is Z = 0; up to the top, then sampling every height on the way down
51 points 0.000..5.000 mm, 3005098..3062101 Hz, fit RMS 0.0009 mm (largest 0.0025 mm); written to /tmp/kiseki-sim-ender3-skr-mini-test-fixture.saved-data.kdl
```

The fit's RMS error should be a few thousandths of a millimetre. `ks eddy
status` shows the calibration and a reading taken now.

*Keeping it.* The calibration is written to the saved data. It records
the chip settings it was made with. If you change `drive-current` or
another chip setting, the probe counts as not calibrated until you
calibrate again, and the config check warns. A file
`<printer>.eddy-probe.kdl` from an older version is no longer read.

The probe has no temperature compensation. What it reads at a given
height drifts as the coil and the bed warm up, so a probe calibrated
cold reads differently over a hot bed. Calibrate with the bed at the
temperature you print at, and home Z at that temperature too.

*What it refuses.* While a session is open, X and Y moves, homing and
prints are refused. `ks eddy abort` ends the session without saving.
Releasing the motors ends it too (`M84`, `ks disable`, a fault), and so
does the printer config's `idle-timeout` when the session sits that long
with nothing moving
([Releasing an idle printer](03e-devices-and-links.md#releasing-an-idle-printer)).
`eddy start` checks first that the saved data can be written, and refuses
when it cannot.

On the web page, the **Calibrate** tab guides you through the same steps,
with buttons for the Z moves
([The Calibrate tab](07-web-interface.md#the-calibrate-tab)). Its first
step also has **Home X Y** and **Move to centre**, which moves X and Y to
the middle of their limits (Z stays) so you can look at the head over the
bed; it needs X and Y homed, the printer idle and the page's values live.
Start then moves the coil to `calibration-xy` as `eddy start` does.

[`docs/eddy-probe.md`](../eddy-probe.md), "Calibration", describes the
fit and its checks.

## Z tilt and bed mesh

A bed carried by several Z motors can be levelled by the motors
themselves: Kiseki measures the bed at one point near each motor and turns
each motor by the difference. That is *Z tilt*. A bed that is level but
not flat is followed by a *bed mesh*: a grid of measured heights that
later moves follow.

Both need a Z probe, a switch or an eddy probe, and X, Y and Z homed. The
config's `z-tilt` and `bed-mesh` nodes say where to probe
([Probes and bed levelling](03h-probes-and-bed-levelling.md)).

### Measuring one point

`ks probe-at X Y` measures the bed under the probe with the nozzle at X,
Y. It moves to the point, measures and prints the result:

```text
probe at X150.000 Y125.000 (nozzle X150 Y100, switch probe): bed z=-0.0420 mm, samples -0.0418 -0.0422, spread 0.0004 mm
```

`bed z` is the height of the bed there relative to the point where Z
homing measured it. A positive value means the bed is higher, closer to
the nozzle. The eddy probe reads at the `probing` node's `scan-height`
without coming down further. `probe-at` refuses, before it moves, a
`scan-height` at which readings could fall outside the calibration.

### Z tilt

`Z_TILT_ADJUST` probes the bed and levels it with the Z motors. It
repeats until the spread is small enough, then homes Z again:

```text
z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=0.1095, X150.0 Y240.0 z=0.0698, X290.0 Y40.0 z=-0.1702 -> spread 0.2797 mm
z-tilt: round 1 corrections: z-front-left +0.1391 mm, z-rear +0.1250 mm, z-front-right -0.2641 mm
z-tilt: probe pass 1 (switch probe): X10.0 Y40.0 z=-0.0036, X150.0 Y240.0 z=-0.0040, X290.0 Y40.0 z=-0.0040 -> spread 0.0003 mm
z-tilt: done after 1 round(s), spread 0.0003 mm; total ...; Z homed again
```

Each `z` is the height of the bed at that point, relative to where Z
homing measured it, with + meaning higher. The X and Y printed are where
the probe measured. With a Z homing `position` other than 0, `z` is the
trigger height minus that `position`.

With an eddy probe as the Z endstop the run looks the same. On the
simulated eddy Trident, whose coil reads 20 mm behind the nozzle without
touching the bed:

```sh
ks-printer exec --config configs/sim/trident-eddy.kdl --sim --sim-start 150,150,10 \
    --sim-bed-tilt 0.2,0.001,-0.0005 M17 G28 Z_TILT_ADJUST
```

```text
z-tilt: probe pass 0 (eddy probe): X10.0 Y60.0 z=0.1179, X150.0 Y260.0 z=0.0780, X290.0 Y60.0 z=-0.1615 -> spread 0.2794 mm
z-tilt: round 1 corrections: z-front-left +0.1391 mm, z-rear +0.1247 mm, z-front-right -0.2637 mm
z-tilt: probe pass 1 (eddy probe): X10.0 Y60.0 z=-0.0051, X150.0 Y260.0 z=-0.0052, X290.0 Y60.0 z=-0.0057 -> spread 0.0006 mm
z-tilt: done after 1 round(s), spread 0.0006 mm; total ...; Z homed again
```

After the corrections, Z homes again at the homing point, because the
bed moved there too. If that homing fails, Z is left unhomed. With the
eddy probe, a point where the bed lies outside what the calibration covers
at `scan-height` is refused with "level it by hand first", and any
corrections the run has made are undone first.

### A bed further off level

A correction larger than `max-correction` is not made in one step. When
the whole correction still fits within `max-total-correction` and
`max-skew`, Z tilt first takes *coarse steps* of at most `max-correction`
each. It parks the nozzle over the middle of the pivots for each step,
and checks afterwards that the bed moved as the configured pivots
predict. Then it homes Z again and levels as usual. Here is the switch
Trident with its rear 2 mm high (`--sim-bed-tilt 0,0,-0.01035`):

```text
z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=-0.6211, X150.0 Y240.0 z=1.4487, X290.0 Y40.0 z=-0.6212 -> spread 2.0700 mm
z-tilt: coarse step 1 (77 % of the need, more than max-correction): z-front-left -0.9956 mm, z-rear +2.0000 mm, z-front-right -1.0044 mm
z-tilt: probe pass after coarse step 1 (switch probe): X10.0 Y40.0 z=-0.1996, X150.0 Y240.0 z=0.2778, X290.0 Y40.0 z=-0.1992 -> spread 0.4774 mm
z-tilt: coarse step 1 check: the bed moved as the pivots predict within 0.0004 mm (limit 0.5400 mm)
z-tilt: within max-correction after 1 coarse step(s); Z homed again (reference corrected by -0.0003 mm); normal rounds from pass 0
z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=-0.1436, X150.0 Y240.0 z=0.3341, X290.0 Y40.0 z=-0.1434 -> spread 0.4777 mm
z-tilt: round 1 corrections: z-front-left -0.2988 mm, z-rear +0.5997 mm, z-front-right -0.3009 mm
z-tilt: probe pass 1 (switch probe): X10.0 Y40.0 z=-0.0172, X150.0 Y240.0 z=-0.0175, X290.0 Y40.0 z=-0.0172 -> spread 0.0003 mm
z-tilt: done after 1 coarse step(s) and 1 round(s), spread 0.0003 mm; total z-front-left -1.2944 mm, z-rear +2.5997 mm, z-front-right -1.3053 mm; Z homed again
```

If the bed moves differently from the prediction, the step is undone and
the run stops with a message about the pivots; Z stays homed. The usual
causes are pivots in the wrong order or the wrong place, and a motor that
runs the wrong way. With the eddy probe, the travels after a coarse step
run at 50 mm/s, so that a stop by the travel guard (below) keeps X and Y
homed and the undo can run.

A bed that needs more than the limits allow is refused before any Z motor
moves. The message says how far to turn each screw by hand. Release the
motors, turn the screws, then home with `G28` and run Z tilt again.
`z-tilt { coarse #false }` turns coarse steps off.

### Bed mesh

`BED_MESH_CALIBRATE` (or `G29`, or `ks mesh calibrate`) probes the grid
of the config's `bed-mesh` node and applies the result to every later
move. `BED_MESH_CLEAR` (or `ks mesh clear`) drops it, and `ks mesh` shows
the mesh held. The correction fades out between the heights `fade-start`
and `fade-end`.

`BED_MESH_CALIBRATE MESH_MIN=120,80 MESH_MAX=180,120` measures only the
rectangle you name. Outside the measured area, moves use the values at its
edge.

The mesh is relative to the Z reference it was measured against, so
homing Z discards it. It is held but not applied while any axis is
unhomed, and it is never saved. Measure it at the start of each print,
after `G28` and Z tilt. A run that fails applies nothing and keeps the
mesh held before it.

On the web page, the **Bed mesh** panel draws the mesh and has buttons for
**Measure mesh** and **Level Z**
([The Dashboard](07-web-interface.md#the-dashboard)).

### Probing only where the print goes

Put `BED_MESH_CALIBRATE ADAPTIVE=1` in the slicer's start G-code, after
`G28`. Before the job starts, Kiseki reads the whole file and finds the
box around every extruding move. The mesh then covers only that box, at
the spacing of the configured grid. `ADAPTIVE_MARGIN=5` grows the box by
5 mm on every side.

```text
bed-mesh: print area X200.0..240.0 Y140.0..195.0 (the file's extruding moves, margin 0 mm)
bed-mesh: measuring X185.0..255.0 Y117.5..217.5, 2 x 3 points (configured 5 x 5 over X10..290 Y40..240)
```

Three things to know:

* Purge lines, skirts and brims extrude, so they count. A purge line along
  the front edge stretches the box to it.
* Moves inside macros that the file calls are not seen. For the same
  reason, set `M82` or `M83` and `G90` or `G91` in the slicer's start
  G-code itself, not only inside a start macro.
* When the print area is not known, the whole configured region is
  measured and a note says why. This happens on the console, in a macro
  job, in a file without extruding moves, and after a `G92 X` or `G92 Y`
  that follows `G28`. The print never stops for this reason.

### The eddy travel guard

With an eddy probe, the low moves of probing and homing watch the bed
under the coil. These are the move across to a point (`probe-at`,
`Z_TILT_ADJUST`, `BED_MESH_CALIBRATE`), the move down to `scan-height`
before it, and the move of Z homing to its `xy-position`. If the bed under
the coil comes within the *guard height*, the motors stop at once and the
command is refused:

```text
probing at X150 Y0 (eddy probe at X150 Y20): travel stopped by the eddy travel guard: the bed came within 1.00 mm of the nozzle's level under the coil at X150 Y42.906 (nozzle X150 Y22.906), 2.00 mm higher than at the homing point; stopped at X150 Y22.181 (3.7 ms after the trigger), reading 0.98 mm there; Z lifted to 6. Level the bed by hand first. X and Y stopped abruptly at 200 mm/s (more than 50 mm/s) and are no longer homed: home X Y.
```

The printer does not fault: the machine stays ready, and Z is lifted.
What you do next depends on the message:

* A stop at 50 mm/s or less keeps the axes homed. A faster stop may lose
  steps, so the axes that stopped are no longer homed: home them again
  (`G28 X Y`) before the next move. The Ender 3 probes at 50 mm/s.
* A stop during Z homing fails the homing after it has moved, so X, Y and
  Z are all unhomed. Level the bed, then home all axes with `G28`.
* When the message says to raise Z first, do that before you home. Z
  could not be lifted, and the nozzle may be only a fraction of a
  millimetre above the bed. Homing X and Y is not watched by the guard.

With Z unhomed, the guard lifts Z blind, without checking the top of its
travel, at most once until Z homes again. After that a stop leaves Z where
it stopped, and a Z homing whose coil already reads close to the bed is
refused before it moves ("Z did not move"). Raise Z yourself then, with
`FORCE_MOVE Z=<mm>` or by hand with the motors released, until the eddy
probe reads well above the bed. This keeps repeated homing attempts from
walking an unhomed Z into its top. The count is kept by the running
daemon: a restart of `ks-printer`, or a new connection to the printer,
allows one more blind lift.

**What the guard cannot see.** It sees only the bed under the coil, not
under the nozzle, and only metal: a clip or anything else that is not
metal is invisible to it. On a tilted bed the bed under the nozzle can be
higher than under the coil by the slope times the distance between them,
whichever way the toolhead moves. The guard height therefore comes from
two settings in the `probing` node: `guard-slope`, the bed slope it must
cover (default 2.5 %), and `guard-height`, the closest the bed may come
under the coil (default 1 mm, less when `scan-height` is low). The larger
of the two counts. With the defaults:

* **Ender 3 with the Eddy USB.** The coil is 40 mm left of the nozzle and
  10 mm in front of it. A bed tilted by up to 2.5 % in any direction is
  caught before the nozzle reaches it, on every guarded move. The guard
  height is 1.15 mm, and 1.19 mm on the way down to `scan-height`. Above
  2.5 % the nozzle can reach the bed first: level by hand, or raise
  `guard-slope` (3 % needs `scan-height 2.65`).
* **The simulated eddy Trident.** The coil is 20 mm behind the nozzle,
  probing travels run at 200 mm/s and homing travels at 300 mm/s. The
  guard covers up to 3.8 % in any direction.

The guard can also stop a move that would have been safe. On the Ender 3
a probing travel stops when the bed under the coil comes within 1.145 mm,
only 0.355 mm closer than the 1.5 mm at which a measurement is still
accepted. On a bed at the edge of what probing accepts, a bump, clip or
screw head between two points that stands higher than that stops the
travel, although both points would measure. Such a stop says that the bed
came within 1.15 mm, about 1.36 mm higher than at the homing point. Level
the bed better by hand, remove what is raised, or raise `scan-height`:
each 0.1 mm adds 0.1 mm of margin. The
[config reference](../config.md#probing), "False stops", has the detail.

> **Warning:** `guard-height "off"` turns the guard off. None of these
> moves is watched then, and a bed that has moved since homing (a screw
> turned by hand, a bed knocked) can be driven into the nozzle. Keep the
> guard on unless clips, screws or magnets under the sheet stop moves
> falsely.

Level the bed roughly by hand before the first probing. An eddy probe
whose readings fail during a guarded move stops the move and faults the
printer; fix the cause, then `ks recover`. The guard has not yet been
tested on a printer.

## Measuring resonances

*What it is for.* Input shaping needs the frequency at which each axis
rings. With an accelerometer on the toolhead, Kiseki measures it: it
shakes one axis through a range of frequencies for about a minute, reads
the sensor, and suggests an `input-shaper` line for the config. Without a
sensor, print the ringing tower instead ([Macros](12-macros.md)).

### What you need

* An ADXL345, or an ST LIS2DW12 at 800 or 1600 Hz, on a board with an
  STM32G0 or STM32F103 chip. The EBB36's ADXL345 and the Sovol Zero
  toolhead's LIS2DW12 on `SPI2-BUS` are two examples. Declare it in the
  config:

  ```kdl
  spi-bus "accel" from="tool:SPI2-BUS"     // the bus the sensor is on
  accelerometer "toolhead" from="tool:ADXL345" bus="accel"
  resonance-test {
      accel "toolhead" axes="x y"
      max-accel 6000
  }
  ```

  `configs/printers/sovol-zero.kdl` declares its toolhead's sensor, and
  `configs/sim/corexy-accel-ebb36.kdl` is an example for the simulator.
  The [config reference](../config.md#accelerometer-and-resonance-test)
  lists every setting.
* Firmware for that board built with the accelerometer
  ([Building firmware](04-building-firmware.md)).
* On a printer whose bed moves in Y, a sensor on the bed to measure Y. A
  sensor on the toolhead does not move with the bed. The Sovol SV06 ACE has
  one, wired to
  [its own computer](03e-devices-and-links.md#a-sensor-on-the-printers-own-computer);
  it needs no firmware. Its toolhead has a second one, for X, read by the
  toolhead's firmware.

### Check, then measure

Home the axis you measure, move the toolhead to the middle of the bed,
and raise Z well clear of the bed. Only the measured axis has to be
homed. Nothing checks Z for you.

```sh
ks resonance check x
```

```text
X: sweep 5 to 130 Hz in 62.7 s at up to 6000 mm/s², accelerometer `toolhead` on `tool` at 1600 Hz (answered, chip id 0xe5)
travel -5.01 to +0.00 mm from 150.00 and peak 30.5 mm/s (a stop at any moment included), 260 of 762 segments/s, smallest lobe 1.18 microsteps
```

The segment figures are the most segments per second the sweep sends to
one motor and what its board carries with 100 ms of motion queued (762
on a current image, 384 on an STM32F103 board, less when the link is
slower).

`check` moves nothing. It configures the sensor, which takes one exchange
with its board, so a missing or unplugged sensor is refused here. The
travel and the speed it prints are the worst case if the measurement is
stopped at any moment. A stop early in the sweep travels further than
the sweep itself: 5 mm instead of 2.6 mm on the default range. Then:

```sh
ks resonance measure x
ks resonance measure y
```

Each takes a little over a minute. The axis shakes and buzzes, rising in
pitch. The movement is small, up to a few millimetres at the start and
then hardly visible, and the toolhead ends where it began.

In the console, type the same words without `ks`. In upper case
(`RESONANCE ...`) the line is G-code and is refused: a G-code file or a
macro never starts a measurement.

| option | does |
|---|---|
| `--from HZ`, `--to HZ` | narrow the frequency range; keep the expected resonance inside it |
| `--max-accel MM/S2` | lower the acceleration |
| `--accel NAME` | use another sensor than the one `resonance-test` names for the axis |

The options can only narrow the range and lower the acceleration that the
config's `resonance-test` node allows. The sweep may use more acceleration
than your printing `max-accel`, but only if you raise `resonance-test
max-accel` yourself. With a low value the sweep is too small for the
motors and is refused, for example:

```text
X would move less than one microstep (0.0125 mm) above 40.8 Hz at resonance-test max-accel 500 mm/s²: set resonance-test max-accel to at least 5070 mm/s² to reach 130 Hz, or measure up to 40 Hz
```

High acceleration can make a motor skip steps without Kiseki noticing.
Home again after the first run at a new value.

### Reading the result

```text
X: resonance 48.0 Hz, damping 0.081, peak gain 6.3
type       Hz  damping  remaining  worst ±5%    length    corner
zv       47.9     0.08       <1 %        7 %   10.5 ms  0.052 mm  <- suggested
mzv      47.8     0.08       <1 %        4 %   15.7 ms  0.079 mm
zvd      47.9     0.08       <1 %       <1 %   20.9 ms  0.105 mm
40971 samples, 0 lost, 0 FIFO overflows, alignment within 1.6 ms, scale 1.00
put this in the config (or `resonance apply` to try it until restart):
axis "x" { input-shaper "zv" frequency=47.9 damping=0.08 }   // measured, remaining vibration under 1 %, at most 7 % if the resonances are up to 5 % off
```

This run is from the simulator, with `--from 20 --to 70`.

| column or line | meaning |
|---|---|
| resonance | each ringing frequency found, with its damping |
| remaining | the ringing predicted to remain after a corner, compared with no shaper |
| worst ±5% | the same if the real frequency is up to 5 % off |
| length, corner | how long the shaper is and how much it rounds a corner; shorter is better |
| `<- suggested` | the shortest shaper whose remaining and worst figures are both 10 % or less |
| "no shaper reaches the 10 % target" | none does; the one with the smallest worst case is suggested |
| "(poorly resolved)" | a resonance the fit cannot pin down; if the prediction is then unknown the output says so, and a test print decides |

The predicted remaining vibration is for the commanded motion. It does
not include the ringing that comes from moving in whole microsteps, which
no shaper removes. On the simulator that floor was about 27 % of a small
move's ringing at 16 microsteps, 7 % at 64 and 2 % at 256. Whether real
motors show it is not yet known.

### Keeping it

Paste the `input-shaper` line into the `axis` node of your config, then
`ks reload`. To try a shaper first without editing:

```sh
ks resonance apply x          # the suggested one
ks resonance apply x mzv      # or another type
```

`apply` sets the shaper now, until the daemon restarts, the config is
reloaded or the session reconnects. It never changes your config file,
and it is refused during a print. It uses the latest measurement of the
axis:

* If that measurement gave no result, because it was stopped or refused,
  `apply` is refused. It does not fall back to an older one; measure
  again.
* If the resonances were poorly resolved, no figure backs the suggestion
  and `apply` is refused. Judge the line that `resonance last` shows, and
  paste it yourself if you want it.
* If no shaper reaches the 10 % target, `apply` sets the best one and says
  that it is above the target, with its figures.

`ks resonance last` shows the results again. A result belongs to the
machine it was measured on, so the results are cleared when the config is
reloaded with a change, when the session reconnects and when the daemon
restarts. `last` and `apply` then say that the result was cleared.

### On the web page

The **Resonance** section of the **Calibrate** tab runs the same steps,
with a **Check** and a **Measure** button for each axis and a result
card that shows the table above and the config line.
[The Calibrate tab](07-web-interface.md#the-calibrate-tab) describes
it.

### Stopping it

* `ks abort`, from a second terminal, stops the shaking within about a
  second: 0.75 s at most at the low end of the range, 0.31 s at 130 Hz.
  The toolhead stays where the stop leaves it, up to about 5 mm from the
  start on the default range, and the message says how far. The motors
  stay homed, there is no fault, and there is no result. If the sweep had
  already finished, the message says so and the toolhead is back at its
  start. **Stop the measurement** on the web page does the same.
* `ks estop` stops everything at once. Run `ks recover` afterwards.
* Closing the client does not stop the measurement. It belongs to the
  daemon, and a second client sees it too.

Commands you send during a measurement wait and run afterwards, from
wherever the measurement left the toolhead. `clear-queue` drops them, and
`estop` cancels them. A print started during a measurement is refused;
one sent before the measurement began runs after it.

### If it refuses

| the message contains | do this |
|---|---|
| `not homed` | Home the axis. |
| `towards its maximum first`, `towards its minimum first` | The sweep, a stop during it and a 1 mm margin do not fit there. Move by the amount the message names. |
| `reaches … mm/s, above the velocity limit` | A stop early in the sweep is faster than the sweep itself (30.5 mm/s on the default range). Start higher, with the `--from` the message names; a lower `--max-accel` does not help. Or raise the axis's `max-velocity` if it is set very low. |
| `axis is too short` | Start higher, with the `--from` the message names. If it names none, the axis cannot be measured over that range. |
| `less than one microstep` | Raise `resonance-test max-accel`, or the `--max-accel` you gave, or lower `--to`, as the message says. |
| `did not answer its configuration` | The sensor is missing, unplugged, or not in the board's firmware. |
| `no accelerometer measures` | Name the sensor in `resonance-test`. |
| `may only narrow`, `may only lower` | The option goes beyond the config; change the config instead. |
| `above its max-accel` | Lower `resonance-test max-accel`. |
| `this firmware image has no accelerometer` | Build the board's firmware with the accelerometer. |
| `bus error`, `sent nothing for 500 ms` | Check the sensor's cable. |
| `do not follow the motion`, `follows the motion at only` | Check that the sensor is fixed firmly to what moves, and check the wiring. |
| `no resonance found between` | Widen the range. |
| `no usable response above` | Check the mounting, and try a higher `max-accel`. |
| `check the accelerometer's range setting` | If you narrowed the range, the resonance may simply lie above it: measure the full range. |
| `too many lost samples`, `cannot be lined up with the motion` | See "Sample rates on CAN" below. |
| `an eddy probe calibration session is open` | Run `eddy accept` or `eddy abort` first. |

### Sample rates on CAN

For a sensor on a CAN toolhead, use `sample-rate 1600` (the default) on a
1 Mbit/s bus and 800 on a 500 kbit/s bus. Those are the rates known to
fit. Above them, expect lost samples, or samples that arrive too late to
be lined up with the motion, and a refused measurement. The message then
names the rate that fits your bus, for example "set resonance-test
sample-rate to 800 (the highest rate known to fit a 500 kbit/s bus)".

### Recording an accelerometer at rest

`ks accel record` streams one accelerometer for a while and summarises
what arrived. Nothing moves, and the motors may be released. Use it to
check a sensor and its link before you measure.

```sh
ks accel record toolhead --rate 1600 --range 16 --seconds 60 rest.csv
```

| option | values | default |
|---|---|---|
| `NAME` | the accelerometer, named as in the config | |
| `--rate HZ` | 800, 1600 or 3200 (the LIS2DW12 has no 3200) | 1600 |
| `--range G` | 2, 4, 8 or 16 | 16 |
| `--seconds S` | above 0, at most 120 | 10 |
| `FILE` | write every sample and read to this CSV file | none |

A rate or range the device refuses is reported as refused, with the
device's reason: 3200 Hz on a LIS2DW12, a rate too fast for its CAN bus,
a wrong chip. `abort` ends a recording early and keeps what it has. A
recording is refused during a print, and while it runs every move, a
measurement and a print are refused. If the answer is lost because the
connection dropped, the recording is still kept: the API's `accel.data`
with `id` 0 reads the latest one.

The summary has these parts:

* **Configuration**: the chip and its id, the rate and range, how long it
  ran and how it ended.
* **Counts**: samples; batches by status (`ok`, `overflow`, `bus error`
  and so on); gaps in the sample indices, with the samples lost and how
  many of them the device dropped itself; the chip's FIFO overflows; and
  refused batches.
* **Per axis**: the mean and the RMS about the mean in g, which is the
  noise at rest; the lowest and highest raw word; and how many low bits
  are zero in every raw word. A LIS2DW12 shows 2, because its 14-bit
  words are left-justified.
* **Sample timing**: a fit of sample time over the whole stream and, when
  there were overflows, over each stretch between them. It is made of
  lines over a few seconds each, joined together, because a chip's rate
  can wander. For each fit it gives the mean of device ticks per
  sample and of the real rate in Hz, the reads used and
  those left out as late, the longest that a sample waited in the chip for
  the device to look (`spread`, about a sample period), and how far a
  sample's time can be off, in ticks and in milliseconds. That is 0.1 to
  0.4 ms for most chips, and up to half a sample period and 0.35 ms for
  one within 0.2 % of its nominal rate. With overflows, the fit over
  the whole stream is one line through all of it and says little.
* **Clocks**: each device's clock model uncertainty at the start, at the
  end and at most, with the time of the most, the accelerometer's device
  first. These are read every 50 ms during the recording.
* **Alignment bound**: computed as a measurement computes it, so that it
  can be compared with a refusal such as "bound 15.5 ms". It is the sum
  of three terms, which the line prints in ms: the worst sample's fit
  error, the accelerometer device's clock uncertainty at that sample,
  and the largest clock uncertainty among the devices whose motors move
  X or Y. A measurement refuses above 3 ms and names the larger term:
  "the timing fit" (the chip's rate changes too fast, or its reads came
  too irregularly) or "the clock model of device X". The motion devices'
  term is that of the time when motion was sent. The accelerometer
  device's can be lower than the most under "Clocks", because the clock
  answers of the next seconds tell more about a moment than those before
  it. The bound also has 0.14 ms for the time between the device's count
  of the samples and its first read, which nothing shows.

With a FILE, it also writes every sample, and every read that the fit
uses, as CSV with the columns `kind,index,tick,x,y,z,residual,late`:

| kind | index | tick | x, y, z | residual | late |
|---|---|---|---|---|---|
| `sample` | the sample's index from the start of the stream | device tick from its stretch's fit | raw words as the chip gave them | | |
| `read` | the index of the newest sample in the chip when the device looked | device tick of the read | | ticks from that sample to the look | `1` if left out as late |

A field is empty where there is no value: the `tick` of a sample, and the
`residual` and `late` of a read, in a stretch without a fit. The device
tick rate is in the summary, so ticks convert to seconds.
