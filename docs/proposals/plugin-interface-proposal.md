# Plugin interface: what is not built

Status: partly built. The manifest, extension hosts, sessions, the
accelerometer stream, move times, the data directory, driver registers
and `motor-offset` stages are built: see [`docs/config.md`](../config.md)
"Plugins", [`docs/dev/09-host.md`](../dev/09-host.md) "Sessions and
extension hosts" and
[`docs/host-architecture.md`](../host-architecture.md) "Motor-offset
stages". This document holds the designs for the rest. Python extensions
are in [extensions-proposal.md](extensions-proposal.md).

Two plugins measure the interface: phase correction, which is built
outside this repository, and one like Shake&Tune, which needs sections 1
to 3.

## 1. Excitation from a session

`resonance.measure` runs the excitation generator along X or Y and
returns its own analysis. A plugin wants the generator without the
analysis:

`session.call {excite: {along, waveform, accel?}}`

* `along` is a direction of the toolhead `{x, y}`, or a motor
  `{motor: "a"}`. A single motor of a CoreXY moves one belt, which is how
  the two belts are compared.
* `waveform` is `{chirp: {f_min, f_max, hz_per_s}}`, as the generator
  has, or `{tone: {f, seconds}}`, which holds one frequency to find what
  rattles.
* The checks of `resonance.check` (travel, peak velocity, segment rate, a
  stop at any moment) apply unchanged, and their figures are in the
  answer.
* The answer is a handle, and `motion.moves` gives its start and end.
* `resonance.measure` becomes a caller of the same code.

A new path energises a motor, so this needs a safety review and a
hardware test.

## 2. Waits and more stream sources

**Waits.** `wait.temperature {heater, min, max, timeout}` and
`wait.state {path, op, value}` are answered from the published state. The
intake parks the request and answers it on the publisher's pass that
satisfies it, within 250 ms. The command thread stays free, so a plugin
can home while it waits for the bed.

**Stream sources.** `stream.open` takes `accelerometers.<name>`. The eddy
probe's frequency, a motor's commanded position, heater readings and the
trace of a motion stage (`motor_offset_trace`, which only tests can read)
have the same shape: rows whose first column is the print time. A stream
never holds the machine back. When its client is slow, batches are
dropped and counted.

## 3. Results a user can see and keep

**Artifacts.** `ext.artifact.add {path, kind, title, group?}` publishes a
file of the plugin's data directory as an entry of
`ext.<plugin>.artifacts`. The daemon serves it read-only under its usual
login. `keep=N` per group limits how many stay. The plugin renders its
images; the daemon only serves them. Raw recordings use the CSV format of
`accel.record`, so that an analysis can also run without a daemon.

**Commands and artifacts in the front ends.** The web page shows a
plugin's commands with forms and groups, and its artifacts, images
included. `ks` gets words for the same. `ext.progress {fraction, text}`
reports how far a command is, and is the job's progress when the command
is the job.

**API methods.** `method "<verb>" class="read|queued"` in the manifest
makes `<plugin>.<verb>` callable by any client. A queued one runs in a
session that the daemon opens. Immediate methods are not offered to
plugins.

**Calibration results.** `ext.overlay.write {path, value}` writes a
result into the printer's saved data (`docs/config.md` "Saved data"),
refused for keys outside the plugin's own section. This needs a short
design of its own first.

## 4. Hooks

A named point is bound to a command in the printer config: `on
"job.start" run="..."`, `on "tool-change"`, `on "filament-runout"`. The
command runs in the stream at that point, so it can refuse or delay. A
plugin never installs a hook by itself: the user reads in one place what
runs when a job starts. A filament changer is the first plugin that needs
them, and they are built with it.

## 5. Other kinds of motion stage

```text
G-code move -> [toolhead-map] -> lookahead -> shaping -> [motor-offset] -> cubic fit -> segments
```

| kind | signature | first users |
|---|---|---|
| `toolhead-map` | commanded XYZ to machine XYZ, before the planner | skew, axis twist, a custom mesh |
| `move-filter` | a batch of moves to a batch of moves | arcs, firmware retraction |

Both are only named. A kind is added to the host when a plugin needs it.
The host knows nothing of what a stage is for, whatever its kind.

`motor-offset` carries corrections that vanish at standstill. One that
holds an offset at rest, as for leadscrew error or backlash, changes rest
positions, homing and the tracked position, and needs a kind of its own.

## 6. Missing for other plugins

| plugin | what is missing |
|---|---|
| filament changer | hooks; extra steppers and sensors as objects of the config |
| LED effects | a call that sets the LEDs some tens of times a second |
| frame-expansion compensation in Z | a slow offset beside `gcode_offset` |
| host-side driver of a slow sensor | raw I2C and SPI transfers on a declared bus |
| a new probe, or anything that must stop a move | firmware work, not a plugin |

A plugin's own web panel, installing plugins with their dependencies, and
signing or sandboxing are not designed. An extension runs as the daemon's
user: installing one is trusting it, and `needs` is a declaration, not a
sandbox.

## 7. Open choices of what is built

These work as described in the reference documents and wait for the user's
word:

* When a macro ends, `G90`/`G91` and `M82`/`M83` go back to what they were
  when it started, unless it says `restore-modes=#false`. The alternative
  is that the modes a macro sets stay, as those of a print file do.
* A plugin command with the name of a macro, or of another plugin's
  command, is a load error. The alternative is that the macro wins, which
  would let a user wrap a plugin's command.
* An offset stage is held back where the path leaves the queue no room.
  The alternative is to let the queue run below its guaranteed time.
* A stage may take 1 microsecond per sample when it is installed. While
  printing it is stopped only for real lateness, with 10 microseconds per
  sample as a guard.
* A stage's ripple may take three quarters of the motor's sustained
  segment rate and of the link's.
