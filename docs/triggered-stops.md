# Triggered stops: homing and probing

A triggered stop is a move that ends early when a sensor condition becomes
true. Homing, probing, sensorless homing and the eddy travel guard are all
this. [dev/08-triggered-stops.md](dev/08-triggered-stops.md) explains the
idea and the flow; this doc is the reference for the rules, the wire, the
host's triggered move and the relay. Built: the local and host-relayed
paths. Not built: the CAN stop broadcast and decelerating stops.

Code: `kiseki-proto` (types), `kiseki-fw-core/src/{lib,groups}.rs`
(device), `kiseki-host/src/relay.rs` (relay hub),
`kiseki-host/src/trigger.rs` (triggered move); tests
`kiseki-fw-core/src/tests_groups.rs`, `kiseki-host/tests/triggered.rs`,
`kiseki-host/tests/triggered_links.rs`.

## Decisions (2026-11-26)

- **The reference is the position at the trigger tick**, not where the
  motors stopped. Overshoot is a physical concern only.
- **Immediate stop with no deceleration** is the only mode.
- **The keepalive is mandatory for any armed group that spans devices.** A
  group whose sensor and motors are on one device needs none.
- **The host-relayed path is a primary path**: the first target printer
  had the toolhead on CAN and the mainboard on its own USB link, so every
  stop and keepalive for the mainboard's motors goes through the host.

## The reference is the trigger instant

The hard case: a flying-gantry CoreXY with four Z motors on the mainboard
and the Z sensor on the CAN toolhead. Two things differ: the **accuracy of
the reference** (Z=0 is where the gantry was when the sensor triggered)
and the **overshoot** (travel after the trigger).

- The sensor device latches its own tick at the trigger.
- The host converts that tick to each motor device's tick through the
  clock models.
- The host holds a bit-exact mirror of every segment each motor ran, so it
  computes each motor's exact position at that tick; no step history on
  the device. Position at tick t is the position after every sample at or
  before t. Each stream's start is kept as the extended (non-wrapping)
  tick the clock model gave when it was queued; the trigger and stop
  ticks, which are recent, are extended near now. A move of any length
  (longer than half the 32-bit tick wrap: 214 s at 10 MHz, 268 s at
  8 MHz) is placed right.
- The motors' stop position is read back; the difference is the overshoot,
  known exactly, and becomes part of the current position.

So overshoot does not move the reference. The reference error is `clock
sync error x speed`, however long the stop takes.

**Link asymmetry is invisible to the clock fit.** The host takes the
round-trip midpoint as the instant of the device's reading. If a link's
two directions have different delays, the estimate is off by half the
difference, the fit residuals stay small, and the offset goes straight
into the reference (1.5 ms down / 1.0 ms up gives about 250 µs in the
simulator). The uncertainty the host reports covers residuals, jitter and
model age, not this; a test asserts the bias appears and is not covered.

Overshoot still matters physically (a nozzle pressed into the bed), which
is why the stop must also be fast.

## Stop groups

A stop group is a numbered set of motors, possibly on several devices,
plus a trigger source. Before the move the host joins each motor device
("motors M belong to group G, arming S") and arms the sensor device
("watch input R for condition C; when true, fire (G, S)"). The sequence
number makes every later message idempotent: a device acts on the first
stop for (G, S) and ignores repeats.

At the trigger, in the motion tick that sees the condition, the sensor
device latches the tick, stops its own member motors at once, and sends
`Triggered` to the host. A motor device that gets a stop for an armed
(G, S) halts those motors immediately (no deceleration), ends their
streams as "stopped by trigger" (not a fault), discards their queues and
records the stop tick. Members on one device stop on the same motion tick,
so a gantry stays level.

### Stop paths

| path | applies | delay (estimate) |
|---|---|---|
| local | sensor and motors on one device (endstop on the mainboard, sensorless homing) | within one motion tick |
| through the host | always | about 1 to 3 ms typical, no hard bound (crosses Linux and USB frame scheduling) |
| CAN broadcast received directly | not built (`0x000` is reserved for it) | |

On a bridge mainboard the relayed path crosses the mainboard's thread mode
twice (forwarding the toolhead's frame, handling the relayed stop). On an
image with driver socket lines a socket transaction holds thread mode for
up to 0.46 ms (read) or 0.81 ms (write) ([tmc2209.md](tmc2209.md) "Socket
lines"); the motion tick is never held, so the local path is unaffected,
but a received stop, the `Triggered` report and the device's part of a
relay can wait that long. The only socket reads during a triggered move are
`STALLGUARD_TUNE`'s, and only when every motor of the axis is on the DIAG's
device (a local stop).

On a UART mainboard (the Sovol SV06 ACE: probe on the USB toolhead, Z
motors on the UART board) the relayed stop and the relayed alives also
cross the UART: the frame's time on the wire (about 0.5 ms for a stop at
250 000 baud), the device's read latency (one character time after the
frame's end, the idle line waking the receiver; at most 1 ms, its
backstop timer, under continuous traffic) and whatever the host sent to that board just before, which waits
on the wire ahead of them (25 bytes per ms at 250 000 baud). During a
probing move that is a few segments of the move itself; a backlog of 1
KiB would add 41 ms, within the keepalive's 50 ms only just, and a lost
keepalive is a safe stop (`KeepaliveLost`).

Where the relayed latency is too much: a slower final approach, or the
sensor wired to a mainboard input so the stop is local.

### If the trigger never comes

- **End of travel**: the move is an ordinary stream planned to rest with a
  maximum distance; finishing without a trigger is "not triggered", no
  fault.
- **Sensor device or host lost**: while armed, the sensor sends an alive
  at a fixed interval, relayed by the host; a motor device that misses it
  for the keepalive timeout stops the group and faults. Without this a
  toolhead that resets mid-probe would drive the gantry into the bed.
- **Already triggered when armed**: reported at once as its own result.

### Left out

- Decelerating stops (the eddy travel guard stops immediately at probing
  and travel speeds and unhomes X/Y after a stop above a keep-homed speed
  instead).
- One group split across devices stopping at the same instant (not needed
  while a gantry's motors share a device).
- Device-repeated motion until a trigger: a stream with a maximum distance
  covers homing.

## Wire

| message | kind | body | worst size |
|---|---|---|---|
| `kiseki/group/join` | request -> `Result<(), GroupError>` | `GroupJoin { group: GroupRef { group, seq }, motors: u8 mask, keepalive_ticks: u32 }` | 11 B |
| `kiseki/trigger/arm` | request -> `Result<ArmAck { tick }, GroupError>` | `TriggerArm { group, condition, alive_ticks: u32 }` | 18 B (20 B with a probe condition) |
| `kiseki/group/disarm` | request -> `DisarmAck { triggered, stopped, max_lag }` | `GroupRef` | 5 B / 21 B |
| `kiseki/group/list` | request -> `GroupList` | `()` | |
| `kiseki/group/stop` | topic host -> device | `GroupRef` | 5 B (one CAN frame) |
| `kiseki/group/alive` | topic host -> device | `GroupRef` | 5 B |
| `kiseki/trigger/fired` | topic device -> host | `Triggered { group, tick }` | 10 B |
| `kiseki/trigger/alive` | topic device -> host | `GroupRef` | 5 B |
| `kiseki/group/stopped` | topic device -> host | `GroupStopped { group, tick, cause, alives: u16, last_alive, deadline }` | 24 B |

- `TriggerCondition::Digital { input, level, min_ticks }`: the trigger
  tick is the first tick of the run at `level` that lasted `min_ticks`, so
  debouncing does not move the reference. The trigger is watched from the
  arm on.
- `TriggerCondition::Probe { probe, above, threshold, count }`: an eddy
  probe's raw DATA past a threshold for `count` consecutive samples, the
  trigger tick being the run's first sample; an error or stale sample
  while armed stops the group (`StopCause::EddyProbeFault`) and latches a
  `StopMotion` fault ([eddy-probe.md](eddy-probe.md)).
- `TriggerCondition::LoadCell { load_cell, tare, direction, threshold,
  limit, count }`: the sampled-sensor threshold on a load cell. The
  filtered value (median of the last three readings) minus `tare`, signed
  by `direction` (positive, negative or either), at or past `threshold`
  for `count` consecutive samples; the trigger tick is the run's first
  sample. While armed, a filtered value `limit` or more from the tare
  either way, a failed reading or a stale sample stops the group
  (`StopCause::LoadCellFault`) and latches a `StopMotion` fault
  (`LoadCellForceLimit`, `LoadCellError`, `LoadCellStale`;
  [load-cell.md](load-cell.md)). As for the eddy probe, the trigger tick
  is a sample's tick, so the host's late-steps rule counts the sensor's
  own device.
- `StopCause`: `LocalTrigger`, `StopMessage`, `KeepaliveLost`, `Disarm`,
  `EddyProbeFault`, `LoadCellFault`.
- `GroupError`: `NoSuchMotor`, `NoSuchInput`, `MotorInOtherGroup`,
  `NoSlot`, `AlreadyTriggered`, `GroupBusy`, `AlreadyJoined`,
  `AlreadyArmed`, `MotorBusy`, `BadParameter`, `Faulted`,
  `InputNotConfigured`, `NotConfigured`, `Unavailable`,
  `EddyProbeNotReady`, `Grouped` (a joined motor group's non-leader),
  `LoadCellNotReady`. Also
  `EnqueueError::{GroupStopped, GroupNotArmed}`, `FaultSource::Group(g)`,
  `FaultCode::KeepaliveLost`, `Capabilities::{inputs, groups}`.

## Device (fw-core)

- `MAX_GROUPS` = 2 slots. A slot holds one arming (G, S): member mask,
  keepalive timeout and deadline, optional trigger, stop record. A local
  group is one slot.
- **Arming rules** (refused, never silently replaced): another seq on a
  group id the device holds is `GroupBusy`; a motor in any other arming is
  `MotorInOtherGroup`; a motor with a stream is `MotorBusy`. A join of the
  same (G, S) whose slot is left over stopped or fired resets it. Any other
  second join of a live arming is `AlreadyJoined` (so it cannot change the
  keepalive of moving motors); a second arm is `AlreadyArmed`; arming a
  trigger on a leftover slot is `GroupBusy`. `group/list` reports the
  armings held, so the host can disarm leftovers.
- **Motor groups** (`docs/proposals/motor-groups-proposal.md`, slice 2): a member of
  a joined motor group other than its leader cannot join a stop group
  (`GroupError::Grouped`); a stop group names a joined group by its
  leader, and stopping the leader stops the group's one stream (every
  member on the same sample). A join or split of a motor group is refused
  while a member is in a stop group (`MotorGroupError::Busy`; the leader
  may be in one for a join).
- **Parameter bounds** (`BadParameter`): `keepalive_ticks`, `alive_ticks`
  and `min_ticks` below 2^31 (signed wrapping differences); a nonzero
  `alive_ticks` at least 1 ms of device ticks, so the link cannot be
  flooded.
- **Start gate** (`GroupNotArmed`): a member takes no stream start until
  its group can stop it: with a keepalive only after its first
  `group/alive`, without one only once the trigger is armed on this
  device. So a keepalive of 0 cannot disable the mandatory keepalive of a
  remote-triggered group: such motors cannot move. The keepalive deadline
  runs from the first alive, so slow arming of several devices cannot
  false-fault.
- **Trigger check**: `run_groups` runs in the fast path of `Device::tick`
  (every motion tick, in the motion interrupt on the STM32) right after the
  motion samples, and the group reports and faults go out from the same
  fast path. Per slot: one input read, a compare, the filter; constant
  work. A local trigger stops the members in that call, so they emit no
  sample after the trigger tick. A trigger and a keepalive expiry in the
  same tick: the trigger wins.
- **Stop** (local trigger, `group/stop`, keepalive expiry): once per
  arming; repeats and stops for other (G, S) are ignored. Members stop
  where they are, queues are discarded, tick and cause are recorded and
  reported in `group/stopped`. Not a fault; motors outside the group are
  untouched. A member of a stopped group refuses new streams with
  `GroupStopped` until disarm.
- **Keepalive**: every `group/alive` for (G, S) renews the deadline to
  its arrival tick (stamped by the link before decoding) plus the
  keepalive. Expiry stops the group with cause `KeepaliveLost` and latches
  a `KeepaliveLost` `StopMotion` fault (stops every motor of the device).
- **What the device saw** (for diagnosing an expiry): `group/stopped`
  carries the alives the arming took (saturating), the arrival tick of the
  newest and the deadline in force when the motors stopped (both 0 with
  none). It leaves before the fault record (M's datagrams before the fault
  records in L's transmit path). An alive for an arming the device does
  not hold is counted (`alive_unmatched` of `kiseki/link/stats`,
  [protocol.md](protocol.md)). At an expiry the motion core calls the
  board's `Clock::keepalive_lost` hook; the STM32 firmware logs one
  warning with the arming's numbers, the expiry tick and the link's
  receive counters ([fw/README.md](../fw/README.md) "UART link").
- **The host's account**: the client keeps the newest `group/stopped`
  with cause `KeepaliveLost`; when the machine faults it reads that
  device's `kiseki/link/stats` and writes one message to stderr and as
  one warning event: a short first line and one indented line per fact
  (`docs/development.md` "CLI messages"):

  ```text
  device `main`: keepalive lost on group 1 seq 9
    alives taken this arming: 44
    last alive: 50.0 ms before the stop, deadline 50.0 ms after it
    device line errors: overrun 0, framing 0, noise 0, parity 0
    device receive ring overruns: 0
    device frames: dropped 0, refused 0, alives for no arming 0
    device receive task longest stall: 0.0 ms since the previous counter read
    relay in from `tool`: 44 alives, longest gap 10.1 ms, last 50.6 ms before the report
    relay reader of `tool`: longest gap 10.1 ms
    relay out to `main`: 44 alives, longest gap 10.1 ms, last 50.6 ms before the report
    relay out to `main`: longest read-to-written 0.0 ms, longest priority write 0.0 ms
    relay reader of `main`: longest gap 223.0 ms
  ```

  A last alive one keepalive before
  the stop with clean counters means no alive for this arming reached the
  motion core in that time: lost before the device, or the receive task
  did not run (the stall); alives for another (G, S) show as alives for
  no arming, frames lost on the line or in the framing in their counters.
  The stall is the device's `rx_gap_max` (time between two reads of its
  receive ring; an idle line does not count), read when the line is
  written, so it can include the fault's own traffic.
- **The relay's part** is captured by the motor device's reader thread
  when it reads that `group/stopped` (before the fault is handled), per
  arming: the `trigger/alive` messages read from the trigger's device
  (count, longest gap between two, how long before the capture the last
  one was read); per motor device the alives written (count, longest gap
  between two write ends, the last one), the longest time from a
  `trigger/alive` read to the end of the `group/alive` write it caused,
  and the longest single priority write (time inside the write call, any
  stop or alive on that link); and each link reader's longest gap between
  two reads that returned data (an idle device counts too). The link
  maxima start at the route's install. The telemetry shows the same
  maxima per snapshot interval ([monitor.md](monitor.md)
  `devices[].link`).
- **After firing the sensor stops sending alive** and repeats `Triggered`
  at the alive interval until disarm, so a motor device hears nothing but
  stops from a fired group: if every stop is lost, its keepalive expires.
  Sends that do not fit the outbox are retried, never burst.
- `AlreadyTriggered`: arm reads the input once; if it is already at
  `level` nothing is armed.
- **Disarm while moving is a stop** (cause `Disarm`, reported only in the
  ack): a host that gives up on a move cannot leave it running. Disarm
  returns the trigger tick and stop record and frees the slot; a late stop
  after it is ignored. `Halt` disarms every slot. `Halt` stays its own
  request rather than "stop group 0": it also discards pin schedules and
  must work without any arming.

### Late motion ticks (K-793)

A late motion tick evaluates at most `CATCH_UP` = 2 samples per motor
([motion.md](motion.md) "Catch-up and the due rule"), so after a long hold
the steps put out trail the device clock. The input is read at the tick's
`now`, when the physical position is the one stepped out so far.

- **The trigger tick is the tick of the stepped-out position.** When the
  condition is first seen the device takes the largest step lag of the
  arming's members on this device that are still behind after this tick's
  motion pass (`now - last_sample`, which happens only at the catch-up
  cap) and stamps `min(now, earliest last_sample of the lagging members)`.
  The host's `read_back` then gives exactly the samples that motor put
  out. A member behind by less gets a reference short by at most its
  catch-up (inside the motion-tick quantisation); a member not behind at
  all (another sample grid) gets one up to the whole lag short, which
  needs an unusual move and is not refused. `min_ticks` still runs on
  observation ticks.
- **On-time ticks change nothing**: a motor is behind only when the cap
  was hit.
- **Timed output**: a motor behind by less than the lead has played
  exactly the mirror at `now` (lag 0); behind by more, every placed step is
  due by `now` and the stamp is `last_sample`.
- **Eddy-probe trigger**: its tick is a sample's tick, earlier than the
  motion tick that sees it; the device shifts it by the current lag, exact
  only if the lag was the same then. So the host refuses an eddy
  trigger's reference after a lag past the bound, on its own device too.
- **No members on the trigger's device**: nothing to shift.
- **Lag report.** Every device records per arming the largest step lag of
  its members over every motion tick while it holds the arming, taken at
  the tick's scheduled time (`tick_time`, so the intake's time does not
  inflate it), and reports it in `DisarmAck::max_lag` (0 when every tick
  kept up). The disarm ack is used because the host requests it from every
  device after every move, it is a reply (never lost silently), and it
  covers the whole move. On hardware the reported lag can be smaller than
  the stamp's by under one motion tick plus the intake.
- **Host refusal.** The host cannot correct a lag on another device (it
  assumes that device stepped on schedule). `trigger::run` sets
  `TriggeredReport::late_steps` when the trigger fired and a device
  reported `max_lag` above `LATE_STEPS_MOTION_TICKS` = 2 of its motion
  ticks, counting a device only where the stamp cannot account for its
  lag: every motor device other than the sensor's; the sensor's own for an
  eddy trigger; the sensor's own when the move also has motors on another
  device. The bound is the quantisation the reference already has (one
  motion tick on each device). Homing (also sensorless) and the switch
  probe refuse with the lag in the message ("... ran late during the move
  ...: home again" / "probe again"); any lag above 0 is in
  `TriggeredReport::step_lags` and logged to the daemon's stderr. Moves
  that take no reference from the trigger ignore it (eddy Z homing, the
  eddy travel guard, the sensorless stall check).
- User decision: [decisions.md](decisions.md) "Safety: motors" (K-793).
  Whether a lag should stop motion outside triggered moves is not
  decided.

### Precisely timed step output

With precise-interrupt, precise-ring, precise-dma or precise-pio steps a
triggered stop lets the steps already placed play out, as every ordinary
stop does: the motor travels up to the two-tick lead past the trigger
sample compared with the burst output. On the RP2040's precise-pio
output the last step comes up to about 200 us later than with `burst`
(the lead plus the current window, 300 us after the trigger tick), more
if the stream carried a delay from late ticks (at most its dead-man
bound, [rp2040.md](rp2040.md) "Precise step output"). The reported position stays the pins' position; the host's
trigger-position convention is still the burst staircase (a correction
would need the output's lead as a capability, a wire change).

## Host: the triggered move

`trigger::run(&TriggeredMove, &mut [Device], Option<&Hub>)`:

1. Validate: a spanning group needs the hub and a keepalive with
   `0 < interval < timeout`; each move must fit the queue (at most
   `queue_depth` segments; a homing move is 3).
2. Check every involved clock model against `ClockPolicy`: age <= 1 s and
   uncertainty <= 350 µs (user decision 2026-12-02; a device's own limit
   where its config sets `max-clock-uncertainty-us`), else re-sync 8
   samples up to 3 times, then `HostError::ClockQuality`. Homing turns that
   into a refusal ("try again"), never a machine fault: nothing was armed.
3. Recovery: list the armings every involved device holds and disarm them
   (runs are serialised, so any arming found is a leftover; reported in
   `recovered`). Read each member's position (must be idle) and build its
   mirror.
4. Join every motor device (keepalive only on devices other than the
   sensor's), install the relay route, arm the trigger, and for a spanning
   group wait until the hub has forwarded the first alive.
5. Queue the whole move on every member with one host start instant
   (`lead`, default 100 ms). `GroupStopped` is accepted only if that
   device's `group/stopped` for this arming was seen; other errors fail
   the move.
6. Wait for the trigger and a stop report from every motor device, a
   fault, or the planned end plus `settle` (50 ms) with all members idle.
   After a wait that ended with no trigger, no fault and no refused arm,
   send `kiseki/host/alive` to every device and ask the sensor device for
   its group list with a short timeout (`GROUP_LIST_TIMEOUT`, 50 ms, or
   four of the link's recent round trips if longer, at most the 500 ms
   client timeout). A late reply still arrives ahead of the disarm ack on
   the sensor's ordered link and is taken from the client's events, so a
   slow link is never read as a silent device. An arming no longer held (a
   halt or reset disarms everything) goes in `lost_arming` (K-355). A halt
   between this list and the disarm is not seen.
7. On any error, and at the hard deadline with members still moving,
   first queue `group/stop` to every motor device (`Hub::post_stop`,
   without waiting on any link). Then, on every exit (a drop guard covers
   panics and early returns), disarm every device, **the sensor device
   first**: after its ack no trigger can fire, and a trigger that fired
   before is ahead of the ack on the sensor's link, so the relay has
   already queued the stop on every motor link (the client's next send on
   a link writes queued priority messages first). Each motor device thus
   gets the stop before its own disarm and records a real stop. The acks
   are the authoritative trigger and stop ticks; a device that does not
   answer is listed in `unreachable`, and a motor device among them ends
   `run` with its error (the read-back would only time out again).
   **Lifelines after the wait**: before every blocking request (the group
   list, each disarm, each clock sync of step 8, each read of step 9) a
   `kiseki/host/alive` goes to every device once the last ones are
   `HOST_ALIVE_INTERVAL` (250 ms) old, and always after a failed wait. Only
   the list and the disarms can time out without ending `run`, so no
   device waits more than 250 ms plus one client timeout and a few round
   trips for a host message, however many devices stop answering.
8. For a spanning group take `post_samples` (8) more clock samples on
   every device, so the trigger instant lies between samples
   (interpolation, not extrapolation).
9. Read every member's final position and check it bit-exactly against
   the mirror at the samples the device ran. A member whose stream never
   ran (start refused with `GroupStopped`, or accepted and dropped by the
   stop before the motion context took it up) still reports its previous
   stream's sample count and must be at its start position (K-798); an
   accepted start counts as dropped only when the device's disarm ack
   shows a real stop at or before the member's start tick. A member that
   never ran although its device stopped only after its start tick, while
   another member ran, is `HostError::Invalid` ("the move's motors did not
   start together").

`TriggeredReport`: `outcome` (`Triggered`; `NotTriggered`;
`AlreadyTriggered`: nothing moved, the arm was refused or the trigger
fired before any member ran a sample; `Fault(f)`;
`StopUnconfirmed(devices)`: the trigger fired but a motor device recorded
no real stop; `StoppedAtDeadline`), `recovered`, `lost_arming` (after a
wait with no trigger, fault or already-triggered, the sensor's group list
no longer holds the arming: it was halted or reset and could not fire),
`unanswered` (the outcome is `NotTriggered` and the sensor answered
neither the group list, not even late, nor its disarm: whether it could
still fire is unknown), the sensor's trigger tick, `reference_uncertainty` (sensor plus worst motor device clock
uncertainty at the trigger; zero for a local group), and per motor the
trigger tick on its device, the position there (the reference) with its
uncertainty in microsteps (time uncertainty x speed), the final position
and the overshoot; per motor device the stop tick, cause and latency.

**Clock model.** A least-squares fit of tick against round-trip midpoint
over the lowest-RTT samples of the last 128, with sample instants
dithered ([host-architecture.md](host-architecture.md) "Clock
maintenance"). `ClockModel::uncertainty(at)` is a high-confidence bound for
symmetric base delay: the fit is linear in the samples, each sample's
midpoint error is bounded by its RTT excess over the best kept sample,
halved, plus the best sample's own unseen wait and one tick, plus a 3 ppm
rate wander term that grows with distance from the sampled interval. It
excludes constant link asymmetry. Extrapolating a short-window fit over a
whole move grows the error with age; the post-move samples avoid that.

**Keepalive defaults**: 10 ms interval, 50 ms timeout (`trigger::Keepalive`),
converted to device ticks with each device's fitted rate: about 0.5 mm of
extra travel at 10 mm/s after a lost sensor device, host or stops, and
five missed intervals before a false stop.

## Relay over real links

`relay::Hub` serves every device link (any `kiseki_link::SplitLink`:
in-memory, serial/pty, CAN) with one reader thread and one priority writer
thread. Routes are built at arm time (`Arc<Route>` with the encoded stop
and alive messages: nothing is allocated or encoded on the relay path) and
removed at disarm.

- **Routing.** A `trigger/fired` from the route's source queues the stop
  for every target link at once, then is passed on. Until a target reports
  `group/stopped` for the arming the stop is repeated at most every 5 ms
  (`STOP_RESEND`), on every repeated `Triggered` and on the readers' 2 ms
  wake-up. A `trigger/alive` becomes the prebuilt `group/alive` and is not
  passed on, **only until the route's trigger was seen**; after that the
  motor devices' keepalive is the backstop.
- **Reader per link.** Blocks on the receive half (2 ms wake-up), takes
  `Instant::now()` right after the read, runs the relay step, then hands
  the datagram and instant to the client through a bounded inbox (`INBOX`
  = 1024; oldest dropped and counted). A reader never writes.
- **Priority writer per link.** Each link has a send lock, a priority
  queue of at most 8 prebuilt messages and its own writer. The relay step
  only queues and wakes the writer. Whoever takes the send lock next (the
  writer, or a client thread sending bulk traffic) first writes everything
  queued, then its own message.
- **Stops are strictly ahead of alives.** At most one copy of each message
  is queued. A stop goes in front of every queued alive, purges its own
  route's alive, and evicts the oldest alive when the queue is full. A stop
  is dropped only when 8 stops are queued (`stop_dropped`; the resend
  repeats it); an alive when the queue is full (`alive_dropped`).
- **Bound: what is ahead of a stop for link L**: the one write in progress
  on L (one message; on a stalled link at most `write_timeout`, 1 s
  serial, or `send_timeout`, 100 ms CAN), at most 7 other routes' stops
  (5 bytes each), a thread wake-up, and data already in the kernel's
  transmit buffer (bounded by the credit window). Never another link's
  traffic, never an alive.
- **Link failure is observable.** A link error in the reader, or a reader
  or writer that ends (panic, poisoned lock), marks the link failed
  (`Hub::link_failed`): its client's sends fail and receives return the
  error after the datagrams already received, so a triggered move stops and
  fails as on any link error (faster than the keepalive).
- **Error-path guard time**: the stop to every device is queued before any
  blocking disarm, so a healthy device stops within its own priority-write
  latency. Per unresponsive device the guard takes at most three write
  timeouts plus the 500 ms request timeout (3.5 s serial, 0.8 s CAN). A
  sensor that hangs without closing its link is caught by the keepalive.
- **Clock samples through the hub**: `Client::clock_sample` takes the send
  instant right before the request's own write (inside the send lock,
  after queued priority messages: `BlockingLink::send_at`) and the receive
  instant from the reader (`recv_timeout_at`), so the hub adds no bias.
- **Real-time scheduling**: `HubConfig::rt_priority` (`default()`: none;
  `realtime()`: 10, used for real devices, never simulated ones) asks for
  `SCHED_FIFO` on every hub thread. Without `CAP_SYS_NICE` or an `rtprio`
  limit the thread runs normally; `Hub::rt_status` lists the result.
- **Observability**: `route_status` (fired tick, confirmed targets, stops
  sent, alives forwarded), `relay_log` (the last `MAX_LOG` = 1024 first
  relayed stops with read, queued and per-target write instants),
  `relay_count`, `last_relay`, `link_stats` (priority writes, longest
  wait). Every triggered move yields its own stop latency, since the sensor
  reports the trigger tick and the motor device the stop tick.

## Sensorless homing (DIAG)

A TMC2209's DIAG output is an ordinary digital trigger (active high,
`min_ticks` 0) on the device that drives the motors, so the stop is local.
The chip gates DIAG by velocity (TCOOLTHRS at half the homing speed),
which covers the acceleration phase. Sequence and datasheet facts:
[tmc2209.md](tmc2209.md) "Sensorless homing". Homing itself
(`crates/kiseki-machine/src/homing.rs`) is built on `trigger::run`, one
call per approach: [host-architecture.md](host-architecture.md) "Homing".

## Simulator and tests

- `kiseki-sim`: 2 inputs per device, `InputSource::Level`,
  `InputSource::Motor` (high when a motor has emitted at least / at most N
  microsteps) or `InputSource::Custom` (any function; the simulated
  printer uses it for endstops that follow the toolhead through the
  kinematics, recording the physical toolhead at every closing,
  `SimPrinter::truths`). The first high read records ground truth
  (`input_truth`). `SimHandle::mute` makes a device vanish from its link
  while it keeps running; `SimHandle::starve_motion` holds the motion
  interrupt off (late ticks).
- `tests/triggered.rs` runs two simulated devices at +75 and -120 ppm over
  delayed links and asserts the clock error against the uncertainty the
  report states, not a fixed number: local and relayed triggers, end of
  travel, already triggered, triggers between arm and stream start, a
  vanishing sensor, lost relays and stops, errors mid-queuing, tick wrap,
  leftover armings, poor clock models, the asymmetric-link bias.
- `tests/triggered_links.rs` runs the relay over ptys with one mainboard's
  link stalled: the other's stop latency stays at its clean value.
- fw-core unit tests cover the filter, slots, idempotence, keepalive
  renewal and expiry, parameter bounds, the start gate, disarm while
  moving, arming conflicts, outbox retries, halt and the late-tick stamp;
  machine `late_ticks.rs` covers refusal under starved motion ticks.
