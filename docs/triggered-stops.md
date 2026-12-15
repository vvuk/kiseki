# Triggered stops: homing and probing

Status: **IMPLEMENTED for the local and host-relayed paths, proven on the
simulator only** (2026-11-26). The STM32 firmware side (blt-omot) reads its
inputs and runs fw-core's trigger code in the motion tick; it has not run on
hardware. Not implemented: the CAN stop broadcast (bean
blt-q5qq), sampled-sensor thresholds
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

**The clock sync error has a part no round trip can see.** The host
estimates each device clock from request/reply round trips and takes the
midpoint as the instant of the device's reading. If a link's two directions
have different delays, the estimate is off by half the difference, the fit
residuals stay small, and that offset goes straight into the reference
(the sensor's tick is mapped through two such estimates). The simulator
shows it: a link with 1.5 ms down and 1.0 ms up gave a 250 µs reference
error. Real USB and CAN-adapter paths need measuring for this (bean
blt-yumy); the uncertainty the host reports (below) covers residuals,
jitter and model age, not this constant asymmetry.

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
| **Local** | sensor and motors on the same device (endstop on the mainboard, sensorless homing) | within one motion tick: 100 us on a G0 burst image (10 kHz), 50 us on the H723 (20 kHz) |
| **CAN broadcast, received directly** | motor device is on the same CAN bus as the sensor device, **including a mainboard acting as the USB-CAN bridge** (the bridge's part is not built: blt-q5qq, ksk-zpqc; see below) | about 0.15 to 0.4 ms: wait for a frame already on the wire, send ours, act within one motion tick |
| **Through the host** | always (decided: halts go through the host) | about 1 to 3 ms typical, with no hard upper bound, since it crosses Linux |

On an image with driver socket lines (STM32H7: Octopus V1.1 H723, Manta
M8P V2.0, the Sovol Zero main board's Z line; STM32F103: the Sovol Zero
toolhead's extruder line), a socket transaction holds the device's thread mode for its
transmit phase: up to 0.46 ms for a register read, 0.81 ms for a write
([tmc2209.md](tmc2209.md) "Socket lines"). The motion tick that stops the
motors is never held, so the local path is unaffected. But a stop the
device receives as a message (a CAN broadcast, or the host's relay) is
handled in thread mode, and so are the `Triggered` report and the
device's part of a relay: each can wait that long on top of the figures
above. One host path issues socket reads during a triggered move:
`STALLGUARD_TUNE` (two reads every 10 ms), and only when every motor of
the axis is on the DIAG's device, so its stop is local and no relay or
received stop waits on it (sensorless homing reads before arming and
after the stop).

The bridge case is the important one. The common layout for the flying-gantry
printer is a mainboard that bridges USB to CAN, with the toolhead on that bus. The
mainboard forwards CAN frames to the host, so it sees the stop broadcast itself
and can act on it directly. The host is not in the stop path at all.

**Not built.** The bridge design (ksk-pg52) forwards frames only; the mainboard receiving and acting on the stop
broadcast itself is blt-q5qq and ksk-zpqc, and the bridge's controller is off
the bus while the host has the interface down. Until those land, a toolhead
sensor reaches the mainboard's motors only **through the host**, and on a bridge
that path crosses the mainboard's thread mode twice: once forwarding the
toolhead's frame to the host (the bridge's USB task), once handling the relayed
stop on its own link. Each can wait for a socket transaction (above). hwtest 318
measures the relayed-stop latency through the bridge.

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
  can back off and retry. A trigger that fires after the arm but before any
  motor has moved gets the same result: nothing moved.

## Deliberately left out for now

* **Decelerating stop.** Immediate stop gives the least overshoot and is safe at
  homing speeds. A ramped stop for high-speed triggers can be added as a parameter.
  The eddy travel guard (slices 1 and 2 built on the simulator) makes this immediate stop at
  probing and homing travel speeds (up to 200 mm/s probing, the
  kinematics' `max-velocity` for eddy Z homing's move to `xy-position`) and unhomes the stopped X/Y axes after a
  stop above a keep-homed speed (50 mm/s, a constant until measured)
  instead.
* **One group split across devices stopping at the same instant.** Devices would
  stop at slightly different times, by the difference in path delay. An "all stop
  at trigger time plus a fixed delay" scheme would fix it, at the cost of more
  overshoot. Not needed while a gantry's motors share a device.
* **Device-repeated motion until a trigger** (as Prunt does). A stream with a
  maximum distance covers homing without a new motion primitive.
* **CAN FD or a dedicated stop wire** as further accelerators.

## As implemented

Code: `kiseki-proto` (types), `kiseki-fw-core/src/{lib,groups}.rs` (device),
`kiseki-host/src/relay.rs` (relay hub), `kiseki-host/src/trigger.rs`
(triggered move), `kiseki-sim` (inputs), tests `kiseki-fw-core/src/tests_groups.rs`
and `kiseki-host/tests/triggered.rs`. Protocol 6 (4 introduced the
messages; 5 and 6 added the stricter arming rules, errors and
`group/list` after two reviews).

### Wire

| message | kind | body | size (worst, with header) |
|---|---|---|---|
| `kiseki/group/join` | request -> `Result<(), GroupError>` | `GroupJoin { group: GroupRef { group, seq }, motors: u8 mask, keepalive_ticks: u32 }` | 11 B |
| `kiseki/trigger/arm` | request -> `Result<ArmAck { tick }, GroupError>` | `TriggerArm { group, condition: TriggerCondition, alive_ticks: u32 }` | 18 B |
| `kiseki/group/disarm` | request -> `DisarmAck { triggered, stopped, max_lag }` | `GroupRef` | 5 B / 21 B |
| `kiseki/group/stop` | topic host -> device | `GroupRef` | 5 B (one CAN frame) |
| `kiseki/group/alive` | topic host -> device | `GroupRef` | 5 B |
| `kiseki/trigger/fired` | topic device -> host | `Triggered { group, tick }` | 10 B |
| `kiseki/trigger/alive` | topic device -> host | `GroupRef` | 5 B |
| `kiseki/group/stopped` | topic device -> host | `GroupStopped { group, tick, cause: LocalTrigger \| StopMessage \| KeepaliveLost }` | 11 B |

`TriggerCondition::Digital { input, level, min_ticks }` and, since
ksk-g84e, `TriggerCondition::Probe { probe, above, threshold, count }`: an
eddy-current probe's raw DATA past a raw threshold for `count`
consecutive samples, the trigger tick being the run's first sample; an
error or stale sample while armed stops the group (`StopCause::EddyProbeFault`)
and latches a `StopMotion` fault ([eddy-probe.md](eddy-probe.md)).
The trigger tick is the first tick of the run at `level` that lasted
`min_ticks`, so a debounce filter does not move the reference. There is no
`from_tick`: the trigger is armed just before the move and watched from then.

`GroupError`: `NoSuchMotor`, `NoSuchInput`, `MotorInOtherGroup`, `NoSlot`,
`AlreadyTriggered`, `GroupBusy`, `AlreadyJoined`, `AlreadyArmed`, `MotorBusy`, `BadParameter`, `Faulted`, `InputNotConfigured` (input not configured with `kiseki/input/cfg`), `Grouped` (a joined motor group's non-leader).
Also: `EnqueueError::{GroupStopped, GroupNotArmed}`, `StopCause::Disarm`,
`FaultSource::Group(g)`, `FaultCode::KeepaliveLost`, `Capabilities::{inputs,
groups}`.

### Device (fw-core)

* `MAX_GROUPS` = 2 slots. A slot holds one arming (G, S): member motor mask,
  keepalive timeout and deadline, optional trigger, stop record. A local
  group (trigger and motors on one device) is one slot.
* **Arming rules** (refused with a clear error, never silently replaced):
  another seq on a group id the device holds is `GroupBusy` (disarm it
  first); a motor that is in any other arming, stopped or not, is
  `MotorInOtherGroup`; a motor with a stream is `MotorBusy`. A join of the
  same (G, S) whose slot is left over stopped or fired (never disarmed)
  resets it: a join is a fresh arming. Any other second join of a live
  arming (members already joined, or alive seen) is `AlreadyJoined`, so it
  cannot change the keepalive of moving motors; a second arm of an armed
  trigger is `AlreadyArmed`. Arming a trigger on a leftover slot is
  `GroupBusy`. `kiseki/group/list` reports the armings held, so the host
  can disarm leftovers.
* **Motor groups** (`docs/proposals/motor-groups-proposal.md`, slice 2): a member of
  a joined motor group other than its leader cannot join a stop group
  (`GroupError::Grouped`); a stop group names a joined group by its
  leader, and stopping the leader stops the group's one stream (every
  member on the same sample). A join or split of a motor group is refused
  while a member is in a stop group (`MotorGroupError::Busy`; the leader
  may be in one for a join).
* **Parameter bounds** (`BadParameter`): `keepalive_ticks`, `alive_ticks`
  and `min_ticks` must be below 2^31 (wrapping tick arithmetic compares
  signed differences); a nonzero `alive_ticks` must be at least 1 ms of
  device ticks (`tick_rate_hz / 1000`) so the link cannot be flooded.
* **Start gate** (`GroupNotArmed`): a member motor takes no stream start
  until its group can stop it: a group with a keepalive only after its
  first `group/alive`, a group without keepalive only once its trigger is
  armed on this device. So a keepalive of 0 cannot disable the mandatory
  keepalive of a remote-triggered group: such motors simply cannot move.
  The keepalive deadline runs from the first alive (not from the join), so
  slow arming of several devices cannot false-fault; until then the motors
  cannot move.
* **Inputs**: `Pins::input_count()` and `Pins::read_input(i)`, both with
  default implementations (no inputs), so existing HALs keep compiling.
* **Trigger check**: `run_groups` runs in the fast path of `Device::tick`
  (every motion tick) right after the motion samples due at `now`, and
  the group reports (`Triggered`, `GroupStopped`, `TriggerAlive`) and
  faults go out in the same fast path: trigger latency, keepalive expiry
  and the Triggered report are unchanged by the housekeeping rotation
  (ksk-2v2n). Per slot: one input read, a compare, the filter. No
  allocation, constant work; in the STM32 firmware `Device::tick` runs
  from the motion-tick interrupt. A local trigger stops the member motors in that
  same call, so they emit no sample after the trigger tick; all member
  motors stop in one loop, so on the same motion tick. A trigger and a
  keepalive expiry in the same tick: the trigger wins (no fault).
* **Stop** (local trigger, `group/stop`, or keepalive expiry): once per
  arming; repeats and stops for any other (G, S) are ignored. Member motors
  stop where they are (no deceleration), queues are discarded, the stop tick
  and cause are recorded and reported in `group/stopped`. Not a fault. Motors
  outside the group are untouched. A member of a stopped group rejects new
  streams with `GroupStopped` until disarm.
* **Keepalive**: every `group/alive` for the (G, S) renews the deadline.
  Expiry stops the group with cause `KeepaliveLost` and raises a
  `KeepaliveLost` `StopMotion` fault (latched; stops every motor of that
  device).
* **After firing the sensor stops sending alive** and repeats `Triggered`
  at the alive interval instead, until disarm. A motor device therefore
  hears nothing from a fired group except stops: if every stop is lost,
  its keepalive expires (stop + fault). Sends that do not fit the outbox
  are retried, never burst.
* `AlreadyTriggered`: arm reads the input once; if it is already at `level`
  nothing is armed. (A glitch at that instant also reports it.)
* **Disarm while moving is a stop**: `disarm` of an arming whose member
  motors still have motion stops them first (cause `Disarm`, reported only
  in the ack). A host that gives up on a move, for any reason, cannot leave
  it running. `disarm` returns the trigger tick and stop record and frees
  the slot; a late stop after disarm is ignored. `Halt` disarms every slot.

### Late motion ticks (K-793)

A motion tick that runs late (held off by another interrupt, or after an
overrunning tick) evaluates at most `CATCH_UP` = 2 samples per motor
([motion.md](motion.md), "Catch-up"), so after a long hold the steps put
out trail the device clock by several motion ticks and catch up one
sample per tick. The trigger condition is read at the tick's `now`; the
physical position at that read is the one stepped out so far, not the
mirror's position at `now`.

* **The trigger tick is the tick of the stepped-out position.** When the
  condition is first seen (`since` set), the device takes the step lag of
  the arming's member motors on this device: for each member that is
  still behind after this tick's motion pass (a sample due against the
  tick time plus the timed output's lead not evaluated, which after a pass
  only happens at the catch-up cap), `now - last_sample` when positive;
  the largest of these. The trigger tick is the observation tick minus
  that lag, i.e. `min(now, earliest last_sample of the lagging
  members)`. `run_groups` runs right after the motion pass in the fast
  path, so `last_sample` is this tick's. On one device the host's mapping
  of a tick to samples (`read_back`: every sample at or before the tick)
  then gives exactly the samples that motor put out. Another member of
  the same arming on that device, on the same sample grid and still
  moving, that is behind by less gets a reference up to its catch-up (at
  most two samples) short, inside the motion-tick quantisation the
  reference already carries. A member that is not behind at all (on
  another sample grid, or whose stream ended between the stamp and `now`)
  gets a reference up to the whole lag short; the host starts every
  member at one tick, so this needs an unusual move, and it is not
  refused. The `min_ticks` filter
  still runs on the observation ticks (the input's own time line); only
  the reported tick moves.
* **No change when the ticks keep up.** A motor is only "behind" when the
  cap was hit, so an on-time tick, and a late one the cap catches up (two
  ticks merged into one), stamp `now` exactly as before (fw-core tests
  `trigger_tick_unchanged_when_the_motion_ticks_keep_up` and the existing
  stop-group tests).
* **Timed output (a lead).** Samples are evaluated `lead` ahead and their
  steps placed, to play at their sample tick. A motor behind by less than
  the lead still has steps placed past `now`: what has played by `now` is
  the mirror at `now`, so the lag is 0 and the stamp is `now` (steps
  placed but not yet played are after the observation and do not move
  the motor before it). Behind by more than the lead, `last_sample <
  now`: every placed step is due by `now`, the stamp is `last_sample`.
  The steps of this tick's own catch-up (at most two samples) may still
  be playing when the input is read; that is within the quantisation as
  well.
* **Eddy-probe trigger.** Its tick is a sample's tick, earlier than the
  motion tick that sees it, and only the lag of that motion tick is
  known: the device shifts the sample's tick by the current lag, which is
  exact only if the lag was the same at the sample's tick. An
  approximation, so the host refuses the reference of an eddy trigger
  after a lag past the bound (below), on its own device too.
* **No member motors on the trigger's device** (the sensor device of an
  arming spanning devices): nothing to shift, the tick is the observation
  tick.
* **Lag report.** Every device records, per arming, the largest step lag
  of its member motors over every motion tick while it holds the arming,
  and reports it in the disarm ack (`DisarmAck::max_lag`, device ticks; 0
  when every tick kept up, 0 on a device with no member motors). This lag
  is taken at the tick's scheduled time (`tick_time`), not at `now`: on
  hardware `now` is read after the intake, and the report should not
  grow by the intake's time, so the bound below sees the same value on
  hardware as in the simulator, where the two are equal. A tick that
  missed exactly three periods reports two motion ticks (at the bound,
  not refused); one more missed period passes it (fw-core test
  `reported_lag_is_taken_at_the_scheduled_tick_time`). The stamp uses
  the lag at `now`, when the input is read. On hardware the scheduled
  time is the latest grid point at or before the tick's entry, so the
  reported lag is never larger than the stamp's and is smaller by just
  under one motion tick plus the intake at most. A reference on another
  device, read at the shifted stamp, can therefore carry up to just under
  three motion ticks (plus the intake) of lag without a refusal, where
  the bound alone suggests two: the extra is the entry lateness every
  on-time tick carries too, about 1 µm at homing speeds. The
  disarm ack, not `group/stopped`: the host requests it from every
  involved device after every move whatever happened (trigger, end of
  travel, error), it is a reply (retried, never lost silently), and it is
  sent once the arming is over, so it covers the whole move;
  `group/stopped` is a topic sent only when a stop happens, before the
  lag of the ticks after it is known.
* **Host refusal.** The host cannot correct a lag on another device: it
  maps the sensor's trigger tick onto the motor device's clock and
  assumes that device stepped on schedule. `trigger::run` sets
  `TriggeredReport::late_steps` when the trigger fired and a motor device
  reported `max_lag` above `LATE_STEPS_MOTION_TICKS` = 2 of its motion
  ticks, counting a device only where the trigger tick cannot account for
  its lag: every motor device other than the sensor's; the sensor's own
  for an eddy-probe trigger; and the sensor's own when the move also has
  motors on another device (the stamp is shifted by the sensor device's
  lag, and the host maps that shifted tick onto the other devices, which
  stepped on schedule: their references would be off by the lag; host
  test `sensor_device_lag_is_refused_when_members_span_devices`, for
  example an axis whose motors sit on two boards with the endstop on one
  of them). A digital trigger on the device that carries every motor of
  the move is corrected by the stamp and not refused. The bound applies
  to the lag at the scheduled tick time (above: a reference on another
  device can also carry the tick's entry lateness, under one motion
  tick). The bound
  of two motion ticks is the size of the quantisation the reference
  already has (one motion tick on each device, see
  `MotorResult::at_trigger_uncertainty`); a device that keeps up reports
  0, and a lag needs a tick that hit the cap, so any lag at all is an
  abnormal device. The report is otherwise unchanged: the reference is
  computed as before, the check only refuses it. Homing (`set_reference`,
  also sensorless homing) and the switch probe's descent refuse with the
  lag in the message, for example `homing z: device `main` ran late
  during the move (its steps lagged its clock by 39987 us, limit 100 us),
  so the position at the trigger is not known; the reference is refused:
  home again` (a homing error: nothing is shifted, the axes are unhomed
  as on any homing error) and `... the probe result is refused: probe
  again`; the microseconds are rounded (the bound goes through the
  measured clock rate). Any lag above 0, also under the bound, is in
  `TriggeredReport::step_lags`, and homing and the switch probe write a
  line to the daemon's stderr for each, `homing z: device `main` steps
  lagged its clock by N us during the move` (`probe: ...`), so a
  hardware run can see a lag that did not refuse (hwtest 405, K-801).
  Moves that take no reference from the trigger ignore it: eddy
  Z homing (the stationary reading sets Z), the eddy travel guard (it
  stops on the trigger; the trigger position in its report may be off by
  the lag), the stall check of the sensorless helper.
* Whether a lag past the lead should stop motion in general stays OPEN
  (`docs/decisions.md`); triggered moves now refuse their reference.
* Tests: fw-core `tests_groups.rs` (stamp after a capped catch-up, two
  members, `min_ticks` filter, no local members, timed lead below and
  past the lead, lag over the whole arming) and `tests_eddy_probe.rs`
  (eddy shift); machine `late_ticks.rs` in virtual time with the
  simulator's `SimHandle::starve_motion` (motion interrupt held off 40 ms
  in every 100 ms): local endstops home right (0.14 mm off without the
  stamp), a remote Z probe refuses homing and probing and works once the
  board keeps up; host `triggered.rs`
  `sensor_device_lag_is_refused_when_members_span_devices` (a starved
  sensor device with a member on another device is refused). Not run on
  hardware (no bench reproduction of late motion ticks during a homing
  move exists); hwtest 405 (K-801) checks that normal homing, z-tilt and
  mesh on the Trident are never refused.

### Host

* `relay::Hub`: per device link (any `kiseki_link::SplitLink`: in-memory,
  serial/pty, CAN) one reader thread and one priority writer thread; see
  "Relay over real links" below. Routes are built once at arm time
  (`Arc<Route>` with the encoded stop and alive messages; nothing is
  allocated or encoded on the relay path) and removed at disarm.
  * `trigger/fired` from the route's source: the stop is queued at once
    for every target link (each target's priority writer sends it), then
    the message is passed on. Until a target reports `group/stopped` for the
    arming, the stop is repeated at most every 5 ms (`STOP_RESEND`): on
    every repeated `Triggered` from the sensor and by the readers' own 2 ms
    wake-up. Write errors are covered by the same repeat.
  * `trigger/alive` becomes the prebuilt `group/alive` and is not passed
    on, **but only until the route's trigger was seen**; after that no
    alive is forwarded, so the motor devices' keepalive is the backstop.
  * `route_status` gives fired tick, confirmed targets, stops sent, alives
    forwarded; `relay_log` records every first relayed stop (read instant,
    queued instant, per-target write instant), keeping the last
    `MAX_LOG` (1024) records; `relay_count` counts every one,
    `last_relay` gives the newest; `link_stats` gives per-link
    priority write counts and the longest priority wait.
  * `HubConfig::rt_priority` asks for `SCHED_FIFO` on the hub threads
    (requested by default for real machines since 2026-11-26, never for
    simulated ones; see below).
* `trigger::run(&TriggeredMove, &mut [Device], Option<&Hub>)`:
  1. validates: a spanning group needs the hub and a keepalive with
     `0 < interval < timeout`; each move must fit the queue (at most
     `queue_depth` segments; a homing move is 3; longer: blt-em7r);
  2. checks every involved clock model against `ClockPolicy` (PROPOSED: age
     <= 1 s and uncertainty <= 350 µs (user decision 2026-12-02; each
     device's own limit where its config sets `max-clock-uncertainty-us`),
     else re-sync 8 samples, up to 3 times, then `HostError::ClockQuality`:
     every homing path turns that into a refusal ("try again"), never a
     machine fault, because nothing was armed or sent);
  3. recovery: lists the armings every involved device holds
     (`kiseki/group/list`) and disarms them; runs are serialised over the
     devices, so any arming found is a leftover whose disarm was lost
     (reported in `recovered`). The device itself stays strict;
  3b. reads each member's position (must be idle) and builds its mirror;
  4. joins every motor device (keepalive only on devices other than the
     sensor's), installs the route, arms the trigger, and for a spanning
     group waits until the hub has forwarded the first alive (it precedes
     the stream starts on the same link);
  5. queues the whole move on every member with one host start instant
     (`lead`, default 100 ms). `GroupStopped` is accepted only if the
     device's `group/stopped` for this arming was seen; `BadStart` and every
     other error fail the move;
  6. waits for the trigger and a stop report from every motor device, a
     fault, or the planned end plus `settle` (50 ms) with all members idle;
  6b. after a wait that ended with no trigger, no fault and no refused
     arm, sends `kiseki/host/alive` to every device and asks the sensor
     device for its group list (`kiseki/group/list`) with a short timeout
     (`GROUP_LIST_TIMEOUT`, 50 ms, or four of the link's recent round
     trips if longer, at most the 500 ms client timeout). A reply that
     misses it still arrives in front of the disarm ack on the sensor's
     ordered link and is taken from the client's events after the
     disarm, so a slow link is never read as a silent device. An arming
     no longer held (a halt or reset disarms everything) goes in
     `lost_arming` (K-355). A silent sensor device costs this timeout
     plus its disarm's client timeout. A halt between this list and the
     disarm is not seen;
  7. on any error, and at the hard deadline with members still moving,
     first queues `group/stop` to every motor device (without waiting on
     any link, so the ordering below still holds); then, on
     every exit (a drop guard covers panics and early returns), disarms
     every device, which also stops members still moving; the acks are the
     authoritative trigger and stop ticks; a device that does not answer is
     listed in `unreachable`; a motor device among them ends `run` with
     its error (the read-back would only time out on it again). The
     sensor device is disarmed first
     (ksk-38qu): after its ack no trigger can fire, and a trigger that
     fired before it is in front of the ack on the sensor's link, so the
     relay has already queued the stop on every motor link (the reader
     queues it before handing the message on, and the client's next send
     on a link writes queued priority messages first). Each motor device
     thus gets the stop before its own disarm and records a real stop
     (`StopMessage`), also with its motors already at rest (a probe
     resting at its trigger height that crosses it after the wait loop
     ended). With the motor devices disarmed first, such a stop met a
     device with no arming and the move ended `StopUnconfirmed`
     (simulator test
     `trigger_between_the_wait_and_the_disarm_is_a_confirmed_stop`).
     Lifelines: before every blocking request after the wait (the group
     list of step 6b, each disarm, each clock sync of step 8, each read
     of step 9) a `kiseki/host/alive` goes to every device once the last
     ones are `HOST_ALIVE_INTERVAL` (250 ms) old, always after a failed
     wait. Only the list and the disarms can time out without ending
     `run`, so from the end of the wait to the return of `run` no device
     waits more than 250 ms plus one client timeout (500 ms) and a few
     round trips for a host message, however many devices stop answering
     (kiseki-host tests `a_motor_device_silent_after_the_wait_...`,
     `a_local_device_silent_after_the_wait_...`,
     `two_silent_devices_at_the_disarm_...`);
  8. for a spanning group, takes `post_samples` (8) more clock samples on
     every involved device, so the trigger instant lies between samples;
  9. reads every member's final position and checks it bit-exactly against
     the mirror at the samples the device ran. A member whose stream never
     ran (its start refused with `GroupStopped`, or accepted and then
     dropped by the stop before the motion context took it up) still
     reports its previous stream's sample count. It must instead be at its
     start position with that count unchanged: evaluating the new mirror
     at the old count gave a false position mismatch (K-798). An accepted
     start counts as dropped only when the device's disarm ack shows a
     real stop (not the disarm) at or before the member's start tick;
     without that, an unchanged count at the start is read against the
     mirror as always, so a device that ran a stream as long as the
     previous one without moving is still a mismatch. Its
     `final_stream_ticks` is reported as 0 and its position at the trigger
     as its start. A member that never ran although its device stopped
     only after its start tick, while another member ran samples, is an
     error (`HostError::Invalid`, "the move's motors did not start
     together"): its start reached the device after the stop, past the
     start tick, so the motors did not move together and no position from
     the move is a measurement. A member that never ran because its
     device stopped before its start tick is the usual spread of stop
     latencies over devices and the outcome stays `Triggered`.
* Result `TriggeredReport`: `outcome` (`Triggered`, `NotTriggered`,
  `AlreadyTriggered` (nothing moved: the arm was refused, or the trigger
  fired after the arm but before any member ran a sample of its stream,
  K-798; in the second case the trigger tick and the stops are kept),
  `Fault(f)`, `StopUnconfirmed(devices)` when the
  trigger fired but a motor device recorded no real stop, or
  `StoppedAtDeadline` when members were still moving at the hard deadline
  and the stop of step 7 stopped them), `recovered` leftovers,
  `lost_arming` (the sensor device, when after a wait with no trigger,
  fault or already-triggered, its group list, asked just before the
  disarm, no longer holds the arming: it was halted or reset and could not
  fire, K-355), `unanswered` (the sensor device, when the outcome is
  `NotTriggered` and it answered neither the group list of step 6b (not
  even late) nor its disarm: whether it could still fire is unknown), the
  sensor's
  trigger tick, `reference_uncertainty` (sensor plus worst motor device
  clock uncertainty at the trigger instant; zero for a local group), and
  per motor: the trigger tick converted to its device, the position at that
  tick from the mirror (the reference) with its uncertainty in microsteps
  (time uncertainty x speed at that instant), the final position and the
  overshoot; per motor device the stop tick, cause and measured latency.
* Clock model: least-squares fit of tick against round-trip midpoint over
  the lowest-RTT samples of the last 128 (8 to 24 of them, the candidate
  with the least bound; ksk-23tv, host-architecture.md "Clock
  maintenance"), with every sample instant dithered by 0 to 1 ms.
  `ClockModel::uncertainty(at)` is a high-confidence bound for symmetric
  base delay, not a certain one: the fit is linear in the samples,
  `tick(at) = sum w_i(at) y_i`, and each sample's midpoint error is at
  most its RTT excess over the best kept sample, halved, plus the best
  sample's own unseen wait (the larger of three residual standard
  deviations and an order-statistic estimate set for a 1e-4 miss chance
  per window) and one tick; a 3 ppm rate wander across the window is
  added, and a break test restarts the fit after a rate step. The figure
  is `sum |w_i(at)| E_i` plus the wander term, which grows with the
  distance from the sampled interval. Unit tests check it on the review's
  link models (frame grid, one-sided waits, heavy tails, rate steps of 2
  to 20 ppm; none over), over 6000 seeds of symmetric jitter with
  outliers (worst 0.58) and on recorded Trident traces (0.54); what it
  does not cover is listed in host-architecture.md "Clock maintenance".
  It does not include a constant link asymmetry (see "Key idea"; a test
  asserts that bias appears and is not covered).
* Root cause of the 300 to 390 µs errors in the first version: not the
  simulator. The model was fitted over 24 samples spanning about 120 ms and
  then extrapolated over the whole move (about 1 s) on two devices; a few
  µs of midpoint noise per sample gives a rate error of tens of ppm, so the
  error grew linearly with age (instrumented: +-10 to 100 µs per second of
  age per device), and the old heuristic uncertainty underestimated it.
  Fixed by the post-move samples (interpolation) and the bound above.
* Relay writes no longer go to the targets one after another from the
  reader (that let one slow link delay the stop to the next targets): see
  "Relay over real links".
* Conversion: sensor tick -> host instant (sensor clock model) -> motor
  device tick (its clock model). Position at tick t is the position after
  every sample at or before t.
* Keepalive defaults (PROPOSED): **10 ms interval, 50 ms timeout**
  (`trigger::Keepalive`), converted to device ticks with each device's
  fitted rate. 50 ms bounds the extra travel after a lost sensor device,
  lost host or lost stops to about 0.5 mm at 10 mm/s; five missed intervals
  before a false stop. To be revisited with hardware measurements.

### Relay over real links (blt-c2gb, PROPOSED design)

* **Links.** Every host link splits into a send half and a receive half
  (`SplitLink`): `SerialLink` on two descriptors of the same open port (the
  port is put in `O_NONBLOCK`, so a write waits in `poll` for room at most
  `SerialTx::write_timeout`, default 1 s, and never blocks in `write`; no
  `tcdrain` after a write); `CanLink` over a `SplitCanIo` (SocketCAN: one
  socket shared by both halves, in non-blocking mode: a zero-timeout
  receive never waits and a timed receive waits only in `poll`, so a
  message cut off mid-way cannot hold a reader past its deadline; a full
  transmit queue is retried every 0.1 ms, not spun, up to `send_timeout`,
  default 100 ms; in-memory bus: its two channel ends); the in-memory
  link. The no_std `Link` trait and the CAN/COBS codecs are
  unchanged.
* **Reader per link.** Blocks on the receive half (2 ms wake-up for resends
  and shutdown; replacing the wake-ups: blt-tb27), takes `Instant::now()`
  right after the read, runs the relay step, then hands the datagram and
  that instant to the client through a bounded inbox (`INBOX` = 1024, the
  client's event cap; when full the oldest is dropped and counted in
  `HubLink::dropped`). A reader never writes and never waits for a write.
* **Link failure is observable.** A link error in the reader, or a reader
  or priority writer that ends for any other reason (panic, poisoned send
  lock), marks the link failed (`Hub::link_failed`): its client's sends
  fail and its receives return the error after the datagrams already
  received, so a triggered move in progress is stopped and fails exactly as
  on a link error.
* **Priority writer per link.** Each link has a send lock, a priority queue
  of at most 8 prebuilt messages and its own writer thread. The relay step
  only queues (a short lock, no I/O) and wakes the writer. Whoever takes a
  link's send lock next, its priority writer or a client thread sending
  bulk traffic (segments, requests), first writes everything queued, then
  its own message.
* **Stops are strictly ahead of alives.** At most one copy of each message
  is queued (so at most one alive per route). A stop goes in front of every
  queued alive (behind stops already queued), purges its own route's alive
  (never sent after the stop), and when the queue is full evicts the
  oldest alive. A stop is dropped only when the queue already holds 8
  stops (counted, `stop_dropped`; the 5 ms resend repeats it); an alive is
  dropped when the queue is full (`alive_dropped`; a dropped alive costs
  at most one keepalive interval of margin).
* **Bound: what is ahead of a stop for link L.** (1) The one write in
  progress on L when the stop was queued: a client message, or a priority
  message. Its duration is the time to write one message, or the link's
  write timeout if L takes no data: serial one frame of up to the client's
  message size (a few hundred bytes for the streamer; the 4096-byte limit
  at a USB full-speed CDC-ACM rate of about 1 MB/s would be about 4 ms),
  at most `write_timeout` (1 s) on a stalled port; CAN one message of up
  to 255 bytes = 37 frames, about 4.7 ms at 1 Mbit/s on an idle bus (not
  preempted between frames, blt-3dhw), at most `send_timeout` (100 ms)
  while the interface queue stays full. (2) Stops of other routes queued
  on L before it (at most 7, each a 5-byte message: one CAN frame / a
  few bytes on serial). (3) A thread wake-up. Never another link's
  traffic, never an alive. Data already in the kernel's transmit buffer is
  ahead too; it is bounded by the credit window (the host sends only what
  the device has room for), not by the hub.
* **Tests.** `relay` unit tests with fake links: one link blocked, the stop
  to the other is written in under 5 ms; a client writing 20 ms messages
  back to back, the stop waits behind at most one of them (worst 2 x 20 ms
  incl. its own write); a stalled link with 12 routes' alives queued, a
  stop is written right after the alive in flight and never dropped; a
  queue of 8 stops drops only further stops; a panicking writer fails the
  link (client send and receive error); the inbox drops the oldest; a CAN
  message cut off mid-way does not hold the reader (hub drop returns at
  once). `canlink` unit test with a fake frame I/O that has non-blocking
  socket semantics: receive deadlines hold mid-message, zero timeouts
  never wait. Opt-in vcan versions of the last two. `tests/triggered_links.rs` end to end over ptys:
  three devices, mainboard B's link stalled (device stops reading, its
  input buffer kept full): mainboard A's stop latency stays at the clean
  value (within 1 ms, measured 0.07 to 0.16 ms vs 0.09 to 0.28 ms clean)
  while B's priority writer is blocked for about 0.6 s.
* **Clock samples.** `Client::clock_sample` / `request_timed` take the send
  instant right before the request's own write (`BlockingLink::send_at`;
  for a hub link inside the send lock, after any queued priority messages
  were written) and the receive
  instant from the link (`BlockingLink::recv_timeout_at`: the hub reader's
  instant right after the read; other links: on return). Before, the
  caller timed the whole request, including encoding, the hub's channel
  hop and the client's wake-up. Over a pty via the hub, interleaved, the
  minimum round trip dropped from 41 to 33 µs idle (28 to 24 µs under a
  parallel build) and the median from 51 to 41 µs idle; under load the
  median was not better (scheduling noise dominates; the clock fit keeps
  the low-RTT samples, where the gain holds). The removed
  delay was mostly on the receive side, so the midpoint bias it caused
  (a few µs) is gone too. The hub does not make clock samples worse than a
  direct link.
* **Link loss.** A sensor link that errors (device unplugged, pty closed)
  ends its reader; the triggered move's wait loop sees the link error and
  stops the group at once (faster than the keepalive), disarms, and `run`
  returns the link error.
* **Error-path stop and guard time.** On any error (and from the drop
  guard) the stop is first queued on every motor link's priority path
  (`Hub::post_stop`), so no link waits for another; only then come the
  blocking disarm requests, one per involved device. A healthy device
  therefore stops within its own priority-write latency (test: mainboard
  A stopped at the error instant, 0.8 s into the scenario, while B's
  blocked sends ran to 1.2 s; with the old guard A stopped at 1.2 s).
  Guard total time is bounded: per involved device at most three of its
  link's write timeouts (waiting for a send lock held by a blocked write;
  writing queued priority messages, abandoned after the first failed
  write; its own write) plus the request timeout (500 ms): with defaults
  at most 3.5 s per unresponsive serial device and 0.8 s per CAN device,
  about one round trip per healthy one; a failed link errors at once. The
  stop to every device is queued before any of that. A device
  that does not answer the disarm because its link is gone is reported as
  unreachable like a silent one. A sensor that hangs without closing its
  link is caught by the motor devices' keepalive, as before.
* **Real-time scheduling (blt-nwdg, default changed by ksk-56x5).**
  `HubConfig::rt_priority: Option<u8>` (`HubConfig::default()`: `None`;
  `HubConfig::realtime()`: 10, what the CLI uses for real devices) makes every hub thread ask for `SCHED_FIFO`
  at that priority (`thread-priority` crate, MIT). Without `CAP_SYS_NICE`
  or an `rtprio` limit the request fails and the thread runs normally;
  `Hub::rt_status` lists the result per thread. Client threads (the
  planner side) are not changed. Core pinning: not done.

### Sensorless homing (DIAG)

A TMC2209's StallGuard4 DIAG output is an ordinary digital trigger
(active high, `min_ticks` 0) on the device that drives the motors, so the
stop is local. The chip gates DIAG by velocity (TCOOLTHRS, set to half the
homing speed), which covers the acceleration phase without a host arming
delay. No wire change. Sequence and datasheet facts:
[tmc2209.md](tmc2209.md) "Sensorless homing".

### Halt is not "stop group 0"

The sketch proposed `Halt` as "stop group 0, every motor". Kept separate:
`Halt` is a request/response that also discards pin schedules and must work
without any arming; folding it into groups would make group 0 a special case
in every group path. `Halt` now additionally disarms all groups.

### Simulator and tests

* `kiseki-sim`: 2 inputs per device, `InputSource::Level` or
  `InputSource::Motor` (high when a motor of this or another sim device has
  emitted at least / at most N microsteps). The first high read records
  ground truth (`input_truth`): sensor tick, the motor device's tick at the
  same instant, the motor's microsteps. `SimHandle::mute` makes a device
  vanish from its link while it keeps running.
* `InputSource::Custom` drives an input from any function; the simulated
  printer (`kiseki_machine::sim`) uses it for endstops that follow the
  simulated toolhead through the config's kinematics, and records the
  physical toolhead at every closing (`SimPrinter::truths`).
* Homing (`crates/kiseki-machine/src/homing.rs`, see
  [host-architecture.md](host-architecture.md), "Homing") is built on
  `trigger::run`: one call per approach, within the queue-depth limit
  (three segments per motor).
* `MemLink::delay_handle` injects a per-direction delay.
* `tests/triggered.rs` (two sim devices at +75 and -120 ppm, 0.25 time scale,
  symmetric 1.5 ms and 1.0 ms links): local trigger (stop tick = trigger
  tick, zero overshoot, both members same sample, outside motor undisturbed);
  relayed trigger (latency vs injected 2.5 ms, overshoot = latency x speed,
  reference vs ground truth, duplicate and stale stops after disarm);
  end of travel; already triggered; a trigger between the arm and the
  stream starts (`AlreadyTriggered`, K-798: starts refused, one taken up
  and stopped before its start tick, one accepted and dropped before
  take-up with the device's motion context held off); a start refused
  after another member ran (an error, K-798); sensor device vanishing; host relay
  loss; trigger at the first microstep; trigger racing the end of travel;
  spanning group without hub; every stop lost (keepalive fault, motors
  stop near the trigger, not at end of travel); first stop lost (resent,
  clean trigger); an error mid-queuing (started motor stopped, group
  disarmed); reference across device tick wrap; a stale stopped arming of
  the same (group, seq); poor clock model refused; keepalive parameter
  validation. The tests run one at a time (they share CPUs with their own
  simulator threads) and assert the clock error against the uncertainty the
  report states, not a fixed number; a `ClockQuality` refusal is retried
  like a caller would. `MemLink` delays are precise (sleep, then spin) so
  the injected delay does not add jitter. fw-core unit tests cover filter,
  slots, idempotence, stale seq, keepalive renewal, expiry and its start
  at the first alive, trigger winning over expiry, parameter bounds
  (incl. `min_ticks > i32::MAX`), start gate, disarm-while-moving, repeated
  `Triggered` after firing, arming conflicts, outbox-full retries, halt,
  trigger before stream start.
* Measured on the simulator (not hardware), 2026-11-26, 30 runs of the
  triggered tests idle and 30 under a parallel `cargo build`: 0 failures
  each. Cross-device tick error vs ground truth: at most 129 µs idle and
  249 µs under load, always inside the stated uncertainty (worst ratio
  error/stated 0.39 idle, 0.28 load); position error 0 to 1 µstep. One
  move under load was refused for clock quality and retried. Relayed stop
  latency about 2.5 to 2.7 ms with 2.5 ms injected (host relay itself 2 to
  15 µs); overshoot 13 µsteps at 20 kµsteps/s, matching latency x speed.
  (The first version claimed errors were always inside its stated bound;
  that was false: a second review saw 2 of 20 idle failures, ratio 1.13.)
* Further tests from the second review: asymmetric link (1.5/1.0 ms)
  shows a +243 to +260 µs bias, outside the stated bound, as expected;
  `Triggered` lost once/three times (repeat recovers), lost always
  (keepalive fault); leftover arming recovered; still moving at the hard
  deadline (`StoppedAtDeadline`); fw-core: second join of a live arming
  refused and the keepalive of the moving motor still expires, second arm
  refused, `group/list`.
* The asymmetric-delay bias is described under "Key idea" (bean blt-yumy).

### Not verified

Nothing here ran on hardware. The relay over real link types ran over
ptys (and SocketCAN only if a vcan interface exists, which was not the case
when it was written); pty latencies are not USB frame scheduling or a USB-CAN
adapter. Hardware check: hwtest 32 to 34.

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

## Precise-interrupt step output (ksk-3kkc, simulator only)

With precise-interrupt steps (`docs/motion.md` "Precise-interrupt step output") a triggered
stop lets the frames already placed play out (DECIDED 2026-11-29, as every
ordinary stop): the motor travels up to two motion ticks past the trigger
sample compared with the burst output (about 10 um at 50 mm/s homing at
10 kHz; about 20 um at the G0 timed build's 5 kHz). The reported position stays the pins' position. Benign: the
simulator homes X/Y one microstep apart from a burst run; the host's
trigger-position convention is still the burst staircase (a correction
needs the output's lead as a capability, a wire change, round B or later).
