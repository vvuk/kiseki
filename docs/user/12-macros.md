# 12. Macros

A *macro* is a G-code command of your own, defined in the printer config.
Its body is ordinary G-code with three additions: `{}` expressions that
use the macro's parameters and the printer's state, local variables, and
a few control lines such as `IF` and `WHILE`. You call a macro like any
extended command, from the console, from a print file or from another
macro.

This chapter first builds a small macro step by step, then gives the
language in full, and ends with two calibration macros as worked
examples. It assumes you know the printer config
([Printer configuration](03-printer-configuration.md)) and the G-code
commands ([Supported G-code](14b-supported-gcode.md)).

Watch the first run of a new macro that moves the toolhead.

## A first macro

Here is a macro that lifts the nozzle and moves it to the back of the
bed. Put it at the top level of your printer config:

```kdl
gcode-macro "PARK" {
    description "Lift the nozzle and move it to the back left corner"
    gcode """
        G91
        G1 Z10 F600
        G90
        G1 X10 Y200 F6000
        """
}
```

Check the config with `ks-printer check`, then reload it (see
[Running Kiseki](06-running-kiseki.md#reloading-the-config)). On the
console, `PARK` now runs the four lines in order. The name may be typed
in any case.

When `PARK` ends, the positioning mode is set back to what it was before
the call, so its `G91` does not leak into the lines that follow.

### Parameters

The lift is fixed at 10 mm. A *parameter* lets the caller choose it:

```kdl
gcode-macro "PARK" {
    description "Lift the nozzle and move it to the back left corner"
    param "LIFT" type="number" default=10 min=0 max=50 description="How far to lift, mm"
    gcode """
        G91
        G1 Z{LIFT} F600
        G90
        G1 X10 Y200 F6000
        """
}
```

`PARK` lifts 10 mm, and `PARK LIFT=25` lifts 25. `{LIFT}` is an
*expression*: when the line runs, its value replaces it, and the line
`G1 Z25 F600` is what reaches the printer. `PARK LIFT=80` is refused
before any line runs, because 80 is above `max`.

### Printer state

The corner at X10 Y200 suits one printer only. The macro can read the
axis limits from the config instead, and check that the printer is homed
before it moves:

```kdl
gcode-macro "PARK" {
    description "Lift the nozzle and move it to the back left corner"
    param "LIFT" type="number" default=10 min=0 max=50 description="How far to lift, mm"
    gcode """
        IF {not printer.toolhead.homed.all}
          ABORT PARK: home the printer first (G28)
        END
        LET z={min(printer.toolhead.position.z + LIFT, printer.config.axes.z.max)}
        G90
        G1 Z{z} F600
        G1 X{printer.config.axes.x.min + 10} Y{printer.config.axes.y.max - 10} F6000
        ECHO parked at Z{z}
        """
}
```

Names that start with `printer.` read the printer's state when the line
runs. `IF` ... `END` runs its lines only when the condition is true.
`ABORT` ends the macro with a message. `LET` sets a *local variable*, and
`ECHO` prints a line on the console. The rest of this chapter describes
each of these in full.

## Defining a macro

A macro is a `gcode-macro "NAME"` node at the top level of the printer
config. It is convenient to keep your macros in a file of their own and
`include` it.

### The name

A macro's name consists of upper-case letters, digits and `_`, and
starts with a letter. It may not look like a numbered G-code command
(`G29`, `M900`), be the name of a command in
[Supported G-code](14b-supported-gcode.md), or be a control word (`IF`,
`ELSEIF`, `ELSE`, `END`, `WHILE`, `LET`, `ECHO`, `ABORT`, `PROGRESS`).
A macro can take the name of a command, or of another macro, to replace it;
see [Overriding a command or a macro](#overriding-a-command-or-a-macro).

A macro may take a name from the harmless list, such as
`SET_PRINT_STATS_INFO`. It then runs where the line would otherwise have
been skipped.

A macro whose name is also a word of the `ks` console, such as `PAUSE`
or `STATUS`, loads with a warning. On the console the lower-case word
runs the console's command and the upper-case word runs the macro.

### Children and properties

| child or property | meaning |
|---|---|
| `description "..."` | One line of text, shown by front ends. |
| `param "NAME" ...` | A parameter; see below. Any number of them. |
| `gcode """..."""` | The body. Required. If it contains `\` or `"`, write it as a raw string, `gcode #"""..."""#`. It can also be kept in a file: `gcode file="macros/park.gcode"`, relative to the config file. |
| `rename-previous="NAME"` | The macro overrides the macro or command of its name, which is then called `NAME`; see [Overriding a command or a macro](#overriding-a-command-or-a-macro). |
| `restore-modes=#false` | Do not restore the positioning modes when the macro ends; see [Modes](#modes). |
| `visible=#false` | Front ends do not list the macro. Use it for helpers that other macros call. |
| `group="calibration"` | Front ends list the macro under this group. |

`visible` and `group` change only how front ends list the macro, not how
it runs.

### Parameters

```kdl
param "NAME" type="number" default=10 min=0 max=50 description="..."
```

| property | meaning |
|---|---|
| `type` | `number`, `bool` or `string`. Required. |
| `default` | The value when the call leaves the parameter out. Without a default, the parameter is required. |
| `min`, `max` | Bounds of a number parameter, checked at every call: a number, or an expression over the config's limits; see below. |
| `required` | `#true` says explicitly that there is no default. `#false` needs a default. |
| `description` | What the parameter does, for front ends. |

A parameter's name is upper case: letters, digits and `_`.

A default is a value of the parameter's type, or an expression written as
`"{...}"`, such as `default="{printer.config.axes.x.min + 5}"`. A default
expression is evaluated at the call and may use only `printer.` names. On
a string parameter, a default such as `"layer {printer.job.layer}"` is a
template: text with expressions inside.

A bound can follow the printer's config instead of repeating a number
from it:

```kdl
param "EXTRUDER" type="number" min="{printer.heaters.hotend.min_extrude_temp}" max="{printer.heaters.hotend.max_target}"
param "HEIGHT" type="number" min=0 max="{printer.config.axes.z.max - 10}"
```

A bound is evaluated once, when the config loads, so it may read only
values that the config fixes: `printer.config.axes.*.min` and `.max`,
`printer.config.kinematics.*`, a heater's `max_target` and
`min_extrude_temp`, and a toolhead's `nozzle_diameter` and
`filament_diameter`. Any other name, such as
`printer.heaters.hotend.temp`, is a load error.

## Calling a macro

A macro is called like an extended command, with `KEY=value` parameters
in any order and in any letter case:

```text
PARK LIFT=25
SAY T="Hello World"
```

Write values without spaces around the `=`. A number is a plain decimal
such as `0.45` or `-3`, and a bool is `true` or `false`. A value that
contains spaces goes in double quotes, and a quoted value is always a
string. Inside the quotes, `\"` is a quote character and `\\` a
backslash. From a shell, put the G-code quotes inside the shell's:

```sh
ks print --run SAY 'T="Hello World"'
```

`ks print --run` runs a macro as a print of its own; see
[Pressure-advance tower](#pressure-advance-tower) for what that changes.

The call is refused before any line runs if it gives an unknown
parameter, gives a parameter twice, leaves out a required one, or gives a
value of the wrong type or out of range.

## The body

Each line of the body is a G-code line, which may contain `{}`
expressions, a control line, or a comment (`;`) or empty line.

A macro runs one line at a time, and each line's expressions are
evaluated when that line is reached. A test that follows a `G28`
therefore sees the result of the homing.

### Control lines

| line | effect |
|---|---|
| `IF {cond}` ... `ELSEIF {cond}` ... `ELSE` ... `END` | Runs the first branch whose condition is true. `ELSEIF` and `ELSE` are optional. |
| `WHILE {cond}` ... `END` | Runs its lines while the condition is true. The condition is tested before every pass. |
| `LET name={expr}` | Sets a local variable. |
| `ECHO text` | Prints the text, with its expressions filled in. |
| `PROGRESS {fraction} text` | When the macro runs as a print, sets the print's progress, 0 to 1. The text after it is accepted and not shown. |
| `ABORT text` | Ends the macro, and every macro that called it, with this message. |

Every `IF` and every `WHILE` is closed by its own `END`. There is no
`FOR`. A counted loop is a `WHILE` over a local:

```text
LET n=0
WHILE {n < 10}
  G1 Z{0.2 * (n + 1)}
  LET n={n + 1}
END
```

### Local variables

`LET` sets one or more locals:

```text
LET a=1 b={a + 1}
LET s="layer {n} of {total}"
```

* Write `LET` without spaces around the `=`.
* The value is a number, `true`, `false`, one `{expression}`, or a quoted
  string. A quoted string may contain expressions.
* The type of a local is fixed by the first `LET` that sets it.
* Locals exist for one run of the macro. By convention their names are
  lower case, which keeps them apart from the parameters.

A local must be set before it is read, on every path through the body.
One that is set only inside an `IF` branch or a `WHILE` body does not
count as set after the block. Set it before the block, or in every
branch including an `ELSE`.

### A computed command word

The command word of a line can itself be an expression:

```text
{cmd} T="text"
{prefix}_HEAT TARGET=60
```

When the line runs, the word is looked up as usual: it can be a macro or
any G-code command, but not a control word.

### Braces and stars

To write a literal brace in a body, double it: `ECHO {{x}}` prints `{x}`.
Braces have this meaning only in macro bodies. On the console and in a
print file, `{` is an ordinary character.

G-code reads `*` as the start of a checksum, so a `*` outside braces is
a load error. Write `X{a * 2}`, not `X{a}*2`.

## Expressions

An expression is written between `{` and `}`. Its value is inserted into
the line when the line runs.

### Types and literals

There are three types: *number*, *bool* and *string*. A value is never
converted from one type to another, and an operator or function given a
value of the wrong type is a load error.

| literal | type |
|---|---|
| `12`, `0.45`, `-3` | number |
| `pi` | number, π to 28 digits |
| `true`, `false` | bool |
| `"text"` | string. Inside the quotes, `\"` is a quote and `\\` a backslash. |

Written into a G-code line, a number appears as a plain decimal, a bool
as `true` or `false`, and a string as its text.

### Operators

From the lowest precedence to the highest:

| operators | operands | result |
|---|---|---|
| `c ? a : b` | `c` a bool; `a` and `b` of one type | `a` if `c` is true, else `b` |
| `or` | bools | bool; the right side is evaluated only when needed |
| `and` | bools | bool; the right side is evaluated only when needed |
| `not` | a bool | bool |
| `==` `!=` | two values of one type | bool |
| `<` `<=` `>` `>=` | numbers | bool |
| `+` `-` | numbers | number |
| `*` `/` `%` | numbers | number; `%` is the remainder |
| `-` (unary) | a number | number |

Parentheses group as usual. Comparisons do not chain: write
`a < b and b < c`, not `a < b < c`. Strings can be compared with `==`
and `!=` only. To join strings, use a quoted value in `LET`.

### Functions

| function | result |
|---|---|
| `min(a, b, ...)`, `max(a, b, ...)` | the smallest or largest of one or more numbers |
| `abs(x)` | the absolute value |
| `round(x)` | `x` rounded to a whole number |
| `round(x, digits)` | `x` rounded to `digits` decimal places, 0 to 28 |
| `floor(x)`, `ceil(x)` | `x` rounded down or up to a whole number |
| `sqrt(x)` | the square root |

An expression can also name the macro's parameters, its locals, and the
`printer.` names described in the next section.

### Numbers are exact decimals

`0.2` is exactly two tenths, and `+`, `-` and `*` are exact. Adding `0.2`
two hundred times gives exactly `40`, so a loop such as

```text
LET pa=0
WHILE {pa <= 0.08}
  LET pa={pa + 0.005}
END
```

makes exactly the number of passes you expect.

Division and `sqrt` are exact when the result can be written exactly:
`1/8` is `0.125`. Otherwise they round to 28 significant digits, so
`1/3*3 == 1` is false. Compare such results with a tolerance, or after
`round(x, digits)`.

Values read from the printer, such as positions and temperatures, come
from floating-point numbers. A position may read `10.000000000000002`, so
compare these with a tolerance too:

```text
IF {abs(printer.toolhead.position.z - 10) < 0.001}
```

## Printer state

A `printer.` name reads one value of the printer's state: an object's
id, then one of its fields. `printer.heaters.bed.temp` is the field
`temp` of the object `heaters.bed`. `printer.toolhead.live_position.x` is
the member `x` of the field `live_position` of the object `toolhead`.
These are the objects and fields of the daemon's API, and a name gives
the same value, unit and words as the API.

A name that contains a `-` is written with brackets and quotes:
`printer.heaters["hotend-2"].temp`.

### Finding the names

`ks model list` shows the ids of your printer's objects, and
`ks model get heaters.bed` shows one object's fields with their values. The
API's `objects.list` and `objects.schema` give the same, with types, units
and a one-line description of each field
([The API](14g-api.md#the-state)).

A macro can read any field whose type is a number, an integer, a bool or
a string. A structure is read one member at a time:
`printer.toolhead.homed.z`, not `printer.toolhead.homed`. Arrays, such as
`config.errors` or the file list, cannot be read. A name that does not
exist is a load error, and the message lists what does exist. Names from
earlier versions, such as `printer.state`, are load errors whose message
gives the new name.

### The names

The table lists every readable name, without the `printer.` in front.
`<name>` stands for a name from the config, such as `heaters.hotend`.

| object | fields |
|---|---|
| `toolhead` | `position.x` `.y` `.z` `.e`: where the queued moves end, in G-code coordinates, mm. `live_position.x` `.y` `.z`: where the nozzle is now, in machine coordinates, mm. `homed.x` `.y` `.z`. `offset.x` `.y` `.z` (mm). `filament_diameter`, `nozzle_diameter` (mm), from the toolhead's `extruder` in the config. `name`: the toolhead's name in the config (`toolhead "t0"`). `tool`: its tool number. `heater`, `part_fan`: the ids of its heater and part fan (`heaters.hotend`). `firmware_retraction`: its extruder has `retraction` (`G10`, `G11`). `active`, `id`. |
| `homed` | `x`, `y`, `z`, and `xy`, `xz`, `yz`, `all`: whether those axes are all homed. The same names work under `toolhead.homed`. |
| `machine` | `state`: `ready`, `faulted`, `configured` and the other machine states. `reason`, `fault_released`, `release_in_s`, `idle_timeout_s`, `idle_release_in_s`, `age_s`, `clock_samples`, `lock_hold_max_s`. `motor_position.x` `.y` `.z` (mm). `mesh_correction.x`, `.y`, `.mesh`, `.logical_z`, `.motor_z` (mm), `.fade` (0 to 1). |
| `motion` | `velocity`, `accel`, `square_corner_velocity`: the limits for moves queued from now on, the config's or lower ones set by `SET_VELOCITY_LIMIT`. `last_move.cruise`: the cruise speed of the last queued move after every limit and the `M220` factor, mm/s; a short move may not reach it. |
| `shaper` | `x.type`, `y.type`: `zv`, `mzv`, `zvd` or `none`. `x.frequency` (Hz), `x.damping`, and the same for `y`. |
| `gcode_offset` | `x`, `y`, `z`: the live G-code offset, mm. |
| `factors` | `speed`, `flow`: the `M220` and `M221` factors in percent, including an `M220` earlier in the same macro. |
| `config` | `axes.x.min`, `.max` and the same for `y` and `z` (mm). `axes.x.homing` and the same for `y` and `z`: what the axis homes against, `switch`, `sensorless`, `eddy` or `load_cell`; no value without homing. `kinematics.max_velocity`, `.max_accel`, `.square_corner_velocity`. `file`, `ok`. |
| `capabilities` | `probe`, `bed_mesh`, `z_tilt`, `quad_gantry_level`, `eddy_calibration`, `resonance_x`, `resonance_y`, each with `.available` (whether the config allows that procedure) and `.reason` (why not; no value when it does). A start macro can level with what the printer has: `IF {printer.capabilities.z_tilt.available}`, `Z_TILT_ADJUST`, `END`, and `IF {printer.capabilities.quad_gantry_level.available}`, `QUAD_GANTRY_LEVEL`, `END`. |
| `heaters.<name>` | `temp`, `target`, `max_target` (°C). `min_extrude_temp`: the `min-extrude-temp` of the extruder that uses this heater, °C, also when `allow-cold-extrusion` turns that limit off; no value for a heater without an extruder. `duty`: the heater's output, 0 to 1. `kind`: `bed`, `hotend`, `chamber` or `other`. `control`, `c_per_code`. |
| `fans.<name>` | `duty`: the speed the fan runs at, 0 to 1 of its `max-power`; while its heater or the cooling rule holds it on, at least the held speed. `set_duty`: the speed set by `M106`, `SET_FAN_SPEED` or a rule. `forced`, `heater`, `rule`. |
| `sensors.<name>` | `temp` (°C), `fault`. |
| `leds.<name>` | `brightness` (0 to 1), `kind`. |
| `devices.<name>` | `board`, `image_id`, `clock_ppm`, `clock_samples`, `clock_uncertainty_us`, `drivers_unreleased`, `link_failed`, `link.sent_bytes`, `link.received_bytes`, `link.sent_messages`, `link.received_messages`. |
| `steppers.<name>` | `device`, `index`, `mm`, `usteps`. `driver`: `tmc2209` or `tmc5160`, no value for a driver Kiseki does not set up. |
| `job` | `state`: `running` during a print; for a macro typed on the console during a pause, `pausing` while the pause takes effect and then `paused`; `none` outside a print. `name`, `id`, `progress`, `layer`, `z_mm`, `line`, `read_line`, `total_lines`, `bytes`, `total_bytes`, `elapsed_s`, `paused_s`, `remaining_s`, `waiting`, `reason`, `current_object`, `object_count`. `objects.*`: see below. |
| `last_job` | `status.` followed by any field of `job` except `objects`. |
| `daemon` | `summary`: what the daemon is doing, `idle`, `printing` and so on. `estop_latched`, `queue_pending`, `queue_running`, `last_error`, `session`, `instance`, `started_wall`, `version`. |
| `mesh` | `mesh.active`, `mesh.shift`, `mesh.stats.min`, `.max`, `.mean`, `.range`, `.rms_from_plane` (mm), `age_s`. |
| `files` | `dir`. |
| `probes.<name>` | The bed probes: the eddy probe, the load cell Z homes against, and `probes.z` for a switch Z homes against when it can probe. `kind`: `eddy`, `switch` or `load_cell`. `offset.x`, `.y`: the probe minus the nozzle (mm). `z_endstop`: Z homes against it. `last.x`, `.y`, `.z`, `.spread` (mm), `.samples`, `.method` (`scan`, `tap` or `touch`): the last measurement of `PROBE` or `ks probe-at`, [described below](#using-a-probed-height). |
| `accelerometers.<name>` | `device` (`devices.toolhead`), `chip`: `adxl345` or `lis2dw12`. |
| `calibration.eddy` | Only with an eddy probe. `probe`, `problem`, `closed`, `uncalibrated`. `calibrated.points`, `.rms_mm`, `.max_residual_mm`. `correction.offset_mm`, `.scale`, `.at_mm`: what a homing by tap found the probe to be off by; `correction` is `null` when none is in force. `last_reading.at`, `.text`, `.freq_hz`, `.std_hz`, `.height_mm`, `.samples`, `.errors`, `.far`, and `last_reading_t_s`. `last_result.ok`, `.message`, `.calibration.points`, `.calibration.rms_mm`, `.calibration.max_residual_mm`. `session.id`, `.started_by`, `.step`. `sweep.index`, `.total`, `.z`. |
| `sim` | `can_bus_frames`, `toolhead.x` `.y` `.z`. |

`printer.toolhead` is the active toolhead. `printer.toolheads.t<n>` is
the toolhead with tool number `n` (its `tool=`, 0 when left out), with the
same fields: on a printer with one toolhead, numbered 0, `printer.toolhead`
and `printer.toolheads.t0` are the same. `toolheads.t0` exists on every
printer; on one whose toolhead has another number, it is an empty toolhead
that is not active: its `name` is a load error, its positions have no
value and its `homed` flags are false.

### When a value is read

A macro reads the state at the moment the expression is evaluated, and
the state shows what the printer has actually done. A heater target set
by an `M104` that is queued behind moves becomes visible only once those
moves have run. If that matters, put `M400` first.

Most objects are read from the machine at that moment, `daemon` and
`job` included, so a print's first macro sees its own print. A few are
read as the daemon last published them, at most a quarter of a second
earlier: `config.file`, `config.ok`, `last_job`, `files`,
`calibration.eddy` and `sim`. `config.axes` and
`config.kinematics` are fixed when the config loads, and so are a heater's
`max_target` and `min_extrude_temp` and a toolhead's `nozzle_diameter` and
`filament_diameter`.

### Values that are not there

A field that has no value at the moment, `null` in the API, is an error
when a macro reads it. The error says why: "the axis is not homed", "no
input shaper on X", "no value now". In particular:

* `toolhead.position.x`, `.y`, `.z` and `toolhead.live_position.*` need
  the axis homed. `toolhead.position.e` always reads.
* `motion.last_move.cruise` is an error before any move, after a fault or
  homing, and in a print before its first move.
* `shaper.x.frequency` and `.damping` are an error while the axis has no
  shaper.
* `probes.<name>.last.*` is an error while the probe has no valid
  measurement.
* `toolhead.filament_diameter` and `.nozzle_diameter` are a load error in
  a config whose toolhead has no `extruder`, and `toolhead.name` in a
  config with no toolhead.

`toolhead.position.*` and `motion.last_move.cruise` are computed only for
macros, and always read `null` in the API. `homed.all`, the pairs and
`printer.homed.*` exist only for macros.

### Using a probed height

The statement after a `PROBE` reads that `PROBE`'s result:

```kdl
gcode-macro "CHECK_CORNER" {
    gcode """
        PROBE X=30 Y=30
        LET height={printer.probes.z.last.z}
        IF {abs(height) > 0.2}
            ECHO The corner is off by {height} mm
        END
        """
}
```

`probes.z` is the switch probe. An eddy probe or a load cell has the name
from the config, such as `probes.eddy`.

| field | meaning |
|---|---|
| `last.x`, `last.y` | The measured point of the bed, mm: the nozzle's position plus the probe's offset. |
| `last.z` | The height of the bed there, mm. 0 is the height where Z homing measured the bed, and a positive value is a higher bed. |
| `last.spread` | The largest difference between the readings, mm. |
| `last.samples` | The number of readings. |
| `last.method` | `scan` for an eddy probe, `touch` for a switch or a load cell. |

The height belongs to the Z homing it was measured after. `last` has no
value once Z is homed again or is no longer homed, for example after
`Z_TILT_ADJUST`, `M84` or a `FORCE_MOVE` of Z. It has none after a `PROBE`
that failed either. A `PROBE` line that cannot be read, such as `PROBE X=a`
or one with an unknown parameter, does not run, so `last` keeps the value it
had. The points of a bed mesh, a Z tilt or a gantry level do not appear in
it.

### The objects of a print

| name | value |
|---|---|
| `printer.job.objects.count` | The number of objects the print file labels. 0 outside a print, and for a file without labels. |
| `printer.job.objects.all.<x\|y\|z>.min` `.max` `.center` | The bounds of all labelled objects together, mm. |
| `printer.job.objects.<index>.<x\|y\|z>.min` `.max` `.center` | One object's bounds, mm. Objects are numbered from 0 in file order. |

The labels are read from the print file before its first line runs, so a
start-of-print macro sees them even though the label lines come later.
The X and Y bounds come from the labels' outlines and centres, and the Z
bounds from the extruding moves between each object's
`EXCLUDE_OBJECT_START` and `EXCLUDE_OBJECT_END`. `.center` is halfway
between `.min` and `.max`.

Reading a bound that an object does not have is an error: an object with
no outline and no centre has no X and Y bounds, and one that extrudes
nothing has no Z bounds. In a print whose file was not read ahead, a
streamed print or a macro run as a print, every one of these names is an
error.

### Extensions

`printer.ext.<extension>.<key>` reads a value that an extension
publishes. It is a string unless a plugin manifest declares its type,
and it is checked when it runs, not when the config loads. Extensions
cannot publish values yet, so reading one is always the error
"no extension `<name>` is running".

### Macros run without the daemon

`ks-printer run` and `ks-printer exec` run the daemon's core in their own
process and read every name. `ks-device tick-bench`, which replays a
print file without the daemon, reads only the toolhead's `position`,
`live_position`, `homed`, `filament_diameter` and `nozzle_diameter`;
`machine.state`; `job.state` and `job.objects.*`; `gcode_offset`;
`factors`; a heater's `temp` and `target`; a fan's `duty`; a sensor's
`temp`; `motion`; `shaper`; and `config.axes` and `config.kinematics`.
Any other name is an error there.

## Modes

When a macro ends, for any reason, the positioning and extrusion modes
(`G90`/`G91` and `M82`/`M83`) are set back to what they were when it
started. A macro whose purpose is to set a mode says
`restore-modes=#false` on its node:

```kdl
gcode-macro "RELATIVE" restore-modes=#false {
    gcode "G91"
}
```

`G92` offsets, the feed rate and the `M220`/`M221` factors stay as the
macro left them.

## Overriding a command or a macro

A macro written again replaces the earlier one. This is how your printer's
file changes a macro of a file it includes: it writes the whole macro anew,
and nothing of the included one stays.

To add to a macro and keep it, give the earlier one a new name with
`rename-previous` and call it from the new one:

```kdl
include "macros.kdl"            // defines PRINT_START

gcode-macro "PRINT_START" rename-previous="PRINT_START_BASE" {
    gcode """
        SET_LED LED=chamber WHITE=1
        PRINT_START_BASE {args}
        """
}
```

Every call of `PRINT_START`, also one inside another macro, now runs the new
macro. There must be a `PRINT_START` before it, in an included file or
higher up in the same file.

A built-in command is overridden in the same way:

```kdl
gcode-macro "G28" rename-previous="G28_BASE" {
    gcode """
        SET_LED LED=chamber WHITE=0.2
        G28_BASE {args}
        SET_LED LED=chamber WHITE=1
        """
}
```

The command works under its new name exactly as before: `G28_BASE X Y`
homes X and Y. Inside the macro, use the new name. A macro that calls its
own name is a load error.

### Handing on the arguments

`{args}` stands for the arguments of the call that the macro does not
declare itself. To read or change one, declare it as a parameter and pass
it on yourself:

```kdl
gcode-macro "M104" rename-previous="M104_BASE" {
    param "S" type="number" default=0
    gcode "M104_BASE {args} S{S > 0 ? S + 5 : 0}"
}
```

`M104 S200 T0` then runs `M104_BASE T0 S205`. The parameters of a numbered
command such as `M104` or `G28` are its letters. A `bool` parameter is true
when the letter is there: with `param "X" type="bool" default=#false`, `X`
is true in `G28 X`.

Over another macro, `{args}` also makes that macro's parameters known to
yours. A call is checked against them, front ends show them, and the body
can read them by name without declaring them. A macro without `{args}` in
its body accepts only the parameters it declares.

### What cannot be overridden

The moves `G0`, `G1`, `G2` and `G3`, the modes `G90`, `G91`, `M82` and
`M83`, `G92`, the emergency stop `M112`, `EXCLUDE_OBJECT` and its labels
`EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START` and `EXCLUDE_OBJECT_END`
keep their meaning. So do the commands of plugins.

An override changes G-code only. The **Home** buttons, `ks home` and the
heater and fan controls do not send G-code, so they run the built-in
operation.

## Limits

* One run may make at most 100 000 `WHILE` passes in total, counting
  every loop of every macro it calls. A loop that never ends therefore
  fails within a fraction of a second.
* Macros may call macros at most 8 deep. A macro that calls itself,
  directly or through others, is a load error.
* Cancel, pause, a fault and an emergency stop take effect before the
  next line of a macro, also inside a loop that moves nothing.
* During a print, a macro typed on the console may contain only the lines
  the console accepts during a print
  ([What the console accepts during a print](10-ks-tool.md#what-the-console-accepts-during-a-print)).
  The print waits while the macro runs.

## Plugin commands

A plugin declares its commands in its `plugin.kdl`, with parameters
written as a macro's ([Writing a plugin](15-writing-a-plugin.md)). A macro calls one
as it calls another macro, and the call is checked when the config loads
in the same way: `EXAMPLE_SWEEP AXIS=x FREQ_END=500` is a load error when
the plugin declares `FREQ_END` with `max=200`. A macro reads the plugin's
published values as `printer.ext.<plugin>.<field>`, with the types its
manifest gives. Front ends list plugin commands beside the macros.

In a print, a plugin command waits for the motion before it to end. One that
says that it moves nothing (`during-job` in the manifest) does not, and a
macro may call it from the console during a print too.

When the plugin's program is not running, a call fails with "plugin NAME
is not running" and the reason, and so does the macro or print that made
it. The same happens when the program stops in the middle of a command: the
motion comes to a planned stop. Neither is a fault, and the machine stays
ready.

## Errors

Most mistakes are found when the config loads. `ks-printer check`
reports each with its file, line and column:

```text
printer.kdl:231:22: error: macro PA_TOWER: unknown name `heigth` (did you mean `HEIGHT`?)
```

Load errors include syntax errors, unknown names, functions and
commands, type mismatches, unclosed blocks, recursion, and locals that
may be read before they are set. A call to another macro or to a plugin
command is checked as well: an unknown or missing parameter, and a
written-out value of the wrong type or out of range.

Errors that can only happen while the macro runs end it and fail
whatever called it: the console line, or the print. Examples are a
division by zero, a refused G-code line and a fault. The message names
the macro, the file and the line:

```text
PA_TOWER (printer.kdl:251): G1 X137.5 Y97.5 E0.598 F2400: (the reason)
```

The complete rules for quoting and substitution are in
[`docs/config.md`](../config.md#macros).

## Pressure-advance tower

`configs/printers/ender3-skr-mini-eddy.kdl` contains `PA_TOWER`, a macro
that prints a single-wall square tower. Pressure advance rises evenly
from `START` on the first layer to `END` on the last, so the height at
which the corners look best tells you the value to use.

| parameter | default | meaning |
|---|---|---|
| `START`, `END` | 0, 1 | pressure advance at the bottom and at the top, s |
| `HEIGHT`, `SIZE` | 40, 40 | tower height and side length, mm |
| `LAYER`, `WIDTH` | 0.2, 0.45 | layer height and line width, mm |
| `FEED`, `FIRST_FEED` | 40, 20 | print speed and first-layer speed, mm/s |
| `X`, `Y` | the centre of the travel | the tower's centre, mm |

The defaults suit a Bowden extruder. For direct drive, use an `END` of
about 0.1.

The macro refuses to start if the tower and its prime line do not fit the
bed, if the tower is taller than the Z travel, or if the hotend is below 170
°C. Heating and homing are up to you. Heat in the Temperatures panel, press
**Home all**, then start `PA_TOWER` from the **Macros** panel, which asks
for the parameters. Or on a console:

```text
ks console
> M140 S60
> M104 S200
> G28
> M190 S60
> M109 S200
> print --run PA_TOWER START=0 END=1
```

`print --run` runs the macro as a print. It then shows progress and can
be paused, resumed and cancelled like a file. Typed as a plain console
line, the macro runs as one console command instead. A macro run as a
print is a print like any other: a `SET_INPUT_SHAPER` inside it, for
instance, is undone when it ends. To keep such a setting, run the macro
as a console line.

To read the result, find the height at which the corners are sharpest,
with neither a bulge after the corner nor a gap before it. The pressure
advance at that height is

```text
PA = START + (END - START) * (height - LAYER) / (LAYER * (layers - 1))
```

where `layers` is the layer count that the macro prints when it ends.
With the defaults this is about one fortieth of the height in mm. Set the
value in the config (`pressure-advance` in the toolhead's `extruder`) or with
`SET_PRESSURE_ADVANCE ADVANCE=...`. If the best band is wide, narrow the
range and print again.

## Ringing tower

Both example configs, `ender3-skr-mini-eddy.kdl` and
`trident-manta-ebb36.kdl`, contain three macros that find the resonance
frequency of X and Y with a test print and a ruler. The result is the
`input-shaper` line of an axis in the config
([Input shaping](03f-motion.md#input-shaping)).

| macro | effect |
|---|---|
| `RINGING_TOWER` | Prints a tower with input shaping off, in bands of rising speed. |
| `RINGING_RESULT` | Turns a count of ripples and a length into a frequency and a config line. |
| `SHAPER_TOWER` | Prints the tower with shaping on and a different frequency in each band, to compare. |

### How it works

The tower is a single-wall square. Each band's walls are printed at one
speed, and the speeds are spread evenly from `V_MIN` to `V_MAX`. At each
corner one axis stops and rings, and the ringing shows in the next wall
as ripples. Their spacing is the wall's speed divided by the frequency.

The ripples on a wall come from the toolhead moving across that wall:

* The walls parallel to X, front and back, show the ringing of Y.
* The walls parallel to Y, left and right, show the ringing of X.

Measure Y on the back wall, not the front one. Each layer starts at the
front left corner with a Z move, and the ringing has mostly died away
before the front wall begins. For X, either side wall will do.

Just after a corner the toolhead is still accelerating, and the ripples
there are squeezed. The first two layers of each band therefore have a
*notch*, a 1 mm gap in each wall that marks where counting can start. The
toolhead slows down again before the next corner, so counting also ends
before the wall does. The band table that the macro prints gives both
positions.

After every wall the macro compares the speed the planner actually gave
the wall with the band's speed, and aborts the print if they differ by
more than 0.5 %. Every band of a finished tower therefore ran at the
speed in its table. Changing the speed factor (`M220`) during the print
aborts it in the same way.

### Printing the tower

```text
ks console
> G28
> print --run RINGING_TOWER
```

The tower runs only as a print: with `print --run`, with the API's
`job.start`, or as a line of a G-code file. As a plain console line it is
refused. From the web interface, upload a G-code file whose one line is
`RINGING_TOWER ...` and print it.

X, Y and Z must be homed. The macro heats the bed and the hotend itself
and waits for both. It turns input shaping off, prints a prime line, a
brim and the bands, then retracts, lifts, parks at the rear left of the
bed and turns the heaters and the part fan off. When the print ends,
however it ends, the input shapers and velocity limits that were in
force before it come back.

Before it heats or moves, the macro checks its parameters and refuses
with a message that says what to change. For example, it refuses a
`V_MAX` above the velocity limit, a side shorter than
`V_MAX² / ACCEL + 20` mm, and a tower that does not fit on the bed.

| parameter | default | meaning |
|---|---|---|
| `V_MIN`, `V_MAX` | 30, 50 mm/s | speed of the bottom band and of the top band |
| `BANDS` | 5 | number of bands, 2 to 10 |
| `BAND_HEIGHT` | 5 mm | height of each band; at least 4 layers |
| `SIZE` | 40 mm | side of the square |
| `ACCEL` | 3000 mm/s² | acceleration asked for; capped at the config's `max-accel` |
| `LAYER`, `WIDTH` | 0.2, 0.45 mm | layer height and line width |
| `FIRST_FEED` | 20 mm/s | speed of the prime line, the brim and the first layer |
| `HOTEND`, `BED` | 200, 60 °C | temperatures. `BED=0` leaves the bed alone. `HOTEND` must be at least 180, and at least 10 °C above `min-extrude-temp` if that is higher than 170. |
| `FAN` | 1 | part fan from the second layer, 0 to 1 |
| `BRIM` | 5 | brim loops |
| `RETRACT` | 1 mm | retraction for the two travels |
| `X`, `Y` | the centre of the travel | the tower's centre |

**Where the bed is.** The macros do not read
[`bed-bounds`](03f-motion.md#bed-bounds). They take the bed to run from 0
(or from `position-min`, if that is higher) to the axis maximum on X and
Y, and keep everything at least 5 mm inside that area. If your bed is
smaller or offset, check `X` and `Y` yourself. The default centre is the
centre of the travel, which is not always the centre of the bed. On the
Trident, for example, Y travel runs from −65 to 300, so the tower is
centred at Y 117.5. Give `Y=150` to centre it on the 300 mm bed.

**Acceleration.** The tower never exceeds the config's `max-accel`.
Below 2000 mm/s² the walls ring little, and the tower prints with a
warning. With the Ender 3 config as shipped (`max-velocity` 50,
`max-accel` 500) the ripples may be too small to read. If your printer
can take it, raise `max-accel` to between 2000 and 3000 mm/s² and
`max-velocity` to about 100 mm/s for this test, print with a higher
`V_MAX`, and set the values back afterwards.

**Speeds.** Higher speeds spread the ripples further apart. On the
Trident use `V_MIN=60 V_MAX=120`: at 40 Hz the ripples are then 1.5 to
3 mm apart, where the defaults give less than 1.3 mm. Mind the hotend's
flow: the top band at 120 mm/s needs 10.8 mm³/s.

The print's output starts with the band table:

```text
ringing tower: 5 bands of 25 layers, side 40 mm, acceleration 500 mm/s^2, input shaping off
band 1: Z 0.4 to 5.2 mm, 30 mm/s, notch 0.9 mm from each corner on its first 2 layers, count crests from the notch to 39.1 mm
...
band 5: Z 20.4 to 25.2 mm, 50 mm/s, notch 2.5 mm from each corner on its first 2 layers, count crests from the notch to 37.5 mm
```

After the table, and again as its last line, it prints the
`RINGING_RESULT` command for this tower:

```text
to measure it, with these values: RINGING_RESULT AXIS=<X or Y> BAND=<band> N=<ripples> D=<mm> V_MIN=30 V_MAX=50 BANDS=5
```

Copy that line. It carries the tower's own `V_MIN`, `V_MAX` and `BANDS`,
which `RINGING_RESULT` requires.

### Measuring

Work on one wall, on a layer of the band above its two notch layers:

1. Find the first crest past the notch.
2. Count `N` whole ripples from there, crest to crest, and stop before
   the counting limit in the table. Count as many as you can see clearly,
   even if that is only 2 or 3. A longer span is more accurate.
3. Measure the length `D` that they span, in mm.

The frequency is `f = V × N / D`, with `V` the band's speed in mm/s.
`RINGING_RESULT` does the arithmetic. Replace the four `<>` in the
copied line with what you measured:

```text
> RINGING_RESULT AXIS=Y BAND=5 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5
Y, measured on a wall parallel to X: band 5 ran at 50 mm/s, 10 ripples over 12.5 mm, spacing 1.25 mm: 40 Hz
config, inside axis "y" { }: input-shaper "mzv" frequency=40 damping=0.1
to try it without editing the config: SET_INPUT_SHAPER AXIS=Y TYPE=mzv FREQUENCY=40 DAMPING=0.1
```

Here band 5 ran at 50 mm/s and 10 ripples span 12.5 mm, so the
frequency is 50 × 10 / 12.5 = 40 Hz.

Measure several bands. They ran at different speeds, so their
frequencies should agree within a few percent. A band that disagrees was
probably miscounted.

`RINGING_RESULT` moves nothing and can run anywhere. `V_MIN`, `V_MAX`
and `BANDS` have no defaults, because reading a tower with the wrong
speeds would give a wrong frequency without any warning. `TYPE` (`mzv`,
`zv` or `zvd`; default `mzv`) and `DAMPING` (default 0.1) set what the
printed line contains. A result outside 5 to 500 Hz is refused, and one
outside 15 to 150 Hz comes with a note to count again.

Put the printed line inside the axis node of your config:

```kdl
axis "y" {
    ...
    input-shaper "mzv" frequency=40 damping=0.1
}
```

### Shaper tower

`SHAPER_TOWER FREQ_X=<Hz> FREQ_Y=<Hz>` prints the same tower with
shaping on and without notches. Every band runs at `SPEED` (default
50 mm/s). The shaper frequency of each axis steps from `FROM` (0.7) to
`TO` (1.3) times the given one over `BANDS` (7) bands. `TYPE` defaults to
`mzv`, `DAMPING` to 0.1 and `BAND_HEIGHT` to 3 mm. The table comes first:

```text
shaper tower: mzv, damping 0.1, 7 bands of 15 layers, 50 mm/s, acceleration 500 mm/s^2
band 1: Z 0.4 to 3.2 mm, X 28 Hz, Y 24.5 Hz
...
```

Pick the band with the least ripple, on the walls parallel to Y for X
and on the walls parallel to X for Y, and read its frequency from the
table. Print it again with `TYPE=zv` or `TYPE=zvd` to compare shaper
types; a longer shaper rounds corners more.

The toolhead stops once at the start of each band, where the shaper
changes, and may leave a small blob at the seam. Everything else is as
for `RINGING_TOWER`: it runs only as a print, makes the same checks, and
the shapers it set end with the print.
