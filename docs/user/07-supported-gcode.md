# 7. Supported G-code

> **Hardware status:** the G-code layer has run on the simulator, and on
> hardware only for plain XY moves (a 40 mm square on the SKR
> in an Ender 3, 2026-11-30). This
> page was written from the parser
> ([`crates/kiseki-gcode/src/lib.rs`](../../crates/kiseki-gcode/src/lib.rs),
> `parse_line` and `Interpreter::execute`) and checked by running lines
> through `kiseki-cli --sim`.

Kiseki accepts a deliberately small set of G-code: straight moves, homing,
positioning modes, heaters and fans, and three extended commands. Anything
else is handled by a policy that, by default, stops the job, so that an
unsupported command is never silently ignored when it could matter.

## Syntax

| feature | rule |
|---|---|
| words | a letter and a number: `G1`, `X10.5`, `F3000`. Letters are case-insensitive; spaces between words are optional (`G1X10Y5F3000`) |
| leading zeros | `G01` is `G1` |
| comments | `;` to the end of the line, and `( ... )` inline |
| line numbers | a leading `N12` is accepted and ignored |
| checksum | a trailing `*71` is accepted and **not verified** |
| extended commands | a name such as `BED_MESH_CALIBRATE`, matched case-insensitively |
| numbers | decimal, with optional sign; a word that needs a number and has none is an error |
| empty and comment-only lines | skipped |

A bad word on a known command is always an error, whatever the policy:
`G1 X10 Q5` fails with `G1: unsupported word 'Q'`.

## Motion

| command | parameters | behaviour |
|---|---|---|
| `G0`, `G1` | `X` `Y` `Z` `E` `F` | A straight move. `G0` and `G1` are the same. `F` is the feed rate in mm/min, modal, and must be positive; the initial feed rate is 3000 (50 mm/s). For a move with only `E`, `F` is the filament speed. Moves are queued and run continuously with lookahead. Refused if an axis involved is not homed or the target is outside the axis limits |
| `G4` | `P<ms>` and/or `S<s>` (added together) | A dwell in print time: the toolhead stops for that long. Negative values and dwells over 3600 s are errors |
| `G28` | `X` `Y` `Z` (any; none means all) | Home the named axes. Waits for queued motion first. Resets the `G92` offsets of X, Y and Z. With an eddy probe and no Z `xy-position`, Z homes where the head is and a plain `G28` refuses Z when the coil is outside the X/Y limits at the X/Y home corner: move the head first (`G1 X.. Y..`), then `G28 Z` (`docs/eddy-probe.md` "Z homing"). May reply with a homing note when an event was absorbed (for example an eddy probe trigger that came after the motors had finished their step: `docs/eddy-probe.md` "Approach bounds") |
| `G90` | none | Absolute X, Y, Z |
| `G91` | none | Relative X, Y, Z; also makes E relative |
| `G92` | `X` `Y` `Z` `E` | Set the current logical position without moving. X, Y, Z become offsets; `E` sets the G-code E value. A bare `G92` sets all four to 0 |
| `M82` | | Absolute E |
| `M83` | | Relative E. `G90` does not cancel `M83`: E is absolute only under both `G90` and `M82` |
| `G21` | none | Millimetres, the only unit. Accepted, does nothing |
| `M400` | | Wait until all queued motion has run |
| `M114` | | Report the logical position, `X:.. Y:.. Z:.. E:..`. This is the *queued* position: where the toolhead will be once queued motion has run. An unhomed axis prints `?` |
| `M220` | `S<percent>`, 1 to 1000, required | Speed factor for later moves |
| `M221` | `S<percent>`, 1 to 1000, required | Flow factor for later moves. It scales the filament of extruding moves that also move X, Y or Z; it does not change the G-code E value |

There are no arcs (`G2`, `G3`), no firmware retraction (`G10`, `G11`) and no
inch mode.

## Motors and recovery

| command | parameters | behaviour |
|---|---|---|
| `M17` | none | Enable the motors |
| `M18`, `M84` | | Release the motors. Waits for queued motion. Homing is lost, because released motors can be moved by hand |
| `M999` | none | Recover from a machine fault |

## Heaters and fans

The tool heater is the heater named `hotend` in the config (else
`extruder`, else the first one with `min-extrude-temp`); the bed is the one
named `bed`. Only tool 0 exists: a `T` word other than `T0` is an error.

| command | parameters | behaviour |
|---|---|---|
| `M104` | `S<°C>` required, `T0` | Set the tool heater target. Does not wait. Queued: takes effect at this line's point in the print |
| `M109` | `S<°C>` or `R<°C>`, `T0` | Set the tool target and wait. `S` waits only when heating; `R` waits when heating or cooling. Waits for queued motion first |
| `M140` | `S<°C>` required | Set the bed target, as `M104` |
| `M190` | `S<°C>` or `R<°C>` | Set the bed target and wait, as `M109` |
| `M105` | `T` accepted | Report temperatures: `T:<now> /<target> B:<now> /<target>`, then other heaters by name |
| `M106` | `S<0..255>` (default 255), `P<n>` | Set a fan's duty. `P` selects the n-th fan that has no heater link and no `with-motors` or `cool` rule; without `P`, the fan named `part`, else the first such fan. Queued like `M104` |
| `M107` | `P<n>` | Fan off |

A target of 0 turns a heater off. The host refuses a target above the
heater's `max-target`. Heater commands work before the motors are enabled.
Fans linked to a heater are controlled by that link and cannot be set.

## Extended commands

| command | parameters | behaviour |
|---|---|---|
| `SET_FAN` | `FAN=<name>`, `SPEED=<0..1>` (both needed) | Set a fan by its config name (simulator only so far, hardware test 252). The fan must be a manual one: a fan with a heater link or a `with-motors` or `cool` rule is refused, as for `M106`. Queued like `M106`. Not on the console allow-list during a print (use `M106 P<n>` there) |
| `SET_LED` | `BRIGHTNESS=<0..1>`, `LED=<name>` (optional with one `led`, also when neopixels exist) | Set the brightness of an `led` of the printer config (0 off, 1 on). Queued like `M106`: in a print it takes effect where it stands |
| `SET_LED` (neopixel) | `RED=` `GREEN=` `BLUE=` `WHITE=` (each 0..1, missing = 0; `WHITE` only on an RGBW chain), `INDEX=<n>` or `RANGE=<a>-<b>` (LEDs from 1; neither = all), `LED=<name>` (optional with one neopixel, also when single-colour `led`s exist) | Set LEDs of a `neopixel` chain; the strip changes in one step. Queued like the brightness form. `BRIGHTNESS=` is refused on a neopixel and colours on an `led` |
| `FORCE_MOVE` | `X=<mm>` `Y=<mm>` `Z=<mm>` (relative, at least one), optional `SPEED=<mm/s>` (finite, above 0) | Move the named axes by that much whether or not they are homed, with no limit check, no budget and no direction check: it goes exactly as far as given (user decision 2026-12-02). Every moved axis becomes unhomed and its `G92` offset resets. Waits for queued motion first; Default 5 mm/s (`SPEED=` overrides), capped by the config's axis limits. A refused move that never started (not a number, too long to plan) leaves the axes homed; a fault or abort mid-move leaves them unhomed. Allowed inside a print file (it can unhome an axis mid-print, and the next move on that axis stops the job); refused as a console line during a print or while paused (not on the allow-list); X/Y refused during an eddy probe calibration session. Used to bring an unhomed Z to the bed for eddy probe calibration |
| `Z_TILT_ADJUST` | none | Level the Z motors from probed heights (`z-tilt` in the config), then home Z again. Waits for queued motion; resets the Z offset. Prints progress |
| `BED_MESH_CALIBRATE`, `G29` | none | Measure the bed mesh (`bed-mesh` in the config) and apply it to later moves. Waits for queued motion. Prints each point and the mesh |
| `BED_MESH_CLEAR` | none | Drop the mesh. The Z motors stay where they are, so the logical Z changes by the compensation that was in effect |
| `SET_PRESSURE_ADVANCE` | `ADVANCE=<s>`, `SMOOTH_TIME=<s>` (both optional) | Set pressure advance (0 turns it off) and its smoothing window for later moves. Waits for queued motion to end first, so the toolhead stops briefly; values that are already in force change nothing and do not stop it. Without parameters: report the settings |
| `M900` | `K<s>` | Same as `SET_PRESSURE_ADVANCE ADVANCE=<s>`. Only `K` is accepted; any other parameter is an error |
| `SET_VELOCITY_LIMIT` | `VELOCITY=<mm/s>`, `ACCEL=<mm/s^2>`, `SQUARE_CORNER_VELOCITY=<mm/s>` (all optional); `MINIMUM_CRUISE_RATIO=`, `ACCEL_TO_DECEL=` accepted and ignored | Set the toolhead speed, acceleration and square-corner speed for moves queued after it; moves already queued keep theirs, and the toolhead does not stop. A value above the printer config's `kinematics` value is capped at it (one note per parameter and job; on the daemon's console once per session). The two ignored parameters give one note each. Per-axis and extruder limits still apply. `G0`/`G1` obey the values with or without a bed mesh; homing, probing, `Z_TILT_ADJUST` and `BED_MESH_CALIBRATE` always move at the config's values. A print job starts and ends with the config's values; a reconnect or a config reload also brings them back. Velocity and accel must be positive, the square-corner speed 0 or more; any other parameter is an error. Without parameters: report the limits in force |
| `SET_INPUT_SHAPER` | `AXIS=X` or `Y` (default both), `TYPE=zv`, `mzv`, `zvd` or `none`, `FREQUENCY=<Hz>`, `DAMPING=<ratio>` | Set, change or remove (`TYPE=none`) the input shaper of an axis for later moves. Waits for queued motion to end first (not when nothing changes). Values not given keep their current setting; an axis without a shaper needs `TYPE` and `FREQUENCY`. Without parameters: report the settings |

Pressure advance and input shaping have run on the simulator only. A
setting changed by G-code lasts until the host stops; it is not written to
the printer config. Both commands print one line:

```text
pressure advance 0.05 s (smooth time 0.04 s); input shaper X: mzv 42 Hz damping 0.1, Y: none
```

The first three take no parameters; their settings are in the printer config. Passing
any is an error:

```text
line 2: Z_TILT_ADJUST: takes no parameters (found `FOO=1`); its settings are the config's `z-tilt`
```

## Everything else: the unknown-command policy

A command not listed above is *unknown*. What happens is chosen with
`--unknown` on `kiseki-cli gcode` and `print`.

| policy | behaviour |
|---|---|
| `harmless` (default) | commands on the built-in harmless list are skipped, with one note per command name; **any other unknown command stops the job** |
| `error` | every unknown command stops the job |
| `warn` | every unknown command is skipped with a warning. **Unsafe on a real printer**: it would also skip commands that matter. For running slicer files on the simulator |
| `ignore=M201,M204,...` | the harmless list plus the named commands are skipped silently; any other stops the job |

The harmless list (`HARMLESS`) holds commands that can never affect motion,
temperature or safety:

| commands | what they are |
|---|---|
| `M73`, `M117`, `M118` | progress and display text |
| `M75`, `M77`, `M31` | print timers |
| `M300` | beep |
| `M115`, `M110` | firmware information, line-number housekeeping |
| `EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START`, `EXCLUDE_OBJECT_END`, `SET_PRINT_STATS_INFO` | object labels and print statistics markers |

Never on the list: acceleration and limit commands (`M201` to `M205`), arcs,
retraction, filament change (`M600`), tool changes (`T1`), and object
cancelling. Under the default policy those stop the job:

```text
stopped: line 2: refused (nothing was sent, machine unchanged): unsupported command `M204`: the job stops (only commands that cannot affect motion, temperature or safety are skipped; see docs/config.md)
```

`T0` on its own line is also unknown and stops the job under the default
policy; add `ignore=T0` for slicer files that emit it.

When a job stops this way, the motion queued before the offending line still
runs to its end at rest.

## Errors

| kind | example | effect |
|---|---|---|
| parse error | `G4 P-1` gives `line 2: G4: negative dwell` | the job stops; earlier motion finishes |
| refusal | `G1 X500` gives `line 2: X 500 is outside the axis limits 0..235` | nothing of that move is sent; the job stops; the machine stays ready |
| machine fault | a device fault, a lost link | every device is halted, homing is lost; `M999` or `recover` afterwards |

## From the daemon's console during a print

A print started through the daemon takes a few console lines while it
runs or is paused (`M104`, `M140`, `M106`, `M107` at once; `M105`,
`M114`, `M220`, `M221`, `SET_LED`); every other line is refused. See
[page 9](09-daemon.md), "The console during a print".

`SET_VELOCITY_LIMIT` is not one of them: it changes motion.

## Comments the job runner reads

`print` reads `;LAYER:n` comments to number layers. Without them it counts a
layer at the first extruding move above the current layer's height.

## Slicer start sequences

The example `configs/printers/small-print.gcode` shows a start sequence that works:
set targets with `M140`/`M104`, wait with `M190`/`M109`, `G21`, `G90`, `M82`,
`G28`, `G92 E0`, then moves. Slicer profiles usually emit more than Kiseki
accepts (acceleration commands, tool selection, custom macros such as
`PRINT_START`); remove them from the profile or list them under
`--unknown ignore=...` once you have checked each does not matter.

### OrcaSlicer

Set the printer's G-code flavour to **Klipper**. Orca then writes
`SET_VELOCITY_LIMIT ACCEL=...` wherever the per-feature accelerations
differ (some versions add `ACCEL_TO_DECEL=` or `MINIMUM_CRUISE_RATIO=`),
which Kiseki runs. Turn off **arc fitting** (no `G2`/`G3`), **firmware
retraction** (no `G10`/`G11`) and **emit machine limits to G-code**
(no `M201` to `M205`): those commands stop the job. Replace a
`PRINT_START` macro call in the machine start G-code with the plain
sequence above. Runs on the simulator; not tried on hardware.
