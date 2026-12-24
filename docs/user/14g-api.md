# 14g. The API

Your own programs can watch and control the printer through the daemon's
API. This page describes how to connect, how the state is published, and the
methods meant for programs. A program that adds G-code commands is a
[plugin](15-writing-a-plugin.md), which uses the same methods. For a shell
script, [`ks`](10-ks-tool.md) is often enough.

## Connecting

The API is one JSON message per line on the Unix socket. Each answer
carries the `id` of its request.

```sh
echo '{"id":1,"method":"state.get"}' | nc -U "$XDG_RUNTIME_DIR/kiseki.sock"
```

```text
{"type":"hello","api":0,"daemon":"0.1.0","printer":"ender3-skr-mini-test-fixture","instance":"...","methods":[...]}
> {"id":1,"method":"gcode.run","params":{"line":"M114"}}
{"id":1,"result":{"output":["X:50.0000 Y:50.0000 Z:3.9991 E:0.0000"],"machine":"ready (motors enabled)"},"seq":412}
> {"id":2,"method":"subscribe","params":{"topics":["event"]}}
```

## The state

The state is published as a set of named *objects*: one for each configured
thing (`heaters.bed`, `fans.part`, `toolheads.t0`) and a few single ones
(`daemon`, `machine`, `motion`, `toolhead` for the active toolhead, `job`,
and others). A toolhead's id is its tool number (`toolheads.t0` for
`tool=0`); it gives its config `name` and its `heater`, `part_fan` and
`extruder_steppers` by id (`heaters.hotend`). `objects.list` lists them, and
`objects.schema` describes every field with its type, unit and class.
`objects.get` reads a selection: an object id with `null` for every field,
or with a list of field paths. `objects.subscribe` answers with the
selection's values, then sends only what changed, on the `objects` topic. It
sends at most every 0.25 s, or every `min_interval_s`, and diagnostic
figures such as clock samples never cause a message by themselves:

```text
> {"id":3,"method":"objects.subscribe","params":{"select":{"heaters.bed":["temp","target"],"toolhead":["live_position"]}}}
{"id":3,"result":{"seq":413,"generation":1,"objects":{"heaters.bed":{"target":0.0,"temp":22.0},"toolhead":{"live_position":{"x":50.0,"y":50.0,"z":3.9991}}}},"seq":413}
{"topic":"objects","data":{"seq":415,"generation":1,"changed":{"heaters.bed":{"temp":22.4}},"added":[],"removed":[]}}
```

Every answer carries `seq`, the state it was given in. A new `generation`
means that a reloaded config changed the set of objects; `added` and
`removed` say how. `state.get` still answers the whole state document at
once. There is no `state` topic: follow the objects instead.

[`ks model`](10-ks-tool.md#scripting) does the same from the shell.

The device lines of the state carry the image id
(`machine.devices[].image_id`, `devices.<name>.image_id`).

## Moving, heating and fans

Besides `gcode.run`, a few typed methods do what the web interface's
buttons do, without the console's parsing or its shared `G90` and `G91`
state:

| method | params | does |
|---|---|---|
| `machine.jog` | `x`, `y`, `z`, `e` (mm, relative), `speed` (mm/s) | One move in machine coordinates. Only homed axes, only inside the limits, E only when the hotend is hot. Refused during a job. |
| `heater.set_target` | `heater`, `target` (°C) | As `SET_HEATER_TEMPERATURE`, at once. See below. |
| `heater.off_all` | none | As `TURN_OFF_HEATERS`, only while the printer is idle. See below. |
| `fan.set` | `fan`, `duty` (0 to 1) | As `SET_FAN_SPEED`, at once, as `heater.set_target`. A fan with a `with-motors` or `cool` rule is refused, and so is the fan that a heater calibration is using. |

```text
> {"id":4,"method":"machine.jog","params":{"z":-0.1}}
{"id":4,"result":{"output":[],"machine":"ready (motors enabled)"},"seq":431}
```

**`heater.set_target`** is not queued behind a running console command,
macro or job. A target above `max-target` is refused. While a job prints
or a command runs, taking the hotend from at or above its
`min-extrude-temp` to below it is refused. End the command with
`machine.abort`, or pause or cancel the job first. Otherwise:

| when | what happens |
|---|---|
| nothing runs, or a console command, macro or job runs | The target is set at once. |
| homing, probing, Z tilt, a bed mesh or an eddy sweep runs | The request waits until that ends. |
| a waiting raise, when a `machine.abort`, `job.cancel` or `heater.off_all` is accepted | It is answered `cancelled`. |
| any waiting request, when an `estop`, `machine.recover`, `session.reconnect` or `config.reload` comes | It is answered `cancelled`. |
| a raise sent while a cancelled job is still ending | The target is set, then turned off by the cancel. |

**`heater.off_all`** works only while the printer is idle: no job, nothing
running, no eddy calibration session, not faulted. It is queued, so
heater changes queued before it run first. If it finds the printer not
idle when its turn comes, because a command queued before it opened an
eddy calibration session for example, the printer is faulted, which turns
every heater off. It is a convenience, not a safety stop; that is `estop`.

## Sessions

A *session* is for a program that moves the machine step by step.
`gcode.run` answers when its motion has finished, so a series of them stops
after every line. In a session each call is answered as soon as it is
accepted, and the moves run on as one:

| method | params | does |
|---|---|---|
| `session.open` | none | Waits for its turn in the queue, then answers with the number of the session. Everything else queued waits until the session ends, and a job is refused from the moment you ask for the session. |
| `session.call` | `session` and one of the operations below | Runs one operation. A move is answered once it is queued. |
| `session.close` | `session` | Ends the session. Answered when its motion has finished. |
| `motion.position` | none | `queued`, where the queued motion ends, and `live`, where the toolhead is. In mm, `null` for an axis that is not homed. Works outside a session too. One client may have 16 of these waiting. |
| `motion.moves` | `moves`: up to 1024 of the numbers that `session.call` answers as `moves` | For each, `start` and `end` of what it moved, `cruise` (the longest part in which every motor has a constant speed, or `null`) and `cut_short`. Seconds on the daemon's clock. `cruise` has its own `start` and `end`, the `speed` along the path in mm/s, the `position` of the toolhead at its start (X, Y, Z, E in mm, machine frame), and `motors`: for each stepper its microsteps `usteps` at the start, its `speed` in microsteps per second and the `reference_epoch` of the count. `null` while the queue may still change them, at most until shortly before the move. The last 4096 are kept. |
| `motion.history` | `times`: up to 1024 times, in seconds on the daemon's clock | Where everything was at those times, for the last two minutes. `steppers` names the motors, and `positions` has one entry per time: `position` (X, Y, Z in mm, machine frame, `null` for an axis that was not homed), and for each motor its microsteps `usteps` and the `reference_epochs` of the count. An entry that has only `missing` gives the reason: `old` (longer ago than is kept, or before the last recover), `pending` (in the future, or in a move that still holds the machine, such as homing or probing: ask again) or `gap` (around a fault). Works outside a session too. |

| operation | does |
|---|---|
| `move`: `x`, `y`, `z`, `e` (mm, absolute), `feed` (mm/s) | A straight move in machine coordinates. `G92` and the G-code offset do not apply. |
| `gcode`: a line | One line of G-code, or a macro. |
| `pa`: `advance`, `smooth_time` | Sets pressure advance. |
| `home`: `axes` (none: all) | Homes. Answered when done. |
| `idle`: `{}` | Waits until everything queued has run. |

```text
> {"id":5,"method":"session.open"}
{"id":5,"result":{"session":1},"seq":440}
> {"id":6,"method":"session.call","params":{"session":1,"move":{"x":60,"feed":100}}}
{"id":6,"result":{"output":[],"machine":"ready (motors enabled)"},"seq":441}
> {"id":7,"method":"session.close","params":{"session":1}}
```

You can send calls ahead without waiting for the answers. When one is
refused, the calls the daemon received before it sent that answer are not
run, and are answered `cancelled`. A call that arrives after that runs,
even if you had not read the refusal when you sent it. So before you send a
move that depends on another one, such as a travel that needs a lift, wait
for the answer to the first. `session.close` always closes.

A session ends early when you call `machine.abort`, when its connection
closes, or when its client sends nothing for 300 s while nothing is queued.
A program that needs a longer pause sends a call that waits, such as
`TEMPERATURE_WAIT` or a `G4` followed by `idle`. If you send
`session.close` and then disconnect, the session ends normally.

The 300 s limit does not find every program that is stuck. Any request
counts, so one that only polls the state keeps its session open, and so
does a plugin with a timer running. `machine.abort` (in a job
`job.cancel`) and `estop` always work.

`machine.abort` also drops a job that waits to start behind the command it
ends. The `job.start` is answered `cancelled`, and the event log says so. A
job that is already starting or printing is not affected: the abort is
refused, and `job.cancel` ends the job.

The toolhead comes to rest at the end of the move under way or the one
after it, and the machine stays ready. An arc, and a move that feeds
filament, stop within about a second of motion. A long travel move without
filament runs to its end; only `estop` stops it at once. An abort during a
homing faults the machine, as it does on the console.

What a session set on the heaters and fans:

- A target or fan speed that was accepted but was still waiting behind the
  dropped motion is applied at the end if it is lower than the present one.
  An `M104 S0` that was answered always takes effect.
- When the client has left or gone silent, the heaters this session raised
  are turned off. A heater that somebody else has set since is left alone,
  also when they set the same target.
- After `session.close` or `machine.abort` the heaters keep their targets.

`G90`/`G91` and `M82`/`M83` go back to what they were before the session.
The console shows the G-code lines a session ran, except its moves, and
every call that was refused. The event log says how many moves it made.

## Driver registers

Two methods give a program a register of a stepper's TMC2209 or TMC5160, for
example its microstep counter `MSCNT` (106):

| method | params | does |
|---|---|---|
| `driver.reg.read` | `motor`: the stepper's name; `reg`: the register's address | Reads a register that can be read. |
| `driver.reg.write` | the same and `value` | Writes the microstep table of a TMC5160 (`reg` 96 to 105) while the motors are released. Every other register is refused: Kiseki sets it itself, or it is not safe to change. |

A plugin needs the word `driver-registers` in its `needs` to read, and
`driver-write` to write.

Both answer with the `value`, and with `usteps` and `reference_epoch` of
the stepper at the same moment. They are refused while anything moves or
is queued. During a job only a plugin command that the job itself runs may
use them, after an `idle`. While a session is open only its client may.
A read of `MSCNT` or `MSCURACT` (107) right after a move takes about
0.1 s, because it waits until the driver reports that the motor stands
still.

> **Warning:** a microstep table sets the current of each motor coil, and
> Kiseki does not check what is in it. A wrong table can heat the motor and
> the driver to about twice what your `run-current` does, or make the
> current jump. The table stays in the driver after the program that wrote
> it has ended. If a write fails or is interrupted, for example by an
> emergency stop, the table may be damaged. `M999` and a restart do not
> repair it: switch the motor supply off and on before you enable the
> motors again. That also brings back the driver's own table.

A table is lost when the driver loses its supply, and nothing writes it
again for you.

## Where a motor stands

`steppers.<name>` has the motor's position in microsteps (`usteps`), its
driver and its settings. A position is worth nothing any more once the motor
was released or homed. The field `reference_epoch` is another number after
every such change, so keep it with whatever you note about a position, and
compare. Throw away what you noted when `ks-printer` itself was started
again: the numbers then start over. From a fault until `M999` the position
is not known and `usteps` is `null`. The topic `event` tells of the same
changes as they happen. Such an event has the field `motors`:

```text
{"topic":"event","data":{...,"message":"x homed","motors":{"change":"homed","axis":"x","motors":[{"name":"stepper-x","usteps":-1205,"reference_epoch":4294967311}]}}}
```

`change` is `enabled`, `disabled`, `homed` (also when the axis was homed
before), `unhomed`, `faulted`, `recovered` or `driver-setup`. In `faulted`,
and in the `disabled` at the end of a session, `usteps` is `null`, because
the motors stopped at a place that is not known.

## Files and objects

For [excluding an object](10-ks-tool.md#excluding-an-object), `job.objects`
returns the running job's objects with their outlines and the bed limits,
and `job.exclude_object {name, job?}` excludes one. The `job` object carries
`current_object`, `excluded_objects` and `object_count`.

A G-code file in the data directory downloads with `GET /api/files/NAME` on
the TCP port, with a token or the password's hash where a
[login](06a-access-in-detail.md#logging-in-from-a-program) is required:

```sh
curl -H "Authorization: Bearer $TOKEN" -OJ http://127.0.0.1:8780/api/files/benchy.gcode
```

A slicer uploads with `POST /api/files/local` in OctoPrint's format, which
needs no login ([Uploads from a slicer](06a-access-in-detail.md#uploads-from-a-slicer)):

```sh
curl -F file=@benchy.gcode -F print=true http://127.0.0.1:8780/api/files/local
```

The API is not stable yet (`"api":0`). Its message types are defined in
`crates/kiseki-api`.
