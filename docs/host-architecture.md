# Host architecture

The machine layer and what sits under it on the host: time, link threads,
bring-up, faults, clock models, homing, bed probing, the print-time queue,
input shaping and pressure advance, print jobs. The explainer is
[dev/09-host.md](dev/09-host.md); what is built is in
[dev/12-status.md](dev/12-status.md). The daemon on top
(`kiseki-printer`, `kiseki-api`, `kiseki-httpd`) uses the layers below
unchanged.

## Shape

One daemon per printer host talks to several devices, one link each
([protocol.md](protocol.md)); devices get per-motor segments, pin
schedules and sensor configuration. **Command time** (G-code, API calls,
macros, processed in order) is split from **print time** (after the
planner: segment generation, streaming under credit, clock sync, device
supervision; Rust only, dedicated threads). Crate layering:
[dev/09-host.md](dev/09-host.md) "Layers". Every G-code command maps to
`Machine` methods, which the daemon's API calls too; the command thread
queues moves, dwells and actions and returns, the machine's motion thread
plans and streams them ("Print-time queue").

## Time

Every host timestamp, sleep, timeout and blocking wait goes through a
`kiseki_time::Clock` (real, or a handle to a virtual `World`), taken from
the links (`BlockingLink::clock`): `Client::clock`, `Hub::clock`,
`Machine::clock`. How the virtual world schedules: [dev/09-host.md](dev/09-host.md)
"Virtual time"; API: `crates/kiseki-time/src/lib.rs` (`Monitor`, `Lock`
with `lock_urgent`, `spawn_daemon`, `World::set_stall_limit`,
`set_time_budget`, `set_watchdog`).

* **Rule**: no `Instant::now`, `SystemTime::now`, `thread::sleep`,
  `thread::spawn`, `Condvar` waits, `mpsc` receives, `JoinHandle::join`,
  `park`, `Barrier::wait` in host crates outside `kiseki-time` and the
  real-time transports (`clippy.toml` `disallowed-methods`). There are no
  ambient `now`/`sleep` functions: a stray thread using a virtual clock
  fails when it blocks ("not a participant"). Data held across blocking
  uses `Lock`; a `std` mutex held across a clock block cannot be linted
  and the watchdog catches it.
* **Failing fast**: housekeeping threads (machine service loop, hub reader
  and writer) are daemons and do not count for liveness. Every non-daemon
  participant blocked with nothing scheduled is a deadlock at once; only
  callbacks and daemon wake-ups for the stall limit (60 s virtual) is one
  too; a panicking callback poisons the world; a real-time watchdog fails
  a world with no scheduling step for 30 s of real time; `set_time_budget`
  caps virtual time. Each failure panics every participant with a message
  naming every live thread, what it is blocked in and where. When the
  creating thread ends or on `World::shutdown`, pending events are dropped
  and the other participants unwind silently. A destructor that runs
  during such an unwind may wait again. Its waits end at once, like a
  timeout, because a second panic would abort the process. A timed wait
  still moves virtual time to its deadline, so a loop that waits for a
  time to pass ends. A wait that ends early removes its deadline event.
* **Limitation**: host processing takes zero virtual time; host slowness
  is covered only by the real-time tests ([development.md](development.md)
  "Time in tests").

## Link threads

`kiseki_host::relay::Hub`.

- Every device link is split into a send and a receive half
  (`kiseki_link::SplitLink`). Per link the hub runs a **reader thread**
  (blocks on receive, timestamps each datagram right after the read, runs
  the stop/keepalive relay table, hands the rest to that device's
  `Client`) and a **priority writer thread** (writes queued prebuilt
  stop/alive messages).
- Client threads (streamer, requests, clock sync) write directly on the
  caller's thread under the link's send lock, first writing any queued
  priority messages. A stop waits behind at most the one write in progress
  on its own link and earlier stops, never behind another link; a stalled
  link blocks only its own writers.
- The reader-to-client inbox holds 1024 events (oldest dropped, counted).
  A link error or a dead link thread marks the link failed
  (`Hub::link_failed`); the machine faults on it. Worst cases:
  [triggered-stops.md](triggered-stops.md).
- `SCHED_FIFO` for the hub threads (`HubConfig::rt_priority`): requested on
  a real machine (`HubConfig::realtime()`, priority 10) unless the config
  says `machine { realtime-priority #false }` or `--no-rt` is given.
  Without the privilege it falls back to normal scheduling with one log
  line (`Machine::rt_status`). Never in a simulated world: the library
  default is off, `Machine::connect` turns it off for in-memory links and
  the hub ignores it on a virtual clock. Granting the privilege:
  [development.md](development.md).

## Machine

Code: `crates/kiseki-machine/src/{machine,devices,homing,probe,ztilt,mesh,queue}.rs`.

### State machine

States and transitions: [dev/09-host.md](dev/09-host.md) "The machine
state machine" (Disconnected → Connected → Configured → Ready, Faulted on
any fault, `recover`, final Shutdown). What the transitions check:

* **Open links** (`open_links_report`, `devices.rs`): every device is
  claimed first (`kiseki_link::owner`); a serial node also claims the USB
  identity behind it, so a board another process owns is refused under
  every name. A device with a `bridge "can"` node is opened first and its
  interface waited for (5 s) and checked by its USB strings (`bridge.rs`).
* **CAN bring-up discovery** per interface
  (`kiseki_host::can_discovery::bring_up`): guard listen (refused while
  another host is active unless `--force-can-reset`), reset every node id,
  prefix search, twin check, assign node ids, stable identify, then match
  the configured ids. The node links are kept for the session (a fresh
  link would restart the framing counters). A device reset mid-session
  falls silent and the machine faults on link loss. Details:
  [protocol.md](protocol.md).
* **Connect** in two passes. Pass 1 identifies and describes every device
  and checks it before any device gets a clock exchange, fault clear or
  host timeout: device id (`IdMismatch`), build hash (`BoardMismatch`),
  link kind (`LinkMismatch`), used motors and inputs (`MissingResource`),
  queue depth >= 4 and a stop-group slot, each stepper's driver
  (`DriverMismatch`); no answer within 500 ms is `NoAnswer`. Pass 2 clears
  and reports latched faults (`Machine::cleared_faults`) and syncs clocks
  (24 samples).
* **Build hash**: `DeviceInfo::board_hash` is the device's build word
  (CPU, flash size or boot2, bootloader offset, board-name hash, link
  kind) over the config hash of the board, link and firmware options
  (`PrinterConfig::expected_build`, `kiseki_board::build_word`). Any
  difference refuses with "device `D` must be reflashed", the decoded
  cause and the rebuild command; `--allow-firmware-mismatch` makes it a
  warning (with an RTD converter in the config or the image it adds that the
  sensor channels may differ).
* **Configure** releases leftover enabled motors and sets up every driver
  (verified); a silent driver is `DriverSetup { stepper }` and the machine
  stays Connected. It configures the eddy probe and every load cell; a
  refused configuration is a warning, not a failed bring-up (the sensor's
  commands then refuse with the reason). `recover` sends each load cell's
  configuration again; a failure there is a warning too
  (`Machine::take_warnings`). The config's host-loss timeouts are set last, so a
  failed bring-up leaves each device's timeout as it was.
* **Enable** energises every motor, waits `ENABLE_SETTLE` (130 ms) and
  aligns each motor mid-microstep ("Position convention").
* A bring-up that fails after pass 2 started devices makes each safe
  (halt, heaters off, motors released; `Started::make_safe`, also on a
  panic). A refused pass 1 sends nothing beyond identify and describe.

### Faults

Refused versus faulted: [dev/09-host.md](dev/09-host.md). Refusals also
cover bad numbers, moves the planner cannot represent, a clock model still
too poor after three re-syncs, and a homing plan that cannot run (homing
checks its whole plan first). Faults are a device fault event, a failed
link (`Hub::link_failed`), a device that stops answering, a move not ending
exactly on the mirror, any error after the first segment was sent, or
`Machine::abort`.

* **The fault path**: every heater off; `halt` to every reachable device
  (the culprit last; the healthy ones' replies collected, 200 ms each);
  homing lost; queue dropped; `Faulted(reason)`. Drivers keep their enable
  state. A vanished device is noticed at its next
  clock sample's timeout: 0.5 s plus up to 100 ms.
* **While Faulted** motion commands fail with `Faulted` and every reachable
  device still gets a lifeline every 250 ms, so none releases at its
  host-loss timeout while the user investigates.
* **Release after sitting Faulted** (`faulted-release-timeout`, default
  600 s, or `"off"`): the service then releases every driver. Requests go
  out fire-and-forget and later passes collect replies (never waiting under
  the machine lock); a silent device is retried every 1 s
  (`Status::unreleased`, `release_in`, `fault_released_at`). `recover`
  before then cancels it.
* **Recover** (`M999`): clears every fault, waits for idle motors, re-reads
  positions, re-syncs clocks; Ready, Configured (some motors were
  released) or Connected (a driver lost its configuration,
  `drivers_stale`). Fails and stays Faulted while a link is lost or a
  device is silent. Homing stays lost. It writes no driver register: a
  TOFF set by `SET_TMC_FIELD` stays, with a warning per stepper when the
  recover ends in Configured or Ready (`Machine::take_warnings`). Called while not Faulted it still
  collects any latched fault the machine has not seen.
* A lost link needs a new bring-up. A homing approach that does not trigger
  is not a fault.

### Idle timeout

`machine { idle-timeout }` (seconds, default `"off"`; `crates/kiseki-machine/src/idle.rs`).
Once the machine has been idle that long, the service loop releases it.

* **Idle** is no command and no job. The machine counts as busy while a
  `BusyHold` lives (`Machine::hold_busy`), while the print-time queue
  holds anything or a run streams, and in any state other than
  Connected, Configured and Ready. Front ends hold one per command:
  `Interpreter::execute` for every command but the reads (`M105`, `M114`,
  `GET_GCODE_OFFSET`, and lines that do nothing, such as `G21` and
  `G17`), `Job::run` for the whole job (paused
  included), the daemon for every queued method but the reads
  (`eddy.status`, `machine.endstops`, `resonance.check`) and the console
  lines (held per command by the interpreter), and for every output
  action. The machine's long operations, which may run with the machine
  lock free, hold one themselves, so a caller without a hold is never
  released mid-way: temperature waits (`wait_temperature`, and the range
  wait for as long as its `RangeWait` lives), heater calibration, homing,
  probing, Z tilt, bed mesh, the eddy calibration steps, resonance
  measurement, accelerometer recording, single and forced moves. A
  running heater calibration also counts as busy by itself. Every other
  operation start (`begin_op`) and every direct set (heater target, fan,
  LED, neopixel, `turn_off_heaters`, `disable`) touches the activity
  counter, so a short call without a hold restarts the clock. Status
  reads take no hold and touch nothing.
* **The clock** starts at the first service pass (every 20 ms) that finds
  the machine idle with no activity since the pass before, so it runs
  from the end of the last command or of the queued motion. It is looked
  at only by the background service loop, which runs only while no
  operation holds the machine lock. `Status::idle_release_in` is the time
  left; `None` while busy, after it fired, with nothing on that the
  release would switch off, or with no setting.
* **The release** runs once per idle stretch, under the machine lock,
  and only if something is on (Ready, an energised motor, a heater
  target, a free fan running, a calibration session). The calibration
  session is closed; every heater goes off (`heaters_off_checked`); every
  free fan (no heater link, no `with-motors` or `cool` rule) goes to
  duty 0; every motor is released (`release_all`, as `disable`); homing
  is lost and Ready becomes Configured. It is not a fault: one stderr
  line, `Status::idle_released_at`, and the daemon logs one `info` event,
  plus one `warn` event per heater whose zero duty could not be sent
  (`Status::idle_release_errors`; the device's duty deadline is the
  backstop). A device that does not confirm its motors' release faults
  the machine, naming the idle timeout (the heaters are already off; the
  faulted release then retries); that release is not recorded in
  `idle_released_at`. `Machine::idle_releases` counts the releases: the
  interpreter forgets its firmware retraction and hop when it moves, as
  after `M84`.
* **A command arriving in the same instant** as the release runs after
  it: the look and the release happen in one service pass under the
  machine lock, and the command's operation waits for that lock. It then
  sees a consistent, released machine (a `G1` is refused as not homed,
  an `M104` switches the heater on again).
* The daemon's state document carries `machine.idle_timeout_s` and
  `machine.idle_release_in_s`.

### Heaters and fans

Thermal reports are processed in every service pass (in Faulted too, with
heaters held off) and inside the triggered-move wait ("Thermal with
continuous motion"). A host thermal alarm (`kiseki_thermal::monitor`) is a
machine fault. Every machine fault turns every heater off first, then
halts; `shutdown` and `Drop` too. Heater commands work in Connected,
Configured and Ready; Faulted refuses them until `recover`. Details:
[thermal.md](thermal.md).

### Halt and exit paths

* **A halt is never starved** (`HaltGate`, `machine.rs`). `Lock` is not
  fair and every operation clears the abort flag when it starts, so:
  1. `Machine::halt` raises a halt-pending marker (with its reason), then
     the abort flag, then takes the lock with `Lock::lock_urgent`; it
     applies the fault under the lock and only then lowers the marker.
  2. While the marker is raised `begin_op` (every operation's start)
     refuses and faults with the halt's reason; every clear of the abort
     flag goes through `clear_abort`, which leaves it raised (SeqCst);
     `recover` and `enable` check it between device requests.
  3. A fault applied while a halt is pending takes the halt's reason.

  `clear_abort` also leaves the flag alone while a front end holds it
  (`Machine::hold_abort`, for each abortable daemon command), so an abort
  landing before the operation starts is not lost. The bound: every lock
  holder ends on the abort flag at its next poll (about 1 ms in moves and
  approaches, 20 ms in the enable settle) or on the marker at its next
  device request (at most one 0.5 s timeout); heat waits, dwells and
  queued motion do not hold the lock across their waits. Tests:
  `crates/kiseki-machine/tests/integration/halt.rs`.
* **Signals** (`ks-printer`, `main.rs`, `oneshot.rs`): `serve`:
  SIGINT/SIGTERM cancel a running job and shut down (every device halted,
  heaters off, motors released), a second exits at once; SIGUSR1 is an
  emergency stop latched until `recover`. `run`/`exec`: the first signal
  cancels (exit 130), a second is an emergency stop (131). A halt by
  itself keeps the motors enabled.
* Dropping a `Machine` without `shutdown` halts every device and releases
  every motor, best effort, 200 ms per request; `shutdown` does the same
  and reports errors.
* **SIGKILL or a crash**: on USB (STM32 CDC-ACM) DTR drops and the
  firmware stops motion at once (`HostLost`); on CAN, a pty or the
  simulator the queued segments run to their end at rest. Either way the
  drivers stay enabled until the host-loss timeout (default 5 s); the
  next connect reports the latched `HostLost`.

### Clock maintenance

* A background service thread samples every device's clock every 100 ms
  (`clock_interval`) while the machine is idle and polls events and link
  state. It only `try_lock`s the machine; an operation in progress runs
  the same service pass from its own wait loop. A model is never older
  than about 100 ms, which satisfies the triggered-move `ClockPolicy`
  (1 s; the uncertainty limit is per device, `max-clock-uncertainty-us`)
  and the move check; the re-sync in those checks is a backstop. Window:
  128 samples (12.8 s).
* **What the model fits.** Each exchange gives (send, device tick,
  receive); the midpoint is the reading's host time. A reply that waited
  on the way back has a late midpoint by half the wait. On a full-speed
  USB device behind a hub's transaction translator the reply waits for
  the host's next poll, up to one 1 ms frame, and the extra part is
  one-sided. So `ClockModel` fits (least squares) only the fastest
  samples: candidate fits over the 8, 12, 16 and 24 lowest-RTT samples,
  keeping the one with the least figure 100 ms after the newest sample.
* **Uncertainty**: `uncertainty(at) = sum |w_i(at)| * E_i + W/2 * min_a
  (|at - a| + sum |w_i(at)| * |x_i - a|)` over the kept samples, `w_i` the
  fit's weights for a prediction at `at` (extrapolation grows it), with
  `E_i = (rtt_i - rtt_min)/2 + max(3σ, gap) + 1 tick`: half the sample's
  extra round trip; the best sample's own unseen wait (the larger of three
  residual standard deviations and an order-statistic estimate from the
  24 lowest round trips, set for a 1e-4 chance per window of being
  exceeded); the reading's quantisation. `W` = 3 ppm covers a clock rate
  wandering within a 3 ppm band (NTP frequency updates), whatever its
  shape. With fewer than 10 samples each counts with half its round trip.
* **Consistency checks** on every new sample restart the fit from recent
  samples when they fail: a break test (the newest 3, 6, 12 or 24
  samples off the older line by more than 5 standard errors and half the
  per-sample floor keep only themselves, at least 16), and every sample
  within its own allowance of the line (a violation halves the window,
  to at least 16). The window stays after a break if none of the newest
  samples is off the line by more than 8 robust standard deviations of
  the window and a restart gives no clearly lower figure (0.7 times).
  Twice what they are off in the mean is then added to every sample's
  `E_i`, for this fit and the next 23. On a link with much scatter
  chance looks like a break now and then, and a fit over the 16 newest
  samples has a figure of 1 to 2 ms. The price: after a real step on
  such a link the figure can stay high until the old samples have left
  the window (13 s).
* **What it rests on**: a high-confidence bound, not a certain one. It
  assumes equal base delay both ways (a constant asymmetry is invisible,
  [triggered-stops.md](triggered-stops.md)); sample instants not locked
  to the link's poll grid and a grid of at most 1 ms (next item); waits
  near the least round trip spread enough for the order statistic; a
  rate that wanders within 3 ppm or steps enough for the break test. Not
  covered: rate steps of 30 ppm and more, on a link with 1 ms frames for
  up to 5 s after the step (rare at 30 ppm, common from 100 ppm), a
  reply grid coarser than 1 ms. Unit tests in
  `crates/kiseki-host/src/clock.rs` replay recorded Trident traces
  (`crates/kiseki-host/testdata/`) and model links with the truth known.
  After `recover` (8 samples) the figure is wide and the first move
  usually re-syncs; a run start that still fails the check after 3
  re-syncs is a refusal (a fault on the queue path).
* **Dithered sample instants.** A request sent at a fixed period meets the
  same phase of the USB poll frame every time, so a slow phase would hide
  the late midpoints. Every clock sample (background, `sync_clock`
  bursts, the queue's asynchronous samples, `ks-device clock`) goes out at
  a random 0 to 1 ms offset (`kiseki_host::clock::sample_dither`, seeded in
  virtual time). A reply grid coarser than 1 ms is not covered (no
  supported board has one). Simulator coverage:
  `crates/kiseki-machine/tests/integration/clock_frame.rs`.

### Host liveness and the device host-loss timeout

Every device releases its drivers after its host-loss timeout without a
host message ([protocol.md](protocol.md) "Host-loss watchdog"; default
5 s, minimum 1 s). Only commands and the session's lifeline
(`kiseki/host/alive`, which every clock exchange of a session is) restart
the timer; reads never do. Every lifeline period is at most
`LIFELINE_MAX_PERIOD` (250 ms), for **every** device, also those an
operation does not involve: the background clock service while idle,
paused or dwelling (100 ms); the service pass in move waits and between
steppers in driver setup; a fire-and-forget `Client::send_alive` every
`HOST_ALIVE_INTERVAL` (250 ms) in triggered moves and raw streaming.
Identify and describe in connect pass 1 do not restart a timer, so a
device left enabled by a dead host may release then; pass 2 reports its
`HostLost`. A new host's bring-up never meets an old session where the
link cannot end one: CAN discovery waits until no device reports a live
host, and on UART devices `open_links_with` stays silent on the opened
ports for the longest host-loss timeout they may run plus 2 s
(`devices::uart_quiet_period`; the previous config's timeout is
remembered across reloads by the daemon's link source). Residuals: a dead
host's `"off"` survives with no backstop on a board the cleanup cannot
reach (and a UART board with `"off"` keeps the old session); a kill mid
bring-up leaves only the device timeout. Tests: `crates/kiseki-machine/tests/integration/host_loss.rs`,
`liveness.rs`, `crates/kiseki-host/tests/host_loss.rs`.

### Position convention

* The host's continuous motor position is `c = raw - 1/2` microsteps:
  microstep `n` is the device range `[n, n+1)` and its middle `n + 1/2` is
  host position `n`. Move targets are whole `n` (device `n + 1/2`), so
  wire rounding (< 1e-3 µstep) never reaches a neighbouring microstep.
* The device steps whenever the whole part of `raw` changes, so a motor
  stands on `floor(raw) = round(c)`. Positions, the toolhead and homing
  references use that microstep.
* `round(-c) = -round(c)`, so a motor and its direction-inverted twin
  (gantry Z motors) stand on mirrored microsteps, **provided they start
  mid-step**. A device boots at `raw = 0`, the edge of a microstep (a
  rounding tie), where an inverted and a plain motor would split by one
  microstep. Hence `enable` (and `recover`) aligns every motor to the
  middle of its microstep with a half-step move that emits no step.

### The active toolhead

Code: `crates/kiseki-machine/src/toolhead.rs`. A stepper of the config
drives a kinematics role or one toolhead's extruder
(`kiseki_config::Drives`). The machine has one *active toolhead*
(`Machine::active_toolhead`), an index into the config's toolheads,
which are sorted by tool number:

* its extruder is the pose's fourth coordinate E: its steppers are the
  motors with an E share (`Motor::e`), every other motor has none. Its
  limits, `instantaneous-velocity`, cross-section limit and pressure
  advance apply to the moves;
* its heater is the one the cold-extrusion guard reads, at queue time
  (`Inner::move_spec`) and at commit (`Inner::commit_guard`), and the one
  `M104`/`M109` set without `T` (`Machine::tool_heater`);
* `Machine::extrusion_minimum` answers for any toolhead's heater (the
  job runner's and the output actions' rule against turning it down
  mid-print).

What run-time commands change about an extruder is kept per toolhead
(`ExtruderState`, `Machine::extruder_state`): its pressure advance and
smoothing window. The active toolhead's is also the setting in force in
`Shaping`; `Machine::set_pressure_advance` writes both. G-code's
retraction state (`G10`/`G11`) belongs to the interpreter and is the
active toolhead's.

The config loader refuses a second toolhead, so the active toolhead is
the one toolhead, fixed from bring-up on (none without a toolhead). Tool
changing would make it change at rest between moves (the queue drained,
so the commit-time guard reads the heater the move was queued for),
swap the motors' E share and the shaping's pressure advance with the
toolheads' state, and set the junction limit `instantaneous-velocity`
of the new extruder; none of it is built. In G-code the one toolhead's
number (its `tool=`, `T0` when left out) is accepted with no motion and
any other tool number is refused
([Supported G-code](user/14b-supported-gcode.md#tools)).

### Moves

* `move_to` plans a straight toolhead move from rest to rest
  ([motion.md](motion.md), "Planner"), maps it through the kinematics to
  every motor's microstep target, builds each motor's order-2 segments per
  device (phase lengths in that device's motion ticks from its fitted
  clock rate; speed capped by each moving motor's device step limit,
  `Capabilities::max_steps_per_tick`), and sends them with one host start
  instant converted to each device's tick through its clock model. With a
  bed mesh in force it goes through the queue instead.
* **Start lead**: at least 100 ms, else 3 x the cost per request x the
  requests sent up front + 20 ms. A request costs the measured host time
  per request (learned; 2 ms before the first), but at least the device's
  recent round trip (`ClockModel::recent_rtt`, the median of the newest 5
  samples): the up-front requests are sequential. Queue runs and
  triggered moves take the same floor. Every motor's start goes out first;
  if the first start is already in the past the move is retried with
  twice the lead (3 times); a later start or segment arriving late faults.
  A link that slows within the last half second is not yet in the figure;
  that ends safe (a refusal or a "segments reached the devices after the
  start time" fault). With a heater on, a very slow up-link (about 80 ms
  on two boards) can end enable in a device `HeaterDeadline` fault
  instead of a refusal (`tests/integration/slow_uplink.rs`).
* Segments beyond the device queue are fed under credit while the move
  runs (each ack and `Credit` topic gives the free slots; a position probe
  every 50 ms counts completions when credit is overdue). Triggered moves
  stay within the queue and are refused up front when longer.
* The machine services the devices until the planned end and checks every
  motor stopped exactly at its mirror end position (bit-exact).

### Motor references

`crate::references`. What a motor's microstep count says about its place,
and about its driver's microstep counter, holds only while the motor stays
energised and its axis referenced. The *position reference* of a motor is
lost, or replaced, when

| change | motors |
|---|---|
| `enabled` | all; none when `machine.enable` finds the machine ready, every motor on where the host has it and no driver reset since its setup (`GSTAT`), because the devices then leave the drivers alone. A driver that does not answer counts as reset |
| `disabled` | all: a release, also by the idle timeout or after a fault |
| `homed` | those that move the axis, also when it was homed before |
| `unhomed` | those that move the axis: a failed homing or Z tilt, a guard stop, `STALLGUARD_TUNE`, a TOFF back from 0 |
| `faulted` | all: the devices stopped them where they were |
| `recovered` | all: the recover read their positions from the devices |
| `driver-setup` | all at bring-up, one when its TOFF comes back from 0 |

`Inner::reference_lost` is the one place for this. When Z's reference is
the one that changes, it drops the last probed height
(`Status::last_probe`). It mutes the motor's
`motor-offset` stage, if that uses the position, and gives the motor a new
*reference epoch* (`MotorPosition::reference_epoch`), a number that is
another one after every change and that never comes back while the daemon
runs. Whoever keeps something about a motor's place keeps the epoch with it
and compares. A daemon that is started again counts from the same number
again, so an epoch kept from before its start proves nothing. `homed` cannot
serve for that: it stays true when a homed axis is homed again.

A driver that loses its supply while its motor is on loses its microstep
position, and its epoch stays until the next `machine.enable`, homing or
other change above: nothing asks the drivers for a reset in between.
Whoever relies on an `MSCNT` read earlier can read `GSTAT` for that. The
enable gives new epochs and mutes the stages that use the position, but it
does not set the driver up again; bringing the machine up does.

`Inner::reference_changed` keeps a `MotorEvent` besides, with the change,
the axis and, per motor, the microsteps where it stands and its new epoch.
One change is one event, however many motors it is about. A homing sets
the reference several times on its way and gives one event at its end.
The position is not known from a fault to the recover: the events in
between have none, and `steppers.<name>.usteps` is `null`. A homing that a
fault ends gives `faulted` and no `unhomed`. `disabled` names only the motors
whose release the device confirmed; the epoch of the others changes all
the same. The machine keeps the last 256 events until they are taken
(`Machine::take_motor_events`).

Code that finds an axis no longer trustworthy only clears its `homed`
flag. `Inner::note_unhomed` compares the flags with what was last reported
of each axis and does the rest. It runs before every look from outside (status,
position, events), before a stage is installed and before a run, so
nothing sees an unhomed axis with its old epoch.

### Motion history

`crate::history`. `Machine::positions_at` says where the motors were at
given instants, and where they had the toolhead. It goes back 120 s, and
less far when all motors together have made more than 131072 segments in
that time, which takes 8 MB.

The history keeps each motor's segments as they were sent, on the ticks of
its device, and evaluates them with the evaluator that the device uses. So
the answer has in it whatever was sent: input shaping, pressure advance, the
correction of a bed mesh, and the offset of a motion stage. Nothing
separates these again, and the planned position is not kept. The toolhead is
in the machine frame, as `Cruise::pose`, while `Machine::position` takes
the bed mesh out. A joined follower is derived from its leader.

| motion | in the history |
|---|---|
| a run of the motion queue, the resonance excitation included | as it runs: each segment enters when it is sent, and an answer goes up to the present |
| a move that holds the machine (`move_to` and the machine's own moves) | when it has ended |
| a triggered move | when it has ended, up to the sample at which each motor stopped |
| standing still | up to the last look at the machine, which the lookup itself makes when the machine is free |

Instants become ticks by the clock model as it was at the time: its reading
is kept every 100 ms and interpolated. A caller that has a tick converts it
with `ClockModel::instant_at` of that device. A motor stands still between
two samples of its motion tick, so a position is up to one motion tick old.

What gives the counts a meaning is kept beside them, by the time it changed:
the homed axes, the offset of each motor and its reference epoch. An old
time is answered with the reference of that time. Compare the epochs before
two positions are used together.

A time without a position says why:

| `NoPosition` | the time |
|---|---|
| `Old` | is before what is kept, or before the last recover |
| `Pending` | is in the future, or in a move that still holds the machine |
| `Gap` | is between a fault and the recover, or in motion that the history cannot account for |

A fault makes a gap that begins before it, because the host learns of a stop
after it has happened. In a queue run the gap begins at the first motion
that a device has not reported as completed. Reports come every few
segments, so on slow, plain moves this can be many seconds before the
fault. Until the fault is known, the history gives the motion as it was
sent. After every move the end of the segments is compared with the motor's
position. Where they differ there is a gap.

A position is where the motor was due by the clock of its device. When the
motion interrupt of a device is held up, its steps come late. The device
reports this at the end of a triggered move, and a lag of more than two
motion ticks makes that move a gap. For all other moves there is no such
report, and the history does not notice.

The history has a lock of its own, which is held for 128 times at most and
under which nothing else is locked. A lookup never waits for the machine:
when the machine is busy, it answers from what is known.

### Driver registers

`crate::driver_reg`: `Machine::read_driver_register` and
`write_driver_register` give a plugin one register of a stepper's TMC2209
or TMC5160. Both answer with the register's value, the microsteps where
the motor stands and its reference epoch, all from one moment, so that an
`MSCNT` can be set against a position.

**Reading** needs the machine configured, with nothing moving, nothing
queued and no recording running, with the motors enabled or not. A
register that the datasheet calls write-only, or does not list, is refused
(`reg::readable` of each chip). A read changes nothing. A TMC5160 must
first answer with its version, since a dead reply line reads as 0.

`MSCNT` and `MSCURACT` are read only once the chip reports standstill
(`DRV_STATUS.stst`), 2^20 of its clocks after the last STEP pulse, about
90 ms. With `interpolate` the chip spreads each pulse over the time to the
next one, so right after a motion the counter can still be up to a whole
microstep short. The call waits for that without the machine lock, for at
most 300 ms, and is refused if the flag does not come.

**Writing** follows a list of what is allowed. A register is on it only if
Kiseki never writes it and relies on no value in it, and if no value in it
changes the current scale, the chopper, the resolution, the enable or a
protection, turns the motor or burns a fuse. That leaves

| chip | registers |
|---|---|
| TMC5160 | the microstep table: `MSLUT0` to `MSLUT7`, `MSLUTSEL`, `MSLUTSTART` (0x60 to 0x69) |
| TMC2209 | none |

Every other write is refused, whoever asks. The registers that a setup
writes (`GCONF`, `IHOLD_IRUN`, `TPOWERDOWN`, `CHOPCONF`, `GLOBALSCALER`,
...) belong to the host: it compares them with what it wrote before it
changes a running driver, and a silent change would be either undone or
taken for a reset. `COOLCONF` scales the current, `PWMCONF` is the
StealthChop chopper, and `VACTUAL` turns a TMC2209's motor by itself.

A write also needs the motors released, because the device refuses these
registers on an enabled motor. The device takes the driver for not set up
after any write, and accepts it as set up only once CHOPCONF has been
written. The host writes the CHOPCONF of the driver's setup, with a TOFF
that `SET_TMC_FIELD` has set since, and then marks the driver as set up
again. It never writes back a value it has read, because a dead reply line
reads as 0, and 0 switches the bridges off. A driver that has lost its setup
must not be marked. Before the write the device must therefore hold the
driver configured, and the chip must have the CHOPCONF of its setup and a
clear `GSTAT.reset`, or the write is refused. After the write CHOPCONF is
read back, and the chip's version and `GSTAT.reset` are checked again. If anything fails after the write was sent, or an emergency stop
comes then, the machine faults and the drivers are set up afresh before a
motor is energised. An emergency stop waits for one of the requests at
most.

After such a fault, and after a table of which only some registers were
written, the microstep table may be damaged. The setup does not touch it,
so the machine comes up and enables the motors with the damaged table.
Only switching the motor supply off and on restores it; the fault's text
says so.

A table stays in the chip until the chip loses its supply. A driver setup
does not write it, so it neither restores a table that was lost nor
removes one. The chip counts along the table step by step and takes its
absolute start value from `MSLUTSTART` only when `MSCNT` passes zero, so
write a table while `MSCNT` is 0 (TMC5160 Rev. 1.17 pp. 47, 106).

**What a table can do.** It is the coil current itself, as a share of the
run or hold current, and Kiseki does not check its contents:

- It can heat the motor and the driver more than the configured current
  does. A sine wave has one coil low while the other is high. A flat table
  holds both at the peak at once, which is twice the copper loss, moving or
  standing. The peak of one coil stays at the configured current's (at most
  255 against the default wave's 248).
- A table whose differences do not fit its start values runs the coil value
  past the 9 bits of its register, and the current jumps to the other
  sign. The same happens for up to a turn of `MSCNT` when a stronger table,
  the default one included, is written over a weaker one.
- It outlives the plugin that wrote it, the session, a new driver setup and
  a restart of the daemon. Only the loss of the driver's supply brings the
  default wave back.

A plugin therefore needs a word of its own to write, `driver-write`; the
word to read, `driver-registers`, does not allow it
([config.md](config.md#plugins)). Other clients need no word.

### Homing

`crates/kiseki-machine/src/homing.rs`. Once per homing call
(`Machine::home`), from the config:

0. Hop: each axis of the call with a `homing { hop }` moves by it, Z
   first (it lifts the nozzle before any X/Y motion), then X, Y, at its homing speed and acceleration, before any axis of the call
   moves: a homed axis to its position + hop clamped to its limits, an
   unhomed one blind by the hop (its motors alone; it stays unhomed). A Z
   that homes to `min` has a hop by default (`kiseki_config::default_hop`).
   The default hop of an unhomed Z ends at most the hop above where the
   first one found it (`Inner::blind_hop`, `Inner::default_hop_from`), which
   holds until Z gets a reference; a written `hop` is moved whole every
   time (`HomingConfig::hop_set`). The start is kept over a recover and a
   release of the motors, as the motors' positions are, but not over a
   restart of the daemon. The hops are planned, and the first axis's homing
   checked, before the first hop moves, so a refusal still moves nothing.
   `Inner::check_before_hop` then asks what can be asked before the hop:
   that every endstop of the call can be read, the clocks of the devices of
   every approach, and an eddy probe's start reading
   ([eddy-probe.md](eddy-probe.md) "Approach bounds"). A failure there keeps
   the homed axes homed (an implausible reading unhomes Z). These are found
   out only after the hop, which unhomes every axis: an endstop that reads
   triggered at the far end or after the back-off; a clock that turns poor
   during the hop; a known Z that is below the approach floor after the hop
   too; an eddy trigger refused at arm; a refused move to `xy-position`. Z tilt's internal re-homing
   of Z (`home_axis`) does not hop.

Then per axis:

1. Z with `xy-position`: move there (needs X and Y homed) at the homing
   `xy-speed` (default: the slower X/Y homing speed) and the smaller X/Y
   homing acceleration, within the usual limits.
2. Read the endstop (`kiseki/input/levels`). A floating input (no pull
   anywhere) that reads triggered is refused before motion, except a stall
   endstop, whose line the driver drives. Pressed: back off 2 x retract (bounded by the limits when the
   axis was homed, otherwise blind); still pressed: error before any
   approach. Until a homing reads the switch open or the axis gets a
   reference, later homings of the unhomed axis back off no further than
   where that back-off was to end (`Inner::back_off_end`), so a switch
   that always reads triggered moves the axis once, not at every attempt.
3. Fast approach (at most the axis travel + 2 x retract, from where the
   axis stood before its hop: `Inner::hopped_away`), retract to
   `position -/+ retract` (absolute, limit-checked), slow approach (at
   most 2 x retract), retract again. With `second-approach #false` the
   fast approach's trigger is the reference. The whole plan is validated
   before any motion; only the approaches and the back-off of an unknown
   axis move outside the soft limits.

Each approach is one `trigger::run` with every motor of the axis in the
stop group (CoreXY: A and B for X or Y; Z: all Z motors) and the sensor on
any device (host relay with keepalive when it is another one). The
reference is the microstep each motor stands on at the trigger tick (from
the mirror). Motors that move only this axis are referenced individually,
coupled ones (CoreXY) by a shift along the axis. Clock-quality refusals
are retried 3 times, then refused on every homing and probing path.

Through the kinematics, homing asks `homing(axis)`. `PerAxis` (cartesian,
CoreXY) is the sequence above, scaled by each motor's `const_share`
(config load refuses a homing axis with a motor lacking one). `Motors`
(declared, not built) is refused before the first axis moves.

**Outcomes.** `NotTriggered` -> `Homing` error ("did not trigger within N
mm"); triggered after backing off -> `Homing` error ("stays triggered");
`Fault`, `StopUnconfirmed`, `StoppedAtDeadline` and any other
triggered-move error -> machine fault (one exception, eddy probe:
[eddy-probe.md](eddy-probe.md) "Approach bounds"). A `NotTriggered` where
some motor stopped short of its planned end (a device halted from
outside) is a fault, not "did not trigger" (`Inner::ended_early`; switch,
sensorless, eddy, guarded travel and probe-at-point descents alike). A
device that holds only the sensor (a relayed trigger) halted
mid-approach usually stops the motors through the motor device's
keepalive (a `KeepaliveLost` fault). For a halt late in the approach,
after a wait with no trigger the host asks the sensor device for its
group list just before the disarm: an arming that is gone
(`TriggeredReport::lost_arming`) or a sensor device that answers neither
the list nor its disarm (`TriggeredReport::unanswered`) also counts as
ended early, so the machine faults. Before every blocking request after
the wait the host sends a lifeline once the last ones are 250 ms old, so
no device waits past the 1 s minimum host-loss timeout
([triggered-stops.md](triggered-stops.md)). Remaining limit: a halt
between the group list and the disarm is not seen ("did not trigger",
machine Ready).

**Released motors are enabled by the homing** (user decision
2026-12-16). `Machine::home` and `home_moved` (so `G28`, `machine.home`
and `ks home`) called in Configured run `Machine::enable` first, settle
time and alignment included, then home. Only Configured is treated so:
Faulted and the other states are refused as before, and so is a job's
busy machine. An axis the kinematics cannot home along itself is
refused before the enable. An enable is not a move: if it fails the
call returns its error and the machine is as after a failed `enable`:
a refusal releases the motors again (Configured), while an abort, halt
or lost link during the enable faults the machine with the motors on,
as any halt does. The enable and the homing are one operation for
`Machine::abort`: an abort raised after the enable's last look at the
flag ends the call (Faulted) instead of being cleared by the homing's
start. Whatever can refuse the homing without asking a device is
checked before the enable, so such a refusal leaves released motors off
(Configured). A later refusal, before anything moved, leaves the machine
Ready with the motors on and every axis unhomed.

**A failed homing unhomes every axis** (user decision 2026-12-06). Once
anything of a `Machine::home` call moved, any failure leaves X, Y and Z
unhomed, also axes the call had just homed or did not name; the machine
stays Ready unless it faulted. A later axis refused after an earlier one
moved is a `Homing` error, never `Refused`. A refusal before anything
moved changes nothing; any other error before motion unhomes only the
axis being homed. `Machine::home_moved` says whether anything moved; the
G-code layer then clears the G92 offset, applied offset and z-hop of every
axis the failed `G28` unhomed. Z tilt's re-home of Z has its own rule
(only Z unhomed unless it faults), and so has a homing by tap, which leaves
the axes homed as they were ([eddy-probe.md](eddy-probe.md) "Tap"). Tests:
`crates/kiseki-machine/tests/integration/g28_unhome.rs`,
`crates/kiseki-gcode/tests/integration/gcode.rs` `failed_g28_*`.

**Before the first homing on hardware** verify polarity with `endstops`
and the direction with a short move: a wrong direction or a dead sensor
drives the axis into its far end for up to travel + 2 x retract.

**Z homing with an eddy probe** (`endstop eddy-probe=`, `probe.rs`;
approach, bounds and calibration in [eddy-probe.md](eddy-probe.md)):
refused without a working probe, a matching calibration, during a
calibration session, or with X/Y unhomed. The coil moves to `xy-position`
(a guarded travel, "Probe at a point"); a stationary reading decides
whether to lift first; one continuous triggered move reaches the range
entry, then triggered steps of at most 1 mm, each followed by a reading
that must show the bed approaching (else a fault); a stationary reading at
the stop **sets Z** (within -0.5/+0.25 mm of the trigger height).
Calibration uses `Machine::force_move` (any axis, relative, no limit
check, every moved axis unhomed, 5 mm/s default).

**Z homing through a load cell** (`endstop load-cell=`,
`load_cell_probe.rs`; [load-cell.md](load-cell.md) "Homing and probing"):
refused before anything moves when the load cell did not configure, with
X/Y unhomed, or when an approach cannot be planned. At `xy-position`
(after a rise to `position + retract` when Z is homed and lower), an
approach over the whole travel at the cell's `probe-speed`; each approach
tares at rest, arms the load-cell trigger and fits the contact from the
force samples, which becomes the reference (`set_reference` with the
contact's motor positions in place of the trigger's). With a second
approach (the default) a retract by `retract` and a second approach of
`2 x retract` with a fresh tare set the reference; then the retract. A
refused tare, arm or fit, a contact past the trigger, or no trigger is a
homing error (a refusal if nothing has moved); a device fault faults the
machine.

**Sensorless homing** (`endstop stall=`, `stall.rs`; [tmc2209.md](tmc2209.md)
"Sensorless homing"): DIAG must read inactive at standstill; the chopper
(SpreadCycle to StealthChop) and the homing `current=` are changed with
the motors kept enabled and restored after the retract and on every
failure, never raising a coil above the higher of run and homing current;
a failed change or restore sets `drivers_stale` (`recover` then
reconfigures). One approach; a driver error read after the trigger
faults; a stall within the acceleration distance backs off and retries
once; overshoot of two full steps or more is an error. Register traffic
happens only before arming and after the stop.

### Probe at a point

`probe.rs`: the one measurement Z tilt, the quad gantry level, the bed mesh and
`Machine::probe` (G-code `PROBE`; `probe_point` for `ks probe-at X Y` and
the API's `probe.at`) use; settings from the shared `probing` node
([config.md](config.md) "Probing").
`Machine::probe` alone keeps its result (`Status::last_probe`) until Z's
reference is lost or replaced. For an axis its caller leaves out, it sends
the nozzle to where it stands minus the probe's offset, and refuses a place
outside the workspace before anything moves. `Inner::probe_return` then
takes such an axis back to where it stood, by the same `probe_travel`
(guarded with the eddy probe), so that a repeated `PROBE` measures the same
point. A way back that fails is an error, and the result is not kept.
With `METHOD=tap` the four measure with `Inner::tap_bed` instead, which reads
the point with `measure_bed` and then touches it with the nozzle
([eddy-probe.md](eddy-probe.md) "Probing by tap").
`Inner::bed_probe` resolves the probe once per procedure and makes every
refusal that needs no motion: no Z homing, Z homing not toward min or
without `xy-position`, no probe as the Z endstop, an eddy probe not
working, not calibrated, in a calibration session, or a `scan-height`
outside the reading window. A switch probe is any switch endstop on Z,
offset by `probe-offset`. A load cell as the Z endstop probes like a
switch (`ProbeKind::LoadCell`): triggered descents from `lift`, each at the
cell's `probe-speed` and each height the fitted contact, offset 0 0; a
cell that did not configure is refused. The travel height is `probing {
lift }` for a switch or load cell, `scan-height` for the eddy probe.

`Inner::measure_bed(probe, op, nozzle, depth)` returns `PointProbe {
nozzle, probe, z, samples, spread, kind }`:

* **`z`**: the bed surface Z at the probe X/Y in the frame of the last Z
  homing, compensation off: 0 = the bed where Z homing measured it, + =
  the bed higher there. Switch: logical Z at the trigger - Z homing
  `position`; load cell: logical Z at the fitted contact - Z homing
  `position`; eddy: toolhead Z during the readings - mean calibrated
  height.
* **Common steps**: X, Y, Z homed; Z to the travel height first, then X/Y
  (the probe never travels low); abort points between stages; a spread
  over `sample-tolerance` is refused. A non-fault failure is
  `MachineError::Probe("probing at X.. Y.. (...): <why>")` after a
  best-effort move back up to the travel height. A device fault, an
  unconfirmed stop or a lost link faults the machine. On the eddy path a
  device or link error while reading is a refusal (nothing moves during a
  reading).
* **Switch**: the probe must read open; then `samples` descents at
  `probe-speed`, each a homing-style triggered move (stop group over every
  Z motor, relayed when the probe is on another device). The height is
  logical Z at the trigger tick from the mirror; nothing is re-referenced.
  Between samples Z lifts by `sample-retract`, after the last to `lift`.
  No trigger down to `position - depth - 0.5` mm is an error (`depth`: Z
  tilt's `max-correction`, the mesh's `max-range`; `probe-at` the mesh's,
  else Z tilt's, else 1 mm).
* **Eddy**: at `scan-height`, `settle-ms`, then `samples` stationary
  readings of `dwell-ms`. A reading with errors, far, outside the
  calibrated range or stale is refused; one outside the range says how far
  the bed at least lies from the homing point and "level it by hand first"
  (`probe::OUT_OF_WINDOW`).
* **Reading window** (every eddy measurement,
  `kiseki_config::probing::eddy_window_problem`): `scan-height - D >= 0.5`
  mm and `scan-height + D <= calibrate { height }`, with each procedure's
  own depth `D`: the mesh `max-range`, Z tilt's `D` (`zt_depth`),
  `probe.at` the mesh's `max-range`, else Z tilt's `max-correction`, else
  1 mm. Checked at load and before any motion. A bed up to `D` from its
  height at the homing point then reads inside the calibration, and X/Y
  travel at `scan-height` keeps at least 0.5 mm over it.
* **Eddy travel guard** (`guard.rs`): unless `guard-height "off"`, the Z descent to `scan-height` and the X/Y
  travel are each one triggered move (`Inner::guarded_travel`: the same
  move as `move_toolhead`, queued whole on every motor that moves) armed
  with the device's eddy trigger at the guard height: the larger of
  `guard-height` (default `min(1.0, (scan-height - D) / 2)`) and what
  `guard-slope` (default 2.5 %) needs for that move at its speed (X/Y:
  `s (|offset| + v x t) + 0.1`; descent: `s |offset| + v_z x t + 0.1`; `t`
  is `GuardSpeeds::stop_s`, 11 ms and one conversion for each of
  `trigger-samples` after the first). Eddy Z homing's move to `xy-position` is guarded the same way;
  with Z not homed the guard lifts Z blind at most once until Z homes
  (`Inner::guard_blind_lift`). This lift and the default hop do not share
  their limit: the guard lifts because the coil reads the bed close, and
  must still be able to after a hop. Until Z homes, these two together
  raise an unhomed Z by at most one of each. Not counted: the lift of a coil
  that reads too close when Z's own homing starts, and the one before a
  second try of a trigger already met at arm. A guard height above `scan-height - D -
  0.25` is refused before motion. A guard stop keeps the machine Ready:
  the read-back is the position, Z lifts by `scan-height - g + 1` mm
  (`GUARD_LIFT_MARGIN`), and if the planned speed where the motors stopped
  exceeds `KEEP_HOMED_SPEED` (50 mm/s) the axes those motors drive are
  unhomed (steps may be lost; Z stays homed). Coverage: the coil sees the
  bed `offset` away from the nozzle, so a bed of slope `s` can be `s
  |offset|` closer under the nozzle; a move is covered for slopes up to
  `(g - 0.1 - v_z x t) / (|offset| + v x t)`. The refusal contains
  `guard::GUARD_STOPPED`; `Machine::guard_stop` keeps the details. An
  erroring or stale stream, a lost keepalive, an unconfirmed stop or an
  abort faults the machine.

### Z tilt

`crates/kiseki-machine/src/ztilt.rs`; config [config.md](config.md) "Z
tilt". `Machine::z_tilt_adjust(progress)` (`Z_TILT_ADJUST`). Refused while
motion is queued (G-code flushes first); `Machine::abort` takes the fault
path.

**Geometry.** Motor `i` at pivot `P_i`; + motor travel = + Z = the gap
between nozzle and bed grows at `P_i`. A point measured at `h`
(`PointProbe::z`) means the bed there is `h` closer to the nozzle than at
the homing point. Fit `h(x, y) = a + b x + c y` by least squares over the
probe X/Y; motor `i` moves by `d_i = h(P_i) - mean_j h(P_j)` (the least
motion; with more than three motors the bed stays planar). For a planar
rigid bed one round converges to a microstep; real beds need a few.

Two motors (a gantry lifted at its two ends) carry a line, not a plane:
they change only the slope along the line between their pivots (`u`, the
unit direction from the first to the second; `n` across it). The bed's
own slope across that line stays, and must not leak into the fit: with
`s = u . p` and `t = n . p`, a line fit of `h` on `s` alone picks up the
slope across times `cov(s, t) / var(s)`. So the probe points
(`two_pivot_points`, the same rule at load and at run time) are either
on one line along `u` (their spread in `t` at most 1 % of that in `s`),
where `fit_bed` fits `h = a + b s` and the error is at most 1 % of the
slope across; or they span a plane (three or more, at least 20 mm in
`t`, squared correlation of `s` and `t` at most 0.75, where the slope
along `u` is at most twice as noisy as a line fit's), where `fit_bed`
fits the plane and keeps only its slope along `u`, through its height
over the pivots' centre. Other points are refused at load. Either way
`fit_bed` returns the plane form with no slope across the line, the
corrections are `+d` and `-d`, and everything else in this section (caps,
divergence, undo, coarse steps, re-homing) works on that plane unchanged;
`home_shift` with two pivots is the line through their moves. With a
plane fit the spread the run judges (tolerance, divergence) is that of
the heights less the fitted slope across (`cross_slope`), which no
correction changes; a bed whose slope across the line is all there is
needs no round.

The load-time bounds (`kiseki_config::ztilt`) hold the gradient of a
correction along the pivot line, and the racking slope is `max-skew` over
the pivots' distance. The correction move's bound
(`ZTiltConfig::correction_height`) also holds the slope across the line,
which is there at the start of the move and at its end: up to
`cross_slope_pct` (`probing { guard-slope }`, the slope the eddy path
already assumes for the bed) times the parked nozzle's distance from the
homing point across the line. With the eddy probe and points that span a
plane, a pass that measures a steeper slope across stops the run before
the next correction move (undone if any moved: the undo returns the bed
to where it started, within the bound). With points on one line the
slope across is not measured: the bound then rests on that assumption,
and a steeper bed narrows the clearance by the excess slope times the
distance (`docs/config.md` "The correction move"). The coarse steps'
park height over the pivots' centre adds the same allowance times the
centre's distance from the points' line. A bed mesh covers what stays.

**Moving one motor without losing position.** All Z motors of a round move
together in one ordinary move (`Inner::execute` with per-motor targets and
one profile over the largest `|d_i|`): segments, mirror and checks are
those of every move. Then each motor's moved microsteps are folded into its
`offset_mm`, so logical Z is unchanged, the kinematics see equal Z motors,
and later moves (and homing, which references each Z motor at its own
trigger microstep) keep the differences. Not persistent: the next homing
knows nothing of past corrections; run `Z_TILT_ADJUST` after each `G28`.

**Procedure.** Pass 0 probes every point; done when the spread is at most
`tolerance`; else the corrections are checked against the caps and applied;
probe again; at most `max-iterations` rounds.

* **Divergence**: with `best` the smallest spread of earlier passes and
  `s` this one's, diverging when `s > 1.5 best` and `s - best >
  max(tolerance, 2 sample-tolerance)`. A pass's spread is within
  `sample-tolerance` of the true one, so two passes can differ by
  `2 sample-tolerance` from noise; correct geometry never makes the true
  spread grow while a swapped pivot about doubles it. Diverging: every
  correction of the run is undone (whole microsteps back, Z stays homed)
  and the error names mis-declared pivots; a failed undo says so and
  unhomes Z. Not converging within `max-iterations`: "could not reach the
  tolerance", naming the pivots when the spread did not shrink. A probe
  error after a correction undoes the run like a divergence.
* **Racking** (`max-skew`): `Inner::zt_skew` accumulates each Z motor's
  corrections since the motors were last released (M84, `disable`,
  shutdown); a round that would take max - min past `max-skew` is refused
  before moving. When a correction or undo stops part way, or a release
  fails part way, or `enable` finds a motor already on, the count is
  unknown and every run is refused until the motors are released. The
  exception is an `enable` in Ready that finds every motor on, at the
  host's position and with no driver reset: it keeps the count, unless an
  abort ends it part way.
* **After success** with any correction **Z is homed again** (the bed moved
  under the homing point); with nothing to correct nothing moves. A failed
  re-home leaves Z unhomed and lists the corrections that stay applied.
  Any failure after a correction leaves Z unhomed with that list; before
  any correction Z stays homed.

#### Coarse steps

A bed needing more than `max-correction` at a screw, within
`max-total-correction` and `max-skew`, is levelled in steps (`z-tilt {
coarse #false }` turns this off). The run keeps `total` (every correction:
the caps) and `phase` (corrections since Z was last homed: undo and
re-homing). Per pass, after the fit:

1. *Caps first* (`Inner::zt_caps`), with the whole need `c`: `|total_i +
   c_i| <= max-total-correction` and racking within `max-skew`. Before
   anything moved, a refusal gives the turn by hand at each screw. After a
   coarse step, a cap reached undoes the steps (parked) with Z homed.
   Without coarse steps the per-round checks apply (`zt_round_caps`).
2. *Need over `max-correction`*: a coarse step `alpha c`, `alpha =
   max-correction / max|c|`, up to `ceil(max-total-correction /
   max-correction) + 1` steps (then undone, "not a plane?").
3. *Parking* (`Inner::zt_park`) for a step and its undo: Z up first to
   `max(travel height, b(G) + rise + LIFT_MARGIN)`, then the nozzle over
   the pivots' centre `G`, where the motors move together.
4. *Prediction check* after the next pass: the measured change at every
   point against `-home_shift(pivots, moved, point)`; a residual over
   `0.25 max|moved| + 2 sample-tolerance` undoes the phase with the pivot
   message.
5. *Hand-over* once the need fits one round: re-home Z (eddy: reference
   shifted by `home_shift` first), clear `phase`, round 0 again. `total`
   carries over; `max-iterations` counts normal rounds only.

With the eddy probe, from the first coarse step to the hand-over, travel
runs at most `KEEP_HOMED_SPEED`, so a guard stop keeps X/Y homed and the
undo can park. Tests: `crates/kiseki-machine/tests/integration/ztilt_coarse.rs`,
`crates/kiseki-config/tests/ztilt_coarse.rs`.

#### With the eddy probe

Same code (rounds, fit, caps, divergence, undo, racking), fed by
stationary readings at `scan-height`. The differences:

* *Depth*: `Inner::zt_depth`, `D = ZTiltConfig::probe_depth(home coil X/Y,
  offset)`: how far a probe point's bed can lie from the homing point's
  for a first-round tilt within `max-correction` at every screw. The
  reading window is checked with it before anything moves.
* *A bed beyond the window* reads out of range and is refused at that
  point; after a correction the run is undone with the pivot hint.
* *Re-homing after corrections*: Z stays homed; its reference is first
  shifted by the bed shift the corrections caused under the coil's homing
  point (`ztilt::home_shift`: the plane through the pivots' applied
  totals, evaluated with barycentric weights at the homing point), then
  the ordinary eddy Z homing runs with Z homed, whose approach floor
  (`home-trigger-height - 1.5 mm` of the shifted Z, at least 0.3 mm)
  bounds every motion toward the bed. The coil therefore comes no closer
  than that floor less the error of the predicted shift (on hardware: the
  bed's departure from a rigid plane on the pivots, and pivot coordinate
  error times the corrections). A bed off the prediction by more than the
  floor stops there and faults.
* An outside halt during a reading discards nothing (nothing is queued)
  and the run goes on.

Tests: `crates/kiseki-machine/tests/integration/ztilt.rs`, `ztilt_eddy.rs`,
`crates/kiseki-gcode/tests/integration/mesh.rs`.

### Quad gantry level

`crates/kiseki-machine/src/gantry_level.rs`; config
[config.md](config.md) "Quad gantry level".
`Machine::quad_gantry_level(params, progress)` (`QUAD_GANTRY_LEVEL`). It
needs X, Y and Z homed, is refused while motion is queued, and
`Machine::abort` takes the fault path, all as for Z tilt. From Z tilt it
uses only `Inner::apply_corrections`, which moves Z motors by separate
amounts. The four Z motors run split for a correction when they are one
motor group.

**Model.** The gantry hangs from four motors. Each side rail is a line
between its front and back corner, and the X beam is a line between the
rails. A height between the corners is therefore bilinear,
`a + b x + c y + d x y`, and the gantry can twist as well as tilt. A bed is
described by its height at the four corners, `H_i`. A point `p` has a
weight `w_i(p)` for each corner (`Gantry::weights`), and the bed there is
`sum w_i(p) H_i`. The four readings, at the probe's positions, give the
four `H_i` exactly (`Gantry::solver`).

**Sign.** `+d` on a corner's motor raises that corner, so the gap between
nozzle and bed grows by `w_i(p) d` at `p`. A larger `PointProbe::z` is a
bed closer to the nozzle. A gap that grew reads as a lower bed, so
corrections `d_i` turn `H_i` into `H_i - d_i`. The correction is `d_i =
H_i - mean(H)`: every corner then reads the mean, and the four sum to
zero.

**Rounds.** A pass probes the four points. When the heights agree within
`tolerance`, Z is homed again and the run is done. Otherwise the four
corrections are made together. When one is over `max-correction`, all four
are scaled by the same factor. A first pass that needs more than `retries`
times `max-correction` at a corner is refused before anything moves, and Z
stays homed. When `retries` corrections did not reach the tolerance, the
run ends with an error that lists what is left at each corner. The
corrections stay applied and Z is unhomed.

**Prediction check.** Each reading after a correction is compared, as soon
as it is taken, with the height the corrections predict there. The limit
is a quarter of the largest move of that correction plus twice
`sample-tolerance`. A reading beyond it, or a bed that is not found where
it should be, undoes every correction of the run. The pass goes on first,
because the heights of travel hold for any wiring, and four readings tell
more than one. It ends at once after a guard stop, or when a bed reads
higher than any wiring explains (`h + R s` below, plus the limit).
`Level::suspects` then tries every single fault: two motors exchanged, one
that turns the wrong way and one that does not turn. The message names the
fault when only one fits the readings, lists them when several do, and
otherwise says that the readings do not tell. A measurement that failed
for another reason, such as a probe that is stuck, undoes the corrections
too, and blames no motor.

The undo is exact, in whole microsteps, so the Z reference holds again.
When the undo fails or stops part way, Z is unhomed, the message says so,
and after a partial undo the next run is refused until the motors have
been released.

**Heights and clearance.** Which motor really is at which corner, and
which way it turns, is known only from the readings. The heights of
travel must hold for any answer. If no motor moved more than `s`, the bed
at `p` rose by at most `R s`, where `R` is the largest `sum |w_i|` over
everywhere the nozzle and the probe go: 1 inside the gantry, a little more
beyond it (`Gantry::reach`). Let `T` be the trigger height above the bed
(the Z homing `position`, at least 0). "The bed at `p`" below is the
higher of the bed under the nozzle and under the probe.

* *First pass.* Travel is at `travel-height`, which is at least `T +
  max-depth + 1 mm`. The bed is not known yet. It clears any bed that is
  no further above the homing point's than `max-depth` allows it to be
  below. A descent ends at most `max-depth` below the trigger position. A
  bed that reads more than `max-depth` above the expected one ends the run.
* *Descents of a switch probe.* A descent goes on until the probe triggers,
  and the bed under the nozzle can be higher than under the probe. With
  every corner within `max-depth` of the expected bed, both ways, the
  difference is at most `2 max-depth (|ox| / width + |oy| / depth)` for
  the probe's offset `ox`, `oy` and the gantry's size. `T` has to be 0.1 mm
  more than that (`covered_depth`), so the nozzle keeps 0.1 mm. This is
  checked when the config loads, and again when a run starts. Later
  descents use the measured corners: a correction is made smaller until
  the nozzle keeps 0.05 mm at every point, whichever motor is where
  (`Level::descents_clear`). A gantry with a corner further out than
  `max-depth` is outside this bound until the first pass has read that
  corner. If it is tilted and not twisted, the nozzle came as near to the
  bed when Z was homed.
* *Correction.* Let the last pass have measured the bed at `h`. Z first
  goes up to at least `h + R s + T + 1 mm`, and only then do the motors
  move. The bed goes in a straight line from `h` to at most `h + R s`.
* *Later passes.* Travel is at the predicted bed plus a gap of `lift`, or
  `T + 2 R s + 1 mm` when that is more. The prediction is at least `h - R
  s` and the bed at most `h + R s`, so at least `T + 1 mm` remains. Along
  a slanted line a twisted bed rises above the straight line between the
  ends by at most a quarter of `d dx dy`, and both ends are raised by that.
  A descent ends 0.5 mm below the lowest reading the check accepts.
* *Undo.* The bed goes in a straight line from where it is to where the
  first pass measured it. Z first goes above both, using `h + R s` for
  where it is, plus `T + 1 mm`.
* *Homing Z again.* The reference is shifted by the corrections' effect at
  the homing point, `sum w_i d_i`, and the ordinary homing follows on a
  level gantry.

A pass starts at the point where the last one ended, so after a correction
the toolhead goes straight down over the point it stands on.

The bounds hold for motors that are swapped, and for a motor that takes
its corrections the wrong way. A bed that is not flat between the points
has the 1 mm margin.

They do not hold for a motor that turns the wrong way in every move. That
is checked once, by hand, before the first homing ("One motor by itself"
below).

**With the eddy probe.** `T` is 0, because the coil touches nothing.
Undo and correction are as above. The passes differ:

* *First pass* (`Inner::gantry_level_search`). At each point the coil
  first reads from `travel-height`. When it sees no bed there, Z goes down
  in one triggered move (`Inner::guarded_search`) that ends when the coil
  reads the range entry height, the one at which the far move of eddy Z
  homing ends (`range_entry`, 4 mm with the default calibration). The move
  goes no lower than the Z where a bed `max-depth` below the expected one
  comes into range, and never below the floor of a homed eddy approach
  (`EddyAround::floor`: `home-trigger-height` less 1.5 mm, at least
  0.3 mm). With the defaults that is Z 0.5, so a bed is found down to
  4.5 mm low. A coil that sees nothing stops at the floor too, above the
  expected bed. A bed that reads more than `max-depth` above the expected
  one ends the run.
* *Later passes* (`Inner::gantry_level_read`). Z follows the predicted bed
  and nothing descends to search. The coil goes at the gap over its own
  bed, `scan-height` or `2 R s + 1 mm`. The nozzle keeps `2 R s + 1 mm`
  over the bed under it, and Z is higher than the coil needs only where
  that asks for it (`Level::over`). A correction that would leave a point
  out of range for this reason is made smaller (`Level::readable`). At the
  first point of a pass, where the toolhead already stands, Z moves
  straight to that height.
* *Out of range.* A bed that does not read at the predicted height is
  further off than the prediction check allows. It is treated as a
  mismatch and undone. A search would only confirm that, and would bring
  the nozzle nearer to a gantry that does not do as it is told.
* *The end of a run.* Readings from the first pass, or from more than
  0.1 mm above `scan-height`, drive corrections but never end the run.
  When they agree within the tolerance, the pass is repeated from
  `scan-height` with nothing moved. A repeat that differs from them by
  more than the check allows is an error.
* *Prediction check.* The limit is 0.1 mm wider, because the two readings
  compared may come from different heights.
* *Homing Z again.* The coil goes to `xy-position`, so the reference is
  shifted by the corrections' effect there. The approach floor of a homed
  Z then holds.

The travel guard watches every travel across and every move down, also
where Z changes along the way, except the motors' own corrections. In the
first pass (`EddyAround::first_guard`) its height covers a bed that rises
over the gantry, on each axis, by twice `retries` times `max-correction`
or twice `travel-height`, whichever is more, between the coil and the
nozzle and over the stop path, with one conversion more for each trigger
sample after the first. A steeper gantry is not covered: with the defaults
that is more than 20 mm across. The search ends far enough above the bed
for the same slope, so the nozzle clears a bed that is higher under it
than under the coil. In a later pass the guard height is that of
`probing`, or more when the predicted bed is nearer to the nozzle than to
the coil, and it stays 0.25 mm below any bed the check accepts. A guard
stop lifts Z and unhomes axes as in every guarded travel. After a
correction the run undoes its corrections. With `guard-height "off"` the
travels are plain moves, and the clearances above still hold. The first
pass still stops on the coil.

**One motor by itself.** `Machine::force_move_stepper` (`FORCE_MOVE
STEPPER= DISTANCE=`) moves one motor of any axis through
`Inner::apply_corrections`, in whole microsteps. The motor group is split
and joined as for a correction. A Z motor's move is added to
`Inner::zt_skew`, the count that Z tilt holds against `max-skew`, so there
and back again counts as nothing. When a Z motor stops part way the count
is unknown, and levelling is refused until the motors have been released.
A stepper that drives no axis or more than one is refused. The axis is
unhomed.

`Machine::stepper_buzz` (`STEPPER_BUZZ STEPPER=`) goes through the same
path, 1 mm there and back at 2 mm/s and 750 ms of rest, five times. It
takes a motor of no axis or of several too. It enables the machine first
when the motors are off. The way back is the same number of microsteps, so
the axes keep their homing and `zt_skew` its value. An abort is served in a
move and, every 20 ms, in a rest. Both fault the machine.

The simulator moves the four corners independently (`SimGantry`), with
start heights (`SimOptions::gantry_corners`) and a motor that takes
corrections the wrong way (`SimPrinter::reverse_gantry_corrections`).

Tests: `crates/kiseki-machine/tests/integration/gantry_level.rs`,
`crates/kiseki-machine/tests/integration/stepper_move.rs`,
`crates/kiseki-config/tests/gantry_level.rs`,
`crates/kiseki-gcode/tests/integration/mesh.rs`.

### Bed mesh

`crates/kiseki-machine/src/mesh.rs`; config [config.md](config.md) "Bed
mesh" and "Probing". `Machine::bed_mesh_calibrate(progress)`
(`BED_MESH_CALIBRATE`, `G29`), `bed_mesh_calibrate_area` ("Region of a
run"), `bed_mesh_calibrate_with` (the measuring method), `bed_mesh_clear` (`BED_MESH_CLEAR`), `bed_mesh` (API `mesh.get`,
`ks mesh`).

**Frames.** *Logical* coordinates are what G-code asks for and M114 and
status report. *Motor* coordinates are those of the rest of the machine
layer (kinematics, planner, mirror, the queue's tail). With a mesh in
force `motor = (x, y, z + M(x, y) F(z), e)`, `M` the mesh at the nozzle's
X/Y, `F` the fade (1 up to `fade-start`, 0 from `fade-end`, linear
between). The inverse is closed-form per fade region and unique because the
fade span is at least twice `max-range` (`dz_motor/dz >= 1/2`).

**Measuring.** X, Y, Z homed; refused while motion is queued; grid points
in bed coordinates, rows along X, serpentine. Each point is one "Probe at
a point" measurement with the nozzle at `point - offset`, depth
`max-range`. A value farther than `max-range` from the reference stops the
run; after the last point the range must be at most `max-range`. Any
failure applies nothing (the previous mesh stays). The result carries min,
max, range, mean and RMS from the least-squares plane.

**Scanning.** With the eddy probe a run may read each row in one guarded
move instead (`METHOD=scan`, `bed-mesh { method }`;
[eddy-probe.md](eddy-probe.md) "Bed mesh by scanning"). Everything else in
this section is the same for both methods and shared in the code. The run
measures in steps of one row, so `MeshEvent::Point` comes for each of a
row's points when the row is done.

**The mesh's zero.** The grid is shifted so the mesh is exactly 0 at the
nozzle's Z homing X/Y (eddy: `xy-position - offset`), or at the point the
nozzle touched when Z was homed by tap or through a load cell. Homing makes Z right
for the nozzle there, so a first layer at Z0.2 is 0.2 above the bed at the
homing point with or without the mesh. No mean or plane removal. When the
reference is not a grid point (always for the eddy probe; for the switch
probe outside the grid) the run takes one extra reading there
(`MeshEvent::Reference`) and shifts by that direct value, so grid points
are physically right. If the eddy `calibration-xy` differs from the homing
point, the first layer is off by the bed's height difference between them
at calibration time. Trident order: G28, Z_TILT_ADJUST (re-homes Z),
BED_MESH_CALIBRATE.

#### Region of a run

`bed_mesh_calibrate_area(area, progress)`, `mesh_region(cfg, area)`. The
area is clamped to the configured region; per axis the grid takes
`ceil(width / h)` cells of the configured spacing `h` (at least one, at
most the configured number), centred on the area and shifted back inside
the region. The spacing is never finer than configured. No new checks are
needed: every grid point lies inside the configured rectangle, which the
config check found reachable. Bilinear with clamped edges never leaves the
range of its own grid values, so `max-range` and `below-min` bound every
compensation, inside or outside the grid. The stored mesh carries its own
corners and counts.

G-code (`kiseki-gcode` `MeshRequest`): `BED_MESH_CALIBRATE MESH_MIN=x,y
MESH_MAX=x,y` measures that rectangle; `ADAPTIVE=1 [ADAPTIVE_MARGIN=mm]`
(0 to 100) the running job's print area grown on every side by the margin,
or without one by 10 % of its size along that axis;
`ADAPTIVE=0`, no parameters and `G29` the whole region.
`METHOD=scan|static|tap` goes with any of them; without it, and for `G29`, the
config's `method` applies. `ADAPTIVE=1` with
no print area known (outside a job, a stream or macro job, a file without
an extruding move) falls back to the whole region with a line saying why.

**Print extents** (`crates/kiseki-gcode/src/extents.rs`): `Job::open` and
`from_text` read the file once ahead and keep the bounding box of its
extruding moves (G0/G1 with X or Y and net-positive E; arcs chord by
chord), plus the live G-code offset. The scan follows the file's own
G90/G91, M82/M83, G92 and G28 (its own copy of those rules, pinned by
tests); a `G92 X/Y` on an unknown position makes the area unknown and the
whole region is measured. Travel, retractions, E-only moves and lines
inside called macros do not count; purge lines, skirts and brims do.

#### Interpolation and motion

**Bilinear** inside each cell, clamped outside the region: it never
overshoots the measured values (so `max-range` bounds the compensation),
along a line inside a cell it is a quadratic with constant second
derivative `2 k u_x u_y` (an exact subdivision bound), and its kinks at
cell edges are corners. The junction speed also keeps the Z velocity step
within `sqrt(8 a_z δ)` (`Cornering::axis_jump`, [motion.md](motion.md)
"Cornering model").

**Applying it in motion.** `Machine::queue_move` builds the logical target
(limits and homing checks unchanged), then `Inner::compensated_specs`
breaks the line at every grid line it crosses and at the fade heights, and
splits each stretch into `k = ceil(L sqrt(c2 / (8 tolerance)))` pieces,
`c2 >= |M''| + 2 |M'| |F'|` the bound of the compensation's second
derivative along the stretch (`BedMesh::split`). **Bound**: every point of
the motor path is within `tolerance` of `z + M(x, y) F(z)` (plus merged
breaks closer than 0.01 mm). Each piece is an ordinary `MoveSpec`, so every
per-axis, extruder, step-rate and segment-rate limit sees the true motion.
Homing, probing, Z tilt and mesh measuring move in the motor frame without
compensation. A mesh is set or cleared only at rest.

**Limits.** X/Y/Z limits apply to the logical target. Motor Z may go below
`position-min` by up to `below-min` (default `max-range`): a bed lower than
at the homing point needs the nozzle lower there. A mesh whose lowest point
would need more is refused when applied; `below-min 0` where the motors
must never pass the homing trigger. A piece above `position-max` refuses
the move (a guard; the config checks make it impossible).

**Applying and clearing keep the motion continuous.** Applying does not
change the logical position: after the last point Z moves by `M F` (at most
`max-range`) at that X/Y. Clearing keeps the motors where they are (moving
could lower the nozzle onto a high spot): the logical Z becomes the motor
Z, and `BED_MESH_CLEAR` prints old and new. A clear is refused while motion
is queued and when the new logical Z is outside the limits.
`Machine::mesh_readout()` (`diagnostics.mesh` in the state document, `ks
status --verbose`) gives logical Z, motor Z, mesh value and fade where the
toolhead stands. Telemetry reports the motor-frame toolhead.

**Lifetime.** In memory for the session. Discarded whenever Z is homed
(the mesh is relative to the Z reference it was measured against). Held
but not applied while any axis is unhomed. Not saved.

Tests: `crates/kiseki-machine/tests/integration/{mesh,bed_scan}.rs`,
`crates/kiseki-gcode/tests/integration/mesh.rs`.

### Motor groups

`kiseki-machine` `motor_groups`; config in `docs/config.md` "Motor
groups", requests in `docs/protocol.md` "Motor groups". The rule behind
what follows: a machine in `Ready` has every group in use joined, except
inside a Z tilt correction. A config group is **in use** when its
device's `kiseki/motor-group/get` reports a group with exactly its
members; a device reporting none (an image built without
`motor-groups`, as one flashed before its config had the group, or
before its step output carried groups) runs the role's motors as
independent motors and gets no `set` request. Every step output
carries groups (precise-ring, precise-dma, precise-pio, burst). A device that reports groups the config does
not match: the config's group runs ungrouped, with a bring-up warning.

* **Bring-up:** after every device's latched fault is cleared, one pass
  reads `get` and splits every joined group of every device (refused:
  bring-up fails with the device's answer); then the positions are read
  per motor. The step-rate check uses the all-joined limit on a device
  with a group in use.
* **Step limit:** `Inner::step_limit(device)` is the limit in force (the
  last motor-group reply's, which bring-up's `get` sets); every planner
  reader of the limit goes through it.
* **Join:** at `enable` after the half-step alignment and at `recover`
  back to `Ready`, every group in use is joined with the config's
  inversion mask (relative to the leader). The host fixes each follower's
  `K` from the positions it holds (`floor(m) - floor(l)`, inverted
  `floor(m) + floor(l)`), then reads every member's device position and
  requires it to equal the derived one, after every join (also one the
  host believed in force). A lost reply is followed by `get`. A `Busy`
  refusal (a member's last steps still leaving the device's step output)
  is asked again, at most four requests 5 ms apart
  (`motor_groups::JOIN_BUSY_TRIES`, `JOIN_BUSY_WAIT`; Z tilt's join too).
  Refused, unanswered or a member elsewhere: `enable` releases the motors and
  stays `Configured`; `recover` faults again. `disable` leaves the
  grouping. `enable` in `Ready` first waits for queued motion (a flush
  point, as `disable`).
* **The host's belief is re-read, never assumed.** The grouping (joined
  or split, each follower's `K`) is read from the device at bring-up
  (then split), at `recover` (`get` after every motor's position is
  read: a joined group's `K` is computed afresh from them, a split group
  has no followers, so a reset device is handled as without groups) and
  at `enable` (`get` before the alignment), and after every switch whose
  reply was lost. Nothing of an earlier belief (a lost reply, a device
  reset) survives to `Ready`.
* **Streams:** while joined only the leader streams. The three stream
  paths leave followers out: `Inner::execute` (a follower asked to move
  without its leader is refused; a follower's own target is not streamed,
  it ends at its leader's motion plus `K`, under a microstep from it for
  every target the machine builds), the print queue's run (`start_run`),
  and every triggered move (`run_triggered_now`: the stop group names the
  leader; each follower's report entry is derived from the leader's).
  After each, the followers' positions are derived from the leader's,
  bit for bit as the device derives them. Every start checks the device
  positions against the host's before streaming: a direct move every
  moving motor and every follower of a moving leader (`prepare`), a
  triggered move every follower, a queue run every motor.
* **Z tilt:** each correction move splits the Z group first (its split
  limit then caps the move through `limits`), and joins after folding the
  corrections into each motor's `offset_mm`. Split refused, or its reply
  lost and `get` reads joined: the round fails before any motion, the
  group stays joined, the machine stays `Ready`; `get` unanswered or a
  `Faulted` refusal: the fault path. Join refused, or its reply lost and
  `get` reads split or fails: the machine faults, the message names the
  correction applied, Z is not homed; `recover` joins.
* **Stops and faults:** a halt, a fault or a triggered stop leaves the
  grouping as it is: a group joined when it came stays joined, and
  `recover` re-reads every member's (derived) position. A fault in the
  middle of a split correction leaves the group split (Z tilt's skew
  unknown, as without groups); `recover` back to `Ready` joins it with a
  new `K` from the positions it just read. After a fault the host's
  positions are not the stop's until `recover` re-reads them.
* **Host loss, device reset, restart:** the device keeps a joined group
  through a host loss (and releases its drivers at its host-loss
  timeout); the next bring-up finds it joined and splits it, after
  clearing the fault the host loss latched, so nothing of the old
  session's grouping or inversion mask is adopted (a changed
  `invert-direction` takes effect at the next `enable`). A reset device
  boots split, at position 0: bring-up sends no `set`. A locked-out device
  fails bring-up (`LockedOut`) before the split.
* **Tests:** `kiseki-machine` integration `motor_groups` drives the
  failure paths through the simulator's request hook
  (`kiseki_sim::SimHandle::hook_requests`: a request lost, its reply lost,
  or answered with a refusal of the test's choosing; off by default) and
  its fault injector (`SimHandle::fault_injector`), on precise-ring and
  on burst (the Trident's H7 main board; the SV08's F103 main board with
  four Z on a quad gantry, one inverted, from `configs/sim/sovol-sv08-burst-groups.kdl`).
  The host side is the same on both outputs: only the device's limit
  table differs.

## Print-time queue

Code: `crates/kiseki-machine/src/queue.rs`, `lookahead.rs`,
`trajectory.rs`. Overview (threads, window, horizon, runs, flush points,
print-time actions): [dev/09-host.md](dev/09-host.md) "The print-time
queue"; planning: [motion.md](motion.md) "Continuous motion and
lookahead". Values: pending 64 items or 250 ms (`PENDING_AHEAD`); window
1024 moves or 2 s (`MAX_PLANNED_AHEAD`; items pulled in one pass count at
their shortest duration until replanned; at least two moves are taken);
horizon 250 ms; `gather` 20 ms; lead 100 ms or more ("Moves").

* **Run start**: when the window holds a horizon of motion before its last
  move, is full, a flush asks, or the input has been quiet for `gather`.
  The last move does not count: a commit that reaches it commits it with
  the run's stop.
* **No-underrun invariant**: the window ends at rest and appending only
  raises the backward limits, so every committed prefix stays feasible;
  the run's last move is committed only with its stop (end flag). The
  motion thread sends as soon as credit returns, wakes every 1 ms or
  sooner, and takes the run's clock samples **asynchronously**, so no
  round trip to one device delays feeding another. A segment lost on the
  link goes out again ([protocol.md](protocol.md) "Lost segments").
* **Faults**: every fault bumps the queue's fault generation and drops
  pending items under the machine lock; queue calls read the generation
  with their Ready check, so nothing checked before a fault is queued
  after it. A panic on the motion thread, a rejected segment, a position
  mismatch and a commit-time cold-extrusion refusal fault. A **refusal**
  (limits, not homed, cold extrusion) queues nothing and earlier motion
  runs to rest; the G-code runner waits for that before reporting.
  `stop_motion` cuts the window to the shortest stop and keeps Ready and
  homing. The no-progress watchdog (`STALL_LIMIT`, 10 s) faults queued
  motion that does not stream.
* **Views**: M114 reports the queued pose (`Machine::queued_pose`),
  `Machine::position` the instantaneous one. `wait_idle` is `begin_drain`
  plus a wait; `poll_drain` checks without blocking and fails when a stop
  or fault dropped the queue.
* **Print-time hook**: `queue_action(lead, f)` runs `f` on the motion
  thread `lead` before print time reaches the end of the move before it,
  with `ActionContext { at, now, devices }`; at once when nothing is
  queued. G4 is a dwell item.

### Queue-time guarantee

What binds is what each device still holds: per motor a queue of
`queue_depth` segments (127 on current firmware, 64 on the STM32F103 and
on older images), of which the host keeps about 3/5 filled (a Credit every
quarter queue, one segment running). With `QueueOptions::min_queue_time`
(100 ms) the planner (1) merges segments (default 0.1 µstep on USB, 0.25
on CAN), (2) emits segments 1.5 x the guarantee ahead, (3) charges every
move's predicted segment count per motor against a budget that, in its
own model (each item's count spent at its start as far as tokens allow,
the rest at the refill rate), never lets a span of the guarantee start
more segments of one motor than its kept queue holds, limiting the path
speed where it would ("Segment rate limits"). Where no quadratic covers a dense stretch one cubic is tried,
and the corner tolerance follows the merge tolerance
([motion.md](motion.md), "Corners", "Cubic fit of dense stretches").
`MotionStats::min_buffered` and `below_guarantee` per device (after a lost
segment they count only what the device has taken); a miss is
reported once per device as a warning; nothing slows or faults on it. A
host stall longer than the queue underruns: `QueueUnderrun`, a fault.

100 ms is the target, not a bound. The counts are predictions, made up
to 2 s (`MAX_PLANNED_AHEAD`) before the moves are committed and fitted,
and a motor's density peaks locally (a belt near a circle's reversals)
above its average. Real segments also sit elsewhere than the model puts
them: a slowed move's corner and acceleration segments come at its
start, and with input shaping every piece boundary repeats at each
impulse up to the shaper's duration later, so a span of the guarantee can
hold segments charged to items up to that much before it. The
step-generation comparison file (`data/test-data/stepgen-compare.gcode`)
on the simulated Sovol Zero is the test of how close the planner comes.

A standing motor's segments are not charged. While a motor does not
move, the queue still sends it segments: its open segment is cut once the
half-horizon rule reaches its first sample (`close_due`), and the next
one starts at the committed end, so each covers about the horizon less
that lead (some 100 ms at the defaults, 8 to 10 segments a second). A
span of the guarantee holds one or two of them, which the share of the
queue the host does not count on (`1 - QUEUE_FILL`, 2/5) covers.

### Segment rate limits

`Inner::link_limit`, the budget in `seg_budget`, constants in
`queue::model`.

**Classes.** Per motor a move turns, the planner classes how it starts:
*from rest* (its entry junction speed is zero: the first move, after a
dwell, a reversal), *cornered* (the motor's velocity steps at the entry
corner by more than merging absorbs, at least `KINK_TOLERANCE`: a kink
segment) or *smooth*. Each motor learns segments per move after merging in
each class (EWMA, weight 0.05, priors 3, 2 and 1) and over all moves,
at commit, in the class stored with the move. Only segments in which the
motor moves count (`MotorGen::moving`): what it emits while it stands,
through moves that do not turn it and through dwells, belongs to no
move. A move's last segments may be emitted after it commits (merging
spans moves up to half a horizon) and are then counted with the next
move that turns the motor. A joined group's follower has no stream of
its own and costs nothing. A move's predicted count `n_m` is its
class's density.

**Budget.** A token bucket per motor, charged in queue order: `K = 0.6
depth` kept segments, a burst `B`, a refill `rate = (K - B) /
min_queue_time` per second over each item's lower-bound duration. A move
whose count exceeds the tokens must last at least what is missing at the
rate, `v <= L rate / (n_m - tokens)`; it is charged with its final
`v_max`, so a lower speed only lengthens its refill. A dwell costs `1 + d /
0.25 s` segments per motor and refills over its whole length. The bucket
is full again where the planner forgets the previous move's direction
and when a move or dwell starts with the queue idle.

* **Full depth** (`FULL_QUEUE_DEPTH`, 127, the most the wire allows):
  `B = K / 4` (19 segments), rate 572 segments/s at 100 ms; every class
  spends tokens at its learned count. Isolated short moves run at their
  trapezoid, and dense curves at what the queue sustains.
* **Below it** the budget stays safe rather than fast: `B = 5`
  (`SHALLOW_BURST`), rate 334 segments/s at depth 64. A move from rest
  costs 5 (`SHALLOW_CORNER_SEGMENTS`) and may spend the burst, so an
  isolated short move still runs at its trapezoid. Every other move lasts
  at least its whole count at the rate, never spending saved tokens: a
  cornered move counts at least 5 (the worst case of a short move reaching
  cruise: kink, acceleration, cruise, deceleration, one of margin), a
  smooth one at least the motor's density over all moves. The smooth
  count grows with speed and is predicted from earlier moves, so a
  density learned on a slow stretch would let a fast one through; the
  all-moves density, held up by the corners and stops around it, does not.
  Dense curves run slower than at full depth: a small circle of short
  chords takes several times as long.

**Link.** Per device a link capacity in segments/s times `link_fraction`
(0.6): CAN bit rate / 125 bits per frame / 3.5 frames per segment, shared
by the CAN devices of one bus; USB CDC full speed 400 kB/s usable; UART
the link's `baud=` / 10 bytes/s (25 000 at the default 250 000); 20 bytes
per segment on stream links. `v <= L rate_link / Σ n_m`.

Both limits are quantised down in 5 % steps so neighbouring moves cruise.

### Motor-offset stages

`crate::offset` (the stage, its checks, its run-time side),
`crate::motor_offset` (the calls on `Machine`), `trajectory::Fitter`. The
trait and its types are `kiseki-stage`'s; how a plugin's library gets here:
[chapter 9 of the developer guide](dev/09-host.md#sessions-and-extension-hosts).
Status of the plugin interface this is part of: `docs/dev/12-status.md`.

A stage adds a position offset to one motor's trajectory, after shaping
and pressure advance and before the segments are made. It is a
`MotorOffset`: an immutable, pure function from the motor's commanded
position and velocity, and a few live control values, to an offset in
microsteps. The host does not know what the offset is for. Only the
print path has it: homing, probing, single moves and the resonance
excitation run without. The offset is zero at rest, so rest positions
and the mirror do not depend on it.

**Why on the host.** A device could not run such a correction well. Host and
device evaluate the same segments bit-exactly ([motion.md](motion.md)
"Bit-exactness requirement"), so a device that shifted positions would have
to be mirrored by the host, arithmetic, tables and all. The smaller boards
have no floating-point unit and little RAM, flash and time per motion tick
to spare. Moving only the step times within a tick is not enough either: a
correction of several microsteps moves steps across ticks. A device also
cannot load a plugin's library.

**Install.** `Machine::motor_offset_install_for` (also to replace, by the
same owner only) and `motor_offset_clear` are refused while anything moves
or is queued, with nothing changed (`MachineError::NotAtRest`, the API's
`busy`); a job may be running. An install is refused in the same way during
a resonance measurement or an accelerometer recording, which end by
themselves. The daemon asks `motor_offset_may_install` before it makes the
instance. An install needs a Ready machine, or a
Configured one for a stage that does not use the position: an enable does
not take it off. Right after a halt a clear waits for the queue to be
dropped. The checks run without the machine lock; the state is then checked
again under it, together with the queue's. An install is refused when the
motor's reference epoch is not the one from before the stage was made: a
homing during the checks would otherwise go unnoticed. A stage that does not
use the position is not asked for it. An instance that is replaced, cleared
or refused is dropped after the lock is released, because its drop is the
stage's own code. A move that another thread planned before the change and
queues after it is planned again (`shaping_gen`). The install is refused,
with the reason, when:

* the motor belongs to a motor group (leader or follower: one step
  stream) or turns with the extruder;
* the declared bounds are unusable: `max_rate` above half the motor's
  step rate, `max_offset` longer than 0.1 s of `max_rate`, bands not
  ascending, a ripple shorter than 4 motion ticks at its band's top speed;
* the output is not exactly zero at velocity 0, leaves `max_offset`,
  changes faster than `max_rate` at a constant speed, or ripples above the
  last band, at any corner of the control ranges (with more than four
  controls: all at the minimum, all at the maximum and each alone at
  its extremes). These are samples, not a proof; the run-time checks
  below hold for every sample;
* it takes more than 1 microsecond per sample on this host, as
  `MotorOffset` states, at any of the speeds timed: 2 to 100 % of the
  motor's, and the middle of each band. One round of eight calls (512
  samples) within the limit is enough for a speed. A round over it ends
  there and the speed is tried again, at least five times and until the
  check has run for 200 ms, for a processor that was interrupted or clocked
  down. After 2 s a second try is enough to refuse, so a single stall
  refuses nothing, however long, nor do two at different speeds;
* the ripple needs more segments than it may take.

**Ripple.** A stage declares, by motor speed, the shortest travel over
which its offset repeats (`OffsetBounds::bands`; none: no ripple). The
install runs the stage at six speeds in each band, both ways, through the
same fitter as the print path, and keeps the segments per second by speed.
They may take three quarters of the motor's sustained rate ("Segment rate
limits": 429 segments/s at full queue depth) and, together with the other
stages on the device, three quarters of its link rate. With the
queue-time guarantee off (`min_queue_time` 0) the budget of the default
guarantee counts.
`OffsetStatus::available` gives the number; the refusal lists need and
available for every band. A stage leaves out what does not fit at speed.

A ripple costs segments by the distance travelled, so by the second it costs
more the faster the motor turns. At a merge tolerance of 0.1 microsteps one
sinusoidal ripple of 0.15 to 2 microsteps takes about 1 to 2 segments per
period, much the same at motion ticks of 5 to 20 kHz. Several harmonics add
up.

**What the checks sample.** Their cost is bounded: about 1.6 million
samples whatever the stage declares, so 2 s or less per motor for a stage
at the time limit, during which the caller waits. Rest is tried at 4,736
positions with every control set. At speed, 192 velocities are tried with
every set, each at every position when there is one set and at every n-th
otherwise (n is 16 with four controls), shifted from one to the next. The
trial fits share half a million samples: with three bands and no controls
the full 64 ripples at the top speeds, with many controls fewer ripples.
A fault that shows only at one corner of the controls and in few places,
or a long ripple above the last band with four controls and eight bands,
can get by; the run-time checks find it when it happens.

**Planner.** It keeps `max_rate` free of the motor's step rate, and
nothing else: segments are budgeted for the path alone, so no move is
slower with a stage than without one. The motors' learned densities come
from a plain generator running beside the staged one.

**Held back.** Ripple and path together may still need more segments than
the queue sustains: on short chords, small circles and short moves, most
of all at a shallow queue. The generator therefore counts the segments it
really makes against a bucket of its own (`offset::Bucket`: the planner's
burst and refill, the refill at most the motor's even part of the link).
It looks every 64 samples. Below 35 % of the burst the offset is led to
zero at `max_rate`, and above 95 % it comes back. The print goes on
uncorrected meanwhile. This is no violation; it shows in three places:

* `OffsetStatus::held_back` (samples, to compare with `evaluations`) and
  `switched` (times);
* `held_back` on each trace sample;
* a line in the log at the end of a run, with the stepper and the share,
  when that is a tenth of the run and half a second at least.

On a slow link the budget is small and recovers slowly, so one dense
stretch can keep the offset held back for most of a job.

The two thresholds were chosen by measurement on 63 jobs at each of queue
depth 127 and 64 (circles, zigzags and random short moves, plain and with
input shaping, with ripples and leads). A lower first threshold leaves
less queued, a higher one or a lower second one switches more often and
holds back more:

| below | until | least queued, depth 127 / 64 | held back, mean |
|---|---|---|---|
| 0 | 50 % | 134 / 118 ms | 3.3 / 6.1 % |
| 20 % | 95 % | 136 / 124 ms | 4.2 / 6.3 % |
| 35 % | 95 % | 145 / 125 ms | 3.8 / 6.3 % |
| 50 % | 95 % | 150 / 128 ms | 3.8 / 6.9 % |
| 70 % | 95 % | 150 / 130 ms | 4.4 / 11.6 % |

**Evaluation.** Moves are committed whole, but a stage runs once per
motion tick, and the motion thread holds the machine lock meanwhile. The
samples of a motor with a stage therefore wait (`trajectory::Staged`) and
are evaluated as print time comes near, one queue horizon ahead (250 ms).
Only the last interval of a run is evaluated as a whole. The lead before a
run's start includes the time the stages may take until then (15 ms per
motor at 10 kHz, 70 ms at least), so it is longer than the usual 100 ms
only with many stages or a slow link. With a stage, a long move rides out a stall of the
host of about 150 ms and no more, like any dense path: only that much of
it is in the device's queue. Without one its few long segments are there
from the start.

**Fit.** The fitter takes the longest cubic that stays within the merge
tolerance of every sample, across the boundaries of moves.

**Applied offset.** It follows the stage's output at `max_rate` at most.
A term in the velocity steps at a corner; the applied offset gets there a
little later, and no output can take the motor past its step limit. The
same rule leads the offset to zero ahead of the last 16 samples of a run.
Where the last move is too short for that, every motor of the device
stands for the few samples it still takes, at most `max_offset / max_rate`;
what is queued for the run's end (a fan, a temperature) waits for that.
Where a motor stands inside a run (a dwell, a move of other axes) the host
leads its offset to zero too, whatever the stage returns.

**Controls** may be set at any time, inside their declared ranges; a move
is evaluated with one set of values, from the next move committed (what
is already committed keeps the old ones). With `OffsetCaller::in_order`
they travel through the queue instead (`Item::Controls`) and hold from the
first move queued after the call. A call names the controls that it changes.
Every call has a number, and a control whose turn comes after that of a later
call for the same control is ignored, so the last call for a control wins. A stop, a
fault or an empty queue puts the last values in force. The status has the
values asked for last, not those of the move that runs.

**Muted.** When a motor's position reference changes ("Motor references"
above), a stage that uses the position is not applied until it is installed
again. The first reason is kept in `OffsetStatus::muted`. The stages that
one change takes off make one `OffsetEvent` per owner
(`try_take_offset_events`), as does a violation.

**Without the position.** A stage may declare that its offset depends on
the speed alone (`MotorOffset::uses_position`, a bit in
`OffsetBounds::flags`). The host then gives it 0 for every position, in
the install checks and while printing (`offset::call`, the one way to a
stage's `eval`). The position is withheld, so the declaration itself is
not taken on trust. That the stage is a pure function stays its author's
promise, as for every stage: one that adds up the velocity knows its own
travel, which no check finds. No change of the reference mutes it; a
violation does, and no homing or recover brings it back from that.
`OffsetStatus::uses_position` says which kind is installed. All else is
the same for both kinds, and that makes going on safe:

| change | the offset before it | what follows |
|---|---|---|
| homing, probing, Z tilt | 0: the motors stand | their moves have no offset; the next queued move has |
| homing that failed, or an axis unhomed otherwise | 0 | queued moves of the axis are refused until it is homed |
| release and enable, driver setup | 0 | the same: every axis has to be homed |
| fault | whatever was applied: the devices stop the motors where they are | the recover reads where they stand, so the offset becomes part of the position and nothing is left to undo. Every axis has to be homed; then the stage goes on by itself |

Each run begins with an offset of 0 and follows the stage at `max_rate`, so
nothing jumps. A motor that lost its place gets no offset before an axis
that it moves is homed, and one whose device is gone gets none: the machine
does not leave the fault. A fault that a stage caused by being too slow is a
violation, and mutes it.

**Violations.** An output that is not finite or outside `max_offset`, a
panic, an offset for which there is no room below the step limit (the
planner's reserve makes that impossible; it is checked all the same), or a
stage that is too slow. The offset then goes to zero at `max_rate`, the
stage is muted ("violation"), the toolhead is brought to rest and the
queue is dropped; the next queue call returns
`MachineError::Stopped` with the reason. The machine stays Ready. A panic
is contained (`crate::contain`), so the panic hook of `ks-printer` does
not end the daemon. A stage that never returns cannot be stopped: the
motion thread waits for it with the machine lock held. The error comes
when the stop is decided; a move already committed is still run to its
end, without the offset, as at any requested stop.

**Too slow** (`offset::EvalTime`) means that the stages make the motion
late, not that they exceed a rate. A stage is stopped

* in a run, when samples are evaluated less than 150 ms ahead of print time
  (when segments are due) and the stages' own time is the larger part of
  the delay;
* before a run starts, when the stages have used up the lead, or would with
  another call as slow as the last two;
* as a guard for the processor, when the stages together are 250 ms over
  10 microseconds per sample.

So interruptions of the thread add up to about 100 ms before they stop
anything, and a stage that takes a little more than at install prints on.
The stage that took the most time is stopped, and none is called again in
that run. A single call longer than what is left (about 80 ms before a
start, 200 ms in a run) still faults the machine, with a start in the past
or an empty queue; the fault then carries the stage's name and what it
took.

**Trace.** `motor_offset_trace` records the motor's commanded position and
speed, what the stage returned and what was applied, in a bounded buffer;
when it is full, samples are dropped and counted, and the motion thread
never waits. The largest is 2^18 samples per motor (26 s at 10 kHz, about 15
MB).

### Thermal with continuous motion

* **One periodic mechanism, every state.** Thermal control (react to each
  sensor report: controller, duty with a 2 s deadline) is the first host
  task of every wait, then the tasks registered with
  `Machine::add_periodic(interval, f)` (contract in `queue::PeriodicTask`).
  The service pass runs both (idle, queued runs, single moves, enable
  settle, driver setup, homing moves); the triggered-move wait runs them
  through `kiseki_host::trigger::run_with_idle`; recover and Faulted run
  thermal with duty 0 only (`Inner::faulted_tasks`). An `Err` faults the
  machine. Never blocking: heater and fan commands are topics.
* **Queued vs instantaneous.** Heater targets and fan speeds inside a
  stream are queued (`Machine::queue_temperature`, `queue_fan`): checked on
  the command thread, applied on the motion thread at their print time. On
  a machine that is not Ready they act at once. A queued target carries
  the thermal off generation read at its check; an all-off advances it and
  an older target is dropped when due. Temperature readings are
  instantaneous.
* **M109 / M190**: `wait_idle()`, set the target, then wait on the command
  thread while control runs on the machine threads.
* **Cold-extrusion guard** (170 °C default): every E move is checked when
  queued against the active toolhead's heater and its extruder's
  `min-extrude-temp` (`toolhead { heater; extruder { min-extrude-temp } }`);
  `allow-cold-extrusion #true`
  bypasses; a simulator without the heater allows. A feeding move is also
  refused when the target was turned down below the minimum with no queued
  target pending (`Peripherals::may_feed`, [thermal.md](thermal.md) "Cold
  extrusion at queue time"); the commit-time check covers the rest.
* **Thermal fault mid-print**: heaters off, Faulted, motion halted, the
  queue dropped (queued actions never fire); fans keep running.

### Resonance excitation

`Machine::resonance_measure` (`measure.rs`) moves one axis with its own
generator (`excite.rs`): a chirped triangle wave of acceleration, the
queue's second source of committed motion, exclusive of the lookahead
window (`Engine::excite`, `commit_excite`):

```
excitation schedule (knots) ─▶ commit whole intervals up to the 250 ms horizon
                            ─▶ MotorGen::add_cubic (one cubic per piece of <= 20 ms)
                            ─▶ the same streams, credit, mirror and halt paths
```

No lookahead, no shaping, no pressure advance. One run from rest to rest.
An abort with no halt pending becomes the excitation's own stop (at rest,
no fault); a halt faults as for any motion. The planner's tail is
forgotten when the excitation is installed and when it ends. The
pre-flight bounds the sweep and a stop begun from any of its knots
(`Schedule::stop_bounds`).

**Glide** (`excite::Glide`, `Schedule::gliding`). Static friction holds a
head that is shaken by a few hundredths of a millimetre, and the response
then says nothing about the axis. So the axis travels slowly back and forth
under the shaking: it is at rest only for an instant at each turn, and
friction is a steady pull in between. The glide's acceleration is a square
wave with ramps, added to the chirp's. The sum is piecewise linear, with a
knot wherever either has one, so each piece is still one exact cubic.

* `glide-distance` is the travel from turn to turn. `glide-accel` is the
  acceleration held around each turn; it changes sign over the middle third
  of each pass, where the speed is highest. That keeps the harmonics from
  5 Hz on at 3 % of it or less at the defaults. The top speed is
  0.85 `sqrt(distance accel)`, and a pass takes 2.04 `sqrt(distance / accel)`.
* The glide starts at rest in the middle of its travel, half of
  `glide-distance` to each side. Its first and its last pass are half
  passes, the last being the first played backwards, with an even number of
  whole passes between, so it ends where it began. Where that has no room,
  the glide goes all to one side: the one with more room, or the other if
  only that fits. The chirp starts late by up to one cycle (more
  for a sweep shorter than the shortest glide), so that both end together.
* The chirp's cap is the run's less `glide-accel`, so the two together stay
  within it. The one-microstep check is about the chirp alone.
* A stop ends the two parts separately, each from its own part of the
  knot's state (`Knot::ga`, `Knot::gv`). The chirp first runs on to its own
  next knot, then stops as without a glide. The glide brakes at once with
  at most `glide-accel`, which ends inside its travel or within a fraction
  of a millimetre of its turn.
* The recording's commanded acceleration contains the glide, so the
  response is computed against the motion the motors really made.

While it runs (`Inner::measuring`) `require_ready` refuses moves, dwells,
actions, stop, home, force-move, StallGuard tuning, Z tilt, probe, bed
mesh and calibration; a second measurement is refused. Not gated: motor
enable/disable, shaper and advance setters, heaters, fans. Each 50 ms poll
ends the run if the machine left Ready. In the daemon the measurement runs
on the command thread; a `job.start` meanwhile is refused at intake; the
abort flag is cleared when it returns. Config:
[config.md](config.md) "Accelerometer and resonance test".

**Analysis** (`resonance/`). The modes are fitted to the complex response
`H` of the measured to the commanded acceleration, with a constant delay.
Sample times that are off by a changing amount during the sweep bend the
phase of `H` and hardly touch `|H|`. So the fit uses `|H|` alone
(`Options::by_magnitude`) when the alignment bound (below) is 3 ms or more
(`ALIGN_MAX_MS`), and also when the complex fit is poor and the one by
magnitude is good with a much smaller misfit: then the phase was to blame.
A clipping sensor and a mode above the range show in the phase only, and in
`|H|` pass for a clean damped mode. So a result by magnitude is always
`unresolved`, and `resonance.apply` refuses its suggestion. A shaper named
in the call is the user's own choice: it is applied from any result still
held, also an `unresolved` one or one older than a failed run, and the
reply says so.

A mode is `Good` when the misfit of the complex fit is at most 0.06
(`MISFIT_MAX`) and the half-power width agrees with the fitted damping
within 30 %. Otherwise it is `Clear` when all of these hold, and else
`NotClear`:

* The run had a glide fast enough to be trusted (`Options::glided`).
  Without one, friction can move a mode by 20 % and more while every
  estimate below agrees.
* The misfit is at most 0.10 (`CLEAR_MISFIT_MAX`).
* Three more estimates of the frequency lie within 3 % of the fit
  (`CLEAR_AGREE`): the fit to `|H|` alone, the highest measured point
  against the model's, and where the mode's own part of the response passes
  -90 degrees.
* No two modes collapsed onto one, and no other peak within 30 % of it
  stands above the model by more than 10 % on average over five bins. A
  single bin does not count here, because noise does that; it does keep a
  mode from being `Good`.

A result is `unresolved` when its main mode, the highest peak, is
`NotClear`. After a trusted glide, another mode that is `NotClear` is left
out of the scoring when it has at most a tenth of the unshaped ringing (`SMALL_SHARE`), and named in
the warning; with more, or without such a glide, the result is `unresolved`. A result that is not
`unresolved` but has a mode that is not `Good` is an `estimate`. Its worst
case is taken over ±10 % instead of ±5 %, which suggests `mzv` where `zv`
would do for a good result, and `resonance.apply` takes it. The API gives
the sentence to show as `warning`, and with an `unresolved` result what to
do next as `advice`.

Of an `estimate` every front end and the config comment show only the worst
case, as a bound rounded up (`under`): on test plants the real remaining
vibration was on average 2 points over the nominal figure and at most 6,
and over the worst figure by at most 1.1 (a second mode the analysis does
not see apart). Two close modes can fit as one clear mode whose frequency is
up to 4.2 % from the nearer one.

From an alignment bound of 20 ms on (`ALIGN_LIMIT_MS`) `|H|` is not trusted
either and there is no result. The stream runs on for 2 s after the sweep, because the clock answers after a
moment tell most about it. Below the lowest mode a linear axis follows
the motors at least fully. A response that stays under 0.6 of its
low-frequency gain over 6 Hz, with no overshoot below it, means that
friction holds the head (`Refusal::Friction`). The run then says what to
measure next: with the glide if it had none, with a faster one if it was
under 15 times the shaking's own speed (`GLIDE_FAST`), else with more
strength, and never with a glide too slow to be trusted. A result whose
glide was under 8 times the shaking's speed (`GLIDE_SPEED_SURE`) is
`unresolved` and `flagged` however good its fit: the head reverses in much
of each pass, and the added damping moves the peak smoothly. The same
advice is given beside `NotFollowing` and `LowGain` when the sensor follows
by a part. A peak with a response below it that fits no resonance is
friction too (`Refusal::Bent`), with the same advice. The sensor is blamed
(`Refusal::Scale`) only for a gain that is off by more than 1.8 times both
at the bottom of the band and against the fitted mode: a wrong range or
chip is off by 2 or more. The samples at rest before the sweep decide
first: a total of 0.7 to 1.4 g clears the sensor, and anything else is
`Refusal::Gravity`. In a band that starts above 10 Hz a peak under
twice its lowest frequency says nothing about the sensor, and the refusal
asks for a lower start (`Refusal::TooNarrow`).
What a sweep measured does not depend on the analysis: the samples
(`resonance.data`) and the response (`resonance.last`) are kept when it
refuses.

### Recording an accelerometer

`ks accel record` streams one accelerometer with nothing moving, and its
summary shows whether a measurement would be accepted.

* **Sample timing.** The time of each sample comes from a fit of the
  chip's real rate to the device's reads: lines over a few seconds each,
  joined together, because a chip's rate can wander. The summary gives a
  fit over the whole stream and, when the chip's FIFO overflowed, one over
  each stretch between overflows; the whole-stream fit then says little.
  `spread` is the longest a sample waited in the chip for the device to
  look, about a sample period. `error` is how far a sample's time can be
  off, normally 0.1 to 0.4 ms, and up to half a sample period plus 0.35 ms
  for a chip within 0.2 % of its nominal rate.
* **Clocks.** Each device's clock model uncertainty at the start, at the
  end and at most, read every 50 ms, the accelerometer's device first.
* **Alignment bound.** The sum of the worst sample's fit error, the
  accelerometer device's clock uncertainty at that sample, and the largest
  clock uncertainty among the devices whose motors move X or Y. It
  includes 0.14 ms for the time between the device's count of the samples
  and its first read, which nothing shows. A measurement computes the same
  bound and says when in the sweep it was reached (`SweepTiming`). It is a
  worst case, mostly far above the real error. The accelerometer
  device's term can be lower than the most under "Clocks", because later
  clock answers tell more about a moment than those before it.
* **CSV.** `sample` rows carry the sample's index, its device tick from
  the fit, and the raw words. `read` rows carry the index of the newest
  sample in the chip when the device looked, the tick of the read, the
  `residual` (ticks from that sample to the look) and `late` = 1 for a
  read left out of the fit. `tick`, `residual` and `late` are empty in a
  stretch without a fit.

## Input shaping and pressure advance

Code: `crates/kiseki-machine/src/shaping.rs` (pure), used by `queue.rs`
`commit_move`. Nothing on the wire or in the evaluator changes. With
neither feature set the stage does not exist (test
`disabled_shaping_sends_the_recorded_unshaped_stream` pins the unshaped
segment stream).

**Model.** Both replace a pose coordinate by a finite sum of time-shifted
copies of its planned trajectory.

* Input shaping, per axis X and Y: `x_s(t) = Σ A_i x(t - t_i)`, `Σ A_i = 1`
  (Singer and Seering 1990, "Preshaping command inputs to reduce system
  vibration", ASME J. Dyn. Sys. Meas. Control 112(1)). A mode with damped
  frequency `ω_d = ω_n √(1-ζ²)` rings after the last impulse with an
  amplitude proportional to `|Σ A_i e^{ζ ω_n t_i} e^{j ω_d t_i}|`. With
  impulses spaced by phase `θ = ω_d Δ` and `A_i = b_i K^i`, `K = e^{-ζ θ /
  √(1-ζ²)}`, the condition is `Σ b_i e^{j i θ} = 0` (`shaping::impulses`,
  checked by `shaping::residual`):

  | type | impulses | spacing | `b` | length at 40 Hz, ζ 0 |
  |---|---|---|---|---|
  | `zv` | 2 | half a damped period (`θ = π`) | `1, 1` | 12.5 ms |
  | `mzv` | 3 | 3/8 of a damped period (`θ = 3π/4`) | `1, √2, 1` | 18.75 ms |
  | `zvd` | 3 | half a damped period (`θ = π`) | `1, 2, 1` | 25 ms |

  Three even impulses cancel the mode for any `θ` with `b = (1, -2 cos θ,
  1)`; `θ = π` is the double root (ZVD), `3π/4` the shorter one. Residual
  at a 10 % frequency error, ζ 0: ZV 15.6 %, MZV 8.5 %, ZVD 2.4 %.
* Pressure advance: the extruder leads the planned filament position by
  `K` times the filament speed averaged over a window `w`:
  `e_pa(t) = e(t) + (K/w)(e(t + w/2) - e(t - w/2))`, three impulses `+K/w,
  1, -K/w` at `-w/2, 0, +w/2`.

**Exact, order 2.** A sum of shifted piecewise quadratics is piecewise
quadratic, so every motor's shaped position is exactly a quadratic between
two breakpoints. `shaping::emit` gives each interval to the motor's
`MotorGen` (`add_with`); merging, the corner rule, the cubic fit and the
wire limit checks run on the shaped pieces.

**Time alignment.** Every channel's impulse set is shifted so its centre
(a shaper's amplitude-weighted mean time; the unit impulse of the advance
set) sits at one common delay `D = max(mean_x, mean_y, w/2)` and no
impulse lies in the future. X, Y, Z and E stay in step: the shaped
toolhead follows the planned path `D` late and the extrusion, advance
included, uses the same delayed time base. Print-time actions fire `D`
later to match. The lookahead window and commit horizon are unchanged.

**Start, end, stops.** A run starts at rest and ends `span` (the largest
impulse delay; at the config limits 231 ms) after its planned end on the
same whole-microstep targets as unshaped motion, so final motor positions
are identical with and without shaping. Cancel and the cold-extrusion stop
cut the window to the shortest stop and commit it through the stage; a
job's pause drains. A fault halts the devices as before. Homing, probing,
Z tilt, mesh measuring and `move_to` are not shaped or advanced.

**What is advanced.** Filament fed during a move with X/Y/Z motion.
Retractions, unretractions and other extrude-only moves are not: the
planned E is split into an advanced and a plain channel that add up on the
extruder motor, so a retraction takes exactly its length off.

**Planner interaction.** Lookahead and junction speeds are those of the
unshaped path. A positive-amplitude shaper is a weighted mean, so shaped
axis speed and acceleration never exceed the planned ones; a corner's
velocity step is split into one step per impulse. Shaping rounds corners
(roughly junction speed times shaper length); nothing compensates. Every
wire limit that held without shaping still holds, for any path, by
planning ahead: the move is slowed, **the advance is never clipped**, and
a print never faults on its geometry. Each planned piece boundary appears
once per impulse on every motor it moves (more segments); the segment
budget learns those counts at commit like any other ("Segment rate
limits").

### Limits: the proofs

`Inner::mixed_axis_caps`, `Inner::advance_limits` (`machine.rs`),
`Cornering::e_window` (`lookahead.rs`); read back with
`Machine::shaped_limits`. Tests:
`crates/kiseki-machine/tests/integration/shaping_limits.rs`.

1. *One impulse set per motor: nothing to add.* A shaper's amplitudes are
   positive and sum to 1, so a shaped axis velocity is a weighted mean of
   that axis' planned velocity at several times, likewise its
   acceleration. A motor whose axes all carry the same impulse set (every
   cartesian motor; CoreXY belts with the same shaper on X and Y, or none)
   runs at the same mean of its own planned rate, which every planned move
   keeps below the step limit (less 0.5 % for wire rounding and the clock
   rate estimate) and the motor's `max-accel`.
2. *CoreXY belts under two different impulse sets.* The two means are
   taken at different times, and the per-move limit says nothing about
   their sum (a zig-zag about a diagonal can exceed it). What holds is
   `|rate| <= |c_x| max|v_x| + |c_y| max|v_y|` over the whole run. So
   while the X and Y settings differ, every move is planned within
   per-axis caps `V_x`, `V_y`: `min(kinematics max-velocity, axis
   max-velocity)`, scaled down together where needed so that `|c_x| V_x +
   |c_y| V_y` is within the belt motors' step limit (less 0.5 %). Likewise
   for accelerations with a stepper `max-accel`. Cost: none while
   `max-velocity` is at most half the belt step limit; above it X or Y
   moves are held to half the step limit.
3. *The extruder under pressure advance.* The three impulses are not a
   mean. With `q(t)` the planned speed of advanced filament and `p(t)` that
   of all other filament motion, the extruder runs at `p + q + (K/w)
   (q(t + w/2) - q(t - w/2))`. `q` changes within a span `τ` by at most
   `R τ` inside moves (every advanced move accelerates at most `R / r`,
   `r` its filament per mm) and by at most `J (τ / w + 1)` at junctions
   (the filament speed step into a move is `J min(1, T / w)`, `T` its
   least duration). Over the window the advance term is within `K R + 2
   (K/w) J`; next to a stop within `K R / 2 + 1.5 (K/w) J`. Printing moves
   are planned the first amount below the extruder's `max-velocity` and
   step limit, extrude-only moves the second below
   `max-extrude-only-velocity`. Acceleration: an advanced move's is at most
   `R (1 + 2K/w)`, any other's its own plus `2 (K/w) R`, planned that much
   below `max-accel` / `max-extrude-only-accel`. `R` is the least of both
   extruder accelerations over `1 + 2K/w`, half the lowest velocity limit
   over `K`, and the filament acceleration of a line of cross-section
   `nozzle-diameter²` at the toolhead's `max-accel`; `J` is
   `instantaneous-velocity` over `max(1, K/w)`, and at most an eighth of
   the lowest velocity limit over `K/w`.

These bounds are for the worst path; an ordinary print uses a fraction of
the reserve.

### Settings

Config: `input-shaper` in an axis, `pressure-advance` and
`pressure-advance-smooth-time` in the toolhead's `extruder`
([config.md](config.md)). Run
time: `Machine::set_input_shaper`, `Machine::set_pressure_advance`
(`SET_INPUT_SHAPER`, `SET_PRESSURE_ADVANCE`, `M900 K`). A setter checks
its values first and does nothing when they are already in force (a
repeated `M900 K<same>` does not stop the toolhead).

**Shapers changed by a job last for that job** (user decision
2026-12-06). `Job::run` records `Machine::shapers()` at its start and
gives them to `Machine::restore_shaping` at its single end point (done,
cancel, error, abort, fault, panic, a job that fails before its first
line). What comes back is what was in force at the start. It sets them
directly when nothing is queued (any state, Faulted and Shutdown
included; no motion, no state change), else flushes and waits. Pressure
advance and shapers set outside a job are untouched. A new `Machine`
takes its settings from the config.

**Pressure advance inside a run.** Each move carries the advance in force
when queued (`MoveSpec::advance`); the committed prefix never changes. A
change is taken at once when the run can (`Shaping::live_change`: only the
advance changes, advance or a shaper is already on, and the new `w/2` is
at most the run's common delay `D`); otherwise the setter waits for queued
motion to end. A move planned under old settings and not yet queued is
planned again (`QueueState::shaping_gen`). The stage splits the advanced
filament at the first piece of each move whose tag differs (*epochs*,
`shaping::Epoch`), shapes each epoch with its own impulse set and joins
them continuously: `Σ_e S_e[a_e] - Σ_{e>=1} a(T_e)`, `a_e(t) = a(clamp(t,
T_e, T_{e+1}))`; once the last impulse has passed nothing is lost or
gained.

Limits through a change (`Inner::advance_change_cap`): outside `max(h)` of
the boundary the proofs above hold. Inside, the filament speed `q_T` at
the boundary's junction is held by two limits: *speed*, `q_T <= e_lim / (1
+ g_o + g_n) - rate W - jump (W / w_min + 1)` with `W = 2 max(h)` (when
negative the change waits for the queue, `ChangeCap::Wait`); *step*, each
epoch's speed is cut at `T`, so the advance term steps at `T ± h` and each
step is held to `instantaneous-velocity`: `q_T <= instantaneous-velocity /
|g_n - g_o|` (`/ max(g_o, g_n)` when the smooth time changes). The
junction into the first move after the change gets the smaller limit
(`QueueState::advance_change`, `Machine::push_with`). The extruder's
acceleration inside the window is not bounded separately. Tests:
`shaping::tests::advance_epochs_are_continuous_and_end_on_the_plan`,
`crates/kiseki-machine/tests/integration/advance_live.rs`.

### Toolhead limits at run time

`Machine::set_toolhead_limits` (`SET_VELOCITY_LIMIT`) sets the toolhead
velocity, acceleration and square-corner velocity (`ToolheadLimits`,
`Inner::toolhead`) for moves queued after the call; it does not wait. Each
move stores its `v_max`, `accel` and entry junction limit in its
`MoveSpec`; the committed prefix is untouched. The junction into the first
move after a change uses `min(accel)` of both moves and the new move's
cornering. Values are capped at the config's (an override only lowers a
limit). G0/G1 from G-code obey the override; homing, probing, Z tilt, mesh
probing and every other move the machine makes itself keep the config's
values (user decision 2026-12-03; `move_toolhead` reads only the config,
`move_to` passes `ToolheadLimits::of_config`). The config values come back
at the start and end of a job and with every new `Machine`.

The proofs above still hold: every bound there is a cap from config
ceilings applied per move as a `min`; none assumes a move reaches the
toolhead limit. Cornering: the deviation is recomputed from the override,
`δ' = v_sc'² (1 - √½) / (a' √½)` (`ToolheadLimits::cornering`), so the
junction speed is at most what the config's `square-corner-velocity`
allows at that angle to moves at the full toolhead acceleration (moves
held lower by an axis's own limit may take a corner faster under an
override than without it, still within that bound); `axis_jump` is at most
the config's, and `e_jump` and the advance window are unchanged.

**Telemetry.** `print_time_s` in the telemetry tap is the planner's print
time; with shaping on the devices run `D` behind it. A consumer that
correlates the two must add `D` ([monitor.md](monitor.md)).

## Print jobs

`kiseki_gcode::job` (states, pause and cancel: [dev/09-host.md](dev/09-host.md)
"Print jobs"). `Job::open` / `from_reader` / `from_text`; `job.handle()`
(`pause`, `resume`, `cancel`, `status`; flags only, never blocks);
`job.run(&machine, on_status)` returns a `JobReport`. The runner checks the
flags between lines, macro steps and arc chords, and every 100 ms in a
heat wait, while paused, and while it waits for queued motion to run out:
after the last line and before a command that waits for the queue (`M400`,
M109/M190, `G28`, `M17`, `M18`/`M84`, `FORCE_MOVE`, `STEPPER_BUZZ`,
`Z_TILT_ADJUST`, `QUAD_GANTRY_LEVEL`, `BED_MESH_CALIBRATE`,
`BED_MESH_CLEAR`, the StallGuard tune), which the runner drains first
(`Runner::drain`, `begin_drain`, `poll_drain`).
Pressure advance and shaper changes keep their own wait. A pause asked
during a drain pauses there; resume goes on with it (after the last line
the job ends Done).

* **Progress** (`JobStatus`, every 250 ms machine time and on each state
  change): `read` and `done` (executed: a print-time marker every 25 lines
  and at each layer change); layer from `;LAYER:n`, else the first
  extruding move above the current layer; remaining = active time × (1 −
  f) / f, f the executed byte fraction, shown from 1 %; heaters; queue
  health (`Machine::queue_health`).
* **Pause** drains (at rest within about 2.5 s plus the move under way);
  resume reads on from the next line; a pause in a heat wait is immediate
  and resume restarts the wait. While Pausing, cancel acts at once and
  resume drops the pause.
* **Cancel**: `stop_motion`, then heaters and fans without a heater link
  off; motors enabled and homed, machine Ready. Committed motion runs out
  first, heaters still on: moves are committed whole, so the move under
  way finishes, and one more within the 250 ms commit horizon of its end;
  with long slow moves that is tens of seconds, up to about a minute
  (decided, user, 2026-12-15, K-825 won't do; the emergency stop halts at
  once).
* **Seen within `POLL`** (100 ms): cancel, pause and console lines, between
  lines, macro steps and arc chords, in a drain, in a heat wait and while
  waiting for queue room. With the planner full, `Runner::room` waits for
  room (`Machine::wait_queue_room`, the queue's own rule) before it reads
  the next line or queues a macro step, arc chord or progress mark. So a
  speed or flow factor or G-code offset set while the planner is full
  applies from the next line read.
* **Not within `POLL`:** an extruding move longer than `EXTRUDE_PIECE`
  (1 s), which includes every slow extruding move, is queued in 1 s pieces
  and the runner waits inside the queue between them; a cancel, pause or
  console line is seen at the move's end (up to several seconds on long
  moves). Likewise for other commands queued in several items (a move cut
  at bed mesh cells, a retraction with its hop, an exclude-object rejoin).
  Open: K-835. A pause or console line never splits a move.
* **End states**: Done (then heaters and free fans off); Failed on a G-code
  error or refusal (stopped as a cancel, Ready); Failed on a machine fault
  (stays Faulted); a panic in the runner or callback ends Failed, stopped
  as a cancel. Files are decoded lossily; a line over 64 KiB ends the job.
  Exit codes 0 done, 1 failed, 2 cancelled. Every end restores the
  config's toolhead limits and the shapers in force at the job's start.
* Command line use: [user/14c-other-command-line-tools.md](user/14c-other-command-line-tools.md).
  G28 is not interruptible until it returns; the executed view lags at
  most 25 lines.

## Open questions

- Whether the extrusion should also follow the shaper's smoothing of the
  toolhead speed (today it follows the planned speed, delayed).
- Performance targets (step rate, host CPU, CAN bandwidth): no numbers set.
- The segment budget below full queue depth: on dense fast curves it
  keeps less than the 100 ms target of queued motion, and charging every
  mid-run move the corner worst case slows curves several times over. A
  rule that holds the target at depth 64 is not designed yet.
- Whether the daemon keeps the synchronous `kiseki_host::Client`; several
  planner-side threads sharing one device link is not designed.
