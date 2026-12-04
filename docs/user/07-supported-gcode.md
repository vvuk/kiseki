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
| `G4` | `P<ms>` and/or `S<s>` | Dwell; negative or over 3600 s is an error |
| `G28` | `X` `Y` `Z` (none = all) | Home. Waits for queued motion; resets the X/Y/Z `G92` offsets. With an eddy probe and no Z `xy-position`, Z is refused while the coil is outside the bed (move first) |
| `G90`, `G91` | | Absolute / relative X, Y, Z; `G91` also makes E relative |
| `G92` | `X` `Y` `Z` `E` | Set the logical position without moving; bare `G92` sets all to 0 |
| `M82`, `M83` | | Absolute / relative E (E is absolute only under both `G90` and `M82`) |
| `G21` | | Millimetres; accepted, does nothing |
| `M400` | | Wait for queued motion |
| `M114` | | The queued position, `X:.. Y:.. Z:.. E:..`; an unhomed axis prints `?` |
| `M220`, `M221` | `S<percent>` 1 to 1000 | Speed / flow factor for later moves |

No arcs (`G2`, `G3`), no firmware retraction (`G10`, `G11`), no inches.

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
| `BED_MESH_CALIBRATE`, `G29` | none | Probe the `bed-mesh` grid and apply it |
| `BED_MESH_CLEAR` | none | Drop the mesh (logical Z changes by the compensation that was in force) |
| `SET_PRESSURE_ADVANCE` | `ADVANCE=<s>`, `SMOOTH_TIME=<s>` | Pressure advance for moves queued after it (0 = off), without stopping the toolhead while advance (or an input shaper) is already on, `SMOOTH_TIME` does not grow beyond what the run started with and the extruder's limits can be held through the change (the toolhead may slow at that point, as at a corner); otherwise it waits for queued motion when it changes. No parameters: report |
| `M900` | `K<s>` | `SET_PRESSURE_ADVANCE ADVANCE=<s>` |
| `SET_VELOCITY_LIMIT` | `VELOCITY=`, `ACCEL=`, `SQUARE_CORNER_VELOCITY=` | Toolhead limits for moves queued after it, without stopping; capped at the config's `kinematics` values (with a note). `MINIMUM_CRUISE_RATIO=` and `ACCEL_TO_DECEL=` are accepted and ignored. Homing and probing keep the config's values; a print job, a reconnect and a reload restore them. No parameters: report |
| `SET_INPUT_SHAPER` | `AXIS=X\|Y`, `TYPE=zv\|mzv\|zvd\|none`, `FREQUENCY=`, `DAMPING=` | Set or remove an axis's shaper for later moves; waits for queued motion when it changes. No parameters: report |

Settings changed by G-code last until the host stops; they are not written
to the config. The three probing commands take no parameters:

```text
Z_TILT_ADJUST FOO=1: Z_TILT_ADJUST: takes no parameters (found `FOO=1`); its settings are the config's `z-tilt`
```

## Macros

A macro of the printer config is called like an extended command:
`PA_TOWER START=0 END=1` (keys in any case). It is looked up before the
unknown-command policy, so a macro may take a name from the harmless
list (`EXCLUDE_OBJECT_START`) and then runs instead of being skipped; it
may not take the name of a command above. See [Macros](12-macros.md).

## Everything else: the unknown-command policy

A command not listed above is unknown. `--unknown` on `kiseki-printer`
chooses what happens:

| policy | behaviour |
|---|---|
| `harmless` (default) | commands on the harmless list are skipped with one note each; **any other stops the job** |
| `error` | every unknown command stops the job |
| `warn` | every unknown command is skipped with a warning. **Unsafe on a real printer**; for slicer files on the simulator |
| `ignore=M201,M204,...` | the harmless list plus these are skipped silently |

The harmless list: `M73`, `M117`, `M118` (display), `M75`, `M77`, `M31`
(timers), `M300` (beep), `M115`, `M110`, `EXCLUDE_OBJECT_DEFINE`,
`EXCLUDE_OBJECT_START`, `EXCLUDE_OBJECT_END`, `SET_PRINT_STATS_INFO`. Never
on it: `M201` to `M205`, arcs, retraction, `M600`, tool changes, object
cancelling. `T0` on its own line is unknown too (`ignore=T0`).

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
([page 9](09-daemon.md#the-console-during-a-print)).

## Slicer files

`print` numbers layers from `;LAYER:n` comments, else at the first
extruding move above the current layer. `configs/printers/small-print.gcode`
shows a start sequence that works: `M140`/`M104`, `M190`/`M109`, `G21`,
`G90`, `M82`, `G28`, `G92 E0`, moves. Remove macros such as `PRINT_START`
from the slicer profile, or list checked commands under `--unknown ignore=...`.

**OrcaSlicer**: set the G-code flavour to Klipper (its `SET_VELOCITY_LIMIT`
lines run), and turn off arc fitting, firmware retraction and "emit machine
limits to G-code".
