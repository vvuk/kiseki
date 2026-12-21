# Motor groups: coupled motors share one step schedule

Status: **design; slice 1 (K-810) reviewed and landed with K-810; slice 2
reviewed and landed with K-822; slice 3, built as 3a (config, K-840) and
3b (host, K-841), reviewed and landed with K-840 and K-841; slice 4, built
as 4a (option, K-857) and 4b (firmware, K-858), reviewed and landed with
K-857 and K-858 ("As built" at the end); slice 5 (hwtests 408 to 415, K-870
to K-877) is filed and pending.** Section 15
lists what the user decided (2026-12-14, three rounds; also in
`docs/decisions.md`, "Motor groups"). Every other design choice in this
document is **PROPOSED**; unresolved points are marked **OPEN** (section
14). Lific: K-809 (feature), plan
K-PLAN-25, slice 1 K-810 (section 12; "As built" at the end).

Motors that always receive identical steps (the three or four Z motors of
a gantry or bed; AWD pairs A+A', B+B') should cost one step schedule, not
N: one segment stream, one evaluation, one merger track. Today the
precise-ring limit counts motor slots (`h7_ring(motors, tracks = motor
slots, ports)`), which leaves bigfoot's Manta M8P V2.0 (X, Y and three Z)
at 3 steps per 100 us tick on precise-ring against a need of 6.8 (the
cost model after the hwtest 394 refit, K-803).

Read first: `docs/proposals/h7-precise-ring-proposal.md` (cost model, section 6),
`docs/host-architecture.md` ("Position convention", "Z tilt"),
`docs/triggered-stops.md`, `docs/config.md` ("Kinematics and steppers",
"Includes"), `docs/proposals/firmware-contexts-proposal.md` (who owns what on the
device).

**Naming.** "Stop group" (`GroupRef`, `Capabilities::groups`,
`kiseki-fw-core/src/groups.rs`) is taken. This document says **motor
group**; code names are `MotorGroup`, `kiseki/motor-group/...`, never bare
`group`. A **schedule** is what a step output plays from one stream: a
single motor, or a joined group. A **group image** is a firmware image
built with the `motor-groups` option (section 3); every other image is a
**plain image**.

## 1. What it is and is not

**Is:**

* A motor group is **every kinematics role with two or more steppers**:
  the role line is the declaration (`z "z1" "z2" "z3" "z4"` is a Z group of
  four), unless the role carries the opt-out attribute (DECIDED; its form
  `group=#false` PROPOSED, section 3). Its members must have equal
  microsteps per mm and sit on one device, else the config is refused, on
  every such role without the opt-out, whatever the step output (DECIDED,
  section 3).
* **Joined** (normal operation): the host sends **one segment stream per
  group** (DECIDED), addressed to its **leader**, the member with the
  lowest motor index (PROPOSED). The device evaluates it once; the step
  output plays it as one schedule whose words hold every member's STEP and
  DIR bits, a member inverted relative to the leader with its DIR swapped
  (PROPOSED).
* **Split** (Z tilt corrections, later QGL or per-motor homing): each
  member is a schedule of its own, today's behaviour. The host switches,
  only with every motor of the device idle; devices boot split and never
  switch on their own (DECIDED).
* **precise-ring only** (G0 and H7) carries groups in the first build
  (DECIDED; superseded 2026-12-20: burst on an STM32 carries them too,
  "As built: burst"; then every output, "As built: precise-dma,
  precise-pio and the RP2040's burst"). On precise-dma, precise-pio and
  an RP2040's burst a group **runs ungrouped**, as today, with no
  refusal; `check` says so (DECIDED; superseded, as above).
* **The limit follows the grouping** (DECIDED, finding 2): at every join
  or split the device returns the step limit of its new grouping, and the
  planner uses that value.
* **Only group images change** (DECIDED, finding 3; refined by the user
  2026-12-15): plain images keep today's merger and limits and compile
  the group code out; they answer the new `get` (no groups) and refuse
  `set`, so they are not byte-identical to the images before slice 2, and
  slice 4 checks them byte for byte against slice 2's (decision 10).

**Is not:**

* A segment format or evaluator change: `WireSegment`, the evaluator and
  the bit-exact rule are unchanged. The schema changes (an endpoint,
  error variants; no `Capabilities` field): new `SCHEMA_HASH` (DECIDED,
  decisions 2 and 12).
* Device-side detection of equal samples: rejected (PROPOSED, this
  document's choice: it would need bit-equal streams, which section 2
  shows the host does not produce, and costs a compare per sample).
* Groups spanning devices (a config error, DECIDED).
* Per-motor endstops, QGL or gantry squaring: none exists today (config:
  "one endstop per axis"); the split state is what they will use.
* A cost-model refit. Numbers are from `main`'s cost blocks after the H7
  ring refit to hwtest 394 (K-803); section 7 says which terms are fitted
  and which are estimates.

## 2. Today, in short

| where | what happens per Z motor today |
|---|---|
| `kiseki-machine` `trajectory.rs` | one `MotorGen` per motor fits f64 segments to that motor's ideal (`MotorMap::at` + its `offset_mm`) from its own `tail` |
| `kiseki-host` streamer, mirror | one stream, credit and bit-exact mirror per motor |
| `kiseki-fw-core` `motion.rs` | `motion_pass` evaluates every active motor, hands each sample to `StepOutput::step` / `step_timed` |
| precise-ring `Merger` (`fw/kiseki-fw-support/src/step_event_ring.rs`) | one `Track` per motor slot (inert slots too), each with its DIR level as planned (`pin`), its last step and earliest next step; each merged step passes over every track; `tracks` in `h7_ring` / `g0_ring` = `board::MOTOR_COUNT` |

Two Z motors with the same motion and an integer microstep offset do
**not** get bit-identical segments today: each fit starts from its own
absolute f64 position, so wire terms may differ in their last bits.
Identical steps therefore need one stream, not N equal-looking ones.

## 3. Groups in the config

**DECIDED:** a kinematics role with two or more steppers is a motor group;
no attribute is needed. A role may be left ungrouped by an opt-out
attribute. A grouped role whose members have unequal microsteps per mm,
or whose motors are on more than one device, is a config error.

**Opt-out, PROPOSED:** `group=#false` on the role line. `group=#true` on a
role of two or more is accepted (the default, redundant). Any `group=` on
a role of one is refused: "kinematics role `x`: `group=` on a role of one
stepper".

```kdl
kinematics "corexy" {
    a "belt-b"
    b "belt-a"
    z "z-front-left" "z-rear" "z-front-right"           // one Z group of three
    // z "z-front-left" "z-rear" "z-front-right" group=#false   // three independent Z motors
    e "extruder"
}
```

Why the role and an attribute on it, not a separate node: a group is
exactly the motors of one role (the linear map gives every motor of a role
the same coefficients, and no two roles move identically), so the members
exist (the role check resolves every name, with did-you-mean), belong to
one role, and are in at most one group (a stepper is mapped exactly once)
by construction.

**Validation** (`kiseki-config`, at load, with the file and line):

| check | error text (shape) |
|---|---|
| motors on more than one device | `kinematics role "z": its steppers form a motor group but are on devices "main" (z-front-left, z-rear) and "aux" (z-front-right): a motor group must be on one device; put them on one device, or add group=#false to run them as independent motors` |
| unequal microsteps per mm, compared exactly as the rational `full-steps-per-rotation x microsteps / rotation-distance` | `kinematics role "z": its steppers form a motor group but step differently: z-front-left 200 x 64 / 4 mm = 3200 per mm; z-rear 200 x 16 / 4 mm = 800 per mm; ... (make them equal, or add group=#false)` (every member with its three values) |
| a member's motor index above 7 | `kinematics role "z": motor group member "z4" is motor 9 of device "main"; motor groups hold motors 0 to 7 (add group=#false)` (the wire masks are `u8`, as `unavailable_motors`; the step outputs' `MAX_MOTORS` is 8) |
| a `motor-offset` plugin stage on a motor of a grouped role (DECIDED, finding 10; built with the plugin seam, P4) | `stage "phase": motor-offset on stepper "z-rear", a member of motor group "z" (printer.kdl:85): a joined group has one step stream, its members cannot take different offsets; add group=#false to the role to run its motors independently` |

Allowed in a group: different `invert-direction` (DIR swapped per member,
decision 4), different drivers, currents or chopper modes, different
microsteps with equal microsteps per mm.

**Scope of the errors, DECIDED (user, 2026-12-14):**

* they apply to every role of two or more steppers **without** the
  opt-out, **whatever the device's step output**: the role is a group by
  the config, and the output only decides whether the group is used. So a
  config that loads never stops loading when its step output changes;
* a role **with** `group=#false` is validated as today (unequal members
  and two devices allowed).

The `motor-offset` refusal follows the same scope (any output, any member
including the leader; PROPOSED): a stage on the leader alone would move the
whole group by the leader's offset.

The consequence: a config valid today with a multi-motor role spanning
two boards or with unequal members becomes an error until it adds
`group=#false` (the message says so).

**Configs valid today** (scanned: `configs/printers/`, `configs/machines/`,
`configs/sim/`, the KDL in `crates/*/tests`): every multi-motor role is on
one device with equal members, so no error breaks any of them.

| config or fixture | role | device | microsteps per mm |
|---|---|---|---|
| `configs/printers/trident-manta-ebb36.kdl` (and bigfoot) | z x3 | main | 3 200 each |
| `configs/sim/corexy-4z-ebb36.kdl` | z x4 | main | 400 each |
| `crates/kiseki-machine/tests/integration/octopus.rs` | z x3 | main | 400 each |
| `crates/kiseki-machine/tests/integration/motion.rs` `mixed_inversion_local_reference_is_exact` | z x2 (one inverted) | main | 400 each |
| `crates/kiseki-config/tests/config.rs` `include_replace_remove`, `stepper_role_mapping` | z x2 | main | 400 each |
| `crates/kiseki-config/tests/config.rs` `roles-twice` | y "stepper-y" "stepper-x" | main | an error today already (stepper mapped twice); stays that error |

**Build option and hash** (PROPOSED; built in slice 4 together with the
option's definition in `kiseki-board`). `firmware_options::derive` emits
`motor-groups "M3+M4+M5"` (board motor names, groups separated by `,`,
members by `+`, board order), with the role's line as its origin, **only
for a device whose `step-output` carries groups** (precise-ring today):

* a group on a burst, precise-dma or precise-interrupt device leaves that
  image's options and build hash as today;
* **no shipped config changes hash**: no shipped config has a
  precise-ring device (bigfoot's Manta and the Octopus fixture run burst;
  the Sovol Zero runs precise-dma and has no multi-motor role; the
  simulator configs build no image); `fw/test-configs/` holds no
  kinematics;
* bigfoot's Manta gets the option, and a new image, when its config moves
  it to precise-ring;
* `invert-direction` stays host-side: every join request carries the
  inversion mask from the config in force (section 5).

**`check` notes** (slice 4; hints, never errors; the limits from the same
functions the firmware build uses, rates in steps/s so outputs with
different ticks compare):

| case | note |
|---|---|
| a group on a device whose output does not carry groups | `note: kinematics role "z" (printer.kdl:85): motor group of 3 on device "main" is not used by step-output "burst" (3 independent schedules, 17 steps per 50 us tick = 340 000 steps/s per motor); on "precise-ring" it would be one schedule: 13 per 100 us tick = 130 000 steps/s joined, 30 000 split` |
| an opted-out role on a precise-ring device | `note: kinematics role "z" (printer.kdl:85): group=#false: 3 independent schedules on device "main", limit 3 per tick (30 000 steps/s); as a group: 13 (130 000)` |
| an opted-out role on another output | nothing |

**Layering.** The opt-out is part of the role's line inside `kinematics`.
Under the merge rule on `main` (K-805, landed): `kinematics` merges by
type, and `MERGE_RULES` keys no `kinematics` children, so a role line is a
leaf child identified by its node name and **replaced whole**. A layer
therefore restates the whole role line (`z "z1" "z2" "z3" group=#false`);
`z group=#false` alone is a role naming no stepper (an error). Nothing
needs `remove`. Pinned by `kiseki-config` `motor_groups`
`a_layer_restates_the_whole_role_line` (slice 3a).

**Shipped configs.** No change is needed for any of them: the Trident and
`corexy-4z-ebb36` roles become groups by inference, and both run outputs
without groups, so nothing changes in what runs.

## 4. Identical in steps (decision 4)

DECIDED: a join aligns the sub-microstep phase without a step; inverted
members are allowed. The arithmetic below is PROPOSED.

**Inverted** means "inverted **relative to the leader**": the member's
`invert-direction` differs from the leader's. The group's stream is in the
leader's device frame, so a group whose members all carry
`invert-direction` has no inverted member. The join's `invert` mask has
bit i set for such a member i.

**Phase.** A member steps on the leader's samples only if it has the same
sub-microstep phase. At join (every motor of the device idle), with leader
position `l` and member position `m` (raw Q.55 device positions, `floor`
in whole microsteps), the device computes an integer `K` per member:

| member | `K` at join | derived position while joined | at join |
|---|---|---|---|
| plain | `K = floor(m) - floor(l)` | `l + K` | `floor(l + K) = floor(m)`: no step |
| inverted | `K = floor(m) + floor(l)` | `K - floor(l) + 1/2` | `K - floor(l) = floor(m)`: no step |

The motor stands where it stood; only a fictional sub-step phase changes,
the same trick as the half-step alignment at `enable` (host-architecture.md,
"Position convention"). The inverted member is defined on whole microsteps
(`K - floor(l)`), not as `K - l`: `floor` is asymmetric, so `K - l` would
step the member one sample after the leader at an exact integer. At
**split** each member becomes an independent motor at its derived
position (inverted: mid-step `+ 1/2`, no step). The host performs the same
integer arithmetic on its mirror, so positions stay bit-exact.

**Host invariant** (replaces "the fold becomes `K`"). While joined:

* the group's stream is planned from the **leader's** motor only; member
  targets are never computed (no `Motor::target_for` per member);
* every member's raw position is the derived one above, on device and
  mirror alike;
* every member's `Motor::mm()` agrees with the leader's (up to f64
  rounding; nothing compares them for equality). Today's code keeps this
  without change: homing sets each motor's `offset_mm` from its own whole
  microstep at the trigger (`homing.rs`), `set_axis_here` per motor
  (`eddy_probe.rs`), and Z tilt folds each member's moved microsteps into
  its own `offset_mm` (`ztilt.rs` `apply_corrections`), so `offset_mm`
  stays per motor and is not "the leader's".

**Z tilt.** Its corrections already move whole microsteps (targets
`n + 1/2`, `docs/motion.md` "Planner") and run split (section 5), so the
fold into each member's `offset_mm` is today's code; the next join takes
the new `K` from the devices' raw positions. Rounding cost: **none new**;
the existing whole-microstep rounding is at most half a microstep:
bigfoot's Z (3 200 per mm) **0.16 um per motor**, against `z-tilt
tolerance 0.025` mm and `sample-tolerance 0.02` mm.

## 5. Splitting and joining (decisions 3 and 6)

DECIDED: the host switches explicitly, only with every motor of the device
idle; devices boot split; the host joins at `enable`; the device never
changes grouping on its own. The rest of this section is PROPOSED.

### The request

`kiseki/motor-group/set`: `MotorGroupSet { group: u8, joined: bool, invert:
u8 }` (`invert`: motor mask, relative to the leader; read only on a join)
-> `Result<MotorGroupState, MotorGroupError>` (section 6).

| case | device does |
|---|---|
| join a split group | computes `K` per member (section 4), rewrites the schedule table (section 7), returns the state with the new grouping's limit |
| join a joined group, same `invert` | nothing; returns the state (idempotent: `K` is **not** recomputed) |
| join a joined group, other `invert` | refused `Mismatch` (the host splits first) |
| join with `invert` naming the leader or a motor outside the group, or inverting one of two members on one DIR pin relative to the other | refused (`BadInvert` in slice 1's merger; the host sends each member's config `invert-direction` XOR the leader's) |
| split a joined group | derived positions become the members' own, table rewritten, returns the state and limit |
| split a split group | nothing; returns the state (idempotent) |
| any motor of the device busy (`busy`: active, staged, or segments queued) | refused `Busy` |
| any member of the group in a stop group (armed or not), except the leader on a join | refused `Busy` (a stop group may name only a joined group's leader) |
| the device faulted | refused `Faulted` |
| unknown group | refused `NoSuchGroup` |

A refusal changes nothing. On the device the request is handled with the
motion context idle; the exact handover from the link context to the
motion context is OPEN (section 14), narrowed by section 7: only the
schedule table and the tracks' DIR, last-step and allowed state change.

### When the host switches

**Invariant: a machine in `Ready` has every group joined**, except during
a Z tilt correction move (inside the round, below). So the print-time
queue, jogging, homing, probing and every measurement always run joined,
at the joined limit; nothing ever "runs at the split limit with a
warning".

| point | switch | on refusal or no reply |
|---|---|---|
| bring-up (`Connected`), before the positions are read, after the latched fault is cleared (`clear_fault` follows the clock sync; a set is refused `Faulted` while a fault is latched, and a locked-out device fails bring-up anyway) | **split** every group of every device (idempotent). Then positions are read per motor as today; homing is lost as today | bring-up fails with the device's answer, as any refusal there (a device still stopping after a host loss answers `Busy`; retry) |
| `enable` (`Configured` -> `Ready`), after the half-step alignment | **join** every group with the config's `invert` mask | `enable` fails, motors released, the machine stays `Configured` with the reason |
| `recover` back to `Ready` | **join** every split group | `recover` fails and the machine stays `Faulted` with the reason (as a device that does not answer) |
| Z tilt, around each correction move (devices idle) | **split** the Z group, the correction, **join** | below |
| `disable` (`Ready` -> `Configured`) | nothing (the next `enable` joins, idempotent) | - |

Splitting at bring-up means a restarted daemon never adopts a joined
state: whatever mask the device holds (for example after the user changed
`invert-direction` on one Z motor while the device kept running), the
device is split before anything else, and the next join carries the
config's mask (review finding 6).

**Z tilt round** (`apply_corrections`; probing passes, travel and the Z
re-home run joined):

| step | outcome | host does |
|---|---|---|
| split | confirmed | send the per-member correction streams |
| split | refused | the round fails **before any motion** ("nothing moved"); the group stays joined; the machine stays `Ready` (a `Faulted` answer goes the device-fault path as today) |
| split | no reply | read `kiseki/motor-group/get`; split: continue as confirmed; joined: fail as refused; no answer either: the link-loss path (machine faults) |
| join | confirmed | continue (Z re-home) |
| join | refused, or no reply and `get` shows split or fails | the machine **faults** ("motor group z on device main: join refused: ..."); the corrections stay applied and are reported, Z unhomed (as a fault after a correction today); `recover` re-joins |

Per-member streams go out only after a confirmed split. The device refuses
a non-leader's stream while joined (`EnqueueError::Grouped`), and refuses
the leader's stream unless every member is enabled (`MotorDisabled`).

### Member enable and disable

`MotorEnable` stays per member. A **joined member is busy whenever its
leader is**: fw-core's `busy(i)` for a joined member returns the leader's
`busy` (or its own); a disable is refused with `Busy`, as for a moving
motor. So no member's driver is released under a group stream. Enabling a
member never needs a refusal. As built (slice 2 fix round): the same rule
holds for every driver request (a register write and
`kiseki/driver/configured` are `MotorActive`), in the link core and, for
the release, again in the motion core.

### Which limit applies (DECIDED, finding 2; the mechanics PROPOSED)

* The device returns the step limit of its **current grouping** in every
  join and split reply and in `get`. A group image precomputes it at build
  time for every grouping it can have (a table indexed by the joined-group
  mask, at most 16 entries for four groups; section 7), so a join or split
  costs one lookup. The board's `Late` check (the per-sample limit,
  `Capabilities::max_steps_per_tick`'s rule) uses the current value.
* `Capabilities::max_steps_per_tick` keeps its meaning "the limit in force
  now": on a group image that is the **boot grouping** (every group
  split); on a plain image, today's value.
* `get` also returns the **all-joined** limit, the one prints use.
* The host holds the limit in force per device: from `Capabilities`, then
  from each join, split or `get` reply. Every reader of
  `caps.max_steps_per_tick` moves to one accessor for it (slice 3):
  `queue.rs` `start_run` (copied into the queue's device view),
  `homing.rs` `plan_triggered`, `measure.rs` `resonance_plan`,
  `guard.rs` `plan_guarded`, and in `machine.rs` `mixed_axis_caps`,
  `advance_limits_for`, `move_spec`, `limits`, `prepare`.
* **The config check** (`check_step_rates`, at bring-up, devices split)
  uses the **all-joined** limit for a device with groups: that is what
  `Ready` runs at. The split limit binds only the Z tilt correction
  moves, which the planner caps through `limits`.

Every transition happens with the device idle, so no queued segment was
planned under the other limit.

## 6. Wire (decision 2)

DECIDED: one segment stream per joined group; segments unchanged; new
`SCHEMA_HASH`; no `PROTOCOL_VERSION` bump (rule). The message shapes are
PROPOSED and keep every fixed-size message within `MIN_LINK_MESSAGE` (64
bytes, `kiseki-proto` test `max_messages_fit`, extended with both new
messages at their worst case).

* `MotorGroupSetEp` (`kiseki/motor-group/set`, section 5) and
  `MotorGroupGetEp` (`kiseki/motor-group/get`, no body).
* Both reply `MotorGroupState { groups: [u8; 4], joined: u8, invert: u8,
  limit: u8, limit_joined: u8 }`: member masks (leader = lowest bit; all
  zero on a plain image), joined-group mask, the inversion mask in force,
  the current grouping's limit, the all-joined limit. 8 bytes of body;
  every image of the new schema answers `get` (a plain image: no groups,
  both limits = `max_steps_per_tick`).
* **No `K` on the wire.** A host that needs a member's offset reads
  positions: `GetPosition` of a joined member answers its derived position
  (`l + K`, or `K - floor(l) + 1/2`), the leader's `moving` and
  `stream_ticks`, so `K = m - l` (plain) or `floor(m) + floor(l)`
  (inverted). The host never needs it in practice: it splits at bring-up
  (section 5) and computes `K` itself at each join. This removes the
  earlier OPEN "offsets encoding" (an i64 per member did not fit 64 bytes).
* `EnqueueError::Grouped`, `MotorError::Grouped`, `MotorGroupError {
  Busy, Faulted, NoSuchGroup, Mismatch }`.
* **`Capabilities` gains nothing** (DECIDED, decision 12, refining
  decision 2): the group masks, the current limit and the all-joined
  limit are all in the `get` reply, which the host reads at bring-up
  anyway. Measured in the review: `DeviceInfo` at its worst case is 63
  bytes; its last spare byte stays free (the group fields would have
  given 68).

## 7. precise-ring with groups (decision 7)

DECIDED: precise-ring only in the first build; live tracks only in group
images, plain images keep today's merger and limits (finding 3; byte for
byte against slice 2's images, decision 10). The structure below is
PROPOSED.

### Two mergers side by side

| | plain image | group image |
|---|---|---|
| merger type (`fw/kiseki-fw-support`) | `step_event_ring::Merger<M, W>`, **unchanged** (not one line) | new `GroupMerger<M, W>` (own module), beside it |
| tracks | one per motor slot | **live tracks**: one per schedule (leaders and ungrouped driven motors), in slot order |
| DIR per track | one port (`MotorBits`) | a DIR list per schedule (below) |
| limit | `h7_ring(driven, MOTOR_COUNT, ports)` / `g0_ring(driven, MOTOR_COUNT)` as today | `h7_ring(s, s, ports)` / `g0_ring(s, s)` per grouping, `s` = schedules (the floors of 3 and 4 tracks inside the functions stay) |
| `kiseki-sim` | `firmware_step_limit` and `timed.rs` `Backend::Ring` unchanged | a `Backend::GroupRing` and a group branch of `firmware_step_limit` (slice 2) |
| `fw/kiseki-fw-stm32` | `precise_ring.rs`, `build.rs` unchanged | `precise_ring.rs` selects `GroupMerger` and the limit table when `board::MOTOR_GROUPS` is not empty; `build.rs` asserts every table entry; the tick-in-RAM list and `fw/check-tick-code.sh` name `GroupMerger::tick_end` (slice 4) |

`h7_ring` and `g0_ring` keep their signatures and meaning: a plain image's
caller still passes slots, a group image's passes its schedules twice.
`GroupMerger` duplicates `Merger`'s merge loop (about 300 lines) rather
than changing it: any change to `Merger`'s source could change the code
of every precise-ring image. A **differential test** pins the copy: a
`GroupMerger` with every group split and a `Merger` of the same shape
push identical ring events for the same staged samples.

**Unifying** the two (one merger, live tracks everywhere) changes the
limits of plain images with inert slots (replica of `RingLimits::derive`:
an H7 with three motors on an 8-slot board 6 -> 14, four motors 4 -> 6 or
7, a G0 with three motors 6 -> 8): unmeasured raises. It waits for a
hwtest that measures the live-track merger's tick on the H750 and the
H723 at such a shape (section 12, hwtest 6) and a user decision; plan
step "later", no issue yet.

### The schedule table

Indexed by motor slot. Per entry: the STEP set word of each STEP port (OR
of the members' bits) and a DIR list, one `(port, forward word, backward
word)` per DIR port the members use, a member inverted relative to the
leader with its two words swapped. Split: every motor's entry holds its
own bits (today's values; the DIR list has one item). Joined: the
leader's entry holds every member's bits; the other members' entries are
empty and their tracks leave the live list. fw-core hands the leader's
sample to the output once, under the leader's index; there is **no
fan-out path**. A schedule's direction change pushes one DIR event per
item of its list, each due `dir_setup` before its first step; the player
writes them one after the other and writes the step no earlier than the
last DIR write plus the planned gap (`RingPlayer::target`: the previous
write plus `min(planned gap, min_period)`), so every member keeps its
`dir_setup` on the pins.

### Track state across join and split (review finding 1)

Each track keeps the DIR level it last planned (`pin`: 0 unknown, the next
entry writes DIR first), its last step (`last`) and its earliest next step
(`allowed`). A DIR event is pushed only when the entry's direction differs
from `pin`, so a track carried over unchanged would skip the DIR write for
a member whose pin stands at the other level (after a split correction
moved members in opposite directions): that member would step the wrong
way and both mirrors would count it as right. Rule, in the pure rewrite
functions of slice 1:

| transition | the schedule's track(s) |
|---|---|
| **join** | the leader's track: `pin = 0`, so the group's first entry writes **every** DIR port of its list; `last` and `allowed` = the latest of the members' (with their valid flags: valid if any member's is) |
| **split** | every member's track: `pin = 0`; `last`, `allowed` and flags copied from the group's track, so the first DIR change waits `high + dir_hold` after the last group step |
| precondition (both) | every affected track idle: nothing staged, `cur.left == 0`; otherwise the rewrite returns an error and changes nothing (the device refuses `Busy` earlier) |

This is the rule `Merger::clear` already applies after a lock-out (DIR
unknown afterwards). Its cost is one redundant DIR event per DIR port at
the first move after a transition. STEP and DIR events already in the
ring carry ready-made port words and play correctly across a transition;
the tracks are the only state handed over.

### Limits per grouping (decision of finding 2)

A group image holds `LIMITS: [u8; 1 << G]` (G groups, at most 4), entry
`j` = the limit with the groups of mask `j` joined, computed at build time
by the same const functions; `build.rs` asserts every entry is at least 1
(a grouping that cannot step does not build). The join/split reply returns
`LIMITS[joined]`; `Capabilities::max_steps_per_tick = LIMITS[0]`; `get`'s
`limit_joined = LIMITS[all]`. The event budget handed to the merger
depends on the player cost and the STEP ports only, so it is the same for
every grouping.

**Where a group saves cost** (`H7_RING_COST` on `main`, device ticks of 50
cycles). Per joined member it removes:

| term | value | status |
|---|---|---|
| `fill` per moving motor | 26 | fitted to hwtest 394 (H750, Sovol Zero) |
| evaluation (`other_per_motor`) | 6 | estimate (from the precise-dma fit, K-703) |
| merged steps: `step` + `step_track` x tracks per step | 1 + 1 x tracks | estimate split of a measured total (1.4 to 1.6 per merged step at three tracks) |
| its own STEP events below the event budget (it joins the leader's) | `event` 16 + 2 per STEP port (22 at three ports) | fitted (busy per STEP write 19.5 to 22.0); the per-port split is an estimate |
| its track in every pass | as `step_track` | estimate |

A schedule's own reversal (one DIR event) is inside the fitted constants,
as in plain images. A joined group's reversal pushes one DIR event per DIR
port of the group (bigfoot's Z: 2): as built (slice 4 fix round, user
decision 2026-12-15) the group limits count the extra ones, and the G0's
reset of every track, as ESTIMATES (`motor_group::group_extra`, "As built:
slice 4"); plain images' limits are unchanged.

At bigfoot's limit the whole-tick budget (700 device ticks) binds; with
five schedules at 4 steps the tick would cost 714 (other 50, fill 130,
merge 120, push 18, player 396), so 3; with three schedules the fill,
evaluation and merge terms shrink and the event budget (14) becomes the
bound; with the extra DIR event of a Z reversal (one port write in the
player, one push) the joined tick at 14 would cost 701, so 13. `push`
and `other` remain estimates; the fit was taken on the H750 and is
applied to the H723 (Manta, Octopus) unmeasured. Live tracks matter in a
group image: counted as eight slots, bigfoot joined would get 6, not 13.

**Limits** (replica of `RingLimits::derive` with `main`'s cost blocks;
steps per tick):

| machine (device, output) | motors, STEP ports | plain image (today) | group image, boot (all split) | other groupings | all joined | need |
|---|---|---|---|---|---|---|
| **bigfoot** (Manta M8P V2.0, H723), precise-ring 10 kHz | A, B, Z x3 = 5 on 8 slots; B, E, G = 3; Z's DIR on 2 ports | 3 | 3 (30 000 steps/s) | - | **13** (130 000 steps/s; 14 before the group costs) | belts 6.8 (300 mm/s diagonal, 160/mm); Z 4.8 (15 mm/s, 3 200/mm) |
| bigfoot, burst 20 kHz (its output today; group unused; `H7_SLOT_COST`, estimate) | 5, 3 | 17 per 50 us (340 000 steps/s) | - | - | - | 3.4 per 50 us |
| AWD CoreXY + 4 Z, Manta, precise-ring | 8, 5; DIR ports per group 1, 1, 3 | 1 | 1 | Z only 3; A or B + Z 7; A + B 2 | **11** | unknown machine |
| AWD CoreXY + 4 Z, Octopus H723, precise-ring | 8, 4; DIR ports per group 2, 2, 3 | 1 | 1 | Z only 3 (4 before the group costs); A or B + Z 7; A + B 2 | **12** | unknown machine |
| **Sovol Zero** main, precise-ring | 3, 3, no group | 14 | - (plain image) | - | - | 11.3 at 250 mm/s |
| a G0 with four motors, two grouped (`G0_RING_COST`, estimates; the SKR's X+Y, one DIR port) | 4, 1 | 5 | 5 | - | 8 | - |

* bigfoot on precise-ring joined: 13 per tick, about twice the belts'
  need.
  Without a group precise-ring cannot carry bigfoot at all (3 against
  6.8): groups are the condition for precise-ring on the Manta.
* Split: 3 per tick is below Z's 4.8 at its `max-velocity` of 15 mm/s;
  only Z tilt correction moves run split, capped by `step_cap` (-0.05)
  and `STEP_MARGIN` (0.995) at about 9.1 mm/s. A 2 mm correction (the
  `max-correction`) takes about 0.22 s instead of 0.13 s, accelerations
  aside.
* bigfoot on burst today already has 340 000 steps/s per motor, about 2.4
  times what precise-ring gives joined: groups make precise-ring usable on
  bigfoot, not faster than burst.

### The other outputs (later slices, not planned in detail)

Superseded by the user's decision of 2026-12-20 (groups in every
output): `docs/proposals/step-output-consolidation-proposal.md` section
4 designs groups for `burst`, `precise-dma` and `precise-pio` and
replaces the table below; `precise-interrupt` is removed.

A group runs ungrouped on them. What groups would give each, for the
record (not recomputed in the review: read from the cost models' doc
comments):

| output | one schedule per group would mean | limit gain |
|---|---|---|
| burst (G0) | one `StepBuffer` entry per schedule, OR'd word, DIR per DIR port | four motors with two grouped 12 -> 24; no owner's G0 printer has a multi-motor role |
| burst (H7) | as G0, per port words | **nil**: `H7_SLOT_COST.limit(ports)` counts STEP ports (bigfoot 17 per 50 us either way) |
| precise-interrupt (G0) | one interval track per schedule | four motors with two grouped 2 -> 3 |
| precise-dma (H7) | one render per schedule into each member's port ring | **nil** below eight motors: capped at 21 / 24 by the pulse and reversal rules |

## 8. Faults, stops, host loss, restart

| condition | behaviour |
|---|---|
| halt, host stop, a `StopMotion` fault | the group stream stops like any stream: every member on the same sample; already placed steps play out; member positions derived |
| triggered stop | a stop group names motors: naming a joined group's leader stops the group; naming a joined non-leader is refused at `GroupJoin` (`GroupError`; the host names leaders only); a join is refused while a non-leader member is in a stop group. Z homing (one endstop for all Z) and Z probing run joined |
| sensorless homing, DIAG on one member (AWD) | its DIAG stops the group: the motors stop together, as today's stop group over both |
| per-motor endstops (none today) | split first, one stop group per member, join after |
| a member's driver fault (TMC status, overtemperature) | device-wide fault as today: every motor stops; `Shutdown` releases every driver |
| disable of a joined member while its group moves | refused `Busy` (section 5) |
| lock-out (`discard_steps`) | the group's track drops its events once; the dropped count applies to every member; `pin = 0` afterwards (as `Merger::clear`) |
| split refused or unanswered (Z tilt) | the round fails before any motion; section 5 |
| join refused or unanswered | at `enable`: stays `Configured`; in Z tilt: machine faults, corrections reported, Z unhomed; at `recover`: stays `Faulted`. Never a `Ready` machine with a split group (section 5) |
| fault while split (Z tilt) | today's Z tilt fault path (corrections reported, Z unhomed); `recover` back to `Ready` joins |
| host loss | streams end as today; the grouping stays on the device |
| host restart, device running | bring-up splits every group before reading positions; `enable` joins with the config's mask (a changed `invert-direction` takes effect; nothing stale is adopted) |
| device reboot | split, positions 0, unhomed (as today's reboot) |

A grouped motor is never driven by a stream it was not meant to get: the
device refuses streams to joined members, refuses to switch with any
motor busy, and refuses to release a joined member's driver while the
group moves.

## 9. Testing on the simulator (virtual time)

Each safety rule has a named test in the slice that builds it (names
PROPOSED; the builder may adjust them, not drop them).

| slice | test | pins |
|---|---|---|
| 1 | `group_join_writes_every_dir_port_first` | finding 1: members moved in opposite directions while split, join, the first group step: on the played pins (merger and `RingPlayer` on a test `StepIo`) a DIR write on every DIR port of the list, each at least `dir_setup` before the step; every member's count and DIR exact |
| 1 | `group_split_reversal_waits_dir_hold` | finding 1: split right after a group step, an immediate reversal of one member: its DIR write `high + dir_hold` after the group's last step |
| 1 | `group_rewrite_refused_with_pending_steps` | the precondition |
| 1 | `group_merger_all_split_equals_merger` | finding 3: identical ring events to `Merger` (random streams, the shapes of section 7) |
| 1 | `group_inverted_member_dir_swapped` | STEP high/low, DIR setup/hold per member on two STEP and two DIR ports, one inverted member |
| 1 | `group_limits_per_grouping` | the table of section 7, every row and grouping |
| 2 | `joined_member_disable_refused_while_group_moves` | finding 5 |
| 2 | `motor_group_set_idempotent` | finding 7: a repeated join keeps `K`; join with another mask `Mismatch`; repeated split no-op |
| 2 | `motor_group_set_refusals` | busy, faulted, stop group member, unknown group; nothing changes |
| 2 | `join_aligns_phase_without_step`, `derived_positions_across_integers` | section 4, plain and inverted |
| 2 | `group_reply_carries_grouping_limit`, `late_against_current_limit` | finding 2 |
| 2 | `kiseki-proto` `max_messages_fit` with both messages | finding 4 |
| 2 | `kiseki-sim`: `SimStepOutput::PreciseRing` with groups, plain sims unchanged | finding 3 |
| 3 | `bring_up_splits_joined_device` and `restart_with_changed_inversion` | finding 6: a device left joined with one mask, a new host whose config inverts one member: bring-up splits, `enable` joins with the config's mask, the first Z move steps every member as the config says |
| 3 | `ztilt_split_refused_nothing_moved`, `ztilt_split_reply_lost_reads_state` | finding 7 (a dropped-reply hook in the simulated link if none exists) |
| 3 | `ztilt_join_refused_faults`, `recover_rejoins_split_group`, `ready_has_every_group_joined` | finding 9 |
| 3 | `step_rate_check_uses_joined_limit`, `ztilt_correction_capped_at_split_limit` | finding 8 |
| 3 | end to end: the Trident and `corexy-4z-ebb36` configs with their main device on precise-ring (H7) and a G0 sim config with a group: G28 and a print joined, every member on the same microstep at every sample, bit-exact; `Z_TILT_ADJUST` with a tilted bed; a fault mid-correction; the same configs on burst exactly as today; the Sovol Zero and Ender unchanged | |
| 3 | `kiseki-config`: both errors and the index error (texts pinned), the opt-out and `group=` on a role of one, the scope (any output) | |
| 4 | option derived only on precise-ring devices, build hash unchanged for every shipped config, `check` notes; every plain image in `fw/test-configs/` byte-identical to slice 2's (sections compared; decision 10), repeatable with `scripts/compare-images.sh` | |

## 10. Costs

| cost | estimate |
|---|---|
| device flash, group images | 2.5 to 4 KiB over a plain precise-ring image (`GroupMerger` replaces `Merger`, about 1 KiB more for DIR lists and rewrites; join/split, derived positions, limit table); its `tick_end` in the tick-in-RAM list like `Merger`'s; UNMEASURED |
| device flash, plain images | slice 2's wire on every image: +176 to +448 bytes measured (as built: slice 2); 0 from slice 4 on (byte-identical to slice 2's, checked with `scripts/compare-images.sh`) |
| source | about 300 lines of merge loop duplicated in `fw/kiseki-fw-support` until unified (section 7) |
| device RAM | `GroupMerger<8, 5>` 2 676 bytes against `Merger`'s 1 540 (about 1.1 KiB more; schedule table alone 960: each schedule reserves `M` DIR items of 12 bytes), measured with `size_of` on the host (slice 1 as built); per member in fw-core: leader, invert bit, `K` (i64): under 100 bytes |
| wire | one request per group at bring-up, at `enable`, at `recover` and two per Z tilt correction; Z segment traffic divided by the group size (bigfoot / 3); `Capabilities` unchanged; `get` reply 8 bytes of body |
| device CPU (joined) | per member saved: evaluation 6 device ticks (estimate), fill 26 (fitted), 1 + 1 per track per merged step (estimate), its own events below the event budget (22 at three ports, fitted); one redundant DIR event per DIR port after each transition |
| host CPU | one `MotorGen` per group instead of per member |

## 11. Effects of the decisions worth knowing

* **Inference:** every multi-motor role is a group, so the Trident and the
  4 Z simulator configs carry groups without a change; they stay unused
  until their device runs precise-ring.
* **Errors and the opt-out:** a config with a multi-motor role on two
  boards or with unequal members needs `group=#false` (section 3); none of
  ours does. So does a `motor-offset` stage on a Z motor (once plugins
  exist).
* **precise-ring only:** bigfoot keeps printing on burst; its group is
  used only once its Manta runs precise-ring, which has never run on the
  Manta; on the Zero only hwtest 394 has run, in part (395 and 396 not
  run, `docs/dev/12-status.md`).
* **Live tracks only in group images:** two mergers in the source until a
  measurement allows unifying them.

## 12. Staged build plan

Each slice lands on its own: until slice 3 joins anything, nothing is
joined; plain images never change.

| slice | content | crates | size |
|---|---|---|---|
| 1 (K-810) | `GroupMerger` beside the untouched `Merger`: schedule table type (STEP words per port, DIR list), pure join and split rewrites with the track handover of section 7, live tracks, DIR per list item; the per-grouping limit table function over `h7_ring` / `g0_ring` (unchanged); the slice 1 tests of section 9 | `fw/kiseki-fw-support` | M (700-900 lines with tests) |
| 2 | wire (`set`, `get`, `MotorGroupState`, errors, `SCHEMA_HASH`, `max_messages_fit`); fw-core join, split, refusals, idempotence, phase alignment, derived positions, member busy rule, current limit, `StepOutput` rewrite hook; `kiseki-sim` `Backend::GroupRing` and the group branch of `firmware_step_limit` | `kiseki-proto`, `kiseki-fw-core`, `kiseki-sim` | L (800-1 200) |
| 3 | config: groups inferred from roles, `group=` rules, the errors (not the option); host: streamer and mirror per group, limit accessor and its readers, joined limit in `check_step_rates`, split at bring-up, join at `enable` and `recover`, Z tilt split and join with the failure table; end to end on the simulator | `kiseki-config`, `kiseki-host`, `kiseki-machine`, `kiseki-gcode` tests | L (900-1 300) |
| 4 | the `motor-groups` build option in `kiseki-board` and its emission in `firmware_options::derive`, `check` notes, `kiseki-fwbuild`; firmware: `board::MOTOR_GROUPS`, `GroupMerger` and the limit table in precise-ring (G0 and H7), the tick-in-RAM entry; test configs (Manta precise-ring with the Z group; SKR precise-ring with a pair; as built both in the normal set, the Octopus with three groups in `full/`), `check-fw-config.sh` lines, the byte-identical check (`scripts/compare-images.sh`); safety-critical review and delta review | `kiseki-board`, `kiseki-config`, `kiseki-fwbuild`, `fw/kiseki-fw-stm32`, `fw/test-configs` | M (400-600) |
| 5 | hwtests | hardware | 2 sessions |
| later | unify `Merger` and `GroupMerger` after hwtest 6 and a user decision; groups on burst, precise-dma, precise-interrupt: one issue each when wanted | - | - |

The `motor-offset` refusal (section 3) is built with the plugin seam (P4
of `docs/proposals/plugin-interface-proposal.md`), not in these slices.

The hwtests (pending, nothing run; items 1 to 8 are hwtests 408 to 415,
K-870 to K-877, in that order) come after the Manta bring-up, hwtests
270-272 and 285, and the H7 ring tests 394-396 on the Zero; item 7 (G0)
instead after hwtests 390 and 391:

1. Manta on precise-ring with the Z group: the three Z STEP pins on the
   analyser, identical edge counts, skew between ports B and G, each
   member's DIR, a DIR write on every port after join.
2. The Manta's tick at the joined shape (three schedules, three ports)
   **with a Z reversal in every tick at the joined limit**: measure,
   refit `H7_RING_COST` on the H723 and the two group estimates of
   `motor_group::group_extra` (a joined group's extra DIR events; the
   G0's reset of every track, refitted on the G0 by item 7), **before**
   any print at the joined limit (the fit is H750-only; the limit as
   built is 13, the model's tick 689 of 700 device ticks, the player 398
   of 400). **Pass criterion** (decision 13): the player's busy time per
   extra DIR event at most 4 device ticks; above 4 the joined limit falls
   to 5, below the 6.8 the belts need, and the user decides (the
   coarsening budget per grouping is the design change that would lift
   it).
3. bigfoot `Z_TILT_ADJUST` split and join on precise-ring: levelling
   result and repeat; no step at join.
4. bigfoot print at the joined limit on precise-ring (13 per tick or the
   refit value of hwtest 2; belts need 6.8).
5. Host loss and restart with a group split mid Z tilt; a daemon restart
   while joined with an unchanged config, and with `invert-direction`
   changed on one Z motor (on a bench motor or with its lead screw
   uncoupled): bring-up splits, the joined move follows the new config.
6. The live-track merger's tick on the H750 and the H723 at a shape with
   inert slots, against `Merger`: the measurement unification needs.
7. Optional: a G0 bench config with a pair on precise-ring (no owner's G0
   printer has a multi-motor role).
8. An emergency stop and a lock-out while joined (`discard`: the merger
   forgets the staged entries and sets the joined track's DIR unknown,
   the ring is flushed; the device stays joined), then `ClearFault` and
   recover: no step at the re-enable, every member's DIR written on every
   DIR port of the group before the first joined step, a joined move
   after; and a split after the fault (refused `Faulted` until cleared,
   then accepted).

## 13. Where older text disagrees

* `docs/proposals/h7-precise-ring-proposal.md` section 6: "Eight-motor H7 boards ...
  limit of 2 ... not useful for printing" and `tracks` = motor slots: true
  of plain images, which keep it; group images count schedules as live
  tracks (pointer there).
* `docs/host-architecture.md` "Z tilt", "Moving one motor without losing
  position": unchanged for the correction itself (it runs split, each
  motor's `offset_mm` as today); the next join takes each member's `K`
  from the raw positions (pointer there).
* `docs/config.md` "several motors in parallel": a role of several
  steppers becomes a motor group, with new errors and `group=#false`
  (pointer there).
* `docs/proposals/plugin-interface-proposal.md` 5.2: a `motor-offset` stage on a
  grouped role's motor is refused at configure (pointer there).
* `docs/host-architecture.md` "Faults": "The host does not reattach to
  running firmware: on host restart, firmware resets" disagrees with the
  code, which reads the running device's positions at bring-up; this
  design follows the code (split at bring-up). Not changed here.

## 14. OPEN

* ~~The handover of the schedule table rewrite from the link context to
  the motion context on the device.~~ Resolved in slice 4 ("As built:
  slice 4"): there is no handover of the table between contexts; the
  rewrite runs in the motion interrupt, which owns the table, the tracks
  and the limit in force.
* The DIR event per port for a group: one event with per-port DIR words
  (a ring format change) if hwtest 1 shows the gap between ports matters.
* Whether QGL (four Z, not built) needs anything beyond split and join.
* ~~The layering rule holds if K-805 lands as built (section 3).~~
  Resolved: K-805 landed as built; the rule holds and is pinned (slice 3a).

## 15. Decisions (user, 2026-12-14)

1. **Who declares groups.** **DECIDED: inferred from the role**: a
   kinematics role with two or more steppers is a motor group, the role
   line is the declaration (`z "z1" "z2" "z3" "z4"` is a Z group of four);
   an attribute opts a role out (form PROPOSED: `group=#false`). This
   replaces the earlier "explicit `group=#true`".
2. **Wire and evaluator.** **DECIDED: one segment stream per joined
   group**, segment format unchanged, new endpoint and capability fields,
   new `SCHEMA_HASH`. Refined by decision 12: new endpoint, **no**
   capability fields; still a new `SCHEMA_HASH`.
3. **Split and join.** **DECIDED: the host switches explicitly, only with
   every motor of the device idle; devices advertise joined and split
   limits.** Refined by decision 9: the device advertises the boot (all
   split) limit in `Capabilities` and the all-joined limit in `get`, and
   returns the current grouping's limit at every switch.
4. **Phase and inverted members.** **DECIDED: a join aligns the
   sub-microstep phase without a step; inverted members are allowed (DIR
   swapped, count mirrored).**
5. **Members with unequal steps per mm.** **DECIDED: a config error**
   naming the members and their values, on every role of two or more
   steppers without the opt-out, whatever the step output; a role with
   the opt-out is checked as today (section 3).
6. **Boot state.** **DECIDED: split at boot, the host joins at `enable`;
   the device never changes grouping on its own.**
7. **Scope across outputs.** **DECIDED: precise-ring only (G0 and H7) in
   the first build**; on burst, precise-dma and precise-interrupt a group
   runs ungrouped, as today, with no refusal, and `check` says so; those
   outputs get groups in later slices of their own.
8. **Groups spanning devices.** **DECIDED: a config error**, with the
   same scope as decision 5.
9. **The limit with several groups** (review finding 2). **DECIDED: the
   device computes the limit for the current grouping** at each join or
   split (always idle) and returns it in the reply; the planner uses the
   returned value. No single advertised "split" worst case stands in for
   it.
10. **Live tracks** (review finding 3). **DECIDED: only in `motor-groups`
    images.** Images without a group keep today's merger and limits and
    stay byte-identical, and that is checked; no unmeasured raise on
    existing builds.
    **DECIDED (user, 2026-12-15), after slice 2's review:** images
    without a group compile the group code out (no follower paths, no
    set handling in the motion core); they answer `kiseki/motor-group/get`
    with no groups and refuse `set`, as cheaply as possible. "Byte-
    identical" reads: plain images keep today's merger and limits; they
    are not byte-identical to the images before slice 2 (the schema hash
    and the `get` answer change every image), and slice 4 compares plain
    images byte for byte against slice 2's.
    **DECIDED (user, 2026-12-15), after slice 4's fix round: "identical
    up to defmt ids"** replaces "byte-identical". The check for images
    without groups: code, data and allocated sections identical to the
    base; the only accepted differences are defmt string ids permuted
    among strings of the same text, and the image id.
    `scripts/compare-images.sh --allow-defmt-ids` is the check (defmt
    hashes call-site source offsets, so any size change of an earlier
    source file can permute same-text ids; `docs/development.md`
    "Comparing images").
11. **`motor-offset` plugin stages** (review finding 10). **DECIDED:
    refused at configure** when the stage targets a member of a grouped
    role, with an error naming the role and pointing to the opt-out.
12. **Group description on the wire** (user, 2026-12-14, the question of
    the review fix round). **DECIDED: `Capabilities` gains nothing**; the
    group masks, the current limit and the all-joined limit all go in the
    `kiseki/motor-group/get` reply; the last spare byte of `DeviceInfo`
    stays free.
13. **Group costs in the limits** (user, 2026-12-15, slice 4 review
    finding 4). **DECIDED:** the group limits count a joined group's
    extra DIR events and the G0's reset of every track as estimates
    (`motor_group::group_extra`); plain images keep their model and
    limits. **The H7's extra DIR event stays at the 2-tick estimate**
    (the Trident shape's joined limit 13) until the H723 measurement:
    slice 5's hwtest item 2 passes when an extra DIR event costs at most
    4 device ticks, measured with a Z reversal in every tick, before any
    print at the joined limit; above 4 the joined limit falls to 5
    (below the 6.8 the belts need) and the user decides.

## As built: slice 1 (K-810)

Built on bookmark `k810` (change `tmnlnkvr`), **reviewed, with one fix
round, landed with K-810**; nothing instantiates it yet (slice 4). Module
`kiseki_fw_support::motor_group` (no_std, no alloc, no `unsafe`, no
atomics of its own); `step_event_ring.rs`, `h7_ring`, `g0_ring` and every
caller unchanged.

* **Types.** `DirItem { port, fwd, rev }`, `Schedule<M, W> { step: [u32;
  W], dirs: [DirItem; M], n_dirs }`, `ScheduleTable<M, W>` with pure const
  rewrites `split(...)` and `grouped(...)` (members on one DIR port OR'd
  into one item). `GroupMerger<M, W>::with_ports(bits, step_words, driven,
  groups: [u8; 4], period, timing, budget)`, every group split at
  construction; `join(group, invert)` and `split(group)` live in the
  merger, with idempotence, `Mismatch`, `Busy`, `NoSuchGroup` and
  `BadInvert` (below), so fw-core maps them onto `MotorGroupError`. `Cursor`, `Track`, `fresh` and the
  merge loop are copies of `Merger`'s (private there).
* **Handover** as section 7. A join or split refuses only when an
  **affected** track has anything staged or loaded; other live tracks are
  carried over intact (a staged belt sample does not block a Z join). A
  non-leader's sample while joined counts as lost.
* **DIR list:** one DIR event per item, all at the same `due` (the order
  clamp keeps them ordered), then `pin` and `allowed = due + dir_setup`
  once. A ring that fills in the middle of a list takes the lost path
  (`InternalError`), as `Merger` on a full ring, and leaves the
  schedule's DIR **unknown** (`pin = 0`: the items already pushed play,
  so the ports no longer share one level; the next entry writes every
  item first). Correctness after a loss does not depend on the caller
  clearing.
* **Inversion masks are checked** (`join` refuses `BadInvert`, nothing
  changed): a mask with the leader's bit or a bit outside the group (the
  mask is relative to the leader), and a mask that would set and reset one
  DIR pin in one word (two members on one DIR pin, one inverted relative
  to the other: BSRR's set half wins, so the inverted member would turn
  the wrong way). The pure `ScheduleTable::grouped` still ignores such
  bits; `join` is the gate.
* **Counts once per group.** `MergeStats::steps` and `RingEvent::steps`
  count schedule steps: a joined group counts once. **For slice 2:** a
  lock-out's dropped count (`EventRing::steps_in`) is per schedule, so
  fw-core must apply it to every member of a joined group (section 8).
* **Limits.** `grouping_limit(RingChip, driven, groups, joined)` and
  `grouping_limits(...) -> [u8; 16]` (always 16 entries, entry 0 the boot
  grouping; a mask naming an empty group repeats the smaller mask's
  value); `MAX_MOTOR_GROUPS = 4`. Compile-time asserts for every schedule
  count 1..=8 and 1..=5 STEP ports (H7) and the G0: limit in 1..=127,
  within every budget, and **a join never lowers the limit**. The pinned
  values match section 7; "A only" and "B only" on the AWD shape give 1.
  `build.rs`'s per-board assert is slice 4.
* **Equivalence.** With every group split, `GroupMerger` pushes
  `Merger`'s events and keeps its statistics for any input **on the
  driven slots**; a sample on a slot outside `driven` is counted lost
  (where `Merger` stages it), so the board locks out instead of pulsing
  an unconfigured socket.
* **Tests** (19): the section 9 slice 1 tests, plus
  `group_join_keeps_the_latest_members_hold` (the join half of the
  instants rule), `group_idle_near_a_wrap_forgets_the_last_move` (K-802),
  a seeded join/split test (random masks and moves, player late), and
  table and validation tests. The differential test compared over 100 000
  events, inert slots, ring full and the counter wrap included. Mutation
  checks of each handover rule made a test fail. The review added six
  (kept as regression tests: rewrites right after a merge with the ring
  not drained, the differential at the wrap and i16 edges, a sample on an
  undriven slot, hostile inputs, rewrites with other tracks staged, the
  shared DIR pin), and the fix round three:
  `group_partial_dir_list_leaves_dir_unknown`,
  `group_handover_keeps_the_least_period_with_short_dir_times` (with DIR
  setup and hold of one tick the handed-over earliest next step is what
  keeps the least period; the review found that mutation surviving), and
  the `BadInvert` cases in `group_rewrite_refused_with_pending_steps`. A
  const assert pins that the shipped timings (`for_tick`, `for_h7`, 1 to
  64 MHz) have `high + dir_hold + dir_setup >= min_period`, so the DIR
  rules alone keep the least period across a rewrite there and the copied
  instants are the backstop.
* **Tick code**, measured in a standalone build, not inside an image:
  `GroupMerger::tick_end` 814 to 970 instructions on thumbv7em and 1 073
  to 1 352 on thumbv6m over the shapes tried, within `check-tick-code.sh`'s
  bound of 1 460 for `Merger`; its own line is slice 4.
* **Byte-identical:** `skr-precise-ring`, `zero-main-precise-ring`,
  `manta-sockets` and `eddy-usb` identical in their loadable binary and
  allocated sections (the ELF differs only in defmt symbol names in
  debug sections); none instantiates `GroupMerger`. The other images of
  `fw/test-configs/` were not compared.
* **Stack at join and split.** `rebuild` holds a new table, tracks, STEP
  words, slot map and the handover track at once: about 1.8 KiB at
  `<8, 5>` (`ScheduleTable<8, 5>` 960 bytes, `[Track; 8]` 576), up to
  about 2.8 KiB if `grouped`'s result is not built in place (`<5, 3>`:
  about half). Not reduced in slice 1 (an in-place rebuild of the tracks
  is not a small change). **For slices 2 and 4:** the context that runs a
  join (OPEN, section 5) needs this much stack; slice 4 checks it in the
  image's stack budget.

Records for later slices (from the review):

* **Slice 3, host:** the `invert` mask of `MotorGroupSet` is relative to
  the leader: per member, its config `invert-direction` XOR the leader's.
  Sending the absolute config bits is refused (`BadInvert`) when the
  leader is inverted. A test with an inverted leader belongs there.
* **Slice 3, config check:** members of one group that share a DIR pin
  must have the same `invert-direction`; refuse the config otherwise (the
  device refuses the join too).
* **Slice 2:** map `BadInvert` onto a `MotorGroupError`; the dropped count
  of a lock-out applies to every member of a joined group (above).
* **Slice 4:** the joined limit leaves almost no slack in the cost model
  (bigfoot joined: 698 of 700 device ticks), and a group reversal pushes
  one DIR event per DIR port, outside the model as on plain images: the
  tick measurement at the joined shape includes Z reversals at the
  limit. `check-tick-code.sh` has no H7 line; the `GroupMerger::tick_end`
  line and any H7 group image check are slice 4.

Implementer's choices, **PROPOSED** (not decided):

* a group of one motor is accepted (joining it changes nothing); an empty
  group index is `NoSuchGroup`;
* the DIR list per schedule is sized by the motor count `M`, not by the
  board's DIR ports (the RAM in section 10);
* statistics and ring events count a joined group once (above).

## As built: slice 2 (K-822)

Reviewed and landed with K-822. Wire, fw-core and the simulator; no host
code switches a group yet (slice 3), no firmware image has groups (slice
4). Nothing of it has run on hardware. Open from the delta review (D1,
K-837): a malformed `kiseki/motor-group/set` body on an image without
groups counts as host activity.

* **Wire** (`kiseki-proto`, `docs/protocol.md` "Motor groups"):
  `MotorGroupSetEp` (`kiseki/motor-group/set`, key 0x24, counts for
  host liveness) `MotorGroupSet { group, joined, invert }` ->
  `Result<MotorGroupState, MotorGroupError>`; `MotorGroupGetEp`
  (`kiseki/motor-group/get`, 0x25, a read) `()` -> `MotorGroupState
  { groups: [u8; 4], joined, invert, limit, limit_joined }` (8 bytes of
  body, 11 with the header; the set request 3 bytes of body);
  `MotorGroupError { Busy, Faulted, NoSuchGroup, Mismatch, BadInvert }`;
  `EnqueueError::Grouped`, `GroupError::Grouped`; `MAX_MOTOR_GROUPS` = 4.
  New `SCHEMA_HASH`, `PROTOCOL_VERSION` unchanged, `Capabilities`
  unchanged. `max_messages_fit` covers the request and both replies at
  their worst case.
* **Deviations from section 6**, PROPOSED: `BadInvert` is a fifth
  `MotorGroupError` (slice 1's record: the merger's `BadInvert` needs an
  answer of its own; checked in fw-core for the leader and outside bits,
  in the step output for a shared DIR pin). `MotorError::Grouped` is not
  added: no request returns it (`kiseki/motion/pos` of a member answers
  its derived position). `GroupError::Grouped` is added for a stop group
  naming a joined non-leader (section 8 names the refusal, not its
  variant).
* **Board interface** (`kiseki-fw-core` `StepOutput`): `const
  MOTOR_GROUPS: bool = false`, `motor_groups() -> [u8; 4]`,
  `motor_group_switch(group, Option<invert>)` (the merger's rewrite,
  called only for an actual change with every motor idle; a refusal
  changes nothing) and `grouping_limit(joined) -> Option<u8>`. The board
  enforces the limit of the grouping in force in its `Late` check (the
  simulator does; the firmware's is slice 4).
* **Images without groups** (`MOTOR_GROUPS` false; decision 10 as the
  user refined it on 2026-12-15): every follower path tests the constant
  first (`MotionCore::is_follower::<H>`, and `H::MOTOR_GROUPS` in
  `scan_starts`, `group_join`, L's enqueue and L's `busy_with_leader`),
  so the compiler drops them; the functions that had no board type
  (`stop_motor`, `stop_all`, `halt`, `stop_group`, `scan_starts`,
  `motor_position`) take it as a type parameter for that. The link core
  answers both endpoints itself, as fixed bytes through one raw reply
  (`PLAIN_MOTOR_GROUP_SET`, `plain_motor_group_state`, pinned against
  the encoder by `plain_answers_are_the_encoders_bytes`): `get` no group
  and `Config::max_steps_per_tick` twice, `set` `NoSuchGroup` without
  decoding the body (a malformed body is `NoSuchGroup` too, not
  `DeserFailed`). The motion core never sees either request there, and
  its set handling and the `MotorGroupState` serializer are not in the
  image. What stays in every image: the endpoint table rows and the
  schema (rodata, about 110 bytes), the dispatch of the two keys, the raw
  reply (132 bytes on the EBB36), and the motor-group fields of the
  motion core (RAM, 12 to 40 bytes; their initialisation, 20 bytes of
  code). The choice of a trait constant: a cargo feature would be unified
  across the workspace (the simulator turns it on) and leave the plain
  form untested; the constant keeps both forms in one build (fw-core's
  tests run the plain form, the simulator and `tests_motor_groups` the
  group form).
* **Where the state lives:** in the motion core (M), which answers both
  requests (L forwards them, as `group/join`): joined mask, inversion
  mask, and per follower (a joined member other than the leader) its
  leader and `K` (i64): 66 bytes at eight motors, also in images without
  groups (the fields are generic over the motor count, not the board;
  their code is compiled out there, above). The follower mask is
  published in a shared word L reads.
* **Refusal order** (each changes nothing): `NoSuchGroup`, `BadInvert`
  (leader or outside bits), `Faulted`, `Busy` (any motor of the device
  busy: active, staged or queued; or a member in a stop group, except the
  leader on a join), then repeats as they stand (a join with the same
  mask: `Ok`, `K` kept; another mask: `Mismatch`; a split of a split
  group: `Ok`), then the step output's refusal. So a repeated join while
  a motor moves is `Busy`, not `Ok` (the host joins and splits only idle).
* **The handover to L** (section 14's OPEN point, the fw-core half):
  M applies the request in its intake with every motor idle; it stores
  the follower word, then gives every member of the switched group a new
  stop epoch with its position (derived for a follower), as a stop does.
  L therefore resynchronises each member's stream tail before its next
  segment (a split member's first stream starts from its derived
  position), and an enqueue racing the switch is refused by the existing
  epoch check (store-then-load fences of `stop_motor` and `enqueue`). M
  also drops any segment that reaches a follower's ring. The leader's
  epoch bump matters only for a stream start L checked with the follower
  word of a split group (no member checks) while the join was still in
  M's command ring; the boards never let that happen (L handles a request
  only once M took the previous one in, `LinkCtx::ready`), and
  `leader_start_racing_a_join_is_refused` forces it at a test-only
  preemption point (`Point::GroupMembers`, after the member checks):
  the push is stale and refused, nothing runs. The member checks
  themselves read each member's `ENABLED` while M may apply a release of
  that (idle) member: the same window as for a single motor's own start,
  closed only by the host not doing both at once (review finding 7).
* **Enqueue** (L): a follower's segment `Grouped` (read after the epoch
  sync); a joined leader's stream start needs every member enabled
  (`MotorDisabled`) and configured, no register write pending
  (`DriverUnconfigured`).
* **Busy with the leader:** a follower is busy while its leader is, for
  every request that touches its driver: `kiseki/motor/enable` off is
  `Busy` (the motion core), a register write and
  `kiseki/driver/configured` either way are `MotorActive` (the link
  core, `busy_with_leader`: the follower word, then the leader's ring and
  status). The motion core also ignores a `Release` of a follower while
  its leader is busy (a second guard: the driver stays on with its group;
  the link core has already marked it unconfigured in that case, so the
  leader's next start is refused until it is configured again). Every
  motor-addressed request against a follower and a leader, idle and
  moving, is pinned in `every_motor_request_against_joined_members`
  (fw-core): a leader answers as an ungrouped motor in the same state, a
  follower as one in its leader's state, except its own streams and stop
  groups (`Grouped`). A follower's own `busy` (stop path, credit kicks) is
  unchanged, so no credit is kicked for it. Review findings 2 and 3 of
  the slice-2 review: before this, a follower's driver could be released
  and its CHOPCONF written while its group moved.
* **Stops, faults, host loss:** unchanged paths. A stop of the leader
  ends the group's stream; `stop_all` gives followers their derived stop
  position. The grouping survives a halt, a fault, a lock-out and host
  loss; a latched fault refuses both join and split (`Faulted`), so a
  locked-out device stays as it was until reset (slice 3: bring-up's
  split is refused on a locked-out device, as any request there).
* **Lock-out dropped counts:** nothing in fw-core consumes them (the
  device's reported positions include dropped steps today, `discard_steps`
  returns nothing). The simulator counts what the group ring drops per
  member (`SimOutputs::discarded_steps`: motor steps handed over less
  motor steps played), so pins + dropped = every member's steps.
* **Simulator** (`kiseki-sim`): `SimConfig::motor_groups` (default none),
  used only with `SimStepOutput::PreciseRing`: `timed.rs`
  `Backend::GroupRing` runs `GroupMerger` with the same event budget and
  RingTiming as `Backend::Ring` and the limit table `grouping_limits`; the
  device advertises entry 0 as `Capabilities::max_steps_per_tick` (in
  place of `SimConfig::max_steps_per_tick`) and its `Late` check follows
  each switch. `firmware_grouping_limits(device, unavailable, output,
  groups)` is the group branch of `firmware_step_limit` for slice 3
  (`None` off precise-ring). Plain sims, and groups on another output,
  are unchanged (no groups reported). Groups the merger refuses (a member
  not driven, a motor in two groups) leave the simulated device without a
  step output, as a bad port map does for `new_ring` today; slice 3's
  config check refuses them first.
* **Cost on every image** (the new schema is answered by every image,
  section 6; no file under `fw/` changed; the group code compiled out,
  above): flash +176 to +448 bytes over `main` (`main` at K-355,
  2026-12-15; `cargo fw build --test-config` of every image in
  `fw/test-configs/`, the budget's own measure: the end of the `.data`
  load image): `ebb36-i2c-spi-adxl` +288 (116 576 of its 116 736, 160
  bytes left), `zero-toolhead-eddy-lis2dw` +296 (111 108 of 113 049),
  `g0-lis2dw` +416, `skr` +272, `skr-precise-ring` +304,
  `zero-main-precise-ring` +240, `eddy-usb` (RP2040) +176; RAM +12 to +44
  bytes on the G0 images, +8 on the RP2040, 0 on the F103 and H7. The first build of
  this slice (the group code in every image) was +1.1 to +1.3 KiB and did
  not link on `ebb36-i2c-spi-adxl` (740 bytes over its budget, review
  finding 1). The section 10 figure "plain images 0" holds for slice 4's
  comparison against this slice, not against the slices before it
  (decision 10).
* **Tests.** fw-core `tests_motor_groups` (a mock step output that plays
  a joined leader's samples on every member): `motor_group_get_reports_
  groups_and_limits`, `plain_image_has_no_groups`,
  `group_reply_carries_grouping_limit`, `motor_group_set_idempotent`,
  `motor_group_set_refusals` (unknown group, both `BadInvert` kinds, the
  step output's refusal, busy moving and queued, a member in a stop group,
  the leader may join but not split, a stop group naming a follower,
  faulted both ways), `joined_follower_streams_refused_and_members_must_
  be_enabled`, `joined_member_disable_refused_while_group_moves`,
  `join_aligns_phase_without_step`, `derived_positions_across_integers`,
  `stops_while_joined_keep_members_on_their_derived_positions` (halt, a
  relayed stop-group stop, a fault, then split and independent moves); the
  mirror relation (played steps = whole microsteps of the reported
  position, every motor) is checked at every motion tick. kiseki-sim
  `tests_motor_groups` (the real merger, ring and player in virtual time,
  raw requests): `sim_group_ring_mirror_h7` and `_g0` (joins and splits
  with an inverted member, the members' STEP edges on the leader's ticks,
  the inverted one mirrored, the mirror relation on the played pins after
  every move), `late_against_current_limit`,
  `lock_out_drops_counted_per_member`, `plain_sims_have_no_groups`.
  kiseki-proto `max_messages_fit` with both messages. Mutations checked:
  no epoch bump at a switch, the inverted derivation as plain, and the
  simulator's `Late` limit not following the switch each fail a test.
  Fix round (fw-core `tests_motor_groups_members`, the mock with TMC2209s
  on a bus): `every_motor_request_against_joined_members` (the table
  above), `follower_unconfigure_refused_while_group_moves`,
  `follower_register_write_refused_while_group_moves`,
  `motion_core_keeps_a_moving_followers_driver`,
  `leader_start_needs_member_drivers_configured`,
  `motion_core_drops_a_followers_own_segment` (a white-box push at the
  current epoch), `follower_tail_is_its_derived_position` (L's tail after
  a join, read through `EnqueuePrep`), `leader_start_racing_a_join_is_
  refused`, `random_sequences_keep_the_mirror` (16 fixed seeds, 40
  actions each); `plain_image_has_no_groups` with a malformed body and
  `plain_answers_are_the_encoders_bytes` (`tests_motor_groups`).
  kiseki-sim: `follower_driver_kept_while_group_moves` (a simulated
  TMC2209 on UART), `random_group_ring_h7` and `_g0` (4 seeds each, 30
  actions, halts, the followers' STEP edges on the leader's instants),
  `quick_switch_h7` and `_g0` (join and split the moment the core reports
  idle). The review's four surviving mutations (the member-configured
  check at the leader's start, the leader's epoch bump at a switch, M's
  follower ring drain, a follower's derived stop position) each fail a
  test now, as do the fixes of findings 2 and 3 reverted one at a time.
* **Left for later slices** (review notes): slice 4 derives the
  firmware's group table with the merger's own `groups_valid` (fw-core
  trusts `motor_groups()`: disjoint groups, leader the lowest bit;
  members past `M` are `NoSuchGroup`) and may add a `debug_assert` there.
  A follower's derived position can leave the evaluator's position range
  (about 2^30 microsteps) while its leader stays inside, when `K` is
  large; the arithmetic wraps safely and such a member's segments are
  refused after a split; not reachable on a real machine. The
  simulator's per-member lock-out drop count (`handed - played`) is its
  own accounting, not the merger's: slice 4's board code needs its own
  rule, and slice 3 tests that use `discarded_steps` trust simulator
  code.


## As built: slice 3a (K-840)

Reviewed and landed with K-840 (with 3b).

Config only (`kiseki-config` `motor_group`); no host reads it yet (3b).
Docs: `docs/config.md` "Motor groups", the user guide's printer
configuration chapter.

* **Parse.** A role line takes `group=` (bool). `group=` on a role of one
  stepper: ``kinematics role `x`: `group=` on a role of one stepper``
  (help: remove it). A non-bool value is the usual "expected #true or
  #false".
* **Checks** (`motor_group::resolve`, after the steppers resolve, on every
  role of two or more without `group=#false`, whatever the step output;
  each error at the role's line, its help ending "or add `group=#false`
  to the role to run them as independent motors"): two devices (names
  each device with its steppers), unequal microsteps per mm (compared as
  exact rationals: `n1 x r2 == n2 x r1` on the f64 values' exact binary
  expansions; every member printed as `name full x micro / rd mm = spm
  per mm`; when two of them print alike, the message adds that rates
  that print alike are not exactly equal), and a member above motor 7.
  Two members on one DIR pin need no check of their own: the config's
  pin check refuses any MCU pin used by two steppers, group or not (and
  the device's `join` refuses such members inverted relative to each
  other, slice 1). A role whose steppers did not all resolve, or that
  names a stepper also named by another role, is skipped (their errors
  are already reported: "mapped twice" only). A two-stepper `e` role is a
  group like any other.
  The error texts quote names in backticks, as the config's other
  errors do, not in the proposal's double quotes.
* **Representation.** `PrinterConfig::motor_groups: Vec<MotorGroupConfig
  { role, device, members(), origin }>`, members ordered by motor index
  (leader first, the device's rule, whatever the role line's order); the
  members are private (two or more, motors 0 to 7: only `resolve` builds
  a group), and `leader()`, `mask(&steppers)` and
  `invert_mask(&steppers)` (relative to the leader: the bits of members
  whose `invert-direction` differs from the leader's, slice 1's record).
* **Not built:** the `motor-offset` refusal: on `main` a plugin manifest
  may declare a `motor-offset` stage kind, but nothing in the config names
  the stepper a stage targets (the plugin seam, P4, is not built), so
  there is nothing to check; the row stays recorded for P4.
* **Shipped configs:** the Trident, bigfoot and `corexy-4z-ebb36` load
  with one Z group (3, 3, 4 members); the Ender, deadender and crankyfrank
  have none. No config under `configs/` needed a change.
* **Tests:** `kiseki-config` `motor_groups` (9: inference and leader
  order, inversion relative to the leader incl. an inverted leader, the
  opt-out with unequal members, `group=` on a role of one, unequal rates
  with the text pinned and equal rates with different microsteps, two
  devices with the text pinned and opted out, the scope over burst,
  precise-interrupt and precise-ring, layering, the shipped configs) and
  unit tests in `motor_group` (exact rate comparison, motor 9, texts
  pinned). Fix round: the leader-order test writes the role out of motor
  order; `unequal_rates_that_print_alike_are_printed_in_full`,
  `a_stepper_in_two_roles_is_only_that_error`.

## As built: slice 3b (K-841)

Reviewed and landed with K-841 (with 3a).

Host side, on the simulator only; nothing has run on hardware and no
firmware image carries groups (slice 4). `docs/host-architecture.md`
"Motor groups" describes what is built.

* **Built:** group discovery at bring-up (`get`, then a split of every
  joined group of every device, in a pass after every device's fault
  clear: placing it right after each device's own clear changed which
  device's error a failed bring-up reports, `failed_bringup`); the groups
  in use (exact member masks); the limit accessor `Inner::step_limit` for
  every planner reader of `max_steps_per_tick` (queue, homing, guard,
  measure, `mixed_axis_caps`, `advance_limits_for`, `move_spec`,
  `limits`, `prepare`); the all-joined limit in `check_step_rates`; join
  at `enable` and `recover` with the members' positions checked; followers
  left out of every stream path and derived afterwards; Z tilt split and
  join with the failure table of section 5; `Machine::motor_groups()`
  (status); `kiseki_machine::sim::SimOptions::motor_groups` (devices carry
  the config's groups).
* **Test support** (`kiseki-sim`, off by default, no effect on other
  tests): `SimHandle::hook_requests` runs a test closure on each request
  the simulated device receives (key and body) and applies its
  `RequestFate`: `Pass`, `Lose` (the device never sees it), `LoseReply`
  (handled, the first message with its key and sequence number dropped
  on the way back) or `Answer(body)` (not handled; the device answers the
  test's body, `RequestFate::answer` encodes one, e.g. a refusal).
  `SimHandle::fault_injector` hands out `inject_fault` for such a closure
  or a test thread. Pinned by `request_hook_answers_loses_and_drops_replies`.
* **Choices (PROPOSED):** a follower asked to move alone while joined is
  refused (no automatic split for single-motor moves); a device whose
  groups do not match the config runs the config's group ungrouped with a
  bring-up warning (not an error); the inversion mask is sent on every
  join, including the idempotent ones; a split refused at bring-up names
  its cause (`Busy`: still stopping, try again; `Faulted`: a fault the
  device did not clear, reset it).
* **Side effect, explained:** the bring-up `get` is one more round trip
  per device, which shifts every later request in virtual time; the
  golden streams were re-recorded (`kin_golden`, `planner_golden`, three
  `shaping` digests) and `probe::eddy_probe_point_failures_at_the_point`
  waits 50 ms for a fresh probe sample after clearing an injected fault.
  Planning did not change: with the `get` answered locally (no request,
  as on `main`), every `kin_golden` fixture, `planner_golden` and
  `shaping` match `main`'s recorded constants bit for bit. The shift
  moves the instants of homing and probe triggers relative to the
  simulated samples, so measured values move by fractions of a
  microstep (`trident_mesh_print`: mesh heights by up to 0.0002 mm, the
  final Z by one microstep), and the print under that mesh has
  slightly different Z targets: hence belt `main/0` 508 -> 507 segments.
  "Unchanged where no group is in use" is pinned by
  `unused_group_streams_as_opted_out` (identical segment logs with the
  inferred group and with `group=#false`).
* **Tests** (`kiseki-machine` integration `motor_groups`, the Trident on
  an H7 precise-ring device carrying its Z group unless named):
  `ready_has_every_group_joined`, `step_rate_check_uses_joined_limit`,
  `ztilt_corrections_split_and_rejoin`, `unused_group_streams_as_opted_out`;
  the failure table: `ztilt_split_refused_nothing_moved` (`Busy`: refused
  before motion, no follower streamed, no member moved apart, `Ready`,
  joined; `Faulted`: the fault path, `recover`), `ztilt_split_lost_reads_state`
  (request lost: `get` reads joined, refused, nothing moved; `get` lost
  too: faults, nothing moved), `ztilt_split_reply_lost_reads_state`
  (split and join replies lost, both applied: the run completes joined),
  `ztilt_join_refused_faults` (join refused, and join lost with `get`
  reading split: faults, the correction named, Z unhomed, split;
  `recover` joins, homing and a joined move exact), `recover_rejoins_split_group`
  (a fault injected while a follower's correction steps play: faulted
  split, `recover` joins without a step, joined moves keep the skew);
  limits: `ztilt_correction_capped_at_split_limit` (corrections at 15
  mm/s: follower samples peak at the split limit 3, a joined Z move above
  it; with the correction planned at the joined limit the device faults
  `Late`, checked by mutation), `print_at_the_joined_limit` (belt samples
  of 7 per tick through the queue, above the split limit 3, no fault);
  restart: `bring_up_splits_joined_device` (a latched fault and a joined
  group left by a dead host: cleared, split, joined at `enable`),
  `restart_with_changed_inversion` (the simulator wired with z-rear
  reversed, the old config without it: bring-up splits the mask-0 group,
  `enable` joins with z-rear's bit, the bed stays level and z-rear's pins
  count exactly the other way), `bring_up_fails_on_a_locked_out_joined_device`
  (`LockedOut`, no `set` sent); `inverted_member_end_to_end`,
  `inverted_leader_end_to_end` (the join's mask relative to the leader,
  homing, moves and Z tilt level and exact); `four_z_group_h7`,
  `four_z_group_g0` (`configs/sim/corexy-4z-ebb36.kdl`, four members, Z
  homed on the toolhead's probe: a stop relayed to the joined leader,
  moves and a print); `host_loss_mid_print_with_a_joined_group`,
  `device_reset_mid_print_with_a_joined_group` (session 2 splits, or
  finds the reset device split and sends no `set`; positions exact from
  there); `device_without_groups_gets_no_group_request` (burst: one `get`,
  no `set` through enable, homing, Z tilt and a print, the Z motors
  streamed one by one; `get` no groups and both limits the device's,
  `set` `NoSuchGroup`); `halt_during_joined_z_homing` (a halt mid
  triggered move: faulted, still joined, `recover` exact). Unit test
  `derivation_matches_the_join_rule`; `kiseki-sim`
  `request_hook_answers_loses_and_drops_replies`. Fix round:
  `enable_after_a_lost_join_reply`, `recover_after_a_lost_join_reply_and_get`,
  `recover_after_its_own_join_reply_lost`,
  `device_reset_after_ztilt_then_recover_configure_enable` (Ready is
  reached only with every host position the device's),
  `enable_refuses_when_a_member_stands_elsewhere`,
  `move_start_checks_followers`, `triggered_move_start_checks_followers`,
  `leader_is_the_lowest_motor_whatever_the_role_order`,
  `two_queue_runs_with_z`. Every test checks every
  motor's host position against the steps its simulated pins played
  (from the session's start where a device reset).
* **Where the host's grouping is re-read (fix round, review finding 1).**
  The host never acts on a belief about the device's grouping it has not
  confirmed: bring-up reads `get` and splits; `recover` reads `get` after
  reading every motor's position and adopts it (a joined group's
  followers get their `K` afresh from the positions just read, a split
  group has none, so a reset device is handled as without groups:
  positions as read, unhomed); `enable` reads `get` before its alignment
  and adopts it the same way; every switch whose reply is lost is
  followed by `get` (`split_for`, and `rejoin`, which `join_all` now
  uses). After **every** join, including one the host believed in force,
  every member's device position is checked against the host's; a
  mismatch refuses `enable` (motors released, Configured) or faults
  `recover`. `enable` in Ready is a flush point (it waits for queued
  motion, as `disable` does) so the check reads members at rest. This
  holds on every machine, with groups or not: `M17` in Ready waits for
  queued motion, like `M84`. In a print job `M17` is in the job runner's
  drain set (`flushes`, delta review D1), so the runner drains before it
  and a pause, cancel or console line during that wait is served
  (`job_drain::a_pause_before_m17_pauses_before_the_command`, and `M17`
  in `every_flush_command_serves_a_cancel_while_it_waits_for_the_motion`).
* **Follower checks (fix round, review finding 2).** Every stream start
  reads the device position of every moving motor and of every follower
  of a moving leader (`prepare`, used by every direct move); a triggered
  move with followers reads each follower at rest before streaming (its
  report gives the leaders' positions, the followers' are derived); the
  queue's run start reads every motor. A mismatch faults before anything
  is streamed.
* **Limits of the bring-up rate check (review note 6).** When a device
  carries groups the config does not use (an image for another config:
  warned at bring-up) as well as one it uses, `check_step_rates` uses the
  device's all-joined limit, which assumes every carried group joined,
  so it can be optimistic for the grouping Ready actually runs. Not
  unsafe: the planner takes the limit in force from the last motor-group
  reply (`step_limit`), so nothing is planned above what the device
  plays; a print planned at that limit is only slower than the check
  promised. Slice 4 builds images from the config, after which this
  cannot happen.
* **A follower's own target (review note 7).** In a joined direct move
  (`execute`), a target given for a follower is not streamed: the
  follower ends at its leader's motion plus `K`. The difference from its
  own target is below one microstep for every target the machine builds
  (members of a role get the same motion; Z tilt folds its corrections
  into whole-microstep offsets before the join), and the host's position
  stays the device's (derived, checked at the next start). Not unsafe:
  the members cannot be moved apart while joined, which is the point of
  the group.
* **Not done:** the `motor-offset` refusal (P4); slice 4 (build option,
  firmware); hwtests (slice 5). The G0 cases run the simulator's G0 ring
  model on `kiseki-sim-mainboard`, not a G0 board file with a pair.

## As built: slice 4 (K-857, K-858)

Built on bookmark `mg-slice4` as two commits, 4a (the option, K-857) and
4b (the firmware, K-858); reviewed (no blocker or major; five minor
findings and six notes), the fix round folded into both commits (below),
delta-reviewed (verdict land) and **landed with K-857 and K-858**.
Nothing of it has run on hardware; slice 5 (hwtests 408 to 415,
K-870 to K-877) is pending.

* **The option** (`kiseki-board` `OptionKey::MotorGroups`,
  `motor-groups "M3+M4+M5,M1+M2"`: board motor names, groups by `,`,
  members by `+`, board order; spaces dropped in the canonical spelling;
  in the build hash). `firmware_options::derive` emits it only for a
  device with `step-output "precise-ring"` and a group; any other output
  leaves the image's options and hash as they were (pinned for every
  shipped config: `kiseki-config` `motor_groups_option_only_on_precise_ring_devices`).
  The firmware view (`cargo fw`) now reads `kinematics` (it was skipped)
  and resolves the groups as the full load does, except the
  microsteps-per-mm rule (a config refused for it builds no image the
  host accepts); both views derive the same options for every shipped
  config. Board mode takes `firmware { motor-groups "M3+M4+M5" ... }`
  (refused outside board mode and without precise-ring). Refused with a
  diagnostic: more than four groups on a device (derive; unreachable from
  a printer config, whose groups have two or more of at most eight
  motors), and in `cargo fw` and `build.rs` alike (`tables::motor_groups`)
  a group of one motor, an unknown motor, a motor above 7, an unused
  member, a motor in two groups, any order but the board's. No board pin
  layout can refuse a group the precise-ring output itself takes: members
  sharing a DIR pin with different inversion are refused at the join
  (slice 1) and by the config's pin check.
* **Configs.** `configs/printers/trident-manta-ebb36-precise-ring.kdl`
  (new): the Trident with its Manta on precise-ring, the only repo config
  whose image carries a group (`motor-groups "M3+M4+M5"`). bigfoot and
  the Trident stay on burst; their hashes are unchanged.
* **`check` notes** (`kiseki_machine::sim::motor_group_notes`, printed by
  `ks-printer check` as `note:` lines; rates from
  `kiseki_sim::firmware_rate` and `firmware_grouping_limits`): the two
  texts of section 3, verbatim for the Trident (pinned by
  `motor_group_notes_per_output`). The precise-ring part of the first
  note is left out where the board does not build precise-ring (a G0
  with STEP pins on several ports, a chip without the output). "Joined"
  in it is every group of the device joined, what `Ready` runs at.
* **Firmware** (`fw/kiseki-fw-stm32`, `cfg(motor_groups)`, emitted by
  `build.rs` with `board::MOTOR_GROUPS`): `precise_ring.rs` builds
  `GroupMerger` with the table, every group split; `GROUP_LIMITS` (16
  entries) at build time; `MAX_STEPS_PER_TICK` and `LIMITS` are the boot
  grouping's; a compile-time assert block checks every entry against the
  rules the plain image's limit is checked against, plus the same event
  budget for every grouping and "a join never lowers the limit"; the
  slice 2 note's `debug_assert` on the board's table is this
  compile-time `groups_valid` and the merger's const construction. The
  four `StepOutput` hooks on `BoardHal` (and `MOTOR_GROUPS` and
  `motor_groups` on `BoardLink`, both asserted at compile time to equal
  `cfg(motor_groups)`); the `Late` check of `step_timed` compares with
  the limit in force. The limit table lives in the merger
  (`GroupMerger::with_limits`) and the limit in force is its entry of
  the joined mask (`GroupMerger::limit`): no second copy to keep in step
  with the grouping (review finding 1). `motor_group::switch_grouping`
  (new, fw-support) maps the merger's refusals onto `MotorGroupError`
  and returns the new limit; the simulator's group ring switches
  through it too. `steps-per-tick-limit` (a bench option) is refused
  with `motor-groups` by `build.rs` and `cargo fw plan` (review finding
  3: a group image's `Late` check follows its table, so a hand-set
  limit would be advertised and not checked); the boot limit's
  consistency assert has no bench exception.
* **The handover (section 14's OPEN point, closed).** The motion core
  applies `set` in its intake in the motion interrupt with every motor
  idle (slice 2), and calls the board's `motor_group_switch` there; the
  schedule table, the tracks and the limit in force live in the
  precise-ring output's state inside `BoardHal`, which the motion
  interrupt owns (`IrqCell`). Every reader of that state runs in the same
  interrupt, in program order, so there is no handover between contexts
  and no tearing: the link context only forwards the request and reads
  the constant table and the follower word; the player (TIM2) reads only
  ring events, whose words were fixed when merged, so events queued
  before a switch play unchanged; with the motion interrupt not started,
  thread mode runs the intake through the same cell. No new `unsafe`, no
  lock, no atomic.
* **Merger change for the M0+:** `GroupMerger::tick_end` reset the live
  tracks with a loop over the live slice, whose 4x-unrolled trip count
  the compiler computed with `__aeabi_uidiv`; on ARMv6-M (the G0) it now
  resets every track of the fixed-size array (the tracks past `live` are
  always idle), no division. Elsewhere (the H7, with a hardware divide,
  and the host) it keeps the live slice, as the cost model counts
  (`cfg(target_has_atomic = "32")` tells ARMv7-M from ARMv6-M on a
  stable compiler). Behaviour unchanged on both (the tests and the
  differential test pass).
* **Bounds and sizes** (2026-12-15): `fw/check-tick-code.sh` has a group
  list (picked by the image's `GroupMerger::tick_end` symbol) and checks
  `skr-precise-ring-groups`: `GroupMerger::tick_end` 1 108 instructions
  (bound 1 460, `Merger`'s; the plain SKR image's `Merger::tick_end` 1
  343), `step_timed_out` 241 (bound 270; plain 209); its `~` patterns
  take `*`-separated parts. No H7 check is added (the script has no H7
  list at all; the H7's code runs from flash through the I-cache). Stack
  of a switch in the motion interrupt, measured from the frames: Manta
  about 2.5 KiB (`GroupMerger<8, 3>::rebuild` 1 800 bytes) against a
  DTCM stack of 92 552 bytes; SKR about 1.6 KiB (`rebuild` 768) against
  about 103 KiB. Flash, RAM and limits of the group images:
  `fw/README.md` "Motor groups".
* **Group costs in the limits** (review finding 4, user decision
  2026-12-15: put the two unmodelled costs in the model, group images
  only). `grouping_limit` adds `motor_group::group_extra` through
  `RingLimits::derive_with` (`h7_ring_with`, `g0_ring_with`; `derive`,
  `h7_ring` and `g0_ring` are these with nothing added, so plain images'
  limits and binaries are unchanged). Both terms are ESTIMATES from the
  existing constants, refitted by slice 5's hwtest item 2:
  * *A joined group's extra DIR events.* A schedule's own reversal (one
    DIR event, its hold and setup waits) is inside the fitted constants
    as for plain images; a joined group's reversal pushes one DIR event
    per DIR port of the group at one due, so the extra ones are ring
    entries the player pops and writes in the same run, without an entry
    or a wait of their own. Player: the H7's per-port cost of an event
    (`event_per_port`, 2); the G0's model has no per-port term, so a
    whole event (25, conservative). Merger: one `push` each. Worst case
    per window: every joined group reverses once (a schedule's direction
    is fixed within one staged entry, one entry per tick); a catch-up
    tick merges two windows (the merger term twice) and plays one.
    DIR ports per group come from the image's words
    (`group_dir_ports`; `build.rs`, the firmware, `kiseki-sim` from the
    board's pins).
  * *The G0's reset of every track:* `tracks - s` track passes per tick
    (`step_track`, 2 ticks each, the merger's `M` from `RingChip::G0 {
    tracks }`). None on the H7.

  Limits before and after: bigfoot (Manta) 3 split, 14 -> **13** joined
  (tick 689 of 700, player 398 of 400, catch-up 980 of 1 200; at 14 the
  tick would be 701); AWD + 4 Z on the Manta unchanged (1, Z only 3, A or
  B + Z 7, A + B 2, all 11); on the Octopus Z only 4 -> **3**, the rest
  unchanged (all 12); SKR X+Y unchanged (5, 8: X and Y DIR on one port,
  and four tracks of four). The belts need 6.8.
* **Sensitivity of the DIR estimate:** at the joined limit the H7's
  player share is full of STEP events (the coarsening keeps them at the
  event budget plus slack, 18 x 22 = 396 of 400), so an extra DIR event
  costing more than 4 device ticks drops bigfoot's joined limit to 5
  (where 3 schedules stay below 18 events), under the belts' 6.8. With
  `H7_RING_DIR_WRITE` (6, the capped-run estimate) instead of
  `event_per_port` it would. Decision 13 (user, 2026-12-15): 2 stays
  until hwtest item 2, whose pass criterion is at most 4; above it the
  user decides (the coarsening budget per grouping is the design change
  that would lift the cliff).
* **Plain images byte-identical** to `main` before this slice: every
  image of `fw/test-configs/` without the option built at both, in the
  same workspace directory (the path enters the crates' metadata hashes,
  so builds from two directories differ in layout), and compared by its
  loadable binary (`objcopy -O binary`) and its allocated sections.
  Repeatable: `scripts/compare-images.sh main` (review finding 2;
  `docs/development.md` "Comparing images"). Run it for any later
  motor-group slice and for the unification of `Merger` and
  `GroupMerger`; result in `fw/README.md` "Motor groups". After the fix
  round (2026-12-15, against `main` 6cac08f0): 42 of 53 plain images
  identical, 11 (the SKR and Octopus images) differ only in defmt ids
  permuted among log calls of the same text (the SKR: the two ids of the
  "no timing for" error swapped; the Octopus: five ids in two same-text
  families, the two "hardware PWM on TIM ... mHz" infos swapped and the
  three "no timing for" errors rotated), and the image id:
  the fix round changed the size of `kiseki-fw-support` sources, which
  moves defmt's span-hash disambiguators (`docs/development.md`, "defmt
  ids"). The decoded logs are the same; byte for byte they are not, and
  the user decided (decision 10, 2026-12-15) that the check is
  "identical up to defmt ids" (`--allow-defmt-ids`). The first run also
  caught a real change: a
  boot log line added to `main.rs` moved the panic locations of every
  image; it now lives in `precise_ring.rs`.
* **Tests.** fw-support: `tables::motor_groups_option` (the table and
  every refusal), `firmware_glue_on_bigfoots_manta` (the Manta's words as
  `tables::precise_ring_words` gives them to `build.rs` equal slice 1's
  hand map; limits 3 and 14; a split correction, a join refused `Busy`
  with a member staged and nothing changed, the join with M5 inverted,
  joined moves with the belts at the joined limit, repeated join,
  `Mismatch`, `BadInvert`, `NoSuchGroup`, split, independent moves,
  rejoin; every pin rule, counts and DIR exact per member, M4 and M5 on
  M3's instants, every sample within the limit in force),
  `firmware_glue_on_the_skr_with_a_pair` (limits 5 and 8, G0 player),
  `firmware_glue_on_the_octopus_with_three_groups` (the Octopus image's
  words from its board file equal a hand map of the same file; DIR
  ports per group 2, 2, 3; all three groups joined at 12 with
  reversals, Z split; review note 7), `group_limit_in_force_follows_the_grouping`
  (the limit in force follows join and split, a refusal changes
  nothing, no table gives 0; kills the review's mutant that left the
  `Late` limit at the split value), `group_extra_terms`.
  kiseki-board `shaping_text_canonicalises_spelling` (the option);
  kiseki-config `motor_groups_option_only_on_precise_ring_devices`,
  `motor_groups_option_per_output_and_order`, `motor_groups_in_board_mode`;
  kiseki-fwbuild `motor_groups_reach_the_options` and the pinned test
  configs; kiseki-machine `motor_group_notes_per_output`. Test configs:
  `manta-precise-ring-groups`, `skr-precise-ring-groups` (normal set),
  `full/octopus-precise-ring-groups`.
* **Review notes** (fix round): an empty `motor-groups` value is refused
  by `tables::motor_groups` (note 11); the boot log of a group image
  names the group table and the split and all-joined limits (note 9);
  the SKR group image's `SysTick` (3 051 of its 3 200 bound, the plain
  image's 3 022) is recorded at the bound in `fw/check-tick-code.sh`
  (note 6); the H7 model's limit that rises with a fourth STEP port at
  four and five schedules (`h7_ring(4, 4, 3)` 6, `h7_ring(4, 4, 4)` 7;
  note 10, before this slice) is an issue on the H7 model, K-862.
* **Not done:** hwtests (slice 5); nothing measured on hardware. The
  firmware's remaining glue is not exercised on a device or in an
  emulator: `TimedOut::limit`, `TimedOut::switch` and
  `TimedOut::grouping_limit` (one-line delegations to the merger), the
  three `BoardHal` hooks that call them and the `Late` comparison in
  `step_timed`; `kiseki-fw-stm32` builds only for the device targets
  (Embassy HAL and PAC), so no host test reaches it. Its logic is the
  merger's, host-tested.

## As built: burst (K-1234)

Groups in the burst output on STM32 images
(`docs/proposals/step-output-consolidation-proposal.md` section 4 and
its "As built, stage 3"; `docs/motion.md` "Motor groups on burst").
The wire, fw-core and the host are unchanged: fw-core hands a joined
group's sample under the leader's index, the burst output copies it to
each joined member at the flush (`burst_group::BurstGroups::fan_out`),
and the limit table per grouping is `BurstCost::grouped_advertised`
(every schedule assumed moving). `cargo fw` derives `motor-groups` for
burst devices on an STM32, so the Trident's main board on burst
(bigfoot) and the SV06 ACE's main board carry their groups; precise-dma
and an RP2040's burst still run a group ungrouped. Tests: kiseki-fw-support
`burst_group_tests` (every member's STEP and DIR pins, an inverted member,
members on different ports, random joins and splits, switch refusals, the
limit tables); kiseki-sim `sim_group_burst_mirror`,
`late_against_current_limit_burst`, `lock_out_mid_joined_burst_move`,
`random_group_burst`; kiseki-machine integration
`sv08_burst_group_homes_tilts_and_prints`,
`halt_during_joined_burst_z_homing`,
`host_loss_mid_print_with_a_joined_burst_group`,
`device_reset_mid_print_with_a_joined_burst_group`. Not run on hardware.

## As built: precise-dma, precise-pio and the RP2040's burst (K-1237)

Every step output now carries groups
(`docs/proposals/step-output-consolidation-proposal.md` section 4 and
its "As built, stage 6"). The wire, fw-core and the host are unchanged.
precise-dma renders a joined group's entry once
(`step_ring::Renderer::render_group`, `dma_group::DmaGroups`) with the
members' words in every STEP ring of the group; precise-pio encodes it
once on the leader's track and writes the words into every member's
FIFO (`pio_group`), after padding the members onto one cursor at the
join; the RP2040's burst uses burst's fan-out. `cargo fw` derives
`motor-groups` for every device with a group, and the `check` note for
a group "not used by" its output is gone. No repo config has a group on
a precise-dma or RP2040 device, so no image of the owner's machines
changes. Tests: kiseki-fw-support `dma_group_tests` and
`pio_run_tests::group_members_play_the_leaders_words`; kiseki-sim
`sim_group_dma_pins`, `sim_group_dma_halt_mid_move`,
`sim_group_dma_lock_out_stays_stopped`, `sim_group_dma_gate_trip`;
kiseki-machine integration `four_z_group_dma`,
`host_loss_mid_print_with_a_joined_dma_group`,
`device_reset_mid_print_with_a_joined_dma_group`. Not run on hardware.
