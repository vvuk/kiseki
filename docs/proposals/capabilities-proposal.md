# What a printer can do, in the API: proposal

Status: design decided 2026-12-19 (user: the two-part shape, a fixed
struct with reasons, every field of section 4, `probes.z`, the object
model only). Slice 1 (daemon and API) is built; slices 2 to 4 are not
(section 8).

Read `docs/proposals/api-object-model-proposal.md` first: this proposal
adds one kind, one collection and some fields to that model, and follows
its rules.

## 1. The problem

A front end has to decide what to offer. The object model tells it which
heaters, fans, sensors, LEDs, devices and steppers the config names, and
whether there is an eddy probe. It does not tell it:

* whether the printer can probe the bed, and with what;
* whether the config has `z-tilt` or `bed-mesh`;
* whether an accelerometer measures X, or Y;
* how each axis homes;
* what each heater heats.

So the web interface's Bed mesh panel and the touchscreen's Calibrate
page offer Z levelling and the resonance measurement on every printer,
and the daemon refuses the call after it is sent.

"Has a probe" is not a fact of the config. It is a rule: the machine
probes with whatever Z homes against (an eddy probe, a load cell or a
switch), and only when Z homes toward its minimum at an `xy-position`
(`Machine::bed_probe`). A front end must not repeat that rule.

## 2. The shape

Two parts.

* **Facts** about a configured thing are static fields of its object
  (section 4). A thing the config can have several of is a collection.
* **Capabilities** are the machine-wide procedures a valid config can
  lack. They are the fields of one new singleton, `capabilities`
  (section 3). Each says whether the procedure is available, and why
  not.

Both are functions of the loaded config alone. They are known before any
device is connected, they do not change during a session, and they
change only with a config reload.

A capability is not readiness. "Z is not homed", "the eddy probe is not
calibrated" and "the machine is faulted" stay where they are
(`toolhead.homed`, `calibration.eddy`, `machine.state`). A capability
says that this printer, as configured, can do the thing at all.

The state document (`state.get`, topic `state`) does not change: the new
data is in the object model only.

## 3. The `capabilities` object

Id `capabilities`, kind `capabilities`, a singleton. Every field has the
same type, class `static`, unit `none`:

```json
{ "available": false, "reason": "no `z-tilt` in the printer config (...)" }
```

* `available`: the config allows the procedure.
* `reason`: `null` when available; otherwise the text the daemon refuses
  the procedure with, for a front end to show beside a disabled control.

A field is `null` while the config does not load.

| field | the procedure | available when |
|---|---|---|
| `probe` | `probe.at`, and every procedure that probes | `Machine::bed_probe`'s config rule holds: Z homes toward min at an `xy-position` against an eddy probe, a load cell or a switch |
| `bed_mesh` | `BED_MESH_CALIBRATE` | the config has `bed-mesh`, and `probe` is available |
| `z_tilt` | `Z_TILT_ADJUST` | the config has `z-tilt`, and `probe` is available |
| `eddy_calibration` | `eddy.start`, `eddy.accept`, `eddy.abort` | the config has an eddy probe |
| `resonance_x` | `resonance.check` and `resonance.measure` on X | an accelerometer measures X (`resonance-test`) |
| `resonance_y` | the same on Y | an accelerometer measures Y |

The resonance measurement has one field per axis because the two differ
on a common machine: a bed slinger with an accelerometer on the toolhead
only measures X.

**The rule for a new field.** A capability is added when a front end
offers a machine-wide procedure that a valid config can lack, and no
single field elsewhere answers it. What is readable already stays where
it is: an extruder (`toolhead.extruder_steppers`), a part fan
(`toolhead.part_fan`), LEDs (the `leds` collection), macros
(`macros.list`). What every config can do (heater calibration, pressure
advance, excluding objects) gets no field. A procedure of an extension
is reported under `ext.<extension>` with the same two-member shape.

**Why fixed fields and not a list of words.** The model's rule is that
every field of a kind is always on the wire. A fixed struct gets a
schema entry with a doc line per capability and is covered by the
TypeScript fixture check. A client can tell a daemon too old to know a
capability (no such field) from a printer without it. A list of words
has no place for the reason.

**One source.** Each capability is computed by a function in
`kiseki-config` (`PrinterConfig::capabilities`), and the machine's
refusal of the procedure calls the same function for its config check.
The two cannot disagree, and the reason is the refusal's text.

**Macros.** Every object field is readable from a macro (section 7.4 of
the object model proposal), so a start macro can run `Z_TILT_ADJUST`
only when `capabilities.z_tilt.available`.

## 4. Facts on objects

All class `static`.

### 4.1 `probes.<name>`

Today the collection holds the eddy probe only. It becomes every bed
probe of the config:

| probe | id | listed when |
|---|---|---|
| eddy probe | `probes.<its name>` | the config has one |
| load cell | `probes.<its name>` | Z homes against it |
| switch | `probes.z` | Z homes against a switch and `capabilities.probe` is available |

A switch that Z homes against but that cannot probe (no `xy-position`,
or homing toward max) is a plain Z endstop: it has no `probes` object,
and `config.axes.z.homing` is `switch`. The switch probe has no name in
the config, so its id is fixed. A config in which an eddy probe or load
cell named `z` would collide with it cannot exist: only one thing is
the Z endstop.

| field | type | meaning |
|---|---|---|
| `kind` | `eddy`, `switch`, `load_cell` | which |
| `offset.x`, `offset.y` | mm | the probe minus the nozzle; 0 for a load cell |
| `z_endstop` | boolean | Z homes against it (false only for an eddy probe that is configured and not used for homing) |

### 4.2 `accelerometers.<name>` (new collection, kind `accelerometer`)

| field | type | meaning |
|---|---|---|
| `device` | object id | its device (`devices.toolhead`) |
| `chip` | `adxl345`, `lis2dw12` | the sensor |
| `axes` | array of `x`, `y` | the axes `resonance-test` measures with it; empty: none |

`accel.record` takes the name, so a front end needs the list.

### 4.3 Fields on existing kinds

| object | field | type | meaning |
|---|---|---|---|
| `config` | `axes.<x/y/z>.homing` | `switch`, `sensorless`, `eddy`, `load_cell`, `null` | what the axis homes against; `null`: the axis has no homing |
| `heaters.<name>` | `kind` | `bed`, `hotend`, `chamber`, `other` | the config's `kind` |
| `toolheads.t<n>` | `firmware_retraction` | boolean | its extruder has `retraction` (`G10`, `G11`) |
| `steppers.<name>` | `driver` | `tmc2209`, `tmc5160`, `null` | the driver Kiseki sets up over its register interface; `null`: none |

## 5. Compatibility

Everything is an addition: one kind, one collection, new fields, and the
`generation` rule unchanged. One enum grows: `probes.<name>.kind` gains
`switch` and `load_cell`, and a printer that had no `probes` object may
now have one. A client that took "a `probes` object exists" to mean "an
eddy probe exists" must read `kind`; the web interface and the
touchscreen are checked for this in slice 1.

## 6. Tests

* The schema and fixture tests of the object model cover the new kind
  and fields (unit and class on every field, the TypeScript types
  against the fixture).
* A consistency test runs every config in `configs/printers/` and
  `configs/sim/` on the simulator. For each capability that is not
  available, it calls the procedure and expects a refusal carrying the
  capability's reason. For each that is available, the procedure is not
  refused for a reason of the config.
* Unit tests of `PrinterConfig::capabilities` cover each rule both ways,
  among them a Z switch without `xy-position`, an eddy probe that is not
  the Z endstop, and one accelerometer that measures X only.

## 7. Slices

1. **Daemon and API.** The `capabilities` kind, the `accelerometers`
   collection, the fields of section 4, the capability functions in
   `kiseki-config` with the machine's refusals calling them, the model
   builder, the fixture and the tests of section 6. The object table of
   the object model proposal gains the new rows.
2. **Web interface.** The Bed mesh panel hides or disables Level Z and
   the mesh measurement by their capabilities and shows the reason; the
   shaper panel does the same per axis; the temperature panel takes each
   heater's `kind`; the home controls follow `config.axes`.
3. **Touchscreen.** Calibrate lists only the pages whose capability is
   available.
4. **Terminal interface.** The same for its calibration tab.

Slices 2 to 4 depend on slice 1 only.

## 8. As built

Slice 1, as section 7 describes it, with these details:

* **The rules.** `kiseki_config::capabilities` has one function per
  capability (`probe`, `bed_mesh`, `z_tilt`, `eddy_calibration`,
  `resonance`), each `Result<_, String>` whose error is the refusal
  text, and `PrinterConfig::capabilities` gathers them. `probes` lists
  the bed probes, `homing_kind` gives `config.axes.<axis>.homing` and
  `accelerometer_axes` gives an accelerometer's `axes`. The reason texts
  are the refusal texts the machine already had.
* **`bed_mesh` and `z_tilt` without a probe** carry the probe's reason:
  that is what the procedure is refused with.
* **Refusal order.** The machine's config checks now come before its
  checks of the moment. Z tilt and the bed mesh are refused for a missing
  probe before "not homed"; the resonance measurement is refused for a
  missing accelerometer after the machine-state and axis checks and
  before "not homed".
* **A named accelerometer.** `resonance.check` and `resonance.measure`
  with `accel` measure with that sensor whatever `resonance-test` says;
  the capability covers the call without it.
* **`probes.z` cannot be taken.** Config load refuses the name `z` for
  any node but the axis (every named node shares one namespace), so an
  eddy probe or load cell cannot hide the switch probe's id.
* **No probe, no prefix.** The bed mesh and Z tilt refusal for a missing
  probe lost its `bed-mesh:` / `z-tilt:` prefix and comes before "not
  homed". Only a config built in code can reach it: config load refuses
  both without a usable probe.
* **Available is not "will run".** Some refusals depend on the config
  but sit outside the capabilities, such as the resonance sweep's
  frequency band, travel and stream limits, and the saved-data check of
  `eddy.start`. A front end reads `available` as "the config allows it".
* **A listed probe can still not probe.** An eddy probe is listed
  whenever it is configured, also when Z homing keeps it from probing
  (`capabilities.probe` is then unavailable). Gate probing on
  `capabilities.probe`, never on the listing.
* **Nullable facts.** `heaters.<name>.kind` and `steppers.<name>.driver`
  are `null` for a heater or stepper that the loaded config does not
  name. `firmware_retraction` is false without an extruder, and false in
  the `toolhead` view with no toolhead active.
* **Macros.** Every new leaf is a macro name, such as
  `printer.capabilities.z_tilt.available`. `accelerometers.<name>.axes`
  is an array and, like every array, not a macro value.
* **Methods.** The `accelerometer` kind lists `accel.record` (parameter
  `accel`); `capabilities` lists none.
* **Section 5 check.** The web interface, `ks-gui`, `ks-tui` and `ks`
  read the eddy probe from `calibration.eddy` (the state document's
  `eddy`), never from a `probes` object, so nothing there changed.
  `ks-moonraker` published its `probe` object for the first `probes`
  member; it now prefers the probe Z homes against.
