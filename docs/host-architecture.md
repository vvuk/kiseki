# Host architecture

Status: partly implemented. `crates/kiseki-host` (client, clock model,
streamer, mirror, dynamic calls, relay hub, triggered moves) and the first
machine slice (`crates/kiseki-config`, `crates/kiseki-machine`,
`crates/kiseki-gcode`, `kiseki-printer`) exist; the sections "Link
threads", "Layering (implemented)" and "Machine (implemented)" describe
code. Everything else is the agreed direction for the host daemon (DESIGN):
no object model, no Python. The
print-time queue with lookahead is implemented ("Print-time queue").
The daemon was accepted 2026-11-30; where it differs from the
DESIGN text here, the daemon (and the code) wins. The daemon's first slice is
built on the simulator only (`crates/kiseki-printer`, `crates/kiseki-api`,
`crates/kiseki-httpd`): a daemon process that owns a
simulated machine, with a JSON API on a Unix socket and a loopback
WebSocket. It uses the layers below unchanged (`Machine`, `Interpreter`,
`Job`), on `kiseki-time` threads.

## Shape

- One Rust daemon per printer host, on a small Linux machine.
- Talks to multiple devices, one point-to-point link each
  ([protocol.md](protocol.md)).
- G-code parsing, kinematics and motion planning run here; devices only get
  per-motor segments, pin schedules and sensor configuration.

## Two timing domains, split at the planner

- **Command time**: sequential processing of commands (G-code, API calls,
  macros). Python extensions may run here.
- **Print time**: after the planner. Rust only, on dedicated threads:
  segment generation, streaming under credit, clock sync, device
  supervision. No Python on this path.
- Python per-move hooks are allowed upstream of the planner, batched
  (not built; see `docs/proposals/extensions-proposal.md`).

## Time (implemented: `kiseki-time`, PROPOSED)

Every host-side timestamp, sleep, timeout, deadline and blocking wait goes
through a `kiseki_time::Clock`, taken from the links
(`BlockingLink::clock`, default real): `Client::clock`, `Hub::clock`,
`ClockModel::new(rate, &clock)`, `Machine::clock`. The API:

```rust
Clock::real() / World::new(seed) -> Clock        // real time / a new virtual world
clock.now() -> Instant; clock.elapsed(t); clock.sleep(d); clock.sleep_until(t)
clock.spawn(name, f) -> Joiner<T>; clock.spawn_scoped(scope, name, f)
clock.spawn_daemon(name, f)                       // housekeeping: not counted for liveness
clock.can_block()                                 // false on a non-participant of a virtual world
clock.random_u64()                                // seeded in a virtual world
Monitor<T>: lock(), notify_all(), wait_until(deadline, |t| Option<R>)
Lock<T>: lock(), try_lock()                       // a mutex held across blocking
World: schedule(at_ns, callback), now_ns(), set_perturbation(seed)
World: set_stall_limit(d), set_time_budget(Option<d>), set_watchdog(Option<d>),
       shutdown(), pending_events(), participants()
```

There are no ambient `kiseki_time::{now, sleep, elapsed}` functions: they
silently fell back to real time on a thread outside any world. Code takes
an explicit `Clock` (`kiseki_time::current()` once, on a participant
thread, is the test convenience); a stray thread using a virtual clock
then fails loudly when it blocks ("not a participant").

* **Real** is exactly the earlier behaviour: `Instant::now`, real sleeps,
  condition variables, OS threads. Real hardware, ptys, the interactive
  CLI prompt use it.
* **Virtual**: a `World` is a discrete-event scheduler. Host threads stay
  OS threads but hold a run token: only one participant runs at a time and
  gives the token up only when it blocks through the clock. The next runner
  is the oldest runnable thread, else the earliest event in the order
  (virtual time, insertion sequence); virtual time jumps to it. Simulated
  devices and link deliveries are callbacks, not threads. Every choice
  depends only on the world's state, so a run is deterministic whatever the
  OS scheduler does; time never waits for real time.
* **Rule**: no `Instant::now`, `Instant::elapsed`, `SystemTime::now`,
  `thread::sleep`, `thread::spawn`, `Condvar` waits or `mpsc`
  `recv_timeout` in host crates outside `kiseki-time` and the real-time
  transports (`kiseki-link` `mem`, `serial`, `canlink` I/O): `clippy.toml`
  `disallowed-methods`, part of `cargo clippy --workspace --all-targets`.
  A thread blocked on a plain `std` mutex inside a world would stall it:
  data held across blocking uses `Lock` (the machine's state does).
  The lint list also covers `Scope::spawn`, `Builder::spawn_scoped`,
  `JoinHandle::join`, `park`, `yield_now`, `mpsc` `recv`/`iter`,
  `SyncSender::send` and `Barrier::wait`. A `std` mutex held across a clock
  block cannot be linted; the watchdog below catches it.
* **Failing fast** (PROPOSED, decisions.md "Virtual-time failure
  detection"): a virtual world never hangs silently.
  - *Deadlock*: participants doing periodic housekeeping (machine service
    loop, hub reader/writer threads) are **daemons** (`spawn_daemon`) and
    do not count for liveness. When every non-daemon participant is
    blocked without a deadline and nothing is scheduled, the world is
    deadlocked at once; when only callbacks (devices, link deliveries)
    and daemon wake-ups run, it is deadlocked after the stall limit
    (default 60 s of virtual time, `set_stall_limit`). Every participant
    then panics with a message naming each live thread, whether it is a
    daemon, what it is blocked in (`sleep`, `Monitor::wait_until`,
    `Lock::lock`, `join`), its source location and its deadline.
  - *Budget*: `set_time_budget(Some(d))` fails a world whose virtual time
    would pass `d` (default none).
  - *Panicking callback*: caught; the world is poisoned with its message
    and every participant panics with it. A panicking participant just
    ends (its `join` returns the error; `Lock` guards release).
  - *Watchdog*: a real-time thread per world fails it (message naming the
    token holder) when no scheduling step happened for 30 s of real time
    (`set_watchdog`; there is none in real mode): a real sleep, real I/O
    or a `std` lock held by a blocked participant.
  - *Lifetime*: when the thread that created a world ends (normally or by
    a panic), or on `World::shutdown`, pending events are dropped (this
    breaks the cycle world -> device callback -> link -> world) and the
    other participants unwind silently (`WorldShutdown` payload).
  - Deadline events of a wait that ends early are removed when the wait
    ends (deterministic: it happens in the scheduler's own state), so an
    idle world never jumps to a stale deadline.
* **LIMITATION: the host is infinitely fast in virtual time.** Host
  processing takes zero virtual time, so "host too slow to feed a stream",
  "start lead too short because of real processing", and relay latency that
  depends on OS scheduling cannot occur in virtual runs. The real-time
  tests (docs/development.md, "Time in tests") are the only coverage of
  those; an optional per-hop host processing cost is bean ksk-7q0o.

## Link threads (implemented: `kiseki_host::relay::Hub`)

- Every device link is split into a send and a receive half
  (`kiseki_link::SplitLink`, all link types). Per link the hub runs a
  **reader thread** (blocks on receive, timestamps each datagram right after
  the read, runs the stop/keepalive relay table, hands the rest to that
  device's `Client`) and a **priority writer thread** (writes queued
  prebuilt stop/alive messages).
- Client threads (planner side: streamer, requests, clock sync) write
  directly on the caller's thread under the link's send lock, first writing
  any queued priority messages. A stop therefore waits behind at most the
  one write in progress on its own link (bounded by the link's write
  timeout) and earlier stops, never behind another link or an alive; a
  stalled link blocks only its own writers.
- Reader-to-client inbox bounded (1024, oldest dropped, counted). A link
  error or a dead link thread marks the link failed; its client then sees
  errors (how the supervisor reacts to a failed link: OPEN with the fault
  policy). Details and the worst-case numbers:
  [triggered-stops.md](triggered-stops.md), "Relay over real links".
- `SCHED_FIFO` for the hub threads (`HubConfig::rt_priority`). Requested by
  default for a real machine (user decision 2026-11-26, bean ksk-56x5): the
  CLI sets `HubConfig::realtime()` (priority 10) unless the printer config
  says `machine { realtime-priority #false }` or `--no-rt` is given. Without
  the privilege it falls back to normal scheduling: one log line and
  `Machine::rt_status`/`Hub::rt_status`. Never for a simulated world: the
  library default (`HubConfig::default()`, `MachineOptions::default()`) is
  off, `Machine::connect` turns it off for in-memory links, the hub ignores
  it on a virtual clock, and the CLI does not ask for it with `--sim`.
  Granting the privilege: [development.md](development.md).
- The daemon is expected to put every device behind a hub (one reader per
  link is also what device supervision needs).

## Layering (implemented, PROPOSED)

```
 kiseki-printer (daemon, one-shots)   kiseki-gcode (G-code subset -> Machine calls)
                      \                /
                kiseki-machine::Machine            -- core API of the machine
                  | bring-up, supervisor, state, positions, homing
                  | kinematics -> planner -> per-motor segments
                kiseki-host (Client, Hub, trigger::run, tmc2209, clock)
                  |
                links (serial, CAN, in-memory simulator)

 kiseki-config (printer config, validated against kiseki-board files)
 kiseki-kdl (shared strict-KDL machinery of both file formats)
```

* `kiseki-config` is pure (files in, typed config out), no I/O to devices.
* `kiseki-machine` is the core of the planned daemon: every G-code
  command maps to one `Machine` method (`move_to`, `home`, `enable`,
  `disable`, `position`, `recover`, `shutdown`), so the future API layer
  calls the same methods. Its kinematics and planner modules are pure
  functions (tested without devices).
* `kiseki-gcode` keeps only modal state (G90/G91, F) and parses words.
* The simulator printer (`kiseki_machine::sim`, feature `sim`) builds
  `kiseki-sim` devices from the config's board files.
* Command time vs print time: the command thread queues moves, dwells and
  actions (`queue_move`, `queue_dwell`, `queue_action`) and returns; the
  machine's motion thread plans and streams them ("Print-time queue").
  `move_to`, `home`, `disable` are flush points (they wait for the queue
  first).

## Machine (implemented)

Code: `crates/kiseki-machine/src/{machine,homing,planner,kinematics}.rs`.

### State machine

```
 Disconnected --connect--> Connected --configure--> Configured --enable--> Ready
                                ^                        ^   <--disable--   |
                                |                        |                  |
                                +------ recover ---------+---- recover -----+
                                                 Faulted <---- any fault ---+
 any state --shutdown--> Shutdown (final: halt, release all motors)
```

* **open links** (`open_links_report`, before connect; `devices.rs`):
  `path=` opens that serial port; USB `id=` finds
  `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00` (or `-if01`, an
  image with a CAN bridge); a device with a `bridge "can"` node is opened
  first, then its interface is waited for (up to 5 s, existing and up) and
  checked by its USB strings in sysfs (`bridge.rs`, the simulator's model
  behind the same `NetProbe` seam; a missing interface names a failed
  bridging device as the cause); for each CAN
  interface, **bring-up discovery** (`kiseki_host::can_discovery::bring_up`:
  guard listen, refused if another host is active unless
  `OpenOptions::force_can_reset` / `--force-can-reset`; reset every node
  id; prefix search; twin check; assign node ids; stable identify of every
  node) and matching of the configured ids: an absent or duplicated
  configured id, or a discovery key held by two devices, is an error naming
  it and listing the ids found; devices not in the config are returned as
  notes. Discovery timeouts run on the bus's clock (virtual in the
  simulator). The node links that read the
  identity are kept for the session (a fresh link would restart the CAN
  framing counters). The simulator does the same on an in-memory CAN bus
  (`SimOptions::can_bus`). Device reset mid-session: the device falls
  silent (it has no node id), the machine faults on link loss; re-running
  discovery (a new bring-up) assigns it again. Re-assignment inside
  `recover` is not implemented (bean ksk-bzol).
* **connect** (`Machine::connect`): opens every device link behind one
  relay hub (`Hub`, reader + priority writer thread per link), identifies
  (stable identify: schema hash, protocol version, device id; then
  `kiseki/describe`: queue depth, capabilities), then checks against the
  config (every device is identified and checked, id, build hash and link kind, before any device gets a clock exchange, a fault clear or a host timeout): **device id** (when the config gives `id=`: `IdMismatch`),
  **build hash** (`DeviceInfo::board_hash` is the device build hash: the
  must-match word (CPU, flash size or boot2, bootloader offset, board-name
  hash, link kind) over the config hash of the board, the link name and
  the firmware options the config asks for, `PrinterConfig::expected_build`,
  `kiseki_board::build_word`; any difference: `BoardMismatch`, "ERROR:
  device `D` must be reflashed: it runs firmware that was not built for
  this config: <what differs>. Rebuild and flash the firmware for this
  device (`cargo fw build --config <printer config> --device D`)"; the cause names a
  generic-board build or an image from before the options were hashed when
  the hash is that of one, a config that cannot be built at all when
  `derive` refuses it, else the decoded difference (the fields of the word
  that differ, both sides in words, the device's board looked up among the
  board files beside the config's: `devices::known_boards`; an
  older firmware's hash; or "the config hash differs") and both hashes; a
  bench or test image (its terms and cargo features are in the config hash)
  is refused the same way; `MachineOptions::allow_firmware_mismatch`,
  `ks-printer serve --allow-firmware-mismatch`, turns the refusal into a
  warning), link kind (`LinkMismatch`), every used motor and input index exists
  (`MissingResource`), queue depth >= 4 and a stop-group slot, each
  stepper's driver (TMC2209 at the board file's address, or none:
  `DriverMismatch`). Clocks synced (24 samples). A device that does not
  answer identify: `NoAnswer` (after the 500 ms request timeout).
* **configure**: releases any motor left enabled by an earlier session,
  then `tmc2209::setup` per stepper from the config (current, hold
  fraction, microsteps, chopper, interpolation; verified; then the
  device's "configured" flag). A driver that does not answer:
  `DriverSetup { stepper }`, the machine stays Connected.
* **enable** energises every configured motor and waits `ENABLE_SETTLE`;
  **disable** releases all and clears homing (released motors can be
  moved by hand).
* Moves and homing need **Ready**. A move refuses unhomed axes
  (`NotHomed`) and targets outside `position-min..position-max`
  (`OutOfLimits`).

### Faults (simplest safe policy, PROPOSED)

* **Refused vs faulted.** Everything that can be decided before the first
  segment is sent is a **refusal** (`MachineError::Refused`, `OutOfLimits`,
  `NotHomed`, `StepRate`, `State`): nothing was sent, state and homing are
  unchanged. That covers bad numbers (NaN, infinite, non-positive feed),
  moves the planner cannot represent (too long, above a device's step
  limit, segments off target), a clock model still too poor after three
  re-syncs (moves and homing), and a homing plan that cannot run (either
  approach not queueable whole, a back-off the planner cannot represent, a
  retract target outside the limits): homing checks its whole plan before
  any motion. A failure after a homing stage moved the axis is a `Homing`
  error (every axis is unhomed, "Homing"), never `Refused`. A device that does not
  answer while preparing is a fault.
* Any device fault event, a failed link (`Hub::link_failed`), a device
  that stops answering (a clock sample or request times out), a move that
  does not end exactly at the mirror's position, any error after the first
  segment was sent, or `Machine::abort`: **the machine faults**. It posts
  `halt` to every reachable device, the culprit (if known) last, then
  collects the replies of the healthy ones (at most 200 ms each; the
  culprit's reply is not awaited), loses homing, and enters
  `Faulted(reason)`. Drivers keep their enable state (a halt keeps Z
  holding).
* **Release after sitting Faulted** (user decision 2026-11-26, bean
  ksk-5w78): printer config `machine { faulted-release-timeout 600 }`
  (seconds, 1 to 86400, or `"off"`; default 600 s = 10 minutes). Once the
  machine has been Faulted that long, the service releases every driver on
  every reachable device. `recover` before that cancels it (the timer
  starts again at the next fault). The service wakes exactly at the
  deadline (`Status::release_started_at`). The release never waits under
  the machine lock: per device the release requests go out fire-and-forget
  and the next service passes pick up the replies (liveness keeps flowing,
  `status` and `recover` stay prompt); a device counts as released only
  when every motor confirmed, a silent or refusing device is retried every
  1 s (`Status::unreleased` lists the ones still pending), and
  `fault_released`/`fault_released_at` say when all confirmed.
  `Status::release_in` is the time left before the release starts; the CLI
  `status` prints all of it. Timing uses the `kiseki-time` clock.
* While faulted every motion command fails with `Faulted`. The host is
  still alive, so it keeps every device whose link works hearing from it
  (liveness-only service: a fire-and-forget `kiseki/host/alive` every 250 ms,
  events discarded); no device releases its drivers at its host-loss
  timeout while the user investigates. The host-loss release is for a
  lost host only.
* **recover** (`M999`): clears every device's fault, waits until every
  motor is idle, re-reads every position (re-anchor), re-syncs clocks and
  goes to Ready (all motors still enabled), Configured (released all if
  some were not) or Connected (a driver lost its configuration). It fails
  and stays faulted while a link is lost or a device does not answer.
  Its wait for idle motors keeps the other devices alive. Homing stays
  lost. Called while not Faulted it still asks every device for a latched
  fault the machine has not seen: if one held a fault the machine faults
  and recovers as above, otherwise nothing changes (homing kept).
* **connect** reads and clears each device's latched fault (e.g.
  `HostLost` from a previous session) and reports it
  (`Machine::cleared_faults`; the CLI prints a warning naming the device
  and the fault); bring-up then continues. A lost link needs a new machine (the host does not
  reattach).
* A homing approach that simply does not trigger is **not** a fault (the
  move ended at rest): the axis stays unhomed, the machine Ready.
* Measured on the simulator: a device that vanishes mid-move (muted) is
  noticed by its next clock sample's timeout: 0.5 s request timeout plus
  up to one 100 ms sample interval after it vanished (504 ms measured);
  the other devices are halted at that moment and `move_to` returns right
  after (503 ms). Before the fix the dead device's halt reply was awaited
  first, so the call returned after about 1.0 s. Faster detection (device
  keepalive for moves, shorter request timeout): bean blt-ii22.

### Heaters and fans (PROPOSED, 2026-11-27)

Thermal reports are processed in every service pass (also in Faulted,
for readings, with heaters held off) and inside the triggered-move wait
(one mechanism with the periodic tasks: "Thermal with continuous motion").
A host thermal alarm (`kiseki_thermal::monitor`) is a machine fault.
**Every machine fault turns every heater off first** (targets 0, duty 0
sent), then the halts; `shutdown` and `Drop` too. Heater commands work in
Connected, Configured and Ready; Faulted refuses them until `recover`.
Details: [thermal.md](thermal.md).

### Halt and exit paths (PROPOSED)

* **A halt is never starved (the halt-pending rule, impl).**
  `Machine::halt` must take the machine lock to fault the machine, and
  `kiseki_time::Lock` is not fair: a thread that releases and locks again
  at once (a job runner going to its next line) can win over a waiter,
  and every operation used to clear the abort flag when it started
  (`begin_op`). A stop landing at the end of one operation then waited
  for all the following ones (7.2 s across six `G28 X`, 27.7 s with a bed
  mesh). As built (`HaltGate` in `machine.rs`):
  1. `halt` raises a halt-pending marker (with its reason) before
     anything else, then the abort flag, then takes the lock with
     `Lock::lock_urgent`: from that moment no `lock`/`try_lock` caller
     takes it first. It applies the fault under the lock and only then
     lowers the marker.
  2. While the marker is raised: `begin_op` (every operation's start:
     moves, homing, probing, mesh, z-tilt, probe calibration, enable,
     queued motion from idle) refuses and faults the machine at once
     with the halt's reason, before anything moves; every clear of the
     abort flag (`begin_op`, the heat wait's start and end, a range
     wait's poll that ends on it, `clear_abort_after_command` at the end
     of a console line or a job, `recover`)
     goes through `clear_abort`, which leaves it raised (SeqCst: either
     the clear sees the marker, or the halt's later store of the flag
     follows it), so every abort check inside an operation still ends it;
     `Machine::recover` refuses, and `Inner::recover` checks between
     every device request and before its alignment move; `enable` checks
     before energising each driver.
  3. A fault applied while a halt is pending (no device to blame) takes
     the halt's reason, not the operation's "aborted".

  `clear_abort` also leaves the flag alone while a front end holds it
  (`Machine::hold_abort`, K-142): the daemon takes the hold for each
  abortable command it starts, so a `machine.abort` that lands before the
  command's operation starts is not cleared by `begin_op`, nor by a heat
  or range wait the abort ended (under a hold the flag is consumed when
  the command ends, not by the wait); the hold ends with the command, a
  whole job included, and clears the flag then.

  The bound: the halt runs when the current lock holder ends, and every
  holder ends on the abort flag at its next poll (move supervision and
  triggered approaches about 1 ms; homing, mesh and z-tilt stages; the
  enable settle within 20 ms), or on the marker at its next device
  request (`recover`: one round trip, one request timeout of 0.5 s if a
  device does not answer). A heat wait, a dwell and queued motion do not
  hold the lock across their waits. Short entries (`M104`, fans, status)
  hold it for microseconds and cannot start while the halt waits. Without
  a daemon nothing else changes: `ks`'s signal halt is now prompt
  too. Tests: `crates/kiseki-machine/tests/integration/halt.rs`; daemon sweeps in
  `crates/kiseki-printer/tests/integration/daemon.rs`.
* The standalone `ks --config` (removed in slice 6 of
  the binaries split; the one-shots of `ks-printer` have
  their own signal rules) handled SIGINT and
  SIGTERM (`ctrlc` crate, MIT or Apache-2.0), installed before bring-up: `Machine::halt` (abort: the
  running operation returns promptly; then a machine fault: heaters off,
  every device halted; a homing approach is stopped and disarmed at once,
  also between homing stages; the axis is left unhomed). The motors are
  **kept enabled** (no release; the devices' host-loss timeout releases
  them once the host is gone): user decision 2026-11-27. Exit code 130
  always. Inside a `print` job the first signal cancels the job cleanly
  (see "Print jobs"), the second halts as above. A signal during bring-up lets it
  finish (or fail, which releases what it touched), then shuts down and
  exits 130. A second signal exits at once. `Machine::abort` with no
  operation running has no effect (the flag is cleared when the next
  operation starts; a halt's is not, see above). A signal during the
  driver settle of `enable` ends it within 20 ms and faults the machine
  (test `a_signal_during_enable_ends_it`, removed with the standalone path).
* Dropping a `Machine` without `shutdown` halts every device and releases
  every motor, best effort, at most 200 ms per request.
* SIGKILL (or a crash) cannot be handled. USB (STM32 CDC-ACM): the
  kernel closes the port, DTR drops and the firmware stops motion at once
  (`host_link_lost`, a `HostLost` `StopMotion` fault if something ran);
  drivers stay enabled until the host-loss timeout (default 5 s) releases
  them. CAN, pty and the in-memory simulator see no disconnect: the
  segments already queued run to their end (at most the queue depth of
  planned motion, ending at rest), then the timeout releases the drivers.
  A Z axis may drop at the release. The next connect reports and clears
  the latched `HostLost`. Hardware test 43.

### Clock maintenance (PROPOSED)

* A background service thread samples every device's clock every
  `clock_interval` (100 ms) while the machine is idle and polls events
  (faults) and link state. It only `try_lock`s the machine, so it never
  waits for an operation; an operation in progress (a move) runs the same
  service pass from its own wait loop. A model is therefore never older
  than about 100 ms, which satisfies the triggered-move `ClockPolicy`
  (1 s, 350 µs; the uncertainty limit is per device, `max-clock-uncertainty-us`
  in the config) and the move check (same values) without
  explicit re-syncs; the re-sync in those checks remains as a backstop.
* With the 128-sample window that is 12.8 s of history.
* **What the model fits and what its uncertainty means (ksk-23tv).** Each
  exchange gives (send, device tick, receive); the midpoint is the
  reading's host time. A reply that waited on the way back has a late
  midpoint, by half the wait. On a full-speed USB device behind a hub's
  transaction translator (the Trident's Manta and its CAN adapter behind
  the FE1.1S on the CM5) the reply waits for the host's next poll, up to
  one 1 ms frame: round trips spread evenly over about 1 ms and the extra
  part is one-sided (measured: the mean residual falls as minus half the
  extra round trip). So the fit (`ClockModel`, least squares) uses only
  the fastest samples: candidate fits over the 8, 12, 16 and 24
  lowest-RTT samples of the window (newest first among equal round
  trips), the one with the least figure 100 ms after the newest sample
  kept. `uncertainty(at)` is
  `sum |w_i(at)| * E_i + W/2 * min_a (|at - a| + sum |w_i(at)| * |x_i - a|)`
  over the kept samples, `w_i` the fit's weights for a prediction at `at`
  (so extrapolation grows it), with
  `E_i = (rtt_i - rtt_min)/2 + max(3 s, gap) + 1 tick`:
  * half the sample's extra round trip over the best kept one;
  * the best sample's own unseen wait, which every kept midpoint shares:
    the larger of three residual standard deviations of the kept samples
    and an order-statistic estimate from the window's 24 lowest round
    trips (near the least round trip the waits behave like a Poisson
    process, so the best wait is exponential with the mean spacing; the
    factor on the spacing is set for a 1e-4 chance per window that the
    best wait exceeds it);
  * the reading's quantisation;
  * `W` = 3 ppm: a clock rate that wanders within a 3 ppm band across the
    window (host clocks under NTP discipline change frequency at an
    update) is covered exactly, whatever its shape (the anchor `a` may be
    any instant; the least is at the weighted median of `at` and the
    samples, so a tight burst extrapolated costs about `W * |at - burst|`).

  With fewer than 10 samples each counts with half its round trip, a bound
  whatever the split (the statistical terms are not trusted on so few).

  Two consistency checks run on every new sample and restart the fit from
  the recent samples when they fail (the window then grows back):
  * a break test: the residuals of the whole window, corrected for the
    part that goes with the round trip and clipped against heavy tails;
    the newest 3, 6, 12 or 24 samples off the line the older ones follow
    by more than 5 standard errors and by more than half the per-sample
    floor keep only themselves (at least 16). A rate step shows as a ramp
    in the newest residuals: a 20 ppm step on a narrow symmetric link is
    caught in about 0.4 s, a link that turns noisy in under a second;
  * every sample of the window must lie within its own allowance of the
    line (half its extra round trip, the per-sample floor, the line's own
    figure there); a violation halves the window (to at least 16; a
    violation left at 16 widens every `E_i` by it).

  What it rests on, and so what the figure is: a high-confidence bound,
  not a certain one. It assumes the two directions have the same *base*
  delay (a constant asymmetry is invisible, triggered-stops.md,
  blt-yumy); that the sample instants are not locked to the link's poll
  grid and the grid is at most one 1 ms frame (next item); that the waits
  near the least round trip are spread enough for the order-statistic
  term; that the rate wanders within 3 ppm or steps by enough for the
  break test.
  Measured (unit tests in `clock.rs`, the review's link models; truth
  known): no prediction over its figure in 1.15 million checks per link
  family (1000 seeds × 600 samples, at each sample and 100 ms later) on a
  1 ms reply frame grid (two phases), a frame grid with request jitter,
  one-sided exponential request waits and symmetric Pareto jitter (alpha
  1.1 to 3); worst error/figure 0.78 (frame grid), 0.58 over 6000 seeds of
  symmetric jitter with outliers. The break test fires falsely about once
  per 60 000 samples on the heavy-tailed links (never on the frame grid);
  the figure is then that of a 16-sample window for about a second (4.5 ms
  at Pareto alpha 1.5, 10 ms at alpha 1.1). The figure is checked only at
  a run start, where the move check's re-sync recovers it (in measurement
  it never refused: 0 of 46); a false break during a run changes nothing.
  Windows of 3 to 32 samples on the frame
  grid: none over in 20000 seeds each except 1 seed at 28 samples (1.07).
  Rate steps of 2, 5 and 20 ppm at a random point, on a symmetric narrow
  link (100 µs plus 0 to 10 µs each way) and on the frame grid: covered at
  every check on the frame grid (worst 0.78) and for 2 and 5 ppm on the
  narrow link; at 20 ppm on the narrow link one seed in 100 reaches 1.04
  in the first half second after the step; the real error on the narrow link at most 5,
  8 and 13 µs (the rule before ksk-23tv: 3.6, 7.4 and 27 µs, figure
  exceeded at 20 ppm). Not covered: steps of 50 ppm for their first
  half second or so (1.6 to 1.9 times, frame grid and narrow link); a 20 ppm step on a narrow
  heavy-tailed link (Pareto, alpha 3) for its first 0.6 s or so (up to
  1.7 times, in 15 of 30 seeds); the same link turning noisy at the moment
  of a 20 ppm step (4.7 times; 56 before the fix round); steps of 100 ppm
  and more for their first second or so (2 to 9 times); a 50 ppm step
  inside a 10 s gap without samples (2.9 times); a reply grid coarser than
  1 ms (10 to 33 times).
  It replaced a lower-half fit whose allowance of half the median extra
  round trip put the figure at 600 to 1100 µs on the Trident (enable
  refused) while its real error was under 200 µs.
  Replayed on the Trident traces sample by sample (`clock.rs` test, our
  own data in `crates/kiseki-host/testdata/`): figure at most 266 µs
  (Manta) and 326 µs (EBB36) once 50 samples are in, never below the
  error against the traces' own fast-sample line (worst error/figure
  0.54; that line is checked against the samples under 250 µs, which are
  within 125 µs of the truth whatever the asymmetry). Before 50 samples
  (the first 5 s after a connect) the figure can be higher; the re-sync
  in the move checks covers that. After `recover` (8 samples) the figure
  counts each sample's half round trip, so the first move usually
  re-syncs once more. That check's 3 re-syncs still run out in about
  10 % of cases on a 1 ms frame link (46 % on wide symmetric jitter), and
  on the queue path the refusal is a fault (bean for more tries or samples
  after `recover`).
* **Dithered sample instants.** A request sent at a fixed period meets
  the same phase of the poll frame every time. If that phase is a slow
  one every round trip is equally long, nothing shows the late midpoints,
  and the figure understates the error (the Trident: 60 to 120 µs stated,
  about 400 µs real, with samples 2 ms apart). Every clock sample therefore
  goes out at a random 0 to 1 ms offset (`kiseki_host::clock::sample_dither`,
  from `kiseki-time`, so seeded and deterministic in virtual time): the
  background service's sample (a 0 to 1 ms sleep before it, under the
  machine lock), every `Device::sync_clock` burst (connect, the move
  checks' re-syncs, homing and probing; gaps are the requested gap minus
  0.5 ms plus the dither, so a burst takes as long as before), the
  queue's asynchronous samples during a run (each is due the lifeline
  interval after the last reply less a random 0 to 1 ms, and the motion
  thread wakes at that instant rather than at its next 1 ms pass, which
  would put every request at the pass grid's phase), and the
  `ks-device clock` command. The stop relay and the trigger
  keepalives run on the hub threads and never wait for the machine lock,
  so the background sample's sleep delays neither. The motion thread is
  not exempt: during a print it samples the devices that are not in the
  run (a sensor-only device, the Eddy USB) with the same 0 to 1 ms sleep
  under the machine lock, so it stalls up to 1 ms per 100 ms, harmless at
  the 100 ms lead.
  The span assumes replies wait at most one 1 ms frame: full-speed USB
  bulk endpoints are polled every frame, high-speed ones every 125 µs,
  and the CAN adapters are full-speed bulk. A link whose replies sit on a
  coarser grid (an interrupt endpoint with a longer interval, a bridge
  that batches) would meet only part of the grid's phases and is not
  covered; no supported board has one, and nothing detects it.
  Simulator tests put the replies on a 1 ms frame grid
  (`vlink::VirtualLink::frame_handle`, `SimOptions::frame_up`): idle, the
  figure covers the error and the Trident config enables; during a
  queued print the figure covers the error at every check (47 to 227 µs
  stated, worst error/figure 0.35) (`kiseki-machine/tests/integration/clock_frame.rs`);
  with the dither off both idle checks fail (error 440 µs, figure 10 µs),
  and with the asynchronous samples sent at the next pass the print check
  fails (it said 0.3 µs against a real 440 µs before this was fixed).

### Host liveness and the device host-loss timeout (PROPOSED, 2026-11-27)

Every device releases its drivers after its host-loss timeout without a
host message (protocol 9, [protocol.md](protocol.md) "Host-loss
watchdog"; default 5 s, minimum 1 s). The printer config sets it per
device (`host-loss-timeout`, [config.md](config.md)); `Machine::connect`
sets it on each device right after identify and checks the reply. A
healthy host must keep **every** device fed, also those an operation does
not involve. Only commands and the session's lifeline restart a
device's timer; reads never do (ksk-ah7s, PROPOSED; [protocol.md](protocol.md)
"Host liveness"). The machine's clients are sessions
(`Client::set_session`), so every clock exchange below goes out as
`kiseki/host/alive`, the lifeline, at the same instants and size as the
plain `kiseki/clock` read it replaced; every lifeline period is at most
`LIFELINE_MAX_PERIOD` (250 ms, a quarter of the 1 s minimum timeout).
Sources of traffic, and the gaps found and fixed:

* Idle, `sleep`, G4 dwell, a paused print, a blocked stdin read in the
  daemon waiting for its next client command (Z held; it replaced the
  standalone interactive prompt, `kiseki-printer/tests/integration/idle_liveness.rs`): the background clock service (a lifeline to every device every
  100 ms; it runs whenever the machine lock is free). Nothing to fix.
  Held for 10 minutes at a 1 s timeout on the simulator
  (`kiseki-machine/tests/integration/liveness.rs`, USB, CAN, probe-only RP2040).
* Moves (`execute`): the wait loop runs the service pass for all devices.
  Nothing to fix.
* Driver setup (`Machine::configure`, holds the lock for the TMC setup of
  every stepper): **gap**, a device waited for all other devices'
  setups. Fixed: a service pass between steppers.
* Triggered moves (homing; `kiseki_host::trigger::run`, holds the lock for
  the whole approach): **gap**, the wait loop only received, so with a
  local trigger no device heard from the host for the whole move (a 3 s
  homing approach tripped a 1 s timeout on both devices in the machine
  test). Fixed: a fire-and-forget lifeline (`Client::send_alive`) to
  every device every `HOST_ALIVE_INTERVAL` (250 ms) during the wait.
* Streaming (`motion::Streamer`, also the raw CLI `move`):
  **gap**, during a long segment nothing may be due for seconds. Fixed:
  the same 250 ms fire-and-forget lifeline (also from the raw CLI, which
  is otherwise not a session).
* `Machine::connect` itself: devices connected later delay the earlier
  ones only by their identify and clock sampling (well under 1 s).
  Identify and describe do not restart a device's timer (ksk-qung): pass 1
  (identify every device before any is started) is not session traffic,
  so a device still enabled from a dead host can release during pass 1;
  pass 2 then clears and reports its `HostLost` like any fault from a
  previous session. A refused bring-up (any error of pass 1) sends the
  devices nothing beyond identify and describe, and their timeouts run on.
  A bring-up that fails after pass 1 has started some devices (clock
  exchange, fault clear): before it returns, every started device is
  halted, its heaters set off and every motor released (best effort,
  200 ms per request, a mute device skipped; `Started::make_safe` in
  `connect_inner`, `Machine::abandon` for a failure of
  `Machine::start_with`'s driver configuration; also on a panic, as the
  stack unwinds). The config's host-loss timeouts are set last, after
  the driver configuration in `start_with`, so a failed bring-up leaves
  every device's timeout as it was (ksk-qung fix round; PROPOSED).
  Residuals, as in [protocol.md](protocol.md) "Host-loss watchdog": a
  dead host's `Off` survives and then has no backstop on a board the
  cleanup cannot reach; a panic elsewhere or a kill mid bring-up leaves
  only the device timeout. A second process no longer reaches a board
  another process owns: every device is claimed (an exclusive `flock` per
  device, `kiseki_link::owner`) before any is opened, and refused with
  the owner's pid and program. A serial node opened by any path also
  claims the USB identity of the board behind it (read from sysfs and
  the by-id links, nothing sent), so a board a daemon or a `ks
  --config` session owns by id is refused under every name, also while
  its port is closed (absent, re-enumerated under another `ttyACM*`,
  between retries); a USB board's node lock goes with its port
  (ksk-67fo).
* Dropping the `Machine` without `shutdown` (host exits) halts every
  device and releases every motor, best effort, at most 200 ms per
  request (`impl Drop for Machine`; see "Halt and exit paths"). Where a request
  does not get through, the device releases its drivers at its timeout.
  `Machine::shutdown` does the same and reports errors.

Tests: `crates/kiseki-machine/tests/integration/host_loss.rs` (1 s timeout on both
devices of the CoreXY example: 3.5 s idle, 3.5 s dwell, a 4.5 s homing
of X with the toolhead device uninvolved; no fault, nothing released),
`crates/kiseki-host/tests/host_loss.rs` (streamer over a 3 s segment with
a 1 s timeout; device-side expiry, off, disconnect, reconnect).

### Position convention (PROPOSED)

* The host's continuous motor position is `c = raw - 1/2` microsteps:
  microstep `n` is the device range `[n, n+1)` and its middle `n + 1/2` is
  host position `n`. Move targets are whole `n` (device `n + 1/2`), so wire
  rounding (< 1e-3 µstep) never reaches a neighbouring microstep.
* The device emits a step whenever the whole part of `raw` changes, so a
  motor physically stands on `floor(raw) = round(c)`. Positions, the
  toolhead and homing references use that microstep.
* `round(-c) = -round(c)`, so a motor and its direction-inverted twin
  (gantry Z motors) stand on mirrored microsteps, **provided they start
  mid-step**. A device boots at `raw = 0`, the edge of a microstep (`c =
  -1/2`, a rounding tie), where the first move split an inverted and a
  plain motor by one microstep (found in review: +0.5 µstep constant
  homing error with two of four Z motors inverted, physical Z motors 2
  µsteps apart). Hence **`enable` (and recover) aligns** every motor to
  the middle of its microstep with a half-step move that emits no step.
  Measured after the fix: 0.0 µstep reference error and identical
  physical Z motors, relayed (4 Z, two inverted) and local (two Z, one
  inverted).

### Moves (single move to rest, PROPOSED)

* `move_to` plans a straight toolhead move from rest to rest
  (`docs/motion.md`, "Planner"), maps it through the kinematics to every
  motor's microstep target, builds each motor's order-2 segments per
  device (phase lengths in that device's motion ticks from its fitted
  clock rate; speed capped by each moving motor's device step limit,
  `Capabilities::max_steps_per_tick`), and sends them with one host start
  instant converted to each device's tick through its clock model.
* The lead is `lead` (100 ms) or more: 3 x the cost per request x the
  requests sent up front + 20 ms. A request costs the measured host time
  per request (an average learned from earlier moves, 2 ms before the
  first), but at least the device's recent round trip (its clock model's
  `recent_rtt`: the median of the newest 5 clock samples, 0.5 s at the
  100 ms clock interval, never below the least in the 64-sample window):
  the requests are sequential and each waits for its reply, so a slow
  up-link costs its round trip per request from the first move on
  (ksk-6kxy: with the 2 ms start value a 20 ms up-link underran the
  enable's first move, the microstep alignment, on one board or two). The
  print-time queue's runs (one start per motor) and the triggered moves
  (every member's segments, `kiseki-host` `trigger.rs`) take the same
  round-trip floor. Limits: a link that slows **within the last half
  second** before a move is not yet in the figure, and while slow and fast
  samples mix in the window the clock model's quality check may refuse a
  homing ("clock model too poor"); both end safe (a refusal, or a
  "segments reached the devices after the start time" fault). **With a
  heater on**, the up-front send phase (requests x round trip) runs
  without heater service: above about 80 ms up-link on two boards or
  150 ms on one, enable ends in a device `HeaterDeadline` fault (heaters
  off) instead of a "link too slow" refusal; up to 60 ms (two boards) and
  100 ms (one board) it reaches Ready (bean ksk-tsah). Every motor's start goes out first;
  if the very first start is already in the past (nothing runs yet) the
  move is retried with twice the lead (3 times); a later start or segment
  arriving late faults.
* Segments beyond the device queue (a slow, long move) are fed under
  credit while the move runs: each ack and `Credit` topic gives the free
  slots, a position probe every 50 ms counts completions when credit is
  overdue, `QueueFull` only waits. Triggered (homing) moves stay limited
  to the queue (bean blt-em7r) and are refused up front when longer.
* The machine then services the devices until the planned end and checks
  every motor stopped exactly at its mirror end position (bit-exact).
* `move_to` (single move) waits for the print-time queue first; each
  single move is its own stream after the previous one ended (a pause of
  about `lead`). G-code uses the print-time queue instead.
* Measured on the simulator (two devices at +90 / -130 ppm, symmetric
  0.3 / 0.8 ms links, time scale 0.5): start skew between the devices'
  first samples 0.4 to 5.6 µs (stated bound = sum of both clock models'
  uncertainty at the start instant, 58 to 77 µs); end skew up to 74 µs,
  under one motion tick (phase lengths are whole motion ticks of each
  device).

### Homing (implemented)

`crates/kiseki-machine/src/homing.rs`: per axis from the config: (Z with
`xy-position`: move there, inside the X/Y limits; needs X and Y homed),
read the endstop (`kiseki/input/levels`): an input with no pull anywhere
that reads triggered -> refused before any motion (floating input, almost
always a missing pull-up); pressed -> back off 2 x retract away from the
endstop (an axis resting on its switch), bounded by the axis limits when
the axis was homed before, otherwise a **blind move of 2 x retract** (4 mm
for the Ender 3 Z, 6 mm for the CoreXY Z); still pressed -> error before
any approach. So a wrong `trigger=` on a pulled input costs one blind
back-off, not an approach; fast approach (at most the
axis travel + 2 x retract; already triggered at arm: back off once more),
retract to `position -/+ retract` (absolute, limit-checked), slow approach
(at most 2 x retract), retract again (absolute, limit-checked: overshoot
does not stay). With `second-approach #false` (bean ksk-wvv1) the retract
and slow approach are left out: the fast approach's trigger tick is the
reference, then the final retract; the plan is still validated whole
before any motion. Only the approaches and the back-off before the axis is
known move outside the soft limits. **Before the first homing on real
hardware verify the endstop polarity with `endstops` (switch open and
pressed) and the direction with a short move**: a wrong direction or a
dead sensor drives the axis into its far end for up to travel + 2 x
retract at homing speed. Each approach is one
`trigger::run` with every motor of the axis in the stop group (CoreXY:
both A and B for X or Y; Z: all Z motors, stopping on one motion tick of
their device) and the sensor on any device (host relay with keepalive
when it is another one). The reference is the microstep each motor stands on at
the trigger tick (mirror; "Position convention"); motors that move only this axis (cartesian,
every gantry Z motor) are referenced individually, coupled ones (CoreXY)
by a shift along the axis. ClockQuality refusals are retried 3 times,
then refused (not a fault).
**Through the kinematics**:
homing asks `homing(axis)`. `PerAxis` (cartesian and CoreXY, every
axis) is the sequence above: the back-offs, the approaches' segments and
the reference are the axis distance times each motor's `const_share`
(config load refuses a homing axis with a motor lacking one), and no
toolhead position is needed before the reference is set: the axis's
coordinate for the travel and progress numbers comes from the toolhead
when the kinematics gives one (always for the linear kinds) and otherwise
from the axis's own motors (then the reported correction is 0); after
the reference the retracts and the back-off bound of a homed axis read
the axis on its own motors where there is no position (motors that move
only this axis; a coupled motor needs a position at the trigger), and
the stages that need X/Y (Z's move to `xy-position`, the eddy coil's
check or move) are refused before motion with a homing text, never "home
first". `Motors` (towers, a polar angle; declared, not built) is refused
for every named axis before the first one moves (`home`, `G28`,
`STALLGUARD_TUNE`, and Z for Z tilt, which re-homes Z).
Outcomes: `NotTriggered` -> `Homing` error ("did not trigger within N
mm"), already triggered after backing off -> `Homing` error ("stays
triggered"), `Fault`, `StopUnconfirmed`, `StoppedAtDeadline` and any
triggered-move error -> machine fault (one exception, eddy probe only: a
`StopUnconfirmed` approach step where every motor's position at the
trigger tick is its planned end and that is where it stands ends the
approach normally and is reported in the homing notes; PROPOSED,
`docs/eddy-probe.md` "Approach bounds"). ClockQuality after the retries
is a refusal on every homing path (switch endstop, sensorless, eddy
probe; Z tilt and mesh probing refuse too). A `NotTriggered` where some motor
stopped short of its planned end (the read-back differs from the planned
end: a device that drives a motor of the approach was halted from
outside, by another client's `kiseki/halt`, or stopped by itself with no
fault event) is not "did not trigger": it
faults the machine like a device fault (halt all, homing lost,
`Faulted("homing X: device(s) ... stopped the motors before the end of
the approach with no trigger (halted from outside, ...)")`); switch,
sensorless and eddy-probe homing share this (`Inner::ended_early`,
`halted_approach`; test `tests/integration/homing_halted.rs`, eddy
`a_device_halted_from_outside_mid_approach_...`); probe-at-point
descents (Z tilt, switch-probe bed mesh) do the same, worded "probing:
device(s) ... stopped the motors ..." (`tests/integration/ztilt.rs`
`a_device_halted_mid_descent_...`). Each device is named once. A
device that holds only the sensor (relayed trigger: the Trident toolhead
probe, the Eddy USB) halted mid-approach usually stops the motors through
the motor device's keepalive (a `KeepaliveLost` device fault). Halted in
the last keepalive timeout before the disarm (the motors at their planned
end, during the settle), it stops nothing; so after a wait with no
trigger the host asks the sensor device for its group list just before
the disarm, and an arming that is gone (a halt or reset disarms
everything) is reported in `TriggeredReport::lost_arming`. `ended_early`
counts that too, so the machine faults with "device(s) <name> holding
the trigger lost its arming during the approach with no trigger (halted
or reset from outside)" instead of "did not trigger" (K-355, no wire
change; tests `homing_halted.rs`
`a_sensor_only_device_halted_at_the_end_of_the_approach_...`,
kiseki-host `sensor_device_halted_mid_move_is_reported_as_lost_arming`).
The guarded eddy travel and probe-at-point descents share the check.
A sensor device that answers neither the group list (not even late:
a reply that misses the list's short timeout still arrives before the
disarm ack and counts) nor its disarm is reported in
`TriggeredReport::unanswered`, and `ended_early` counts that as well
(user, 2026-12-15, `docs/decisions.md`): the machine faults with
"device(s) <name> holding the trigger did not answer in time after the
approach with no trigger". This holds for a guarded eddy travel too, so
a sensor link that stalls through its disarm at the end of a travel
faults the machine mid-print; a link that only got slower (test
`a_sensor_link_that_slows_at_the_end_of_the_approach_is_a_healthy_miss`)
does not. A sensor device that is fully silent there usually also trips
the motor device's keepalive, and the machine faults with that device
fault instead (`a_sensor_only_device_silent_at_the_end_...`). A silent
sensor device costs the list's timeout (50 ms) plus its disarm's 500 ms
client timeout. Before every blocking request after the wait the host
sends every device a lifeline once the last ones are 250 ms old, and a
motor device that did not answer its disarm ends the run instead of
being read back; so up to the return of the triggered move no device
waits longer than 250 ms plus one client timeout and a few round trips
for a host message, under the 1 s minimum host-loss timeout
(`docs/triggered-stops.md`, `run` step 7). Remaining limit: a halt
between the group list and the disarm is not seen (the result is "did
not trigger" with the machine Ready). The extra round trip costs every
no-trigger triggered move (an eddy guarded travel above all) one request
before its disarm. A healthy missed
trigger (every motor ran to the planned end) stays a `Homing` error and
the machine Ready. Measured (simulator): local
endstops reference error 0 µsteps; relayed toolhead Z probe with 1.0 /
1.5 ms links: stop latency 2.7 to 2.8 ms, stated uncertainty 0.10 to 0.13
µm, error vs simulated truth 0.0 µstep with all four Z motors on the same
physical microstep (the earlier +0.5 µstep was the boot-origin bug under
"Position convention", not simulator modelling).

**A failed homing unhomes every axis** (user decision 2026-12-06): once
anything of a `Machine::home` call moved, any failure (fault, abort,
link loss, no trigger, stays triggered after the back-off, a sensorless
check after the approach, an eddy probe error, a later axis of the same
call refused) leaves X, Y and Z unhomed, also an axis the same call had
just homed and axes it did not name; the machine stays Ready unless the
failure was a fault. A later axis refused after an earlier one moved is
reported as a `Homing` error ("after an earlier axis of this homing had
moved: every axis is unhomed"), never as `Refused` (for Z homing in
place refused at the X/Y home corner the text names `G28 X Y`, the move
and `G28 Z`). A refusal before anything moved changes nothing (a
`Refused` plan, or a plan check that answers `Homing`, such as Z at an
`xy-position` with X unhomed). Any other error before anything moved
unhomes the axis being homed and no other: an endstop that cannot be
read, a switch that reads triggered at the far end of the axis, an eddy
probe reading that is not plausible or cannot be taken before the lift,
a known Z at or below the approach floor, the device refusing to arm the
eddy trigger or the first step's clock check (both before any Z step),
the coil's move to `xy-position` refused by the limits. A fault counts
as motion even when it cuts a move before it reported back (abort, link
loss): it has unhomed every axis anyway. Two rare cases count as motion
although nothing moved, on the safe side: a sensorless DIAG that turns
active between the standstill check and the arm (the device reports it
at arm time), and an eddy reading already past the range entry height
when the far move is armed. `Machine::home_moved` also returns whether anything moved; the
G-code layer uses it to clear the G92 offset, applied offset and z-hop
of every axis the failed `G28` unhomed (the same rule as
`STALLGUARD_TUNE`, `Interpreter::clear_unhomed`). Z tilt's re-home of Z
keeps its own failure handling (only Z unhomed unless it faults).
Tests: `crates/kiseki-machine/tests/integration/g28_unhome.rs`,
`crates/kiseki-gcode/tests/integration/gcode.rs` `failed_g28_*`, `refused_g28_*`,
`g28_*_clears_every_offset` (abort, link loss, device halt).

**Z homing with an eddy probe** (PROPOSED, `crates/kiseki-machine/src/probe.rs`,
[eddy-probe.md](eddy-probe.md)): an axis with `endstop eddy-probe=` homes
differently, checked whole before any motion: refused without a working
probe (bring-up's `kiseki/eddy-probe/cfg` failed), without a matching
calibration, during a calibration session, or with X/Y unhomed. Then: move
the coil to `xy-position` (nozzle = it minus the coil offset); a stationary 100 ms reading (amplitude-high
"far" samples read as above the range); below trigger height +
safe-start offset (or below the calibrated range) -> lift `max(2 x retract,
trigger + safe + 1)` mm (blind unless Z was homed, then limited by the axis
top) and read again, still near -> `Homing` error; a start reading
implausible for the calibration (a frequency more than one calibrated
span outside it) -> `Homing` error before motion; while the reading
is far or above the range, one continuous triggered move with the
trigger at the range entry height (1 mm below the calibration's top;
ksk-k3gr), then the approach as
triggered steps of at most 1 mm (and half the trigger height; a third
of it once the last in-range height is within two steps of it)
(`TriggerCondition::Probe`, `above`, threshold = DATA of the trigger
height through the map), at most the Z travel plus `2 x retract` (or a
tighter `home-max-approach`)
with Z unhomed or down to the floor above the known bed with Z homed,
with a 20 ms stationary reading between steps that must show the bed
approaching (in range: at least half the step closer and at most twice
the step plus 0.1 mm, never back to far) else machine fault (eddy-probe.md, "Approach bounds"); `AlreadyTriggered`
lifts once (`2 x retract` clamped to the axis top when Z was homed, else
trigger height + 1 mm), reads again (must be far) and retries once;
the bound used up without a trigger -> machine fault, no retry; a device fault during the approach (probe error or
stale stream: the device stopped the group itself) -> machine fault;
`EddyProbeNotReady` at arm -> `Homing` error; then a stationary 100 ms reading
through the map **sets Z** (it must lie within -0.5/+0.25 mm of the
trigger height, else `Homing` error); retract to trigger height + retract
(absolute). Calibration: `eddy_probe_calibrate_start` (X/Y homed, move to
`calibration-xy`, Z unhomed), then Z brought to the bed by
`Machine::force_move` (any axis, relative, homed or not, no limit, budget
or direction check, every moved axis unhomed, 5 mm/s by default (optional `speed`), capped by the
config's limits; user decision 2026-12-02, ksk-nbu7; X/Y refused during
the session), `eddy_probe_calibrate_accept`
(Z = 0 here, one move up to the top + 0.5 mm, then sampling every step
top-down to exactly 0, each approached downward like homing; fit by QR, atomic write with fsync,
the new map in force, Z left unhomed). A fault ends the session.
Measured on the simulator (bed 0.37 mm below toolhead Z 0, model
calibration or a real calibration run): Z within 1 µm of the true height
above the paper-test zero, overshoot 13 µm at 5 mm/s, stop latency 2.6 ms;
a probe bus error, amplitude flag or silent stream 20 mm above the bed
stopped Z within 0.11 mm and faulted.

**Sensorless homing** (`endstop stall=`, `crates/kiseki-machine/src/stall.rs`,
PROPOSED 2026-11-27): DIAG must read inactive at standstill (else refused
before motion); Z with `xy-position` then moves X/Y there at the current Z,
as the switch path does (`move_to_homing_xy`); a SpreadCycle DIAG stepper is switched to StealthChop
with the motor kept enabled (`tmc2209::retune`: only the registers that
differ; settle when it ends in StealthChop) before the approach and back
after the retract and on every failure path (a failure after the first
register write releases that motor and faults the machine; otherwise no
motor is released, ksk-k5sd, so Z homes this way like X and Y,
ksk-cibe); with
`current=A` every motor of the axis gets that run current the same way,
in an order that never raises a coil current above the higher of the run
and the homing current, and is restored with the chopper (a failed
change or restore also sets
`drivers_stale`, so `recover` leaves the machine Connected and the drivers
are set up again before any motor is energised); one
approach at the homing speed with the stop group over every motor of the
axis; after the trigger the DIAG stepper's driver status is read and any
driver error faults instead of homing; a stall within the
acceleration distance backs off 2 x retract and retries once; overshoot of
two full steps or more is an error; then the retract. All driver register
traffic happens before arming and after the stop (the host's choice; since
ksk-exc3 the firmware also allows socket-line reads during a move). Details: [tmc2209.md](tmc2209.md) "Sensorless homing".

### Z tilt (implemented, PROPOSED, 2026-11-28, ksk-o3tw)

`crates/kiseki-machine/src/ztilt.rs`; config [config.md](config.md) "Z
tilt". `Machine::z_tilt_adjust(progress)` (G-code `Z_TILT_ADJUST`).
Measuring the bed at a point is shared with the bed mesh and `probe.at`:
`crates/kiseki-machine/src/probe.rs`, "Probe at a point" below.

> Bed probing: both slices are
> built on the simulator: slice a (one measurement for both probe kinds,
> `probe.at` with the eddy probe) and slice b (Z tilt with the eddy probe
> as the Z endstop, "With the eddy probe" below). Nothing of slice b has
> run on hardware (hwtests 290, 291).

**Probe at a point** (`probe.rs`, bean ksk-owpg, PROPOSED; the one
measurement Z tilt, the bed mesh and `Machine::probe_point` (`ks
probe-at X Y`, API `probe.at`) call; settings from the shared `probing`
node, config.md "Probing"). `Inner::bed_probe` resolves the probe once
per procedure, before anything moves, and makes every refusal that needs
no motion: no Z homing; Z homing not toward min or without `xy-position`;
no probe as the Z endstop (sensorless or none); eddy probe not working,
not calibrated, a calibration session open, or the `scan-height` outside
the reading window (below). A switch probe is any
switch endstop on Z, offset by `probe-offset` (0, 0 when absent). The
travel height travels with the probe: `BedProbe::Switch { lift }` from
`probing { lift }`, `BedProbe::Eddy { scan_height }` from `probing {
scan-height }` (config load resolves `ProbingConfig::height` to one or
the other from the Z endstop; `bed_probe` refuses a mismatch in a config
built in code), so the eddy path has no switch value to read. "The
travel height" below is that value.
`Inner::measure_bed(probe, op, nozzle, depth)` measures one point and
returns `PointProbe { nozzle, probe, z, samples, spread, kind }`:

* **`z`, both kinds:** the bed surface Z at `probe` (nozzle + the
  probe's offset; the coil centre for the eddy probe) in the frame the
  last Z homing set, compensation off: 0 = the bed where Z homing
  measured it (switch: under the probe with the nozzle at `xy-position`;
  eddy: under the coil at `xy-position`), + = the bed higher there
  (closer to the nozzle). Switch: logical Z at the trigger - Z homing
  `position`; eddy: toolhead Z during the readings - mean calibrated
  height. `samples` are per descent or reading in the same unit.
* **Common steps:** X, Y, Z homed (`NotHomed` otherwise); Z to the
  travel height first, then X/Y at `speed` (the probe never travels low;
  with the eddy probe the X/Y travel is guarded, below); abort points
  between stages (`Machine::abort`: the fault path, `"<op>: aborted"`);
  samples' spread over `sample-tolerance` refused. A non-fault failure
  comes back as `MachineError::Probe("probing at X.. Y.. (<kind> probe at
  X.. Y..): <why>")` after a best-effort move back up to the travel height
  (said in the message: "(bed moved back to Z<height>)"); a device fault, an unconfirmed
  stop or a lost link faults the machine (as homing). On the eddy path a
  device or link error while reading (stream start, `pump`) is a
  refusal, the machine stays Ready: nothing moves during a reading (a
  lost link is still caught by the service thread and faults). Z tilt
  and the mesh wrap the text in their own errors.
* **Eddy travel guard** (`guard.rs`, beans ksk-3mdo and ksk-hmok, slices
  1 and 2, PROPOSED
  constants and defaults): unless `probing { guard-height "off" }`, the Z
  descent to `scan-height` (when Z is above it) and the X/Y travel to the
  point are each one triggered move
  (`Inner::guarded_travel`): the same straight move, limits, trapezoid and
  exact whole-microstep targets as `move_toolhead`, queued whole on every
  motor whose microstep changes (the others stay out of the group), armed
  with the device's eddy trigger (`TriggerCondition::EddyProbe`, as eddy Z
  homing builds it) at the **guard height** of that move
  (`Inner::travel_guard_height`, `TravelGuard::height_for`): the larger of
  the distance (`guard-height`, default `min(1.0, (scan-height - D) / 2)`,
  `D` the procedure's own reading-window depth) and the slope's need of
  that kind of move at its speed, the same in every direction
  (`guard-slope`, default 2.5 %; `GuardNeed`, `GuardSpeeds`: an X/Y move
  `s (|offset| + v x 11 ms) + 0.1`, the descent `s |offset| + v_z x 11 ms
  + 0.1`). Eddy Z homing's move to `xy-position` (also Z tilt's travel
  back) is guarded the same way at the kinematics' `max-velocity`
  (`eddy_homing_travel`, a reading and a lift first when the coil already
  reads within `g + 0.25`; a stop is a homing failure after motion: in
  `Machine::home` every axis is then unhomed and the record and message
  say so; with Z not homed the guard lifts Z blind at most once until Z
  homes or the daemon restarts, `Inner::guard_blind_lift`, counted before
  the lift runs; a homing that would need a second one is `Refused`, "Z
  did not move"; where a stop did not lift Z the advice raises Z before
  any homing). `bed_probe` and `zt_depth` refuse,
  before any motion, a guard height above `scan-height - D - 0.25` for
  any of the three moves (the config load check, `guard_problem`). The stop is relayed by the host when
  the coil is on another device (keepalive 50 ms). A guard stop (trigger,
  the bed already within `g` at arm or before any motor moved, or a trigger after every motor
  finished) keeps the machine Ready: the motors' read-back is the
  position; a stationary reading at the stop; Z up by `scan-height - g +
  1` mm (`GUARD_LIFT_MARGIN`, clamped to `position-max`); if the planned
  profile's speed where the motors stopped exceeds `KEEP_HOMED_SPEED` (50
  mm/s) the axes those motors drive are no longer homed (no
  deceleration: steps may be lost), Z stays homed; `Inner::guard_stop`
  holds a `GuardStop` (trigger X/Y of nozzle and coil, the bed height
  there `travel Z - g`, stop X/Y, the reading, stop speed and latency,
  X/Y homed, Z after the lift; cleared by `bed_probe` when the next
  procedure starts; `Machine::guard_stop`); the refusal is
  `MachineError::Probe` containing `guard::GUARD_STOPPED` ("travel stopped
  by the eddy travel guard"), which Z tilt treats like a reading outside
  the window (the undo and pivot hint after a correction). An erroring
  or stale coil stream, a lost keepalive, an unconfirmed stop, a device
  halted mid-travel or an abort fault the machine (as eddy Z homing);
  `Far` readings are not a stop; the device refusing to arm (no fresh
  sample, or the latest sample an error) and a clock model too poor after
  3 retries are refusals with nothing moved; a member motor whose device
  position differs from the host's before the arm faults with nothing
  moved (as `prepare`). Coverage: the coil sees the bed `offset` away
  from the nozzle, so a bed of slope `s` in any direction can be `s
  |offset|` closer under the nozzle whichever way it moves; a move is
  covered for slopes up to `(g - 0.1 - v_z x 11 ms) / (|offset| + v x 11
  ms)`: with the defaults 2.5 % on the Ender, 3.86 % on the Trident eddy
  fixture; proposal "The slope rule and coverage".
* **Eddy:** at `scan-height`, `settle-ms`, then `samples` stationary readings of
  `dwell-ms` (eddy-probe.md, "Bed mesh by static readings"); nothing
  moves while reading. Refused: a reading with errors, far, below or above
  the calibrated range, no samples (stale stream). A reading below or
  above the calibrated range says how far the bed there at least lies
  from its height at the homing point (`scan-height - h_lo`, `h_hi - scan-height` of the
  calibration), that this is outside the eddy reading window, and "level
  it by hand first" (`probe::OUT_OF_WINDOW`, which Z tilt uses to tell it
  from a sensor error). `depth` does not change the readings. **Reading window**, the one rule for every eddy
  measurement (`kiseki_config::probing::eddy_window_problem`):
  `scan-height - D >= 0.5` mm and `scan-height + D <= calibrate { height }`,
  with each procedure's own `D`, the same at config load and at run time:
  the mesh `max-range` (`bed_probe(Some(max-range))`, and `mesh::resolve`
  at load), Z tilt its own `D` (`zt_depth` right after `bed_probe(None)`,
  "With the eddy probe" below, and `ztilt::resolve` at load), `probe.at`
  `default_probe_depth` (the mesh's `max-range`, else Z tilt's
  `max-correction`, else 1 mm; `bed_probe(Some(..))` only, not at load).
  Every check comes before any motion. A bed up to `D` higher or lower
  than at the homing point then reads inside the calibration, and X/Y
  travel at `scan-height` keeps at least 0.5 mm over it; a bed beyond
  that on the way stops the travel at the guard height (above), which
  lies below every bed the procedure accepts.
* **Switch** (the rest of this paragraph): the probe
  must read open (else "reads triggered at Z<lift> before the descent");
then `samples` descents at `probe-speed`, each a homing-style triggered
move (`Inner::triggered`: stop group over every Z motor, the stop relayed
by the host when the probe is on another device, clock-quality retries);
the height is logical Z at the trigger tick from the bit-exact mirror
(the same trigger-time reference as homing, not where the motors
stopped); nothing is re-referenced. Between samples Z lifts to trigger +
`sample-retract`, after the last to `lift`. Errors, each after moving
back to `lift`: no trigger down to `position - depth - 0.5` mm (`depth`:
Z tilt's `max-correction`; the bed mesh's `max-range`; `probe-at` uses the
mesh's if configured, else Z tilt's, else 1)
(a dead probe presses the bed into the nozzle by at most that, from
`lift`; a point lower than `max-correction` below the homing point would
need more than `max-correction` at a screw, refused anyway; Trident: 2.5
mm), already triggered at arm, samples' spread over `sample-tolerance`;
a device fault, an unconfirmed stop or a host link error faults the
machine (as homing).

**Geometry.** Motor `i` at pivot `P_i`; + motor travel = + Z = gap
between nozzle and bed grows at `P_i`. A point measured at `h`
(`PointProbe::z`, the bed surface Z: trigger Z minus the homing
`position`) means the bed there is `h` closer to the nozzle than at the
homing point. Fit `h(x, y) = a + b x
+ c y` by least squares over the probe X/Y (nozzle + `probe-offset`);
motor `i` moves by `d_i = h(P_i) - mean_j h(P_j)` (corrections sum to
zero: the least motion; with more than three motors each still moves by
the plane at its pivot, so the bed stays planar). For an exactly planar,
rigid bed one round converges up to a microstep; real beds need a few.

**Moving one motor without losing position.** (With motor groups,
PROPOSED in [motor-groups-proposal.md](proposals/motor-groups-proposal.md), K-809,
the correction runs with the Z group split, so the fold below is
unchanged; the join after it takes each member's integer microstep
offset from its leader from the raw positions.) All Z motors of the round
move together in one ordinary move (`Inner::execute` with per-motor
targets and one profile over the largest |d_i|): segments, the bit-exact
mirror, the device position check before the move and `raw` after it are
those of every move. Then each motor's moved microsteps are folded into
its `offset_mm`, so its machine-frame position (`Motor::mm`) is what it
was: logical Z is unchanged, the kinematics see equal Z motors, and later
moves (`target_for` works relative to `offset_mm`) keep the microstep
differences, through homing too (homing re-references each pure-Z motor
at its own trigger microstep, which preserves differences). Soft limits
apply to logical Z as before. Not persistent: steppers are open loop; a
power cycle or a motor release loses nothing physical (lead screws do not
backdrive, assumed) but the next homing knows nothing of past
corrections; run `Z_TILT_ADJUST` after each `G28` in the start G-code.

**Procedure.** Pass 0 probes every point; done when the spread of the
heights is at most `tolerance`; else check the corrections against
`max-total-correction` (summed over the run) and `max-skew` (below) and
refuse before moving; a need over `max-correction` (per round) takes
coarse steps first (below) or is refused; apply; probe again.

Divergence rule: with `best` the smallest spread of the run's earlier
passes and `s` this pass's, diverging when `s > 1.5 best` AND `s - best >
max(tolerance, 2 sample-tolerance)`. Why: a point's samples agree within
`sample-tolerance`, so its mean is within about `sample-tolerance / 2` of
the true height and a pass's spread within `sample-tolerance` of the true
spread; two passes can then differ by up to `2 sample-tolerance` from
noise alone, while a correct geometry never makes the true spread grow
and a swapped pivot about doubles it. Tests: noise ±0.004 mm with
`sample-tolerance` = `tolerance` = 0.01 over 12 tilts and seeds never
reads as divergence; swapped pivots with that noise are still caught.
Diverging: every correction of the run is undone (whole microsteps back:
the Z reference is valid again, Z stays homed) and the error says the
pivots are probably mis-declared; if the undo itself fails, the error
says so ("FAILED") and what remains (unchanged, or unknown when it
stopped part way), and Z is unhomed. After `max-iterations` rounds
without convergence: "could not reach the tolerance"; when the spread did
not shrink (above 0.7 of the best, after two or more corrections) the
message names the pivot coordinates (position or scale) as the probable
cause. A probe error (no trigger) in a pass after a correction undoes the
run's corrections like a divergence does (a swapped pivot pair with a big
first tilt doubles it past the descent floor), and mentions the pivots.

Racking (`max-skew`): `Inner::zt_skew` accumulates each Z motor's
corrections since the motors were last released (`release_all`: M84,
`disable`, shutdown); a round that would take their max - min past
`max-skew` is refused before moving, with how to reset (release the
motors, level by hand if far off, home, run again). When a correction or
undo stops part way (a fault mid-move) the count becomes unknown and every
run is refused until the motors are released; so it is when `enable` finds
the Z motors already enabled (a host restart with the motors holding), and
when a release fails part way (the count resets only after a successful
release). A fault after any correction, or one that left the count
unknown, reports the corrections that stay applied. M84 in an end G-code
makes the cap per print (config.md "Racking and headroom"). On success with any correction **Z is homed again**
(ordinary Z homing at `xy-position`: the bed moved under the homing point;
with the eddy probe Z stays homed, its reference shifted by the predicted
bed shift first, below); with nothing to correct nothing moves. If that
homing fails, the error says the bed is levelled, which corrections stay
applied, and Z is left unhomed (a fault during it stays a fault). On any failure after a correction
Z is left unhomed and the message lists the corrections that stay
applied; before any correction, Z stays homed. Refused while motion is
queued (G-code flushes first); `Machine::abort` takes the fault path.
Simulator (`SimOptions::bed_tilt`, `probe_noise`): from a 1.3 mm spread
one round reaches 2.5 µm (a microstep) on the Trident example; tests in
`crates/kiseki-machine/tests/integration/ztilt.rs` and
`crates/kiseki-gcode/tests/integration/print.rs` (G28, Z_TILT_ADJUST, heated print).

**Coarse steps** (ksk-kejx, slice 1, decided
2026-12-07; built on the simulator, both probe kinds). The run keeps a
`Run` state: `total` (every correction of the run: the caps), `phase`
(the corrections since Z was last homed: undo and re-homing), the
spreads with the index of the phase's round 0, the normal round count and
the coarse step count. Per pass, after the fit:

1. *Caps first* while coarse steps may still be taken (on, before the
   hand-over and before any normal round; `Inner::zt_caps`), with the
   whole need `c`: `|total_i + c_i| <= max-total-correction` and the
   racking (`zt_skew` + `c`) within `max-skew`. Before anything of the run
   moved, the refusal is "refused before moving" with the turn by hand at
   each screw (`c_i > 0`: lower the bed there by `c_i`; `< 0`: raise it),
   nothing corrected, Z homed. After a coarse step a cap can still be
   reached when the bed did not follow the steps exactly (each check
   passes up to its limit): the steps are undone with the toolhead parked
   and Z stays homed, so no cap stops the coarse phase part way. Otherwise
   (`coarse #false`, the pivots' centre out of reach, after the hand-over,
   after a normal round) the checks of a run without coarse steps, in
   their old order and words (`Inner::zt_round_caps`: per stepper
   `max-correction` then the total, then `max-skew`; "level it by hand
   first"; the out-of-reach reason added when that is why; with coarse
   steps off and nothing moved, the screw turns after the `max-correction`
   refusal). A cap reached after a step says what the steps would have
   done (`zt_cap_after_step`), without the release advice.
2. *Need over `max-correction`* with coarse steps possible: a coarse step
   `alpha c`, `alpha = max-correction / max|c|`, unless the step cap
   `ceil(max-total-correction / max-correction) + 1` is reached ("the bed
   still needs .. after N coarse steps (not a plane?)", the steps undone
   parked, Z homed, user decision 2026-12-07). The step cap is a backstop: while the steps point the same
   way the worst screw's total grows by `max-correction` per step and
   `max-total-correction` (1) ends the phase first; only steps that change
   direction could reach it.
3. *Parking* (`Inner::zt_park`) for a coarse step and for the undo of a
   coarse phase: Z up first (never down) to `max(travel height, b(G) +
   rise + LIFT_MARGIN)`, then across at that height to the nozzle over the
   pivots' centre `G` (guarded with the eddy probe), where the motors
   move together. `b(G)` is the last pass's plane at `G` plus the rise of
   a step since (`Run::bed_g`); `rise` is `max(0, -min c'_i)` for a step,
   `max(0, max phase_i)` for an undo.
4. *Prediction check* after the next pass: at every point the measured
   change against `-home_shift(pivots, moved, probe point)`; a residual
   over `0.25 max|moved| + 2 sample-tolerance` undoes the phase (parked;
   a guard stop on the undo's park is retried once from the lifted Z)
   with the pivot message. Event `CoarseChecked`.
5. *Hand-over* when the need fits one round after at least one step:
   `zt_rehome` (eddy: reference shifted by `home_shift` of `phase`, then
   Z homing; switch: Z homing), `phase` cleared, round 0 again
   (`CoarseHandover`). `total` carries over; `max-iterations` counts the
   normal rounds only; the divergence rule looks at the phase's spreads.
   An undo after the hand-over undoes `phase` only, in place as before,
   and the message lists the coarse steps' corrections that stay applied
   (Z stays homed: the reference of the hand-over is valid again).

With the eddy probe, once a coarse step is applied and until the
hand-over, the passes and parks travel at most `KEEP_HOMED_SPEED` (50
mm/s): with mis-declared pivots the step tilts the bed further and the
next travel can meet the guard; a stop at that speed keeps X and Y homed,
so the undo can park and restore the start (at 200 mm/s the stop unhomed
X and Y and the undo could not move). A pass failing after a step (a
reading out of the window, a guard stop, a switch descent without
trigger) is the old "the tilt grew" path, undone with the parking.
Virtual time per coarse step with its pass: about 16 s on the eddy
fixture (the slower travel), 18 s on the switch Trident. Tests:
`crates/kiseki-machine/tests/integration/ztilt_coarse.rs`,
`crates/kiseki-config/tests/ztilt_coarse.rs` (`D_cap` against a brute
force), `crates/kiseki-gcode/tests/integration/mesh.rs`
`trident_z_tilt_coarse_step_on_the_console`.

**With the eddy probe** (bed probing slice b, ksk-61mc, PROPOSED on the
recommended options,
none confirmed by the user). Z tilt runs with `endstop eddy-probe=` as the
Z endstop; everything above (rounds, plane fit, `max-correction`,
`max-total-correction`, `max-skew`, divergence and undo, the unknown
racking after a fault, the messages) is the same code, fed by
`PointProbe::z` from stationary readings at `scan-height`. The differences:

* *Measurement:* `measure_bed` with `BedProbe::Eddy`: no descent, no
  device trigger, nothing moves toward the bed while measuring. The probe
  X/Y is nozzle + the eddy probe's `offset` (the coil centre).
* *Depth:* `Inner::zt_depth`: `D` = `ZTiltConfig::probe_depth(home coil
  X/Y, offset)`, how far a probe point's bed can lie from the homing
  point's for a first-round tilt within `max-correction` at every screw
  (the switch config's descent-floor bound, symmetric). Before anything
  moves the run checks `eddy_window_problem(scan-height, D, .., calibrate
  height)` again (the config checks it at load) and refuses with nothing
  corrected.
* *A bed beyond the window:* a reading below or above the calibrated
  range is refused at that point ("level it by hand first"). (A need
  over `max-correction` within the caps whose points read is levelled by
  coarse steps, above; on every repo config every bed within the caps
  reads.) Before any
  correction: nothing was corrected, Z stays homed. After a correction:
  the run's corrections are undone (as a divergence) and the message
  mentions mis-declared pivots, since a doubled tilt looks like this.
  Any other reading failure after a correction (errors, far, stale,
  spread) is undone too, without the pivot hint.
* *Re-homing after corrections* (PROPOSED): Z stays homed. Its reference is first shifted by the
  bed shift the corrections caused under the coil's homing point,
  `ztilt::home_shift`: the plane through the pivots' applied totals (whole
  microsteps moved; least squares with more than three pivots) at the Z
  `xy-position`, `sum_i w_i(home) total_i` with `w` the barycentric
  weights of the homing point among the pivots (+ = the gap there grew,
  so logical Z rises by it). Then the ordinary eddy Z homing runs with Z
  homed: its approach floor, `home-trigger-height - 1.5 mm` of the
  shifted Z, at least 0.3 mm (eddy-probe.md "Approach bounds"), bounds
  every motion toward the bed. On any path after a correction (success, a
  coil that reads far, goes stale, errors, freezes or loses its bus at
  any moment of the re-homing, abort, device fault) the coil comes no
  closer to the bed than that floor (0.5 mm on the fixture) less the
  error of the predicted shift and of the last homing (0.1 µm in the
  simulator; on hardware the bed's departure from a rigid plane on the
  pivots and the pivot coordinates' error times the corrections: at most
  `max-total-correction x sum |delta w_i|`, for example 0.1 mm (fixture,
  T 2) or 0.2 mm (real Trident, T 4) with pivots 10 mm off at X150 Y100,
  about 1.6x that at a homing point outside the pivot triangle; a rigid non-flat bed does not matter, a bed
  that flexes is not bounded). The
  shift is geometry, not `max-total-correction`: with the Trident's
  pivots and totals within ±2 mm it is at most 0.057 mm at the fixture's
  X150 Y100, 0.455 mm at X150 Y150, about 1.5 mm at a front corner and
  2.4 mm at X0 Y300 (larger outside the pivot triangle). A bed off the
  prediction by more than the floor stops at the floor and faults. Any
  failure of the re-homing (for both probe kinds) leaves Z unhomed with
  the corrections that stay applied listed. The switch Z homing has no
  homed floor (its approach is the whole travel either way), so its
  re-homing is unchanged.
* *Faults and abort during a reading:* abort takes the fault path
  (`z-tilt: aborted`); a device fault (any device) is seen by the service
  in the reading loop and faults; after a correction both list the
  corrections that stay applied and leave Z unhomed. An outside halt
  (another client's `kiseki/halt`) during a reading discards nothing,
  since nothing is queued then, and the run goes on.

Simulator (`configs/sim/trident-eddy.kdl`, the Trident with the coil on
the EBB36 20 mm behind the nozzle, `scan-height 3`, `max-correction 1`, window
`3 +- 0.69` mm in 0.5..5): from a 0.75 mm spread one round reaches
1.5 µm, the true gaps under the coil agree within 1.6 µm, a mesh
afterwards spans 2.3 µm; with reading noise of ±150 Hz per conversion
(a point's three readings spread up to 7.2 µm against `sample-tolerance`
0.01) six runs over three tilts converge, none reads as divergence.
Tests: `crates/kiseki-machine/tests/integration/ztilt_eddy.rs` (every guard, the
window before and after a correction, stale, bus and amplitude errors,
abort, device fault and halt during a reading, the re-homing with the bed
dropped 1.7 mm under the homing point, which a homed approach refuses at
its floor) and `crates/kiseki-gcode/tests/integration/mesh.rs`
`trident_eddy_home_z_tilt_mesh_and_a_heated_print`.

### Bed mesh (implemented, PROPOSED, 2026-11-28, ksk-lddy)

`crates/kiseki-machine/src/mesh.rs`; config [config.md](config.md) "Bed
mesh" and "Probing". `Machine::bed_mesh_calibrate(progress)` (G-code
`BED_MESH_CALIBRATE`, alias `G29`), `Machine::bed_mesh_calibrate_area`
(a part of the region: "Region of a run" below),
`Machine::bed_mesh_clear()` (`BED_MESH_CLEAR`),
`Machine::bed_mesh()` (the grid and statistics; API `mesh.get`,
`ks mesh`).

**Frames.** *Logical* coordinates are what G-code asks for and what
M114, `position` and status report. *Motor* coordinates are those of every
other part of the machine layer (kinematics, planner, lookahead, mirror,
the queue's tail). With a mesh in force `motor = (x, y, z + M(x, y)
F(z), e)`; `M` is the mesh at the nozzle's X/Y, `F` the fade (1 up to
`fade-start`, 0 from `fade-end`, linear between). The inverse (for the
reports and the start of the next move) is closed-form per fade region and
unique because the fade span is at least twice `max-range` (`dz_motor/dz
>= 1/2`).

**Measuring.** X, Y, Z homed; refused while motion is queued (G-code
flushes first); grid points in bed coordinates, rows along X, serpentine.
Each point (and the zero reading) is one "Probe at a point"
measurement (`Inner::measure_bed`, Z tilt section) with the nozzle at
`point - offset`, depth `max-range`: its `z` (the bed surface Z, trigger Z
- homing `position` for the switch probe, motor Z - mean calibrated
height for the eddy probe) is the value. Either probe: a value farther than `max-range` from the reference stops the run
at once; after the last point the range (max - min) must be at most
`max-range`. Any failure applies nothing (the mesh in force before, if
any, stays); `Machine::abort` takes the fault path. The progress callback
sees every point; the result carries min, max, range, mean and RMS from
the least-squares plane (the part a Z tilt cannot remove).

**The mesh's zero.** The measured grid is shifted so the bilinear mesh is
exactly 0 at the nozzle's Z homing X/Y (`xy-position`; eddy:
`xy-position - offset`, the nozzle under the coil's homing point). Homing
makes Z right for the nozzle there (the switch probe's `position` comes
from a paper test with the nozzle at that point; the eddy calibration's
paper test is at `calibration-xy`, which defaults to the homing point),
so a first layer at Z0.2 is 0.2 above the bed at the homing point with
or without the mesh, and elsewhere follows the measured bed relative to
it. No mean or plane removal. With the switch probe, a reference inside
the measured grid gives the shift as the grid's (bilinear) value there; a
reference outside it (a region of a run, below, or a configured region
that does not contain it) is probed directly after the grid, like the eddy
probe's extra reading, when the probe can reach it. The eddy
probe's reference bed point (under the nozzle at its homing point) is
generally not a grid point: the run takes one extra averaged reading there
(the same point measurement as the grid, after it; the progress callback
sees it as `MeshEvent::Reference`) and shifts the grid by that direct
value. Shifting by the bilinear value at an off-grid reference instead
carried the interpolation error there into every grid value (7.5 µm in the
simulator test with a 20 mm offset). With the direct zero grid points are
physically right and the mesh at the reference itself differs from 0 by
the interpolation's error there. If the eddy `calibration-xy` differs from
the homing point, the first layer at the homing point is off by the bed's
height difference between the two at calibration time (as without a
mesh). Trident sequence: G28, Z_TILT_ADJUST (which homes Z again after
correcting), BED_MESH_CALIBRATE: the mesh is measured against the fresh
reference of that last homing, so the Z tilt's re-homing is what the mesh
is relative to.

**Region of a run (implemented, PROPOSED vocabulary, 2026-12-06,
ksk-213c).** `Machine::bed_mesh_calibrate_area(area, progress)` measures
only part of the configured region; `mesh_region(cfg, area)` makes the
grid. The area (lower and upper corner, bed X/Y) is clamped to the
configured region; per axis the grid takes `ceil(width / h)` cells of the
configured spacing `h = (max - min) / (count - 1)` (at least one, at most
the configured number), centred on the area and shifted back inside the
configured region where it would stick out. So the point spacing is
exactly the configured one, never finer; a tiny area (one small object)
gets one cell, 2 x 2 points, one spacing wide; an area wholly outside the
configured region on an axis gets the edge cell on that axis; an area that
needs every cell is the configured grid itself. *No new checks are
needed:* every grid point lies inside the configured rectangle, which the
config check found reachable by the probe (the reachable set is a
rectangle, so it holds every point of a rectangle whose corners it holds);
the lift, eddy-range and fade checks do not depend on the region. The
measured values are checked as before (`max-range` per point and over the
grid, `below-min` from the grid's lowest value); bilinear with clamped
edges, the mesh never leaves the range of its own grid values anywhere, so
both checks bound every compensation applied, inside or outside the grid.
*Outside the grid* moves get the clamped edge values, as outside the
configured region; the subdivision breaks at the grid's own lines and
edges and its curvature bound covers the clamped strips, whatever the
region (tests: `clamped_strips_through_the_fade_stay_within_the_tolerance`
and the region tests below). The stored mesh (`Machine::bed_mesh`, API
`mesh.get`, `mesh show`, the status report) carries its own corners and
counts, so every report describes the measured region. *The zero:* the
switch probe's homing point outside the grid is probed directly (see
above): interpolating a grid that does not contain it would take a
clamped edge value as the zero and shift the whole mesh by the difference.
A homing point the probe cannot reach (only possible outside the
configured region) makes the grid grow toward it up to the configured
region's edge, and the zero is then the clamped value there, as for the
whole configured region.

G-code (`crates/kiseki-gcode/src/lib.rs`, `MeshRequest`):
`BED_MESH_CALIBRATE MESH_MIN=x,y MESH_MAX=x,y` measures the grid for that
rectangle (console, file or macro alike); `BED_MESH_CALIBRATE ADAPTIVE=1
[ADAPTIVE_MARGIN=mm]` (margin 0..100, default 0) the grid for the running
job's print area grown by the margin; `ADAPTIVE=0`, no parameters and `G29`
the whole configured region. Before probing the command prints the print
area, the grid it measures (or "the whole configured region") and, when
the area reaches outside the configured region, that moves there get the
mesh's edge values. `ADAPTIVE=1` with no print area known falls back to
the whole configured region with a line saying why, never an error (it is
meant for start G-code shared by every file): outside a job (the console,
`exec`), in a job whose file was not read ahead (a stream, a macro job),
or a file without an extruding move.

**Print extents (`crates/kiseki-gcode/src/extents.rs`).** `Job::open` and
`Job::from_text` read the whole file once before the first line runs (the
same pass that counts its lines) and keep the bounding box of its
extruding moves; the job's interpreter carries it (`print_area`), and the
live G-code offset's X/Y is added when the mesh is measured. An extruding
move is a G0/G1 with an X or Y word and a net-positive E, or a G2/G3 arc
with a net-positive E; an arc counts its start and every chord end exactly
as the job will cut it (`arc::plan`, within 0.01 mm of the true arc), so a
half circle bulging past its end points is bounded by the bulge. The modal
state follows the interpreter's rules for the lines the file itself holds:
G90/G91 (G91 makes E relative too), M82/M83, G92 X/Y/E, G28 (any G28 resets
every G92 offset, `G28 Z` too; the homed X/Y positions are unknown until the
next absolute move), and a `(...)` comment before the word is dropped. The
scan keeps its own small copy of these rules (the interpreter's parser,
`parse_line`, is shared; its state is not), pinned by tests of the cases
where they could differ. A `G92 X` or `G92 Y` on a position the scan does
not know (right after `G28`, where the interpreter knows the home position
and the scan does not) makes the area unknown, not partial: the run
measures the whole region and says so (`PrintArea::Incomplete`). Not counted:
travel, retractions, moves with E but no X/Y word (an unretract, a blob at
one point), moves from or to an unknown position (one to a known point
counts its end), lines that do not parse, lines inside macros the file
calls (a start macro's own purge line), `SET_GCODE_OFFSET` lines in the
file. Purge lines, skirts and brims extrude, so they are part of the print
area: a purge line along the bed's front edge makes the area reach it.
Modes set inside a macro the file calls are not followed either: a start
macro that ends with `M83` or `G91`, with a file that relies on it, is read
in the wrong mode (set M82/M83 and G90/G91 in the file's own start G-code).
Slicer object labels are not read (bean ksk-wkve). Half a million lines scan
in under a second in a debug build.

**Representation and interpolation (impl).** The grid values, row-major;
bilinear inside each cell, clamped to the edge value outside the region.
C0 with slope jumps at cell edges. Bilinear rather than bicubic: it never
overshoots the measured values (so `max-range` bounds the compensation
itself, which the limit and fade arguments use), along a straight line
inside one cell it is a quadratic with constant second derivative
`2 k u_x u_y` (`k` the cell's twist coefficient, `u` the direction), which
gives an exact subdivision bound, and its kinks at cell edges are corners
of the compensated path that the cornering model handles like any corner.
The Z velocity step there is `v |Δ dM/ds|` (0.3 mm/s at 150 mm/s across a
0.002 slope change); the vector cornering limit alone would allow up to
about `sqrt(8 a δ)` (3 mm/s measured on a steep 5 mm-cell mesh), so the
junction speed also keeps the Z step within `z_jump = square-corner-velocity
sqrt(a_z / a)` (the square-corner velocity the same deviation gives at the
Z axis' acceleration: 1.7 mm/s Trident, 1.1 mm/s Ender 3; impl,
`Cornering::z_jump`, applies to every junction). The rule is deliberately
conservative: `junction_speed` already uses `acc = min(a_b, a_a)`, so Z
hops and layer changes (a pure or steep Z move on one side) were always
held to the square-corner bound at Z acceleration, and `z_jump` is
exactly that bound at 90 degrees; it binds only where both moves keep the
XY acceleration but the Z part of the direction changes (mesh kinks, sloped
moves). For a shallow kink the vector rule scaled to `a_z` would allow
`sqrt(8 a_z δ)` (3.1 mm/s Trident, 1.6 mm/s Ender 3), so `z_jump` is about
1.8 times stricter than that. Measured with and without it, the test prints
(231.0 s Trident, 245.8 s Ender 3) and a 400-hop synthetic file plan
bit-identically; only a steep mesh is slowed (bean ksk-x5ha switches
formulas if wanted). On a sane
mesh nothing slows (test `mesh_kinks_hold_the_z_velocity_step_to_the_z_axis`:
5 x 5, 0.002 slope changes, every junction at the 150 mm/s cruise); on the
steep one the least junction is 85 mm/s. A bicubic would replace those kinks by more, smaller ones
(the path is a polyline either way) and need an estimated bound.

**Applying it in motion.** `Machine::queue_move` takes the queued end in
the motor frame (exact) and logically (inverse), builds the logical target
as before (logical limits and homing checks unchanged), then
`Inner::compensated_specs`: the logical line is broken at every X and Y
grid line it crosses (the region edges included, where clamping starts)
and at the fade heights, and each stretch is split evenly into `k` pieces
with `k = ceil(L sqrt(c2 / (8 tolerance)))`, `c2 >= |M''| + 2 |M'| |F'|`
the bound of the compensation's second derivative along the stretch (`M''
= 2 k u_x u_y`, `|M'|` at the stretch's ends, `F' = u_z / (fade-end -
fade-start)` inside the fade), so the chord error `L² c2 / 8 / k²` of every
piece is at most `tolerance` (`BedMesh::split`). **Bound:** every point of
the motor path is within `tolerance` of `z + M(x, y) F(z)` (breaks closer
than 0.01 mm are merged: at most 0.01 mm times a slope change more, below
1e-4 mm for any sane mesh); the trajectory adds its own merge tolerance
(0.1 µstep USB) as before. Each piece is then an ordinary `MoveSpec`
built by `move_spec` from its motor-frame endpoints: feed, toolhead,
per-axis (Z velocity and acceleration along the piece's own direction),
extruder, step-rate and segment-rate limits (`link_limit` with the corner
floor updated piece by piece) all see the true per-axis motion, the
lookahead plans the polyline (junction speeds from the small angles
between pieces), long extruding pieces are cut for the cold-extrusion
guard as before, and the bit-exact mirror and the queue's tail are motor
positions as before. `Machine::move_to` with a mesh in force goes through
the queue (one rest-to-rest run; its report then has no per-motor
detail). Homing, probing, Z tilt and the mesh measurement move with
`move_toolhead` / triggered moves in the motor frame: no compensation.
A mesh with nothing queued is set or cleared only at rest (refused while
motion is queued), so a queued move never mixes two meshes.

**Limits (PROPOSED).** X/Y/Z limits apply to the logical target as without
a mesh. The motor Z may go below `position-min` by up to `below-min`
(default `max-range`): the trigger height is the homing reference, not the
bottom of the travel, and a bed lower than at the homing point needs the
nozzle lower there. Checked when the mesh is applied: motor Z rises with
logical Z (fade span check), so its lowest value is `position-min +
min(mesh) F(position-min)`; a mesh whose lowest point would need more than
`below-min` is refused with the numbers and nothing is applied. Set
`below-min 0` where the motors must never pass the homing trigger. A piece whose motor Z would exceed
`position-max` refuses the whole move with the numbers; with `fade-end <=
position-max` and the fade span above `max-range` (config checks) it
cannot happen, so it stays a guard.

**Applying and clearing keep the motion continuous (PROPOSED).** Applying
does not change the logical position: the toolhead rests at the measuring
height with compensation off (logical = motor there), so after the last
point Z moves at that X/Y by `M F` (at most `max-range`) to where that
logical Z is with the mesh: M114 and the start of the next (relative)
move see the same Z as before G29. That move ends at the probing `lift`
(or `scan-height`) above the bed there, which the config keeps clear of it. Clearing keeps
the motors where they are instead (moving them could lower the nozzle onto
a high spot): where the compensation was not zero the logical Z becomes the
motor Z, and `BED_MESH_CLEAR` / `mesh clear` print the old and new value.
A clear is refused while motion is queued (it runs only at rest; in a job
it first waits for the queue) and when the new logical Z (the motor Z)
would be below `position-min` or above `position-max` (a low spot at a low
Z, where the motors are allowed below the limit): raise Z first.
`Machine::mesh_readout()` (in the daemon's state document as
`diagnostics.mesh`, printed by `ks status --verbose`; ksk-5mvm) gives
logical Z, motor Z, the mesh value and fade where the toolhead stands (in
the state document at the live motor position, also mid-move), for
the first-use check (hardware tests 145-146). Telemetry
(`kiseki-machine/src/telemetry.rs`) still reports the motor-frame
toolhead (bean ksk-ce84): a UI showing it sees Z move by the mesh under the
first layers.

**Lifetime (PROPOSED).** In memory for the session. Discarded whenever Z
is homed (any Z homing, including the one after a correcting Z tilt and
the eddy re-homing after calibration): the mesh is relative to the Z
reference it was measured against. Held but not applied while any axis
is unhomed (after M84, a fault); a Z tilt that corrected nothing does not
home, so the mesh stays. Not saved (bean ksk-j7ql); a stale mesh after
the bed moved is dangerous only by its size, which `max-range` bounds.

**Measured** (simulator, `--sim-bed-surface 0.3,0.1,0.05`: bowl 0.3 mm,
twist 0.1 mm, 6 bumps of 0.05 mm over the X/Y travel; 5 x 5 mesh, ranges
0.51 to 0.57 mm, RMS from plane 0.12 to 0.13 mm; `data/test-data/test-print.gcode`
with G29 after G28 (Trident: Z_TILT_ADJUST then G29), release CLI). The
"no mesh" rows run the same file with `BED_MESH_CLEAR` right after G29, so
both start from the same place; planned motion counts the queued moves
only (probing moves do not go through the queue):

| run | segments main (/s) | segments tool (/s) | moves | planned motion | least queued |
|---|---|---|---|---|---|
| Trident, no mesh | 18513 (40) | 3393 (7) | 23290 | 232.410 s | 150 ms |
| Trident, mesh | 20213 (43) | 3408 (7) | 23321 | 232.675 s | 150 ms |
| Ender 3, no mesh | 11983 (27) | | 23290 | 246.020 s | 150 ms |
| Ender 3, mesh | 13997 (32) | | 23870 | 244.132 s | 150 ms |

The added segments are the Z motors moving under the first layers (below
`fade-end`). The Ender 3 runs 1.9 s faster with the mesh, also on a flat
bed (no compensation to speak of): not the lookahead (no junction slows, a
long diagonal cruises at the same speed with and without), but the
segment-rate limit's learned segments per move (`seg_density`, an average
over moves): the extra pieces (fade-height and grid-line breaks of Z hops
and travels) generate few segments each, so the learned density drops and
the cap on the dense 0.1 mm arcs rises (14.6 to 21.6 mm/s on the same arc);
the queue still never drops below 150 ms. Tests:
`crates/kiseki-machine/tests/integration/mesh.rs` (both probes against an injected
surface: shape error 3 µm switch with ±2 µm noise, 1 µm eddy; a 340 mm
diagonal sampled every 2 ms: worst 3.3 µm from `0.2 + M` against the bound
`tolerance` + a Z microstep; a 240 mm diagonal at 150 mm/s: least cruise
speed 149.4 mm/s with and without the mesh (5 ms windows); the physical
nozzle gap at grid points equal to the mesh-off gap at the homing point,
switch probe and eddy probe with a 20 mm offset; applying keeps logical
Z; fade; limits and `below-min`; lifetime; refusals, range, noise, abort,
eddy faults) and `crates/kiseki-gcode/tests/integration/mesh.rs` (G28, Z_TILT_ADJUST,
BED_MESH_CALIBRATE, heated print on the Trident; G28, G29, print on the
Ender).

## Object model

Printer state is a tree of named objects (motors, heaters, sensors,
extension objects). Object state is published generically to the API layer.

> Designed for the remote API in
> [api-object-model-proposal.md](proposals/api-object-model-proposal.md) (accepted,
> 2026-12-06): typed objects keyed by config name, built from the
> publisher's look; the state document becomes a view of them.

## Supervisor and faults

- A supervisor owns device lifecycles and receives typed faults (from
  devices: `kiseki_proto::Fault`; plus host-side faults such as clock loss or
  position mismatch).
- Halts go through the host; an optional idempotent CAN broadcast (group
  number + sequence) accelerates them.
- Device underrun is a fault that stops the device, because moves are
  synchronised across devices.
- The host does not reattach to running firmware: on host restart, firmware
  resets.
- Detailed fault policy (which faults pause the job, which shut down,
  recovery flow): OPEN.

## Methods: queued vs immediate

- Queued methods take effect in print time order (e.g. a move, a fan change
  synchronised with motion).
- Immediate methods act now (e.g. e-stop, status queries).

## Print-time queue (implemented, PROPOSED)

Code: `crates/kiseki-machine/src/queue.rs` (engine), `lookahead.rs`
(passes, cornering), `trajectory.rs` (segments); `docs/motion.md`,
"Continuous motion and lookahead".

```
command thread                          motion thread ("machine-motion")
 queue_move / queue_dwell ─▶ pending (64) ─▶ window (<= 1024 moves, <= 2 s)
 queue_action                               │ replan: backward from rest, forward
 wait_idle (M400)                           │ commit moves starting before now + 250 ms
                                            ▼
                         pieces ─▶ per device sample grid (clock model)
                                ─▶ per motor anchored order-2 segments
                                ─▶ streams under credit (fire and forget)
```

* **Runs.** A run is one stream per motor on every device, from rest to
  rest, started with the adaptive lead (100 ms or more) at one host
  instant converted per device. Motors that do not move hold (merged hold
  segments). A run starts when the window holds a horizon of motion
  before its last move, is full, a flush asks (M400, homing, a single
  move) or the input has been quiet for 20 ms (`gather`). The last move
  does not count: the first commit takes moves up to the horizon, and a
  commit that reaches the window's last move commits it with the run's
  stop. Counting it, a run of 10 mm moves at 80 mm/s queued back to back
  started with two moves in the window, committed both and stopped at the
  end of the second (K-386). The cost: any burst with less than the
  horizon of motion before its last move, a lone move included, waits the
  20 ms of `gather` (it could be followed at once), where it started at
  once before (two 12 mm moves at 80 mm/s: 125 ms to first motion instead
  of 105). A burst with more starts as before. `gather` ("quiet") also
  passes while the command thread is blocked on `PENDING_AHEAD` behind a
  window capped by its 2 s window time (a short move, then one longer
  than about 1.75 s); the commit then holds the window's last move back
  while more items wait in `pending`, so it is not committed with the
  run's stop, and the next pass pulls the moves after it.
* **Horizon (PROPOSED 250 ms).** A move is committed (segments generated,
  queued for sending) once it starts less than 250 ms ahead of print time;
  later moves stay replannable. Choice: well above the device queue time
  (milliseconds for short moves, see below) and the 100 ms service period,
  short enough that a new command changes speeds of most of the queue and
  that a paused input stops the toolhead within a quarter second of the
  end of the queued path. Window: 1024 moves or 2 s of planned motion
  (`MAX_PLANNED_AHEAD`; the stopping distance from 300 mm/s at 3000 mm/s²
  is 15 mm in 0.1 s, 300 moves of 0.05 mm); items pulled in one pass
  count at their shortest duration (length / cruise speed) until
  replanned, and at least two moves are always taken (a long move is
  not committed as the last one while the next waits). The command thread
  blocks (`queue_move`, through the clock) beyond 64 pending items or
  250 ms of pending motion (`PENDING_AHEAD`; two items always fit). So
  the motion queued ahead of execution stays at about 2.5 s (the window
  used to fill to its 1024-move count: 11.5 s ahead on the test print's
  infill); measured on `test-print.gcode`, the bound does not change the
  print time.
* **No-underrun invariant.** The window always ends at rest; appending
  moves only raises the backward limits, so every committed prefix stays
  feasible; the run's last move is committed only together with its stop,
  whose last segment carries the end flag. Hence the segments committed at
  any time always lead to rest, and a healthy host only has to keep each
  device queue fed: the motion thread sends as soon as credit returns, wakes
  every 1 ms or sooner (a quarter of the shortest time a device still holds,
  >= 50 us), and takes the run's clock samples **asynchronously** (the
  request goes out, the reply is matched with the reader's timestamp), so
  no synchronous round trip to one device delays feeding another (a
  synchronous sample on the 0.8 ms toolhead link starved the mainboard's
  queue with 0.05 mm arcs at 150 mm/s; found and fixed while testing).
  Input pauses: the queued path is committed as time passes and ends at
  rest; the streams end cleanly; the next move starts a new run with a lead
  (test `input_pause_ends_the_run_at_rest_and_resumes_with_a_new_one`).
* **Faults, stops, watchdog.** Every fault bumps the queue's fault
  generation and drops pending items under the machine lock; queue calls
  read the generation together with their Ready check, so nothing checked
  before a fault is queued after it, and `recover` also drops the window.
  A panic on the motion thread (a print action included) is a fault. A
  commit-time cold-extrusion refusal is a fault too (user decision
  2026-11-27, `docs/thermal.md`). A requested stop
  (`Machine::stop_motion`, a job cancel) is not: the window is cut to the
  shortest stop along the path, pending items (actions included) are
  dropped, the machine stays Ready and homed, the call returns at rest. The no-progress watchdog (10 s, PROPOSED)
  faults when queued motion does not stream; while motion is queued the
  motion thread passes at least every second.
* **Queue-time guarantee (PROPOSED 100 ms, `QueueOptions::min_queue_time`).**
  The binding margin is not the horizon but what each device still holds:
  per motor its queue (64 segments, STM32 and simulator) of which the host
  keeps about 3/4 filled (a Credit arrives every quarter of the queue). So
  the planner (1) merges (default 0.1 µstep on USB, 0.25 on CAN), (2)
  emits segments 1.5 x the guarantee ahead, and (3) where the queue still
  could not hold the guarantee at the learned segment density (segments
  per move after merging, per motor, EWMA), limits the path speed: each
  moving motor may produce at most `0.6 depth / min_queue_time` segments
  per second, `v <= length x that / density` (with the link limit, below).
  `MotionStats::min_buffered` and `below_guarantee` per device; the CLI
  prints them. Measured minimum queued motion (sent, not yet run): 150 ms
  on every device of both example printers for the generated print and
  for 0.05 mm arcs at 150 mm/s (tests
  `generated_test_print_runs_with_the_default_policy`,
  `can_budget_exact_and_tolerance_merging_and_link_limit`,
  `segment_rate_limits_neither_oscillate_nor_starve`: 129 ms). Stall test
  hook (virtual time cannot model host cost, bean ksk-7q0o): an 80 ms
  motion-thread stall during 0.05 mm arcs at 150 mm/s is harmless on both
  example printers at depth 64, 400 ms underruns (`QueueUnderrun`, the
  machine faults). Before (depth 16/32, credit every half queue, merge 0 on
  USB): 5 to 12 ms. With the merge tolerance forced to 0 the density
  estimate lags and the minimum was 66 ms on the dense arcs (a limitation of
  the estimate; merging is the default). The learning also slows the first
  ~2 s of a dense stretch (0.05 mm arcs averaged 1924 instead of 2797
  moves/s). The motion thread asks for the relay threads' real-time
  priority on real machines.
  **Segment fit (user decision 2026-11-30, ksk-s9ay).** On a fast CoreXY
  model (`configs/sim/sovol-zero-sim.kdl`, 1200 mm/s, 40 000 mm/s², step cap
  16) fine-chord arcs left the 64-deep queue full with credit 0 yet holding
  26 to 48 ms: segments of 0.7 to 0.8 ms, a quarter of them 1-tick corner
  segments ("20, 1, 20, 1" ticks per 0.2 mm chord). Two host-only changes
  answer it (`docs/motion.md`, "Corners", "Cubic fit of dense stretches",
  "Error bound of the fit"; the error bound is unchanged at merge
  tolerance + 0.01 µstep): the corner tolerance is tied to the merge
  tolerance, and where no quadratic covers a stretch one cubic is tried.
  Measured on the simulator (virtual time, one run each, scratch probe
  that runs the `gcode` path with the CLI's simulated link delay and
  jitter; least queued motion is `MotionStats::min_buffered` of the main
  device, the toolhead held 150 ms everywhere; before = `FitOptions::LEGACY`,
  bit for bit the generator before; `sovol-zero-dense.gcode` was a dense
  slicer job on `configs/sim/sovol-zero-sim.kdl`, since removed):

  | job | shaping | least queued before / after | below 100 ms before / after | segments (main) before / after | 1-tick share before / after |
  |---|---|---|---|---|---|
  | `sovol-zero-dense.gcode`, max-velocity 300 | off | 27.9 / 103.9 ms | 0.138 / 0 s | 9678 / 7705 | 17.2 / 0 % |
  | same | `mzv` 60/51 Hz | 77.8 / 150 ms | 0.023 / 0 s | 19503 / 14488 | 0.7 / 0 % |
  | `sovol-zero-dense.gcode`, 1200 | off | 150 / 150 ms | 0 / 0 s | 9258 / 7618 | 14.0 / 0 % |
  | same | `mzv` 60/51 Hz | 122.9 / 150 ms | 0 / 0 s | 18615 / 14121 | 0.8 / 0 % |
  | test print x8 speed (perimeters 320, infill 960 mm/s), 1200 | off | 48.0 / **77.3 ms** | 3.003 / 0.248 s | 18851 / 13065 | 5.3 / 0 % |
  | same | `mzv` 60/51 Hz | 73.5 / 102.8 ms | 1.473 / 0 s | 27708 / 23598 | 0.9 / 0 % |
  | `test-print.gcode`, Ender 3 / Trident | off and `mzv` 40/34 Hz | 150 / 150 ms | 0 / 0 s | -20 % / -16 to -22 % | 8 to 10 / 0 % |

  The corner rule alone (no cubic) gave 35.4 ms and 56.9 ms on the first
  and fifth rows. **Still short:** the fast print without shaping, by
  22.7 ms, 0.25 s in all: once per layer at the start of the circle
  perimeter (toolhead about (95, 80) to (72, 95) mm), entered at 290 to
  370 mm/s from long infill; there the speed limit still uses the density
  learned on the infill (the EWMA lags about 20 moves, the corner floor
  does not fire on 0.2 mm chords of a gentle arc), the queue fills with
  about 1.3 ms segments until the limit catches up (toolhead down to
  140 mm/s). What binds is the limiter's lag, not the fit (bean
  ksk-4h5c: density from the planned trapezoid, and/or a deeper queue;
  not chosen). Print time: the fast print's planned motion 92.3 s before,
  87.3 s after (the limiter slows less); the others within 1 %. Peak
  µstep per tick unchanged (6.79 Sovol, 0.80 Ender, 3.39 Trident).
* **Flush points.** `wait_idle` (M400; through the print-time hook, then
  waiting for the run to end), `home`, `move_to`, `disable`. `wait_idle`
  is `begin_drain` (flush, mark) plus a wait; `poll_drain` checks the
  same ticket without blocking (the range wait uses it; it fails when the
  queue's fault generation moved, i.e. a stop or a fault dropped the
  queue). Position: M114
  reports the queued view (`Machine::queued_pose`); `Machine::position` is
  the instantaneous view (during a run predicted from the streams and the
  clock models).
* **Print-time hook.** `queue_action(lead, f)`: `f` runs on the motion
  thread `lead` before print time reaches the end of the move queued before
  it, with `ActionContext { at, now, devices }` (`at` the exact instant, for
  device-side scheduling). With nothing queued it runs at once. Used by M400;
  thermal and fan commands (M104/M140/M106/M107) use it too. G4 is a dwell item in the
  queue (a rest of that length inside the run; while idle it just delays the
  next item).
* **Faults while streaming** (same policy as single moves): a device fault
  event, a failed link, a device that stops answering, a rejected segment,
  a position mismatch at a probe or at the end, a generation error, or
  `abort` (Ctrl-C): the machine faults (halt every reachable device at once,
  no deceleration, homing lost), everything queued is dropped, the command
  thread's next call and `wait_idle` return `Faulted`. A **refusal**
  (limits, not homed, cold extrusion, too much filament) queues nothing:
  earlier motion runs to its end at rest; the G-code runner waits for that
  before reporting the error (test
  `refusal_deep_in_the_queue_leaves_earlier_motion_to_end_at_rest`).
  Measured: toolhead device muted mid-queue -> fault from the next clock
  timeout (0.5 s), the mainboard halted.
* **Cross-device synchronisation** (CoreXY with E on the toolhead on the
  simulated CAN bus, found by discovery; 95 / -120 ppm, 150 / 400 us
  latency with 40 us jitter): realised minus planned instants of 2112
  checkpoints within 10.5 us on each device, 16.1 us between them, stated
  bound (sum of both models' uncertainty) 81 us; 1604 bus frames in 22 s
  (73/s, 0.9 % of 1 Mbit/s, with the CAN merge default) (test
  `corexy_with_e_on_the_toolhead_stays_synchronised`).
* **Cold-extrusion guard.** `ExtrusionGuard::may_extrude`, installed with
  `Machine::set_extrusion_guard` (the thermal layer will); without one a
  real machine refuses extrusion unless the config says
  `allow-cold-extrusion #true`; simulated printers allow.

### Thermal with continuous motion (implemented, PROPOSED)

The seams below were built for thermal support, which is now connected.

* **One periodic mechanism, every state.** Thermal control (react to each
  sensor report, about every 250 ms: controller, duty with a 2 s deadline)
  is the first host task of every wait, then the tasks registered with
  `Machine::add_periodic(interval, f)` (contract in `queue::PeriodicTask`).
  The service pass runs both (idle, Connected/Configured, queued runs after
  feeding, single moves, enable settle, driver setup, homing moves); the
  triggered-move wait runs the same pair through
  `kiseki_host::trigger::run_with_idle` (`queue::host_tasks`, every pass,
  also pumping every device so reports keep arriving); recover and Faulted
  run thermal with duty 0 only (`Inner::faulted_tasks`). An `Err` (a thermal
  alarm, a task error) faults the machine: heaters off first, halt all,
  homing lost, queue dropped. Never blocking: heater and fan commands are
  topics, reports arrive on each client's own thermal queue. Measured:
  250 ms task, max gap 270 ms over bring-up, homing, single moves and
  queued runs (test `periodic_task_contract`).
* **Queued vs instantaneous state.** Heater targets and fan speeds are
  *queued* state: M104/M140/M106/M107 inside a stream go through
  `Machine::queue_temperature` / `queue_fan` (`queue_action`): checked on
  the command thread (name, limits; a disarmed heater is re-armed there),
  applied on the motion thread when print time reaches their point (the
  action gets the thermal state; nothing blocks). On a machine that is not
  Ready (nothing can be queued) they act at once. A queued heater target
  carries the thermal off generation read at its check; an all-off
  (`turn_off_heaters`, every heaters-off) advances it, and an older target
  is dropped when it comes due (no error). Temperature readings are
  *instantaneous*: M105 and the cold-extrusion guard read them now.
* **M109 / M190**: `wait_idle()` (the queue runs to its end at rest; a
  flush point), set the target, then wait on the command thread for the
  thermal state while control runs on the machine threads.
* **Cold-extrusion guard** (user decision: 170 °C, per extruder): every E
  move is checked when queued against the extruder's heater (`extruder {
  heater "name"; min-extrude-temp N; }`, default the heater named `hotend`,
  minimum default the heater's `min-extrude-temp`, else 170 °C);
  `allow-cold-extrusion #true` bypasses; a simulator without the
  extruder's heater allows; `Machine::set_extrusion_guard` overrides (tests
  of motion only). So `M104 S210` followed at once by extrusion is refused
  unless an `M109` made the hotend hot first; slicers emit M109 first. A
  feeding move is also refused when the target was turned down below the
  minimum and no queued target of the heater is pending
  (`Peripherals::may_feed`, `docs/thermal.md` "Cold extrusion at queue
  time"); the commit-time check covers the rest.
* **Thermal fault mid-print** (device-latched or host monitor): heaters
  off, Faulted, motion halted, the queue dropped; queued actions of
  dropped moves (a later M106, M104) never fire; fans keep running.
* **Print-time actions** return `Result` (error = fault).

### Segment rate and link budget (measured, simulator)

Regenerated 2026-11-27 with the defaults (merge 0.1 µstep USB, 0.25 CAN,
queue depth 64, queue-time and link limits on), release CLI, default
unknown-command policy:

| run | device | segments/s (over the run) | bytes/s | min queued | bus |
|---|---|---|---|---|---|
| `test-print.gcode`, ender3 (262 s machine time, 117x) | main (USB) | 45 | 566 | 150 ms | |
| `test-print.gcode`, CoreXY (243 s, 70x) | main (USB) | 60 | 744 | 150 ms | |
| same | tool (CAN) | 14 | 184 | 150 ms | 89 frames/s over the motion, 1.1 % of 1 Mbit/s |
| 0.05 mm arcs at 60 then 150 mm/s (scratch stress file) | main (USB) | 85 | 1076 | 150 ms | |
| same | tool (CAN) | 7 | 97 | 150 ms | 206 frames/s, 2.6 % |

Test `can_budget_exact_and_tolerance_merging_and_link_limit` (8 laps of a
2 mm circle of 0.05 mm chords at 150 mm/s, E on the simulated CAN bus):

| case | E segments/s | per move | bus frames/s | of capacity |
|---|---|---|---|---|
| 1 Mbit/s, merge 0, no limits (before the CAN decision) | 2606 | 0.93 | 7873 | 98 % |
| 1 Mbit/s, exact ratio, merge 0 | 26 | 0.01 | 140 | 1.8 % |
| 1 Mbit/s, merge 0.25 (CAN default), limits on | 27 | 0.01 | 153 | 1.9 % |
| 250 kbit/s, merge 0.25, limits on | 21 | 0.02 | 123 | 6.2 % |
| 250 kbit/s, merge 0, link limit only | 327 | 1.13 | 1026 | 51 % (path slowed from 2797 to 288 moves/s) |

Worst segment-end error vs the ideal 1.0 to 1.3e-4 µstep; no underrun.

**Segment-rate limits** (`Inner::link_limit`, constants in `queue::model`,
PROPOSED values): per device a link capacity in segments/s times
`link_fraction` (0.6): CAN bit rate / 125 bits per frame / 3.5 frames per
segment (2 + ack + overhead), shared by the CAN devices of one bus; USB
CDC full speed 400 kB/s usable (a third of the ~1.2 MB/s bulk maximum);
UART 250 kbaud / 10 (no baud setting yet); 20 bytes per segment on stream
links. With each motor's learned density `d_m`: `v <= L rate_link / Σ d_m`
and `v <= L rate_queue / d_m`, quantised down in 5 % steps so neighbouring
moves cruise (no oscillation: the dense/sparse test has no stops).

Corner floor (impl, ksk-7dhw): `d_m` is learned at commit and used when a
move enters the window, up to 2 s earlier, and adapts over about 20 moves,
so a run of short moves after long ones was planned with the old density.
A move that turns motor `m` by more than merging absorbs (velocity step
`|Δc_m·u| v period` above the merge tolerance, at least `KINK_TOLERANCE`,
µstep per sample) gets a 1-sample kink segment and a new segment, so there
`d_m >= CORNER_SEGMENTS`. `v` is the move's speed limit before lookahead,
an upper bound of the junction speed (the real one is known only later), so
the floor fires somewhat more often than kinks occur; keep it that way.
The planned shape is not known at this point: a short move that still
reaches cruise has 4 segments (kink, acceleration, cruise, deceleration),
so the constant is 5, one above that worst case. It is an empirical floor,
not a bound: 4 missed the guarantee by 14 ms on the CoreXY example. A bound
needs the per-move density from the planned trapezoid and/or a deeper
device queue (bean ksk-4h5c). A miss is reported once per device
(`warning:` on stderr; `least queued` and `below the guarantee` in the
`gcode` and `print` summaries); nothing slows or faults on it.

The step scales with microsteps per mm: the test print's 0.19 mm arc moves
have about 0.075 µstep/sample at 16 microsteps (below USB's 0.1) and 0.15
at 32. Without the floor they (4.7 ms, 3 segments each, learned d
1.24..1.9) left 64 segments covering 76 ms on the Trident at 32
microsteps (Ender 3 at 64 microsteps: 79 ms; CoreXY example at 32: 80 ms);
with it at least 100 ms on every device, Trident print time +0.7 %. The
0.05 mm arc test (steps at most 0.021) is unaffected. Nothing is refused;
the path slows. The simulated bus counts frames but does not
model bit timing: the loads are computed.

### Resonance excitation (implemented on the simulator, ksk-wrp4)

The accelerometer measurement (`Machine::resonance_measure`,
`crates/kiseki-machine/src/measure.rs`) moves one axis with its own
generator (`excite.rs`): a chirped triangle wave of acceleration. It is
the queue's second source of committed motion, exclusive of the lookahead
window (`Engine::excite`, `step_excite`, `commit_excite`):

```
excitation schedule (knots) ─▶ commit whole intervals up to the 250 ms horizon
                            ─▶ MotorGen::add_cubic (one cubic per piece of <= 20 ms)
                            ─▶ the same streams, credit, mirror and halt paths
```

No lookahead, no shaping, no pressure advance: the input shapers are never
read or written. It is one run from rest to rest. An abort with no halt
pending becomes the excitation's own stop (at rest, no fault); a halt
faults the machine as for any motion, and `drop_queue` clears the source.
A move found in the window meanwhile faults (a bug guard). The planner's
tail (`QueueState::tail`, `last`) is forgotten when the excitation is
installed and when it ends, so the next move plans from where the motors
are (after a stop, not where the last move before it ended). The
pre-flight bounds the sweep and a stop begun from any of its knots
(`Schedule::stop_bounds`).

**Exclusion.** From the start of the stream to the end of the run
`Inner::measuring` is set, and `Inner::require_ready` refuses with
"*op*: a resonance measurement is running (it ends by itself; machine.abort
stops it)" (`MachineError::Refused`): move, dwell, queueing an action, stop
motion, home, force-move, StallGuard tuning, Z tilt, probe, bed mesh and
eddy calibration. Home and force-move first wait for the queue to empty,
and Z tilt and probe may answer "motion is queued or running" instead. A
second measurement or a check is refused with "a resonance measurement is
already running". **Not** gated by the flag: enabling and disabling motors,
shaper and pressure-advance setters, heaters and fans. The run checks the
state, the axis' homing, a pending halt and the abort flag again under the
lock that installs the excitation, and each 50 ms poll ends it at once if
the machine left Ready (a direct caller disabling the motors, a fault, a
halt, shutdown), with a message saying so.

In the daemon the measurement runs on the command thread, so other queued
commands do not reach the machine until it ends: they wait and run
afterwards from where it left the head; only a `job.start` sent while it
runs is refused at intake. The daemon clears the machine's abort flag when
the measurement returns, as after a console line, so an abort meant for the
measurement ends with it (a `TEMPERATURE_WAIT` sent next would otherwise be
refused as aborted and turn the heaters off).

Figures, bounds and the exit paths: see the resonance measurement code and tests.

## Input shaping and pressure advance (implemented on the simulator; user-accepted as built 2026-11-30)

Bean ksk-flk6. Code:
`crates/kiseki-machine/src/shaping.rs` (pure), used by `queue.rs`
`commit_move`. Nothing on the wire or in the evaluator changes; the
bit-exact mirror is untouched. With neither feature set the stage does not
exist and the planner's pieces reach the segment generators as before:
test `disabled_shaping_sends_the_recorded_unshaped_stream` compares the
segment stream the simulated device receives for a fixed job with a digest
recorded on `main` before the feature existed (52047a78), on a machine
that never had the settings and on one where they were turned on and off
again at run time.

**Model.** Both features replace a pose coordinate by a finite sum of
time-shifted copies of its planned trajectory:

* Input shaping, per axis X and Y: `x_s(t) = Σ A_i x(t - t_i)`, `Σ A_i = 1`
  (Singer and Seering 1990, "Preshaping command inputs to reduce system
  vibration", ASME J. Dyn. Sys. Meas. Control 112(1), doi:10.1115/1.2894142).
  A mode with natural frequency `ω_n`, damping ratio `ζ` and damped
  frequency `ω_d = ω_n √(1-ζ²)` rings after the last impulse with an
  amplitude proportional to `|Σ A_i e^{ζ ω_n t_i} e^{j ω_d t_i}|`; a shaper
  makes that zero. With impulses spaced evenly by the phase `θ = ω_d Δ` and
  `A_i = b_i K^i`, `K = e^{-ζ θ / √(1-ζ²)}`, the condition is
  `Σ b_i e^{j i θ} = 0`. Own derivation from that condition
  (`shaping::impulses`, checked numerically by `shaping::residual` in the
  unit tests):

  | type | impulses | spacing | `b` | length at 40 Hz, ζ 0 |
  |---|---|---|---|---|
  | `zv` | 2 | half a damped period (`θ = π`) | `1, 1` | 12.5 ms |
  | `mzv` | 3 | 3/8 of a damped period (`θ = 3π/4`) | `1, √2, 1` | 18.75 ms |
  | `zvd` | 3 | half a damped period (`θ = π`) | `1, 2, 1` | 25 ms |

  Three evenly spaced impulses cancel the mode for any `θ` with
  `b = (1, -2 cos θ, 1)`; `θ = π` is the double root (ZVD, also zero
  derivative with respect to frequency), `θ = 3π/4` the shorter one. Residual
  at a 10 % frequency error, ζ 0: ZV 15.6 %, MZV 8.5 %, ZVD 2.4 % (a longer
  shaper tolerates a worse frequency estimate and rounds corners more).
* Pressure advance: the linear model, the extruder leads the planned
  filament position by `K` times the filament speed, with the speed
  averaged over a window `w`. The mean of `de/dt` over `[t - w/2, t + w/2]`
  is exactly `(e(t + w/2) - e(t - w/2)) / w`, so
  `e_pa(t) = e(t) + (K/w)(e(t + w/2) - e(t - w/2))`: three impulses
  `+K/w, 1, -K/w` at `-w/2, 0, +w/2`. The same idea (pressure advance as a
  shaper on E with a centred moving average) is in Prunt
  ([prior-art.md](prior-art.md)); the code here is our own.

**Exact, order 2.** A sum of shifted piecewise quadratics is piecewise
quadratic, so every motor's shaped position is exactly a quadratic in the
sample index between two breakpoints (a planned piece boundary shifted by
one impulse time). `shaping::emit` gives each such interval to the motor's
`MotorGen` as one quadratic (`MotorGen::add_with`); anchoring, merging
within the device's `merge-tolerance`, the corner rule, the cubic fit of
dense stretches and the wire limit checks are the generator's as for
unshaped motion (the fit runs after shaping, on the shaped pieces: a
corner's impulse steps are fitted together where one cubic covers them).

**Time alignment.** Every channel's impulse set is shifted so that its
centre (a shaper's amplitude-weighted mean time; the unit impulse of the
advance set) sits at one common delay `D` (the largest lead any set needs:
`max(mean_x, mean_y, w/2)`) and no impulse lies in the future. So X, Y, Z
and E stay in step with each other: the shaped toolhead follows the planned
path `D` late and the extrusion, advance included, is computed on the same
delayed time base (this is how pressure advance stays in sync with the
shaped X/Y motion). The stage needs committed motion only; the lookahead
window and the commit horizon are unchanged. Print-time actions (M104,
M106, M400's mark) fire `D` later to match.

**Start, end, stops.** A run starts at rest (the stage sees the start pose
for all earlier time) and ends `span` (the largest impulse delay:
typically 10 to 70 ms; at the config limits 231 ms for a `zvd` shaper at
5 Hz with damping 0.5, `1 / (5 √0.75)`, and 200 ms for the largest
pressure-advance smooth time) after its planned end: the final commit emits that tail and closes
every motor on the same whole-microstep target as unshaped motion, so the
final motor positions are identical with and without shaping
(`shaped_prints_end_exactly_on_every_target`;
`random_operations_conserve_every_motor_position` for random input).
Cancel (`stop_motion`) and the cold-extrusion stop replace the window by
the shortest stop along the path and commit it through the same stage; a
job's pause lets the motion already queued run to its end at rest (the
job runner drains the queue, it does not cut it). Both end at rest on the
commanded pose `span` later (`shaped_job_pause_resume_and_cancel` in
`crates/kiseki-gcode/tests/integration/job_shaping.rs`). A fault halts the devices
as before, tail included (position lost until `recover`;
`shaped_job_fault_mid_print`). Dwells inside a run are standing
pieces like any other. Homing, probing, Z tilt, mesh probing and single
moves (`move_to`) do not go through the queue and are **not shaped and not
advanced**.

**What is advanced.** Filament fed during a move with X/Y/Z motion
(`E` increasing). Retractions, unretractions and other extrude-only moves
are not: the planned E is split into an advanced and a plain channel that
add up on the extruder motor, so a retraction takes exactly its length off
(`advance_across_junctions_and_retractions`). At a stop before a retraction
the advance decays over the window while the retraction starts; the two
superpose.

**Planner interaction.**

* Lookahead and junction speeds are those of the unshaped path: shaping
  does not change the plan, it changes how the motors follow it. A shaper
  with positive amplitudes is a weighted mean, so the shaped axis speed and
  acceleration never exceed the planned ones; a corner's velocity step is
  split into one step per impulse.
* Shaping rounds corners (the toolhead cuts a corner by roughly the
  junction speed times the shaper length); nothing compensates for that.
* Every limit that held on the wire without shaping still holds with it,
  for any path, by planning ahead (the move is slowed; **the advance is
  never clipped**, and a print never faults on its geometry). The proofs
  and what they cost are in "Limits: the proofs" below.
* Segment rate: each planned piece boundary appears once per impulse on
  every motor it moves. Measured on the simulator with shapers on X and
  Y plus advance 0.04 s: segments +22 % (cartesian) and +44 % (CoreXY with
  the CAN toolhead) after merging (`shaped_prints_end_exactly_on_every_target`);
  `data/test-data/test-print.gcode` through `--sim print` takes 7:20 instead of
  7:15 (cartesian) and 7:06 instead of 7:00 (CoreXY), planned motion time
  of the small heated print +4 to +6 %; the 100 ms queued-time guarantee
  held on every device. Those figures are from before the limits below;
  with them, `mzv` at 40 and 35 Hz on X and Y and advance 0.04 s (smooth
  time 0.04 s), the file takes 7:23 (cartesian) and 7:08 (CoreXY), least
  queued motion 150 ms on every device. The corner floor of the segment-rate
  limit is not scaled by the impulse count (bean ksk-znog); with the
  cubic fit (2026-11-30) shaped corners mostly need no extra segments:
  segments with `mzv` on the Sovol-class jobs fell 15 to 26 % and every
  shaped run kept 100 ms (table in "Queue-time guarantee"), so the floor
  is left as it is.

**Limits: the proofs.** `Inner::mixed_axis_caps`, `Inner::advance_limits`
(`machine.rs`), `Cornering::e_window` (`lookahead.rs`); read back with
`Machine::shaped_limits`. Tests: `crates/kiseki-machine/tests/integration/shaping_limits.rs`.

1. *One impulse set per motor: nothing to add.* A shaper's amplitudes are
   positive and sum to 1 (unit test), so a shaped axis velocity
   `Σ A_i v(t - d_i)` is a weighted mean of that axis' planned velocity at
   several times, and likewise its acceleration between junctions (a
   junction's velocity step is split into smaller ones). A motor whose
   axes all carry the same impulse set (every cartesian motor; CoreXY
   belts with the same shaper on X and Y, or none) runs at the same mean
   of its own planned rate, `Σ A_i (c_x v_x + c_y v_y)(t - d_i)`. Every
   planned move keeps that rate below the step limit (less 0.5 % for wire
   rounding and the clock-rate estimate) and the motor's `max-accel`, so
   the mean does too. No margin is needed.
2. *CoreXY belts under two different impulse sets.* The two means are then
   taken at different times, possibly in different moves, and the planned
   per-move limit says nothing about the sum (a zig-zag about a diagonal
   with legs of a quarter shaper period ran the summing belt `1 + tan δ`
   times its planned rate and faulted the former 5 % margin: review
   finding 1, now the regression test
   `corexy_zigzag_under_different_shapers_stays_within_the_step_rate`).
   What does hold is `|rate| <= |c_x| max|v_x| + |c_y| max|v_y|`, the
   maxima taken over the whole run. So while the X and Y settings differ,
   every move is planned within per-axis velocity caps `V_x`, `V_y`
   (`v |u_x| <= V_x`, `v |u_y| <= V_y`): the configured limits
   `min(kinematics max-velocity, axis max-velocity)`, scaled down together
   where needed so that `|c_x| V_x + |c_y| V_y` is at most the belt
   motors' step limit (less the same 0.5 %). The same argument with
   accelerations gives per-axis acceleration caps for a belt motor with a
   stepper `max-accel`. **Cost:** none while `max-velocity` is at most half
   of the belt step limit (then the scale is 1); above that, moves along
   X or Y are held to half the step limit, 45 degree moves keep the full
   step limit they had (`√2 V`). The example printers are far below:
   Trident on the Octopus H723, 160 microsteps/mm, 16 steps per 50 µs
   tick: step limit 1984 mm/s, `max-velocity` 300, caps 300 (no cost up to
   992 mm/s); `corexy-4z-ebb36` on the simulator board (25 steps per tick,
   80 microsteps/mm): step limit 6207 mm/s, no cost. In the review's
   configuration (`max-velocity` 230 at a step limit of 237.5 mm/s) X and
   Y moves are held to 118 mm/s, diagonals stay at 167 mm/s. The segment
   generator's check against the device limit stays as a defence; the
   zig-zag and the random test
   (`corexy_random_paths_under_different_shapers_stay_within_the_step_rate`:
   random shaper pairs, zig-zags about every diagonal with leg times
   around the impulse spacings, `max-velocity` at the step limit) never
   reach it (peak 0.947 of 0.95 microsteps per tick).
3. *The extruder under pressure advance* (any kinematics; the extruder
   motor carries E only, so 1 covers it without advance). Its three
   impulses are not a mean (`+K/w, 1, -K/w`). With `q(t)` the planned
   speed of the advanced filament (0 outside advanced moves) and `p(t)`
   that of all other filament motion, the extruder runs at
   `p + q + (K/w) (q(t + w/2) - q(t - w/2))`. The last term is bounded by
   how much `q` can change within a time span `τ`:
   * inside moves by at most `R τ`: every advanced move accelerates at
     most `R / r` (`r` its filament per mm of path);
   * at junctions by at most `J (τ / w + 1)`: the filament speed step
     allowed at the junction into a move is `J min(1, T / w)`, `T` the
     least time that move can take (`length / v_max`). Every move that
     starts inside the span, except the last, also ends inside it, so
     those `T` add up to at most `τ`. Stops (a dwell, an extrude-only
     move, a reversal) have `q = 0` on both sides.

   Over the window (`τ = w`) the advance term is within
   `K R + 2 (K/w) J`; next to a stop, where `q` starts from 0
   (`τ = w/2`), within `K R / 2 + 1.5 (K/w) J`. Moves with X/Y/Z motion
   that turn the extruder (printing moves, wipes that retract while
   moving) are planned the first amount below the extruder's
   `max-velocity` and its step limit (less 0.5 %), extrude-only moves the
   second amount below `max-extrude-only-velocity` and the step limit.
   Acceleration: an advanced move's is `r a (1 + 2K/w) <= R (1 + 2K/w)`,
   any other move's its own plus at most `2 (K/w) R`, and those moves are
   planned that much below `max-accel` / `max-extrude-only-accel`. The
   constants: `R` is the least of both extruder accelerations over
   `1 + 2K/w`, half the lowest velocity limit over `K`, and the filament
   acceleration of a line of cross-section `nozzle-diameter²` at the
   toolhead's `max-accel` (so a thicker line accelerates more slowly
   while advance is on); `J` is `instantaneous-velocity` over
   `max(1, K/w)`, and at most an eighth of the lowest velocity limit over
   `K/w`. **Cost** with advance 0.05 s, smooth time 0.04 s: Ender example
   (`max-velocity` 50, extrude-only 40 mm/s): printing moves up to
   41.3 mm/s of filament, retractions 35.2 instead of 40 mm/s,
   `instantaneous-velocity` 0.8 instead of 1 mm/s (less into moves
   shorter than 40 ms); CoreXY and Trident examples (30 and 60 mm/s):
   18.0 mm/s (43 mm³/s) and 53.5 mm/s. Reproduced before the fix, on the
   wire: 4.68 mm/s at a `max-velocity` of 4 across a junction (review
   finding 3), 47.2 mm/s at a `max-extrude-only-velocity` of 40 in a
   retraction right after an advanced move (finding 4), 14.3 of 12 mm/s on
   random paths; after it 2.98, 37.9 and 11.3
   (`advance_across_a_junction_stays_within_max_velocity`,
   `a_retraction_after_an_advanced_move_stays_within_its_limit`,
   `advance_random_paths_stay_within_the_extruder_limit`).

These bounds are for the worst path; an ordinary print uses a fraction of
the reserve. Tracking what the neighbouring moves really do, instead of
global constants, would give some of it back (bean ksk-znog).

**Settings.** Config: `input-shaper` in an axis, `pressure-advance` and
`pressure-advance-smooth-time` in `extruder` ([config.md](config.md)).
Run time: `Machine::set_input_shaper`, `Machine::set_pressure_advance`
(G-code `SET_INPUT_SHAPER`, `SET_PRESSURE_ADVANCE`, `M900 K`). A setter
checks its values first (a bad value is refused at once) and does nothing
when they are already in force (a slicer that repeats `M900 K<same>` does
not stop the toolhead). `M900` takes `K` only; any other parameter is an
error like any unknown parameter.

*Shapers changed by a job last for that job* (user decision 9,
2026-12-06; ksk-w4zz). `Job::run` records `Machine::shapers()` (X and Y)
at its start, beside the toolhead-limit reset, and gives them to
`Machine::restore_shaping` at its single end point, which every end state
passes (done, cancel, a G-code error, an abort or emergency stop, a
fault, a panic, a job that fails before its first line). What comes back
is what was in force at the start, a value set from the console before
the job included, not the config's. `restore_shaping` sets the X and Y
shapers directly under the machine and queue locks when nothing is
queued or running, in any state, Faulted and Shutdown included: no
motion, no state change, no fault cleared, and a stop left from an abort
stays for the next queue call (it does not go through `begin_drain`).
Every job end reaches it with an empty queue (done: drained; cancel and
error: `stop_motion`; fault, abort, emergency stop: the queue dropped),
so it does not wait there. With motion queued it asks for a flush and
waits until the queue is empty, looking every 100 ms; queued motion ends
by running out, by a clean stop or by a fault (which drops it; a queue
that stops progressing is faulted by the stall watchdog), and the
settings are replaced then. A failed restore (only possible with motion
queued in a Shutdown machine, which shutdown's queue drop rules out) is
a warning line in the job's output. Pressure advance and the
toolhead-limit reset are not part of it; shapers set outside a job are
untouched. A daemon restart in the middle of a job leaves nothing
changed: every new `Machine` takes its shaping settings from the config
(`Shaping::from_config`).

*Pressure advance inside a run* (bean ksk-9ubx). Every move is tagged
when it is queued with the advance in force (`MoveSpec::advance`, from
`QueueState::advance`), like the toolhead limits: a change applies to the
moves queued after the command, in order, and the committed prefix is
never altered. A change is made at once, without waiting, when the run
can take it (`Shaping::live_change`): only the advance changes, advance
or a shaper is already on (so the run has a transform stage), and the new
half window `w/2` is at most the stage's common delay `D`, which a run
keeps from its start (the stage is set up at the run's first commit from
the shapers and the first move's tag). `D` never grows along a chain of
such changes, so every later tag fits the stage of whichever run carries
it. Otherwise (a shaper change, turning advance on with nothing shaping,
a longer smooth time than the run allows) the setter waits for queued
motion to end (like M400) and changes the settings at rest, under the
machine and queue locks, as before. Either way a move another thread
planned under the old settings and has not queued yet is planned again
(`QueueState::shaping_gen`).

The stage splits the advanced filament `a(t)` at the first piece of each
move whose tag differs from the one before (*epochs*, `shaping::Epoch`):
`a_e(t) = a(clamp(t, T_e, T_{e+1}))`. Each epoch's part is shaped with
its own impulse set (`+g, 1, -g` at `D - h, D, D + h`, `(g, h) =
(K/w, w/2)`; a single impulse at `D` when off), and the shaped advanced
filament is `Σ_e S_e[a_e] - Σ_{e>=1} a(T_e)`. Each term is a sum of shifted
continuous functions, so the extruder position is continuous; with one
epoch it is the former formula; once the last impulse has passed, every
set sums to 1 and the extruder is on the planned position, so nothing is
lost or gained. The advance of a move is that of its own tag once the
window has passed its start; across the boundary the lead moves from
`K_o v` to `K_n v` within `max(w)` (the transition is `w` long when only
`K` changes). Old epochs are dropped once no impulse sees them. Plain
filament, X, Y and Z are untouched. Tests:
`shaping::tests::advance_epochs_are_continuous_and_end_on_the_plan`,
`crates/kiseki-machine/tests/integration/advance_live.rs`.

Limits through a change (`Inner::advance_change_cap`): outside
`|t - T| <= max(h)` of the boundary only one epoch's term is non-zero and
the proofs above hold. Inside, the advance term is
`g_o (q_o(t + h_o) - q_o(t - h_o)) + g_n (q_n(t + h_n) - q_n(t - h_n))`.
Two limits hold the filament speed `q_T` at the junction where the
boundary lies:

- *Speed.* The extruder runs at most `(1 + g_o + g_n) Q`, `Q` the largest
  planned filament speed within `W = 2 max(h)` of `T`, and
  `Q <= q_T + rate W + jump (W / w_min + 1)` (`rate`, `jump` the larger of
  both settings'; without advance the extruder's acceleration over the
  largest cross-section and its `instantaneous-velocity`). So
  `q_T <= e_lim / (1 + g_o + g_n) - rate W - jump (W / w_min + 1)`. When
  that bound is negative even a stop at the boundary would not hold the
  limit (`rate W + jump (...)` alone exceeds it), so the change is not
  taken inside the run: it waits for the queue like a shaper change
  (`ChangeCap::Wait`). This happens with a slow extruder or a large `g`:
  on the Ender test fixture (`rate W + jump (...)` = 7.3 mm/s at `w` =
  0.04 s) for `K` 0.03 to 0.05 with `max-velocity` below about 22 mm/s,
  or with `g_o + g_n` above about 5.8 at its 50 mm/s.
- *Step.* Each epoch's filament speed is cut off at `T`, so the advance
  term steps at `T - h` and at `T + h`: by `(g_n - g_o) q_T` each when the
  smooth time is unchanged (or one side is off), else by `g_o q_T` and
  `g_n q_T` at separate times. Each step is held to the extruder's
  `instantaneous-velocity`, as at a corner:
  `q_T <= instantaneous-velocity / |g_n - g_o|` (`/ max(g_o, g_n)` when
  the smooth time changes). A continuous hand-over between epochs would
  avoid the step but needs higher-degree pieces; not built.

The junction into the first move queued after the change, whatever its
kind (a travel or retraction included, since the boundary is at its
start), gets the smaller limit on the filament speed of the moves on
either side (`QueueState::advance_change`, applied in
`Machine::push_with`). Further changes before that move keep the old side
of the boundary: the limit is computed from the setting of the last move
queued to the newest one. What it costs on the Ender test fixture
(`instantaneous-velocity` 1 mm/s, `w` 0.04 s, a 0.4 x 0.2 line,
150 mm/s): `K` 0.03 to 0.04 slows the junction to 122 mm/s, 0.03 to 0.05
to 61 mm/s, 0.03 to 0 to 41 mm/s, about 3 to 40 ms per change; turning
advance on or off with a small smooth time (`g` = 4) slows it to under
10 mm/s. Tests: `advance_change_steps_the_extruder_within_instantaneous_velocity`,
`two_advance_changes_before_a_move_limit_the_outer_pair`,
`advance_change_before_a_travel_keeps_the_limits`,
`advance_change_waits_when_no_junction_speed_holds_the_limits`,
`advance_changes_stay_within_the_extruders_limit`. The extruder's
acceleration inside the window is not bounded separately (tested on the
wire only).

**Toolhead limits at run time** (`SET_VELOCITY_LIMIT`, ksk-6x8w).
`Machine::set_toolhead_limits` sets the toolhead velocity, acceleration
and square-corner velocity (`ToolheadLimits`, held in `Inner::toolhead`)
for moves queued after the call; it does not wait. Each move is planned
(`Inner::move_spec`) with the values in force when it is queued, and its
`v_max`, `accel` and entry junction limit are stored in its `MoveSpec`
and never change afterwards: the committed prefix of the queue is
untouched (ksk-6ru1). The junction into the first move after a change
uses `min(accel)` of both moves and the new move's cornering, so it is
that move's entry limit. Values are capped at the config's kinematics
values (the setter caps, G-code notes it), so an override only ever
lowers a limit. G0/G1 from G-code (a job, the CLI, the daemon's
console) go through `Machine::queue_move` and obey the override with or
without a bed mesh (user decision 2026-12-03). Homing, probing, Z tilt,
bed-mesh probing and every other move the machine makes itself keep the
config's values (user decision 2026-12-03): `move_toolhead` plans with
`limits()`, which reads only the config, and `Machine::move_to`, which
with a mesh in force goes through the queue, passes
`ToolheadLimits::of_config` there (`queue_move_with`). The config values come back
at the start and end of a print job and with every new `Machine`
(reconnect, reload).

Why the proofs above still hold: every bound there is a cap computed
from config ceilings (`mixed_axis_caps` from
`min(kinematics max-velocity/max-accel, axis limits)`,
`advance_limits` with `nominal * kinematics max-accel` as one term of
the filament acceleration cap) and applied per move as a `min`; none
assumes that a move reaches the toolhead limit. A move under a lower
override is planned with the same caps and a lower toolhead term, so it
still meets each of them. Cornering: the deviation is recomputed from
the override, `δ' = v_sc'² (1 - √½) / (a' √½)` (`ToolheadLimits::cornering`),
so the junction speed `sqrt(A R)` with `A <= a'` is at every angle at
most `v_sc' sqrt(k(θ))` and so at most what the config's `v_sc` allows
at its own accel; the Z velocity step stays at most the config's
`z_jump`; `e_jump` and the pressure-advance window are unchanged.

**Telemetry.** `print_time_s` in the telemetry tap is the planner's print
time; with shaping on the devices run `D` behind it (the positions in the
same snapshot are the real, delayed ones from the wire logs). Kept as it
is (impl): nothing correlates the two today; a consumer that does must add
`D` ([monitor.md](monitor.md)).

**Not built.** Advance tuning patterns (bean ksk-3f6m; resonance
measurement is built on the simulator: "Resonance excitation" above), EI and other shapers (ksk-2ehi), a
shaper change without a stop (pressure advance changes without one,
ksk-9ubx), cubic refit (ksk-g79n),
tighter (path-aware) limits and the corner floor of the segment-rate
limit (ksk-znog).
Nothing has run on hardware: hwtest 176 to 178, 257 (advance changed inside a run).

## Print jobs (implemented, PROPOSED)

`kiseki_gcode::job` (in `kiseki-gcode`: it is a loop over the
`Interpreter`, needs nothing else, and a daemon can use it as a library).
`Job::open(path, JobOptions)` (or `from_reader`, `from_text`), `job.handle()`
gives a `JobHandle` (clone, any thread: `pause`, `resume`, `cancel`,
`status`), `job.run(&machine, on_status)` runs on the command thread to a
final state and returns a `JobReport` (final `JobStatus`, output lines,
interpreter, `exit_code`). The handle only sets flags (never blocks), so a
keyboard thread or a signal handler outside a virtual-time world may use
it; the runner looks at them between lines (and between macro steps and
the chords of a `G2`/`G3` arc), every 100 ms while it waits in M109/M190
and while paused, and every 100 ms while it waits for queued motion to
run out: after the file's last line, and before a command that waits for
the queue (`M400`, M109/M190, `G28`, `M18`/`M84`, `FORCE_MOVE`,
`Z_TILT_ADJUST`, `BED_MESH_CALIBRATE`, `BED_MESH_CLEAR`, the StallGuard
tune), which the runner drains first (`Runner::drain`, `begin_drain` and
`poll_drain`; K-819). Pressure advance and input shaper changes, which
wait for the queue only sometimes, keep their own wait. A pause asked
during such a drain pauses there (Pausing, then Paused at rest); resume
goes on with the drain (after the last line: the job ends Done).

* **States:** Idle → Running ⇄ Pausing → Paused → Running; Running,
  Pausing or Paused → Cancelling → Cancelled; Running → Done; any →
  Failed(reason).
* **Progress** (`JobStatus`, refreshed every `status_interval`, default
  250 ms machine time, and on every state change): `read` (bytes, lines,
  layer handed to the machine) and `done` (what has **executed**: a
  print-time marker, `queue_action`, every 25 lines and at every layer
  change, and everything read after a flush: M109/M190, pause, end); live
  Z; layer from `;LAYER:n` comments when the file has them, else counted
  at the first extruding move above the current layer's Z; elapsed and
  paused time; remaining = active (unpaused) time × (1 − f) / f with f
  the executed byte fraction, shown from 1 % (heat-up inflates it early);
  heaters (temperature, target); the heater being waited for; queue health
  (`Machine::queue_health`: motion queued ahead, committed plus planned,
  pending items, per-device buffered time at the last measurement).
* **Pause drains:** no further line is read, queued motion (bounded as
  above: a pause is at rest within about `MAX_PLANNED_AHEAD` 2 s + the
  250 ms horizon + `PENDING_AHEAD` + the move under way; worst 3.0 s over
  60 pauses on `test-print.gcode`, was 12.2 s) runs to its end at rest,
  heaters keep their targets, motors enabled. Resume reads on from the
  next line: the toolpath is the unpaused one with one extra stop (test:
  same motor positions and E as an unpaused run). Pause during an
  M109/M190 wait pauses at once (nothing queued); resume restarts the wait.
  No park, retract or Z lift (bean for richer pause behaviour). While
  Pausing, a cancel acts at once (`stop_motion`) and a resume drops the
  pending pause (the job goes on reading; it never reaches Paused). A
  truly fast pause (decelerate now, replay the dropped lines) is bean
  ksk-bx56.
* **Cancel:** `Machine::stop_motion` (shortest stop along the queued path,
  the rest and its queued actions dropped), then every heater and every
  fan without a heater link off; motors stay enabled and homed, machine
  Ready. During a heat wait or a drain: the wait ends, same end state.
  The committed motion runs out first, heaters still on: moves are
  committed whole, so the move under way finishes, and one more if the
  cancel lands within the 250 ms commit horizon of its end (a cancel
  during the job's last move stops nothing). With long slow moves (Z
  lifts, purge or E-only moves, low M220) that is tens of seconds, up to
  about a minute. This is decided (user, 2026-12-15, K-825 won't do):
  planning does not cut a committed move for a cancel; the emergency stop
  halts at once.
* **Seen within `POLL`:** cancel, pause and console lines are looked at
  between lines, macro steps and arc chords, and every `POLL` (100 ms)
  while the runner waits: in a drain, a heat wait, and for queue room
  (K-826). With the planner full, `Runner::room` waits for room in `POLL`
  steps (`Machine::wait_queue_room`, the queue's own rule, nothing
  queued) with `check` between them, before it reads the next line, runs
  a macro step, queues an arc chord or a progress mark (including the
  layer mark of a file without `;LAYER:` comments, where the layer is
  found by Z); so the runner is never inside a queue call for a whole
  move. The queue's room rule is unchanged: the items queued are the same
  (test: an uninterrupted job's committed trapezoids and wire segments
  are those of the blocking runner, by digest; in virtual time, so it
  shows the same items and planning, not real-time equivalence). A line
  is now read and planned only once it fits, so a speed or flow factor
  or a G-code offset set from the API while the planner is full applies
  from that line, one move sooner than before.
* **Not within `POLL`: every extruding move longer than 1 s.** An
  extruding move longer than `EXTRUDE_PIECE` (1 s) is queued in 1 s
  pieces, and the runner waits inside the queue between them. That is
  every slow extruding move, not only long E-only ones: a first-layer
  perimeter (200 mm at 20 mm/s), a purge line, any extruding move at a
  low M220. A cancel, pause or console line that comes meanwhile is seen
  at that move's end: on a file of 100 mm extruding moves at 10 mm/s, a
  cancel took 0.9 to 9 s to reach Cancelling (K-826 review, finding 1),
  against 6 to 65 ms for the same moves without extrusion. Likewise for
  the other commands queued in several items (a move cut at the bed
  mesh's cells, a retraction with its hop, an exclude-object rejoin).
  Open: K-835 (let a request wake the runner between pieces). A pause or
  a console line never splits a move either way.
* **End states:** Done: motion finished, then every heater and free fan
  off (normally the file's end code did it already), motors as the file
  left them. Failed on a G-code error or refusal: motion stopped as for a
  cancel, heaters and fans off, machine Ready. Failed on a machine fault
  (including a commit-time cold-extrusion stop): the machine stays
  Faulted (the fault path turned every heater off and halted the
  devices), not recovered. A panic in the runner or in the status
  callback ends the job Failed, stopped as for a cancel, heaters and fans
  off. Job files are read as bytes and decoded lossily (odd bytes in
  comments never refuse a file); a line over 64 KiB ends the job. Exit codes: 0 done, 1 failed, 2 cancelled
  (CLI: 130 when Ctrl-C cancelled). On every end the toolhead limits go
  back to the config's and the input shapers to those in force at the
  job's start ("Input shaping and pressure advance", *Shapers changed by
  a job*).
* **CLI** (the standalone `ks --config FILE [--sim] print FILE`
  until slice 6 of the binaries split; today `ks-printer
  run --config CONFIG [--sim] FILE`): a live progress
  line on a TTY (`\r`, every 500 ms machine time; one line per state
  change), plain lines every 10 s otherwise; keys `p`/`r`/`c` on a TTY
  (cbreak via `stty`, restored on every exit: normal, signal, panic);
  Ctrl-C cancels, a second halts. On real devices the
  CLI exits without releasing the motors (host-loss timeout). With
  `--sim` the job runs in virtual time (a pause there runs the virtual
  clock fast; use `--sim-realtime` to watch). `gcode FILE` is unchanged.
* Gaps: homing (G28) is not interruptible by pause or cancel until it
  returns (a blocked `queue_move` returns within about one move); the executed view lags at most 25 lines.

## Clock

The host owns time. Each device has a clock model (required, no fallback);
host time converts to each device's tick counter
(`crates/kiseki-host/src/clock.rs`). Cross-device sync target 25 us is a
placeholder.

## Builds

- Python is required on the host for normal builds; a Python-free build
  exists for core testing.
- Native Rust extensions are crates compiled into a custom host build.

## OPEN

- Input shaping and pressure advance: the user-visible choices of
  "Input shaping and pressure advance" above are DECIDED (user, 2026-11-30, accepted as built); whether the
  extrusion should also follow the shaper's smoothing of the toolhead
  speed (it follows the planned speed, delayed) is OPEN.
- Horizon, window and merge tolerance values are PROPOSED; an adaptive
  horizon is a bean.
- Performance targets (step rate, host CPU, CAN bandwidth). The author has
  hit Klipper's step-rate, "timer too close", host CPU and CAN bandwidth
  limits; no numbers set.
- Where the host gets chip capability data (see bean blt-epcd and
  [board-definition.md](board-definition.md)).
- Whether the daemon keeps the synchronous `kiseki_host::Client`. With the
  hub, a `Client` is only the request/response and event side of one link;
  several planner-side threads sharing one device link is not designed yet.
