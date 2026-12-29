# 8. Triggered stops, homing and probing

This chapter explains the *triggered stop*: a move that ends early when a
sensor condition becomes true. Homing against a switch, sensorless
homing, probing the bed and homing with the eddy-current probe all use
this one mechanism. The chapter then shows how homing, the eddy probe,
the eddy travel guard, Z tilt and the bed mesh are built on it. Read
"Timing domains" in [chapter 1](01-overview.md#timing-domains) for the
clock models, [chapter 3](03-wire-protocol.md) for streams and faults,
and [chapter 4](04-motion.md) for segments and the host's bit-exact
mirror first. "The clock model" in [chapter 9](09-host.md#the-clock-model)
explains how the host bounds its clock error.

The references are [`docs/triggered-stops.md`](../triggered-stops.md)
for the wire messages, the device rules and the relay's worst cases,
[`docs/eddy-probe.md`](../eddy-probe.md) for the probe, and
[`docs/host-architecture.md`](../host-architecture.md) for the
machine-level procedures.

## The reference is the trigger instant

The hard case is a printer whose Z motors are on one device and whose Z
sensor is on another. The sensor triggers on the toolhead board, and the
motors on the main board must stop. Two different quantities matter:

* the *reference*: Z = 0 must be where the gantry was when the sensor
  triggered;
* the *overshoot*: how far the gantry travels after the trigger before
  it stops.

Kiseki does not take the reference from where the motors ended up. It
takes it from where they were at the trigger tick:

1. The sensor device latches its own tick counter at the trigger.
2. The host converts that tick to each motor device's tick through the
   two clock models.
3. The host holds a bit-exact mirror of every segment each motor ran, so
   it computes each motor's exact position at that tick. The device keeps
   no step history.
4. The host reads the motors' final positions afterwards. The difference
   from the reference is the overshoot. It is known exactly and becomes
   part of the current position.

The stop's latency therefore does not move the reference. The reference
is wrong only by the clock synchronisation error times the speed. Part of
that error is invisible to the host: if the two directions of a link have
different delays, the clock estimate is off by half the difference.

Overshoot still matters physically, so the stop must also be fast.

## Stop groups

A *stop group* is a numbered set of motors, possibly on several devices,
with one trigger. The host sets it up before the move under an *arming
sequence number*. The number makes every later message idempotent: a
device acts on the first stop it sees for a given group and sequence and
ignores repeats.

```mermaid
sequenceDiagram
    participant S as Sensor device
    participant H as Host relay hub
    participant M as Motor device
    H->>M: group/join (motors, keepalive)
    H->>S: trigger/arm (condition)
    S-->>H: trigger/alive (periodic)
    H->>M: group/alive (relayed)
    H->>M: motion/start ... (the move)
    Note over S: condition becomes true
    S-->>H: trigger/fired (trigger tick)
    H->>M: group/stop
    M-->>H: group/stopped (stop tick)
    H->>M: group/disarm, read positions
```

### On the device

Code: `crates/kiseki-fw-core/src/groups.rs`, used by `motion.rs`.

A device holds up to two armings (`MAX_GROUPS`). The trigger is checked
in the fast path of every motion tick, right after the motion samples
(the `Groups` phase of `TickPhase`), so
a local trigger stops its motors within one motion tick. The stop is
immediate, with no deceleration. The group's motors stop on the same
tick, their queues are discarded, and they accept no new stream until the
group is disarmed. A triggered stop is not a fault.

A trigger condition (`TriggerCondition` in `kiseki-proto`) is one of:

* `Digital { input, level, min_ticks }`: an input at a level for a
  minimum time. The trigger tick is the first tick of the qualifying run,
  so the debounce filter does not move the reference.
* `EddyProbe { eddy_probe, above, threshold, count }`: the eddy probe's
  raw reading past a raw threshold for a number of consecutive samples.
* `EddyContact { eddy_probe, drop, from, first, second }`: the eddy probe's
  reading stops rising because the nozzle has met the bed. No command uses
  it yet.
* `LoadCell { load_cell, tare, direction, threshold, limit, count }`: a load
  cell's filtered force past a threshold.

### Three paths to the motors

The fastest path wins; the others arrive later and are ignored.

| path | when |
|---|---|
| local | the sensor and the motors are on the same device |
| relayed through the host | always |
| a stop broadcast on CAN, received directly by the other devices on the bus | not built; the identifier is reserved |

### The safety nets

| failure | what happens |
|---|---|
| the trigger never comes | the move is an ordinary stream planned to come to rest over a bounded distance; it ends "not triggered" and nothing faults |
| the sensor device or the host dies mid-move | the motor device misses the keepalive, stops the group and raises `KeepaliveLost` |
| a member motor is started before its group can stop it | the start gate refuses the stream start with `GroupNotArmed` |
| the input is already triggered at arm time, or triggers before any member has run a sample | its own outcome, `AlreadyTriggered`, so homing can back off and try again |
| a stop message is lost | the hub repeats the stop every 5 ms (`STOP_RESEND`) until the motor device confirms it |

The *keepalive* proves that the path from the sensor to the motors is
alive. While armed, the sensor device sends `trigger/alive`, and the host
relays it to the motor devices as `group/alive`. A motor device that hears
none for the timeout stops the group. By default the interval is 10 ms
and the timeout 50 ms (`trigger::Keepalive`).

The *start gate* makes sure that the keepalive has begun before anything
moves. A stream start on a member motor is refused until the first
keepalive has arrived, or, for a group whose trigger is on the same
device, until the trigger is armed.

## The host relay

Code: `crates/kiseki-host/src/relay.rs` (`Hub`, `Route`) and
`trigger.rs` (`run`, `TriggeredMove`, `TriggeredReport`).

Every device link sits behind the `Hub`, which runs two threads per link:

* a *reader*, which timestamps each datagram right after the read and
  consults the relay table before anything else sees the datagram;
* a *priority writer*, which sends the prebuilt stop and keepalive
  messages that readers post to it.

Routes are built once at arm time, with their messages already encoded.
Nothing is allocated or encoded on the relay path. A reader never writes
itself; it posts the stop to each target link's priority queue and goes
on. Whoever takes a link's send lock next writes the queued stop first.
A stop therefore waits behind at most the one write in progress on its
own link, never behind another link.

On a real machine the hub's threads ask for real-time scheduling
(`SCHED_FIFO`, priority 10 by default). Without the privilege they run
normally and say so.

### One triggered move

`trigger::run` is the whole procedure for one triggered move:

1. Check the clock models, and synchronise again if they are too old or
   too uncertain.
2. Clear leftover armings, read the positions and build the mirrors.
3. Join the group and arm the trigger.
4. Queue the move with one host start instant.
5. Wait for the trigger and the stop reports.
6. Disarm. This happens on every exit path.
7. Take further clock samples, so that the trigger instant lies between
   samples.
8. Read the final positions and check them against the mirrors.

The result, `TriggeredReport`, gives for each motor its position at the
trigger tick (the reference), the uncertainty of that position, its final
position and the overshoot.

### Late motion ticks

When a device's motion ticks run late, it catches up at most two samples
per tick, so its steps trail its clock for a while. A trigger seen then is
stamped with the tick of the position the motors had actually stepped
out, and the device reports the largest lag of the arming's motors in its
answer to the disarm.

The host cannot correct a lag on a device other than the one that stamped
the trigger. It therefore sets `TriggeredReport::late_steps` when such a
lag exceeds two motion ticks. This covers every motor device other than
the sensor's, the sensor's own device when the move also has motors
elsewhere, and the sensor's own device for an eddy trigger. Homing and
the switch probe then refuse the reference. The rules in full are in
"Late motion ticks" in `docs/triggered-stops.md`.

## Homing

Code: `crates/kiseki-machine/src/homing.rs`.

`Machine::home` homes the requested axes one at a time and validates the
whole plan for an axis before any motion. The default sequence is:

1. If the endstop is already pressed, back off.
2. A fast approach, at most the axis travel plus twice the retract.
3. A retract.
4. A slow second approach, whose trigger tick is the reference.
5. A final retract.

`second-approach #false` in the axis's `homing` node leaves out the slow
approach and takes the reference from the first. All motors of an axis
are in one group and stop on the same motion tick, so several Z motors
stay level. The axis position at the trigger tick becomes the homing
`position`.

The config supports three kinds of endstop:

| kind | config | trigger |
|---|---|---|
| a switch, or a probe's output, on any free input pin | `endstop "main:X-STOP" trigger="high"` | `Digital` |
| sensorless: a TMC2209's stall output on its DIAG pin | `endstop stall="stepper-x" threshold=N [current=A]` | `Digital` on the DIAG input |
| the eddy probe | `endstop eddy-probe="eddy"` | `EddyProbe` |

For sensorless homing the host (`stall.rs`) switches each driver to its
stall-detecting mode for the move and restores it afterwards. With
`current=` it also sets the run current of every motor of the axis for
the move. `STALLGUARD_TUNE` runs the same setup while it reads the
drivers' `SG_RESULT`, on a shared UART or a line of its own; every motor
of the axis must be on the device of the DIAG input.

A homing failure after motion has started unhomes every axis, except that a
failed tap leaves the axes homed as they were before the command.

## Measuring the bed

Code: `crates/kiseki-machine/src/probe.rs`, `ztilt.rs`, `mesh.rs` and
`guard.rs`.

**Probing at a point** (`Inner::measure_bed`) is the one measurement
that `probe-at`, Z tilt and the bed mesh all use. It raises Z to a
travel height, moves across, and then measures in one of two ways. A
switch probe makes `samples` triggered descents. The eddy probe takes
`samples` stationary readings at the probing `scan-height`. Either way
the result is the Z of the bed surface at that X/Y, in the frame the last
Z homing set.

**Z tilt** (`ztilt.rs`) measures the points, fits the bed's plane (with
two Z motors a line along the gantry) and moves each Z motor alone by
its height at the motor's pivot. It
repeats until the measured heights agree, then homes Z again. A large
initial tilt is first corrected in coarse steps, each checked against
the prediction. With the eddy probe Z stays homed during the re-homing;
its reference is first shifted by the predicted bed shift at the homing
point, so the re-homing's approach floor still bounds the descent.

**The bed mesh** (`mesh.rs`) measures a grid and compensates Z during
motion. The grid is shifted to read 0 at the Z homing point. The
compensation is bilinear within each cell and fades out with height; a
straight move becomes a polyline in the motor frame, cut at every grid
line it crosses.

**The eddy travel guard** (`guard.rs`). With the eddy probe as the Z
endstop, the low travels are triggered moves: the X/Y travel of every bed
measurement, its Z descent to `scan-height`, and eddy Z homing's move to
`xy-position`. Each is armed with the eddy trigger at a guard height
computed per move from `probing { guard-height; guard-slope }`. If the
calibrated height under the coil falls to the guard height, the motors
stop on the device, relayed by the host when the coil is on another
device. The measurement is refused and the machine stays `Ready`.

## The eddy probe

The probe is a TI LDC1612 inductance-to-digital converter on I2C, with a
coil near the bed. Its reading rises as the coil approaches metal.

```mermaid
flowchart LR
    C["LDC1612<br/>on I2C"]:::device --> T["probe task<br/>thread mode"]:::device
    T -- "sample + tick" --> L["link core:<br/>latest sample cell"]:::device
    L --> M["motion core:<br/>trigger check"]:::device
    L -- "probe/batch" --> H["host: frequency,<br/>height, calibration"]:::host
```

### On the device

The host computes the chip's register values from the printer config and
sends them on `kiseki/eddy-probe/cfg`. A thread-mode task
(`kiseki_fw_support::ldc1612_task`, shared by the STM32 and RP2040
images) polls the chip and timestamps every conversion. fw-core publishes
the latest sample in a sequence-locked cell and, on request, batches
samples for the host.

The motion core's trigger check compares the raw reading with a raw
threshold. The device never converts to frequency or height. An error
flag or a stale sample while armed stops the group and latches a fault
(`EddyProbeError`, `EddyProbeStale`), so a dead probe cannot let the
nozzle reach the bed.

The pins of the probe's I2C bus are fixed when the firmware is built,
and the device refuses a bus it was not built for. The bus clock (400 or
100 kHz) and the MCU's internal pull-ups are settings of the config's
`i2c-bus` node. The host sends them at run time, so they are part of no
image and no build hash.

A probe on a board of its own, such as the BTT Eddy USB (an RP2040 with
no motors), reaches the Z motors on the main board through the host
relay.

### On the host

Code: `crates/kiseki-machine/src/eddy_probe.rs`.

The host converts readings to frequency and, through the calibration
map, to height. Z homing picks the raw threshold for the configured
trigger height from the calibration. After the stop it sets Z from a
stationary averaged reading, which must agree with the trigger height.

**Calibration** is a guided procedure. The user brings the nozzle down
to the bed with `force-move`. The machine then lifts to the top of the
calibration range, samples the frequency at every height on the way
down, fits the map and saves it in the printer's saved data
(`<printer>.saved-data.kdl`, `kiseki_config::saved_data::save`). The
daemon runs this as a session of `eddy.*` requests
([chapter 9](09-host.md)).

**Approach bounds.** Probe homing refuses an implausible starting
reading, such as one already near the bed or one with no signal. It moves
down in one continuous triggered move until the reading enters the
calibrated range, then continues in triggered steps of at most 1 mm with
a reading between them, which must show the bed approaching. With Z
unhomed, the first move is bounded by the Z travel, or by
`home-max-approach` if that is tighter, from where Z stood before its hop. An approach that does not trigger
faults the machine. A probe that never sees the bed can therefore drive
the nozzle into it over that bound. This is an accepted trade-off; see
`docs/eddy-probe.md`.

The reading drifts with temperature, and nothing compensates for it. The
model, the latency budget and every chip fact with its datasheet
reference are in `docs/eddy-probe.md`.

## Where the tests are

| what | where |
|---|---|
| device: groups, triggers, filter, keepalive, idempotent and stale stops | `crates/kiseki-fw-core/src/tests_groups.rs`, `tests_eddy_probe.rs` |
| two simulated devices with drift and link delay: local and relayed paths, reference against the simulator's ground truth, keepalive loss, races | `crates/kiseki-host/tests/triggered.rs` |
| the relay over real link types (ptys; virtual CAN when enabled) | `crates/kiseki-host/tests/triggered_links.rs` |
| homing on whole simulated printers | `crates/kiseki-machine/tests/integration/motion.rs`, `g28_unhome.rs`, `single_approach.rs`, `sensorless.rs`, `stall_tune.rs`, `homing_halted.rs` |
| the eddy probe and its travel guard | `crates/kiseki-machine/tests/integration/eddy_probe.rs`, `eddy_guard.rs` |
| probing, Z tilt and the bed mesh | `crates/kiseki-machine/tests/integration/probe.rs`, `ztilt.rs`, `ztilt_coarse.rs`, `ztilt_eddy.rs`, `mesh.rs` |
| triggers with late motion ticks | `crates/kiseki-machine/tests/integration/late_ticks.rs` |

## Invariants

| invariant | why |
|---|---|
| the reference is the position at the trigger tick, from the mirror | stop latency then affects only the overshoot |
| a stop is idempotent per group and sequence | stops are repeated and may arrive by several paths |
| a member motor cannot start before its group can stop it | a keepalive that never started must not disable the protection |
| motors of one group on one device stop on the same motion tick | a gantry on several motors stays level |
| every exit path of a triggered move disarms | a leftover arming would block the next move |
| a probe error or stale sample while armed stops the group | a silent probe must fail safe |
