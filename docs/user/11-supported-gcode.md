# 11. Supported G-code

This chapter lists every G-code command Kiseki accepts: its parameters,
what it does and what it refuses. The console and printing are explained
in [Running Kiseki](06-running-kiseki.md).

Kiseki accepts a small set of G-code on purpose. By default a command it
does not know stops the print, so that nothing that could matter is
skipped silently.

## How a line is read

| element | rule |
|---|---|
| word | A letter and a number: `G1`, `X10.5`. Case does not matter, and spaces between words are optional (`g1x10y5`). `G01` is `G1`. |
| comment | `;` to the end of the line, or `( ... )` inside it. |
| line number, checksum | A leading `N12` and a trailing `*71` are accepted. The checksum is not verified. |
| extended command | A name such as `BED_MESH_CALIBRATE` and `KEY=value` parameters, in any case. A value with spaces goes in double quotes. |

A command accepts only the words listed for it, so `G1 X10 Q5` is
refused with ``G1: unsupported word `Q` ``. Six commands ignore extra
words instead: `M82`, `M83`, `M18`, `M84`, `M114` and `M400`. `M84 X`
therefore releases every motor, not only X.

## Motion

| command | parameters | effect |
|---|---|---|
| `G0`, `G1` | `X` `Y` `Z` `E` (mm), `F` (mm/min) | A straight move. `F` stays in effect and starts at 3000; it must be above 0. On a move with only `E`, `F` is the filament speed. Refused if an axis it moves is not homed or the target is outside the axis limits. |
| `G2`, `G3` | as `G1`, plus `I` `J` or `R` (mm) | An arc; see [Arcs](#arcs). |
| `G4` | `P` (ms) or `S` (s) | Dwell, at most 3600 s. Given both, they add up. |
| `G28` | `X` `Y` `Z` | Home the named axes, or all three. Turns released motors on first, waits for queued moves and resets the `G92` offsets. See [Homing](#homing). |
| `G90`, `G91` | | Absolute or relative X, Y, Z. `G91` also makes E relative. |
| `M82`, `M83` | | Absolute or relative E. E is absolute only under both `G90` and `M82`. |
| `G92` | `X` `Y` `Z` `E` | Set the current position without moving. A bare `G92` sets all four to 0. |
| `G10`, `G11` | | Firmware retract and unretract; see [Firmware retraction](#firmware-retraction). |
| `M220`, `M221` | `S` (percent, 1 to 1000) | Speed and flow factors for the moves planned from now on. The console's `speed` and `flow` commands and the API's `factors.set` change the same two factors. Every print starts and ends with both at 100. |
| `M400` | | Wait until every queued move has run. |
| `M114` | | Report the position at the end of the queued moves. An unhomed axis shows `?`. A live G-code offset is shown on a second line. |
| `G17`, `G21` | | XY plane, millimetres. Accepted; they are the only plane and unit. |

`G18`, `G19` and inches are not supported, and stop a print.

### Arcs

`G2` is a clockwise arc and `G3` a counter-clockwise one, seen from
above. Give the centre in one of two ways:

* `I` and `J`: the centre's offset from the start point. A missing one
  is 0. If the end point equals the start point, the arc is a full
  circle.
* `R`: the radius. A positive `R` takes the arc of at most half a turn,
  a negative `R` the longer one.

`X`, `Y`, `E` and `F` work as on `G1`. `E` is spread evenly along the
arc, and a `Z` word makes a helix. Kiseki cuts the arc into straight
moves within 0.01 mm of the true arc. Arc fitting in a slicer therefore
makes files smaller, but prints no smoother.

An arc is refused as a whole, before any of it moves, when:

* it has neither `I`/`J` nor `R`, or has both;
* `R` is 0 or too short to reach the end point, or the end point is more
  than 0.05 mm off the circle that `I` and `J` describe;
* `R` is given and the end equals the start (a full circle needs `I` and
  `J`);
* any point of the arc lies outside the axis limits, even if both ends
  are inside;
* X or Y is not homed, in `G91` too.

```text
G2 X130 Y100 R10: G2: radius 10 is too small: start and end are 30 mm apart
```

Pause and cancel take effect partway through an arc, and a resumed arc
ends exactly where the line says.

### Homing

If `G28` fails after anything has moved, whatever the reason (a missed
trigger, a fault, a cancel, a later axis refused), every axis is
unhomed. That includes axes it did not name and an axis it had just
homed. Each axis loses its `G92` offset, and Z also its z-hop. A `G28`
refused before anything moved changes nothing.

With an eddy probe and no `xy-position` for Z homing, `G28 Z` is refused
while the coil is outside the bed. A bare `G28` there homes X and Y,
then fails at Z and unhomes every axis. Run `G28 X Y`, move the coil over
the bed, then `G28 Z`. Homing itself is described in
[Running Kiseki](06-running-kiseki.md#homing).

### Firmware retraction

`G10` pulls the filament back and raises Z by `z-hop`; `G11` reverses
both. The settings are the extruder's `retraction` block
([Firmware retraction](03f-motion.md#firmware-retraction)).

* Without a `retraction` block, both are refused. Add the block, or turn
  firmware retraction off in the slicer.
* Neither takes parameters, so tool-offset forms such as `G10 P1 L2` are
  refused rather than retracting by accident.
* A second `G10`, or a `G11` with nothing retracted, does nothing. A
  `G10` with a z-hop is refused while Z is not homed.
* `M114` leaves the retraction and the hop out. While hopped, moves keep
  the hop, so a Z near the top of the travel can be refused.
* Homing Z, probing and `FORCE_MOVE` on Z forget the hop. `M18`, `M84`,
  `M999`, an abort, a fault and the end of a print forget both.

## Motors and recovery

| command | parameters | effect |
|---|---|---|
| `M17` | | Enable every motor. If they are on, first wait for queued moves. |
| `M18`, `M84` | | Release every motor after the queued moves. Homing is lost. |
| `M999` | | Recover from a fault. It does not clear an emergency stop; use `recover`. |
| `FORCE_MOVE` | `X=` `Y=` `Z=` (mm, relative; at least one), `SPEED=` (mm/s, default 5) | Wait for queued moves, then move without any limit check, homed or not. The moved axes become unhomed. |

> **Warning:** `FORCE_MOVE` moves exactly as far as you say, with no
> limit and no endstop. It exists to bring an unhomed Z down to the bed.

### Driver fields

| command | parameters | effect |
|---|---|---|
| `SET_TMC_FIELD` | `STEPPER=<name>`, `FIELD=toff`, `VALUE=<0..15>` | Wait for queued moves, then write one field of the stepper's TMC2209 or TMC5160. The motor is not released and homing is kept, except as below. |

`toff` (any case) is the chopper off time, `CHOPCONF.TOFF`; it is the
only field. `STEPPER` is a stepper name from the printer config; a
stepper without a TMC2209 or TMC5160 that Kiseki sets up (a `plain`
module, no driver) is refused, and so is a value outside 0 to 15 or any
other field name. The reply says what was set and what it was before.

> **Warning:** `SET_TMC_FIELD` is a low-level debugging command. Once a
> driver is at `VALUE=0`, the machine's position and levelling state are
> no longer valid, and Kiseki does not check what you do next.

`VALUE=0` switches every bridge of the driver off. The motor goes limp
while the machine keeps it enabled and runs its steps as usual: moves
run and the STEP and DIR signals carry them, but that motor does not
turn, and the machine does not know it. Use it to look at step
generation at speeds the motor cannot follow. The axes stay homed, so
the moves are accepted; the reply says that the motor is unpowered.

Set every motor of the axes concerned: both belt motors on CoreXY,
every Z motor on a printer with several. With only some of them off,
the others still turn and move the toolhead, or tilt the gantry or bed,
off the path the machine tracks.

While a driver is at 0, do not home, probe, measure a bed mesh, run
`Z_TILT_ADJUST` or `STALLGUARD_TUNE`, or measure resonances: they rely on
the motor moving, nothing refuses them, and their results mean nothing.

To go back to normal operation, set the value back (or restart the
daemon), then home again and redo any levelling. Setting a value from 1
to 15 on a stepper that was at 0 powers its motor again and unhomes
every axis that stepper drives (on CoreXY a belt motor unhomes both X
and Y); their `G92` offsets go with their homing. The extruder's motor
drives no axis, so nothing is unhomed.

The value stays in the driver until the daemon restarts or the config is
reloaded; motor releases, enables, a sensorless homing's current and
chopper switch and `M999` keep it (`M999` warns about every stepper that
still has one when it ends with the drivers set up; when it ends asking
for a bring-up, that bring-up writes the config's values). Bring-up
writes 5 on a TMC2209 and 3 on a TMC5160. A job file that sets 0 and
fails or is cancelled before setting the value back leaves the motor
unpowered. `SET_TMC_FIELD` is refused from the console while a job prints
or is paused, and while a resonance measurement or an accelerometer
recording runs.

## Tools

A tool is a toolhead of the printer config, numbered by its `tool=`
(0 when left out; [The toolhead](03f-motion.md#the-toolhead)). The
active toolhead's extruder is the E axis, and its heater is the one
`M104` and `M109` set and the cold-extrusion check reads. A config has
at most one toolhead, so the active tool is always that one: there is no
tool changing.

| command | parameters | effect |
|---|---|---|
| `T<n>` | | Select tool n. The number of the one toolhead (its `tool=`, `T0` when left out) names the toolhead that is already active: it is accepted and nothing moves. Any other number is refused, and the message lists the tools that exist. |

The number is a whole number written with digits only (`T00` is `T0`);
a sign, a fraction or another word on the line is an error. Slicers
write `T0` in their start G-code, so such files print as they are on a
toolhead without `tool=`. A toolhead with `tool=2` answers to `T2`
only, and a `T0` or `M104 T0` stops a print like any refused line.

`T<n>` is a known command, so the unknown-command policy does not skip
it: under `--unknown warn` a tool that is not configured still stops the
print. A tool named in `ignore=` (`--unknown ignore=T1`) is skipped.

```text
T1: tool 1 is not configured (configured: T0 (toolhead `t0`); a toolhead's number is its `tool=`)
```

## Heaters and fans

The numbered commands address two heaters by role:

* The *tool heater* is the heater the active toolhead names (`heater`
  in `toolhead`, [The toolhead](03f-motion.md#the-toolhead)), whatever
  its name. `T<n>` names tool n's heater instead.
* The *bed* is the heater of kind `bed`, whatever its name: one with
  `kind "bed"`, or one named `bed` with no `kind`
  ([config.md](../config.md), Heater).

| command | parameters | effect |
|---|---|---|
| `M104`, `M140` | `S` (°C), `T` (tool number) | Set the tool or bed target and go on. |
| `M109`, `M190` | `S` or `R` (°C), `T` (tool number) | Set the target and wait. `S` waits only when heating, `R` also when cooling. |
| `M105` | | Report `T:<now> /<target> B:<now> /<target>`, then the other heaters. |
| `M106` | `S` (0 to 255, default 255), `P` | Set a fan: with `P`, the n-th manually controlled fan counted from 0; without, the toolhead's `part-fan` (refused when the toolhead names none). |
| `M107` | `P` | Turn that fan off. |
| `SET_FAN` | `FAN=<name> SPEED=<0..1>` | Set a manually controlled fan by name. |
| `SET_HEATER_TEMPERATURE` | `HEATER=<name> TARGET=<°C>` | Set any heater's target and go on. |
| `TEMPERATURE_WAIT` | `SENSOR=<name>` or `HEATER=<name>`, `MINIMUM=<°C>` (default 0), `MAXIMUM=<°C>` (default none) | Wait for queued moves, then until the reading is in the range. |
| `TURN_OFF_HEATERS` | | Set every heater's target to 0 at once, ahead of queued moves. |

On `M104` and `M109`, a `T` that names no configured tool is refused,
and the message lists the tools that exist. `M140` and `M190` accept a
`T` and ignore it: the bed has no tool. A line takes one `T`.

A target of 0 turns a heater off, and a target above the heater's
`max-target` is refused. In a print, heater and fan commands take effect
at their place among the moves, not when the line is read. A *manually
controlled fan* is one the config does not tie to a heater, the motors
or a sensor; the others run by their own rule and cannot be set.

`M109` and `M190` wait until the reading has stayed close to the target
for a while. How close and how long depend on the heater's `kind`:

| heater | within | for | gives up after |
|---|---|---|---|
| `hotend` | ±2 °C | 3 s | 10 minutes |
| `bed` and the other kinds | ±1.5 °C | 5 s | 30 minutes |

A wait that gives up fails, and the target stays set.

`TEMPERATURE_WAIT` only waits and never sets a target, so
`TEMPERATURE_WAIT HEATER=bed MAXIMUM=40` waits for a switched-off bed to
cool. It fails after 30 minutes, counted from the moment the line is
reached and including any time paused. In a print, a failed wait fails
the print.

`TURN_OFF_HEATERS` is not an emergency stop. It neither stops motion nor
latches, and the next line can heat again. Use `estop` to stop
everything.

After `TURN_OFF_HEATERS` or `M104 S0` the hotend has no target, and an
extruding move is refused even while the nozzle is hot; a retraction is
not. Set a target at or above the extruder's `min-extrude-temp` first. An `M104 S0`
queued ahead of extruding moves stops them with a fault when they run.
[Safety and limits](02-safety-and-limits.md) describes the cold
extrusion rule.

```text
M104 S210 T1: tool 1 is not configured (configured: T0 (toolhead `t0`); a toolhead's number is its `tool=`)
TEMPERATURE_WAIT SENSOR=bed: no sensor `bed` (sensors: chamber)
SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=90: heater `chamber_heat`: target 90 °C is above max-target 80 °C
```

## LEDs

| command | parameters | effect |
|---|---|---|
| `SET_LED` | `BRIGHTNESS=<0..1>`, `LED=<name>` | Set a single-colour `led`. |
| `SET_LED` | `RED=` `GREEN=` `BLUE=` `WHITE=` (each 0 to 1), `INDEX=<n>` or `RANGE=<a>-<b>`, `LED=<name>` | Set a `neopixel` chain, or some of its pixels. |

`LED` may be left out when the config has only one light of that kind.
A colour left out is 0. Pixels are counted from 1; without `INDEX` or
`RANGE`, every pixel is set. `BRIGHTNESS` on a `neopixel`, or a colour
on an `led`, is refused with a message naming the right form.

## Motion tuning

| command | parameters | effect |
|---|---|---|
| `SET_VELOCITY_LIMIT` | `VELOCITY=` (mm/s), `ACCEL=` (mm/s²), `SQUARE_CORNER_VELOCITY=` (mm/s) | Toolhead limits for later moves. |
| `SET_PRESSURE_ADVANCE` | `ADVANCE=` (s), `SMOOTH_TIME=` (s) | Pressure advance of the active toolhead's extruder for later moves. `ADVANCE=0` turns it off. The report names the toolhead. |
| `M900` | `K` (s), required | The same as `SET_PRESSURE_ADVANCE ADVANCE=`. |
| `SET_INPUT_SHAPER` | `AXIS=X\|Y`, `TYPE=zv\|mzv\|zvd\|none`, `FREQUENCY=` (Hz), `DAMPING=` | Set or remove the input shaper of one axis, or of both without `AXIS`. |

Each of the three named commands reports the current values when it is
given no parameters.

Settings changed with these commands last until `ks-printer` stops, and
are never written to the config. Inside a print, `SET_VELOCITY_LIMIT`
and `SET_INPUT_SHAPER` last only until the print ends, however it ends,
and that includes a macro run with `print --run`.

`SET_VELOCITY_LIMIT` caps each value at the config's, with a note. A
print, a reconnect and a reload bring back the config's values.
`MINIMUM_CRUISE_RATIO=` and `ACCEL_TO_DECEL=` are accepted and ignored,
because slicers write them.

`SET_INPUT_SHAPER` first waits for the queued moves to finish. A value
you leave out keeps the axis's current one. An axis with no shaper yet
needs `TYPE` and `FREQUENCY`; `DAMPING` then defaults to 0.1.

## The live G-code offset

`SET_GCODE_OFFSET` shifts every following move. This is how you adjust
the first layer while it prints.

| command | parameters | effect |
|---|---|---|
| `SET_GCODE_OFFSET` | `X=` `Y=` `Z=` (mm) | Set the offset. |
| `SET_GCODE_OFFSET` | `X_ADJUST=` `Y_ADJUST=` `Z_ADJUST=` (mm) | Add to the offset. |
| `SET_GCODE_OFFSET` | `MOVE=1`, with either form | Also move the toolhead by the change. |
| `GET_GCODE_OFFSET` | | Report the offset. |

* The offset applies from the next move. Motion already planned does not
  change, so the effect appears after about 0.1 s.
* One command may change an axis by at most `max-change` from the
  config, 0.5 mm by default.
* The offset survives `G28`, `G92`, prints, `recover`, `reconnect` and
  `reload`. It is 0 again after `ks-printer` restarts.
* Homing and probing ignore it.
* `MOVE=1` is refused during a print and while one is paused, and
  refused as a whole when an axis it would move is not homed.

## Levelling and probing

These commands first wait for the queued moves to finish. Their settings
are in the printer config. [Calibration](09-calibration.md) explains Z
tilt and the bed mesh, and
[Motion](03f-motion.md#sensorless-homing) explains sensorless
homing.

| command | parameters | effect |
|---|---|---|
| `Z_TILT_ADJUST` | | Level the bed with the Z motors, using the Z probe, then home Z again. |
| `BED_MESH_CALIBRATE`, `G29` | | Probe the whole region of the config's `bed-mesh` block and apply the mesh. |
| `BED_MESH_CALIBRATE` | `MESH_MIN=<x>,<y> MESH_MAX=<x>,<y>` (mm) | Probe only that rectangle. |
| `BED_MESH_CALIBRATE` | `ADAPTIVE=1`, `ADAPTIVE_MARGIN=<mm>` (0 to 100, default 0) | Probe only the area the running print extrudes in, grown by the margin. |
| `BED_MESH_CLEAR` | | Drop the mesh. |
| `STALLGUARD_TUNE` | `AXIS=X\|Y\|Z`, `DISTANCE=<mm>` | Move one axis, record its StallGuard readings, and suggest a sensorless homing threshold. |

With the eddy probe, `Z_TILT_ADJUST` leaves Z homed, shifted by the bed
shift its corrections predict at the homing point. If that homing fails,
Z is left unhomed.

When `ADAPTIVE=1` finds no print area, for example outside a print, it
probes the whole region and says why, so it is safe in the start G-code
of any file.

`STALLGUARD_TUNE` needs `DISTANCE` when the axis is not homed; a
negative distance moves the other way. `AXIS=Z` moves only Z. The axis is
unhomed afterwards.

### Load cells

| command | parameters | effect |
|---|---|---|
| `LOAD_CELL_READ` | `SECONDS=<s>` (more than 0, at most 120, default 10), `LOAD_CELL=<name>` | Record a load cell's raw readings for that long and print a summary. |
| `LOAD_CELL_CALIBRATE_DELAY` | `SAMPLES=<n>` (3 to 50, default 5) | Measure the load cell's sample delay by touching the bed at two speeds, and save it. |

It waits for queued moves first; the printer stays free while it reads,
so temperatures update and heater and fan commands from the console work
(an emergency stop or an abort ends the read at once). It is refused
from the console during a print. `LOAD_CELL` is needed only when the
config has more than one `load-cell`. Keep the toolhead still unless you
are measuring a press. The reply:

```
load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, 0 failed, 0 dropped
interval of good readings: mean 12.501 ms, 80.0 readings/s, min 12.002 ms, max 13.001 ms
raw: mean -200025.3, std dev 177.9, min -200300, max -199706, spread 594 counts
drift: +12.4 counts/min
failed: no-data-ready 0, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 0
```

* `interval of good readings`: the time between good readings, as the
  device stamped them. Its mean is the chip's conversion period: 12.5 ms
  at 80 readings per second, 100 ms at 10. It shows which rate the
  board's RATE pin selects. A chip slower than the board says also gives
  failed readings: the device reports a missing conversion each time three
  configured periods pass without one, so a 10 SPS chip on an 80 SPS board
  shows about 100 ms and 10 readings/s here and about two `no-data-ready`
  per good reading.
* `raw`: the good readings in counts. The standard deviation is about the
  mean, so a drift during the read adds to it. To see which way a press
  moves the reading, compare the mean at rest with one taken while the
  nozzle is pressed.
* `drift`: the slope of a straight line through the readings, counts per
  minute. Over a short read it is mostly noise: read 30 s or more.
* `failed`: readings the device marked failed, by kind: no conversion
  ready (no chip, not powered, or slower than configured), DOUT stuck low
  (nothing drives the line), saturated high or low (input out of range),
  stuck (six equal readings in a row).
* `dropped`: readings lost before they reached the summary, because the
  device's or the host's buffer was full. A batch of readings lost on the
  link is not counted; it shows only as a long interval.

A read shorter than two conversions may see no reading; it is refused
with a request to read for longer.

`LOAD_CELL_CALIBRATE_DELAY` needs Z homing through the load cell
(`endstop load-cell=`) and X, Y and Z homed. At the Z homing point it
touches the bed `SAMPLES` times at half the load cell's `probe-speed` and
as many times at `probe-speed`, alternating, each touch the fitted
contact. A sample delay that is wrong puts every contact deeper or
shallower in proportion to the speed, so the difference between the two
mean contacts gives the error. The corrected `sample-delay` is saved with
the config's saved data and used at once; the next start loads it. Z is
then no longer homed: its reference was set with the old delay, so the
next `G28` (or print start) sets it again. The reply:

```
load cell `nozzle` sample delay:
at 1 mm/s: 5 touches, mean contact Z 0.0160, spread 0.0008 mm
at 2 mm/s: 5 touches, mean contact Z -0.0002, spread 0.0068 mm
delay error +16.20 +- 1.30 ms (+1.30 conversion periods): sample-delay 6.25 ms -> 22.45 ms, saved to clawcar.saved-data.kdl and in force
Z is no longer homed: its reference was set with the old delay; home Z again
```

The `+-` is one standard error, from how much the touches scatter at
each speed. Calibrate cold, on a clean nozzle and bed. Nothing is saved
when the touches scatter so much that the standard error is more than a
quarter of a conversion period (3.1 ms at 80 readings per second: more
`SAMPLES` narrow it), when the delay lies outside 0 to 1 s, or when the
config's speed check would refuse `probe-speed` with it (lower
`probe-speed` first). The saved block depends on the load cell
(`depends-on load-cell "<name>"`): after the cell is renamed or removed
it is skipped with a warning.

If the device image was built without the load-cell reader, the daemon
warns at start-up and `LOAD_CELL_READ` refuses with the rebuild command.
If the load cell cannot be configured again at `M999`, `M999` replies
with the reason (from the API, the daemon logs it as a warning) and the
printer runs without it.

## Object labels and excluding an object

If the slicer labels the objects in a file, you can cancel one object of
a running print while the rest of the plate goes on.

In the slicer, turn labels on:

* OrcaSlicer: "Exclude objects", with the Klipper G-code flavour.
* PrusaSlicer: "Label objects: Firmware-specific", with the Klipper
  flavour. PrusaSlicer's output has not yet been checked against Kiseki.

Kiseki reads only this form of label. `; printing object` comments and
Cura's `;MESH:` comments are ignored, and `M486` stops the print as an
unknown command.

During the print, use `ks objects` and `ks exclude NAME`
([Excluding an object](06-running-kiseki.md#excluding-an-object)), or
the web interface's **Objects** panel. On the console the same is done
with G-code:

| line | effect |
|---|---|
| `EXCLUDE_OBJECT` | List the objects, marking the excluded ones and the one printing now. |
| `EXCLUDE_OBJECT NAME=<name>` | Skip the object's moves for the rest of the print. |

An exclusion cannot be undone, and the last object still printing
cannot be excluded; cancel the print instead. After an exclusion:

* The object goes on printing for up to about 3 s, because that much
  motion is already planned.
* Before it continues with the next object, the toolhead rises to a safe
  height and travels straight there, so it does not drag across the
  cancelled object.
* The filament is retracted or not, as the file expects where printing
  continues. The config can turn this off
  ([Excluding an object](03i-other-settings.md#excluding-an-object)).
* Heater and fan settings in the skipped lines still take effect.
* Exclusions survive a pause, and the print's output lists them.

The slicer writes the label lines `EXCLUDE_OBJECT_DEFINE`,
`EXCLUDE_OBJECT_START` and `EXCLUDE_OBJECT_END`. One that cannot be read,
or one outside a print, is skipped with a note. A print can have at most
1024 objects, and a name at most 128 bytes.

## Macros

A macro from the printer config is called like an extended command:
`PA_TOWER START=0 END=1`. It may not take the name of a command in this
chapter. See [Macros](12-macros.md).

## Everything else: the unknown-command policy

A command not in this chapter and not a macro is *unknown*. The
`--unknown` option of `ks-printer` decides what happens to it:

| policy | effect |
|---|---|
| `harmless` (default) | The harmless list is skipped, with a note the first time each appears. Any other unknown command stops the print. |
| `error` | Every unknown command stops the print. |
| `warn` | Every unknown command is skipped with a warning. |
| `ignore=M201,M204,...` | The harmless list and the named commands are skipped silently; any other stops the print. |

A tool change `T<n>` is a known command ([Tools](#tools)): no policy
skips it, and a tool that is not configured stops the print. Only a
tool named in `ignore=` is skipped.

The harmless list: `M73`, `M117`, `M118` (messages), `M75`, `M77`, `M31`
(timers), `M300` (beep), `M110`, `M115` and `SET_PRINT_STATS_INFO`.

> **Warning:** `warn` also skips heating and waiting commands Kiseki does
> not know. Use it only on the simulator.

```text
line 12: unsupported command `M204` (only commands that cannot affect motion, temperature or safety are skipped; see docs/config.md)
```

## When a line fails

| kind | example | effect |
|---|---|---|
| parse error | `G4 P-1`: `G4: negative dwell` | The line does not run; a print stops. |
| refusal | `G1 X500`: `X 500 is outside the axis limits 0..235` | Nothing of the refused move is sent; a print stops. The machine stays ready. |
| fault | a device fault, a lost link | Every device halts and homing is lost. `recover` is needed. |

When a print stops because of an unknown command, a parse error or a
refusal, the moves queued before the failing line are stopped the way a
cancel stops them.
Whatever the boards already have comes to rest along its path, and the
moves not yet sent do not run. If the moves before a line must finish
whatever that line does, put `M400` before it.

A refusal refuses one move. A line that makes several moves, such as an
arc or a macro, may already have run some of them.

## Slicer settings

`data/test-data/small-print.gcode` begins with a start sequence that
works: `M140`/`M104`, `M190`/`M109`, `G21`, `G90`, `M82`, `G28`,
`G92 E0`. Remove calls to macros you have not defined, such as
`PRINT_START`, from the slicer profile. Layers are counted from
`;LAYER:n` comments, or else from the Z of extruding moves.

For OrcaSlicer:

* Set the G-code flavour to Klipper.
* Turn off "emit machine limits to G-code".
* Firmware retraction works if the config has a `retraction` block.
  Otherwise turn it off in the slicer.
* Arc fitting and "Exclude objects" may be on.
