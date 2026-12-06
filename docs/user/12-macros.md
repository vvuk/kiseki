# 12. Macros

A macro is a named G-code command of your own, declared in the printer
config. Its body is ordinary G-code plus `{}` expressions over its
parameters and the printer's live state, and a few control lines (`IF`,
`WHILE`, `LET`, ...). It runs line by line: each line's expressions are
evaluated when that line is reached, so a test after a `G28` sees the
homing. Simulator only so far; the pressure-advance tower below is the
first macro meant for real hardware (hwtest 258).

Design and rationale: [extensions-proposal.md](../extensions-proposal.md)
section 4 and its "As built: slice 1".

## Declaring a macro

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

* The name: upper case letters, digits and `_`, starting with a letter,
  not a `G`/`M`/`T` number, not a built-in command (`SET_FAN`) or a
  control word. Called in any case: `prime_line length=80`.
* `description`: one line.
* `param "NAME" type="number|bool|string"`: names upper case. `default`
  is a value of the type (`60`, `#true`, `"text"`) or an expression in
  quotes and braces (`"{...}"`) evaluated at the call; it may read
  `printer.` names only. For a number or bool parameter the default is
  one whole `"{expr}"` of that type. For a string parameter the default
  is a template like a quoted `LET` value (see "Quoted values are
  strings"): `default="w {printer.config.axes.x.max} {{x}}"` is text
  with the expression's value in it, `default="{x}"` the text form of
  `x` whatever its type; text is kept as written, spaces included. No default: the parameter is required.
  `required=#true` says so explicitly; it is a load error together with
  a `default` (and `required=#false` without a `default` is one too).
  `min=` and `max=` for numbers. `description="..."`: what the
  parameter does, a hint for front ends (listed by `macros.list`, with
  `required`).
* `gcode """..."""`: the body, a KDL multi-line string; its common
  indentation is removed. Use a raw string, `gcode #"""..."""#`, if the
  body contains `\` or `"` that KDL would read as escapes. Or
  `gcode file="macros/prime.gcode"`: the body in a file, relative to the
  config file (an absolute path or one with `..` is accepted too: the
  config's author chooses the files). Keep macros in a KDL file of their
  own with `include`.
* `gcode-macro "NAME" restore-modes=#false { ... }`: see "Modes" below.
* A name that is also a one-word `kiseki-cli` console command (`PAUSE`,
  `STATUS`, `CANCEL`, ...) loads with a warning: typed in lower case on
  the console the word runs the client command, in upper case the macro.
* `visible=#false` and `group="calibration"` on the node: hints for
  front ends that list macros (hide it from a list; group it under a
  label). A hidden macro is still called like any other. The daemon
  lists every macro, with its description, parameters, `visible` and
  `group`, through `macros.list`.

A call is `NAME KEY=VALUE ...`, from the console, a G-code file line, a
`gcode.batch` line or another macro. Unknown keys, a key given twice (in
any case: `n=1 N=2`), a value of the wrong type and a value out of range
refuse the call before any line runs.

The command word is read after leading `( ... )` comments and an `N`
line number (`(note) N5 SAY T=1` calls `SAY`), the same for a macro, a
built-in command, a classic G-code word and, in a body, a computed word
or a control line. A macro or built-in name with a character other than
a space glued to it (`SAY=1`, `SET_FAN"x"`) is still that command, and
its arguments are refused (`=1`: no spaces around `=`); any other word
glued to such a character (`FOO=1`) is an unknown command.

A value is either the text up to the next space (`END=0.8`, `T=abc`,
taken literally: a `"` inside it is an ordinary character), or a quoted
value: a `"` right after the `=` starts it and the next unescaped `"`
ends it. The quotes are not part of the value:

* `T="Hello World"` gives `T` the text `Hello World`;
* `T="\""` gives `T` a single `"`; `T=""` is the empty string;
* inside the quotes `\"` is a `"` and `\\` a `\`; any other `\`
  sequence is an error that refuses the call (more escapes may be added
  later);
* inside the quotes a space, `;`, `(` and `*` are ordinary characters: a
  comment starts only after the closing quote
  (`SAY T="a ; b" ; comment`);
* an unterminated quote, or text right after the closing quote
  (`T="a"b`), refuses the call before any line runs;
* no spaces around the `=`: `T= "x"` and `T ="x"` are refused with
  that message;
* on a call line (console, file, `gcode.batch`) braces mean nothing:
  `SAY T="a{b"` gives `T` the text `a{b`.

A quoted value is a string. Giving one to a number or bool parameter
refuses the call, and the message shows the value without its quotes
(`N="5"`: write `N=5`; a quoted text that is not such a number, `" 5"`
included, gets "write the number without quotes"); in a macro body such
a call is a load error. An unquoted value converts to the parameter's type
(`N=5`, `B=true`), and for a string parameter it is the text as written
(`T=abc`; `T=5` is the text `5`). The built-in extended commands follow
the same rule: their name values take quotes (`SET_FAN FAN="part fan"
SPEED=0.5`, `SET_LED LED=...`, `SET_INPUT_SHAPER AXIS=... TYPE=...`), and
a quoted value for a number key is an error
(`SET_PRESSURE_ADVANCE ADVANCE="0.05"`). Classic G-code lines (`G1`, `M117`, any
letter-and-number command) never have quoted values: a `"` there is an
ordinary character and `;` starts a comment as always, so
`M117 5" nozzle ; note` is unchanged. A line whose command word is
neither a built-in command nor a macro (`SET_PRINT_STATS_INFO
NAME="C:\x"`) is skipped with a note as before: its quotes are never
checked. An object label (`EXCLUDE_OBJECT_START NAME="C:\x`) whose
quotes do not read is skipped with a note too: label lines never stop a
print. `ECHO`, `ABORT` and `PROGRESS` text
is free text: quotes there are printed as written.

From a shell, put the G-code quotes inside the shell's:
`kiseki-cli print --run SAY 'T="Hello World"'`; each argument is passed
as written, joined with spaces. In a macro body written as a KDL
`"""..."""` string, KDL reads `\"` and `\\` itself: write such a body as
a raw string (`#"""..."""#`) or in a body file.

Inside a macro body, a line with `KEY=VALUE` parameters (a call, an
extended command, a computed line) is read once, when the config loads,
into its word and its arguments; when it runs, each value is evaluated
and handed over as a value, never written into a line and read again.
So `OTHER T="{msg}"` and `OTHER T={msg}` both pass `msg` intact whatever
it holds (spaces, `"`, `\`, `;`, `(`, `=`). A quoted value is always a
string (a template of text and expressions); an unquoted whole
`{expr}` carries the expression's own value (a number stays the exact
number; a string given to a number parameter is read as a number, so
`"5"` gives 5 and `"abc"` is refused when the call runs); unquoted text
with expressions (`T=a{x}`) is its text, typed by the parameter like a
literal. A call to a macro or a built-in command takes `KEY=VALUE`
words only: a bare word (`SAY {x}`, `SET_FAN junk`) is a load error. String literals inside `{}` take the same
escapes: `{"say \"hi\""}`.

### Braces in a body

In a macro body, braces mean substitution everywhere: on G-code lines,
on calls (in quoted values and outside them), in `ECHO`, `ABORT` and
`PROGRESS` text, in `LET` values and in a string `default`. One rule
holds in all of them:

* `{expr}` is an expression; inside it the first `}` outside a string
  literal closes it, so string literals may hold braces (`{"a}b"}`);
* `{{` is a literal `{` and `}}` a literal `}`: `ECHO {{x}}` prints
  `{x}`, `SAY T="a{{b"` passes `a{b`, `LET s="a }} b"` holds `a } b`;
* a `}` on its own is a load error (`` `}` without an opening `{`;
  write `}}` for a literal `}` ``), and so is `{a}}` (the expression
  `a`, then a lone `}`); a `{` without its `}` is one too.

Writing the brace as an expression, `{"{"}`, works as well. On the
console, in a file or a batch braces are plain text, so the same call
is written differently there and in a body: `SAY T="a{b"` on the
console is `SAY T="a{{b"` in a body.

On a classic G-code line a substituted value is inserted as written, so
`G1 X{v}` with `v` the string `5 Y7` gives `G1 X5 Y7`: a classic line is
text, read by the G-code parser once it is expanded. A substituted value
holding a line break or any other control character (tab included) is
refused when the line runs, on every kind of line: classic lines,
`ECHO`, `ABORT` and `PROGRESS` text, computed lines, and values handed
to a macro or a built-in command as values.

Expansion happens once, when the line runs; the expanded line is not
scanned for braces again, so a substituted string holding `{`, `}`,
`{{` or `}}` arrives as written (it is never un-doubled, also when
passed on through another call).

### Quoted values are strings

A quoted `LET` value is a template, always a string: literal text,
`{{`/`}}` braces, the escapes `\"` and `\\`, and any number of
expressions, each written as `ECHO` writes it (numbers in their line
form, `true`/`false`, strings as they are). `LET s="layer {n} of
{total}"` builds the text; `LET n="{x}"` is the text form of `x`, and
`LET n="5"` the text `5`, so `{n + 1}` after either is a load error.
Only the unquoted forms take another type: `LET n=5` is a number and
`LET n={x}` has the expression's own type. An unquoted value is a
literal or one whole `{expression}`; text mixed with expressions is
quoted.

### A computed command word

A body line whose command word holds an expression (`{cmd} T="a;b"`,
`{prefix}_HEAT`) is always a macro-syntax line, whatever the word turns
out to be: a `"` after `=` opens a quoted value, `;` and `(` inside it
are text, and unterminated quotes, bad escapes and spaces around `=`
are load errors. One exception: a single letter followed by one
expression (`G{n} X1`, `M{code}`, also `G{n};c`) is a classic G-code
line. The word is read after comments and a line number and before a
comment: `(c) N10 {cmd} T=1` is `{cmd} T=1`, and `ECHO{x}` or `IF{c}` is
that control word. The word is letters, digits, `_` and expressions up
to a space: `{cmd}*`, `{cmd}=1` and `{cmd}"x` are load errors. Its
arguments are `KEY=VALUE` words or bare words, each bare word text and
expressions (`{cmd} X10`, `{cmd} X{v}`, `{cmd} hello {name}`).

When the line runs, the word must expand to one word (letters, digits,
`_`; anything else is refused when it runs). It decides:

* a macro: it is called with the arguments (`T` gets `a;b`); a bare
  word is refused (`` `hello` is not KEY=VALUE ``); a macro calling
  itself this way is not seen at load time and ends at the depth limit
  (8);
* a built-in extended command: it runs with the arguments, as a
  written-out line would (a bare word is refused the same way);
* `LET`, `IF`, `ELSEIF`, `ELSE`, `WHILE` or `END` (any case): refused
  ("a computed command word cannot be `IF`; control lines must be
  written out");
* `ECHO`, `ABORT` or `PROGRESS`: the rest of the line as written is the
  text, its expressions substituted (spacing kept, a quoted value with
  its quotes and escapes, a substituted value inside quotes has `"` and `\`
  escaped, comments removed): `{cmd} hello  {name}`
  echoes `hello  Ann`; `PROGRESS` takes its first word as the fraction;
* a classic command (`G1`): the rest of the line as written follows the
  word and the line is read as a classic line, so `{cmd} X{v}` with `v`
  2 is `G1 X2`, and `P="1;x"` is refused (`unexpected =`);
* an unknown word: the same unknown-command policy as a literal line
  (a harmless word such as `SET_PRINT_STATS_INFO` is skipped with a
  note; any other stops the run, `unsupported command`).

A computed line and the same line written out give the same result for
every value: a call hands its values over without reading them again,
and a text or classic line is the same text either way.

String defaults of `param` (`default="\"a b\""`-style quoted text) take
the same escapes: an unknown `\` sequence in one is a load error.

## Control lines

| line | does |
|---|---|
| `IF {cond}` ... `ELSEIF {cond}` ... `ELSE` ... `END` | conditional |
| `WHILE {cond}` ... `END` | loop; the condition is tested before every pass |
| `LET name={expr}` | set a local; written like a G-code parameter, **no spaces around `=`**; several per line: `LET a=1 b={a + 1}` |
| `ECHO text {expr}` | a message in the command's output (and the job's) |
| `PROGRESS {fraction} text` | the job's progress, 0 to 1, when the macro is the job |
| `ABORT text {expr}` | end the macro (and its caller) with this message |

Every `IF` and `WHILE` is closed by its own `END`. There is no `FOR`: a
counted loop is a `WHILE` over a local:

```
LET n=0
WHILE {n < 10}
  G1 Z{0.2 * (n + 1)}
  LET n={n + 1}
END
```

A `LET` value is a number (`1`, `-0.5`), `true`, `false`, one
`{expression}`, or a quoted template (`"text {x}"`, always a string; see
"Quoted values are strings"). A local's type is fixed by its first `LET`. Locals are
lower case by convention; they live for one run of the macro.
Indentation is free. `;` and `( ... )` are comments, as in any G-code
line, except inside `{}`.

## Expressions

Inside `{}`:

| item | form |
|---|---|
| types | number, bool, string; no conversions between them |
| literals | `12`, `0.45`, `true`, `false`, `"text"`, `pi` |
| operators | `+ - * / %`, `== != < <= > >=`, `and or not`, `cond ? a : b`, parentheses |
| functions | `min(a, b, ...)`, `max(...)`, `abs(x)`, `round(x)`, `round(x, digits)`, `floor(x)`, `ceil(x)`, `sqrt(x)` |
| names | the parameters, the locals, `printer.` (below) |

**Numbers are exact decimals.** `0.2` is exactly two tenths; `+`, `-`
and `*` are exact, so `0.2` added 200 times is `40` and
`LET pa={pa + 0.005}` with `WHILE {pa <= 0.08}` runs exactly 17 passes.
A number holds about 28 significant digits; a sum or product of exact
numbers that would need more is an error, not a silent rounding.
`/`, `%` and `sqrt` are exact when the true result fits those digits
(`1/8` is `0.125`, `sqrt(1.44)` is `1.2`, decided with exact integer
arithmetic); otherwise (`1/3`, `sqrt(2)`, and `pi`) they round to 28
digits and the value is marked rounded: anything computed from a rounded
value rounds again as needed instead of failing. A comparison looks at
the values as they are, rounded ones included: `1/3*3 == 1` is `false`
(0.999...), `sqrt(2)*sqrt(2) == 2` happens to be `true`; compare rounded
results with a tolerance or through `round(x, digits)`. `%` takes the
sign of the dividend (`-7 % 3` is `-1`).

A number written into a line (or an `ECHO`) is its decimal, trailing
zeros removed, never `1e-5` style: an exact value in full, a rounded one
with at most 17 significant digits (`{1/3}` is `0.33333333333333333`; the
machine reads a line's numbers as 64-bit floats, about 16 digits, so
nothing is lost). A bool is written `true`/`false`.

## Printer state

| name | type | meaning |
|---|---|---|
| `printer.position.x` `.y` `.z` `.e` | number | where the queued moves end, in G-code coordinates (error if the axis is not homed) |
| `printer.now.position.x` `.y` `.z` | number | where the toolhead is now (after motion, only meaningful behind `M400`) |
| `printer.homed.x` `.y` `.z` | bool | homed |
| `printer.state` | string | machine state: `ready`, `faulted`, ... |
| `printer.heaters.<name>.temp` `.target` | number | `temp` is an error while the heater has no reading |
| `printer.fans.<name>.duty` | number | 0 to 1 |
| `printer.sensors.<name>.temp` | number | a `temperature-sensor` |
| `printer.job.state` | string | `printing` inside a job, `none` outside |
| `printer.gcode_offset.x` `.y` `.z` | number | the live G-code offset |
| `printer.toolhead.velocity` `.accel` `.square_corner_velocity` | number | the toolhead limits in force for moves queued from now on, mm/s, mm/s², mm/s: the config's, or lower ones set by `SET_VELOCITY_LIMIT` (a job starts and ends with the config's) |
| `printer.last_move.cruise` | number | the cruise speed limit of the last move queued, mm/s: the move's feed rate after every per-move limit (toolhead, axes, shaping, extruder, pressure advance, step and segment rate), the speed it cruises at when it is long enough to reach it; a shorter move peaks lower, which this does not show. It includes the `M220` speed factor (25 after `M220 S50` and `G1 X80 F3000`), and a move that queues nothing (zero length) leaves the previous value. Error before any move, after a fault, homing or a single move, and in a job before the job's first move |
| `printer.shaper.x` `.y` `.type` | string | the input shaper in force: `zv`, `mzv`, `zvd`, or `none` when off |
| `printer.shaper.x` `.y` `.frequency` `.damping` | number | Hz, ratio; error when that axis has no shaper |
| `printer.config.axes.<x|y|z>.min` `.max` | number | the axis limits of the config |
| `printer.config.kinematics.max_velocity` `.max_accel` `.square_corner_velocity` | number | the config's kinematics limits, mm/s, mm/s², mm/s |
| `printer.config.extruder.filament_diameter` `.nozzle_diameter` | number | from the config |

Machine values (positions, temperatures, duties) are 64-bit floats,
read as the shortest decimal that gives the same float: a position may
read `10.000000000000002` and then is not `== 10`; compare with a
tolerance (`abs(printer.position.z - 10) < 0.001`) or round first.

Heater, fan and sensor names are checked against the config when it
loads; a name with a `-` is written `printer.heaters["hotend-2"].temp`.
Values reflect what has executed: a heater target set by an `M104`
queued behind moves is seen once those moves have run (`M400` first if
it matters).

## Modes

When a macro ends, normally, by `ABORT` or because a line failed, the
positioning and extrusion modes (`G90`/`G91`, `M82`/`M83`) are set back
to what they were when it started; a macro called by a macro restores its
own. A macro whose job is to set a mode says `restore-modes=#false` on its
node. `G92`, the feed rate and `M220`/`M221` stay as the macro left them.
(This rule is assumed for now and may change.)

## Limits

* One run of a macro may make 100 000 `WHILE` passes in all, every loop
  and every macro it calls counted together; the pass past that fails
  the run, naming the macro and the line. Loops inside loops share the
  budget, so even a loop that never ends stops in well under a second.
  The budget belongs to the top-level run and is shared with every macro
  it calls: a macro that calls a looping helper several times adds the
  helper's passes together (a helper of 60 000 passes called twice fails
  on the second call), while the same helper called separately from the
  console or a file gets a fresh budget each time. A macro that calls a
  helper once per layer spends the caller's budget layer by layer.
* Macros call macros at most 8 deep; a macro that calls itself, directly
  or through others, is a config error.
* A call through a computed command word (`{cmd}`) is checked only
  when it runs (see "A computed command word").
* `{}` and control lines work only in macro bodies. In a print file, a
  console line or a batch, `{` means what it always meant (`M117 {x}` is
  a display line); those can call a macro but not contain one.
* Stop events are looked at before every line of a macro, control lines
  included, so also inside a loop that moves nothing: in a job (a file's
  macro, or `print --run`) cancel and pause, and a machine fault or
  emergency stop; a console or batch macro outside a job, `machine.abort`,
  a daemon shutdown and a fault or emergency stop.
* During a print a macro typed on the console runs on the job's thread
  (the print waits for it; it cannot move). The job's cancel ends it at
  once (it is answered `cancelled`, then the job cancels), as do a fault
  and an emergency stop. A pause waits until it ends, then the job
  pauses.
* A `G1` run from a loop is planned as one continuous run, like the same
  lines in a file.
* During a print, a macro typed on the console runs under the console's
  allow-list: each of its lines must be one the console may run during a
  print (heaters, fans, LEDs, offsets, reports).

## Errors

Mistakes in a body are config errors: `kiseki-printer check`, the daemon
at start and `config.reload` report them with the file and line of the
body (the config file, or the `file=` body) and the column:

```
printer.kdl:231:22: error: macro PA_TOWER: unknown name `heigth` (did you mean `HEIGHT`?)
```

Load errors: syntax, an unknown name, function, heater, fan or sensor, a
type mismatch (`1 and true`, an `IF` on a number), `LET name = 1` with
spaces, a block left open or a stray `END`, an unknown command word, an
unknown parameter of a called macro, a missing required one or one given
twice, recursion, a `*` outside `{}` in a command line (G-code reads it
as a checksum: write `X{a * 2}`, not `X{a}*2`), and a local that may be
read before a `LET` sets it. That last is decided over every path: a
local set only inside an `IF` branch, or only inside a `WHILE` body (which
may run no times), is not set after the `IF` or `WHILE`; set it before,
or in every branch including an `ELSE`. A branch that ends in `ABORT`
does not count.

Run errors end the macro and fail what called it (the console line, or
the job): division by zero, a number out of range or out of digits, a
state value that is absent, `WHILE` passes past the run's budget, a
parameter out of range, a refused G-code line, a fault or emergency stop
while it runs. The message names the macro, the file and
line, and each macro that called it:

```
PA_TOWER (printer.kdl:251): G1 X137.5 Y97.5 E0.598 F2400: refused (...)
```

## Pressure-advance tower

`configs/printers/ender3-skr-mini-eddy.kdl` ships `PA_TOWER`: a
single-wall square tower whose pressure advance rises in a straight line
from `START` on the first layer to `END` on the last. Parameters (with
defaults for the bowden Ender 3): `START` 0, `END` 1 (s), `HEIGHT` 40,
`SIZE` 40, `LAYER` 0.2, `WIDTH` 0.45 (mm), `FEED` 40 and `FIRST_FEED` 20
(mm/s), `X`/`Y` the centre (default the bed centre). A direct-drive
extruder wants `END` about 0.1. It first lays a prime line along the
tower's front side, 5 mm in front of it (so the first side of the tower
is not short of filament), then the tower. It refuses, before it moves,
a tower that with its prime line does not fit the bed or the Z travel,
and a hotend below 170 °C. It sets `G90` and `M83` itself; both modes
are back to what they were when it ends. A large advance does not
overrun the extruder: the planner keeps room for the advance below the
extruder's speed and acceleration limits and slows the moves instead (on
this Ender, with `END=2` the tower's sides accelerate at about
67 mm/s² instead of 500 near the top; the speed stays at `FEED`). The
first layer is a single wall with no brim; on a bed that holds poorly,
lower `FIRST_FEED`.

Heating and homing are yours. On the Ender 3 under the daemon:

```sh
kiseki-cli console
> M140 S60
> M104 S200
> G28
> M190 S60
> M109 S200
> print --run PA_TOWER START=0 END=1
```

`print --run` makes the macro the print job: it shows as `printing`,
pauses, resumes and cancels like a file, and its progress is the layer
count. Typed as a plain console line (`PA_TOWER START=0 END=1`) it runs
as one console command instead (no job; `machine.abort` stops it). From
the API: `job.start {"run": "PA_TOWER START=0 END=1"}`.

A macro run as the job is a job like any other: a `SET_INPUT_SHAPER` in
it is undone when it ends (the shapers in force at its start come back).
To keep a value, run the macro as a console line.

Reading it: find the height where the corners are sharpest, with neither
a bulge after the corner nor a gap before it. The advance there is

```
PA = START + (END - START) * (height - LAYER) / (LAYER * (layers - 1))
```

with `layers` the count the final `ECHO` gives (`HEIGHT / LAYER`
rounded to a whole number, so the top is at `LAYER * layers`, which is
`HEIGHT` only when `HEIGHT / LAYER` is whole; the `ECHO` gives the real
range). With the defaults (200 layers), `height / 39.8 - 0.005`, about
one fortieth of the height in mm. Set it in the config (`extruder { pressure-advance ... }`)
or with `SET_PRESSURE_ADVANCE ADVANCE=...`, then narrow the range and
print again if the best band is wide.
