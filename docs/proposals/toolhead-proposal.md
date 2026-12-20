# Toolhead in the printer config (proposal)

Status: design decided (user, 2026-12-19); slices 1 and 2 built, slice
3 not. Issue K-1179, plan K-PLAN-33; slices K-1180, K-1182, K-1183.
Words: DECIDED (by the user, with the date), PROPOSED (this design's choice,
open to change), OPEN (not settled).

## 1. What this is

Today the extruder is spread over two places that do not belong
together. Its stepper is role `e` in `kinematics`, the node that
describes how the XYZ motion system is built. Its limits, pressure
advance, filament and nozzle, retraction and the name of its heater are
in a top-level singleton `extruder` node (`docs/config.md` "Extruder").
Three more facts about the print head come from names: M104/M109 address
the heater named `hotend` (else the first with `min-extrude-temp`),
M106 the fan named `part`, and a heater named `hotend` gets the hotend's
safety defaults (`crates/kiseki-machine/src/machine.rs` `tool_heater`,
`docs/config.md` "Heaters and fans").

This proposal adds a **toolhead** node. A toolhead is the assembly that
lays down filament: one extruder, the heater that melts its filament
(with that heater's temperature sensor), the part-cooling fan, and later
other components mounted on it. `kinematics` goes back to XYZ only.

| it is | it is not |
|---|---|
| a config node that assembles existing parts by name, and its loader | tool changing: `T<n>` with more than one tool, tool offsets, docks, IDEX carriages, standby temperatures (a later feature with its own proposal; section 5 only shows the config will not break again) |
| the model for N toolheads, checked at load | a machine that runs two toolheads: the first slices refuse a second one (section 5) |
| the end of the name heuristics for the hotend heater and the part fan | a change to heaters, fans or steppers as nodes: they stay top-level |
| one migration of every config, at once (DECIDED, section 7) | a compatibility period |
| no wire, `SCHEMA_HASH`, evaluator or firmware image change (section 6.4) | a device concept: a toolhead is not a toolhead board (section 3.4) |

## 2. The config shape

### 2.1 One toolhead: the Ender 3

Everything is on the SKR Mini E3; the part fan is `fan2`, which today is
not M106's default because it is not named `part`.

```kdl
stepper "extruder" motor="main:E" {
    rotation-distance 33.5
    microsteps 16
    run-current 0.65
    max-current 0.8
    invert-direction #true
}
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "epcos-b57560g104f"
    max-temp 275
    max-target 220
    control "bang-bang" { hysteresis 2; }
}
fan "fan0" output="main:FAN0" { heater "hotend"; on-above 50; }   // heat-break fan, bound as today
fan "fan2" output="main:FAN2"

toolhead "t0" {
    heater "hotend"             // the heater that melts this toolhead's filament
    part-fan "fan2"             // M106/M107's fan while this toolhead is active
    extruder {
        stepper "extruder"      // was `e "extruder"` in kinematics
        max-velocity 10
        max-accel 500
        max-extrude-only-velocity 10
        max-extrude-only-accel 500
        filament-diameter 1.75
        nozzle-diameter 0.4
        min-extrude-temp 170    // was on the heater
        // pressure-advance 0.04
        // retraction { length 0.8; speed 35; }
    }
}

kinematics "cartesian" {
    max-velocity 50
    max-accel 500
    x "stepper-x"
    y "stepper-y"
    z "stepper-z"               // no `e`: refused from now on
}
```

### 2.2 One toolhead on a CAN toolhead board: the Trident with its EBB36

```kdl
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="..."
}
stepper "extruder" motor="tool:E" {
    rotation-distance 4.232
    run-current 0.7
    max-current 1.0
    driver-mode "spreadcycle"
    invert-direction #true
}
heater "hotend" output="tool:HE0" sensor="tool:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 300
    max-target 285
    control "bang-bang" { hysteresis 2; }
}
fan "part" output="tool:FAN2"
fan "hotend-fan" output="tool:FAN1" { heater "hotend"; on-above 50; }

toolhead "t0" {
    heater "hotend"
    part-fan "part"
    extruder {
        stepper "extruder"
        max-velocity 30
        max-accel 5000
        max-extrude-only-velocity 120
        max-extrude-only-accel 5000
        min-extrude-temp 170
    }
}
```

The toolhead names no device. The EBB36 is the device `tool`; the
toolhead is what its parts assemble. The Z probe on the EBB36 stays the Z
axis' endstop, the accelerometer stays an `accelerometer` node: section
2.5.

### 2.3 Two toolheads (the model; refused until tool changing exists)

A tool changer with two tools, each on its own EBB36:

```kdl
device "tool0" board="btt-ebb36-v1.2" { link "can" interface="can0" id="t0-ebb"; }
device "tool1" board="btt-ebb36-v1.2" { link "can" interface="can0" id="t1-ebb"; }
stepper "e0" motor="tool0:E" { rotation-distance 4.232; run-current 0.7; }
stepper "e1" motor="tool1:E" { rotation-distance 4.232; run-current 0.7; }
heater "hotend0" output="tool0:HE0" sensor="tool0:TH0" { sensor-type "ntc-100k-3950"; max-temp 300; max-target 285; }
heater "hotend1" output="tool1:HE0" sensor="tool1:TH0" { sensor-type "ntc-100k-3950"; max-temp 300; max-target 285; }
fan "part0" output="tool0:FAN2"
fan "part1" output="tool1:FAN2"

toolhead "left" tool=0 {
    heater "hotend0"
    part-fan "part0"
    extruder { stepper "e0"; min-extrude-temp 170; }
}
toolhead "right" tool=1 {
    heater "hotend1"
    part-fan "part1"
    extruder { stepper "e1"; min-extrude-temp 200; }
}
```

Every reference, kind and stepper rule below is checked for both
toolheads; then the load refuses (DECIDED, user 2026-12-19, decision 3):

```
error: two toolheads (`left`, tool 0; `right`, tool 1): tool changing is
       not built, so a config may declare one toolhead
  --> printer.kdl:31:1
  help: keep the toolhead you print with; `remove toolhead "right"` in a
        layer above takes the other out
```

A heater named `hotend0` needs no `kind`: it is a toolhead's heater, so
it is a hotend (section 2.4).

### 2.4 The rules

**The node** (DECIDED, user 2026-12-19, decision 1). `toolhead "<name>" [tool=<n>] {
... }`, a named top-level node in the one namespace (`docs/config.md`
"One namespace per config"). `tool=` is the tool number G-code selects
(`T<n>`) and the API's id (`toolheads.t<n>`), 0 to 99. With one toolhead
it may be left out (0); with two or more every toolhead writes it, so
that the numbering never depends on include order. Each number once. The
example name `t0` is a convention, not a rule; a name of the form
`t<n>` whose `n` differs from `tool=` is refused (it would read as the
wrong tool). Names elsewhere in the shipped configs (`device "toolhead"`
on the Sovol boards, `accelerometer "toolhead"`) are why the examples
do not call it `toolhead`.

| toolhead child | | meaning |
|---|---|---|
| `heater "<heater>"` | required with an extruder | the heater that melts this toolhead's filament; its `sensor=` is the toolhead's temperature sensor. A heater belongs to at most one toolhead |
| `part-fan "<fan>"` | optional | the part-cooling fan: M106/M107 without `P` while this toolhead is active; a manual fan (not `heater`-linked, `with-motors` or `cool`); a fan belongs to at most one toolhead |
| `extruder { ... }` | optional, at most one | the extruder, below |

A toolhead with neither a heater nor an extruder is refused (it would be
a name with nothing behind it). A toolhead with a heater and no extruder
loads (E moves are then refused, as without an extruder today).

**The extruder block** (DECIDED, user 2026-12-19, decision 2). Unnamed, nested in the
toolhead. It takes every key of today's `extruder` node (`docs/config.md`
example: limits, `instantaneous-velocity`, pressure advance,
`filament-diameter`, `nozzle-diameter`, `max-extrude-cross-section`,
`allow-cold-extrusion`, `retraction {}`), plus:

| key | meaning |
|---|---|
| `stepper "<s>" ["<s>" ...] [group=#false]` | required: the stepper(s) that drive the filament. Two or more are a motor group under exactly the rules of a kinematics role (equal microsteps per mm, one device, motors 0 to 7; `group=#false` opts out), messages naming `toolhead "t0" extruder` instead of `kinematics role e` |
| `min-extrude-temp` | the cold-extrusion minimum (default 170 °C). The only place it is written (decision 5) |

Its `heater` key is gone: the heater is the toolhead's.

**Steppers.** Every stepper drives exactly one thing: one kinematics role
or one toolhead's extruder. The existing errors (unknown stepper with
did-you-mean, mapped twice, mapped nowhere) cover both places and name
both.

**Heater kind** (DECIDED, user 2026-12-19, decision 5). A heater named by a toolhead's
`heater` is of kind `hotend` unless it writes a kind; a written kind other
than `hotend` is refused. A heater of kind `hotend` that no toolhead
names loads with a warning ("hotend `x` belongs to no toolhead: M104
cannot reach it; set it by name"). The rule "a heater that is evidently a
hotend but has another name is refused" goes: the toolhead says it.

**Layering** (`docs/config.md` "Layering"). `toolhead` merges by name.
`extruder {}` and `retraction {}` are block children and merge
recursively; `heater`, `part-fan` and the extruder's `stepper` line are
leaf children, replaced whole (as a role line is today). `remove toolhead
"t1"`, `toolhead "t0" { remove part-fan }`, `toolhead "t0" { extruder {
pressure-advance 0.035 } }` in a machine file all work with no new merge
code: the toolhead joins `NAMED_TYPES`. A `depends-on` path reads
`depends-on toolhead "t0" extruder`.

### 2.5 Components: which belong now, which later

A component is referenced from the toolhead when something per tool has
to find it: a G-code default (M104, M106), the API relation, and later
a tool change. Until then it stays where it is.

| component | now | later |
|---|---|---|
| extruder | nested (`extruder {}`) | several filaments into one nozzle: OPEN (section 5) |
| hotend heater and its sensor | `heater` reference | standby temperature on a tool change |
| part-cooling fan | `part-fan` reference (DECIDED, decision 4) | |
| hotend (heat-break) fan | stays a heater-linked `fan` (its safety binding is the heater, not the toolhead); the API can derive it from the toolhead's heater | `hotend-fan` reference only if a client needs it |
| Z probe (switch, eddy, load cell) | stays the Z `endstop` | a per-tool probe on a tool changer: `probe` reference, OPEN as in the API proposal |
| accelerometer | stays a node; `resonance-test` names it | `accelerometer` reference for a per-tool resonance run |
| status LED (`led`, `neopixel`) | stays a node | `status-led` reference, driven by tool state |
| filament sensor | not built | `filament-sensor` reference |

Each later key is one reference child, added with the feature that uses
it; none changes the shape. Unknown children are refused today, so
nothing is reserved in the parser.

### 2.6 What happens to the old forms (DECIDED, user 2026-12-19)

Refused from the slice that introduces the toolhead, no compatibility
period, no dual parsing (section 7). The refusals carry the block to
write, built from the names the config uses (PROPOSED; cheap: the loader
has the role line, the `extruder` node and the heater names):

| old form | error | help |
|---|---|---|
| `e "extruder"` in `kinematics` | ``kinematics: role `e` is gone: the extruder belongs to a toolhead`` | ``write `toolhead "t0" { heater "hotend"; extruder { stepper "extruder" } }` and take `e` out of kinematics`` |
| top-level `extruder { ... }` | ```extruder` belongs inside a `toolhead` now`` | ``move this block into `toolhead "t0" { ... }`, add `stepper "extruder"` to it, and move its `heater` up to the toolhead`` |
| `heater` inside `extruder` | ``the extruder's heater is the toolhead's`` | ``write `heater "hotend"` in the toolhead`` |
| `min-extrude-temp` on a heater | ```min-extrude-temp` belongs to the extruder`` | ``write it in `toolhead "t0" { extruder { min-extrude-temp 170 } }` `` |

Each points at the line it refuses; all of them are reported in one run.
A converter (`ks-printer check --migrate`) is not proposed: three owner
printers and the shipped configs are migrated by the slice itself.

## 3. Structure and data flow

### 3.1 `kiseki-config`

```rust
pub struct ToolheadConfig {
    pub name: String,
    pub tool: u8,
    pub heater: Option<String>,        // a key of `heaters`
    pub part_fan: Option<String>,      // a key of `fans`
    pub extruder: Option<ExtruderConfig>,
}
pub struct ExtruderConfig {
    pub steppers: Vec<usize>,          // indexes into `steppers`, was `stepper: usize`
    // max_velocity ... retraction: as today, `heater` removed
    pub min_extrude_temp: f64,
}
// PrinterConfig: `extruder: Option<ExtruderConfig>` becomes
pub toolheads: Vec<ToolheadConfig>,    // sorted by `tool`; at most one until tool changing
```

`StepperConfig.role` today is a `Role` with `E` meaning "the extruder".
Slice 1 keeps `Role::E` as an internal value set by a toolhead's
extruder and never written in `kinematics` (the kinematics matrix gives
it the zero row, as now), so the machine layer is untouched. Slice 2
replaces it with what the stepper drives (PROPOSED):

```rust
pub enum Drives { Axis(Role), Extruder { toolhead: usize } }
```

Motor groups (`motor_group.rs`) take their members from roles and from
extruders; `MotorGroupConfig` gets a label for messages instead of a
`Role`. The firmware view (`cargo fw`, `firmware_options.rs`) reads the
extruder's steppers for groups as it reads roles. The group string is in
board motor order, so every image's options and build hash stay as they
are (pinned, section 4).

### 3.2 Machine and G-code: E is the active toolhead's axis

| today | after |
|---|---|
| `Motor.e` = 1 for the `Role::E` stepper | 1 for the steppers of the **active toolhead's** extruder, 0 for every other stepper (with one toolhead: the same steppers) |
| `cfg.extruder` read in the queue, lookahead, shaping (pressure advance), cold-extrusion guard, retraction | the active toolhead's extruder; pressure advance is per toolhead (slice 2), so a later tool change swaps it instead of resetting it; retraction state stays in the G-code interpreter, for the active toolhead, and tool changing has to deal with it (OPEN, section 11) |
| `tool_heater()`: named `hotend`, else first with `min-extrude-temp` | the active toolhead's `heater` (slice 1) |
| M106/M107 default: fan named `part` | the active toolhead's `part-fan`; `M106 P<n>` unchanged (slice 1) |
| `M104 S.. T0` accepted, `T<n>` for n > 0 an error | `M104`/`M109 T<n>` address the heater of the toolhead with `tool=n`; an unknown tool is refused naming the tools that exist; `M140`/`M190` ignore `T` (slice 2) |
| `T0` an unknown command (stops a job by default) | `T0` selects tool 0, which is already active: accepted, no motion; `T<n>` refused "tool n is not configured" (slice 2; DECIDED, decision 6) |
| `SET_PRESSURE_ADVANCE`, `M900` | act on the active toolhead and report its name (slice 2); naming another toolhead (`TOOLHEAD=`) comes with tool changing (OPEN) |

The active toolhead in slices 1 to 3 is the one toolhead, fixed. G-code
E positions, `G92 E`, absolute/relative E, the telemetry's `extruder_mm`
and the monitor are about the active toolhead's E and do not change.

### 3.3 Names in the API and the clients

The API already has the shape (`docs/proposals/api-object-model-proposal.md`
section 3.2, `crates/kiseki-api/src/objects.rs` `ToolheadObj`): ids
`toolheads.t<n>` by tool number, the active view `toolhead`, a `name`
field reserved "until toolhead nodes exist", relations `heater` and
`part_fan`. This proposal fills it; it changes no id.

| consumer | change | slice |
|---|---|---|
| `toolheads.t<n>` | one per configured toolhead; `t0` stays on a printer without one (all fields `null`), as the API proposal requires | 3 |
| `ToolheadObj.name` | the config name; field class `reserved` becomes `static` | 3 |
| `ToolheadObj.heater`, `part_fan` | from the toolhead's references, not from names | 1 (`kiseki-printer` model fills them from `toolheads[0]`) |
| macros | `printer.toolheads.t0.name`; `filament_diameter`/`nozzle_diameter` refused without an extruder as today | 3 |
| `ks-moonraker` | already maps "the toolhead's heater" to `extruder`; tool `n` > 0 maps to `extruder<n>`, its heater to the same; `toolhead.extruder` names the active one | 3 |
| `ks-tui`, `ks-gui` | heater colour and role from the toolhead relation instead of the name list (`hotend`, `extruder`, `nozzle`, `tool`, `e<N>`) | 3 |
| web: setup builder and checklist | write and check the toolhead form (the checklist's "an extruder stepper (role e)" becomes "a toolhead with an extruder and a heater"); a guided form for `toolhead` | 1 (the setup page must not write a refused config) |
| web: Objects, Toolhead panel, temperature presets | label by toolhead name; the presets' "extruder" role (`presets.svelte.ts`, `status.ts`: guessed from heater names today) from the toolhead relation | 3 |
| telemetry, monitor, recordings | none: heaters stay keyed by heater name, E stays one channel | none |

### 3.4 A toolhead is not a toolhead board

A **device** is a microcontroller board on a link (`device "tool"
board="btt-ebb36-v1.2"`): it has a firmware image, a bring-up, a
host-loss watchdog. A **toolhead** is a functional assembly: its parts may
be on one device (EBB36), on the main board (Ender 3), or split (an
extruder motor on the main board, the heater on a toolhead board). The
toolhead has no `device=`; the devices it uses are derived from its parts
(for a later tool changer, "which device must be online for tool 1"). One
device can carry parts of two toolheads (an IDEX main board).

## 4. Behaviour on fault, stop, host loss and restart; testing

**Runtime.** Nothing new happens at run time in slices 1 to 3: the
machine's fault, stop, host-loss and restart behaviour is that of today,
for the same steppers and heaters. The cold-extrusion guard, the
heater-linked fan and the runaway rules key on the same heater; only the
way the config names it changes. With tool changing, the active tool
after a restart is not known to the host (a tool may be on the carriage
or docked): that proposal has to settle it (OPEN).

**Tests, all on the simulator in virtual time:**

| pin | where | slice |
|---|---|---|
| each old form refused with the exact text and help of section 2.6, every refusal reported in one run | `kiseki-config/tests/config.rs` | 1 |
| the toolhead's rules: references (did-you-mean), a heater or fan in two toolheads, a bound fan as `part-fan`, `tool=` rules, the `t<n>` name rule, empty toolhead, extruder without stepper, stepper in a role and an extruder | `config.rs` | 1 |
| two toolheads: every check runs on both, then the load refuses | `config.rs` | 1 |
| heater kind from the toolhead; the old "evidently a hotend" refusal gone | `config.rs`, `runaway_corners.rs` | 1 |
| layering: a machine file changes `pressure-advance` and removes `part-fan`; `depends-on toolhead "t0" extruder` | `config.rs`, `effective.rs` | 1 |
| an extruder motor group of two and `group=#false` | `motor_group` tests | 1 |
| every config under `configs/` loads; `--effective` round-trips (existing tests over the tree) | `config.rs`, `machines.rs`, `effective.rs` | 1 |
| every device of every repo config has the same build options and build hash as before the slice (recorded once by the builder against `main`, then pinned by the existing fwbuild tests) | `kiseki-fwbuild/tests` | 1 |
| schema equals parser | `schema_tests.rs` | 1 |
| prints and moves give the same step streams as before (the existing machine and G-code integration tests run unchanged apart from their configs) | `kiseki-machine`, `kiseki-gcode` | 1 |
| M106 without `P` drives the `part-fan`; M104 reaches the toolhead's heater whatever its name | `kiseki-gcode` integration | 1 |
| `T0` accepted in a job, `T1` refused with the message; `M104 T1` refused naming the tools | `kiseki-gcode` | 2 |
| `toolheads.t0.name`, relations; Moonraker `extruder` from the toolhead | `kiseki-api`, `kiseki-moonraker` tests, web tests | 3 |

## 5. Several toolheads: scope

| | config model | machine |
|---|---|---|
| slices 1 to 3 | N toolheads parsed and checked; more than one refused at load (decision 3) | one toolhead, tool 0, always active |
| tool changing (own proposal) | adds keys below | `T<n>` selects, swaps the E steppers, heaters to standby, offsets |

The keys a tool changer or IDEX would add, all children of `toolhead`,
none changing what slice 1 defines:

| key (OPEN, sketch only) | for |
|---|---|
| `offset x= y= z=` | the nozzle relative to tool 0 (the API's reserved `offset`) |
| `standby-temp` | the heater's target while the tool is not active |
| `change-in "<macro>"`, `change-out "<macro>"` | pick-up and dock moves, as macros |
| `carriage "<role>"` | IDEX: which kinematics carriage (a new role `x2` in `kinematics`) carries this toolhead |
| `probe`, `accelerometer`, `status-led` | section 2.5 |

**Several filaments into one nozzle** (OPEN). A filament changer in front
of one extruder is a separate unit the toolhead would reference
(`filament-unit "<name>"`): one toolhead, one extruder, several spools.
A mixing hotend (two extruders, one nozzle) would need a keyed
`extruder "<name>"`; it is rare and is not designed here. Two toolheads
naming one heater stays refused.

**Moonraker** names follow the tool number (`extruder`, `extruder1`):
the clients expect that, and the tool number is the stable key.

## 6. Costs

### 6.1 Device

None: no device crate, image or build option changes. Flash and RAM of
every image unchanged (build hashes pinned, section 4).

### 6.2 Host

A few hundred lines in `kiseki-config` (the node, its checks, the
refusals); CPU and memory at load negligible (one node). Unmeasured,
expected under 1 ms of a config load.

### 6.3 Wire and API

No wire change. The daemon API (`api` 0, no stability promise, user
2026-12-06) gains a static `name`; Moonraker gains `extruder<n>` only
when tool changing exists.

### 6.4 `SCHEMA_HASH`, evaluator

Untouched: the device sees motors and heaters by index, never roles or
toolheads. Confirmed from the code: `Role` exists only in `kiseki-config`
and the host crates; `kiseki-proto` and `kiseki-fw-core` do not name it.

### 6.5 Saved data and user files

Saved data holds eddy-probe and load-cell blocks (`saved_data.rs`
callers: `eddy_probe.rs`, `load_cell_probe.rs`), keyed by the probe and
cell names, which do not change. Nothing saved is keyed by the extruder
or a heater: the heater model fit is printed for the user to paste into
the heater's `control "model"`, and pressure advance set at run time is
not written back. Heater names do not change, so a pasted model and
anything a client keeps per heater name stay valid. The builder checks the
owner's git-ignored `configs/machines/*.saved-data.kdl` for `extruder`
before landing.

## 7. Migration (DECIDED, user 2026-12-19)

No old form is accepted, no compatibility period, no dual parsing. Every
config in `configs/printers/`, `configs/machines/`, `configs/sim/`, the
configs embedded in tests and the web setup's generated text move to the
toolhead form **in the same slice** that introduces it; from that slice
on the `e` role in `kinematics` and the top-level `extruder` node are
refused, with the errors of section 2.6.

The slice's commit carries:

```
breaking: the extruder moved into a toolhead node (kinematics `e` and top-level `extruder` are refused); write toolhead "t0" { heater "hotend"; extruder { stepper "<e stepper>"; <the old extruder keys> } } and move min-extrude-temp from the heater to the extruder
```

and, from decisions 4 and 5, one more line each:

```
breaking: M106/M107 without P drive the toolhead's part-fan, not the fan named `part`; write part-fan "<fan>" in the toolhead
breaking: M104/M109 address the toolhead's heater, not the heater named `hotend`; name it with heater "<heater>" in the toolhead
```

No reflash: firmware images are unchanged.

Where older text disagrees with this proposal (pointers added there,
text left until the slice changes it):

| document | says | this proposal |
|---|---|---|
| `docs/config.md` "Extruder", the example, "Motor groups" ("This holds for every role, `e` too"), "Pressure advance", "Firmware retraction", heater `min-extrude-temp`, the M104/M106 defaults | the `e` role and the `extruder` node | toolhead form; rewritten by slice 1 |
| `docs/decisions.md` `depends-on` entry | example path `depends-on extruder "e0" nozzle` | an illustration of the path syntax; with this proposal a real path reads `depends-on toolhead "t0" extruder`. The coordinator decides whether to update the example |
| `docs/proposals/motor-groups-proposal.md` section 3 | `e "extruder"` on the kinematics line | an extruder group is the extruder's `stepper` line; same rules (agrees on substance) |
| `docs/proposals/api-object-model-proposal.md` section 3.2 | "today's single `extruder` node is toolhead 0's"; `name` reserved until toolhead nodes exist | agrees; this fills `name` and the relations, ids unchanged |
| `docs/proposals/config-ui-proposal.md` section 6.3 | `extruder` in the Motion group; checklist "an extruder and its stepper (if `e` is set)" | a Toolhead group (`toolhead`); the checklist item becomes "a toolhead with an extruder and a heater" |
| `docs/load-cell.md`, `docs/eddy-probe.md` | probes as Z endstops | agrees: they stay machine-wide until a per-tool probe is designed |

## 8. Staged build plan

One branch per slice. Slice 1 is large because the user decided the
loader change and the migration land together.

| slice | what | crates and files | size (rough) | gate |
|---|---|---|---|---|
| 1 (K-1180) | `toolhead` node and rules (section 2.4), refusals (2.6), `PrinterConfig::toolheads`, `Role::E` set by the extruder, motor groups and firmware view over extruders, heater kind from the toolhead, M104/M106 defaults through toolhead 0, schema files; every config and embedded test config migrated; web setup builder, checklist and guided form; docs (`config.md`, user guide 03c example printer, 03f motion, 03g heaters, 12 macros, 11 supported G-code, `host-architecture.md` where it names the extruder node) | `kiseki-config`, `kiseki-machine` (accessors, `tool_heater`, M106 default), `kiseki-gcode` (messages), `kiseki-printer` (model relations), `kiseki-fwbuild` tests, `web/src/setup`, `configs/**` (about 20 files), docs | Rust +900 / -600 with tests, TS +200 / -120, configs +250 / -200 | host, fw-config, web |
| 2 (K-1182) | `Drives` replaces `Role::E`; per-toolhead pressure advance keyed by toolhead (retraction state stays in the interpreter, OPEN for tool changing); `T0` accepted, `T<n>` refused; `M104 T<n>` by toolhead; `SET_PRESSURE_ADVANCE` names the toolhead; user guide 11 | `kiseki-config`, `kiseki-machine`, `kiseki-gcode` | +400 / -300 | host |
| 3 (K-1183) | API `name` static and relations, macros, `toolheads.t<n>` per toolhead; Moonraker `extruder<n>` mapping; TUI/GUI heater role from the relation; web Objects and Toolhead panel labels | `kiseki-api`, `kiseki-printer`, `kiseki-moonraker`, `kiseki-tui`, `kiseki-gui`, `web/` | +300 / -200 | host, web |
| later | tool changing: own proposal | | | |

**Hardware tests.** The reshaping changes no image and, by the pins of
section 4, no motion. The owner's machine configs are load-checked by
`kiseki-config/tests/machines.rs`. One short hwtest after slice 1 on the
Ender 3 (`deadender`), since its M106 default changes from "no fan named
`part`" to `fan2` (PROPOSED): heat with M104/M109, M106 without `P` spins
the part fan, a 10 mm extrude feeds. None for slices 2 and 3.

## 9. Decisions

All DECIDED by the user on 2026-12-19, each as recommended. Migration
(section 7) was decided the same day.

| # | subject | decision | why |
|---|---|---|---|
| 1 | identity | named `toolhead "<name>" [tool=<n>]` in the one namespace; `tool=` defaults to 0 with one toolhead and is required on each with more | like every other named node; layering and `depends-on` need no new rule; the G-code number stays explicit |
| 2 | nesting | only the extruder is nested; heater, fans and steppers stay top-level and are referenced by name | the extruder's values mean nothing outside its toolhead; heaters and fans are already addressed by name elsewhere |
| 3 | two toolheads | every toolhead is fully checked, then a config with more than one is refused until tool changing exists | the machine would otherwise ignore declared hardware |
| 4 | components now | extruder, heater and `part-fan` | replaces the last name heuristic; the rest have no per-tool behaviour yet |
| 5 | defaults by name | dropped: `heater` written explicitly, a toolhead's heater is a hotend by that reference, `min-extrude-temp` only on the extruder (refused on a heater), M104 and M106 follow the toolhead | the hard break is the moment to drop them |
| 6 | `T0` | accepted before tool changing (selects the one tool, no motion); other tool numbers refused | slicers emit `T0` in start G-code |

Still OPEN (none blocks slices 1 to 3): several filaments into one nozzle
(section 5), a per-tool probe (2.5), naming another toolhead in
`SET_PRESSURE_ADVANCE` (3.2), the active tool after a restart, the
tool-changing keys (section 5) and retraction state across a tool change
(section 11), all for the tool-changing proposal.

## 10. As built: slice 1 (K-1180)

The config side is built as designed; `docs/config.md` "Toolhead" is its
reference. Where the build settled what the proposal left open:

* **Old forms** are refused in a pass over the parsed tree before the
  config is assembled, so every old form in a file is reported in one
  run, also by `ks-fw` (an old config builds no image). The help is a
  toolhead block from the config's names: the toolhead's name is the
  first declared toolhead, else `t0`; its `stepper` line the old `e`
  role (with its `group=#false`); its heater the old extruder's
  `heater`, else the heater named `hotend`, else the first heater with
  `min-extrude-temp`, else a placeholder; its `part-fan` the fan M106
  without `P` drove before (the manual fan named `part`, else the first
  manual fan; none when a declared toolhead names one). `ks-fw` checks
  the old forms but not the toolhead rules (two toolheads, an extruder
  without a heater); the daemon's load refuses those.
* **Extruder steppers** become role `e` inside `kiseki-config` (stepper
  mapping, motor groups, the firmware view); messages about them name
  `toolhead "<name>" extruder` instead of a role. `Role::E` stays until
  slice 2 replaces it.
* **`PrinterConfig::toolheads`** (sorted by tool) with the accessors
  `toolhead()`, `extruder()`, `tool_heater()` and `part_fan()` for
  toolhead 0. `HeaterConfig::min_extrude_temp` stays as a derived value:
  the toolhead extruder's minimum on the toolhead's heater, none on any
  other.
* **Heater kind**: a toolhead's heater without `kind` is `hotend`; a
  written other kind is refused, and so is one without `kind` whose name
  makes it the bed or the chamber (as the extruder's heater was before
  the toolhead): `kind "hotend"` written in it lets it be the hotend. A heater of kind `hotend` that no
  toolhead names loads with a warning. The old "evidently a hotend but
  named otherwise" refusal is gone with the name rules.
* **Part fan**: must be a manual fan. `M106`/`M107` without `P` and with
  no `part-fan` are refused (no fallback to the first manual fan), and
  a toolhead with an extruder but no `part-fan` loads with a warning. In
  the simulator the part fan cools only its toolhead's heater.
* **Two toolheads**: the error is placed on the second toolhead and
  names both with their tool numbers; it is reported with every other
  error of the run.
* **Unchanged**: firmware build options and build hashes of every
  config (`cargo fw plan` before and after), the motion goldens, the
  wire. The web setup builder has a Toolhead group, a guided toolhead
  component and the checklist item "a toolhead with an extruder and a
  heater"; its mock loader refuses the old forms.

## 11. As built: slice 2 (K-1182)

The machine and G-code side is built as designed;
`docs/host-architecture.md` "The active toolhead" and user guide 11
"Tools" are its reference. Where the build settled what the proposal left
open:

* **`Drives`** replaces `Role::E`: `StepperConfig::drives` is
  `Drives::Axis(role)` or `Drives::Extruder { toolhead }`, the index into
  the `toolheads` sorted by tool number; motor groups carry `drives`
  instead of a role. The stepper mapping and the motor groups are built
  with the declaration index; one renumbering after the sort
  (`sort_toolheads`) rewrites steppers, groups and opted-out groups
  together.
  The short name `e` stays where a role name is shown (`ks-printer
  check`'s stepper lines, the motor-group status), so no output changes.
  The kinematics rows take `Drives` (an extruder stepper: the zero row).
* **Active toolhead** in the machine (`toolhead.rs`): an index fixed at
  bring-up (the first toolhead, none without one). `Motor.e`, the
  cold-extrusion guard at queue and at commit, the advance limits, the
  junction's `instantaneous-velocity` and `M104` without `T` read it.
  `Machine::extrusion_minimum` answers for any toolhead's heater.
* **Per-toolhead state**: pressure advance and its smoothing window per
  toolhead (`ExtruderState`), written together with the setting in force.
  Retraction state (`G10`/`G11`) stays one flag in the G-code
  interpreter, the active toolhead's: a store for other toolheads would
  hold nothing until a tool change can park one. OPEN for tool changing:
  the flag and the Z hop would carry across a change, and a `G11` after
  `T1` would unretract the new extruder by the old one's length; refuse a
  tool change while retracted, or move the state into the per-toolhead
  store then.
* **`T<n>`**: parsed as a command (digits only: `T00` is `T0`; a sign,
  a fraction or another word is a parse error). The tool number is the
  toolhead's `tool=` (0 when left out), so a single toolhead with
  `tool=2` answers to `T2` and refuses `T0`. The active tool is accepted
  with no output and no motion; a number with no toolhead is refused
  "tool n is not configured (configured: T0 (toolhead `t0`); a
  toolhead's number is its `tool=`)", or "(the config has no toolhead)".
  It is a known command: no unknown-command policy skips it (`warn`
  neither), except a tool named in `ignore=`. A configured
  tool that is not active (impossible until tool changing) is refused
  "tool changing is not built". From the console during a print it is
  refused like the other commands outside the console allow-list.
* **`T` on heater commands**: `M104`/`M109 T<n>` set tool n's heater
  (also from the console during a print; an unknown tool answers
  `Failed`, as an `M106` whose fan does not exist does). `M140`/`M190`
  accept `T` and ignore it, as before (the bed has no tool, also with no
  toolhead). `M105 T` is accepted and ignored as before. `T` is digits
  only, once per line (a parse error otherwise).
* **Pressure advance report** (`SET_PRESSURE_ADVANCE`, `M900`, and
  `SET_INPUT_SHAPER`, which share it) adds "of toolhead `<name>`" after
  the advance when the active toolhead has an extruder.

