# Triggered stops: homing and probing

Status: **IMPLEMENTED for the local and host-relayed paths, proven on the
simulator only** (2026-11-26). Not implemented: the CAN stop broadcast (bean
blt-q5qq), the STM32 firmware side (blt-omot), sampled-sensor thresholds
(blt-bt37), decelerating stops. Tracked in bean `blt-fy93`. The section "As
implemented" below is the reference; the earlier sections are the design
rationale.

A triggered stop is a move that ends early when a sensor condition becomes true.
Homing, probing, sensorless homing and filament-runout stops are all this.

## The hard case

A flying-gantry CoreXY has four Z motors on one device (the mainboard) and the Z
sensor on another (the toolhead, on CAN). The sensor triggers on the toolhead; the
Z motors on the mainboard must stop. Two things matter, and they are different:

1. **Accuracy of the reference.** Z=0 must be where the gantry was *when the sensor
   triggered*.
2. **Overshoot.** How far the gantry travels after the trigger before it stops.

## Key idea: the reference is the trigger instant, not the stop position

The proposal does not define Z=0 as "where the motors ended up". It defines it as
"where the motors were at the trigger tick":

* The sensor device latches its own tick counter at the instant of the trigger.
* The host converts that tick to each motor device's tick through the clock models.
* The host already holds a bit-exact copy of every segment each motor ran, so it
  computes each motor's exact position at that tick. No step history is needed on
  the device.
* The motors' actual stop position is read back afterwards. The difference is the
  overshoot, which is known exactly and simply becomes part of the current position.

So overshoot does **not** move the reference. The reference error is
`clock sync error x speed`: at the 25 us placeholder target and 5 mm/s that is
0.125 um. This holds no matter how long the stop takes.

Overshoot still matters **physically**: a nozzle pressed into the bed, a probe
driven past its range, a gantry pushed into its end stop. That is why the stop
must also be as fast as we can make it.

## Stopping fast

### Stop groups

A stop group is a numbered set of motors, possibly on several devices, plus one or
more trigger sources. The host sets it up before the move:

* On each motor device: "motors M belong to group G, arming sequence S".
* On the sensor device: "watch resource R for condition C from tick T; when it
  becomes true, fire group G, sequence S".

The sequence number makes every later message idempotent: a device acts on the
first stop it sees for (G, S) and ignores repeats.

### What happens at the trigger

On the sensor device, in the same interrupt or motion tick that sees the condition:

1. Latch the trigger tick.
2. Stop any of **its own** motors that are in the group, immediately.
3. On CAN, send a **stop broadcast** frame: a fixed high-priority identifier that
   every device on the bus receives, carrying group, sequence and source. It is
   sent several times, since a broadcast has no acknowledgement of its own.
4. Send a `Triggered { group, seq, tick }` message to the host on the normal link.

On each motor device, a stop for an armed (G, S) halts those motors **immediately,
with no deceleration**, ends their streams in a "stopped by trigger" state (not a
fault), discards their queues, and records the stop tick. The host then reads the
positions.

Motors of one group on one device stop on the same motion tick. The four Z motors
of the flying gantry therefore stop together and the gantry stays level.

### The three paths a stop can take

All three are active at once; whichever arrives first wins and the rest are ignored.

| Path | When it applies | Expected delay (estimate, not measured) |
|---|---|---|
| **Local** | sensor and motors on the same device (endstop on the mainboard, sensorless homing) | within one motion tick, about 50 us |
| **CAN broadcast, received directly** | motor device is on the same CAN bus as the sensor device, **including a mainboard acting as the USB-CAN bridge** | about 0.15 to 0.4 ms: wait for a frame already on the wire, send ours, act within one motion tick |
| **Through the host** | always (decided: halts go through the host) | about 1 to 3 ms typical, with no hard upper bound, since it crosses Linux |

The bridge case is the important one. The common layout for the flying-gantry
printer is a mainboard that bridges USB to CAN, with the toolhead on that bus. The
mainboard forwards CAN frames to the host, so it sees the stop broadcast itself
and can act on it directly. The host is not in the stop path at all.

At 5 mm/s, 0.4 ms is 2 um of overshoot and 3 ms is 15 um. At 20 mm/s they are
8 um and 60 um.

If the motor device is not on the sensor's bus (toolhead on CAN through a separate
adapter, mainboard on its own USB cable), only the host path exists. The host
handles the relay on its print-time threads, never in Python. Users who need a
faster stop in that layout can wire the sensor signal to a mainboard pin, which
turns it into the local path.

### If the trigger never comes

* **End of travel.** The homing move is an ordinary stream planned to rest with a
  maximum distance. If it finishes without a trigger, the result is "not triggered"
  and nothing faults.
* **Sensor device lost.** While a group is armed, the sensor device sends a small
  "still armed" broadcast at a fixed interval, and the host relays it to devices
  that cannot hear the bus. A motor device that misses it for a set time stops the
  group and raises a fault. Without this, a toolhead that resets mid-probe would
  let the gantry drive into the bed.
* **Already triggered when armed.** Reported at once as its own result, so homing
  can back off and retry.

## Deliberately left out for now

* **Decelerating stop.** Immediate stop gives the least overshoot and is safe at
  homing speeds. A ramped stop for high-speed triggers can be added as a parameter.
* **One group split across devices stopping at the same instant.** Devices would
  stop at slightly different times, by the difference in path delay. An "all stop
  at trigger time plus a fixed delay" scheme would fix it, at the cost of more
  overshoot. Not needed while a gantry's motors share a device.
* **Device-repeated motion until a trigger** (as Prunt does). A stream with a
  maximum distance covers homing without a new motion primitive.
* **CAN FD or a dedicated stop wire** as further accelerators.

## As implemented

Code: `bullet-proto` (types), `bullet-fw-core/src/{lib,groups}.rs` (device),
`bullet-host/src/relay.rs` (relay hub), `bullet-host/src/trigger.rs`
(triggered move), `bullet-sim` (inputs), tests `bullet-fw-core/src/tests_groups.rs`
and `bullet-host/tests/triggered.rs`. Protocol 4.

### Wire

| message | kind | body | size (worst, with header) |
|---|---|---|---|
| `bullet/group/join` | request -> `Result<(), GroupError>` | `GroupJoin { group: GroupRef { group, seq }, motors: u8 mask, keepalive_ticks: u32 }` | 11 B |
| `bullet/trigger/arm` | request -> `Result<ArmAck { tick }, GroupError>` | `TriggerArm { group, condition: TriggerCondition, alive_ticks: u32 }` | 18 B |
| `bullet/group/disarm` | request -> `DisarmAck { triggered, stopped }` | `GroupRef` | 5 B / 16 B |
| `bullet/group/stop` | topic host -> device | `GroupRef` | 5 B (one CAN frame) |
| `bullet/group/alive` | topic host -> device | `GroupRef` | 5 B |
| `bullet/trigger/fired` | topic device -> host | `Triggered { group, tick }` | 10 B |
| `bullet/trigger/alive` | topic device -> host | `GroupRef` | 5 B |
| `bullet/group/ended` | topic device -> host | `GroupStopped { group, tick, cause: LocalTrigger \| StopMessage \| KeepaliveLost }` | 11 B |

`TriggerCondition::Digital { input, level, min_ticks }` is the only condition.
It is an enum so a sampled-sensor threshold is one more variant (blt-bt37).
The trigger tick is the first tick of the run at `level` that lasted
`min_ticks`, so a debounce filter does not move the reference. There is no
`from_tick`: the trigger is armed just before the move and watched from then.

`GroupError`: `NoSuchMotor`, `NoSuchInput`, `MotorInOtherGroup`, `NoSlot`,
`AlreadyTriggered`, `Faulted`. New: `EnqueueError::GroupStopped`,
`FaultSource::Group(g)`, `FaultCode::KeepaliveLost`, `Capabilities::{inputs,
groups}`.

### Device (fw-core)

* `MAX_GROUPS` = 2 slots. A slot holds one arming (G, S): member motor mask,
  keepalive timeout and deadline, optional trigger, stop record. Joining or
  arming a group id that holds another seq replaces the old arming. A local
  group (trigger and motors on one device) is one slot.
* **Inputs**: `Pins::input_count()` and `Pins::read_input(i)`, both with
  default implementations (no inputs), so existing HALs keep compiling.
* **Trigger check**: `run_groups` runs in `poll` right after the motion
  samples due at `now`. Per slot: one input read, a compare, the filter. No
  allocation, constant work. On a chip this is part of the motion tick (timer
  interrupt, bean blt-dram). A local trigger stops the member motors in that
  same call, so they emit no sample after the trigger tick; all member motors
  stop in one loop, so on the same motion tick.
* **Stop** (local trigger, `group/stop`, or keepalive expiry): once per
  arming; repeats and stops for any other (G, S) are ignored. Member motors
  stop where they are (no deceleration), queues are discarded, the stop tick
  and cause are recorded and reported in `group/ended`. Not a fault. Motors
  outside the group are untouched. A member of a stopped group rejects new
  streams with `GroupStopped` until disarm, so a stream start that arrives
  after the trigger (fast trigger, slow queuing) cannot run.
* **Keepalive**: `keepalive_ticks > 0` on join arms a deadline; every
  `group/alive` for that (G, S) renews it. Expiry stops the group with cause
  `KeepaliveLost` and raises a `KeepaliveLost` `StopMotion` fault (latched;
  stops every motor of that device). The sensor device sends `trigger/alive`
  every `alive_ticks` while armed (also after firing, until disarm); a send
  that does not fit the outbox is retried, never burst.
* `AlreadyTriggered`: arm reads the input once; if it is already at `level`
  nothing is armed. (A glitch at that instant also reports it.)
* `disarm` returns the trigger tick and stop record and frees the slot; a
  late stop after disarm is ignored. `Halt` disarms every slot.
* Reports (`trigger/fired`, `group/ended`, alive) go out before faults and
  are retried until the outbox accepts them.

### Host

* `relay::Hub`: one reader thread per device link (`bullet_link::SplitLink`).
  The reader checks each datagram's key; for a `trigger/fired` from the
  route's source device it writes the prebuilt `group/stop` to every target
  link directly, then passes the message on; `trigger/alive` becomes the
  prebuilt `group/alive` and is not passed on. Routes are installed between
  join and arm and removed at disarm. Every relayed stop is logged with
  receive and send instants (`relay_log`). No planner, object model or
  Python on this path. RT scheduling of the readers: bean blt-nwdg.
* `trigger::run(&TriggeredMove, &mut [Device], Option<&Hub>)`:
  1. reads each member motor's position (must be idle) and builds its mirror;
  2. joins every motor device (keepalive only on devices other than the
     sensor's), installs the route, arms the trigger;
  3. queues the whole move on every member with one host start instant
     (`lead`, default 100 ms). The move must fit the queue (at most
     `queue_depth` segments; a homing move is 3; longer moves: blt-em7r);
  4. waits for the trigger and a stop report from every motor device, a
     fault, or the planned end plus `settle` (50 ms) with all members idle;
  5. disarms every device whatever happened; the disarm acks are the
     authoritative trigger and stop ticks; a device that does not answer is
     listed in `unreachable`;
  6. reads every member's final position and checks it bit-exactly against
     the mirror.
* Result `TriggeredReport`: `outcome` (`Triggered`, `NotTriggered`,
  `AlreadyTriggered`, `Fault(f)`), the sensor's trigger tick, per motor the
  trigger tick converted to its device, the position at that tick from the
  mirror (the reference), the final position, the overshoot, and per motor
  device the stop tick, cause and measured latency (stop tick minus
  converted trigger tick, in host seconds).
* Conversion: sensor tick -> host instant (sensor clock model) -> motor
  device tick (its clock model). Position at tick t is the position after
  every sample at or before t.
* A group spanning devices without a hub is rejected.
* Keepalive defaults (PROPOSED): **10 ms interval, 50 ms timeout**
  (`trigger::Keepalive`). Converted to device ticks with each device's fitted
  rate. 50 ms bounds the extra travel after a lost sensor device or host to
  about 0.5 mm at 10 mm/s; five missed intervals before a false stop, which
  with RT relay threads should need a host stall well beyond normal
  scheduling jitter. To be revisited with hardware measurements.

### Halt is not "stop group 0"

The sketch proposed `Halt` as "stop group 0, every motor". Kept separate:
`Halt` is a request/response that also discards pin schedules and must work
without any arming; folding it into groups would make group 0 a special case
in every group path. `Halt` now additionally disarms all groups.

### Simulator and tests

* `bullet-sim`: 2 inputs per device, `InputSource::Level` or
  `InputSource::Motor` (high when a motor of this or another sim device has
  emitted at least / at most N microsteps). The first high read records
  ground truth (`input_truth`): sensor tick, the motor device's tick at the
  same instant, the motor's microsteps. `SimHandle::mute` makes a device
  vanish from its link while it keeps running.
* `MemLink::delay_handle` injects a per-direction delay.
* `tests/triggered.rs` (two sim devices at +75 and -120 ppm, 0.25 time scale,
  symmetric 1.5 ms and 1.0 ms links): local trigger (stop tick = trigger
  tick, zero overshoot, both members same sample, outside motor undisturbed);
  relayed trigger (latency vs injected 2.5 ms, overshoot = latency x speed,
  reference vs ground truth, duplicate and stale stops after disarm);
  end of travel; already triggered; sensor device vanishing; host relay
  loss; trigger at the first microstep; trigger racing the end of travel;
  spanning group without hub. fw-core unit tests cover filter, slots,
  idempotence, stale seq, keepalive renewal and expiry, outbox-full retries,
  halt, trigger before stream start, stopped-group stream rejection.
* Measured on the simulator (not hardware): reference error 0 µsteps against
  ground truth, cross-device tick error up to about 100 µs host time (25 µs
  device time); relayed stop latency 2.52 to 2.66 ms with 2.5 ms injected
  (host relay itself 2 to 15 µs); overshoot 13 µsteps at 20 kµsteps/s device
  speed, matching latency x speed.
* Finding: an asymmetric link delay biases the clock offset by half the
  asymmetry (round trips cannot see it), and that bias enters the reference
  directly: a 1.5 ms / 1.0 ms link gave a 250 µs error. Real USB/CAN paths are
  close to symmetric, but this is the dominant error term to watch on
  hardware.

### Not verified

Nothing here ran on hardware. Real-link relay needs `SplitLink` for serial
and CAN (blt-c2gb). Latency numbers are simulator numbers with injected
delay, not USB frame scheduling.

## The host-relayed path is a first-class case

The first printer this must work on has the toolhead on CAN and the mainboard on
its own USB serial link. The mainboard cannot hear the CAN bus, so every stop and
every keepalive for its Z motors goes through the host. This path therefore has to
be good, not just a fallback:

* **A dedicated relay in the host's print-time domain.** When a group is armed the
  host builds a relay table: "a `Triggered` or `alive` for (G, S) from device A goes
  out as `group/stop` or a keepalive renewal to devices B, C". The link reader
  thread acts on that table directly. It does not go through the planner, the
  object model or Python.
* **Real-time scheduling** for the link threads, so a busy host does not add
  milliseconds.
* **Prebuilt messages.** The stop message for each member device is encoded at arm
  time, so the relay is one read and one write.
* **Measured, not assumed.** Both devices timestamp: the sensor device reports the
  trigger tick and the motor device reports the stop tick. Every triggered move
  therefore yields its own stop latency for free. The host records it, exposes it,
  and can warn when it exceeds a configured limit.

Expected delay is about 1 to 3 ms (estimate): USB full-speed transfers are
scheduled in 1 ms frames at both the CAN adapter and the mainboard, plus host
scheduling. At 5 mm/s that is 5 to 15 um of travel after the trigger. The
reference is unaffected.

Where that is too much, the options are a slower final approach, or wiring the
sensor signal to a mainboard input so the stop is local.

## Decided (2026-11-26)

* **The reference is the position at the trigger tick.** Overshoot is a physical
  concern only.
* **Immediate stop with no deceleration** is the only mode to begin with.
* **The keepalive is mandatory for any armed group that spans devices.** A group
  whose sensor and motors are all on one device does not need one.
* **The host-relayed path must be designed as a primary path**, since the first
  target printer has no shared bus between sensor and motors.

## Open questions

1. Latency targets: what travel after the trigger is acceptable at what probing
   speed? The measured stop latency on real hardware will inform this.
2. Keepalive interval and timeout: PROPOSED 10 ms / 50 ms (see "As
   implemented"); to be confirmed with hardware measurements.
