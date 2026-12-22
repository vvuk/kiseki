# Plugin interface: proposal

Status: **ACCEPTED** (user, 2026-12-14); slices P1a (the manifest at
config load), P4a (the `motor-offset` seam in the machine) and P5 with the
rest of P4 except the trace stream and the driver registers built, see "As
built" at the end; the sessions, the host protocol and `needs` are
built too, see "As built: slice 2" in
[extensions-proposal.md](extensions-proposal.md), and so are the programs
that a manifest names with `exec=`, see "As built: `exec` hosts" there. A
general plugin interface for the host, replacing sections 5.4 and 6 of
[plugin-proposal-phase-correction.md](plugin-proposal-phase-correction.md)
(the `kiseki-plugin-abi` vtables). Section 11 lists the decisions.

Sources: [extensions-proposal.md](extensions-proposal.md) (the extension
host, sessions, lockstep; slices 1 and 2 built),
[api-object-model-proposal.md](api-object-model-proposal.md) section 7.6,
the resonance measurement code, [decisions.md](../decisions.md) "Extensions and
plugins", the phase-correction proposal, and for
Shake&Tune only its README and the command list of its documentation
index (what it does for the user; none of its code was read).

## 1. What is wrong with the first draft

The phase-correction draft's analysis of *where* the correction must run
(its sections 3 and 4: on the host, after shaping, before segment
fitting) stands. Its interface does not generalise:

| problem | where |
|---|---|
| The ABI is one plugin's needs written down. `filter_eval_batch(pos, vel) -> shift`, `MotorEvent`, `CMotorInfo` with chopper and sense resistor are phase correction's own shapes; the next plugin means ABI version 2 | `PluginVtable`, `CMotorInfo` |
| A second host API. `queue_move`, `wait_idle`, `register_gcode`, `publish_state`, `accel_*` duplicate, in C, what the daemon API and the extensions proposal already define (`session.call`, `ext.command.add`, `ext.state.set`). Two surfaces to keep in step, and front ends get nothing from the second | `HostVtable` |
| Everything is in the daemon's process. A calibration command that panics, blocks or leaks takes the daemon with it (a panic in any daemon thread halts the machine and exits); `catch_unwind` does not catch an abort or a bad pointer. Only the per-sample filter needs to be in process | section 6 "Safety" |
| No cancel, pause or time model: `is_aborted` and `accel_poll` are polled, nothing runs on `kiseki-time`, so a plugin cannot be tested in virtual time | `HostVtable` |
| The plugin owns print-time thread safety ("must be lock-free, tables swapped atomically"). That is the host's job | `filter_eval_batch` note |
| Nothing for what most plugins are made of: typed state, config with validation, result files, a place in the UI, declared permissions | whole |

Shake&Tune is the test: it has **no** print-time part at all. It is five
commands that move or shake the machine while recording an
accelerometer, a lot of numpy, and image files. A `.so` ABI built around
a motor filter gives it nothing; the extension host, with a few
additions, gives it everything.

## 2. The model: one plugin, two kinds of part

A **plugin** is a directory with a manifest. It may contain either or
both of:

| part | runs | in | talks to the host through | may do |
|---|---|---|---|---|
| **extension** | command time | its own process (any language) | the daemon API over the extension-host socket (extensions-proposal sections 5, 6) | everything a client can, plus `ext.*`: commands, methods, state, sessions, streams, files |
| **motion stage** | print time (the motion thread) | the daemon's process | one small typed trait per stage kind; it is called, it never calls | compute numbers from numbers |

The split is the project's own timing-domain split. Command-time work is
large, varied and tolerant of milliseconds, so it gets the whole API and
a process boundary. Print-time work is tiny and must not block, so it
gets a pure function and no API at all. A stage is configured only by
its plugin's extension, through the host: parameters and live controls
go down, a trace of what the stage computed comes back (section 5.3).

Shake&Tune is an extension only. Phase correction is an extension
(calibrate, verify, trim, profiles, status) plus one stage (the
per-motor offset). Section 8 checks other plugin types against this.

The word "extension" keeps its meaning from the extensions proposal;
"plugin" is the package.

## 3. The manifest

Today's proposal has an extension register its commands when it starts
(`ext.command.add`), so a macro calling an extension command cannot be
checked at config load (object-model 7.6 notes the same for
`printer.ext.<name>.<key>`). PROPOSED: a plugin declares itself in a
static file, read at config load, before any plugin code runs.

```kdl
// ~/kiseki-plugins/shaketune/plugin.kdl
plugin "shaketune" version="1.0.0" api=0 license="GPL-3.0-or-later"

extension python="shaketune.ext"          // or: exec="bin/phase-correction"
needs "motion" "excite" "stream:accel" "files"

command "AXES_SHAPER_CALIBRATION" group="calibration" {
    description "Sweep X and Y, plot the response, suggest shapers"
    param "FREQ_START" type="number" default=5 min=1 max=200
    param "FREQ_END" type="number" default=133 min=1 max=200
    param "AXIS" type="string" default="all"
}
object {                                   // fields of ext.shaketune
    field "last_result" type="string"
    field "busy" type="bool"
}
option "results-to-keep" type="number" default=10 min=1
option "keep-raw-data" type="bool" default=#false
```

and the printer config names it:

```kdl
plugin "shaketune" path="~/kiseki-plugins/shaketune" {
    results-to-keep 20
}
```

- **Checked at load, without running the plugin**: `ks-printer check`
  validates the options against the manifest, puts the commands in the
  dispatch table (collision rules of extensions-proposal 4.8), type-checks
  macro calls to them and macro reads of `printer.ext.shaketune.busy`,
  and reports `api` outside the daemon's range.
  *PROPOSED, pending the user:* as built, a plugin command named like a
  macro, or like another plugin's command, is a load error naming both
  (both are known at load). The accepted wording above stays: 4.8 says
  "the macro wins", which would let a user wrap or override a plugin's
  command with a macro of the same name.
- `command` and `param` use the `gcode-macro` node's `param` grammar, so
  `macros.list` and the web forms treat macros and plugin commands alike.
- **`needs`** is what the daemon lets this plugin call; anything else is
  refused `forbidden`. It is not a sandbox (an extension is a program run
  as the daemon's user: installing one is trusting it, extensions-proposal
  5.7). It is there so `check` can say "shaketune moves the machine and
  reads the accelerometer; phase_correction also writes driver registers
  and installs a motion stage", and so a bug stays inside what was
  declared.
- The run-time `ext.command.add` stays for development hosts only
  (`external #true`).
- The `extensions { host ... }` block of extensions-proposal 5.1 becomes
  an optional grouping: by default each plugin gets its own host process
  (its own dependencies and virtual environment; one plugin's hang or
  numpy import cost is not another's); DECIDED 2026-12-14, for now.

## 4. Extension points at command time

All are methods of the one daemon API. "ext" = designed in the
extensions proposal, not built; "new" = added here.

| point | how | status |
|---|---|---|
| G-code commands | manifest `command`; `ext.invoke` runs it in a session; can be the job (`job.start {run}`) | ext |
| API methods | manifest `method "<verb>" class="read\|queued"`; callable by any client as `<plugin>.<verb>` | ext (slice 5), declared in the manifest: new |
| State | one object `ext.<plugin>`, schema from the manifest, `ext.state.set` | ext / object model 7.6 |
| Machine work | sessions: `move`, `gcode`, `home`, `idle`, accepted semantics, cancel as `CancelledError` | ext |
| Waits | `wait.temperature`, `wait.state` off the command thread | ext |
| **Events** | `objects.subscribe` for state; the `event` topic for things that happen (job started, paused, layer, fault, motor enabled, homed). Observe only | exists; motor events new |
| **Hooks** | printer config binds a named point to a command: `on "job.start" run="..."`, `on "tool-change"`, `on "filament-runout"`. The command runs in the stream at that point, so it can refuse or delay; a plugin never intercepts by itself | new, small; section 4.4 |
| **Streams** | `stream.open` (4.1) | new |
| **Excitation** | `session.call {excite}` (4.2) | new, over the built generator |
| **Device access** | `driver.reg.read/write` at standstill; later raw bus transfers (4.5) | new |
| **Files** | a data directory and published artifacts (4.3) | new |
| **Calibration results** | `ext.overlay.write` | ext (slice 5) |
| **UI** | commands with forms and groups, `ext.progress`, the artifact list. A plugin's own web panel: not designed (section 9) | mostly ext |

### 4.1 Streams

One method family for every sampled source, replacing the draft's
`accel_start/poll/stop`:

- `stream.open {source, rate?, range?, seconds?}` -> `{stream, columns,
  units}`. Sources are object ids: `accelerometers.<name>` first; the
  eddy probe's frequency, a motor's commanded position (from the host
  mirror) and heater readings fit the same shape later.
- Samples arrive in batches as binary frames beside the JSON envelope
  (little-endian `f64` rows; the first column is **print time**, mapped
  by the device clock model, so samples and moves share one clock). The
  open reply and the close reply carry the alignment bound, gaps,
  overflows and losses that `accel.record` reports today.
- The queue to the client is bounded; when a client is slow, batches are
  dropped and counted, never held. A stream never applies backpressure
  to the machine.
- `stream.close {stream}`; a stream ends with its session, on cancel, on
  a fault, and at its time limit (the CAN bounds of the resonance design
  stay as built: at most 120 s, the bus share enforced by the device).
- **Machine change needed** (the draft's 5.3, kept): today a recording
  refuses all motion (`accel_record.rs`) and a measurement owns the queue
  (`measure.rs`). A stream opened *inside a session* must allow that
  session's moves and excitation, and only those.
- Move and excite calls return a handle with the **print time of start
  and end** (extensions-proposal 2.2, 7.3), which is how a script cuts a
  stream into measurements.
- Lockstep: frames go through the host's bridge like any message, so a
  stream is deterministic in a virtual world against the simulated
  ADXL345 and the simulator's mechanical plant.

### 4.2 Excitation

`resonance.measure` runs the built generator along X or Y and returns
its own analysis. A plugin wants the generator, not the analysis:

`session.call {excite: {along, waveform, accel?}}`

- `along`: a toolhead direction `{x, y}` (X, Y, any diagonal) or a motor
  (`{motor: "a"}`: one belt of a CoreXY, which is the belt comparison).
- `waveform`: `{chirp: {f_min, f_max, hz_per_s}}` (as built) or
  `{tone: {f, seconds}}` (hold one frequency, to find what rattles).
- The pre-flight of `resonance.check` applies unchanged (travel, peak
  velocity, segment rate, a stop at any moment), and its figures are in
  the reply. `resonance.measure` becomes a caller of the same call.

Ordinary constant-speed moves for a vibration profile are plain `move`
calls with handles.

### 4.3 Files

- `ext.data_dir` -> a directory of the plugin's own
  (`<state dir>/plugins/<name>/`), for profiles and caches.
- `ext.artifact.add {path, kind, title, group?}` publishes a file the
  plugin wrote there (a PNG, a CSV, a raw recording) as an entry of
  `ext.<plugin>.artifacts`, served read-only by the daemon's file routes
  under the daemon's token. `keep=N` per group gives the retention
  Shake&Tune's "number of results to keep" asks for.
- Images are rendered by the plugin's process. The decision "the host
  renders nothing" is about the printer daemon, which only serves the
  files (user, 2026-12-14). A plugin that publishes its curves as data
  as well (a CSV artifact, or `kind="series"`) lets the web page draw
  them with uPlot.
- Raw recordings use one documented format (the CSV of `accel.record`),
  so a plugin's analysis can also run on a laptop, with no daemon, as
  Shake&Tune's command-line mode does.

### 4.4 Hooks

Hooks are commands bound in the printer config, not callbacks a plugin
installs. The user reads in one place what runs at a job's start, and a
missing plugin is a failed command by the existing rule
(extensions-proposal 5.4). A filament changer (tool-change, runout) is
the plugin type that needs them; neither worked example below does, so
they are sketched only and built when such a plugin is.

### 4.5 Device access

- `driver.reg.read {motor, reg}` and `driver.reg.write` (needs
  `driver-registers`): at standstill only, refused during a job, as the
  draft's 5.2. Driver facts (kind, microsteps, interpolation, chopper
  mode, current, sense resistor, steps per mm, direction) are fields of
  the `motors.<name>` object, not a struct in an ABI: every client gets
  them, and a new driver adds fields without a version bump.
- Later, not designed: a raw I2C/SPI transfer on a declared bus, for
  host-side drivers of slow sensors. New *device-side* code (a probe
  that must stop a move, a new step source) is firmware work and is not
  a plugin under this proposal.

## 5. Motion stages (print time)

### 5.1 Stage kinds

A stage kind is a named place in the motion pipeline with a fixed
signature. Each kind is a Rust trait in `kiseki-machine`; the host owns
sampling, fitting, limits and threads.

```text
G-code move -> [toolhead-map] -> lookahead -> shaping (IS, PA) -> [motor-offset] -> cubic fit -> WireSegment
```

| kind | signature | first user | status |
|---|---|---|---|
| `motor-offset` | per motor: (time, position, velocity) samples -> position offset | phase correction | proposed here |
| `toolhead-map` | commanded XYZ -> machine XYZ, before the planner | skew, axis twist, a custom mesh | named only; bed mesh is built in today |
| `move-filter` | a batch of moves -> a batch of moves | arcs, firmware retraction | named only (extensions-proposal section 9) |

Only `motor-offset` is designed here. New kinds are added to the host
when a plugin needs one; a kind is a host feature, a stage is plugin
code. Custom input shapers need no stage: a shaper is a list of pulses,
so it is data (`SET_INPUT_SHAPER` with a pulse table), not code.

**What the host knows of a stage.** A kind is not written for one plugin.
The host knows an offset per motor, an opaque parameter block, named
numeric controls, the limits the stage declares and when a motor's
position reference is lost. It does not know what the offset is for: a
profile, a harmonic, an electrical angle or a calibration is the
plugin's, and so is the choice of what to leave out when the segment
budget is short.

`motor-offset` carries corrections that vanish at standstill (a ripple in
position, a lead proportional to speed). It does not carry one that must
hold an offset at rest (leadscrew error, backlash): that would change
rest positions, homing and the mirror, and needs a kind of its own.

### 5.2 The `motor-offset` contract

```rust
pub struct OffsetBounds {
    pub max_offset: f64,      // microsteps, |offset| never above this
    pub max_rate: f64,        // microsteps/s the offset adds to velocity
    pub n_bands: u32,         // 0: no ripple
    pub bands: [Band; 8],     // by speed, ascending
}

/// Up to `max_speed` (microsteps/s) the offset repeats no faster than once
/// per `ripple` microsteps of motor travel. Above the last band: no ripple.
pub struct Band { pub max_speed: f64, pub ripple: f64 }

pub trait MotorOffset: Send + Sync {
    fn bounds(&self) -> OffsetBounds;
    /// `false`: always given 0 for `pos`, and not muted by epochs.
    fn uses_position(&self) -> bool { true }
    /// Pure: the same inputs give the same outputs. No I/O, no locks,
    /// no allocation, no clock.
    /// `controls`: the live values of 5.3, in manifest order.
    fn eval(&self, motor: u32, controls: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]);
}
```

What the host guarantees and enforces, so the stage does not have to:

- An instance is **immutable**. Changing parameters means building a new
  instance from a parameter blob, which the host installs while nothing
  moves (5.3). The plugin writes no lock-free code.
- **Zero at rest**: the host requires `eval(vel = 0) == 0` and checks it
  when an instance is installed, so rest positions, `close_at_rest`,
  homing results and the host/device mirror are untouched.
- **Bounds are enforced**: the planner reserves `max_rate` (as it
  reserves for pressure advance); output outside `max_offset` or
  non-finite disables the stage and fails the running command. Nothing a
  stage returns can push a segment past `step_cap` or the device's
  limits.
- **Segment budget.** A ripple is fixed in motor travel, so its segments
  per second grow with speed; a single time period would reserve the
  worst case for every move. The stage declares its shortest ripple per
  speed band. At install the host fits the stage's output with its own
  fitter over each band and gets the segments per microstep it costs (a
  stage never needs to know the fitter or the merge tolerance); a stage
  whose cost at a band's top speed exceeds its share of the motor's
  sustained budget (*PROPOSED*: three quarters) or of the link's is
  refused, with the need and what is available per band in the error. The
  available rate is also a field of the motor's object, so a plugin can
  choose before it asks. The host never slows a move to make room for a
  ripple: **the plugin fades it out with speed** (user, 2026-12-21).
- **The budget at run time.** The install checks a ripple by itself; the
  path takes segments too, and on short chords, small circles and short
  moves both do not fit. The host counts the segments really made, per
  motor, and **holds the offset back** where the path leaves no room: it
  leads it to zero at `max_rate`, and back when the budget has recovered
  (*PROPOSED*, section 11). No move is slowed. It is no violation: the
  print goes on uncorrected there, and the host counts it in the motor's
  state, marks it in the trace and logs it when it is a considerable part
  of a run.
- **Time.** `eval` may take 1 microsecond per sample (*PROPOSED*). The
  host times it at install, on the machine it will run on, and refuses a
  slower one. While printing a stage is stopped, like one that breaks its
  bounds, when the time it takes makes the motion late, or when it takes
  more than 10 microseconds per sample for long.
- **Muted** during homing, probing, excitation and any move that does not
  come through the print path: the host's rule, not the plugin's.
- **Epochs**: when a motor's position reference changes (enable of a motor
  that was off or whose driver was reset, disable, home, fault, driver
  re-init) the host mutes the stage for that motor until the extension
  configures it again. Stale parameters give an uncorrected move, never a
  wrong one. A stage that declares that it does not use the position is
  given 0 for it and goes on.
- The adaptive cubic fitter of the draft's 5.1 is host code and serves
  every `motor-offset` stage.
- **Motor groups** (user, 2026-12-14; `docs/proposals/motor-groups-proposal.md`
  section 3, K-809): a joined group has one step stream, so a stage on a
  motor of a grouped kinematics role is refused at configure, with an
  error naming the role and pointing to its opt-out (`group=#false`).

The device and the wire are untouched (the draft's section 3 holds), and
a virtual-time test of a stage is an ordinary simulator test.

### 5.3 Data between the extension and its stage

The two parts of a plugin never share memory or call each other. The
host carries data between them, in three channels, all in the daemon
API and all usable only by the plugin that owns the stage:

| channel | direction | for | takes effect |
|---|---|---|---|
| **parameters** | extension -> stage | the stage's whole data set, in the plugin's own format | at once; only accepted while nothing moves |
| **controls** | extension -> stage | a few named numbers changed while printing: a gain, a trim, on/off | from the next piece the motion thread evaluates |
| **trace** | stage -> extension | what the stage was given and what it returned | a stream |

**Parameters.** `stage.configure {stage, motor, params, reference_epoch?}`: `params` is
bytes (a binary frame, at most 1 MiB) in a format only the plugin knows;
both ends are the same plugin at the same version, so the host does not
interpret it. The host hands the bytes to the library's `create`, which
returns an instance or an error text (answered to the extension as the
call's refusal: a bad table is reported, not installed). The host runs
the install checks and installs the instance.

A stage is installed, replaced or cleared only when all motion has
stopped and the queue is empty (user, 2026-12-21); otherwise the call is
refused and nothing changes. It is not refused because a job runs: a
command called from the start macro, or after a homing in mid-print,
waits for its session's motion to end and then configures. So an
instance either applies from the next move or the caller has an error,
and every queued move was planned with the reserve of the instance it
runs with. What must change while printing is a control.

**Controls.** The manifest declares them, with ranges:

```kdl
stage "phase" kind="motor-offset" lib="lib/libphase.so" {
    control "gain" default=1.0 min=0.0 max=1.5
    control "enabled" default=1.0 min=0.0 max=1.0
}
```

`stage.set {stage, motor?, gain: 0.8}` is an immediate call (no session,
allowed during a job, like the explicit actions). The host keeps the
values, checks the ranges, and passes the current values to every `eval`
call as a slice in manifest order; one piece is evaluated with one set
of values. A change reaches the toolhead after what is already queued
(up to about 2 s), and the stage is responsible for its offset being
continuous in a control (scale by the gain; do not switch tables on
it). `OffsetBounds` must hold for every value in the declared ranges.

**Trace.** `stream.open {source: "stages.<plugin>.<stage>", motor}`
gives the samples the host evaluated: print time, position, velocity,
offset, the offset applied and whether the host held it back. The host
records them around the call; the stage stays a pure function and calls
nothing. With an accelerometer stream on the same print-time clock this
is what a verify command needs. The state object
`ext.<plugin>.stages.<stage>` carries, per motor: installed, muted and
why, the controls, and counts of evaluations, of samples held back and of
violations.

**Lifetimes.** The host does not persist parameters. After a daemon
restart no stage is installed; the extension configures it again from
its data directory when it starts. If the extension's process dies, an
installed instance keeps running (it is immutable data and a pure
function) until an epoch change mutes it; the extension, restarted by
the host policy, configures it again.

For phase correction: the extension sees `motors.x` enabled or homed
(event), reads `MSCNT` through `driver.reg.read`, and sends tables and
angle origin in one `stage.configure`. `PHASE_CORRECTION_ENABLE`,
`_DISABLE` and `_TRIM` are `stage.set`. Verify opens the trace and the
accelerometer.

### 5.4 Loading stage code

A stage is a shared library (`cdylib`) the daemon loads when the config
names the plugin. Its whole ABI, for the `motor-offset` kind:

```rust
#[repr(C)]
pub struct MotorOffsetV1 {
    pub abi: u32,
    /// Build an immutable instance from the extension's bytes; null and
    /// a message in `err` when they are refused.
    pub create: extern "C" fn(params: *const u8, len: usize, err: *mut ErrBuf) -> *mut Instance,
    pub bounds: extern "C" fn(inst: *const Instance, out: *mut OffsetBounds),
    pub eval: extern "C" fn(
        inst: *const Instance, motor: u32,
        controls: *const f64, n_controls: usize,
        n: usize, pos: *const f64, vel: *const f64, out: *mut f64,
    ),
    pub destroy: extern "C" fn(inst: *mut Instance),
}
// exported: extern "C" fn kiseki_stage_motor_offset_v1() -> *const MotorOffsetV1
```

- There is no host vtable: the library is given numbers and returns
  numbers. Logging, files, state and commands are the extension's.
- A small crate (`kiseki-stage`, in this repo) holds these types and a
  macro that exports a Rust `impl MotorOffset` through them with
  `catch_unwind`, so a plugin author writes the trait of 5.2.
- A new stage kind is a new struct and a new exported symbol; an
  existing library keeps loading.
- The seam's own tests use a stage compiled into the test binary through
  the same trait; no library is needed to test the host side.
- A library that crashes takes the daemon down as a daemon bug does; the
  devices' host-loss timeouts cover that case. Loading one is `unsafe`
  in one host module, listed in the register.
- Both plugins this is built for are GPL-3, as their plugins will be;
  the daemon stays MPL-2.0 and ships no plugin code.

## 6. Worked example: Shake&Tune

| its feature | here |
|---|---|
| find the accelerometer's axis mapping | `move` along each axis with handles, `stream.open`, compare; result as config text or `ext.overlay.write` |
| compare the two belts (CoreXY) | `excite {along: {motor: "a"}}` then `"b"`, chirp, stream; two spectra and their difference |
| input-shaper graphs per axis | `excite {along: {x: 1}}` chirp, stream, its own scoring; apply with `SET_INPUT_SHAPER` |
| vibration profile over speed and direction | a grid of constant-speed `move`s with handles under one stream per pass; `motors.*` fields for the report |
| hold one frequency | `excite {waveform: {tone}}` |
| graphs, result folder, retention, raw data | `offload` for numpy and matplotlib, `ext.artifact.add` with `keep`, `kind="raw"` |
| processing timeout, chunks written to disk | the plugin's own: `asyncio.timeout` on daemon time, batches written to its data directory as they arrive |
| commands shown or hidden in the UI | `visible`, `group` on `command` |
| offline command-line mode | the analysis is a Python package over the raw format; no daemon involved |

Host work it needs beyond the extensions proposal: the manifest,
streams, session-scoped recording, `excite` with a direction or motor
and a tone, move handles with print times, artifacts. Nothing in
process, nothing in firmware.

## 7. Worked example: phase correction

| the draft | here |
|---|---|
| `PluginVtable::filter_eval_batch`, `filter_active` | a `motor-offset` stage (5.2); "active" is "an instance is installed" |
| `on_motor_event` | the motor events and the epoch mute (5.2, 5.3) |
| tables double-buffered and swapped atomically by the plugin | `stage.configure` (installed by the host while nothing moves) and `stage.set` controls (5.3) |
| `motor_info`, `CMotorInfo` | `motors.<name>` object fields |
| `read_driver_reg`, `write_driver_reg` | `driver.reg.*` |
| `register_gcode`, `publish_state`, `data_dir`, `log` | manifest `command`, `ext.state.set`, `ext.data_dir`, `ext.log` |
| `queue_move`, `wait_idle`, `toolhead_pose`, `homed_mask`, `is_printing`, `is_aborted` | a session; objects; cancellation |
| `accel_start/poll/stop` | `stream.open` |
| the daemon loads one `.so` holding everything | an extension process (a Rust binary using a small client crate, or Python) and a stage library holding only the evaluator |

The draft's host work in 5.1 (fitter), 5.2 (registers, simulated
`MSCNT`) and 5.3 (recording with motion) is unchanged; only who calls it
changes. The draft's requirement that enable, disable and trim never
block segment streaming is met by the controls channel (5.3), and
no table is ever swapped under a moving motor.

## 8. Fit check against other plugin types

| plugin type | parts | missing after this proposal |
|---|---|---|
| calibration prints, start and end sequences | macros (built) | nothing |
| driver tuning from a motor database | extension, `driver.reg.*` | nothing |
| adaptive mesh, purge lines | macros over `printer.job.objects` (built) | nothing |
| filament changer | extension, hooks | extra steppers and sensors as config objects; hooks built |
| LED effects | extension | an LED frame call at a few tens of Hz |
| frame-expansion Z compensation | extension | a slow offset channel beside `gcode_offset` |
| skew, axis twist | `toolhead-map` stage | that kind designed |
| arcs, firmware retraction | `move-filter` stage or built-in | that kind designed |
| timelapse, spool tracking, notifications | plain API clients, not plugins | nothing |
| a new probe or sensor on a device | firmware | out of scope |

## 9. Not designed here

A plugin's own web panel; installing plugins and their Python
dependencies (`ks plugin install`); `toolhead-map` and `move-filter`;
raw bus access; firmware extensibility; signing or sandboxing.

## 10. Build order

| slice | content | makes possible |
|---|---|---|
| P1 | extensions-proposal slices 2 and 3 as planned, with the manifest and `needs` from the start, and `exec` hosts beside Python | commands and sessions from a plugin |
| P2 | `stream.open`, session-scoped recording, move handles with print times, `excite` with direction, motor and tone | a Shake&Tune-class plugin, tested in virtual time on the simulated plant |
| P3 | data directory, artifacts with retention, overlay writes, plugin commands and artifacts on the web page | results a user can see and keep |
| P4 | `motor-offset` seam with a test stage compiled into the tests, adaptive fitter, bounds and epochs, `driver.reg.*`, simulated `MSCNT`, `stage.configure`, `stage.set`, the trace source | phase correction's host side |
| P5 | the `cdylib` loader and the `kiseki-stage` crate | the phase-correction plugin, built outside this repo |

P4 depends on P1 only, so it can run beside P2 and P3 (different crates:
`kiseki-machine` against `kiseki-printer` and `kiseki-api`).

## 11. Decisions

Decided (user, 2026-12-14):

- A plugin has two kinds of part: an out-of-process extension over the
  daemon API and in-process motion stages (section 2).
- The stage part is a shared library, and the extension provides its
  data through the host (5.3, 5.4).
- A plugin declares itself in `plugin.kdl` (section 3).
- Phase correction and Shake&Tune are rebuilt as GPL-3 Kiseki plugins;
  this interface is built to carry both.

- An extension host is any program speaking the envelope and the yield
  rule; the Python package and a small Rust client crate are both in
  this repo.
- One host process per plugin for now; shared hosts
  (extensions-proposal 5.1) may come later.

- A plugin's process may render images and publish them as artifacts
  (4.3). "The host renders nothing" (2026-12-11) is about the printer
  daemon, which only serves the files.

Decided (user, 2026-12-21):

- The interface is general: the host knows nothing of what a stage is for
  (5.1). The tests carry two unrelated stages, a ripple in position and a
  lead proportional to speed; needing a host change for the second would
  show the seam is too narrow.
- A stage is installed, replaced or cleared only when nothing moves and
  the queue is empty (5.3). Replaces "at the motor's next rest, also
  during a print" (2026-12-14).
- A stage declares its shortest ripple per speed range, and the plugin
  fades out what does not fit; the host does not slow moves for it (5.2).

*PROPOSED*, for the user to decide:

- The host holds an offset back where the path leaves its queue no room
  (5.2). The alternatives are to slow the path, which the decision above
  rules out, and to let the queue run below its guaranteed time.
- `eval` may take 1 microsecond per sample at install; while printing a
  stage is stopped for real lateness only, with 10 microseconds per sample
  as a guard (5.2).
- A stage's ripple may take three quarters of the motor's sustained
  segment rate and of the link's (5.2).

## As built: P1a (K-750, 2026-12-14)

Section 3 without any plugin code: the manifest is read and checked at
config load, its commands are in the dispatch, and every call to one
fails unless its extension host runs. Simulator
only; nothing of it depends on hardware.

Where things are:

- `crates/kiseki-config/src/plugin.rs`: the manifest (`Manifest`,
  `parse_manifest`), the closed `needs` list (`Need`; stream sources
  `STREAM_SOURCES` = `accel`), `Extension`, `Method`, `Field`,
  `OptionDecl`, `Stage` with `Control` (kinds `STAGE_KINDS` =
  `motor-offset`), the supported `api` range (`API_MIN`..`API_MAX`, 0..0),
  and the printer config's node (`plugin_node`: the manifest read from
  `<path>/plugin.kdl`, path relative to the declaring file or `~/`, its
  options checked and filled with the defaults). `PluginConfig::summary`
  is what `ks-printer check` prints for it.
- `crates/kiseki-config/src/macros/mod.rs`: what macros and plugin
  commands share, used by both (nothing copied): `command_name_ok`,
  `hints` (`visible`, `group`), `param` (the `param` grammar),
  `compile_params` (defaults compiled against the config) and
  `check_call_keys`. `compile_plugins` compiles the commands' parameters
  and refuses the name collisions; `compile_one` takes a call to a plugin
  command (an extended word the config's plugins declare) as a call and
  checks it against the manifest; `resolve_state` types
  `printer.ext.<plugin>.<field>` from the manifest's `object`
  (`StateRef::Ext` carries the type).
- `PrinterConfig::plugins` and `PrinterConfig::plugin_command` (the
  dispatch table's plugin entries). The `plugin` node is a named node
  (one namespace, `remove`), skipped by a firmware load.
- `crates/kiseki-gcode/src/plugin.rs`: a line that calls a plugin command
  is a `Command::Plugin`, from the console, a macro body (also through a
  computed word) and a file job alike; without a host it fails "`NAME`:
  plugin `p` is not running" (`MachineError::Refused`). `macros.rs` enforces the manifest's type when an extension
  value is read (none can be yet).
- `kiseki-api`: `MacroInfo.plugin` (absent for a macro); `macros.list`
  (`kiseki-printer` `convert::macros`) lists plugin commands beside the
  macros, sorted together.
- Example: `configs/sim/plugin-example/plugin.kdl`, named by
  `configs/sim/ender3-plugin.kdl` (loaded by the every-config test).
  Tests: `crates/kiseki-config/tests/plugins.rs`, the unit tests of
  `plugin.rs`, and `a_plugin_command_without_a_host_fails_as_a_command`
  in `crates/kiseki-printer/tests/integration/macros.rs` (the daemon in
  virtual time).

Deviations and choices:

- Collisions (*PROPOSED, pending the user*; section 3 keeps the accepted
  wording): a macro and a plugin command with one name, or two plugins'
  commands, are a load error naming both. 4.8 says "the macro wins"
  (written for a run-time `ext.command.add`; a manifest is known at
  load); the alternative is "macro wins", with a warning.
- Review round: a plugin name that is the first segment of an API method
  in `kiseki_api::METHODS` (`machine`, `job`, `config`, ...) or `ext` is
  a load error at the manifest's `plugin` node (the methods are
  `<plugin>.<verb>`). A command may not have the name of a command the
  G-code layer skips (`HARMLESS_EXTENDED`: a file carrying it would fail
  while the host is down). A plugin command named `PAUSE`, `RESUME` or
  `CANCEL_PRINT` loads, as a macro of that name does, but `ks-moonraker`
  translates those words itself and they never reach the plugin.
- A bare word or a glued `NAME=1` in a macro's call to a plugin command
  is the same load error as for a macro. `job.start {run}` with a plugin
  command is refused "`NAME`: plugin P is not running" (`refused`).
- A `plugin` node's manifest is read when the file is parsed, but its
  errors count only when the node survives layering: `remove "plugin"
  "x"` clears a plugin that is not installed. The manifest must be a
  regular file of at most 1 MiB (a FIFO would hang the load).
- The manifest's `plugin` node needs `version`, `api` and `license`; the
  config node's name must equal the manifest's. Names: plugin, field and
  stage names lower case with `_`; option names kebab case; method verbs
  lower-case words joined by `.`.
- `extension` is required as soon as the manifest declares a command,
  method or object (nothing else could serve them); a `stage` requires
  `stage` in `needs`. `exec` is looked for when `ks-printer check` prints the
  plugin and when it is started; `python` and `lib` are not.
- `stream:` takes only `accel`, the one source designed; others join the
  list with their sources.
- A parameter default may be a `"{expr}"` as in a macro; it is compiled
  against the config and evaluated at the call.
- The literal checks of a body call (a written-out value of the wrong
  type, or a number outside `min`/`max`) now also apply to calls between
  macros: such a call failed every time that line ran before; now the
  config does not load, also when the line never runs (inside an `IF`
  that is never true).
- Not built: `ext.<plugin>` objects in the model, methods, stages, the web
  page's treatment beyond the list (the control page shows plugin
  commands as macro buttons).

## As built: driver registers and motor events (K-756)

Section 4.5 and, of 5.2, the epochs. How it works:
`docs/host-architecture.md` "Motor references" and "Driver registers",
`docs/dev/09-host.md` "Driver registers and motor events". Deviations:

- The driver facts are fields of the existing `steppers.<name>` object;
  there is no `motors.<name>`.
- Only a TMC5160's microstep table can be written, and only with the
  motors released (the device refuses it on an enabled motor).
- A fact the design does not name: `mscnt_step`, which relates `MSCNT` to
  `usteps`, DIR polarity included.
- Three more events than designed: `unhomed`, `recovered` and
  `driver-setup`.
- *PROPOSED, pending the user:* `driver-registers` alone lets a plugin write
  any microstep table. A table can heat a motor to about twice what its run
  current does, and it stays in the driver until the motor supply is
  switched off (`docs/host-architecture.md` "Driver registers"). A write
  that fails or is interrupted leaves such a table without a faulty plugin,
  and the machine can be brought up and enabled with it. Kiseki could
  instead check that a table is consistent and no hotter than the default
  wave, refuse the enable after an unfinished table until the driver has
  lost its supply, or ask for a word of its own in the printer config.
- A paused job's own command cannot use the registers either.

## As built: P4a (K-755)

Sections 5.1 and 5.2, and of 5.3 the machine's side of configure,
controls and trace, as Rust calls on `Machine` (`motor_offset_install`,
`_clear`, `_set_controls`, `_status`, `_trace`, `_take_trace`). How it
works: `docs/host-architecture.md` "Motor-offset stages". Tests:
`crates/kiseki-machine/tests/integration/motor_offset.rs`, with two
unrelated stages, a ripple in position and a lead proportional to speed.
What a ripple costs is known at install. What a lead costs depends on the
path (each corner takes segments of its own), so nothing at install and
nothing in `OffsetStatus::available` tells its author; `held_back` does,
once it ran.

Deviations from 5.1 to 5.3:

- The applied offset is limited to `max_rate`. A stage whose output jumps
  (a lead at a corner) is followed a little later instead of being
  refused or stopped; the count is `OffsetStatus::rate_limited`, and a
  trace sample has both the output and what was applied.
- A stage that needs more segments than it was found to need at install
  is held back like any other, not stopped.
- A violation leads the offset to zero and stops the queue at the
  shortest stop; it does not let queued moves run uncorrected.
- The last move of a run is corrected too. When the offset cannot reach
  zero inside it, the motors of the device stand a few samples more.
- Install is also refused for a motor that turns with the extruder.
- Further install limits, *PROPOSED*: `max_rate` at most half the motor's
  step rate, `max_offset` at most 0.1 s of `max_rate`, a ripple of at
  least 4 motion ticks.
- Controls apply from the next move committed, not from the next piece.

Not built: the trace as a stream (5.3).

## As built: loading and control of stages (K-757)

Sections 5.3 and 5.4 without the trace stream. How it works:
`docs/dev/09-host.md` "Motion stages", `docs/config.md` "Writing a motion
stage". Tests: `crates/kiseki-stage`, and
`crates/kiseki-printer/tests/integration/stages.rs` with a real process and
real shared libraries.

Deviations from 5.3 and 5.4:

- Libraries are loaded when the plugin's program is started, not when the
  config loads: `ext.restart` then takes a new build of the library too,
  and a library that does not load leaves the config and the plugin's
  commands working.
- `MotorOffsetV1` begins with its ABI number and its size, `create` and
  `eval` return whether they succeeded, and a panic comes back as text.
  `OffsetBounds` has bands of speed in place of one period, and `flags`.
  One bit has a meaning (the stage does not use the position); a stage that
  sets another is refused, so a later version can give one a meaning without
  breaking the libraries built until then.
- `stage.configure` has no `flush`, and takes values of controls, so that
  the first move already has them. The parameters are the binary message
  right after it.
- Controls are named in an object, `controls: {gain: 0.8}`, and hold from
  the next move committed.
- `ext.<plugin>.stages` is a list, and a motor is in it only while the
  stage is on it. It has the share held back, not the raw counts.
- A motor is named by its `stepper` node (`stepper-x`), and its facts are
  the fields of `steppers.<name>`; there is no `motors.<name>`.
- `stage.clear` is open to a client that is no plugin and names the plugin.
  A plugin that is gone could not take its stage off otherwise.
- A motor has one stage. A second one, also of the same plugin, is refused
  until the first is cleared.

## As built: streams, print times of moves, and what a plugin keeps (K-752, K-1279)

Section 4.1, and of 4.3 the data directory. How it works:
`docs/dev/09-host.md` "Sessions and extension hosts"; for a plugin's author:
`docs/config.md` "Writing a plugin in Rust". Tests:
`crates/kiseki-printer/tests/integration/streams.rs` with a real process, the
simulated ADXL345 and the mechanical plant. Simulator only.

Deviations and choices:

- A stream opens only inside a session, and only for a plugin's program: no
  other client of the API takes binary messages. At rest and without a
  session there is `accel.record`.
- One stream at a time, not in a job, and only from rest.
- Homing and probing are refused while it is open, instead of ending it: a
  trigger that is armed ends the device's stream.
- A call answers with a number, not with the times: they are known only once
  the queue commits the move. `motion.moves` gives them, any number at once,
  to any client.
- The handle covers whatever one operation queued, a whole macro too.
- A print time is a time on the daemon's clock, the one that `ext.tick`
  gives.
- The samples have the axes of the chip, in g, as in `accel.record`.
- The first second of samples comes late, once there are enough reads to
  fit their times to.
- `ext.<plugin>` has every field of the manifest's `object`, `null` without
  a value. The values go when the program ends.
- The simulator has a data directory of its own, `plugins-sim`.

Not built: excitation (4.2), artifacts (4.3), and any source but
accelerometers.
