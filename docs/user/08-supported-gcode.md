# 8. Supported G-code

Kiseki accepts a deliberately small set of G-code: moves and arcs, homing,
positioning modes, heaters and fans, and a number of extended commands. A
command it does not know stops the job by default, so that an unsupported
command is never silently skipped when it could matter.

## Syntax

| feature | rule |
|---|---|
| words | A letter and a number (`G1`, `X10.5`). Case does not matter and spaces are optional (`G1X10Y5`). `G01` is `G1`. |
| comments | `;` to the end of the line, and `( ... )` inline. |
| line numbers and checksums | A leading `N12` and a trailing `*71` are accepted. The checksum is not verified. |
| extended commands | A name such as `BED_MESH_CALIBRATE` with `KEY=value` parameters. Case does not matter. |

An unsupported word on a known command is always an error:
`G1 X10 Q5` gives `G1: unsupported word 'Q'`.

## Motion

| command | parameters | behaviour |
|---|---|---|
| `G0`, `G1` | `X` `Y` `Z` `E` `F` | A straight move. `F` is in mm/min and stays in effect; it starts at 3000. On a move with only `E`, `F` is the filament speed. The move is refused if an axis is not homed or the target is outside the axis limits. |
| `G2`, `G3` | `X` `Y` `Z` `E` `F`, and `I` `J` or `R` | An arc in the XY plane; see [Arcs](#arcs). |
| `G4` | `P<ms>` or `S<s>` | Dwell, at most 3600 s. |
| `G28` | `X` `Y` `Z` | Home the named axes, or all with none named. Resets the `G92` offsets of X, Y and Z. If homing fails after anything moved (any error: a missed trigger, a fault, a cancel, a later axis refused), **every axis is unhomed**, also one this `G28` had just homed and axes it did not name, and each loses its `G92` offset (Z also its z-hop), as after a failed `STALLGUARD_TUNE`; a `G28` refused before anything moved changes nothing. With an eddy probe and no Z `xy-position`, `G28 Z` is refused while the coil is outside the bed; a bare `G28` homes X and Y, fails at Z there and unhomes every axis: run `G28 X Y`, move the coil over the bed, then `G28 Z`. |
| `G90`, `G91` | | Absolute or relative positioning. `G91` also makes E relative. |
| `M82`, `M83` | | Absolute or relative E. E is absolute only under both `G90` and `M82`. |
| `G92` | `X` `Y` `Z` `E` | Set the logical position without moving. A bare `G92` sets everything to 0. |
| `G10`, `G11` | | Firmware retract and unretract; see [Firmware retraction](#firmware-retraction). |
| `M220`, `M221` | `S<percent>` | Speed factor and flow factor for later moves, 1 to 1000: from the next move planned, shared by the console and the print (as `factors.set`), back to 100 at the start and end of every print. |
| `M400` | | Wait until queued motion has finished. |
| `M114` | | Report the position. An unhomed axis shows `?`. |
| `G17`, `G21` | | XY plane and millimetres. Accepted; they are the only modes. |

There are no inches and no other arc planes. `G18` and `G19` are errors
and always stop a job.

### Arcs

`G2` is a clockwise arc and `G3` a counter-clockwise one, seen from above.
Give the centre in one of two ways:

* `I` and `J`: the centre's offset from the start point. If the end point
  equals the start point, the arc is a full circle.
* `R`: the radius. A positive `R` takes the arc of at most half a turn,
  and a negative `R` the longer one.

`X`, `Y`, `E` and `F` work as on `G1`, and `E` is spread evenly along the
arc. A `Z` word makes a helix.

Kiseki cuts an arc into straight moves that stay within 0.01 mm of the
true arc. This tolerance is fixed.

An arc is refused as a whole, before any of it moves, when:

* it has neither `I`/`J` nor `R`, or has both,
* the geometry is impossible: the radius is zero, `R` is too short to
  reach the end point, or the end point is more than 0.05 mm off the
  circle that `I`/`J` describe,
* `R` is given and the end equals the start (a full circle needs
  `I`/`J`),
* any point of the arc is outside the axis limits, even if both ends are
  inside,
* X or Y is not homed. This holds in `G91` too.

```text
G2 X130 Y100 R10: G2: radius 10 is too small: start and end are 30 mm apart
```

In a print job, pause and cancel take effect partway through an arc. A
resumed arc ends exactly where the line says.

### Firmware retraction

`G10` retracts and `G11` unretracts, using the `retraction` settings of
the extruder in the printer config (see
[Printer configuration](03-printer-configuration.md#the-extruder)). `G10`
pulls the filament back and then raises Z by `z-hop`. `G11` reverses both.

* Without a `retraction` block, `G10` and `G11` are errors. Add the
  block, or turn firmware retraction off in the slicer.
* A second `G10`, or a `G11` when nothing is retracted, does nothing.
* `G10` and `G11` take no parameters.
* The reported position (`M114`) does not include the retraction or the
  hop.
* While hopped, moves and arcs keep the hop: a `G1 Z..` goes to that Z
  plus the hop. A Z near the top of the travel can therefore be refused.
* Homing Z forgets the hop. `M84`, `M999`, an abort, a fault and the end
  of a job forget the hop and the retraction.

## Motors and recovery

| command | behaviour |
|---|---|
| `M17` | Enable the motors. |
| `M18`, `M84` | Release the motors after queued motion has finished. Homing is lost. |
| `M999` | Recover from a fault. It does not clear an emergency stop; use `recover`. |

## Heaters and fans

The tool heater is the heater named `hotend` (without one, the first
heater with `min-extrude-temp`; no other name, `extruder` included). The
bed is the heater of kind `bed`, whatever its name: `kind "bed"`, or
named `bed` without a `kind` ([config.md](../config.md), Heater). There
is one tool, `T0`. A wait
(`M109`, `M190`) follows the heater's `kind`: ±2 °C for 3 s, at most
10 min, for a `hotend`; ±1.5 °C for 5 s, at most 30 min, for the other
kinds ([config.md](../config.md), Heater).

| command | parameters | behaviour |
|---|---|---|
| `M104` | `S<°C>` | Set the tool target and continue. |
| `M109` | `S<°C>` or `R<°C>` | Set the tool target and wait. `S` waits only when heating; `R` also waits when cooling. |
| `M140`, `M190` | as `M104`, `M109` | The same for the bed. |
| `M105` | | Report temperatures: `T:<now> /<target> B:<now> /<target>`, then other heaters. |
| `M106` | `S<0..255>`, `P<n>` | Set a fan: the fan named `part`, or with `P` the n-th manually controlled fan. `S` defaults to 255. |
| `M107` | `P<n>` | Fan off. |

A target of 0 turns a heater off. A target above the heater's
`max-target` is refused. Heater and fan commands in a file take effect at
their point in the print, not when the line is read. Fans that the config
binds to a heater, the motors or a sensor cannot be set.

### Any heater or sensor by name

Three commands work with any heater or `temperature-sensor`, by its name
in the config:

| command | parameters | behaviour |
|---|---|---|
| `SET_HEATER_TEMPERATURE` | `HEATER=<name> TARGET=<°C>` | Set that heater's target and continue. |
| `TEMPERATURE_WAIT` | `SENSOR=<name>` or `HEATER=<name>`, `MINIMUM=<°C>`, `MAXIMUM=<°C>` | Wait until the reading is between `MINIMUM` (default 0) and `MAXIMUM` (default none). |
| `TURN_OFF_HEATERS` | | Set every heater's target to 0 at once. |

`TEMPERATURE_WAIT` only waits. It never sets a target, so
`TEMPERATURE_WAIT HEATER=bed MAXIMUM=40` waits for a switched-off bed to
cool. The wait fails after 30 minutes, counted from the moment the line is
reached and including any time paused. In a job, a failed wait fails the
job.

`TURN_OFF_HEATERS` is **not an emergency stop**. It does not stop motion
and it latches nothing; the next line can heat again. Use `estop` to stop
everything.

After `TURN_OFF_HEATERS` or `M104 S0` the hotend has no target. An
extruding move is then refused, even while the nozzle is still hot (a
retraction is not). Set a hotend target at or above `min-extrude-temp`
before extruding again. An `M104 S0` queued ahead of extruding moves in
the same stream stops them with a machine fault when they are about to
run.

```text
TEMPERATURE_WAIT SENSOR=bed: no sensor `bed` (sensors: chamber)
SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=90: heater `chamber_heat`: target 90 °C is above max-target 80 °C
```

## Extended commands

Settings changed with these commands last until `ks-printer` stops.
They are not written to the config. `SET_VELOCITY_LIMIT` and
`SET_INPUT_SHAPER` are the exception inside a print job: there they last
only until the job ends.

### Fans and LEDs

| command | parameters | behaviour |
|---|---|---|
| `SET_FAN` | `FAN=<name> SPEED=<0..1>` | Set a manually controlled fan by name. |
| `SET_LED` | `BRIGHTNESS=<0..1>`, `LED=<name>` | Set an `led`. |
| `SET_LED` | `RED=` `GREEN=` `BLUE=` `WHITE=` (0..1), `INDEX=<n>` or `RANGE=<a>-<b>`, `LED=<name>` | Set a `neopixel` chain, or some of its pixels. Pixels count from 1. |

### Motion tuning

| command | parameters | behaviour |
|---|---|---|
| `SET_VELOCITY_LIMIT` | `VELOCITY=`, `ACCEL=`, `SQUARE_CORNER_VELOCITY=` | Toolhead limits for later moves, capped at the config's values. A print job, a reconnect and a reload restore the config's values. `MINIMUM_CRUISE_RATIO=` and `ACCEL_TO_DECEL=` are accepted and ignored. |
| `SET_PRESSURE_ADVANCE` | `ADVANCE=<s>`, `SMOOTH_TIME=<s>` | Pressure advance for later moves; 0 turns it off. |
| `M900` | `K<s>` | The same as `SET_PRESSURE_ADVANCE ADVANCE=<s>`. |
| `SET_INPUT_SHAPER` | `AXIS=X\|Y`, `TYPE=zv\|mzv\|zvd\|none`, `FREQUENCY=`, `DAMPING=` | Set or remove an axis's input shaper for later moves. Set inside a print job, including a macro run with `print --run`, it lasts for that job: the shapers in force at its start come back however the job ends. Set from the console it stays. |

Each of these reports the current values when given no parameters.

### The live G-code offset

`SET_GCODE_OFFSET` shifts every following move, which is how you adjust
the first layer height while it prints ("babystepping").

| command | parameters | behaviour |
|---|---|---|
| `SET_GCODE_OFFSET` | `X=` `Y=` `Z=` to set, or `X_ADJUST=` `Y_ADJUST=` `Z_ADJUST=` to add, in mm | Change the offset. |
| `GET_GCODE_OFFSET` | | Report the offset. |

* The offset applies from the next move. Motion that is already planned
  does not change, so the effect appears after about 0.1 s.
* One command may change an axis by at most `max-change` from the config
  (default 0.5 mm).
* The offset is kept across `G28`, `G92`, jobs, `recover`, `reconnect` and
  `reload`. It is 0 again after `ks-printer` restarts.
* Homing and probing ignore it.
* `MOVE=1` also moves the toolhead by the change. It is refused during a
  print.

### Calibration and probing

| command | parameters | behaviour |
|---|---|---|
| `Z_TILT_ADJUST` | | Level the bed with the Z motors using the Z probe (a switch probe or the eddy probe), then home Z again. With the eddy probe Z stays homed, shifted by the bed shift the corrections predict at the homing point, so the homing's approach floor still holds; if the homing fails, Z is left unhomed. |
| `BED_MESH_CALIBRATE`, `G29` | | Probe the bed mesh and apply it. |
| `BED_MESH_CALIBRATE` | `MESH_MIN=<x>,<y> MESH_MAX=<x>,<y>` | Probe only that rectangle. |
| `BED_MESH_CALIBRATE` | `ADAPTIVE=1`, `ADAPTIVE_MARGIN=<mm>` | Probe only the area of the running print. |
| `BED_MESH_CLEAR` | | Drop the mesh. |
| `STALLGUARD_TUNE` | `AXIS=X\|Y\|Z`, `DISTANCE=<mm>` | Measure StallGuard readings to find a sensorless homing threshold. `DISTANCE` is required on an unhomed axis. `AXIS=Z` tunes in place: only Z moves, X/Y stay where they are. |
| `FORCE_MOVE` | `X=` `Y=` `Z=` (relative mm), `SPEED=<mm/s>` | Move without any limit check, homed or not. The moved axes become unhomed. `SPEED` defaults to 5. |

Homing, Z tilt and the bed mesh are described in
[Running Kiseki](06-running-kiseki.md#homing), and `STALLGUARD_TUNE` in
[Printer configuration](03-printer-configuration.md#sensorless-homing).

> **`FORCE_MOVE` moves exactly as far as you say**, with no limit and no
> endstop. It exists to bring an unhomed Z down to the bed.

## Object labels and excluding an object

If the slicer labels the objects in a file, you can cancel one object of a
running print while the rest of the plate continues.

**In the slicer**, turn labels on:

* OrcaSlicer: "Exclude objects", with the Klipper G-code flavour.
* PrusaSlicer: "Label objects: Firmware-specific", with the Klipper
  flavour. PrusaSlicer output has not been checked yet.

Only this form of label is read. `; printing object` comments and Cura's
`;MESH:` comments are ignored, and `M486` stops the job as an unknown
command.

**During the print**, use `ks objects` and
`ks exclude NAME`, or the Objects panel of the web control page
([Running Kiseki](06-running-kiseki.md#excluding-an-object)). From the
console, send:

| line | effect |
|---|---|
| `EXCLUDE_OBJECT` | List the objects, one per line, marking the excluded ones and the current one. |
| `EXCLUDE_OBJECT NAME=<name>` | Exclude the object. Its moves are skipped for the rest of the print. |

An exclusion cannot be undone. The last object still printing cannot be
excluded; cancel the job instead.

What to expect:

* The object keeps printing for up to about 3 s after the request,
  because that much motion is already planned.
* After that the toolhead skips the object's moves. When it continues
  with the next object, it first rises to a safe Z and then travels
  straight there, so it does not drag across the cancelled object.
* Retraction is kept consistent: the filament is retracted or not as the
  file expects at the point where printing continues. The config can turn
  this off; see
  [Printer configuration](03-printer-configuration.md#excluding-an-object).
* Heater, fan and other settings inside the skipped object's section
  still take effect, because they apply to the whole plate.
* Exclusions survive a pause.

The job's output notes each exclusion when it starts and lists the
excluded objects at the end.

The slicer writes the label lines themselves (`EXCLUDE_OBJECT_DEFINE`,
`EXCLUDE_OBJECT_START`, `EXCLUDE_OBJECT_END`). A label line that cannot be
read is skipped with a note and never stops a print. A job can have at
most 1024 objects, and a name can be at most 128 bytes. The full behaviour is in
[`docs/exclude-object-proposal.md`](../exclude-object-proposal.md).

## Macros

A macro defined in the printer config is called like an extended command:
`PA_TOWER START=0 END=1`. A macro may not take the name of a command in
this chapter. See [Macros](09-macros.md).

## Everything else: the unknown-command policy

A command that is not listed in this chapter and is not a macro is
*unknown*. The `--unknown` option of `ks-printer` chooses what happens
to it:

| policy | behaviour |
|---|---|
| `harmless` (default) | Commands on the harmless list are skipped with a note. **Any other unknown command stops the job.** |
| `error` | Every unknown command stops the job. |
| `warn` | Every unknown command is skipped with a warning. **Unsafe on a real printer**; meant for trying slicer files on the simulator. |
| `ignore=M201,M204,...` | The harmless list plus the named commands are skipped silently. |

The harmless list is: `M73`, `M117`, `M118` (display), `M75`, `M77`, `M31`
(timers), `M300` (beep), `M115`, `M110` and `SET_PRINT_STATS_INFO`.

```text
line 12: unsupported command `M204` (...)
```

When a job stops this way (an unknown command, a parse error or a refused
line), the motion queued before the offending line is stopped as a cancel
stops it: what the queue has already committed to the devices is brought
to rest along its path, and moves not yet committed do not run. Use
`M400` before a line when the moves before it must finish. A refusal
refuses one move: a line that makes several moves (an arc's chords, a
macro's lines) may have sent and run some of them before the refused one.

## Errors

| kind | example | effect |
|---|---|---|
| parse error | `G4 P-1`: `G4: negative dwell` | The job stops; earlier motion is stopped as a cancel stops it. |
| refusal | `G1 X500`: `X 500 is outside the axis limits 0..235` | Nothing of the refused move is sent (of an arc or a macro, the moves before it may have run). The job stops (earlier motion is stopped as a cancel stops it) and the machine stays ready. |
| fault | a device fault, a lost link | Every device is halted and homing is lost. `recover` is needed. |

## Slicer files

A start sequence that works is in `data/test-data/small-print.gcode`:
`M140`/`M104`, `M190`/`M109`, `G21`, `G90`, `M82`, `G28`, `G92 E0`, then
moves. Remove calls to macros you have not defined, such as `PRINT_START`,
from the slicer profile.

Layers are counted from `;LAYER:n` comments if the file has them, and
otherwise from the Z of extruding moves.

For **OrcaSlicer**:

* Set the G-code flavour to Klipper.
* Turn off "emit machine limits to G-code".
* Firmware retraction works if the config has a `retraction` block.
  Otherwise turn it off in the slicer.
* Arc fitting may be on. It reduces file size, not print quality, because
  the arcs are cut into short straight moves again.
* "Exclude objects" may be on.
