# 11. Calibration

A printer described correctly in its config still has a few numbers that
only a measurement can give: how quickly each heater warms, what the eddy
probe reads at each height, how the bed lies under the nozzle, and at what
frequency each axis rings. This chapter describes the measurements Kiseki
makes for you. It assumes that the daemon is running
([Running Kiseki](06-running-kiseki.md)).

Most of them are in the **Calibrate** tab of the web interface, which goes
through each one step by step
([The Calibrate tab](07-web-interface.md#the-calibrate-tab)). The `ks`
commands here do the same from a terminal ([The ks tool](10-ks-tool.md)).

## What to calibrate, and in what order

Not every printer needs every procedure. Take them in this order, and
skip the ones that do not apply:

| | what | when you need it | in the web interface | command |
|---|---|---|---|---|
| 1 | [Heaters](#heaters) | for model or PID control | **Calibrate**, **Heaters** | `ks heater calibrate` |
| 2 | [Eddy probe](13a-eddy-probe.md#calibrating-the-eddy-probe) | if Z homes with one; it cannot home before | **Calibrate**, **Eddy probe** | `ks eddy start` |
| 2 | [Load cell delay](13b-load-cell.md#calibrating-the-delay) | optional, with a load cell | **Calibrate**, **Load cell** | `LOAD_CELL_CALIBRATE_DELAY` |
| 3 | [Z tilt](#z-tilt) | if several Z motors can level the bed or the gantry | **Calibrate**, **Bed mesh**, **Level Z** | `Z_TILT_ADJUST` |
| 4 | [Bed mesh](#bed-mesh) | if the bed is not flat enough without one | **Calibrate**, **Bed mesh** | `BED_MESH_CALIBRATE` |
| 5 | [Input shaping](#measuring-resonances) | to print fast without ringing | **Calibrate**, **Input shaper** | `ks resonance measure` |
| 6 | [Pressure advance](12-macros.md#pressure-advance-tower) | for sharp corners | the **Macros** panel, `PA_TOWER` | `ks print --run PA_TOWER` |

Z tilt and the bed mesh are measured at the start of each print, from the
slicer's start G-code. The others are measured once.

Their results are saved by the printer, in the config's
[saved data](03d-your-own-printers-file.md#saved-data), and used at once:
there is nothing to paste. Only a value that you read off a test print, such
as pressure advance, you write into your config yourself.

## Heaters

*What it is for.* A heater controlled by a model holds its temperature
more closely than bang-bang control, and lets Kiseki notice a sensor that
reads wrong. The model needs four figures for the heater: its gain, its
time constant, the lag of its sensor and, optionally, how much a fan
cools it. `heater calibrate` measures them.

**A heater calibrated by an earlier version.** A heater with `control
"model"` should be calibrated again after updating. An older calibration
can have a gain far too low, and the runaway rules then fault a healthy
print, sometimes some minutes after it has started.

*What you need.* A cold heater, with the bed off and cold for a hotend
(air that the bed has warmed counts as part of the heater), a target temperature at or below the
heater's `max-target`, and, if a fan blows on the heater, the name of that
fan. The fan must be one you set by hand: a fan driven by a `with-motors`
or `cool` rule, or linked to a heater, is refused.

*The steps.* In the web interface, open the **Calibrate** tab and its
**Heaters** tool. Choose the heater and **Model**, set the target and, if
there is one, the fan, and press **Calibrate**
([Heaters](07-web-interface.md#heaters)). Or in a terminal:

```sh
ks heater calibrate hotend 210 part
```

The calibration takes 10 to 25 minutes for a hotend and 20 to 45 for a bed,
and prints each phase as it starts. It reads the starting temperature for 5
s, heats at full power to 60 % of the way to the target and lets the heater
coast. Then it holds that level until the power that takes no longer
changes. With a fan named, it brings the fan up and holds the level with it,
then once more without it. Last it holds the target. The waiting matters:
the metal around the heater goes on soaking up heat for minutes, and that is
not the heater's own loss. The firmware's safety rules and the host's stay
active, except the two that compare a heater with its old model. Before you
start, check at room temperature that the heater reads what the room has and
that its sensor sits firmly. Watch the run: a sensor that is already half
out of its bore when it starts cannot be told from a weak heater, and the
heater then gets hotter than it reads.

Name the part fan if it blows on the hotend. A model calibrated without it
does not know the cooling, and the runaway rules can fault a print when a
strong fan comes on.

*Reading the result.* The page shows the measured figures. The command
prints them. On the simulated Ender 3:

```text
calibrating hotend at 210 °C (several minutes; abort ends it with the heater off)
[heater-calibrate] heater-calibrate: measuring the starting temperature (5 s)
[heater-calibrate] heater-calibrate: start 22.0 °C; heating at full power to 134.8 °C
[heater-calibrate] heater-calibrate: reached 134.8 °C after 49 s; coasting for 25 s
[heater-calibrate] heater-calibrate: holding 134.8 °C until the duty is steady (2 min or more, at most 15)
[heater-calibrate] heater-calibrate: holding 134.8 °C with the fan at full until the duty is steady (2 min or more, at most 15)
[heater-calibrate] heater-calibrate: holding 134.8 °C without the fan again, to see that the duty comes back
[heater-calibrate] heater-calibrate: holding 210.0 °C until the duty is steady (2 min or more, at most 15)
done in 525 s (2100 samples, rms 0.030 °C/s); heater "hotend" now runs with this, saved to /home/pi/printer.saved-data.kdl:
    control "model" { gain 597; time-constant 224; dead-time 1.8; fan-loss 0.50; ambient 22; fan "part"; }
```

`gain` is how far above room temperature, in °C, full power would hold
the heater. `time-constant` is how quickly it responds, in seconds, and
`dead-time` is the lag of its sensor, in seconds. `fan-loss` is how much
more heat the heater loses with the fan at full than in still air: 0.50
means 50 % more. `rms` says how closely the model follows the measured
heating rate.

*Keeping it.* The result is saved in the
[saved data](03d-your-own-printers-file.md#saved-data) and the heater uses
it from then on, also after a restart. The heater is off at the end. If
the file cannot be written, the calibration is refused before it heats.
If the save fails at the end, `ks` says why, prints the result and exits
1, and the heater keeps the control it had.

*What it refuses.* A heater that is not cold and steady is refused with
"calibration needs a steady reading to start from (let the heater cool
down)", and one that is still cooling with "calibration needs a cold
heater". A target above `max-target`, an unknown fan and a fan set by a rule
are refused before anything heats. While the calibration runs, its heater
and its fan cannot be set by any other command. **Stop** on the page, or
`ks abort`, ends it and leaves the heater off. A fault or an emergency stop
ends it too. A run that is ended saves nothing, unless the stop comes just
as it finishes: then the result may be saved, with the heater off. A target
that was still waiting in the queue when the run ended is dropped.

A calibration that did not measure the heater properly ends with an error
that begins with "calibration:", and saves nothing:

* **"was not steady after 15 min"**: something changes the heater's loss
  while it is held, such as a draught or a door that opens.
* **"the duty ... rose"**, **"took the heat for ... but the reading is"** or
  **"before the fan came on and ... after it"**: the sensor or the heater is
  working loose, or a draught set in. Check the sensor before you heat
  again. A noisy bed thermistor can also give "the duty ... rose".
* **"the reading fell"**: the sensor or the heater came loose, the fan blows
  on the sensor, or the heater is too weak for that temperature.
* **"too little power"** or **"could not be held while the fan came up"**:
  the heater cannot hold that temperature with the fan at full. Calibrate at
  a lower target or without the fan.
* **"the duties do not fit together"**: usually the heater was still warm at
  the start. Let it cool down fully. A loose sensor can also cause it.
* **"took less duty with the fan at full"**: something else cooled the
  heater before the fan came on.
* **"does not describe the run"**: the figures would have stopped the
  printer during the calibration itself.

A line that begins with "note:" goes with a result that is saved. "The fan
made no difference" means the fan you named did not run or does not blow on
this heater. "The start read ... °C" asks you to calibrate again if the
heater or the bed was still warm. "Was still changing" means that the gain
may be too low.

[`docs/thermal.md`](../thermal.md), "Calibration (model identification)",
describes the fit.

### PID instead of a model

`control "pid"` is the control most printer firmware uses. It holds a
temperature about as steadily as the model. It does not know the fan, so
the temperature dips a little when the fan starts, and Kiseki cannot
notice a sensor that reads wrong. Prefer the model for a hotend.

Choose **PID** in the same tool of the **Calibrate** tab, or run:

```sh
ks heater calibrate hotend 210 --pid
```

Give the temperature you print at. The heater heats up to it, then switches
between full power and off around it until the swings are even, a few
minutes in all. The first swing goes a few degrees past the target, more
with a slow sensor. If that reaches `max-temp` the board shuts the heater
down, so leave room below it. The heater may start warm. It takes no fan. On
the simulated Ender 3:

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

The last line is saved and in force, as for a model. It hardly overshoots.
If the temperature then sags too long when the fan starts, try the more
aggressive gains from the same measurement. The result page has a button for
each set, or:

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

## Z tilt and bed mesh

A bed carried by several Z motors can be levelled by the motors
themselves: Kiseki measures the bed at one point near each motor and turns
each motor by the difference. That is *Z tilt*. A bed that is level but
not flat is followed by a *bed mesh*: a grid of measured heights that
later moves follow.

Both need a Z probe, a switch, a load cell or an eddy probe, and X, Y and Z homed. The
config's `z-tilt` and `bed-mesh` nodes say where to probe
([Probes and bed levelling](03h-probes-and-bed-levelling.md)).

In the web interface, the **Bed mesh** tool of the **Calibrate** tab goes
through both: home, **Level Z**, measure, and look at the map
([Bed mesh](07-web-interface.md#bed-mesh)). The **Bed mesh** panel, which
you can add to any tab, has the same buttons. In the slicer's start G-code,
use the commands below.

### Measuring one point

This is a command only. `ks probe-at X Y` measures the bed under the probe
with the nozzle at X, Y. It moves to the point, measures and prints the
result:

```text
probe at X150.000 Y125.000 (nozzle X150 Y100, switch probe): bed z=-0.0420 mm, samples -0.0418 -0.0422, spread 0.0004 mm
```

`bed z` is the height of the bed there relative to the point where Z
homing measured it. A positive value means the bed is higher, closer to
the nozzle. The eddy probe reads at the `probing` node's `scan-height`
without coming down further. `probe-at` refuses, before it moves, a
`scan-height` at which readings could fall outside the calibration.

### Z tilt

**Level Z**, or the command `Z_TILT_ADJUST`, probes the bed and levels it
with the Z motors. It repeats until the spread is small enough, then homes Z
again:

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
[travel guard](13a-eddy-probe.md#the-eddy-travel-guard) keeps X and Y
homed and the undo can run.

A bed that needs more than the limits allow is refused before any Z motor
moves. The message says how far to turn each screw by hand. Release the
motors, turn the screws, then home with `G28` and run Z tilt again.
`z-tilt { coarse #false }` turns coarse steps off.

### Bed mesh

`BED_MESH_CALIBRATE` probes the grid of the config's `bed-mesh` node and
applies the result to every later move. `BED_MESH_CLEAR` drops it.

| to | in the web interface | command |
|---|---|---|
| measure | **Measure mesh** | `BED_MESH_CALIBRATE`, `G29` or `ks mesh calibrate` |
| see the mesh | the map in the **Bed mesh** panel or tool | `ks mesh` |
| drop it | **Clear mesh** | `BED_MESH_CLEAR` or `ks mesh clear` |

The correction fades out between the heights `fade-start` and `fade-end`.

`BED_MESH_CALIBRATE MESH_MIN=120,80 MESH_MAX=180,120` measures only the
rectangle you name. Outside the measured area, moves use the values at its
edge.

The mesh is relative to the Z reference it was measured against, so
homing Z discards it. It is held but not applied while any axis is
unhomed, and it is never saved. Measure it at the start of each print,
after `G28` and Z tilt. A run that fails applies nothing and keeps the
mesh held before it.

### Scanning the bed

With an [eddy probe](13a-eddy-probe.md), `BED_MESH_CALIBRATE METHOD=scan`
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
[The eddy travel guard](13a-eddy-probe.md#the-eddy-travel-guard).

## Measuring resonances

Input shaping needs the frequency at which each axis rings. With an
accelerometer Kiseki measures it in about a minute per axis and suggests a
shaper.

Use the **Input shaper** tool of the **Calibrate** tab, once for each axis:
home, **Check**, **Measure**, and **Apply** the suggestion
([Input shaper](07-web-interface.md#input-shaper)). Or in a terminal:

```sh
ks resonance check x       # says what it would do; moves nothing
ks resonance measure x
ks resonance apply x       # use the suggested shaper and save it
```

[Accelerometer](13e-accelerometer.md#measuring-resonances) describes the
sensor, the measurement and how to read its result. Without a sensor,
print the [ringing tower](12-macros.md#ringing-tower) instead.
