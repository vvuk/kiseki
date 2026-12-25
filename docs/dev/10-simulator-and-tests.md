# 10. Simulator and tests

Almost all of Kiseki is tested on an ordinary PC, without a board. Two
design choices make that possible. The device logic in `kiseki-fw-core`
depends on no chip, so it runs unchanged inside a simulator. And the host
takes all of its time from a clock that a test can replace with a virtual
one, so a whole printer runs in simulated time, deterministically and
faster than real time.

This chapter describes the simulator, how a virtual-time test is put
together and how to write one, the tests that check the firmware's
concurrency and memory safety, the guards that watch the firmware image
without hardware, and how the checks are run. Read
[chapter 5](05-firmware-architecture.md) (the cores M, H and L) and the
virtual-time part of [chapter 9](09-host.md) first.

The reference for the checks, the landing gate, the slow tests and the
lints is [`docs/development.md`](../development.md). The rule every agent
follows is in `AGENTS.md`, "Checks".

## What a PC can and cannot show

```mermaid
flowchart TB
    subgraph T["Tested on a PC"]
        A["fw-core: all device logic"]:::device
        B["fw-support: step output,<br/>rings, guards, tables"]:::device
        C["host crates, end to end<br/>on the simulator"]:::host
        A ~~~ B ~~~ C
    end
    subgraph N["Only on hardware"]
        D["chip code: clocks, pins,<br/>USB, CAN, ADC, timers"]:::device
        E["real timing: tick cost,<br/>pulse widths, latency"]:::device
        F["electrical behaviour"]:::device
        D ~~~ E ~~~ F
    end
```

The simulator runs the same fw-core code as the firmware. The protocol,
the stream rules, faults, stop groups, the device's thermal rules and the
driver gate are therefore one piece of code in both, and a test of one is
a test of the other.

What the simulator cannot show is the chip-specific code in
`fw/kiseki-fw-stm32` and `fw/kiseki-fw-rp`, and anything about real time:
how long the motion tick takes on a Cortex-M0+, how wide a step pulse is,
how late the host's relay answers. Those are the business of the hardware
tests ([below](#hardware-tests)).

## The simulator

Code: [`crates/kiseki-sim`](../../crates/kiseki-sim/src/lib.rs).

A *simulated device* is fw-core's split contexts, `MotionCtx` and
`LinkCtx`, run as the firmware runs them, with simulated hardware behind
the HAL traits. Each part of the hardware is modelled only as far as the
device logic can observe it:

| part | what it models | where |
|---|---|---|
| clock | a tick counter that drifts on purpose (75 ppm by default) and starts near the 32-bit wrap (`0xC000_0000`) | `SimConfig` |
| step output | steps counted per motor, optionally every step recorded with its tick, a step limit enforced | `lib.rs` |
| precise step output | the firmware's own `precise-ring` and `precise-dma` mechanisms from `kiseki-fw-support`, run against a simulated timer, recording a device tick per step | `timed.rs`, `precise_dma.rs` |
| inputs | digital inputs set by the test, or by the simulated toolhead position | `lib.rs` |
| TMC2209 | a register file per motor on the UART, with faults: no reply, reset, bad CRC | `tmc.rs` |
| TMC5160 | the SPI datagrams with their pipelined replies and status byte, with faults | `tmc5160.rs` |
| thermal | a plant per heater (block and sensor; optionally metal that soaks up heat), with sensor faults | `thermal.rs` |
| eddy probe | an LDC1612 whose frequency follows the height | `eddy_probe.rs` |
| accelerometer | an ADXL345 or a LIS2DW12 (see below) | `accel.rs` |
| transmit queue | the firmware's bounded queue and how fast it drains (`SimTx`): datagrams per motion tick for USB, or frames at a CAN bit rate | `lib.rs` |
| CAN port | discovery and node-id handling as the CAN firmware does it | `can.rs` |

By default a simulated device has a 10 MHz device tick, a 20 kHz motion
tick, 3 motors and a segment queue of 127 per motor (`SIM_QUEUE`). A
simulated printer (`kiseki_machine::sim`) gives each device its image's
depth from the board's chip (`ChipFamily::segment_queue_depth`: 64,
`SIM_QUEUE_SHALLOW`, on an STM32F103); a machine test puts every device
at 64 with `SimOptions::queue_depth`. A simulated device sends
everything at once. A test that needs the firmware's bounded
transmit queue sets `SimConfig::tx`, for example to `SimTx::FIRMWARE`
(8 datagrams, one sent per motion tick). `SimResources::from_board`
takes the motors, inputs, motion tick and board hash from a board file
instead, which is how a simulated printer comes to match its config.

The accelerometer model is the most detailed. It runs on its own
oscillator with a rate error (+0.7 % by default). Each sample is the mean
acceleration of the point it is attached to over the sample period,
rotated by the mounting, with gravity, Gaussian noise of 4 mg rms,
quantisation at the full-resolution scale and the range limit applied. A
32-entry FIFO keeps the newest samples and reports an overflow. The
LIS2DW12 variant adds its 14-bit left-justified readings and the three
samples it drops after a start. Faults cover a missing chip, a wrong id, a
bus error and a stuck sensor, and a truth log records what each sample
should have been. The register constants come from `kiseki_proto::adxl345`
and `kiseki_proto::lis2dw12`, which cite their datasheets.

### Running a simulated device

A simulated device runs in one of two ways.

**On a thread, in real time** (`spawn`, `spawn_can`, `spawn_pty`). The
device sits behind a real link: an in-memory link, a pty with the serial
framing, or SocketCAN. The `ks-sim` program uses this, and so does
`ks-printer` with `--sim-realtime`. The thread services the device
about every 20 µs. When it was starved for longer than a motion tick, it
first runs each missed tick with the device clock held at that tick's
scheduled time, as the virtual-time device would, and only then handles
the next datagram.
It catches up at most 4000 ticks per pass (`CATCH_UP_TICKS`).

**As events in a virtual-time world** (`spawn_virtual`,
`spawn_can_virtual`). Each motion tick and each link delivery is a
callback scheduled on the world's clock. Nothing depends on how fast the
PC is.

A test can disturb a running device through its `SimHandle`:

* `starve_motion(period, held)` holds the motion tick off for `held` of
  every `period` device ticks, in either mode, to produce late ticks.
* `freeze_clock` stops the tick counter, as a stalled timer would; the
  real-time catch-up does not run while it is frozen.
* `reboot` resets the simulated chip. Every fw-core context starts afresh
  on the same link at the next pass. The tick counter keeps counting and
  the simulated peripheral chips keep their state, which a real reset
  would not do.

### Scheduling the cores

The firmware runs M and H in interrupts and L in thread mode, so on a
real chip L can be interrupted between any two of its steps.
`SimConfig::schedule` chooses how faithfully the simulator reproduces
that:

* `SimSchedule::Firmware`, the default, handles each request as it
  arrives, then runs one motion tick, and lets every exchange between the
  cores settle in between.
* `SimSchedule::Interleaved { seed, max_lag }` runs the cores one at a
  time in a seeded pseudo-random order that a preemptive firmware could
  produce. A request may land before M, between M and H, or after H, and
  H's chores and L's transmit work may run up to `max_lag` motion ticks
  late. Nothing settles in between.

### The simulated printer

`kiseki_machine::sim::SimPrinter`, behind the `sim` feature of
`kiseki-machine`, builds a simulated device for every device of a printer
config. It connects the simulated toolhead position to the endstop
inputs and the probe, and can model a tilted or uneven bed. This is what
`ks-printer serve --sim` runs. `SimOptions` holds the per-test choices:
the clock, link delays and jitter, drift per device, which steps and
segments to record, and so on.

For a config with an `accelerometer`, and only in virtual time,
`SimPrinter` also runs a *mechanical plant* (`kiseki_machine::sim::plant`,
`SimOptions::plant`). Every 50 µs it reads the steps each device has
emitted, takes the commanded toolhead position through the kinematics,
and advances a linear model of the frame by one step. The model is solved
exactly: relative to the command it moves freely within a step, so one
step is a multiplication by `exp(A h)`, computed once. The model is either
one mode per axis (the default is X at 48 Hz with damping ratio 0.08 and
Y at 37 Hz with 0.12), or two masses in a chain, carriage and toolhead,
whose modes follow from the eigenvalues. Either can add a CoreXY cross
term, a fraction of the X motion seen by the sensor in Y. The simulated
accelerometer reads the plant's velocity history.

A motor can be given a *periodic position error*
(`kiseki_machine::sim::rotor`, `SimOptions::rotor_errors`, or
`--sim-rotor-error`). By default there is none, and nothing of the model
runs. With one, the plant is driven to

`stepped position + sum over h of A_h(v) sin(h θ + φ_h(v))`

where θ is the electrical angle, one turn per four full steps, and `v` is
the motor's mean speed over one such turn. Only the plant sees the error. The steps, endstops,
probes and `SimPrinter::motor_mm` do not.

* **Tables.** Each harmonic has a table of amplitude and phase over speed
  for each direction of rotation. Values are linear between the points and
  held above the last. Below the first point the phase is held and the
  amplitude falls smoothly to 0 at rest, so a motor at rest has no error
  and does not shake. Phases are numbers and do not wrap: from 350 to 10
  degrees the phase goes back through 180, from 350 to 370 it goes on.
* **Speed.** The tables are read at the mean speed over the last electrical
  cycle, because the ripple belongs to how fast the motor turns. A stage
  that corrects the error changes the speed within every cycle, but not the
  time a cycle takes, so it does not change the error it corrects. A mean
  lags in a ramp, so half the change of speed over the cycle is added to
  it. This makes it exact at a constant acceleration, also at a start, a
  stop and a turn. Where the acceleration changes, it is off for one cycle,
  by at most an eighth of the change of speed in a cycle. In the first
  cycle after a start or a turn the mean covers only the way since then,
  and a correction's ripple counts in part. With tables that change
  steeply with the speed, a perfect correction therefore leaves a sixth to
  a third of the ripple in the cycles in which the speed changes and in
  those first cycles. That rest comes from the model, not from the
  correction, so judge a correction where the speed is steady. A ripple
  that takes the speed below a tenth of the mean ends the averaging: at
  steady speed a correction does so when the sum of harmonic times
  amplitude is above about a seventh of the cycle's length (115 µm at
  0.8 mm per cycle, 57 µm at the 0.4 mm of a 0.9 degree motor).
* **Direction.** The tables are in the motor's own terms: `up` is the
  direction in which `MSCNT` counts up, and a positive error is further
  that way. `invert-direction` turns the motor round in the printer, and
  its table with it.
* **Angle.** θ is the simulated driver's `MSCNT` × 2π / 1024. It advances
  by the `mres` the chip holds, so changed microsteps change it as they do
  in the chip. A driver without registers counts with the config's
  microsteps.
* **Start of the counter.** `SimOptions::mscnt`, or `--sim-mscnt`, says
  where a motor's counter stands when the simulation starts. The default is
  0. A real driver keeps its counter as long as it has its supply, so after
  a restart of the board or the host it stands anywhere. A release of the
  motors and a reboot of the device leave the counter, and a power cycle of
  the driver sets it to 0. With the default, `MSCNT` always agrees with the
  steps counted since the start, and a correction that never reads it seems
  to work. Test one with another start value, best a multiple of what one
  microstep counts, since the first step moves any other value to the
  nearest one (405 becomes 400 at 16 microsteps).
* **Between steps.** The steps of a motion tick come out together, so an
  angle taken from the counter alone would jump, and the jumps would beat
  with the tick. The model adds the part of a step that the device's
  evaluator is away from the count (`kiseki_sim::RotorView`). At rest the
  angle is the counter's.
* **Timed step outputs.** The simulated position gets their steps once per
  motion tick. As soon as one motor has an error, the plant gets each step
  of every motor that moves the toolhead when it is on the pin instead. If
  only the motor with the error did, the two belts of a CoreXY would come
  apart within each tick and shake the other axis.

The staircase of the steps themselves stays in the reading, and an offset
stage can cancel the error only as finely as whole microsteps allow.

The model is no proof that a correction works on a printer. A real motor
does these things that it leaves out:

* **Rotor inertia.** The rotor is a mass on the spring of the magnetic
  field. It does not follow an offset one to one, and least of all near its
  resonance. In the model an offset and the error take the same path, so
  an offset of the same size always cancels the error.
* **Load angle.** The rotor lags behind the field by an angle that changes
  with acceleration, friction and belt load, and the ripple changes with
  it.
* **Current, temperature and chopper mode.** They change the amplitudes
  and phases. The model's tables stay as they are given.
* **Driver interpolation.** With `interpolate` the driver spreads each step
  over the time to the next one, up to one microstep late. The model moves
  the motor when the step is on the pin.
* **An error at rest.** A real motor also stands beside its step. The
  model's error is 0 there.
* **Lost steps.** The model's motor never slips against its counter.
* **The sensor's filter.** The simulated accelerometer averages over one
  sample and has no other filter. A line above half the sample rate comes
  back at a lower frequency almost as strong as it was.

The plant exists to judge the resonance analysis. It shares no code with
the analysis and is not built from any frequency-response formula, so an
analysis that finds the plant's modes has found something real. A config
without an accelerometer runs no plant and no sensor.

## End-to-end tests in virtual time

A test that runs the host against simulated devices creates its own
virtual world and builds everything from its clock:

```rust
let clock = kiseki_time::World::new(seed);          // one world per test
let (host_end, dev_end) = kiseki_link::vlink::link_pair(&clock, 255, seed);
let sim = kiseki_sim::spawn_virtual(dev_end, SimConfig::default());
let mut client = kiseki_host::Client::new(host_end);
```

Machine-level tests use the helpers in `crates/kiseki-machine/tests/common`:
`config` loads one of the example printer configs, `sim_opts` gives
`SimOptions` on a fresh world, and `bring_up` returns a running `Machine`
with its `SimPrinter`.

Because every wait goes through the world's clock, three properties hold.

* **Tests are deterministic.**
  `crates/kiseki-machine/tests/integration/determinism.rs` runs one
  scenario three times, once with random real delays injected at every
  hand-off between threads (`World::set_perturbation`), and requires the
  traces to be identical bit for bit.
* **Bounds are exact.** A test derives each bound from the drift, delay
  and jitter it injected, never from a margin for the OS scheduler.
* **A hang is a failure with a message**, not a test run that never ends
  (below).

### Writing one

* A machine test passes `SimOptions { clock: Some(World::new(1)), .. }`;
  `sim_opts` does this. `delay`, `delay_up` (for an asymmetric link) and
  `jitter` disturb the links, seeded by `seed`. `record_steps` keeps every
  step for the test to inspect.
* A host test makes its links with `kiseki_link::vlink::link_pair(&clock,
  mtu, seed)`, or with `vlink::can_pair` under `CanLink::with_clock`, and
  its devices with `kiseki_sim::spawn_virtual`.
* The test waits on an explicit clock: `clock.sleep`, `clock.now()`,
  `clock.elapsed(t)`, or `m.clock()` in a machine test. There is no
  ambient `kiseki_time::now` or `sleep`, and clippy refuses the standard
  library's clocks and sleeps in host code.
* Extra threads are started with `clock.spawn(name, ..)`, or
  `clock.spawn_daemon(name, ..)` for a periodic housekeeping loop. Inside
  `std::thread::scope`, use `clock.spawn_scoped(s, name, ..)` and join
  before the scope ends.
* A link wrapper of your own must forward `BlockingLink::clock`.
  `Hub::attach` refuses a link on another clock with
  `HostError::ClockMismatch`.
* A virtual-time test never needs to run serially, and never retries.

### How a broken world fails

A virtual world fails fast instead of hanging. The mechanism is described
in `docs/host-architecture.md`, "Time"; what a test author sees is this.

* **Deadlock.** When every participant other than a daemon is blocked
  without a deadline, the world is deadlocked. If nothing is scheduled it
  says so at once. If only callbacks and daemons keep running, it says so
  after the stall limit, 60 s of virtual time by default
  (`World::set_stall_limit`). Every participant then panics with
  `virtual world deadlocked: ...`, followed by each thread's name, what it
  waits for, its source location and its deadline.
* **A panicking callback** poisons the world, and every participant fails.
* **Real blocking.** A participant that holds the run token for 30 s of
  real time trips the watchdog (`World::set_watchdog`). The usual causes
  are a real sleep, real I/O, or a deadlock on a `std` mutex.
* **A time budget.** `World::set_time_budget` caps the virtual time a
  test may use.

The tests of these failures in `kiseki-time` run the broken world on a
helper thread under a real-time limit.

A test that leaves a participant running when it returns (an object
dropped on a side thread, say) ends the world under that thread: it
unwinds, and the waits of the destructors that run then end at once
instead of panicking again. Such a drop finishes early, so a test that
wants all of it waits for the thread.

### What virtual time cannot test

In virtual time the host takes no time to think. A host too slow to feed
a stream, a start lead too short because processing took real time, and
relay latency that depends on the OS scheduler cannot happen in any
virtual test. Only the real-time tests exercise them.

### Real-time tests

Some tests run in real time on purpose, because they are about real
threads or real file descriptors:

* the serial link and the relay over ptys (`kiseki-host`
  `tests/serial_pty.rs`, `tests/triggered_links.rs`);
* two whole-machine runs (`kiseki-machine` `tests/realtime.rs`);
* the daemon binary over a pty (`kiseki-printer` `tests/real_device.rs`,
  `ownership.rs`, `signal.rs`, `oneshot_bin.rs`);
* the client binary against a daemon (`kiseki-cli` `tests/client_bin.rs`);
* the flash tool against simulated bootloaders over ptys (`kiseki-flash`
  `tests/`).

A real-time test file allows the clock lint with
`#![allow(clippy::disallowed_methods)]`. The real-time machine tests retry
an operation that the clock policy refused ("try again") once a second for
at most a minute per test, as a real caller would: a starved host takes
late clock samples, and the model recovers when the load lets up. The limit
itself is the production one, and any other error fails the test at once.
So they catch a clock model that never becomes good, but not one that
converges slowly or is good only now and then.

nextest runs most of these tests one at a time among themselves: they are
the `realtime` test group in `.config/nextest.toml`. That does not keep
them apart from the rest of the parallel suite. The tests that assert an
absolute wall-clock bound, a few milliseconds of scheduling, do fail
under that load, so they run in a separate *serial step*: the nextest
profile `realtime`, run as `cargo test-realtime`, one test at a time with
nothing else of the suite running. Every test of the serial step runs
under `scripts/realtime-lock.sh`, a machine-wide lock per user, so two
serial steps started from different workspaces do not overlap either. The
serial step holds:

* `kiseki-machine` `tests/realtime.rs`, both tests;
* `kiseki-printer` `tests/real_device.rs`;
* two tests of `kiseki-host` `tests/triggered_links.rs`,
  `pty_to_pty_clean_trigger` and
  `pty_stalled_motor_link_does_not_delay_the_healthy_one`.

`triggered_links.rs` also has `#[ignore]`d real-time variants of logic
that is covered in virtual time. One of them,
`pty_relay_latency_distribution`, is the only measurement of the real
relay's latency distribution:

```sh
cargo test --release -p kiseki-host --test triggered_links \
    pty_relay_latency_distribution -- --ignored --nocapture
```

### Where the tests are

| area | where |
|---|---|
| evaluator: the loop against the closed form, error bounds, a frozen reference | `crates/kiseki-motion-eval/src/lib.rs`, `src/reference.rs`, `tests/prop.rs` |
| protocol: key uniqueness, sizes, the schema hash | `crates/kiseki-proto/src/lib.rs` |
| framing with loss and duplication | `crates/kiseki-link/src/can.rs`, `src/cobs.rs`, `tests/` |
| device logic, by subject | `crates/kiseki-fw-core/src/tests*.rs` |
| the host with one or two simulated devices | `crates/kiseki-host/tests/` (`e2e.rs`, `triggered.rs`, `thermal.rs`, `tmc.rs`, `can_discovery.rs`, `host_loss.rs`, `tick_overrun.rs`, and others) |
| whole simulated printers | `crates/kiseki-machine/tests/integration/`, one module per subject (bring-up, planner, lookahead, homing, probing, Z tilt, mesh, thermal, telemetry, the accelerometer against the plant in `accel.rs`, and others) |
| G-code and print jobs | `crates/kiseki-gcode/tests/` |
| the daemon | `crates/kiseki-printer/tests/` ([chapter 9](09-host.md)) |
| the client | `crates/kiseki-cli/src/tests_client.rs`, `crates/kiseki-cli/tests/client_bin.rs` |
| the firmware build tool, including every test config's options pinned in `tests/test-configs.pinned` | `crates/kiseki-fwbuild/tests/` |
| config and board loaders | `crates/kiseki-config/tests/`, `crates/kiseki-board/src/tests.rs` |
| the flash step: flow, refusals, identity rules, faults at each stage, interruptions | `crates/kiseki-flash/src/tests*.rs` and `src/picoboot/`, in virtual time against simulated bootloaders; `crates/kiseki-flash/tests/` runs the tool end to end against fakes over ptys |
| UF2 and ELF handling, including hostile input | `crates/kiseki-uf2/src/lib.rs` |
| firmware support code | `fw/kiseki-fw-support/src/`, unit tests in each module |
| the virtual-time scheduler: sleeps, interleaving with perturbation, fail-fast worlds | `crates/kiseki-time/src/lib.rs` |
| the API fixture the web front end's types are checked against (`KISEKI_UPDATE_FIXTURE=1` rewrites it) | `crates/kiseki-api/tests/fixture.rs` |
| the installer, end to end against small fake release packages, with a fake `systemctl` and `rustup` and `HOME` in a scratch directory; run by hand, not by the checks | `scripts/test-install.sh` |

In `kiseki-machine`, `kiseki-gcode` and `kiseki-printer` the test files
are modules of one test binary, `integration`, so a nextest filter names
them as `binary(integration) & test(/^thermal::/)`.

No test touches a real device.

### Kinematics golden tests

`crates/kiseki-machine/tests/integration/kin_golden.rs` pins the motion
output of six simulated jobs in virtual time, so that a change to the
kinematics or the planner cannot alter what the motors do without
someone noticing:

* the Ender 3, cartesian: homing, `move_to`, `force_move`, and a shaped
  print with pressure advance;
* the Trident, CoreXY with three Z motors: sensorless homing and Z tilt;
* the Trident with a bed mesh and a shaped print with pressure advance
  under it;
* the Trident with its limits made to bind, a homing that backs off on
  both belts, and a CoreXY `force_move`;
* the eddy Trident: eddy Z homing, a guarded probe, and a probe that the
  travel guard stops;
* a four-Z CoreXY with an accelerometer: a resonance excitation.

For each device and motor the test pins every segment request the
simulated device received, with each stream's start tick, as a count and
an FNV-1a digest of their debug text with a checkpoint every 16 entries.
It also pins the TMC2209 register writes per chip, and the reports and
final positions of the machine, the status and the telemetry (each `f64`
by `to_bits`). A further test pins both position maps and the motor
shares bit for bit.

Each job runs twice, the second time with random real yields at every
hand-off between threads, and the two runs must agree. A failure names
the fixture, device and motor and the first divergence, and dumps every
stream under `target/tmp/kin-golden/` so that you can diff it against the
same dump from `main`. Run with `KISEKI_GOLDEN_PRINT=1` and `--no-capture`
to print new constants.

Re-record the constants only for an intended change of motion output,
and give the reason in the commit. Never re-record them to make a
kinematics change pass. The jobs read `trident-manta-ebb36.kdl`, the
Ender 3 fixture and configs under `configs/sim/`, so a change to one of
those configs moves the constants too; re-record them in the commit that
changes the config.

### The test-only kinematics

Some host code must cope with kinematics that no cartesian or CoreXY
printer has: a point the machine cannot reach, no toolhead position at
all, no constant motor share along an axis, homing in motor space, no
exact map. `kiseki_config::kinematics::testing` provides a kinematics that
answers in each of these ways on demand. A test installs it on a loaded
config:

```rust
use kiseki_config::kinematics::testing::{Region, Switch, TestOptions, install};
let sw = Switch::new();
let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
install(&mut cfg, TestOptions {
    reach: Some(Region { centre: [60.0, 150.0], radius: 10.0, keep_out: true }),
    no_position: Some(sw.clone()),     // sw.set(true): no position from now on
    ..Default::default()
});
```

The motor rows come from the config's steppers. Every option is off by
default, and with all of them off the variant behaves exactly as the
linear kinematics. The options, documented on `TestOptions`, are:

| option | effect |
|---|---|
| `warp` | no exact map; bring-up refuses it |
| `reach` | a disc the machine reaches, or one it does not (`keep_out`) |
| `blind` | no position while a motor's travel is inside a band; `(i, -inf, 1.0)` on every motor of a printer that homes to 0 gives no position until every axis is homed |
| `no_position` | a `Switch` the test can set at any moment |
| `varying` | no constant share along an axis |
| `spread`, `worst_extra` | wider shares |
| `motors_homing` | homing in motor space (`HomeKind::Motors`) |
| `gate` | a `Switch` that turns `varying` and `motors_homing` on once the printer has homed |

The variant keeps the exact map wherever it offers one, so the
simulator's physics, which runs on `linear()`, agrees with the host.

The test kinematics exists only in test builds. The `test-kinematics`
feature of `kiseki-config` is turned on by the dev-dependencies of
`kiseki-config`, `kiseki-machine`, `kiseki-gcode` and `kiseki-printer`,
and never by a normal or release build, nor by the `sim` feature. Its
config names, such as `kinematics "test-warp"` and
`kinematics "test-varying-x"`, parse only there. Even the `ks-printer`
binary of a workspace test build lacks it, because another workspace
member depends on `kiseki-printer` normally, so test it in process. It
is used by the `kin_nonlinear.rs` tests of `kiseki-machine`,
`kiseki-gcode` and `kiseki-printer`.

## Schedule and interleaving tests

The lock-free exchanges between the cores ([chapter
5](05-firmware-architecture.md)) must hold whatever order the cores run
in. Three layers of tests check them:

| layer | what it does | where |
|---|---|---|
| cores one at a time | drives the three cores in hand-written adversarial orders through `Device::run_m`, `run_h` and `run_l_*`, which exist only in test builds: ring edges, stop epochs, the lock-out re-send, bounded drain, starved link work | `crates/kiseki-fw-core/src/tests_schedule.rs`, `schedule.rs` |
| preemption inside L | L calls `preempt::point` after each announcement it makes and between the steps of its transmit path; a test runs the interrupt's work at exactly the point it chooses. Outside tests the hook is empty | `crates/kiseki-fw-core/src/tests_ctx_schedule.rs`, `preempt.rs` |
| the whole stack, interleaved | end-to-end streaming with `SimSchedule::Interleaved` | `crates/kiseki-host/tests/e2e.rs` |

## Miri

The device crates allow `unsafe` where it is necessary (the register is
in [chapter 5](05-firmware-architecture.md) and `docs/decisions.md`). In
that code the compiler no longer rules out undefined behaviour, so the
modules that contain `unsafe` or directly support it run under Miri. Miri
is the only check that needs the nightly toolchain
(`rustup +nightly component add miri`).

`scripts/check-miri.sh` runs, among others, these two commands:

```sh
(cd fw && CARGO_TARGET_DIR=$HOME/.cache/kiseki-miri cargo +nightly miri test \
    -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu -- \
    log_ring spsc irq_cell mailbox step_event_ring::tests::ring_)
cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule
```

The first covers the logger ring, the SPSC rings, the motion interrupt's
`IrqCell`, the statistics mailbox and the step event ring. The second
covers the fw-core code that uses them. When you add a module with
`unsafe`, add it to the filter in the script.

Miri runs only at the landing gate, as its `miri` word. The gate refuses
to land a branch that touches what Miri covers (`MIRI_PATHS` in
`scripts/landing_gate.py`) unless `miri` is given, or `skip-miri` on the
owner's word.

## Guards on the firmware image

Some properties of the firmware can be checked on the built image, with
no board. `scripts/check-fw.sh` runs these guards on each image it
builds.

**The tick-code guard.**
[`fw/check-tick-code.sh`](../../fw/check-tick-code.sh) disassembles an
image and fails if a function of the motion tick (`motion::run_chore`,
`start_segment`, `segment_done`, `SysTick`, `BoardHal::emit_pending`,
`pulse_run_one`, and the step-output variants' own functions) calls a
wide-arithmetic helper beyond its listed exceptions, or grows beyond its
instruction bound. Wide arithmetic here means a 64-bit multiply or divide,
a 32-bit divide (40 cycles or more on the Cortex-M0+) or a 128-bit
helper. It runs on every test config whose header has `tick-code`: the
SKR images, some EBB36 images and the Sovol Zero toolhead (STM32F103)
images, not the H7 or RP2040 images. It sees only the listed functions,
not what they call. To change a bound, edit the check list in the script
in the same change that grew the code, and give the reason in the commit.

By hand, build the image and give the guard its ELF, whose path is the
`elf:` line of `cargo fw plan`:

```sh
cargo fw build --test-config fw/test-configs/skr.kdl
fw/check-tick-code.sh fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32
```

**The size budget.** The link fails when an image uses more than its
share of its flash region ([chapter 11](11-build-system.md)).

**The stack guards.** On the STM32F103 the stack sits below the statics,
so an overflow faults instead of corrupting data.
`fw/check-stack-frames.sh` runs inside `cargo fw build` on those images
and fails the build when a stack frame is over its budget.
`fw/check-boot-stack.sh` checks the deepest call chain at boot against
the image's stack.

**The H7 RAM placement guard.** `fw/check-h7-ram.sh` checks that the
stack and the motion statics, and nothing else, are in the H7's DTCM,
where no DMA can reach.

**The RP2040 SRAM placement guard.** `fw/check-rp-ram.sh` checks that an
RP2040 image leaves only its boot path in flash (no other function, no
read-only data, no branch or function pointer from the SRAM image into
flash) and that its stack starts the SRAM, right below the image. In an
image with motors it also checks the step pulse wait: the loop the
pulse-width argument assumes (`docs/rp2040.md` "Step pulse timing").

## The bench image

The cargo feature `bench-stream` builds an image for measuring the motion
tick on a real board, with motors streaming and nothing able to move.
The driver ENABLE pins are never driven active, there is no traffic on
the driver bus, and heater and PWM output pins are never written.
Everything else is the normal image: the evaluator, the queues, credit,
real STEP and DIR writes, the thermal chore and the overrun guard.

`ks-device tick-bench` drives the image through several load profiles
and reads the device's own tick statistics. With `--sim` the same command
runs against a simulated bench device; that checks the tool and measures
nothing.

`bench-lean` compiles out most of the per-tick statistics, to measure
what the instrumentation costs, and `tick-profile` adds the cost of each
phase to the log. `fw/README.md`, "Bench image", has the details.

## Hardware tests

Every test that needs real hardware is an issue in the project's tracker,
titled `hwtest NNN: ...` with the label `hwtest`. It names the
equipment, the commands, the expected results, the recorded results and
the implementation issue it checks. Nothing has run on hardware unless its
hwtest issue says so. Whenever the firmware gains something only hardware
can confirm, a hwtest issue is added.
[`docs/hardware-test-queue.md`](../hardware-test-queue.md), "How hwtest
issues work", has the rules and the common setup, and
[chapter 12](12-status.md) summarises where things stand.

## Running the checks

Every check run goes through `scripts/landing-gate.sh`. It runs one check
run at a time on the machine, under one lock that it waits for, and a
waiting landing goes first. It keeps a record of every run in
`~/.local/state/kiseki/gate-runs.jsonl`. `scripts/landing-gate.sh --help` lists its
words, and [`docs/development.md`](../development.md), "Checks", explains
each part. There are three kinds of run.

A *validation run* is the gate without `land`, run on your own work. By
default it runs `scripts/check-fw-config.sh`, which resolves every board,
printer config device and build option with `cargo fw plan`, and
`scripts/check-host.sh`, which runs fmt, clippy, the device crates'
no_std build, `cargo test-quick` and the doc-tests. Add the words `fw`
and `web` when the change touches what they build. `affected` limits the
host tests to those selected by change: the crates the branch changed
and their dependents, less the sweeps whose inputs did not change.

The *landing gate* is the run with `land`, once, on the finished result;
it rebases the branch onto the current `main` if needed. It runs `cargo test-gate` in place of
`cargo test-quick`, then the serial step `cargo test-realtime` on its
own, both on the tests selected by change (the serial step is skipped
when the selection holds none of its tests; `full` runs every test),
and the firmware, web and Miri checks its words name, side by side with
the host tests. A change of comments only runs the static checks and the
everyday tests instead. When
everything has passed it advances `main` while still holding the lock.

A *documentation landing* is the run with `docs-land` alone, for a branch
that changes only regular `*.md` files, or `*.txt` files outside
`crates/`, `fw/`, `web/`, `data/` and `.config/`. It checks that, runs no check part,
and advances `main` as the landing gate does.

The three test commands are cargo aliases in `.cargo/config.toml`, each a
nextest profile in `.config/nextest.toml`:

| alias | profile | runs |
|---|---|---|
| `cargo test-quick` | `default` | every test except the slow ones and the serial step's |
| `cargo test-gate` | `gate` | every test except the serial step's |
| `cargo test-realtime` | `realtime` | only the serial step, one test at a time |

The slow tests are listed in `.config/nextest.toml` and in
`docs/development.md`, "Slow tests". A task that touches the area of a
slow test runs that test itself, with `--profile gate`. A new test that
takes 10 s or more joins the list.

To iterate on one piece before a gate run:

| what | command |
|---|---|
| one crate or test binary | `cargo test-quick -E 'package(kiseki-host) & binary(e2e)'`; add `--profile gate` for a slow test, `--profile realtime` for one of the serial step's. Do not use `-p`, which builds a second copy of the dependencies |
| one module of an `integration` binary | `cargo test-quick -E 'package(kiseki-machine) & binary(integration) & test(/^thermal::/)'` |
| one test again | `cargo nextest run -E 'test(=name)'` |
| the firmware support tests | `(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)` |
| one firmware image | `cargo fw build --test-config fw/test-configs/<name>.kdl` |
| one build plan | `cargo fw plan --board <board>` or `cargo fw plan --config <config> --device <name>` ([chapter 11](11-build-system.md)) |

Tests that need a virtual CAN interface (`vcan0`) skip themselves when
it is absent.

Run each check once. Iterate on one crate or test until it passes, then
do one gate run. A timeout is a failure to diagnose, not a reason to run
again.

## Invariants

| invariant | why |
|---|---|
| fw-core has no chip dependency | the simulator and the firmware must run the same logic |
| every end-to-end test builds from its own `World` | tests run in parallel and must not share time |
| a test's bound is derived from what it injected | a margin for the scheduler hides regressions |
| the tick's functions call no unlisted wide-arithmetic helper | the tick's cost on a Cortex-M0+ |
| every hardware-dependent claim has a hwtest issue | so that "tested" always means what it says |
