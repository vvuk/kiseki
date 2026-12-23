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

1. **Heaters**, if you want model or PID control for a heater. Run
   [`heater calibrate`](#heaters) once per heater, with the heater cold.
2. **The eddy probe**, if Z homes with one. The probe cannot home Z until
   it is [calibrated](19a-eddy-probe.md#calibrating-the-eddy-probe).
3. **Z tilt**, if the bed is carried by three or more Z motors, or the
   gantry by two. Run
   [`Z_TILT_ADJUST`](#z-tilt-and-bed-mesh) at the start of each print.
4. **Bed mesh**, if the bed is not flat enough to print without one. Run
   [`BED_MESH_CALIBRATE`](#bed-mesh) at the start of a print, after Z
   tilt.
5. **Input shaping**, with an accelerometer if the printer has one
   ([Accelerometer](19e-accelerometer.md#measuring-resonances)); otherwise with the
   ringing tower.
6. **Pressure advance**, with the pressure-advance tower.

The ringing tower and the pressure-advance tower are test prints made by
macros, and [Macros](12-macros.md) describes both.

The procedures differ in where their result goes. The eddy probe
calibration, the load cell's delay, a heater's calibration and an input
shaper you apply are saved by the printer, in the config's *saved data*: a file
`<printer>.saved-data.kdl` beside the printer config, loaded after it, so
that its values win. Under `--sim` the file is
`$TMPDIR/kiseki-sim-<printer>.saved-data.kdl` instead. You never have to
edit it, though you may. There is nothing to paste. A value you read off a
test print (the towers) you write into your config yourself. The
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

*Reading the result.* At the end it prints what it measured. On
the simulated Ender 3:

```text
calibrating hotend at 210 °C (several minutes; abort ends it with the heater off)
[heater-calibrate] heater-calibrate: measuring the starting temperature (5 s)
[heater-calibrate] heater-calibrate: start 22.0 °C; heating at full power to 134.8 °C
[heater-calibrate] heater-calibrate: reached 134.8 °C after 50 s; coasting
[heater-calibrate] heater-calibrate: holding 134.8 °C for 60 s
[heater-calibrate] heater-calibrate: holding 134.8 °C for 60 s with the fan at full
done in 195 s (778 samples, rms 0.039 °C/s); heater "hotend" now runs with this, saved to /home/pi/printer.saved-data.kdl:
    control "model" { gain 607; time-constant 230; dead-time 1.7; fan-loss 0.51; ambient 22; fan "part"; }
```

`gain` is how far above room temperature, in °C, full power would hold
the heater. `time-constant` is how quickly it responds, in seconds, and
`dead-time` is the lag of its sensor, in seconds. `fan-loss` is how much
more heat the heater loses with the fan at full than in still air: 0.51
means 51 % more. `rms` says how closely the model follows the measured
heating rate.

*Keeping it.* The result is saved in the
[saved data](03d-your-own-printers-file.md#saved-data) and the heater uses
it from then on, also after a restart. The heater is off at the end. If
the file cannot be written, the calibration is refused before it heats.
If the save fails at the end, `ks` says why, prints the result and exits
1, and the heater keeps the control it had.

*What it refuses.* A heater that is not cold and steady is refused with
"calibration needs a steady reading to start from (let the heater cool
down)". A target above `max-target`, an unknown fan and a fan set by a
rule are refused before anything heats. While the calibration runs, its
heater and its fan cannot be set by any other command. `ks abort` ends it
and leaves the heater off. A fault or an emergency stop ends it too. A
run that is ended saves nothing, unless the stop comes just as it
finishes: then the result may be saved, with the heater off. A target
that was still waiting in the queue when the run ended is dropped.
[`docs/thermal.md`](../thermal.md), "Calibration (model identification)",
describes the fit.

### PID instead of a model

`control "pid"` is the control most printer firmware uses. It holds a
temperature about as steadily as the model. It does not know the fan, so
the temperature dips a little when the fan starts, and Kiseki cannot
notice a sensor that reads wrong. Prefer the model for a hotend.

```sh
ks heater calibrate hotend 210 --pid
```

Give the temperature you print at. The heater heats up to it, then
switches between full power and off around it until the swings are even,
a few minutes in all. The first swing goes a few degrees past the target,
more with a slow sensor. If that reaches `max-temp` the board shuts the
heater down, so leave room below it. The heater may start warm. It takes no fan. On the simulated
Ender 3:

```text
calibrating hotend at 210 °C (several minutes; abort ends it with the heater off)
[heater-calibrate] heater-calibrate: heating to 210.0 °C, then switching around it until the swing is even
[heater-calibrate] heater-calibrate: cycle 1: 12.5 s, swing 4.3 °C
[heater-calibrate] heater-calibrate: cycle 2: 11.0 s, swing 3.5 °C
[heater-calibrate] heater-calibrate: cycle 3: 11.0 s, swing 3.4 °C
[heater-calibrate] heater-calibrate: cycle 4: 11.3 s, swing 3.5 °C
more aggressive (Ziegler-Nichols: recovers sooner, overshoots more; `ks heater apply hotend --aggressive` uses them):
    control "pid" { kp 0.2208; ki 0.039847; kd 0.306; }
done in 134 s (period 11.1 s, swing 3.5 °C); heater "hotend" now runs with this, saved to /home/pi/printer.saved-data.kdl:
    control "pid" { kp 0.1673; ki 0.006861; kd 0.294; }
```

The last line is saved and in force, as for a model. It hardly
overshoots. If the temperature then sags too long when the fan starts, try
the more aggressive gains from the same measurement:

```sh
ks heater apply hotend --aggressive
ks heater apply hotend               # back to the standard ones
```

Each saves its gains and uses them at once. The heater must be off, and it
is refused during a print. It takes the heater's latest calibration: after
a restart of the daemon, a reconnect or a reload that changed the config,
calibrate again. The gains are for a duty of 0 to 1; gains from another
firmware do not fit. Do not lower `kp` far below the measured value: a
weak control heats at part power, at which Kiseki cannot tell that the
sensor has come loose. The config refuses a `kp` below 0.05 times
`max-power`.

## Calibrating the eddy probe

An eddy probe cannot home Z until it has been calibrated. The probe's own
page says when and how:
[Calibrating the eddy probe](19a-eddy-probe.md#calibrating-the-eddy-probe).

A load cell needs no calibration. An optional measurement of its delay
makes it more exact; see
[Calibrating the delay](19b-load-cell.md#calibrating-the-delay).

## Z tilt and bed mesh

A bed carried by several Z motors can be levelled by the motors
themselves: Kiseki measures the bed at one point near each motor and turns
each motor by the difference. That is *Z tilt*. A bed that is level but
not flat is followed by a *bed mesh*: a grid of measured heights that
later moves follow.

Both need a Z probe, a switch, a load cell or an eddy probe, and X, Y and Z homed. The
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
run at 50 mm/s, so that a stop by the
[travel guard](19a-eddy-probe.md#the-eddy-travel-guard) keeps X and Y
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

On the web page, the **Bed mesh** tool of the **Calibrate** tab does it
step by step ([Bed mesh](07-web-interface.md#bed-mesh)). The **Bed mesh**
panel, for any tab, draws the mesh and has the same buttons
([The Dashboard](07-web-interface.md#the-dashboard)).

### Scanning the bed

With an [eddy probe](19a-eddy-probe.md), `BED_MESH_CALIBRATE METHOD=scan`
measures without stopping: the toolhead runs along each row of the grid in
one move and reads the bed on the way. This saves the most time on a grid
with many points in a row. It works together with `MESH_MIN` and
`MESH_MAX`, and with `ADAPTIVE=1`.

To scan every time, also with `G29` and the buttons of the web page, set
it in the config:

```kdl
bed-mesh {
    // min, max, count and the rest as before
    method "scan"
    scan-speed 50     // mm/s along a row
}
```

`METHOD=static` then stops at every point for one run. A faster
`scan-speed` leaves fewer readings for each point, and Kiseki refuses one
that leaves too few. The points of a row are reported together when the row
is done.

The scan is as strict as the static mesh. When a reading is missing, too
noisy, or does not see the bed, the run stops, says where, and keeps the
mesh held before it. Before you rely on it, measure the same bed with both
methods and compare them with `ks mesh`.

### Probing only where the print goes

Put `BED_MESH_CALIBRATE ADAPTIVE=1` in the slicer's start G-code, after
`G28`. Before the job starts, Kiseki reads the whole file and finds the
box around every extruding move. The mesh then covers only that box, at
the spacing of the configured grid. The box is first grown on every side by
10 % of its size: 4 mm on the left and right of a print 40 mm wide.
`ADAPTIVE_MARGIN=5` grows it by 5 mm on every side instead, and
`ADAPTIVE_MARGIN=0` not at all.

```text
bed-mesh: print area X196.0..244.0 Y134.5..200.5 (the file's extruding moves, margin 10 %)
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

With an eddy probe, a travel between points can end with "travel stopped
by the eddy travel guard"; see
[The eddy travel guard](19a-eddy-probe.md#the-eddy-travel-guard).

## Measuring resonances

Input shaping needs the frequency at which each axis rings. With an
accelerometer Kiseki measures it in about a minute per axis and suggests
an `input-shaper` line for the config:

```sh
ks resonance check x       # says what it would do; moves nothing
ks resonance measure x
```

[Accelerometer](19e-accelerometer.md#measuring-resonances) describes the
sensor, the measurement and how to read its result. Without a sensor,
print the [ringing tower](12-macros.md#ringing-tower) instead.
