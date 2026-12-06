# 8. Triggered stops, homing and probing

A triggered stop is a move that ends early when a sensor condition becomes
true. Homing against an endstop, probing the bed, sensorless homing and
homing against the eddy-current probe are all this one mechanism.

Everything here is implemented and tested on the simulator, over in-memory
links, ptys and virtual CAN. The firmware reads its inputs and runs the same
fw-core trigger code. On hardware, the Ender 3 homes X and Y on switches
and Z by the Eddy USB probe through the host relay (chapter 12); sensorless
homing, a switch probe, Z tilt and bed mesh have not run there.

References: [`docs/triggered-stops.md`](../triggered-stops.md) for the
design, the wire messages and the relay's worst cases;
[`docs/eddy-probe.md`](../eddy-probe.md) for the probe;
[`docs/host-architecture.md`](../host-architecture.md) "Homing", "Z tilt" and
"Bed mesh" for the machine-level procedures.

## The key idea: the reference is the trigger instant

The hard case is a printer whose Z motors are on one device and whose Z
sensor is on another. The sensor triggers on the toolhead; the motors on the
mainboard must stop. Two things matter and they are different:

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

So the stop latency does not move the reference. The reference error is the
clock synchronisation error times the speed. One part of that error is
invisible to the host: if a link's two directions have different delays, the
clock estimate is off by half the difference (hardware test 34 measures it).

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
| CAN stop broadcast, received directly by other devices on the bus | devices sharing a CAN bus | **not implemented** (bean blt-q5qq; the identifier is reserved) |

## The safety nets

| failure | mechanism |
|---|---|
| the trigger never comes | the homing move is an ordinary stream planned to rest over a bounded distance; it ends "not triggered" and nothing faults |
| the sensor device or the host dies mid-move | **keepalive**: while armed, the sensor device sends `trigger/alive`, the host relays it as `group/alive`; a motor device that misses it for the timeout stops the group and raises `KeepaliveLost`. Defaults: 10 ms interval, 50 ms timeout |
| a member motor is started before its group can stop it | **start gate**: a stream start on a member is refused (`GroupNotArmed`) until the first keepalive arrived, or for a local group until the trigger is armed |
| the input is already triggered when armed | reported as its own outcome (`AlreadyTriggered`), so homing can back off first |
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

`trigger::run` is the whole procedure for one triggered move: check the
clock models (re-sync if too old or too uncertain), clear leftover armings,
read positions and build mirrors, join and arm, queue the move with one host
start instant, wait for the trigger and the stop reports, disarm on every
exit path, take further clock samples so the trigger instant lies between
samples, read the final positions and check them against the mirrors. The
result, `TriggeredReport`, gives per motor the position at the trigger tick
(the reference), its uncertainty, the final position and the overshoot.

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
| sensorless: a TMC2209's stall output on its DIAG pin | `endstop stall="stepper-x" threshold=N [current=A]` | `Digital` on the DIAG input; the host switches the driver's mode (and with `current=` every axis motor's run current) for the move and restores it (`stall.rs`); `STALLGUARD_TUNE` runs the same move setup with SG_RESULT reads, on a shared UART or a socket line (`stall_tune` tests; every motor of the axis on the DIAG's device) |
| eddy probe | `endstop eddy-probe="eddy"` | `EddyProbe` |

Built on the same mechanism: **Z tilt** (`ztilt.rs`: probe at three or more
points, compute each Z motor's correction, move the motors individually,
repeat, home Z again) and **bed mesh** (`mesh.rs`: probe a grid, then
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

* **Device.** The host computes the chip's register values from the printer
  config and sends them (`kiseki/eddy-probe/cfg`). A thread-mode task
  (the LDC1612 task `kiseki_fw_support::ldc1612_task`, shared by the STM32
  and RP2040 images; per-chip seams in `ldc1612.rs` and `i2c_bus.rs`) polls the chip and timestamps every
  conversion. fw-core (`probe.rs` in fw-core, the link core) publishes the
  latest sample in a sequence-locked cell and batches samples for the host on
  request. The motion core's trigger check compares the raw reading with a
  raw threshold. The device never converts to frequency or height. An error
  flag or a stale sample while armed stops the group and latches a fault
  (`EddyProbeError`, `EddyProbeStale`), so a dead probe cannot let the nozzle reach
  the bed.
* **Host.** `kiseki_machine::probe` converts readings to frequency and, with
  a calibration, to height. Calibration (`eddy-probe-calibrate`) is a guided
  procedure: the user moves the nozzle down to the bed with `force-move`
  (any distance, no limit), then the machine lifts to the top of the calibration
  range and samples frequency at every height on the way down, fits the map and
  writes `<printer>.eddy-probe.kdl` next to the config. The daemon runs
  the same procedure as a session of typed `eddy.*` requests (chapter 9). Homing picks the raw
  threshold for the configured trigger height from that map, then takes Z
  from a stationary averaged reading after the stop.
* **Approach bounds.** Probe homing refuses an implausible
  starting reading (already near the bed, or no signal), moves down in
  one continuous triggered move until the reading enters the calibrated
  range (trigger at the range entry height), then in checked steps of at
  most 1 mm with a read between them; with Z unhomed the bound is the Z
  travel (user decision 2026-12-02), so a probe that never
  triggers can drive the nozzle into the bed: the accepted trade-off
  (`docs/eddy-probe.md` "Approach bounds").
* **Probe on its own device.** The Eddy USB is an RP2040 board with no
  motors (`fw/kiseki-fw-rp`); its trigger reaches the Z motors on the
  mainboard through the host relay above. Z homes this way on the
  simulator; through the relay on the Ender 3 it ran with the stepped
  approach (40 of 40 at 3 mm/s and 20 of 20 at 5 mm/s after the per-device
  clock limit and the at-rest stop fix; earlier runs faulted 2 of 9 and 1 of
  16; the disarm order that left that gap is fixed on the simulator,
  ksk-38qu, not yet confirmed on hardware); the continuous approach is simulator only (chapter 12;
  [`docs/rp2040.md`](../rp2040.md)).
* **Bus choice.** The probe's I2C bus pins are chosen when the firmware is
  built (`KISEKI_EDDY_PROBE`, or a board-level `eddy-probe` as on the Eddy
  USB); the config names the bus too and the device refuses a bus it was
  not built for. The bus clock (400 or 100 kHz) and the MCU's internal
  pull-ups are settings of the `i2c-bus` node, sent by the host and applied
  by the device at run time; they are in no image and no build hash
  (power-on default 400 kHz, pull-ups off).

The reading drifts with temperature and nothing compensates for it yet. The
model, the latency budget and every chip fact with its datasheet reference
are in `docs/eddy-probe.md`.

## Where the tests are

| what | where |
|---|---|
| device: groups, triggers, filter, keepalive, idempotent and stale stops | `crates/kiseki-fw-core/src/tests_groups.rs`, `tests_eddy_probe.rs` |
| two simulated devices with drift and link delay: local and relayed paths, reference against simulator ground truth, keepalive loss, races | `crates/kiseki-host/tests/triggered.rs` |
| the relay over real link types (ptys; virtual CAN opt-in) | `crates/kiseki-host/tests/triggered_links.rs` |
| homing outcomes on whole simulated printers | `crates/kiseki-machine/tests/motion.rs`, `single_approach.rs`, `sensorless.rs`, `stall_tune.rs`, `probe.rs`, `ztilt.rs`, `mesh.rs` |

## Invariants

| invariant | why |
|---|---|
| the reference is the position at the trigger tick, from the mirror | stop latency then affects overshoot only |
| a stop is idempotent per (group, sequence) | stops are repeated and may arrive by several paths |
| a member motor cannot start before its group can stop it | a keepalive of zero must not disable the protection |
| motors of one group on one device stop on the same motion tick | a gantry on several motors stays level |
| every exit path of a triggered move disarms | a leftover arming would block the next move |
| a probe error or stale sample while armed stops the group | a silent probe must fail safe |
