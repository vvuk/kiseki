# Remote API object model: proposal

Status: **design accepted; OM0, OM1, OM1b and OM2 built on the simulator**
(section 9, "As built"); the `state` topic is retired; OM3 not
built. Decisions 1 to 6 were DECIDED
by the user on 2026-12-06 (section 11). The same day the user decided
the naming rule between macros and the model (section 7.1) and asked for
the model to be shaped for more than one toolhead (section 3.2). The
three choices of section 7.7 were DECIDED (a) by the user the same day. Feature ksk-htax, daemon slice 4,
epic ksk-a7ay.

This **revisits decision 3 of the daemon design**
(2026-11-30: typed state document first, generic object model deferred
to the extension work). The user decided on 2026-12-06 to have the
object model now (decision 1 below).

The token, the monitor stream through the daemon's port and the control
page gaps were built separately (the front door).
They build on this model and come after it in the slice plan (section 10).

Sources: `crates/kiseki-api/src/lib.rs` (the state document, methods,
fixture), `crates/kiseki-printer/src/core.rs` and `convert.rs`
(`Shared::refresh`, the publisher, `same_but_time`, the state words),
`crates/kiseki-config/src/macros/expr.rs` (`StateRef`) and `mod.rs`
(the `printer.` name resolver), `crates/kiseki-gcode/src/macros.rs`
(`StateView::read`), `docs/user/12-macros.md`, the shipped configs in
`configs/printers/`, [extensions-proposal.md](extensions-proposal.md) section 3,
`web/src/lib/api/`, `web/src/lib/control/view.svelte.ts`.

## 1. What it is and is not

**Is:** a way to read all published daemon state as a set of named
**objects**: one per configured thing, plus a few singletons. A client
can list the objects and their schema at run time, read any subset, and
subscribe to any subset with change-only deltas. One model serves the
web pages, the CLI, extensions, macros and any generic client.

**Design goal in its own right:** a generic client with no compiled-in
knowledge of Kiseki can:

1. discover every object and every field, with its type and unit;
2. read all of it;
3. follow it with deltas;
4. find the methods that act on an object.

Whatever a page shows, a generic client can show too.

**Is not:**

* A write model. Changes stay typed methods (`namespace.verb`, queued or
  immediate, as in the daemon's API). There is no "set
  field X": a field has no single meaning for queued versus immediate,
  for refusals, or for the units an action takes.
* A history store. The monitor keeps history.
* A change to the device protocol, the machine layer, or the publisher's
  rate and lock rules.

## 2. What exists today

| piece | as built | gap for a generic model |
|---|---|---|
| state document `StateDoc` | one typed struct (`summary`, `config`, `session`, `machine`, `heaters[]`, `fans[]`, `sensors[]`, `leds[]`, `job`, `last_job`, `queue`, `gcode_offset`, `eddy`, `diagnostics`, `ext`). It is rebuilt on every publisher look (250 ms, `Machine::try_status`) and sent whole on change, at most every 250 ms | per-thing data sits in arrays (by index, not name); no subset reads; every send is the whole document, and while heaters are on that means every 250 ms |
| topics | `state` (whole document; the newest replaces a queued one), `event` (500 replayed), `console` (not replayed), `job` | no per-object subscription; no console history |
| discovery | `hello.methods` (method names) | no object list, no field schema, no units at run time |
| schema check | a `kiseki-api` test writes `web/src/lib/api/fixture.json` (one instance of everything); `schema-check.ts` compares its shapes with the hand-written `types.ts`; `schema.test.ts` checks enum values | instance shapes only; nothing a client can ask for at run time |
| diagnostics (section 17) | a `diagnostics` object that never causes a push by itself (user, 2026-12-03) | must stay true, per field, in any delta scheme |
| macro state names | a closed list (`StateRef`), resolved at config load, read live on the command thread (`StateView`); section 7.2 lists every name | names and values differ from the document in places (section 7) |
| extensions | the `printer` object in Python reads "the last state document" (extensions-proposal 3.2); `ext` map reserved | needs the same names as remote clients |

## 3. The model

### 3.1 Objects and names (DECIDED 2026-12-06, decision 2; the macro rule is section 7)

An object has an **id**, a **kind** and a fixed set of **fields**.

* **Collections** of configured things are plural and keyed by the
  config name: `heaters.bed`, `fans.part`, `sensors.chamber`,
  `leds.status`, `devices.main`, `steppers.stepper_z1`, `probes.eddy`.
  Toolheads are keyed by tool number: `toolheads.t0`, `toolheads.t1`
  (section 3.2).
* **Singletons** are a bare word: `daemon`, `config`, `machine`,
  `motion`, `shaper`, `gcode_offset`, `job`, `last_job`, `files`,
  `mesh`, `calibration.eddy`. `toolhead` is the view of the active
  toolhead (section 3.2).
* **Extensions** publish under `ext.<extension>`.
* The id is the collection plus the name, joined by one `.`.
* A **field path** is the field name, then member names for structured
  fields. Axes are named members (`.x`, `.y`, `.z`, `.e`), never array
  indices, so the model's JSON carries `{"x": .., "y": .., "z": ..}`
  where today's document has arrays.
* **Relations** between objects are by id, never by nesting: a toolhead
  names its heater as `"heaters.hotend"`.
* A config name must not contain `.`, `"` or control characters. It is
  **unverified** whether `kiseki-config` already refuses them. Slice OM1
  adds the check if not; it is a config error, caught at load.
* Ids are stable across reconnects and daemon restarts while the config
  names the same things. The model carries a **`generation`**: it
  changes when the set of objects changes (a config reload with a
  different config). A session ending or starting changes values, not
  the set.

### 3.2 Toolheads: a collection, the active one and toolhead 0

The config side (the `toolhead` node that fills `name`, `tool` and the
relations) is `docs/config.md` "Toolhead"; the model's toolheads as
built are in `docs/dev/09-host.md` "The object model".

Nothing multi-toolhead is built, and nothing multi-toolhead is built in
these slices. Today every printer has one toolhead:

* `kiseki-config` admits one `toolhead` node (its extruder, heater and
  part fan; a second is refused);
* `M106` defaults to the toolhead's `part-fan`;
* `T<n>` selects only the one toolhead's number;
* the Trident config says "two toolheads (a tool changer); only toolhead
  0 is configured".

The model takes the shape that will hold for tool changers and IDEX, so
that adding them adds objects and values, not new names.

**Ids: `toolheads.t<n>`, where `n` is the tool number** (DECIDED,
user, 2026-12-06, choice 3 in section 7.7). The reasons:

* G-code selects a tool by number (`T0`, `T1`), and slicers emit those
  numbers. The id maps one to one onto the G-code word.
* `toolheads.t0` exists on every printer, whatever the config calls
  things, so a client or a macro can always name toolhead 0. On a
  printer whose toolheads have other numbers it is an empty member: not
  active, `name`, every relation and the positions `null`, `homed` all
  false (PROPOSED, as built).
* `t0` is an identifier, so the macro language needs no brackets
  (`printer.toolheads.t0.homed.x`). A bare `0` would need
  `printer.toolheads["0"]`.
* The config's toolhead name (an IDEX "left" and "right") goes into the
  field `name`, not into the id, so ids stay predictable.

**The active toolhead** is the singleton `toolhead`: a view of one member
of the collection, of the same kind, whose `id` field says which one it
is (`"toolheads.t0"`).

* **Which one:** the tool selected by the last tool selection. At start,
  and on every printer without tool changing, that is the configured
  toolhead with the lowest tool number, `t0` when there is none
  (PROPOSED, as built); on the shipped configs that is `t0`. In IDEX copy
  or mirror mode both carriages are `active`; the active toolhead is the
  selected (primary) one, the carriage whose coordinates the G-code
  positions refer to. It is always one whose `active` is true.
* **Nothing selected** happens only on a tool changer with every tool
  docked. Then every `active` is false, `toolhead.id` is `null` and
  every field of `toolhead` is `null`. A macro reading
  `printer.toolhead.<field>` gets the error "no toolhead is active".
  On a printer without tool changing, that one toolhead (`t0` on the
  shipped configs) is always active: `active` means selection, not readiness, so it stays true while the motors are
  released or the machine is faulted.
* **Subscribers when the active toolhead changes:** a subscriber to
  `toolhead` gets **one delta carrying every selected field of
  `toolhead` with its full value** (not only the fields that differ),
  `id` included. A client therefore never holds fields of two different
  toolheads under `toolhead`. Subscribers to `toolheads.t<n>` see that
  toolhead's own changes, its `active` flag among them.
* A client that subscribes to both `toolhead` and the active
  `toolheads.t<n>` receives the same values twice. That follows from one
  selection per connection (DECIDED 2026-12-06): the client chooses what
  it wants.

**What belongs to a toolhead and what is machine-wide.** Four machines
were considered: the Ender (one toolhead), the Trident (a tool changer,
one used), a tool changer with several tools, and IDEX (two X carriages,
shared Y and Z).

| quantity | where | why |
|---|---|---|
| position: queued end (G-code coordinates), live nozzle position (machine coordinates) | per toolhead (`position`, `live_position`) | IDEX carriages have their own X; on a tool changer the nozzle position is the carriage plus that tool's offset. `null` for a toolhead that is not carried or not homed |
| homed flags | per toolhead (`homed`): the axes that move this toolhead | equal to the machine's X/Y/Z on one toolhead or a tool changer; an IDEX carriage has its own X |
| limits in force (`SET_VELOCITY_LIMIT`), the last queued move | machine-wide, `motion` | one planner and one queue serve every toolhead |
| extruder: filament and nozzle diameters | per toolhead (static) | each tool has its own extruder and nozzle; today's single `extruder` node is toolhead 0's |
| the extruder's heater | per toolhead, relation `heater` -> `heaters.<n>` | today the extruder's `heater` (default `hotend`) |
| part fan | per toolhead, relation `part_fan` -> `fans.<n>` | the toolhead's `part-fan` in the config (the `M106` default) |
| tool offset | per toolhead `offset`, **reserved** (0 for every toolhead until tool changing exists) | only multi-toolhead machines fill it |
| the G-code offset | machine-wide, `gcode_offset` | one interpreter |
| input shaper | machine-wide, `shaper` (per axis) | the axes are shared; a per-carriage X shaper on IDEX is OPEN |
| probe | machine-wide, `probes.<name>` | one probe per machine today; a per-tool probe on a tool changer is OPEN (no field reserved) |
| axis limits, kinematics limits | machine-wide, `config` | from the config |

### 3.3 Kinds and fields

Every field is always present on the wire. "No value" is `null`; object
types use no `skip_serializing_if`. So a delta can carry a null as a
value, and a client never has to tell "absent" from "null".

Each field has a **class**:

* `live`: changes during operation;
* `static`: fixed for a generation (config values);
* `diagnostic`: never causes a send by itself (section 4.3);
* `macro-only`: a macro can read it, but the published look lacks it
  (section 7.5); in the schema with type and unit, `null` on the wire;
* `reserved`: exists for machines not supported yet, with a stated value
  until then (section 3.2).

**M** marks a field a macro reads, after the renames of section 7.2.

| id | kind | fields (class) | from today |
|---|---|---|---|
| `daemon` | daemon | `summary`, `session`, `last_error`, `queue_running`, `queue_pending`, `estop_latched` (live); `instance`, `version`, `started_wall` (static) | `summary`, `session`, `last_error`, `queue`. New: `estop_latched` and `started_wall` (UNIX seconds) |
| `config` | config | `ok`, `file`, `errors` (live); `axes.<x/y/z>.min`, `.max` **M**; `axes.<x/y/z>.homing` (`switch`, `sensorless`, `eddy`, `load_cell`, `null`: no homing); `kinematics.max_velocity`, `.max_accel`, `.square_corner_velocity` **M** (static) | `config`; the static parts are new to the API |
| `capabilities` | capabilities | `probe`, `bed_mesh`, `z_tilt`, `eddy_calibration`, `resonance_x`, `resonance_y`, each `{available, reason}` (static; `null` while the config does not load; `docs/proposals/capabilities-proposal.md`) | new |
| `machine` | machine | `state` **M** (`disconnected`, `connected`, `configured`, `ready`, `faulted`, `shutdown`), `reason`, `release_in_s`, `fault_released`, `age_s` (live); `lock_hold_max_s`, `motor_position.<x/y/z>`, `mesh_correction` (diagnostic) | `machine.*` minus position, homed, devices; `machine_age_s`; `diagnostics.motor_position`, `diagnostics.mesh` |
| `motion` | motion | `velocity`, `accel`, `square_corner_velocity` **M** (the limits in force: the config's, or lower ones set by `SET_VELOCITY_LIMIT`) (live); `last_move.cruise` **M** (macro-only) | new (`Machine::toolhead_limits`) |
| `toolheads.t<n>` | toolhead | `id`, `name` (the config's), `tool` (static); `active` (live); `position.<x/y/z/e>` **M** (macro-only: queued end, G-code coordinates); `live_position.<x/y/z>` **M**, `homed.<x/y/z>` **M** (live); `filament_diameter`, `nozzle_diameter` **M** (`null` without an extruder), `heater`, `part_fan`, `extruder_steppers` (relations, `null` without one), `firmware_retraction` (its extruder has `retraction`) (static); `offset.<x/y/z>` (reserved: 0) | `machine.position`, `machine.homed`; `config.extruder`; the rest new |
| `toolhead` | toolhead | the same fields as the active `toolheads.t<n>`; `id` names it (live) | view (section 3.2) |
| `shaper` | shaper | `x.type`, `y.type` **M** (`zv`, `mzv`, `zvd`, `none`); `x.frequency`, `x.damping`, `y.frequency`, `y.damping` **M** (Hz, ratio; `null` without a shaper) (live) | new (`Machine::shapers`) |
| `gcode_offset` | gcode_offset | `x`, `y`, `z` **M** (live) | `gcode_offset` |
| `factors` | factors | `speed`, `flow` **M** (percent; live) | new (K-685, `docs/proposals/explicit-actions-proposal.md` section 5) |
| `heaters.<name>` | heater | `temp` **M**, `target` **M**, `duty`, `control` (live); `max_target`, `kind` (`bed`, `hotend`, `chamber`, `other`) (static); `c_per_code` (diagnostic) | `heaters[]`, `diagnostics.heaters[]` |
| `fans.<name>` | fan | `duty` **M** (the duty the fan runs at), `set_duty`, `heater` (static), `forced` (live) | `fans[]` |
| `sensors.<name>` | sensor | `temp` **M**, `fault` (live) | `sensors[]` |
| `leds.<name>` | led | `kind` (static); `brightness`, `colors` (live) | `leds[]` |
| `devices.<name>` | device | `board` (static); `link_failed`, `drivers_unreleased` (live); `clock_ppm`, `clock_uncertainty_us`, `clock_samples`, `link` (diagnostic) | `machine.devices[]`, `diagnostics.devices[]` |
| `steppers.<name>` | stepper | `device`, `index`, `driver` (`tmc2209`, `tmc5160`, `null`) (static); `usteps`, `mm` (diagnostic) | `diagnostics.motors[]` |
| `job` | job | `state` **M** (`none` without a job, else `idle`, `running`, `pausing`, `paused`, `cancelling`, `done`, `cancelled`, `failed`), then the other `JobStatus` fields, `null` without a job (live) | `job` |
| `last_job` | job_report | `status`, `output`, `heaters` (live) | `last_job` |
| `files` | files | `dir` (static); `files` (live: the list as of the daemon's last look; refreshed on its own upload or delete and on `files.list`) | `files.list` result |
| `mesh` | mesh | `mesh`, `age_s` (live) | `mesh.get` |
| `calibration.eddy` | eddy_calibration | the `EddyState` fields (live) | `eddy` |
| `probes.<name>` | probe | `kind` (`eddy`, `switch`, `load_cell`), `offset.x`, `.y` (mm), `z_endstop` (static); readings later (OPEN). The eddy probe, the load cell Z homes against, and `probes.z` for a switch Z homes against when it can probe | new |
| `accelerometers.<name>` | accelerometer | `device` (relation), `chip` (`adxl345`, `lis2dw12`), `axes` (array of `x`, `y`: what `resonance-test` measures with it) (static) | new |
| `sim` | sim | `toolhead.<x/y/z>`, `can_bus_frames` (diagnostic; only with `--sim`) | `diagnostics.sim_toolhead`, `diagnostics.can_bus` |
| `ext.<extension>` | ext | whatever the extension declares (section 7.6) | `ext` map |

How a delta treats structured values:

* The unit of change is a leaf path (`toolhead.live_position.x`). The
  exception is the active-toolhead change of section 3.2, which sends
  every selected field in full.
* Arrays (`colors`, `output`, `files`, `errors`) are replaced whole.
* Large, rarely read values (`mesh.mesh`, `last_job.output`) live in
  objects a client subscribes to only on purpose.
* `job.objects` stays a method: its polygons are large and fixed per job.

### 3.4 Typed objects, generic wire; the document becomes a view

The Rust side stays typed. There is one struct per kind in `kiseki-api`
(module `objects`): `ToolheadObj`, `HeaterObj`, ..., reusing today's
`HeaterState` etc. without the `name`, which moves into the id. An
`Object` enum covers them all.

There is **one builder function per kind**, for example
`fn heater(&Status, name) -> HeaterObj`. The publisher calls it on its
look. The macro reader calls it too (section 7.4), so the two paths
produce the same data by construction. The `toolhead` view is the
active member's object with its `id`; there is no separate builder.

The publisher builds a `Model` (an ordered map from id to `Object`) from
**the same look** it builds the document from today. Then:

* **The model is primary; the state document is a view of it**
  (decision 6). `StateDoc` is assembled from the model: collections back
  into arrays, `toolhead` back into `machine.position` and
  `machine.homed`, axes back into arrays. `state.get` and the `state`
  topic keep working bit for bit while clients move over (section 9).
* On the wire every object is plain JSON keyed by id. A generic client
  needs only the schema (section 5). A typed client has types per kind,
  checked against the fixture as today.

The publisher's look gains three short readings: the limits in force
(`Machine::toolhead_limits`), the input shapers (`Machine::shapers`) and
the live G-code offset. It is unverified whether the first two can be
taken under the lock `try_status` already holds; OM1 checks this and
measures it.

## 4. Reads

### 4.1 Methods and topic

| method | class | params | result |
|---|---|---|---|
| `objects.list` | read | `{}` | `{generation, objects: [{id, kind}]}` |
| `objects.schema` | read | `{kinds?: [kind]}` | `{kinds: {kind: Schema}}` (section 5) |
| `objects.get` | read | `{select}` | `{seq, generation, objects: {id: {...}}}` |
| `objects.subscribe` | read | `{select, min_interval_s?}` | same as `objects.get`: the full current values of the selection, then deltas follow |
| `objects.unsubscribe` | read | `{}` | `{}` |

How `select` works:

* It has the form `{id: null | [field path]}`.
* The id `"*"` means every object, including ones added later in the
  generation. `null` means every field.
* An unknown id or field path is refused with `bad-request` naming it,
  so a typo is never a silent empty subscription.
* A selection is normalised before it is used or stored: a repeated
  field path is dropped, and so is a member path whose parent is also
  selected (the parent covers it). A field list longer than the kind's
  schema (every field and member, `objects.schema`) is refused with
  `bad-request`; a list without repeats is never that long, so no
  legitimate selection is refused, and the work of a pass stays bounded by
  the model's size (as built in OM1).
* **One selection per connection** (DECIDED 2026-12-06: no duplicates on
  the wire; a client multiplexes for itself). A new `objects.subscribe`
  replaces the old one and answers with the full values of the new
  selection.

Notification, topic `objects`:

```
{"topic":"objects","data":{"seq":1234,"generation":3,
  "changed":{"heaters.bed":{"temp":59.8,"duty":0.41},
             "toolhead":{"live_position":{"x":120.0}},
             "daemon":{"summary":"printing"}},
  "added":[], "removed":[]}}
```

In `changed`, a structured field carries only its changed members. A
leaf can be `null`, meaning the value is null now.

* Objects in `added` arrive with all their selected fields in `changed`.
* `removed` lists the ids that are gone (after a config reload).
* A `generation` change comes with the full `added` and `removed` lists,
  for the connection's selection: a connection whose selection does not
  touch an id that came or went gets no delta, and does not learn the new
  generation until its next change (per-selection lists, not a global
  rebroadcast).

### 4.2 Rates and coalescing

* Deltas are computed on the publisher's existing pass (every 250 ms
  and on a kick). Each connection is compared against what it was last
  sent, per selected leaf. Nothing is added to the intake path or in
  front of an `estop`.
* A connection gets at most one delta per `max(0.25 s, min_interval_s)`.
  The exception is a change of `daemon.summary`, `machine.state` or
  `job.state`, which goes out at once (the rule the `state` topic has
  today).
* If a delta is still queued in the connection's outbox when the next
  one is made, the two are **merged** (later values win), never dropped.
  The outbox stays bounded (today's 1 MiB rule, unchanged) and no
  change is lost; only intermediate values are.

### 4.3 Diagnostics never cause a send (user decision 2026-12-03, kept)

A field of class `diagnostic` is compared and remembered like the
others, but a delta is **not** sent because of it alone. When a delta
goes out for another reason, it carries the changed diagnostic fields of
the same look. `objects.get` always returns them as of the last look.
This is `same_but_time` applied per field instead of per document.

### 4.4 First snapshot and ordering

* `objects.subscribe` answers with the full selected values at model
  sequence `seq`. Every later delta has a larger `seq`. On one
  connection there is no gap and no overlap.
* **An answer never precedes the state it caused** (today's rule):
  1. the command thread refreshes with a waiting look before it answers;
  2. the refresh queues the delta on every subscribed connection;
  3. the response is queued after it, on the same outbox.

  Every response carries the `seq` of the model at the moment it was
  sent (a new optional field on `Response`), so a client can tell which
  state it was answered in.
* On reconnect there is no resume from a `seq`: the client subscribes
  again and gets full values. A new `daemon.instance` (the `hello` has
  it) means a restarted daemon. Events and the console start afresh;
  ids stay.

### 4.5 Streams stay streams

Events and console lines are not state, so the `event` and `console`
topics stay as they are. One addition, so that a client connecting late
sees what happened: `console` replays its last 200 entries to a new
subscriber, as `event` replays 500 (`log.get` pages the events). Both
carry `seq`.

## 5. Discovery and the single schema source (DECIDED 2026-12-06, decision 3)

**The schema of each kind** (`objects.schema`) describes every field
with:

* `path`: the field path;
* `type`: `number`, `integer`, `string`, `boolean`, `array` or `object`,
  each nullable or not; the item type for arrays; the enum values for
  closed strings;
* `unit`: `mm`, `mm/s`, `mm/s^2`, `degC`, `fraction`, `s`, `Hz`, `ppm`,
  `us`, and so on, or none;
* `class`: as in section 3.3;
* `doc`: one line.

Each kind also lists `methods`: the methods that act on an object of
that kind, and the parameter that names it (heater ->
`heater.set_target {heater}`, job -> `job.pause`, ...).

**Where it comes from:** the Rust types. `schemars` (MIT OR Apache-2.0)
generates JSON Schema from the serde types, with the doc comments as
descriptions. Unit and class are attributes on the fields. The daemon
serves the schema it was built with; nothing is written twice by hand.
The macro resolver walks the same schema (section 7.4).

**The TypeScript check keeps working.** The fixture test also writes one
instance of every kind, and every kind's schema, into `fixture.json`:

* `schema-check.ts` compares the hand-written per-kind types with the
  instances, as it does for `StateDoc` now;
* `schema.test.ts` checks enum values against the schema's enums;
* a Rust test checks that every kind has a schema, that every field has
  a unit or an explicit "none", and that the schema's fields are the
  struct's.

## 6. Behaviour on fault, stop, host loss and restart

| event | what clients see |
|---|---|
| machine fault, `estop` | a delta at once: `machine.state`, `daemon.summary`, `daemon.estop_latched`, the heaters' targets at 0 |
| the publisher cannot take the machine lock (during homing) | machine-sourced fields keep their last values and `machine.age_s` grows (today's rule); daemon-sourced fields stay current. A subscriber does not see `machine.age_s` grow while homing holds the machine lock, because it is `diagnostic` (it never sends alone); anything machine-sourced is unchanged at the same time, so nothing else sends either. A stale-reading client should use `objects.get` or its own timer. |
| device link lost, `no-device` | `devices.<name>.link_failed` is set; machine-sourced fields keep the last look with its age; the objects stay (same generation) |
| the active toolhead changes (only once tool changing exists) | one delta with every selected field of `toolhead` in full, `id` included (section 3.2); each `toolheads.t<n>.active` that changed |
| `session.reconnect` | values reset as the new machine comes up; same ids, same generation |
| `config.reload` with a different config | a new `generation`; `added` and `removed` in the next delta; things whose names did not change keep their ids |
| daemon restart | connections close; on reconnect there is a new `instance`; ids are unchanged for the same config |
| slow client | its deltas merge in its outbox; more than 1 MiB behind, it is disconnected (today's rule) |

The model adds no fault kinds. It reads nothing the publisher does not
read today, apart from the three readings of section 3.4.

## 7. One model for remote clients, extensions and macros

### 7.1 The rule (DECIDED, user, 2026-12-06)

> Macro names and object paths are the same wherever possible: a macro
> name `printer.<id>.<field path>` is that object's field. Where the path
> is the same, the data is the same: meaning, unit, type and enum values.
> A macro name differs from the model only where a stated reason requires
> it, and each such exception is listed with its reason (section 7.3).
> Avoiding a rename of built macro names, or of a few dozen config lines,
> is not such a reason.

The only permitted difference is the **sampling moment**:

* a macro reads live, on the command thread, when its expression is
  evaluated;
* the API reads the publisher's last look (at most 250 ms old while the
  machine lock is free);
* `config` values are folded into the macro at load.

A field that is `null` in the model is an error when a macro reads it,
with the reason as today ("the axis is not homed", "has no reading",
"no input shaper on X", "no toolhead is active"). Arrays and whole
structures are not macro values; only leaves are.

Macro names for toolheads (section 3.2):

* `printer.toolhead.<field>`: the active toolhead;
* `printer.toolheads.t0.<field>`: toolhead 0;
* `printer.toolheads.t<n>.<field>`: a toolhead by id.

### 7.2 Every built macro name, renamed to the model's path

The built names come from the code: `StateRef`
(`kiseki-config/src/macros/expr.rs`), the resolver
(`kiseki-config/src/macros/mod.rs`) and `StateView::read`
(`kiseki-gcode/src/macros.rs`); `docs/user/12-macros.md` lists the same
set. The new names follow from the toolhead shape of section 3.2.
**R** marks a rename and **V** a value change. Both are user-visible:
macros are built and documented, though nothing is promised
(decision 5).

| built macro name | new macro name = object path | change | why |
|---|---|---|---|
| `printer.position.<x/y/z/e>` | `printer.toolhead.position.<axis>` (macro-only) | **R** | the queued end is the active toolhead's |
| `printer.now.position.<x/y/z>` | `printer.toolhead.live_position.<axis>` | **R** | live nozzle position, per toolhead |
| `printer.homed.<x/y/z>` | `printer.toolhead.homed.<axis>` | **R** | homed flags, per toolhead |
| `printer.state` | `printer.machine.state` | **R** | a bare root scalar cannot be an object field; values are the same six words (checked against `convert.rs`) |
| `printer.job.state` | `printer.job.state` | **V**: `printing` becomes `running`; a console macro run during a paused job reads `paused`, not `none` | same path, so it must carry the model's data (choice 1, DECIDED (a), user, 2026-12-06) |
| `printer.toolhead.velocity`, `.accel`, `.square_corner_velocity` | `printer.motion.velocity`, `.accel`, `.square_corner_velocity` | **R** | the limits are the planner's, machine-wide; under `toolhead` they would claim to be per toolhead |
| `printer.last_move.cruise` | `printer.motion.last_move.cruise` (macro-only) | **R** | one planner queue, machine-wide |
| `printer.config.extruder.filament_diameter`, `.nozzle_diameter` | `printer.toolhead.filament_diameter`, `.nozzle_diameter` | **R** | the extruder belongs to a toolhead; today's single extruder is toolhead 0's, so the values are equal; read at evaluation, no longer folded at load, because the active toolhead can change |
| `printer.gcode_offset.<x/y/z>` | same | none | machine-wide, matches |
| `printer.heaters.<n>.temp`, `.target` | same | none | |
| `printer.fans.<n>.duty` | same | none | |
| `printer.sensors.<n>.temp` | same | none | |
| `printer.shaper.<x/y>.type`, `.frequency`, `.damping` | same | none; newly published | |
| `printer.config.axes.<axis>.min`, `.max` | same | none | |
| `printer.config.kinematics.max_velocity`, `.max_accel`, `.square_corner_velocity` | same | none | |

New names that follow from the model, needing no rename: every field
of `toolheads.t<n>` and `toolhead` (`printer.toolheads.t0.homed.z`,
`printer.toolhead.active`, `printer.toolhead.heater`, ...), and, under
choice 2, every other object field.

**Where the renames land** (counted in the shipped configs
`trident-manta-ebb36.kdl` and `ender3-skr-mini-eddy.kdl`):

| old name | uses |
|---|---|
| `printer.homed.*` | 12 |
| `printer.toolhead.velocity` | 12 |
| `printer.toolhead.accel` | 4 |
| `printer.last_move.cruise` | 4 |
| `printer.job.state != "printing"` | 4 |
| `printer.config.extruder.filament_diameter` | 5 |

That is about 40 lines. `printer.state`, `printer.position`,
`printer.now.position` and the rest appear only in docs and tests. Also
touched: `docs/user/12-macros.md` and the tests of `kiseki-config` and
`kiseki-gcode`.

An old name gets a **load error naming the new one** ("`printer.state`
is now `printer.machine.state`"). There are no aliases. (As built,
`printer.homed.<leaf>` stayed as the short form of
`printer.toolhead.homed.<leaf>`, user decision 2026-12-12, K-711.)

### 7.3 Exceptions: macro names that differ from the model

**None proposed.** Every built name maps onto an object path. Cases
considered and rejected:

* keeping `printer.homed.x` or `printer.state` as shorthands: no reason
  beyond avoiding renames;
* keeping the limits under `toolhead`: wrong for more than one
  toolhead.

Values that exist only on the macro side (`toolhead.position`,
`motion.last_move.cruise`) are **not** exceptions. They keep the model's
path, are reserved in the schema, and are `null` in the API
(section 7.5). A future exception needs a row in this section with its
reason.

### 7.4 The reverse direction: every object field is readable from a macro (choice 2, DECIDED (a), user, 2026-12-06)

Name resolution becomes generic:

* At config load, the resolver checks `printer.<id>.<path>` against the
  schema of the object's kind (section 5) instead of the closed
  `StateRef` list. It knows a collection's ids from the config (the
  toolheads: one per tool number, and `t0` always).
* The type of the expression comes from the schema. Enums are strings;
  a nullable leaf can error at run time.
* At evaluation, the macro reader calls the kind's builder (section 3.4)
  on a live status and takes the leaf. `config` leaves are folded at
  load as today.

So every field of every kind is readable (`printer.heaters.bed.duty`,
`printer.toolheads.t0.active`, `printer.daemon.estop_latched`, ...).

The objects come from two places:

* **The machine, interpreter and config**: built in `kiseki-gcode`.
* **The daemon**: `daemon`, `files`, `last_job`, `calibration.eddy`,
  the job's fields beyond `state`. These come through an `ObjectSource`
  trait that `kiseki-printer` gives the command thread. It is read under
  the daemon's own short state lock, never across a machine call. The
  daemon is the only runner (one-shots use the same core), so this
  source always exists.

Dependencies: the object kinds live in `kiseki-api` (serde only, no
I/O). `kiseki-config` gains a dependency on `kiseki-api` for the schema
walk. That is a new edge, light, with no cycle: `kiseki-api` depends on
no kiseki crate.

**What is left of resolution order without shorthands.** A name has
exactly one reading:

* the first segment is a singleton id (`toolhead`, `motion`, `job`,
  ...) or a collection word (`toolheads`, `heaters`, ...). The two sets
  are disjoint by construction (singular `toolhead` against plural
  `toolheads`), and a Rust test checks it;
* after a collection word comes a name, which the config supplies;
  after an id, a field path from the schema. A config name equal to a
  field name is harmless, because the position decides;
* `ext.<name>.<key>` is resolved at run time (section 7.6);
* the old names of section 7.2 are a list of load errors, consulted
  only when nothing else matched.

Cost of choice 2: one trait and a schema walk in the resolver, about 400
of OM1b's lines. With choice (b), only machine, interpreter and config
objects; the daemon objects and `ObjectSource` are dropped (about 150
lines less).

### 7.5 Queued and macro-only values

The publisher's look sees executed state. These come from the command
thread's interpreter and queue, which the publisher cannot read
consistently:

| field | why macro-only | when published |
|---|---|---|
| `toolheads.t<n>.position.<x/y/z/e>` (and `toolhead.position`) | queued end in G-code coordinates: needs the running interpreter (the console's or the job's) | OPEN: when the command thread hands its interpreter's pose to the publisher after each command (no slice planned) |
| `motion.last_move.cruise` | per interpreter (in a job, "no move yet" until the job's first move) | OPEN, as above |

Both are in the schema with class `macro-only`, so the names are
reserved and consistent, and the API returns `null` for them.

### 7.6 Extensions

* The Python `printer` object (extensions-proposal section 3) reads the
  same objects through `objects.subscribe`:
  `p.objects["heaters.bed"].temp`, with `p.heaters["bed"]` and
  `p.toolhead` as sugar for the same ids (DECIDED 2026-12-06,
  decision 4).
* Each extension publishes one object, `ext.<name>`. Its fields are set
  with `ext.state.set {key: value}` (extensions-proposal 5.3).
  `ext.register` may declare a schema for them (type, unit, class);
  without one the fields are `untyped` in the schema.
* **From a macro**, `printer.ext.<name>.<key>` cannot be checked at
  config load, because extensions register after the config loads. It
  is resolved at evaluation:
  * a number, string or boolean value is returned;
  * an unknown extension or key, `null`, or an array or object value is
    a run-time error;
  * a declared schema's type is enforced.

### 7.7 User choices (DECIDED (a) on all three, user, 2026-12-06)

1. **The job state words.** (a) The macro takes the model's words:
   `running` instead of `printing`, and a console macro sees the job's
   real state (`paused`, ...). (b) The model takes the macro's
   `printing` in `job.state`; that changes the API, the web page and the
   journal file's stored states. **DECIDED (a)** (user, 2026-12-06): four config lines
   change instead of a wire value and a file format, and macros learn
   about `paused`.
2. **Macro reach.** (a) Every field of every object is readable from a
   macro, resolved through the schema; the daemon supplies its objects
   through `ObjectSource`. (b) Only the machine, interpreter and config
   objects (the toolheads included). **DECIDED (a)** (user, 2026-12-06): the rule then
   holds both ways with no exceptions to remember, for one trait.
3. **Toolhead ids.** (a) `toolheads.t<n>` by tool number, with a config
   name (when one exists) in the field `name`. (b) Keyed by a config
   name, which the config cannot give today, so toolhead 0 would have no
   predictable id. (c) A bare index (`toolheads.0`), which needs
   brackets in macros. **DECIDED (a)** (user, 2026-12-06): it matches `T<n>`, is
   predictable on every printer and is an identifier.

### 7.8 The test that enforces the rule

Built in OM1b (`kiseki-printer/tests/integration/macro_objects.rs`; section 9, "As
built: OM1b"). It runs in virtual time, generated from the types, with no
hand-kept table:

1. Walk the schema of every kind and list every leaf path, for a
   simulated printer whose config has every kind (Trident on `--sim`
   with a chamber sensor, an LED and input shapers). Include
   `toolheads.t0` and `toolhead`.
2. For each leaf, build `printer.<id>.<path>`. It must resolve through
   the config loader with the schema's type.
3. With the machine idle (so live and published values agree), evaluate
   it in a macro. It must equal the same leaf in `objects.get` of that
   moment, or both must be null/error. Enum values must be in the
   schema's list.
4. `macro-only` leaves must resolve and evaluate, and be `null` in
   `objects.get`. `reserved` leaves must have their stated value.
5. `printer.toolhead.<leaf>` equals `printer.toolheads.t0.<leaf>`
   (`t0` is the active one).
6. In `kiseki-config`: any `printer.` name that is not a schema path is
   a load error, and each old name's error names its new name.
7. A Rust test: singleton ids and collection words are disjoint.

The active-toolhead switch (one full delta) cannot be driven on a real
config yet. It is tested on the model builder with a synthetic status
holding two toolheads: switching the active one gives one delta with
every selected field of `toolhead`, and `active` is true on the one
named by `toolhead.id`.

## 8. Versioning (DECIDED 2026-12-06, decision 5: option b)

`api` is 0 and **nothing is promised** until a test version is tagged,
as for `PROTOCOL_VERSION`. Clients ignore kinds, fields, enum values and
methods they do not know. `objects.schema` describes what this build
serves; `daemon.version` names the build.

## 9. Migration without a flag day

| step | what moves | what keeps working |
|---|---|---|
| OM0 | the macro renames and the job state words of section 7.2 (`kiseki-config`, `kiseki-gcode`, shipped configs, `docs/user/12-macros.md`); old names are load errors naming the new ones | everything else; the API is untouched |
| OM1 | the model (toolheads included), `objects.*`, topic `objects`, console replay, `seq` on responses, the new readings and static fields | `state.get` and topic `state` (built from the model), every existing method |
| OM1b | macros resolve through the model's schema (`printer.toolheads.t0.*` and every other field); `ObjectSource`; the rule test | macro names as renamed in OM0 |
| OM2 (built) | the `web/` control and calibration pages, `ks status` and `tui` read objects | the `state` topic, for anything not moved (`ks-printer`'s one-shot `run`, the daemon's tests) |
| retire (built) | `ks-printer run` and the daemon's tests read objects; the `state` topic is removed (decision 6) | `state.get`, a one-shot snapshot built from the model |

Methods that return parts of the state today (`files.list`, `mesh.get`)
stay; their objects are the subscribable form.

**As built: OM0** (bean ksk-tumg). The renames and the value change of
section 7.2 are in, nothing else:

* `kiseki-config` (`macros/mod.rs`, `macros/expr.rs`): the resolver
  takes `printer.toolhead.position.<x/y/z/e>`,
  `.live_position.<x/y/z>`, `.homed.<x/y/z>`, `.filament_diameter`,
  `.nozzle_diameter`, `printer.machine.state`,
  `printer.motion.<velocity/accel/square_corner_velocity>` and
  `printer.motion.last_move.cruise`. `StateRef` variants follow
  (`LivePosition`, `Extruder`, `MachineState`, `Motion`). The old names
  are a list consulted only when nothing matched (`renamed`): each is a
  load error "`printer.state` is now `printer.machine.state`".
  (`printer.homed.<x/y/z>` is not in that list since K-711: it is the
  accepted short form of `printer.toolhead.homed.<axis>`, as section 9
  notes.)
* The extruder diameters are read at evaluation from the loaded config
  (`Machine::config`), not folded at load; a config with no `extruder`
  is still refused at load, as before.
* `printer.job.state`: `JobState::word` (`kiseki-gcode/src/job.rs`)
  gives the model's words and is also what `convert::job_status` sends
  as `JobStatus.state`, so the two cannot drift. A job macro and a
  console macro during a job read the job's state at each step
  (`running`; on the console during a pause `pausing` or `paused`; no
  macro runs in the other states); outside a job it stays `none`.
  `JobState`'s `Display` (`printing`, used in text output) is unchanged.
* `printer.toolheads.t0.<field>` is not in OM0: section 9 gives it to
  OM1b with the generic resolver.
* A macro that still compares `printer.job.state` with `"printing"`
  loads and is then always unequal; nothing warns about the literal.

**As built: OM1** (bean ksk-sg3o). The model, its reads and the topic
are in; the state document is a view of the model. Where it differs from
the design above, and why:

* **Where things are.** `kiseki-api/src/objects.rs`: one struct per kind
  (`DaemonObj`, `ToolheadObj`, `HeaterObj`, ...), the `Object` enum,
  `Model` with `Model::state_doc` (the document as a view), the schema
  walk, and the pure delta functions (`project`, `diff`, `merge`,
  `compute_delta`, `ObjectsDelta::absorb`). `kiseki-printer/src/model.rs`:
  one builder per kind from the publisher's look (`Statics` holds what the
  config fixes: names, `max_target`, axis and kinematics limits, the
  toolhead statics). `core.rs`: `Shared::refresh` builds the model, then
  the document from it, then the deltas (`push_objects`).
* **The three readings** (section 3.4). `Machine::toolhead_limits` and
  `Machine::shapers` read fields of the machine's inner state, the same
  lock `try_status` takes. `Status` gained `limits` and `shapers`, filled
  inside `status_of` under that one lock: no extra lock, nothing added to
  the intake path or in front of an emergency stop. The live G-code offset
  was already read by the publisher (`GcodeOffset::get`, its own short
  lock). The cost of the pass is not measured (hwtest 307).
* **The config name check** (section 3.1). `kiseki-config` refused `.`,
  `:` and `@` in names (through `kiseki_kdl::name_arg`) but not `"` or
  control characters. `name_arg` now refuses those too; it is shared by
  printer configs and board files, so a board name follows the same rule.
* **Which objects.** Every kind of section 3.3 except `ext.<name>` (no
  extensions yet). `probes.<name>` exists for each bed probe of the
  config (`docs/proposals/capabilities-proposal.md` section 4.1; the
  switch probe, which has no config name, is `probes.z`).
  `calibration.eddy` exists when the config has an eddy probe. **`sim` always exists**, every field `null`
  without `--sim`: a set that changed with the session would change the
  generation on every bring-up, which section 3.1 rules out.
* **Nullability.** Values that come from the machine are `null` while no
  machine is up (and before its first look): `machine.state`, heater
  `target`/`duty`, `fans.*.duty`, `motion.*`, `shaper.*.type`, ... The
  document view takes "no machine" from `machine.state == null`.
* **Classes that differ from section 3.3.** `machine.age_s` and
  `mesh.age_s` are `diagnostic`, not `live`: they change on every pass and
  would otherwise send a delta every 250 ms (the `state` topic ignores
  `machine_age_s` the same way). `machine.clock_samples` (the
  document's `diagnostics.clock_samples`) is a `machine` field.
  `toolhead.id` is `static` (one `ToolheadObj` struct is shared by the
  view and the collection, and the id is fixed for a generation), where
  section 3.3 called the view's `id` live; a `static` field still counts
  as non-diagnostic, and the active-toolhead switch sends the whole view
  (`id` included), so nothing is lost.
* **Units.** Every field and member has `x-unit` (`none` included);
  `mixed` is allowed only on a structured value whose members carry their
  own (checked by a test). Members of an array's items are not listed in
  the schema (an array is replaced whole).
* **Rates.** Deltas go out on the publisher's pass, at most one per
  `max(0.25 s, min_interval_s)` (`min_interval_s` 0 to 86400), at once on
  a new generation or a change of `daemon.summary`, `machine.state` or
  `job.state`, and a refresh made to answer a command forces the delta of
  **the connection being answered** (`refresh(wait, client)`: the command
  thread after its operation, the intake after a halt or `queue.clear`),
  so that answer's delta is queued before the answer that follows it.
  Other subscribers keep their interval: a script streaming one client's
  commands no longer feeds every subscriber. Urgent changes (a new
  generation, `daemon.summary`, `machine.state`, `job.state`) still go to
  everyone at once.
* **`seq` on responses** is the sequence number of the last model stored
  (written atomically with it in `store_model`: an answer built from a
  newer model can never read an older `seq`, and one connection's `seq`
  never goes backwards); the answer to `objects.subscribe` carries its
  snapshot's. A response made outside the core (the server's "too many
  connections") has none.
* **Answers from the intake.** `estop` and `queue.clear` refresh before
  answering, so their answer never precedes the `daemon.estop_latched` or
  `daemon.queue_pending` delta (the latch and the queue are daemon-sourced,
  so `queue.clear` needs no machine look and nothing waits on the machine
  lock; an `estop` with no machine has no lock to wait for, and after a
  halt the abort flag has released it). Before its halt an `estop` cancels
  the queued commands, and the answer to each cancelled command takes the
  clients lock; so does the eddy session's event when a calibration
  session is open. A publisher pass holds that lock while it hands out
  deltas, so the halt can wait for one pass. The wait is bounded: a pass is
  the model's size times at most 64 connections (about 0.5 ms for 60
  connections selecting `*` on a desktop, measured in the OM1 review), far
  inside the one-second reaction rule. Job pause/resume/cancel answer
  "the request is taken" on the intake before the runner acts; the
  `job.state` delta follows the runner's next look (up to its interval
  later), which is the state the request actually caused, so an answer
  ahead of that async change is not an ordering violation.
* **The outbox** (`server.rs`) merges a new delta into the last queued one
  unless a response was queued after it (so a delta never overtakes an
  answer, and never folds into a snapshot that an `objects.subscribe`
  answer has replaced). The in-process `LocalClient` does not merge.
* **`subscribe {topics: ["objects"]}`** is refused (`bad-request`): the
  topic is started by `objects.subscribe`.
* **The toolhead view with nothing selected** (all fields `null`) is in
  the builder but cannot happen yet; the switch of the active toolhead is
  tested on a synthetic two-toolhead config in `model.rs`.
* **`files`** is listed when the files thread starts, after every
  `files.list` and `files.delete`, and after an upload.
  `daemon.started_wall` is set by the `ks-printer` binary
  (`DaemonOptions::started_wall`), `null` in tests.
* **Not in OM1** (beans): the `console` topic's replay of its last 200
  entries (section 4.5) and the publisher pass measurement. The old
  document assembly was kept as a test-only oracle
  (`Shared::doc_direct`, feature `test-hooks`): every refresh compared the
  view with it from the same inputs. It was removed after OM2 (ksk-25ga).
* **Tests.** `kiseki-api`: schema per kind with unit and class, schema
  paths equal to each struct's fields, the weak macro rule (every name the
  closed resolver accepts is a model path of the same type; replaced by
  the full test in OM1b), delta and
  merge functions, the fixture with every kind and its schema.
  `kiseki-printer/tests/integration/objects.rs` (virtual time, simulator): snapshot
  plus deltas equals `objects.get "*"` through homing, moves, limits, the
  offset, a fan, an emergency stop and a recover, with the document view
  equal to the oracle; the answer never before its delta (`M104`,
  `machine.home`, `estop`); diagnostics alone send nothing for 10 s; a
  reload renaming a fan is a new generation with `added`/`removed`, one
  changing a speed is not; selection refusals, replace, unsubscribe and
  `min_interval_s`; the toolhead view while faulted and released; the
  same seed gives the same deltas. `server.rs`: the outbox merge. Web:
  per-kind TypeScript types against the fixture's instances, the schemas
  in `schema.test.ts`.

**As built: OM1b** (bean ksk-sfui). Macros resolve their `printer.`
names through the model's schema, and every field of every object is
readable. Where it differs from section 7.4, and why:

* **Resolution** (`kiseki-config/src/macros/mod.rs`, `resolve_state`).
  `kiseki-config` depends on `kiseki-api`. `object_ids(config)` gives the
  model's ids for a config, in the model's order (the rule test checks
  that they are the daemon's). A name is the longest id it starts with,
  then a path of that kind's schema (`kind_schema`). The schema's type
  gives the expression's: `number` and `integer` are numbers, `boolean` a
  bool, `string` (with or without an enum) a string. A structure or an
  array is a load error (a structure's error lists its members). An
  unknown object lists the objects; an unknown collection member lists the
  members; an unknown field lists the kind's readable leaves with a "did
  you mean". The old names of section 7.2 are consulted only when this
  fails, so `printer.toolhead.velocity` still names
  `printer.motion.velocity`. `config.axes.*` and `config.kinematics.*` are
  folded at load, as before; `toolhead.filament_diameter` and
  `.nozzle_diameter` are still refused at load for a config without an
  extruder. The derived homed names (`homed.all` and the `xy`/`xz`/`yz`
  pairs) and the short `printer.homed.<leaf>` forms of every homed leaf
  (`x`, `y`, `z`, the pairs, `all`) resolve before the schema lookup: they
  are conveniences for macros, not schema fields. `printer.homed.x` is
  therefore no longer an old name (K-711 fix round).
  `StateRef` is now `Field { id, kind, path }` or `Ext { name, key }`.
* **Reads at evaluation come from two places, as section 7.4 says, but
  split differently.** `kiseki-gcode` (`macros.rs`, `StateView::read`)
  reads the fields it read before OM1b from the machine and the
  interpreter, as before: the toolhead's `position` (macro-only),
  `live_position`, `homed` and diameters, `machine.state`, `job.state`
  (the runner's word), `gcode_offset`, heater `temp` and `target`, fan
  `duty`, sensor `temp`, `motion` and `shaper`. Every other field comes
  from an `ObjectSource` (`kiseki_gcode::macros::ObjectSource`, set on the
  interpreter and on the job's options), which `kiseki-printer` gives the
  console and every job (`core.rs`, `DaemonObjects`):
  * **machine-sourced** objects (`machine`, `motion`, `toolhead`,
    `toolheads.t<n>`, `shaper`, `mesh`, `heaters`, `fans`, `sensors`,
    `leds`, `devices`, `steppers`) are built by the publisher's builders
    (`model::live_object` calls the functions of `model.rs`) from a look
    taken at that moment, on the thread that runs the macro:
    `Machine::status` and `Machine::fans`, which take the same short
    machine lock every macro read takes. `machine.age_s` is 0 there.
  * the **daemon's own** objects `daemon` and `job` are read fresh at
    evaluation (below); the rest (`config` apart from its folded limits,
    `last_job`, `files`, `calibration.eddy`, `probes.*`, `sim`) are those
    of the last published model, at most one publisher pass old (the
    command thread refreshes it after every command).

  `daemon` and `job` are built on demand, not from the published model, so
  a job's first macro reads `printer.job.name` and `printer.daemon.summary`
  at its own moment (before any publisher pass has seen the job), and
  inside a console command `printer.daemon.queue_running` is the running
  command, consistently. Each lock is taken alone and released before the
  next, never nested and never while the machine lock is held: the
  machine's `state` (for the summary), then `live` (its job-status read is
  the same nesting the publisher's `daemon_part` already has), then the
  queue. Both reads build the `daemon` object with the publisher's own
  helper (`Shared::daemon_obj`), so a macro and the API cannot make a
  field differently. There is no cycle with the other lock orders: the
  publisher nests `build` -> `published` -> `live` and a macro read holds
  none of those while taking another; the intake, the job runner and the
  emergency stop take `live`, the queue and the eddy lock each alone (an
  estop latches under `live` before anything that can wait); and no daemon
  lock is held across `run_line`. Two nestings of the machine lock and
  `live` predate OM1b and this read adds to neither: the recover gate
  (`Shared::recover_allowed`, taking `live`) runs under the machine lock
  inside `Machine::recover` (machine -> `live`), and the replies of
  `session.reconnect` and `config.reload` read `m.state()` while holding
  `live` (`live` -> machine). They cannot meet: reconnect and reload end
  the session first, so no job thread can be in an `M999` on that machine.
  A later change must not rely on there being no order at all between the
  machine lock and `live`. So nothing is added in front of the emergency stop,
  and a read takes the machine lock exactly as every machine read of a
  macro (`homed`, `temperatures`, `position`) already did: a macro read
  blocks behind homing, the enable settle or a recover, never behind a
  daemon lock held by another thread.
* **Without the daemon** (the G-code layer alone: `ks-device`, the
  library's tests) there is no source. The fields of the first list read
  as before; every other name is a run-time error ("read through the
  daemon's object model, which this program does not run").
  `ks-printer run`, `exec` and `check` run the daemon's core in the
  same process, so they have the source; `check` runs no macro.
* **`printer.ext.<name>.<key>`** is accepted at load with the type
  **string**: no type can be known before the extension registers, and the
  expression language has no dynamic type. At evaluation a number reads
  as its text and a bool as `true`/`false`; an unknown extension or key,
  `null`, or a structure is an error. With no extensions built, every read
  is the error "no extension `<name>` is running". Enforcing a declared
  extension schema's type (section 7.6) is left to OM3.
  Since plugins slice P1a a plugin whose manifest declares an `object`
  types its fields at load (an undeclared field is a load error) and the
  read enforces that type (`docs/proposals/plugin-interface-proposal.md` "As
  built: P1a").
* **`toolheads.t<n>` for a tool number no toolhead has** (other than
  `t0`, which always exists) is a load error.
* **`Status.position` is live.** The publisher's look had been filling
  `Status.position` (and so `toolhead.live_position` and the state
  document's `machine.position`) with the whole-microstep position a run
  started from, so during a move those fields stayed frozen while
  `machine.motor_position` followed. `Status.position` now carries the live
  logical toolhead (the bed mesh in force removed, `None` for an unhomed
  axis), the same value `Machine::position` gives a macro, so
  `toolhead.live_position` and the state document's `machine.position`
  follow a move too (a control page sees the toolhead move). This is a
  user-visible change (finding 1 of the OM1b review).
* **Values.** A JSON number becomes the shortest decimal that round-trips
  (as every machine value does); `null` is the run-time error "no value
  now".
* **Tests.** `kiseki-printer/tests/integration/macro_objects.rs` is the test of
  section 7.8, generated from the types. It runs on two printers: the
  Trident with its simulator extras, a neopixel chain and an X shaper, and
  the Ender fixture (for the eddy kinds). Each is homed and idle after one
  move. There is one macro per leaf of every object (212 leaves on the
  Trident), and each is run from the console and compared with
  `objects.get` of that leaf right after. The test checks:
  * the values are equal, or both sides have no value;
  * enum words are in the schema's list;
  * `macro-only` leaves have a value in the macro and are `null` in the
    API;
  * `toolhead` equals `toolheads.t0`;
  * `objects.list` equals `object_ids`;
  * the two printers between them have every kind.

  `diagnostic` numbers are compared by type only (clock and link figures
  move between the two reads). The "sampling moment" leaves, where a
  macro reads a fresher value than the API's last look holds, are
  checked by value: `job.elapsed_s`, `job.paused_s` and `job.remaining_s`
  must both be non-negative numbers no further apart than the virtual
  time between the two reads plus 0.5 s (one publisher period and a
  margin), or both have no value; `daemon.queue_running` must be no value
  or one of the daemon's method names on each side. The rule also runs beyond idle: `job.*` and
  `daemon.*` during a paused job, `last_job.*` after a finished job, the
  fault leaves after an `estop` (through the API: `gcode.run` is refused
  while faulted), `machine.mesh_correction.*` with a mesh in force, and
  `toolhead.live_position` mid-move (against `machine.motor_position`).
  The other tests:
  * `kiseki-config/tests/macros.rs`: every leaf of every object of the
    fixture loads with the schema's type, and the load errors above;
  * `kiseki-gcode/tests/integration/macros.rs`: reads without a source and with one,
    and `ext`;
  * `kiseki-api/tests/fixture.rs`: selecting every path of every kind at
    once is accepted and normalised (the bound of section 4.1).

  The weak OM1 test is removed. The `kiseki-api` test that singleton and
  collection words are disjoint stays.

**As built: OM2** (bean ksk-zj0g). The web pages and `ks` read
objects; no client in `web/` or `ks` uses the `state` topic. Where
it differs from the design above, and why:

* **Web store** (`web/src/lib/api/objects.ts`, `ObjectStore`). A part of
  a page declares a want (`{id | "collection.*": null | [field path]}`);
  the store merges every want of the connection into its one selection
  (field lists joined, every field wins), subscribes again only when the
  merged selection changes, and drops every want's unsubscribe into
  `objects.unsubscribe` when nothing is left. The `objects` method has no
  per-collection wildcard (only `*`), so the store calls `objects.list`
  first and expands `heaters.*` itself; ids a want names that the list
  lacks (`calibration.eddy` without an eddy probe) are left out rather
  than refused. The list also gives the daemon's order: the wire's
  `objects` maps are sorted by id, so the order of heaters and fans on the
  page comes from the list, as the state document's arrays did.
  Deltas that arrive while a subscribe is in flight are dropped (its
  answer replaces them), a delta not newer than the snapshot is ignored,
  `added` ids take their full values, a new `generation` lists and
  subscribes again (a `collection.*` want may name other ids now), and a
  reconnect subscribes again (values stay on show until the new
  snapshot). A refused or failed list or subscribe is retried — list
  again, then subscribe — after a bounded backoff, with the error shown
  meanwhile; a `subscribe` answer whose `generation` differs from the one
  the list was taken at lists again (a reload between the two); and a want
  dropped while its subscribe is in flight still unsubscribes, so its
  deltas are never applied as bare partial objects. The look the pages
  read (`Objects`) is immutable, replaced on every change and marked
  whether it was a snapshot, for Svelte's `$state.raw`.
* **Pages.** The control page wants `daemon`, `config`, `machine`,
  `toolhead`, `heaters.*`, `fans.*`, `job`, `last_job` and
  `gcode_offset`, every field; the job plate reads the job through
  `jobStatus` (the `JobStatus` shape the page already used). The eddy
  calibration wants `daemon`, `machine`, `toolhead` and
  `calibration.eddy`. It no longer reads `state.get` after each request:
  the delta of the connection being answered is sent before the answer
  (section 4.4), so the step has changed by the time the answer arrives.
  Visible changes: the eddy page's "(… ago)" after the probe reading is
  counted on the page (from when the reading arrived to the last change
  the page saw, as the old value was "as of the last push"), because no
  object carries the daemon's clock; a reading that was already there when
  the page subscribed shows no age, on a reconnect too. The control and
  eddy pages mark the shown values when they are not current (a
  "values not live" chip next to the connection chip) and say why:
  reconnecting, re-subscribing, or the subscription refused. The emergency
  stop stays gated on the connection only.
* **`ks`.** `kiseki_api::objects::Mirror` is the Rust store
  (snapshot plus deltas, the daemon's order from `objects.list`,
  `Mirror::model`); `status`, `temps` (with `--verbose`), the eddy words
  and the console's connect line read `objects.get`, and print the state
  document built from the objects (`Model::state_doc`), so their output is
  unchanged (a test compares it with `state.get`'s). `offset` reads
  `gcode_offset`, `print`'s heater hold summary reads `job` and
  `last_job`. The TUI's panel follows `objects.subscribe "*"`; its log
  stamps take the daemon's time once from `state.get`'s `t_s` at connect
  (not the event log's last event, which can be hours old), advanced on the
  client's clock, and refreshed by each live event. The watcher is
  installed before any subscription, so replayed and live events during
  the object calls are not lost. An object that does not parse is an error
  (`Mirror::model` returns it), not a silent drop from `status`/`temps`.
* **`ks model list | get [SELECT]... | watch [--count N]
  [SELECT]...`** for scripts: `SELECT` is `ID` or `ID:FIELD,FIELD` (none:
  every object); `get` prints the answer as indented JSON, `watch` one
  line per message (the snapshot, then each delta) until interrupted or
  after `N` deltas. It is refused inside the console (it would not end).
  The word `objects` was taken by the job's labelled objects.
* **Not in OM2.** The `state` topic stayed for `ks-printer`'s
  one-shot `run` mode and the daemon's own tests; it is retired since
  (below), and the console replay is built with it.

**As built: the `state` topic retired** (beans ksk-ibis, ksk-25ga;
decision 6 (a)). No client in the repo subscribed to it any more:

* `ks-printer run` follows `objects.subscribe "*"` with a `Mirror`
  and takes the heaters of its progress line and the end-of-job fallback
  from the state document built from it (`Model::state_doc`); its output
  is unchanged. If the subscribe is refused (the in-process daemon never
  does), it says so once and reads `state.get` on every turn of its loop,
  at least every 100 ms, for the heaters and the end-of-job fallback.
* `Topic::State` and `Notification::State` are gone from `kiseki-api`:
  subscribing to `state` is refused `bad-request`, as an unknown topic
  is. `state.get` is unchanged (the publisher still keeps the document,
  a view of the model, and derives its events from it). The server's
  outbox no longer replaces a queued `state` document; it merges
  `objects` deltas as before.
* The test-only oracle (`Shared::doc_direct`, `DaemonHandle::doc_oracle`)
  is removed.
* The daemon's tests that subscribed to `state` follow objects instead
  (the fault seen as a `daemon.summary` delta, the eddy sweep's progress
  in `calibration.eddy`, two clients' views compared through a `Mirror`),
  or read `state.get`; `diagnostics.rs` keeps the fresh-diagnostics
  check on `state.get` (that diagnostics alone send no delta is
  `objects.rs`'s). The web fixture has no `state` notification; the
  TypeScript `Topic` and `Notification` types follow.
* **Console replay** (ksk-i1pg, the OM1 leftover of section 4.5): the
  daemon keeps the last 200 console entries (`CONSOLE_LOG`; `gcode.run`
  lines and `gcode.batch` summaries of every client), each bounded: the
  line to `CONSOLE_LINE_KEPT` bytes, the output to `CONSOLE_OUTPUT_KEPT`
  lines each cut to `CONSOLE_TEXT_KEPT`, the `error` text to
  `CONSOLE_TEXT_KEPT` (every cut marked `truncated`), and the whole log
  capped to `CONSOLE_LOG_BYTES` bytes counted at their serialised
  (`to_line`, JSON-escaped) width, so a replay never closes a new
  subscriber's outbox: worst case 262 144 bytes of entries + 200 framing
  bytes = 262 344, well under `MAX_BACKLOG` (1 MiB). It replays them, in
  `seq` order, to a new `console` subscriber, as `event` replays its 500.
  The event log is bounded the same way (ksk-m1vw): a message is cut to
  `EVENT_TEXT_KEPT` (4 KiB, live and kept, ending `(truncated)`) and the
  kept log to `EVENT_LOG_BYTES` (256 KiB serialised), so one `subscribe`
  to both topics replays about 512 KiB at most.
  The live `console` notification is bounded too: its entry is cut to
  `CONSOLE_LIVE_BYTES` (64 KiB serialised) and marked `truncated`, so one
  client-sized line cannot close every console subscriber; the caller's
  own response stays whole. The web console shows `(truncated)` on a
  marked entry. As with events, an entry made while the subscribe is
  answered can arrive twice (replayed and live), and a live entry can
  arrive before the replay that also carries it; `seq` tells entries
  apart, and the control page drops a duplicate and orders its rows by
  `seq` (a local refusal row is placed just after the highest `seq` seen,
  not pinned to the bottom). Tests: `daemon.rs`
  `a_console_subscriber_gets_the_last_200_entries`,
  `a_large_console_log_replays_bounded`,
  `a_replay_of_escaped_lines_is_bounded`,
  `a_huge_live_console_line_is_bounded_not_the_caller`; `view.test.ts`.
* **Tests.** `web`: the store (snapshot then deltas, null leaves, a
  structured field to null and back, the full active-toolhead delta,
  added and removed ids with a new generation and the re-subscribe,
  merged wants, unsubscribe, reconnect, a superseded answer, a refusal),
  and the control and eddy page tests on objects. `kiseki-api`: the mirror
  rebuilds the fixture's model from snapshot and deltas, in order.
  `ks` (virtual time, simulated daemon): `status`/`temps` equal
  the state document's text, `model list/get/watch` and its argument
  errors, and the existing TUI tests (job, estop latch) now through
  objects.

## 10. Testing, costs, slices

**Tests (virtual time, `kiseki-printer/tests`, through `LocalClient`):**

* **consistency:** at 40 instants of a heated print with homing, a
  fault and a recover, the subscription's snapshot with every delta
  applied equals `objects.get "*"` of the same look. The model's view
  of `StateDoc` equals the document the old code built; the old code is
  kept as a test oracle for one slice.
* **ordering:** for `gcode.run M104`, `machine.home` and `estop`, the
  delta carrying the change arrives before the response, and the
  response's `seq` is at least the delta's.
* **diagnostics:** idle for 10 s, no delta is sent for diagnostic fields
  alone, while `objects.get` shows them growing.
* **generation:** a config reload that renames a fan gives `removed` and
  `added`; one that changes only a speed keeps the ids and the
  generation.
* **selection:** an unknown id or path is refused; `"*"` picks up added
  objects; `min_interval_s` thins; a slow client's deltas merge and its
  outbox stays bounded.
* **toolheads:** `toolhead.id` is `"toolheads.t0"`, and
  `toolheads.t0.active` is true also while faulted and released. The
  synthetic two-toolhead switch is in section 7.8.
* **macro rule:** section 7.8.
* **determinism:** the same seed gives the same sequence of deltas.

Other tests:

* `kiseki-api`: round trips, and the fixture with every kind and its
  schema.
* `web/`: a vitest unit test of the delta store (snapshot plus deltas
  gives the expected values, including a full active-toolhead delta),
  and `npm run check` on the per-kind types.

**Costs (unmeasured unless stated):** host only; nothing on the
devices.

* Per publisher pass: building the model (about the allocations of
  today's document; `toolhead` is a copy of one small object) plus a
  leaf-by-leaf compare for each subscribed connection. Estimated at tens
  of microseconds on a Pi 5 with a handful of clients. To be measured by
  an hwtest bean with OM1 (publisher pass time with 4 subscribers
  during a print).
* RAM: the last-sent values per connection, a few KB each, at most 64
  connections.
* Wire: a heater-only change is about 100 bytes instead of the whole
  document (several KB) every 250 ms.
* Build: `schemars` adds compile time; not measured.

**Slices** (each lands on its own; the order of all of slice 4 is in
the front-door proposal, section 9):

| slice | content | crates | size |
|---|---|---|---|
| **OM0** macro renames | the renames and value change of 7.2; load errors naming the new names; the shipped configs; user guide 09 | `kiseki-config` (80), `kiseki-gcode` (60), configs (about 40 lines), docs, tests (120) | about 300 |
| **OM1** model and reads | object types (axes as members, toolheads and the `toolhead` view, `motion`), one builder per kind, `Model` from the same look plus the three new readings, the document as a view, `objects.list/get/schema/subscribe/unsubscribe`, topic `objects` with leaf deltas and the full active-toolhead delta, the diagnostics rule per field, console replay, `seq` on responses, `started_wall`, static config fields and `max_target`, the config name check, the schema via `schemars` in the fixture, the weak rule test | `kiseki-api` (800), `kiseki-printer` core (700), `kiseki-machine` (look readings, 40), `kiseki-config` (30) | about 1600 with tests |
| **OM1b** macros through the model | the generic resolver over the schema, macro reads through the builders, `ObjectSource` from the daemon, `printer.ext.*` at run time, the rule test of 7.8 | `kiseki-config` (200), `kiseki-gcode` (200), `kiseki-printer` (100), tests (250) | about 750 |
| **OM2** clients move | a delta store in `web/src/lib/api`; the control and calibration pages on objects; per-kind TS types checked against the fixture; `ks` status and tui on objects | `web/` (600), `kiseki-cli` (200) | about 800 |
| **OM3** extensions publish | `ext.<name>` objects from `ext.state.set`, declared schemas; the Python `printer` object on `objects.subscribe` | with the extension host slices of extensions-proposal | own bean when that work starts |

Hardware: the multi-toolhead shape has nothing to test on hardware until
tool changing exists. The Trident's second toolhead would be its first
case (no bean now).

## 11. Decisions (DECIDED by the user, 2026-12-06)

Numbers 7 and 8 belong to the front door work (built).

1. **Reopen decision 3: build an object model now.** DECIDED (a):
   typed objects keyed by config name, built from the same look as
   today's document; the document becomes a view of the model;
   per-object subscriptions with field deltas.
2. **Object naming.** DECIDED (a): plural collections plus the config
   name (`heaters.bed`), singletons bare, extensions under `ext.<name>`.
   The macro language follows the rule of section 7.1 (DECIDED,
   2026-12-06): the same names wherever possible, the same data
   wherever the path is the same, exceptions only with a stated reason.
3. **Schema source and discovery.** DECIDED (a): JSON Schema derived
   from the Rust types (`schemars`), served by `objects.schema` and
   written into the fixture.
4. **One model for extensions and remote clients.** DECIDED (a): the
   same objects and ids; extensions publish `ext.<name>`; macros follow
   section 7.
5. **Stability while `api` is 0.** DECIDED (b): nothing is promised
   until a test version is tagged.
6. **The state document's future.** DECIDED (a): `state.get` stays as a
   snapshot built from the model; the `state` topic is retired once no
   client in the repo uses it.

One selection per connection is accepted as designed (user, 2026-12-06).
The model is shaped for more than one toolhead (user, 2026-12-06;
section 3.2): a toolhead collection, the active toolhead and toolhead 0
in the model and the macro language, and `active` on every toolhead.

OPEN:

* the modal G-code state (a later `gcode` object);
* publishing `toolhead.position` and `motion.last_move.cruise`;
* probe readings; a per-tool probe and a per-carriage shaper on
  multi-toolhead machines;
* whether `files` should rescan the directory on a timer.
