# 9. Macros

A macro is a G-code command of your own, defined in the printer config.
Its body is ordinary G-code, with `{}` expressions that can use the
macro's parameters and the printer's live state, and a few control lines
such as `IF` and `WHILE`.

A macro runs line by line. Each line's expressions are evaluated when that
line is reached, so a test that follows a `G28` sees the result of the
homing.

Macros have run only on the simulator so far.

## Defining a macro

```kdl
gcode-macro "PRIME_LINE" {
    description "A prime line along the front edge"
    param "LENGTH" type="number" default=60 min=10 max=200
    param "FEED" type="number" default=20 min=1
    param "FAST" type="bool" default=#false
    param "X" type="number" default="{printer.config.axes.x.min + 5}"
    gcode """
        G90
        M83
        G1 X{X} Y5 Z0.3 F3000
        G1 X{X + LENGTH} E{LENGTH * 0.04} F{(FAST ? 2 * FEED : FEED) * 60}
        """
}
```

**The name** consists of upper-case letters, digits and `_`, and starts
with a letter. It may not be the name of a built-in command.

**`description`** is one line of text.

**`param "NAME" type="number|bool|string"`** declares a parameter.

* `default` is a value of the parameter's type, or an expression written
  as `"{...}"`. A default expression is evaluated at the call and may use
  only `printer.` names.
* A parameter without a default is required.
* `min=` and `max=` limit a number.
* `description="..."` says what the parameter does.

**`gcode`** is the body, a KDL multi-line string. If the body contains `\`
or `"`, use a raw string, `gcode #"""..."""#`. The body can also be kept
in a file: `gcode file="macros/prime.gcode"`, relative to the config file.

Two optional properties on the node, `visible=#false` and
`group="calibration"`, tell front ends how to list the macro. They do not
change how it runs.

A macro whose name is also a console command of `ks`, such as
`PAUSE` or `STATUS`, loads with a warning. On the console the lower-case
word runs the client command and the upper-case word runs the macro.

It is convenient to keep macros in a KDL file of their own and `include`
it.

## Calling a macro

A macro is called like an extended command, in any letter case:

```
PRIME_LINE LENGTH=80 FAST=true
```

It can be called from the console, from a G-code file and from another
macro. The call is refused before any line runs if it has an unknown
parameter, gives a parameter twice, or gives a value of the wrong type or
out of range.

Write values without spaces around the `=`. A value that contains spaces
goes in double quotes, and a quoted value is always a string:

```
SAY T="Hello World"
```

Inside the quotes, `\"` is a quote character and `\\` a backslash. From a
shell, put the G-code quotes inside the shell's:

```sh
ks print --run SAY 'T="Hello World"'
```

## Expressions

An expression in `{}` can appear anywhere in a body line. Its value is
inserted into the line when the line runs.

| item | form |
|---|---|
| types | number, bool and string; there are no conversions between them |
| literals | `12`, `0.45`, `true`, `false`, `"text"`, `pi` |
| operators | `+ - * / %`, `== != < <= > >=`, `and or not`, `cond ? a : b`, parentheses |
| functions | `min(a, b, ...)`, `max(...)`, `abs(x)`, `round(x)`, `round(x, digits)`, `floor(x)`, `ceil(x)`, `sqrt(x)` |
| names | the parameters, the locals, and the `printer.` names below |

To write a literal brace in a body, double it: `ECHO {{x}}` prints `{x}`.

Braces have this meaning only inside macro bodies. On the console and in a
print file, `{` is an ordinary character.

### Numbers are exact decimals

`0.2` is exactly two tenths, and `+`, `-` and `*` are exact. Adding `0.2`
two hundred times gives exactly `40`, and a loop such as

```
LET pa={pa + 0.005}
```

under `WHILE {pa <= 0.08}` runs exactly the number of passes you expect.

Division and `sqrt` are exact when the result can be written exactly
(`1/8` is `0.125`). Otherwise they round to 28 digits, so `1/3*3 == 1` is
false. Compare such results with a tolerance or after `round(x, digits)`.

Values read from the printer, such as positions and temperatures, are
floating-point numbers. A position may read `10.000000000000002`, so
compare these with a tolerance too:

```
IF {abs(printer.toolhead.position.z - 10) < 0.001}
```

## Control lines

| line | does |
|---|---|
| `IF {cond}` ... `ELSEIF {cond}` ... `ELSE` ... `END` | Conditional. |
| `WHILE {cond}` ... `END` | Loop. The condition is tested before every pass. |
| `LET name={expr}` | Set a local variable. Several can be set on one line: `LET a=1 b={a + 1}`. |
| `ECHO text {expr}` | Print a message. |
| `PROGRESS {fraction} text` | Set the job's progress, from 0 to 1, when the macro runs as a job. |
| `ABORT text {expr}` | End the macro, and its caller, with this message. |

Every `IF` and `WHILE` is closed by its own `END`. There is no `FOR`; a
counted loop is a `WHILE` over a local:

```
LET n=0
WHILE {n < 10}
  G1 Z{0.2 * (n + 1)}
  LET n={n + 1}
END
```

About `LET`:

* Write it without spaces around the `=`.
* The value is a number, `true`, `false`, one `{expression}`, or a quoted
  string. A quoted string can contain expressions:
  `LET s="layer {n} of {total}"`.
* The type of a local is fixed by its first `LET`.
* Locals exist for one run of the macro. By convention they are lower
  case.

### A computed command word

The command word of a line can itself be an expression:

```
{cmd} T="text"
{prefix}_HEAT TARGET=60
```

When the line runs, the word is looked up as usual: it can be a macro, a
built-in command or a G-code command. It cannot be a control word such as
`IF`.

## Printer state

A macro can read every field of every object of the daemon's API: the
name is `printer.` followed by the object's id and the field's path. For
example `printer.heaters.bed.duty` is the field `duty` of the object
`heaters.bed`, and `printer.toolhead.live_position.x` is the member `x` of
the field `live_position` of the object `toolhead`. Where a macro and the
API use the same path, they give the same value, unit and words
([the object model proposal](../api-object-model-proposal.md), section 7).

**Listing the names.** The objects of your printer and their fields are
what the API's `objects.list` and `objects.schema` return (see
[Running Kiseki](06-running-kiseki.md#scripting)): `objects.list` gives the
ids (`heaters.bed`, `fans.part`, `toolheads.t0`, `daemon`, ...), and
`objects.schema` gives each kind's fields with type, unit and a one-line
description. From the command line, `ks model list` shows the ids
and `ks model get heaters.bed` shows an object's fields with their
values. A macro can read every field whose type is a number, an
integer, a bool or a string. A structure is read member by member
(`printer.toolhead.homed.z`, not `printer.toolhead.homed`). Arrays, such
as `config.errors` or the file list, cannot be read. A name that does not
exist is a config error that lists what does: the objects, or the fields
of the object you named.

**Toolheads.** `printer.toolhead.*` is the active toolhead, and
`printer.toolheads.t0.*` is toolhead 0. Today they are the same, because
toolhead 0 is the only one.

**When a value is read.** A macro reads the printer's state at the moment
the expression is evaluated. The fields of the machine, the heaters, the
fans, the sensors, the LEDs, the devices, the steppers, the motion limits,
the input shapers, the bed mesh and the toolheads are read from the
machine at that moment, as are `daemon` and the job's fields other than
`state` (`printer.daemon.summary`, `printer.daemon.queue_running`,
`printer.job.name` and the rest are read now, so a job's first macro sees
its own job). The daemon's remaining objects (`config`'s `ok` and `file`,
`last_job`, `files`, `calibration.eddy`, `probes.*` and `sim`) are read as
the daemon last published them, at most a quarter of a second earlier.
`config.axes.*` and `config.kinematics.*` are fixed when the config loads.

**No value.** A field that has no value at the moment (`null` in the API)
is an error when a macro reads it, and the error says so ("the axis is not
homed", "no input shaper on X", "no value now"). Two fields exist only for
macros and are `null` in the API: `printer.toolhead.position.*` and
`printer.motion.last_move.cruise`. `printer.toolhead.homed.all` and the
pair members are derived for macros as well, so they are not API fields.

**Extensions.** `printer.ext.<extension>.<key>` reads a value an extension
publishes. It is checked when it runs, not when the config loads, and it
is a string (a number reads as its text). Extensions are not built yet, so
reading one is always the error "no extension `<name>` is running".

The names used most:

| name | type | meaning |
|---|---|---|
| `printer.toolhead.position.x` `.y` `.z` `.e` | number | Where the queued moves end, in G-code coordinates. An error if the axis is not homed. |
| `printer.toolhead.live_position.x` `.y` `.z` | number | Where the nozzle is now, in machine coordinates. An error if the axis is not homed. |
| `printer.toolhead.homed.x` `.y` `.z` | bool | Whether the axis is homed. |
| `printer.toolhead.homed.all` `.xy` `.xz` `.yz` | bool | All three axes homed (`.all`), or the named pair. `printer.homed.*` is the short form of `printer.toolhead.homed.*`: every homed name (`.x` `.y` `.z`, the pairs, `.all`) is accepted there, and all of them also under `printer.toolheads.t0.homed.*`. |
| `printer.machine.state` | string | The machine state: `ready`, `faulted`, ... |
| `printer.heaters.<name>.temp` `.target` `.duty` | number | A heater's temperature, target and output. |
| `printer.sensors.<name>.temp` | number | A `temperature-sensor`. |
| `printer.fans.<name>.duty` | number | The duty the fan runs at, 0 to 1 of its `max-power` (while it is held on by its heater link or the cooling backstop, at least the held duty: the fan's `on-duty`, 1 by default). |
| `printer.fans.<name>.set_duty` | number | The duty that was set (M106, `SET_FAN`, a rule), 0 to 1 of its `max-power`; differs from `duty` while the fan is held on. Needs the daemon. |
| `printer.job.state` | string | The job's state: `running` while it runs; for a macro typed on the console during a pause `pausing` (while the pause drains) or `paused`; `none` outside a job. Other job states exist in the API but a macro never sees them. |
| `printer.job.objects.count` | number | The number of objects the job's file labels with `EXCLUDE_OBJECT_DEFINE`/`_START` (0 outside a job, or for a file without labels; an error in a job whose file was not read ahead). |
| `printer.job.objects.all.<x\|y\|z>.min` `.max` `.center` | number | The bounds over all labelled objects: X/Y from the labels' outlines and centres only, Z from the extruding moves inside each object's START/END markers. `.center` is the midpoint of the min and max. |
| `printer.job.objects.<index>.<x\|y\|z>.min` `.max` `.center` | number | One object's bounds, in file order (`0` is the first), from the same sources. |
| `printer.gcode_offset.x` `.y` `.z` | number | The live G-code offset. |
| `printer.factors.speed` `.flow` | number | The speed (`M220`) and flow (`M221`) factors in percent, as set now (an `M220` earlier in the same macro included). |
| `printer.motion.velocity` `.accel` `.square_corner_velocity` | number | The limits in force for moves queued from now on: the config's, or lower ones set by `SET_VELOCITY_LIMIT`. |
| `printer.motion.last_move.cruise` | number | The cruise speed of the last queued move in mm/s, after every limit and the `M220` speed factor. A short move may not reach it. An error before any move, after a fault or homing, and in a job before its first move. |
| `printer.shaper.x` `.y` `.type` | string | The input shaper in force: `zv`, `mzv`, `zvd`, or `none`. |
| `printer.shaper.x` `.y` `.frequency` `.damping` | number | In Hz and as a ratio. An error if the axis has no shaper. |
| `printer.config.axes.<x\|y\|z>.min` `.max` | number | The axis limits from the config. |
| `printer.config.kinematics.max_velocity` `.max_accel` `.square_corner_velocity` | number | The kinematics limits from the config. |
| `printer.toolhead.filament_diameter` `.nozzle_diameter` | number | The active toolhead's extruder, from the config. A config without an `extruder` node cannot use them. |
| `printer.daemon.summary` | string | What the daemon is doing: `idle`, `printing`, ... |

The object names are read from the job's file before its first line, so a
start-of-print macro sees them even though the file's label lines run
later. An object with no outline and no centre has no X/Y bounds (its
extruding moves do not give any), and one that extrudes nothing between its
markers has no Z bounds; reading such a bound is an error. So is reading
any object name in a job whose file was not read ahead (a streamed job, a
macro job); a file without labels gives the hint to enable object labels in
the slicer.

Older names (`printer.state`,
`printer.toolhead.velocity`, `printer.config.extruder.filament_diameter`,
...) are config errors that name the new one.

`ks-printer run` and `exec` run the daemon's core in the same
process, so they read every name as the daemon does. Code that runs the
G-code layer without the daemon (`ks-device`, the library's own tests)
reads only the fields the G-code layer reads from the machine itself: the
toolhead's `position`, `live_position`, `homed` and diameters,
`machine.state`, `job.state`, `gcode_offset`, a heater's `temp` and
`target`, a fan's `duty`, a sensor's `temp`, `motion` and `shaper`, and the
`config` limits. Any other name is an error when the macro runs there.

A name that contains a `-` is written with brackets:
`printer.heaters["hotend-2"].temp`.

These values reflect what the printer has actually done. A heater target
set by an `M104` that is queued behind moves becomes visible once those
moves have run. If it matters, put `M400` first.

## Modes

When a macro ends, for any reason, the positioning and extrusion modes
(`G90`/`G91`, `M82`/`M83`) are set back to what they were when it started.
A macro whose purpose is to set a mode says `restore-modes=#false` on its
node:

```kdl
gcode-macro "RELATIVE" restore-modes=#false { ... }
```

`G92`, the feed rate and `M220`/`M221` stay as the macro left them.

## Limits

* One run may make at most 100 000 `WHILE` passes in total, counting every
  loop and every macro it calls. A loop that never ends therefore fails
  quickly.
* Macros may call macros at most 8 deep. A macro that calls itself is a
  config error.
* Cancel, pause, a fault and an emergency stop take effect before the next
  line of a macro, also inside a loop that moves nothing.
* During a print, a macro typed on the console may contain only the lines
  that the console accepts during a print (see
  [Running Kiseki](06-running-kiseki.md#what-the-console-accepts-during-a-print)).
  The print waits while the macro runs.

## Plugin commands

A plugin (`docs/config.md` "Plugins") declares its commands in its
`plugin.kdl`, with parameters written as a macro's. A macro calls one as
it calls another macro, and the call is checked when the config loads in
the same way: `EXAMPLE_SWEEP AXIS=x FREQ_END=500` is a load error when
the plugin's `FREQ_END` has `max=200`. A macro reads the plugin's
published values as `printer.ext.<plugin>.<field>`, typed as its manifest
says (`IF {printer.ext.example.busy}` needs `busy` to be a bool there).

Plugins do not run yet: every call to a plugin command fails with
"plugin NAME is not running", and so does the macro or print that made
it. Nothing else stops; it is not a fault. Front ends list plugin
commands beside the macros.

## Errors

Most mistakes are found when the config loads. `ks-printer check`
reports them with file, line and column:

```
printer.kdl:231:22: error: macro PA_TOWER: unknown name `heigth` (did you mean `HEIGHT`?)
```

This covers syntax errors, unknown names and functions, type mismatches,
unclosed blocks, unknown commands, wrong parameters in a call to another
macro or a plugin command (an unknown key, a missing required one, or a
written-out value of the wrong type or out of range), and recursion.

Two load errors deserve an explanation:

* **A local that may be read before it is set.** A local set only inside
  an `IF` branch or a `WHILE` body is not considered set afterwards. Set
  it before the block, or in every branch including an `ELSE`.
* **A `*` outside `{}`.** G-code reads `*` as the start of a checksum.
  Write `X{a * 2}`, not `X{a}*2`.

Errors that can only happen at run time end the macro and fail whatever
called it, either the console line or the job. Examples are a division by
zero, a parameter out of range, a refused G-code line and a fault. The
message names the macro, the file and the line:

```
PA_TOWER (printer.kdl:251): G1 X137.5 Y97.5 E0.598 F2400: (the reason)
```

The complete rules for quoting and substitution are in
[`docs/extensions-proposal.md`](../extensions-proposal.md).

## Pressure-advance tower

`configs/printers/ender3-skr-mini-eddy.kdl` contains `PA_TOWER`, a macro
that prints a single-wall square tower. Pressure advance rises evenly from
`START` on the first layer to `END` on the last, so the height at which
the corners look best tells you the value to use.

| parameter | default | meaning |
|---|---|---|
| `START`, `END` | 0, 1 | pressure advance at the bottom and the top, in seconds |
| `HEIGHT`, `SIZE` | 40, 40 | tower height and side length, mm |
| `LAYER`, `WIDTH` | 0.2, 0.45 | layer height and line width, mm |
| `FEED`, `FIRST_FEED` | 40, 20 | print speed and first-layer speed, mm/s |
| `X`, `Y` | the bed centre | the tower's centre |

The defaults suit a bowden extruder. For direct drive use an `END` of
about 0.1.

The macro refuses to start if the tower does not fit the bed or if the
hotend is below 170 °C. Heating and homing are up to you:

```sh
ks console
> M140 S60
> M104 S200
> G28
> M190 S60
> M109 S200
> print --run PA_TOWER START=0 END=1
```

`print --run` runs the macro as a print job. It then shows progress and
can be paused, resumed and cancelled like a file. Typed as a plain console
line, the macro runs as one console command instead.

A macro run as a job is a job like any other. In particular, a
`SET_INPUT_SHAPER` inside it is undone when the job ends. To keep the
value, run the macro as a console line.

To read the result, find the height at which the corners are sharpest,
with neither a bulge after the corner nor a gap before it. The pressure
advance at that height is

```
PA = START + (END - START) * (height - LAYER) / (LAYER * (layers - 1))
```

where `layers` is the layer count that the macro prints at the end. With
the defaults this is about one fortieth of the height in mm. Set the value
in the config (`extruder { pressure-advance ... }`) or with
`SET_PRESSURE_ADVANCE ADVANCE=...`. If the best band is wide, narrow the
range and print again.

## Ringing tower

Both example configs (`ender3-skr-mini-eddy.kdl` and
`trident-manta-ebb36.kdl`) contain three macros that find the resonance
frequency of X and Y with a test print and a ruler. The result is the
`input-shaper` line of the
[config](03-printer-configuration.md#axes-endstops-and-homing).

| macro | does |
|---|---|
| `RINGING_TOWER` | Prints a tower with input shaping off, in bands of rising speed. |
| `RINGING_RESULT` | Turns a ripple count and a length into a frequency and a config line. |
| `SHAPER_TOWER` | Prints the tower with shaping on and a different frequency in each band, to compare. |

**Nothing of this has been printed on hardware yet.** The simulator shows
the planned moves, not the ripples, so how readable the ripples are on a
real print is not known. The design is in
[`docs/resonance-measurement-proposal.md`](../resonance-measurement-proposal.md).

### How it works

The tower is a single-wall square. Each band's walls are printed at one
speed, and the speeds are spread evenly from `V_MIN` to `V_MAX`. At each
corner one axis stops and rings, and the ringing shows in the next wall as
ripples. Their spacing is the wall's speed divided by the frequency.

The ripples on a wall come from the toolhead moving across that wall:

* The walls parallel to X (front and back) show the ringing of **Y**.
* The walls parallel to Y (left and right) show the ringing of **X**.

Measure Y on the back wall, not the front one. Each layer starts at the
front-left corner with a Z move, and the ringing has mostly died away
before the front wall begins. For X, either side wall will do.

Just after a corner the toolhead is still accelerating, and the ripples
there are squeezed. The first two layers of each band therefore have a
**notch**, a 1 mm gap in each wall that marks where counting can start.
The toolhead slows down again before the next corner, so counting also
ends before the wall does. The band table that the macro prints gives both
positions.

After every wall the macro compares the speed the planner actually gave
the wall with the band's speed, and aborts the print if they differ by
more than 0.5 %. Every band of a finished tower therefore ran at the speed
in the table. Changing the speed factor (`M220`) from the console during
the print aborts it in the same way.

### Printing the tower

```sh
ks console
> G28
> print --run RINGING_TOWER
```

The tower runs only as a print job: with `print --run`, with `job.start`,
or as a line of a G-code file. As a plain console line it is refused. From
the web page, upload a G-code file whose one line is `RINGING_TOWER ...`
and print it.

X, Y and Z must be homed. The macro heats the bed and the hotend itself
and waits for both. It turns input shaping off, prints a prime line, a
brim and the bands, then retracts, lifts, parks at the rear left of the
bed and turns the heaters and the part fan off. When the job ends, however
it ends, the input shapers and velocity limits that were in force before
it come back.

Before it heats or moves, the macro checks its parameters and refuses with
a message that says what to change. For example, it refuses a `V_MAX`
above the velocity limit, a side shorter than `V_MAX² / ACCEL + 20` mm,
and a tower that does not fit on the bed.

| parameter | default | meaning |
|---|---|---|
| `V_MIN`, `V_MAX` | 30, 50 mm/s | speed of the bottom band and of the top band |
| `BANDS` | 5 | number of bands |
| `BAND_HEIGHT` | 5 mm | height of each band; at least 4 layers |
| `SIZE` | 40 mm | side of the square |
| `ACCEL` | 3000 mm/s² | acceleration asked for; capped at the config's `max-accel` |
| `LAYER`, `WIDTH` | 0.2, 0.45 mm | layer height and line width |
| `FIRST_FEED` | 20 mm/s | speed of the prime line, brim and first layer |
| `HOTEND`, `BED` | 200, 60 °C | temperatures; `BED=0` leaves the bed alone. `HOTEND` must be at least 180, or 10 °C above your `min-extrude-temp` if that is higher than 170. |
| `FAN` | 1 | part fan from the second layer, 0 to 1 |
| `BRIM` | 5 | brim loops |
| `RETRACT` | 1 mm | retraction for the two travels |
| `X`, `Y` | centre of the travel | centre of the tower |

**Where the bed is.** No config setting says where the printable bed is.
The macros take it as 0 to the axis maximum on X and Y, and keep
everything at least 5 mm inside that area. If your bed is smaller or
offset, check `X` and `Y` yourself. The default centre is the centre of
the travel, which is not always the centre of the bed: on the Trident, Y
travel starts at −65, and `RINGING_TOWER Y=-20` is an example of moving
the tower.

**Acceleration.** The tower never exceeds the config's `max-accel`. Below
2000 mm/s² the walls ring little, and the tower prints with a warning. The
Ender 3 config as committed (`max-velocity` 50, `max-accel` 500) may give
ripples too small to read. For this test you can raise `max-accel` to
between 2000 and 3000 mm/s² and `max-velocity` to about 100 mm/s in your
config, if your printer can take it. Then print with a higher `V_MAX`, and
set the values back afterwards.

**Speeds.** Higher speeds spread the ripples further apart. On the Trident
use `V_MIN=60 V_MAX=120`: at 40 Hz the ripples are then 1.5 to 3 mm apart,
where the defaults give less than 1.3 mm. Mind the hotend's flow: the top
band at 120 mm/s needs 10.8 mm³/s.

The job's output starts with the band table:

```
ringing tower: 5 bands of 25 layers, side 40 mm, acceleration 500 mm/s^2, input shaping off
band 1: Z 0.4 to 5.2 mm, 30 mm/s, notch 0.9 mm from each corner on its first 2 layers, count crests from the notch to 39.1 mm
...
band 5: Z 20.4 to 25.2 mm, 50 mm/s, notch 2.5 mm from each corner on its first 2 layers, count crests from the notch to 37.5 mm
```

After the table, and again as its last line, it prints the
`RINGING_RESULT` command for this tower:

```
to measure it, with these values: RINGING_RESULT AXIS=<X or Y> BAND=<band> N=<ripples> D=<mm> V_MIN=30 V_MAX=50 BANDS=5
```

Copy that line. It carries the tower's own `V_MIN`, `V_MAX` and `BANDS`,
which `RINGING_RESULT` requires.

### Measuring

Work on one wall, on a layer of the band above its two notch layers:

1. Find the first crest past the notch.
2. Count `N` whole ripples from there, crest to crest, and stop before the
   counting limit from the table. Count as many as you can see clearly,
   even if that is only 2 or 3. A longer span is more accurate.
3. Measure the length `D` that they span, in mm.

The frequency is `f = V × N / D`, with `V` the band's speed in mm/s.
`RINGING_RESULT` does the arithmetic. Replace the four `<>` in the copied
line with what you measured:

```
> RINGING_RESULT AXIS=Y BAND=5 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5
Y, measured on a wall parallel to X: band 5 ran at 50 mm/s, 10 ripples over 12.5 mm, spacing 1.25 mm: 40 Hz
config, inside axis "y" { }: input-shaper "mzv" frequency=40 damping=0.1
to try it without editing the config: SET_INPUT_SHAPER AXIS=Y TYPE=mzv FREQUENCY=40 DAMPING=0.1
```

Here band 5 ran at 50 mm/s and 10 ripples span 12.5 mm, so the frequency
is 50 × 10 / 12.5 = 40 Hz.

Measure several bands. They ran at different speeds, so their frequencies
should agree within a few percent. A band that disagrees was probably
miscounted.

`RINGING_RESULT` moves nothing and runs anywhere. `V_MIN`, `V_MAX` and
`BANDS` have no defaults, because reading a tower with the wrong speeds
would give a wrong frequency without any warning. `TYPE` (`mzv`, `zv` or
`zvd`) and `DAMPING` (0.1) set what the printed line contains. A result
outside 5 to 500 Hz is refused, and one outside 15 to 150 Hz comes with a
note to count again.

Put the printed line inside the axis node of your config:

```kdl
axis "y" {
    ...
    input-shaper "mzv" frequency=40 damping=0.1
}
```

### Shaper tower

`SHAPER_TOWER FREQ_X=<Hz> FREQ_Y=<Hz>` prints the same tower, without
notches, with shaping on. Every band runs at `SPEED` (50 mm/s), and the
shaper frequency of each axis steps from `FROM` (0.7) to `TO` (1.3) times
the given one over `BANDS` (7). `TYPE` defaults to `mzv`, `DAMPING` to
0.1 and `BAND_HEIGHT` to 3 mm. The table comes first:

```
shaper tower: mzv, damping 0.1, 7 bands of 15 layers, 50 mm/s, acceleration 500 mm/s^2
band 1: Z 0.4 to 3.2 mm, X 28 Hz, Y 24.5 Hz
...
```

Pick the band with the least ripple, on the walls parallel to Y for X and
on the walls parallel to X for Y, and read its frequency from the table.
Run it again with `TYPE=zv` or `TYPE=zvd` to compare shaper types; a
longer shaper rounds corners more.

The toolhead stops once at the start of each band, where the shaper
changes, and may leave a small blob at the seam. Everything else is as for
`RINGING_TOWER`: it runs only as a job, makes the same checks, and the
shapers it set end with the job.
