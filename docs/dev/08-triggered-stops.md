# 8. Triggered stops, homing and probing

A triggered stop is a move that ends early when a sensor condition becomes
true. Homing against an endstop, sensorless homing, probing the bed and
homing with the eddy-current probe all use this one mechanism.

References: [`docs/triggered-stops.md`](../triggered-stops.md) for the
design, the wire messages and the relay's worst cases;
[`docs/eddy-probe.md`](../eddy-probe.md) for the probe; and "Homing",
"Z tilt" and "Bed mesh" in
[`docs/host-architecture.md`](../host-architecture.md) for the
machine-level procedures. [Chapter 12](12-status.md) says which parts have
run on hardware.

## The key idea: the reference is the trigger instant

The hard case is a printer whose Z motors are on one device and whose Z
sensor is on another. The sensor triggers on the toolhead, and the motors
on the mainboard must stop. Two different things matter:

* **Accuracy of the reference:** Z = 0 must be where the gantry was when the
  sensor triggered.
* **Overshoot:** how far the gantry travels after the trigger before it
  stops.

Kiseki does not define the reference as "where the motors ended up". It
defines it as "where the motors were at the trigger tick":

1. The sensor device latches its own tick counter at the trigger.
2. The host converts that tick to each motor device's tick through the two
   clock models.
3. The host holds a bit-exact mirror of every segment each motor ran
   (chapter 4), so it computes each motor's exact position at that tick. The
   device keeps no step history.
4. The motors' final positions are read afterwards. The difference is the
   overshoot, known exactly; it is simply part of the current position.

The stop latency therefore does not move the reference. The error of the
reference is the clock synchronisation error times the speed. One part of
that error is invisible to the host: if the two directions of a link have
different delays, the clock estimate is off by half the difference.

Overshoot still matters physically, so the stop must also be fast.

## Stop groups

A **stop group** is a numbered set of motors, possibly on several devices,
plus a trigger. The host sets it up before the move with an arming sequence
number, which makes every later message idempotent: a device acts on the
first stop it sees for a given group and sequence and ignores repeats.

```mermaid
sequenceDiagram
    participant S as Sensor device
    participant H as Host relay hub
    participant M as Motor device
    H->>M: group/join (motors, keepalive)
    H->>S: trigger/arm (condition)
    S-->>H: trigger/alive (periodic)
    H->>M: group/alive (relayed)
    H->>M: motion/start ... (the homing move)
    Note over S: condition becomes true
    S-->>H: trigger/fired (trigger tick)
    H->>M: group/stop
    M-->>H: group/stopped (stop tick)
    H->>M: group/disarm, read positions
```

**On the device** (`crates/kiseki-fw-core/src/groups.rs`, used by
`motion.rs`): a device holds up to `MAX_GROUPS` (2) armings. The trigger is
checked in the fast path of every motion tick, right after the motion
samples, so a local trigger stops its motors within one motion tick. A stop
is immediate, with no deceleration: the group's motors stop on the same
tick, their queues are discarded, and they accept no new stream until the
group is disarmed. A triggered stop is not a fault.

**Trigger conditions** (`TriggerCondition`):

* `Digital { input, level, min_ticks }`: an input at a level for a minimum
  time. The trigger tick is the *first* tick of the qualifying run, so a
  debounce filter does not move the reference.
* `EddyProbe { eddy_probe, above, threshold, count }`: the eddy probe's raw reading
  past a raw threshold for a number of consecutive samples.

**Three paths, the fastest wins:**

| path | when | status |
|---|---|---|
| local | sensor and motors on the same device | implemented |
| relayed through the host | always | implemented |
| CAN stop broadcast, received directly by other devices on the bus | devices sharing a CAN bus | **not implemented**; the identifier is reserved |

## The safety nets

| failure | mechanism |
|---|---|
| the trigger never comes | the homing move is an ordinary stream planned to rest over a bounded distance; it ends "not triggered" and nothing faults |
| the sensor device or the host dies mid-move | **keepalive**: while armed, the sensor device sends `trigger/alive`, the host relays it as `group/alive`; a motor device that misses it for the timeout stops the group and raises `KeepaliveLost`. Defaults: 10 ms interval, 50 ms timeout |
| a member motor is started before its group can stop it | **start gate**: a stream start on a member is refused (`GroupNotArmed`) until the first keepalive arrived, or for a local group until the trigger is armed |
| the input is already triggered when armed, or triggers after the arm before any member ran a sample (K-798) | reported as its own outcome (`AlreadyTriggered`; the trigger tick is set only in the second case), so homing can back off first |
| a stop message is lost | the hub repeats the stop every 5 ms (`STOP_RESEND`) until the motor device confirms |

## The host relay

Code: [`crates/kiseki-host/src/relay.rs`](../../crates/kiseki-host/src/relay.rs)
`Hub`, `Route`; [`trigger.rs`](../../crates/kiseki-host/src/trigger.rs)
`run`, `TriggeredMove`, `TriggeredReport`.

Every device link sits behind the `Hub`, which runs two threads per link: a
**reader** that timestamps each datagram right after the read and consults
the relay table, and a **priority writer** that sends prebuilt stop and
keepalive messages. Routes are built once at arm time with the messages
already encoded; nothing is allocated or encoded on the relay path. A stop
waits behind at most the one write in progress on its own link, never behind
another link.

On a real machine the hub threads ask for real-time scheduling
(`SCHED_FIFO`); without the privilege they run normally and say so.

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

The result, `TriggeredReport`, gives for each motor the position at the
trigger tick (the reference), its uncertainty, the final position and the
overshoot.

A device whose motion ticks ran late (the catch-up cap hit, so its steps
trail its clock) stamps a trigger with the tick of the position its
motors had stepped out, and reports the largest lag of the arming's
motors in its disarm ack. Where the trigger tick cannot account for that
lag (motors on another device than the sensor, then the sensor's own
device too, or an eddy-probe trigger) and it is more than two motion
ticks (taken at the tick's scheduled time), the report carries `late_steps` and
homing and the switch probe refuse the reference
([`docs/triggered-stops.md`](../triggered-stops.md), "Late motion ticks").

## Homing

Code: [`crates/kiseki-machine/src/homing.rs`](../../crates/kiseki-machine/src/homing.rs).

`Machine::home` homes the requested axes one at a time. The whole plan for
an axis is validated before any motion. The default sequence is a fast
approach, a retract, a slow second approach whose trigger tick is the
reference, and a final retract; `second-approach #false` in the config uses
the first trigger. All motors of an axis are in one group and stop on the
same tick, so several Z motors stay level.

Three kinds of endstop are supported by the config:

| kind | config | trigger |
|---|---|---|
| switch or probe output on any free input pin | `endstop "main:X-STOP" trigger="high"` | `Digital` |
| sensorless: a TMC2209's stall output on its DIAG pin | `endstop stall="stepper-x" threshold=N [current=A]` | `Digital` on the DIAG input. The host switches the driver's mode, and with `current=` the run current of every motor of the axis, for the move and restores them afterwards (`stall.rs`). `STALLGUARD_TUNE` runs the same move setup while reading SG_RESULT, on a shared UART or a socket line; every motor of the axis must be on the DIAG input's device. |
| eddy probe | `endstop eddy-probe="eddy"` | `EddyProbe` |

Built on the same mechanism: **the eddy travel guard** (`guard.rs`: the
X/Y travel of every bed measurement with the eddy probe, its Z descent to
`scan-height` and eddy Z homing's move to `xy-position` are triggered
moves, armed with the eddy trigger at a guard height per move from
`probing { guard-height; guard-slope }`, the stop relayed when the coil is
on another device;
[eddy-travel-guard-proposal.md](../eddy-travel-guard-proposal.md)), and
**probing at a point** (`probe.rs`: the
switch probe's triggered descents, or the eddy probe's stationary readings
at the probing `scan-height`; one measurement, the bed surface Z, for `probe-at`,
Z tilt and the bed mesh), **Z tilt** (`ztilt.rs`: measure three or more
points, compute each Z motor's correction, move the motors individually,
repeat, home Z again; with either probe kind, and with the eddy probe Z
is unhomed before that homing so the approach is not bounded by the stale
Z) and **bed mesh** (`mesh.rs`: measure a grid, then
compensate Z bilinearly with fade).

## The eddy probe path

The probe is a TI LDC1612 inductance-to-digital converter on I2C with a coil
near the bed. Its reading rises as the coil approaches metal.

```mermaid
flowchart LR
    C["LDC1612<br/>on I2C"]:::device --> T["probe task<br/>thread mode"]:::device
    T -- "sample + read tick" --> L["link core:<br/>latest sample cell"]:::device
    L --> M["motion core:<br/>Probe trigger check"]:::device
    L -- "probe/batch topic" --> H["host: frequency,<br/>height, calibration"]:::host
```

**Device.** The host computes the chip's register values from the printer
config and sends them (`kiseki/eddy-probe/cfg`). A thread-mode task
(`kiseki_fw_support::ldc1612_task`, shared by the STM32 and RP2040 images)
polls the chip and timestamps every conversion. fw-core publishes the
latest sample in a sequence-locked cell and, on request, batches samples
for the host.

The motion core's trigger check compares the raw reading with a raw
threshold. The device never converts to frequency or height. An error flag
or a stale sample while armed stops the group and latches a fault
(`EddyProbeError`, `EddyProbeStale`), so a dead probe cannot let the
nozzle reach the bed.

**Host.** `kiseki_machine::probe` converts readings to frequency and, with
a calibration, to height. Homing picks the raw threshold for the
configured trigger height from the calibration, and after the stop takes Z
from a stationary averaged reading.

**Calibration** is a guided procedure. The user moves the nozzle down to
the bed with `force-move`. The machine then lifts to the top of the
calibration range, samples the frequency at every height on the way down,
fits the map and writes `<printer>.eddy-probe.kdl` beside the config. The
daemon runs this as a session of `eddy.*` requests
([chapter 9](09-host.md)).

**Approach bounds.** Probe homing refuses an implausible starting reading,
such as one that is already near the bed or shows no signal. It moves down
in one continuous triggered move until the reading enters the calibrated
range, then continues in checked steps of at most 1 mm with a reading
between them. With Z unhomed, the bound of the first move is the Z travel.
A probe that never triggers can therefore drive the nozzle into the bed.
This is an accepted trade-off; see "Approach bounds" in
`docs/eddy-probe.md`.

**A probe on its own device.** The Eddy USB is an RP2040 board without
motors. Its trigger reaches the Z motors on the mainboard through the host
relay described above.

**Bus settings.** The pins of the probe's I2C bus are fixed when the
firmware is built, and the device refuses a bus it was not built for. The
bus clock (400 or 100 kHz) and the MCU's internal pull-ups are settings of
the config's `i2c-bus` node. The host sends them and the device applies
them at run time, so they are not part of any image or build hash.

The reading drifts with temperature and nothing compensates for it yet. The
model, the latency budget and every chip fact with its datasheet reference
are in `docs/eddy-probe.md`.

## Where the tests are

| what | where |
|---|---|
| device: groups, triggers, filter, keepalive, idempotent and stale stops | `crates/kiseki-fw-core/src/tests_groups.rs`, `tests_eddy_probe.rs` |
| two simulated devices with drift and link delay: local and relayed paths, reference against simulator ground truth, keepalive loss, races | `crates/kiseki-host/tests/triggered.rs` |
| the relay over real link types (ptys; virtual CAN opt-in) | `crates/kiseki-host/tests/triggered_links.rs` |
| homing outcomes on whole simulated printers (a failure after motion unhomes every axis: `g28_unhome.rs`) | `crates/kiseki-machine/tests/integration/motion.rs`, `g28_unhome.rs`, `single_approach.rs`, `sensorless.rs`, `stall_tune.rs`, `probe.rs`, `ztilt.rs`, `mesh.rs` |
| triggers with late motion ticks (stamp, lag report, refusal) | `crates/kiseki-machine/tests/integration/late_ticks.rs` |

## Invariants

| invariant | why |
|---|---|
| the reference is the position at the trigger tick, from the mirror | stop latency then affects overshoot only |
| a stop is idempotent per (group, sequence) | stops are repeated and may arrive by several paths |
| a member motor cannot start before its group can stop it | a keepalive of zero must not disable the protection |
| motors of one group on one device stop on the same motion tick | a gantry on several motors stays level |
| every exit path of a triggered move disarms | a leftover arming would block the next move |
| a probe error or stale sample while armed stops the group | a silent probe must fail safe |
