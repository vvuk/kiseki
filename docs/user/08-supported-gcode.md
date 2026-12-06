# 7. Supported G-code

Kiseki accepts a small set of G-code: straight moves, homing, positioning
modes, heaters and fans, and some extended commands. Anything else is
handled by a policy that by default stops the job, so an unsupported
command is never silently ignored when it could matter. The parser is
`crates/kiseki-gcode/src/lib.rs` (`parse_line`, `Interpreter::execute`).

## Syntax

| feature | rule |
|---|---|
| words | a letter and a number (`G1`, `X10.5`); case-insensitive; spaces optional (`G1X10Y5`) |
| leading zeros | `G01` is `G1` |
| comments | `;` to end of line, `( ... )` inline; on extended commands and macro calls not inside a quoted value (`KEY="a ; b"`, see the macros page) |
| line numbers, checksums | a leading `N12` and a trailing `*71` are accepted; the checksum is **not verified** |
| extended commands | a name such as `BED_MESH_CALIBRATE`, case-insensitive, with `KEY=value` parameters |

A bad word on a known command is an error whatever the policy
(`G1 X10 Q5`: `G1: unsupported word 'Q'`).

## Motion

| command | parameters | behaviour |
|---|---|---|
| `G0`, `G1` | `X` `Y` `Z` `E` `F` | Straight move. `F` mm/min, modal, initially 3000. With only `E`, `F` is the filament speed. Queued with lookahead. Refused if an axis is not homed or the target is outside its limits |
| `G2`, `G3` | `X` `Y` `Z` `E` `F`, and `I` `J` or `R` | Arc in the XY plane: `G2` clockwise, `G3` counter-clockwise, seen from above. The centre is `I`/`J` (offset from the start point, always relative; a missing one is 0) or the radius `R` (positive: the arc of at most half a turn; negative: the longer one). With `I`/`J` and the end equal to the start (within 0.0001 mm) it is a full circle. `Z` makes a helix. `X`/`Y`/`Z`/`E`/`F` behave as on `G1` (G90/G91, M82/M83, G92, M220/M221, limits); `E` is spread along the arc by length. Cut into straight moves that stay within 0.01 mm of the true arc. See "Arcs" below |
| `G4` | `P<ms>` and/or `S<s>` | Dwell; negative or over 3600 s is an error |
| `G28` | `X` `Y` `Z` (none = all) | Home. Waits for queued motion; resets the X/Y/Z `G92` offsets. With an eddy probe and no Z `xy-position`, Z is refused while the coil is outside the bed (move first) |
| `G90`, `G91` | | Absolute / relative X, Y, Z; `G91` also makes E relative |
| `G92` | `X` `Y` `Z` `E` | Set the logical position without moving; bare `G92` sets all to 0 |
| `M82`, `M83` | | Absolute / relative E (E is absolute only under both `G90` and `M82`) |
| `G17` | | XY plane for arcs, the only one; accepted, does nothing |
| `G21` | | Millimetres; accepted, does nothing |
| `M400` | | Wait for queued motion |
| `M114` | | The queued position, `X:.. Y:.. Z:.. E:..`; an unhomed axis prints `?` |
| `M220`, `M221` | `S<percent>` 1 to 1000 | Speed / flow factor for later moves |
| `G10`, `G11` | none | Firmware retract / unretract by the extruder's `retraction` settings ([page 5](03-printer-configuration.md)): pull back `length`, raise Z by `z-hop`; `G11` lowers and pushes `length` plus `unretract-extra-length` back. A second `G10` (or a `G11` when not retracted) does nothing. The job's E and Z (`M114`) do not change. Refused without a `retraction` block, and when cold like any extrusion. `G10 P.. L..` and other forms with parameters are errors |

No inches, no plane selection: arcs are always in the XY plane, `G18` and
`G19` are errors (`G18: only the XY plane (G17) is supported for arcs`).
They stop a print job whatever the unknown-command policy says, since arcs
after them would be drawn in the wrong plane.

### Arcs

An arc is refused, with nothing of it moved and the position, `E` and `F`
unchanged (a refused `G1` keeps its new `F`; a refused arc does not), when:

* it has neither `I`/`J` nor `R`, or both; or `R0`;
* `R` is given and the end equals the start (a full circle needs `I`/`J`);
* `R` is shorter than half the distance from start to end by more than
  0.05 mm (up to that, rounding in the file, it is taken as a half circle);
* the centre falls on the start or the end point (zero radius);
* with `I`/`J`, the end is not on the circle: its distance from the centre
  differs from the start's by more than 0.05 mm (up to that the radius
  changes smoothly along the arc so both ends are met exactly);
* any point of the arc is outside the axis limits, even when both ends
  are inside;
* X or Y (or Z, when given) is not homed.

`K` is an error (no other plane). Arcs need X and Y homed even in `G91`
and even when the line names only one of them, because the whole arc is
checked against the axis limits before it starts.

The straight moves an arc is cut into stay within 0.01 mm of the true arc.
This tolerance is fixed: there is no config setting or command for it. Two
exceptions:

* An arc is cut into at most 1024 moves. Only an arc of a radius of more
  than about 2 m (for a full circle) would need more; it is still drawn,
  in 1024 moves that lie further than 0.01 mm from the arc, not refused.
* An `I`/`J` arc of a radius under about 0.1 mm whose end is off the
  circle (see the 0.05 mm allowance above) can lie up to about 0.012 mm
  from the path.

An arc that stays within 0.01 mm of the straight line between its ends (a
very large `R`, say; `R` has no upper limit) is one straight move.

The 0.05 mm allowances and the 0.0001 mm below are fixed as well.

With `I`/`J`, an end within 0.0001 mm of the start counts as the start: a
full circle. An end further away, however little, is an arc to that end:
just ahead of the start in the direction of travel a tiny arc, just behind
it almost a full circle. The 0.0001 mm is a distance, whatever the radius.
An end exactly in the start's direction from the centre but nearer to or
further from it (by more than 0.0001 mm, at most 0.05 mm) is a full turn
too, one that spirals in or out to the end.

A live G-code offset change (`SET_GCODE_OFFSET`, the web Z buttons) made
while an arc is being queued applies from the next line after the arc; the
whole arc uses the offset it began with.

The checks above run before any of the arc moves. The checks the machine
makes on every move still run on each piece of the arc, so a piece after
the first can be refused (the hotend dropping below `min-extrude-temp`
partway, a fault). The pieces before it stay queued, and the position and
`E` are where they reached (`M114` shows it); `F` is the line's `F`, as
those pieces ran at it. In a print job this stops the job, as a refused
`G1` would.

In a print job an arc does not hold up the job's controls: pause, cancel
and console lines are taken between the arc's pieces as between lines. A
cancel drops the rest of the arc; after a pause, resume runs the rest of
the same arc and it ends exactly where the line says, with the line's `E`.
While paused partway through an arc, the job's progress already counts the
arc's line as done (a pause inside a macro does the same).

```text
G2 X130 Y100 R10: refused (...): G2: radius 10 is too small: start and end are 30 mm apart
```

### Firmware retraction

While hopped, `G1 Z..` keeps the hop (the nozzle goes to that Z plus the
hop until `G11`), so a Z near the top of travel can be refused while
hopped; the error names the hop. `G92 E` keeps the retraction; homing Z
forgets the hop; `M84`, `M999` and the end of a job forget both. So does
an abort or a fault that drops queued motion (a queued `G10` may never
have run): the next `G11` then does nothing rather than lower Z or push
filament that was never pulled back.

Arcs (`G2`, `G3`) keep the hop the same way. An arc without `Z` stays at
the hopped height. An arc with `Z`, absolute or relative (a helix), ends at
that Z plus the hop and runs along the helix raised by the hop. `M114`
shows the Z without the hop. An arc whose Z plus the hop is outside the
axis limits is refused before any of it is queued, and the error names the
hop. An abort or a fault partway through an arc drops queued motion like
any other, so the next `G11` does nothing.

**Behaviour change:** `G10` and `G11` are not unknown commands any more,
so `--unknown warn` and `ignore=G10,G11` no longer skip them. A file that
uses them stops at the first `G10` unless the printer config has a
`retraction` block in `extruder` ([page 5](03-printer-configuration.md));
add the block, or turn firmware retraction off in the slicer.

## Motors and recovery

| command | behaviour |
|---|---|
| `M17` | Enable the motors |
| `M18`, `M84` | Release the motors after queued motion; homing is lost |
| `M999` | Recover from a fault (on the daemon, not after an emergency stop: use `recover`) |

## Heaters and fans

The tool heater is the one named `hotend` (else `extruder`, else the first
with `min-extrude-temp`); the bed is `bed`. Only `T0` exists.

| command | parameters | behaviour |
|---|---|---|
| `M104` | `S<°C>`, `T0` | Tool target, no wait. Queued: takes effect at this line's point in the print |
| `M109` | `S<°C>` or `R<°C>` | Tool target and wait (`S` only when heating, `R` either way) |
| `M140`, `M190` | as `M104`, `M109` | Bed |
| `M105` | | `T:<now> /<target> B:<now> /<target>`, then other heaters |
| `M106` | `S<0..255>` (default 255), `P<n>` | Fan duty: the fan named `part`, or the n-th manual fan. Queued |
| `M107` | `P<n>` | Fan off |

A target of 0 is off; one above `max-target` is refused. Heater commands
work with the motors released. Fans bound to a heater, the motors or a
temperature cannot be set.

### Named heaters, range waits, all off

Three extended commands work on every printer, from the console and in a
job, on any heater or standalone `temperature-sensor` by its config name.
Their names are reserved: a config macro may not use them.

| command | parameters | behaviour |
|---|---|---|
| `SET_HEATER_TEMPERATURE` | `HEATER=<name> TARGET=<°C>` | Set that heater's target, no wait. 0 is off; from 0 to the heater's `max-target`; a negative or higher target is refused, never clamped. Queued like `M104` |
| `TEMPERATURE_WAIT` | `SENSOR=<name>` or `HEATER=<name>` (exactly one), [`MINIMUM=<°C>`] (default 0), [`MAXIMUM=<°C>`] (default none) | Wait until the reading is in the closed range `MINIMUM..MAXIMUM`: queued motion runs out first, then the first fresh reading in range ends the wait. No dwell, no tolerance, no direction. It **never sets a target**: `HEATER=bed MAXIMUM=40` waits for a switched-off bed to cool. `SENSOR` reads a standalone `temperature-sensor`, `HEATER` the heater's own thermistor |
| `TURN_OFF_HEATERS` | none | Every heater's target to 0 at once, not just hotend and bed, and zero duty sent to each. Targets queued by earlier lines that have not taken effect yet are dropped, so they cannot heat again; a later set heats as usual. Fans, motors and motion are untouched |

All three print nothing on success. Keys are in any case and given once;
names are exact (bare or quoted). `TARGET`, `MINIMUM` and `MAXIMUM` take an
unquoted number (`45`, `45.5`, `-10`, `.5`, `1e2`); a quoted number, NaN or
infinity is refused. `MINIMUM` above `MAXIMUM` is refused.

A wait has a fixed **30-minute deadline** from the moment the line is
reached. It covers the run-out of queued motion and any time paused: a
pause and resume does not restart it, and it can expire while paused.
Expiry is an error naming the source, the range and the last reading (or
`no valid reading`); in a job the job fails and its usual cleanup turns
the heaters off; on the console nothing else is changed. A sensor fault on
the waited `temperature-sensor` ends the wait at once with that fault; a
machine fault ends it with the fault. `machine.abort` during a console
wait ends it with `wait for sensor `chamber` aborted; every heater turned
off`. If the abort comes while the wait is still draining queued
motion, the heaters go off when the wait returns, which can be up to about
2 s after the abort. While a job waits its status reads `waiting for sensor chamber`
(an `M109` reads `heating hotend`).

During a job the console takes `SET_HEATER_TEMPERATURE` and
`TURN_OFF_HEATERS` at once, with the guard of `M104`: while the job prints
a target below the extruder's `min-extrude-temp` is refused, and so is
`TURN_OFF_HEATERS`, which would set it to 0 (pause or cancel first; when
paused it is taken). `TEMPERATURE_WAIT` is refused from the console while a
job prints or is paused.

`TURN_OFF_HEATERS` is **not an emergency stop**: it does not stop motion,
latch anything or refuse later commands; the next line may heat again.
Until a new target is set, the nozzle counts as turned off even while it
is still hot: an extruding move then faults the machine (cold extrusion,
`recover` needed), exactly as after `M104 S0`; set a hotend target at or
above `min-extrude-temp` (`M104`/`M109`) before extruding again. The same
holds after a fault and `recover` (a fault turns every heater off).
`TURN_OFF_HEATERS`'s success means zero duty was sent, not that the
device confirmed it (each heater command still expires on the device
within 2 s if the host goes quiet). Use `estop` to stop everything.

```text
TEMPERATURE_WAIT SENSOR=bed: no sensor `bed` (sensors: chamber)
SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=90: heater `chamber_heat`: target 90 °C is above max-target 80 °C
```

## Extended commands

| command | parameters | behaviour |
|---|---|---|
| `SET_FAN` | `FAN=<name> SPEED=<0..1>` | A manual fan by name. Queued like `M106` |
| `SET_LED` | `BRIGHTNESS=<0..1>` [`LED=<name>`] | An `led`. Queued |
| `SET_LED` (neopixel) | `RED=` `GREEN=` `BLUE=` [`WHITE=`] (0..1), `INDEX=<n>` or `RANGE=<a>-<b>` (from 1), [`LED=<name>`] | A `neopixel` chain, changed in one step. Queued |
| `FORCE_MOVE` | `X=` `Y=` `Z=` (mm, relative), [`SPEED=<mm/s>`, default 5] | Move homed or not, with **no limit, budget or direction check**: exactly as far as given. Every moved axis becomes unhomed. Waits for queued motion. Used to bring an unhomed Z to the bed |
| `SET_GCODE_OFFSET` | `X=` `Y=` `Z=` (set, mm) or `X_ADJUST=` `Y_ADJUST=` `Z_ADJUST=` (add, mm); not both for one axis; [`MOVE=1`] | The live G-code offset ("babystep"): added to every move target from the next move on that names X, Y or Z (all three axes ride on it; an E-only move carries none). Nothing already planned changes, so it lands after the motion already queued (about 0.1 s, longer during one long move). Each command may change an axis by at most `max-change` (config `gcode-offset { max-change }`, default 0.5 mm; for a set, the difference to the current value). Kept across `G28`, `G92`, jobs, recover, reconnect and reload; 0 again when the daemon restarts; homing and probing ignore it. `MOVE=1` queues a move of just the change (idle only, refused in a print). Allowed from the console during a print and while paused |
| `GET_GCODE_OFFSET` | none | Print the offset (`M114` adds a `gcode offset` line when it is not zero) |
| `Z_TILT_ADJUST` | none | Level the Z motors (`z-tilt`), then home Z again |
| `STALLGUARD_TUNE` | `AXIS=X\|Y\|Z` [`DISTANCE=<mm>`, signed; on a homed axis default half the axis away from the homing end; required on an unhomed axis] | Sensorless axes only: move at the homing speed with the drivers set up as for homing (DIAG armed as the stop), read the TMC2209's SG_RESULT during the move, print min/max/mean and a suggested `threshold` (a quarter of the lowest reading); drivers restored afterwards. At most the axis length (inside the limits if homed; unhomed, the position is unknown and only DIAG stops the move at an end, so without `DISTANCE` it is refused: place the carriage by hand and pass a short signed one); the axis is unhomed afterwards (on CoreXY, after a stall at an end, the other axis too: its belt motor ran into the end as well). Waits for queued motion. Soldered drivers and socket-line modules (Manta) alike (the Octopus board file has no DIAG routes yet, bean ksk-fork); refused if a motor of the axis is on another board than the DIAG ([TMC2209](../tmc2209.md) "Tuning the threshold") |
| `BED_MESH_CALIBRATE`, `G29` | none | Probe the `bed-mesh` grid and apply it |
| `BED_MESH_CALIBRATE` (part of the bed) | `MESH_MIN=<x>,<y> MESH_MAX=<x>,<y>`, or `ADAPTIVE=1` [`ADAPTIVE_MARGIN=<mm>`, 0..100, default 0] | Probe only that rectangle, or only the running print's area (the box around the file's extruding moves, read before the file starts, plus the margin), at the config grid's spacing, at least 2 x 2 points; clipped to the config's region. Outside the measured part moves get its edge values. `ADAPTIVE=1` without a print area (console, no extruding move, a macro job) probes the whole region with a note (also when the file sets `G92 X`/`G92 Y` right after `G28`). `ADAPTIVE=0` is the whole region (`ADAPTIVE` takes the literal `0` or `1`, as `MOVE` of `SET_GCODE_OFFSET` does: a number rendered as `1.0` is refused); `G29` takes no parameters ([Running a print](07-other-commands.md#z-tilt-and-bed-mesh)) |
| `BED_MESH_CLEAR` | none | Drop the mesh (logical Z changes by the compensation that was in force) |
| `SET_PRESSURE_ADVANCE` | `ADVANCE=<s>`, `SMOOTH_TIME=<s>` | Pressure advance for moves queued after it (0 = off), without stopping the toolhead while advance (or an input shaper) is already on, `SMOOTH_TIME` does not grow beyond what the run started with and the extruder's limits can be held through the change (the toolhead may slow at that point, as at a corner); otherwise it waits for queued motion when it changes. No parameters: report |
| `M900` | `K<s>` | `SET_PRESSURE_ADVANCE ADVANCE=<s>` |
| `SET_VELOCITY_LIMIT` | `VELOCITY=`, `ACCEL=`, `SQUARE_CORNER_VELOCITY=` | Toolhead limits for moves queued after it, without stopping; capped at the config's `kinematics` values (with a note). `MINIMUM_CRUISE_RATIO=` and `ACCEL_TO_DECEL=` are accepted and ignored. Homing and probing keep the config's values; a print job, a reconnect and a reload restore them. No parameters: report |
| `SET_INPUT_SHAPER` | `AXIS=X\|Y`, `TYPE=zv\|mzv\|zvd\|none`, `FREQUENCY=`, `DAMPING=` | Set or remove an axis's shaper for later moves; waits for queued motion when it changes. Inside a print job it lasts for that job: when the job ends (finished, cancelled, failed, faulted) the shapers in force at its start come back; set from the console it stays. A macro run as the job (`print --run`) is a job too: its `SET_INPUT_SHAPER` ends with it. No parameters: report |

Settings changed by G-code last until the host stops, except
`SET_VELOCITY_LIMIT` and `SET_INPUT_SHAPER` inside a print job, which last
for the job; they are not written to the config. The three probing commands take no parameters:

```text
Z_TILT_ADJUST FOO=1: Z_TILT_ADJUST: takes no parameters (found `FOO=1`); its settings are the config's `z-tilt`
```

## Object labels and excluding an object

From a client: `kiseki-cli objects` lists the running print's objects and
`kiseki-cli exclude NAME` cancels one ([page 9](06-running-kiseki.md#excluding-an-object-through-the-api)).

A slicer that labels its objects lets you cancel one object of a running
print while the rest of the plate prints. Turn it on in the slicer:
OrcaSlicer "Exclude objects" with the Klipper G-code flavour, PrusaSlicer
"Label objects: Firmware-specific" with the Klipper flavour. Only this
form of labels is read; `; printing object` comments and Cura's `;MESH:`
comments are ignored, and `M486` (the Marlin and RepRapFirmware form)
stops the job as an unknown command.

| line | effect |
|---|---|
| `EXCLUDE_OBJECT_DEFINE NAME=<name> [CENTER=<x>,<y>] [POLYGON=[[x,y],...]]` | adds the object to the job's table (the slicer writes these before the start code) |
| `EXCLUDE_OBJECT_START NAME=<name>` | the object's moves start (a START while another object is current ends that one) |
| `EXCLUDE_OBJECT_END [NAME=<name>]` | they end |
| `EXCLUDE_OBJECT NAME=<name>` | exclude the object: from the next line the job reads, its moves are skipped for the rest of the print |
| `EXCLUDE_OBJECT` | list the objects, one per line: `<name> [excluded] [current]` |

`EXCLUDE_OBJECT` is accepted from the daemon console during a print
([page 9](06-running-kiseki.md#the-console-during-a-print)), in the file and in
macros. It is refused for the last object still printing (`... is the
last object still printing (...): cancel the job instead`), for a name the
file does not define (the known names are listed), for a file without
labels, and outside a print job; in a file or a macro a refusal stops the
job like any refused line. Excluding an object twice is not an error. An
excluded object stays excluded: there is no un-exclude. `NAME` given
twice is refused.

"The last object still printing" means exactly: the last object not
excluded among those the file has named so far (by
`EXCLUDE_OBJECT_DEFINE` or `EXCLUDE_OBJECT_START`). The job does not read
ahead, so it cannot tell a finished object from one with layers to come:
an object counts as still printing either way. With a file that defines
every object at the top (OrcaSlicer, PrusaSlicer) that is every object
on the plate. A file that only names objects as it starts them makes the
rule stricter early in the print (objects not started yet are not
counted), and in a print by object an object already finished still
counts, so the last unfinished one may be excluded too; the job then
reads the rest of the file printing nothing.

What happens to the moves of an excluded object:

* Moves of the object already handed to the machine still print: up to
  about 3 s of it after the request (the planning window); nothing is
  cut out of queued motion.
* Every later `G0`/`G1`/`G2`/`G3`, `G4`, `G10`/`G11` inside the object is
  skipped, while the file's own position, its E (absolute and relative),
  `G92`, the feed rate, absolute or relative mode and the firmware
  retraction state are followed, so the moves after it land exactly where
  the file means. `M114` reports the file's position meanwhile.
* Heater, fan, LED and limit commands, `SET_GCODE_OFFSET` and `M400`
  inside the object still run: they set plate-wide state.
* `G28 X`/`Y`/`Z` (not every axis), `FORCE_MOVE`, `Z_TILT_ADJUST`, the
  bed-mesh commands and `M17` inside a skipped stretch first bring the
  toolhead to where the file believes it is. `G28` of every axis only
  raises Z first (homing moves the toolhead itself). `M18`/`M84` raise Z
  and retract as the file expects, and release the motors where the
  toolhead waits, never over the skipped object.
* Filament: the job follows how far the file's E moves have pulled the
  filament back (its retraction depth): a retraction (an E-only move back,
  or a wipe) adds to it, any forward E takes it off first, and what is
  left over is plastic. A push with nothing retracted before it (the
  first prime of a file, or the "extra length on restart" a slicer adds to
  each deretraction) is plastic too. When printing resumes, the change of
  depth over the skipped stretch runs as one extruder move, so the
  filament ends up retracted or not as the file expects, wherever the
  slicer put its retraction around the labels; that move is never more
  than one retraction, however many travels the skipped stretch had.
  `exclude-object { retraction-correction #false }` in the printer config
  (`docs/config.md`) turns off the part of that extruder move that comes from lines inside
  the skipped object's markers, at every place it would run (the rejoin,
  before a full `G28`, the end of the file, `M18`/`M84`); a retraction or
  deretraction after the object's end marker still runs; the file's E counting, the positions and the
  `G10`/`G11` state are followed as before, so a later `G11` still does
  what the file means. The risks of turning it off are on
  [page 5](03-printer-configuration.md#exclude-object).
* Resuming: the first line after the object that moves X or Y (Z-only
  moves, E-only retractions and feed-rate lines in between are taken
  into account first) ends the stretch. The toolhead first rises to the
  higher of its own and the next Z, then a travel goes straight from where
  it stopped to that line's target: it never drives back over the
  excluded object at print height. If that line extrudes, a separate
  travel to the file's position comes first, so a slicer that extrudes
  straight out of an object (no travel first) draws that line from the
  cancelled object's last point.
* A file that ends after an excluded object (the last object of the
  plate, with end code that lifts Z or retracts without an X/Y move), or
  inside one: the lift and the retraction still run, where the toolhead
  waits; it does not travel to the cancelled object first.
* Pausing and resuming keep the exclusions; one made while paused applies
  from the first line after resume.

Each excluded object gives one note when its skipping starts
(`exclude-object: skipping <name> from here`), and the job ends with
`excluded objects: a, b`.

Label lines never stop a print: one that cannot be read (no `NAME`, a
bad `CENTER` or `POLYGON`, an unterminated quote, a single quote that does
not close) is skipped with a note, and unknown parameters are ignored with
one note each; a second `NAME` on a label line is ignored with a note (the
first counts). At most 20 such notes per job, then one saying the rest are
not shown. Names are compared exactly; a value may be bare, in `"..."` or
in `'...'` quotes (inside single quotes a run of spaces is read as one
space, with a note), and
whitespace inside `CENTER` and `POLYGON` is allowed in a file (a macro
body is checked when the config loads: there every parameter is one
`KEY=VALUE` word). A name is at most 128 bytes: a label line with a longer
name is skipped with a note. At most 1024 objects
per job (later ones print but cannot be excluded), 512 outline points per
object and 65 536 per job (beyond that the object has no outline). Outside
a print job the three label lines are skipped with one note.

Checked against OrcaSlicer output (by layer, by object, with arc
fitting: `configs/printers/orca-exclude-object*.gcode`). PrusaSlicer
output has not been checked yet.

## Macros

A macro of the printer config is called like an extended command:
`PA_TOWER START=0 END=1` (keys in any case). It is looked up before the
unknown-command policy, so a macro may take a name from the harmless
list (`SET_PRINT_STATS_INFO`) and then runs instead of being skipped; it
may not take the name of a command above (also not
`EXCLUDE_OBJECT_DEFINE`, `_START`, `_END` or `EXCLUDE_OBJECT`: a config
with such a macro does not load). See [Macros](09-macros.md).

## Everything else: the unknown-command policy

A command not listed above is unknown. `--unknown` on `kiseki-printer`
chooses what happens:

| policy | behaviour |
|---|---|
| `harmless` (default) | commands on the harmless list are skipped with one note each; **any other stops the job** |
| `error` | every unknown command stops the job |
| `warn` | every unknown command is skipped with a warning. **Unsafe on a real printer**; for slicer files on the simulator |
| `ignore=M201,M204,...` | the harmless list plus these are skipped silently (only unknown commands: `ignore=G10` has no effect) |

The harmless list: `M73`, `M117`, `M118` (display), `M75`, `M77`, `M31`
(timers), `M300` (beep), `M115`, `M110`, `SET_PRINT_STATS_INFO`. Never
on it: `M201` to `M205`, `M600`, tool changes, `M486` (object
cancelling). `T0` on its own line is unknown too (`ignore=T0`).

```text
M204 S100: refused (nothing was sent, machine unchanged): unsupported command `M204`: the job stops (...)
```

Motion queued before the offending line still runs out to rest.

## Errors

| kind | example | effect |
|---|---|---|
| parse error | `G4 P-1`: `G4: negative dwell` | the job stops; earlier motion finishes |
| refusal | `G1 X500`: `X 500 is outside the axis limits 0..235` | nothing of the move is sent; the job stops; the machine stays ready |
| fault | a device fault, a lost link | every device halted, homing lost; `recover` |

During a print the daemon's console takes only a few lines
([page 9](06-running-kiseki.md#the-console-during-a-print)).

## Slicer files

`print` numbers layers from `;LAYER:n` comments, else at the first
extruding move above the current layer. `configs/printers/small-print.gcode`
shows a start sequence that works: `M140`/`M104`, `M190`/`M109`, `G21`,
`G90`, `M82`, `G28`, `G92 E0`, moves. Remove macros such as `PRINT_START`
from the slicer profile, or list checked commands under `--unknown ignore=...`.

**OrcaSlicer**: set the G-code flavour to Klipper (its `SET_VELOCITY_LIMIT`
lines run), and turn off "emit machine limits to G-code".
Firmware retraction works when the printer config has a `retraction` block
in `extruder`; without one, turn it off in the slicer (the first `G10`
stops the job). Arc fitting may stay on: its `G2`/`G3` run as above. It
saves file size, not print quality (the arcs become short straight moves
again), so leaving it off is just as good. "Exclude objects" may be on:
see [Object labels](#object-labels-and-excluding-an-object).
