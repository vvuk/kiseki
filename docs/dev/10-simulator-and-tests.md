# 10. Simulator and tests

Almost everything in Kiseki is tested without hardware. Two things make
that possible. The device logic (`kiseki-fw-core`) is independent of any
chip and runs unchanged in a simulator, and the host takes time from a
clock that can be virtual.

This chapter describes the simulator, how the tests are built, the checks
that guard the firmware, and how to run each of them.

The reference is [`docs/development.md`](../development.md). The check
commands are the scripts `scripts/check-*.sh` and
`scripts/landing-gate.sh` (table in `AGENTS.md` "Checks").

## What is and is not covered

```mermaid
flowchart TB
    subgraph T["Tested on a PC"]
        A["fw-core: all device logic"]:::device
        B["fw-support: step pulses,<br/>rings, guards, tables"]:::device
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

The simulator runs the same fw-core code as the firmware. Protocol
behaviour, stream rules, faults, stop groups, thermal rules and the driver
gate are therefore the same code in both.

The simulator cannot show anything about the chip-specific firmware crates
(`fw/kiseki-fw-stm32`, `fw/kiseki-fw-rp`) or about real time. Those are
covered by the hardware tests described
[below](#the-hardware-test-queue).

## The simulator

Code: [`crates/kiseki-sim/src/lib.rs`](../../crates/kiseki-sim/src/lib.rs).

A simulated device is fw-core's split contexts (`MotionCtx` and `LinkCtx`,
as the firmware runs them) plus simulated hardware behind the HAL traits:

| part | what it models | where |
|---|---|---|
| clock | a tick counter that deliberately drifts (75 ppm by default) and starts close to the 32-bit wrap | `SimConfig` |
| step output | counts steps per motor, can record every step with its tick, and enforces a step limit; burst or timed steps | `lib.rs`, `timed.rs` |
| inputs | digital inputs driven by the test or by the simulated toolhead position | `lib.rs` |
| TMC2209s | a register file per motor with fault injection (no reply, reset, bad CRC) | `tmc.rs` |
| thermal | a first-order plant per heater, with sensor fault injection | `thermal.rs` |
| eddy probe | an LDC1612 with a frequency-against-height model | `eddy_probe.rs` |
| accelerometer | an ADXL345 or a LIS2DW12 (`SimConfig::accel`, `SimAccelSpec::chip`, the board's kind: id, rates, 14-bit left-justified readings and 3 dropped start samples for the LIS2DW12): its own oscillator with a rate error (+0.7 % by default), the mean acceleration of its attachment over each sample period from a velocity source, mounting rotation, gravity, Gaussian noise (4 mg rms), quantisation at the full-resolution scale, range clamp, a 32-entry FIFO keeping the newest (a poll that finds it full reports the overflow), faults (missing, wrong id, bus error, stuck) and a truth log per sample; the device's accelerometer task polls it every 8 nominal periods and flushes batches in the eddy probe's flush slot. Constants from `kiseki_proto::adxl345` (datasheet Rev. 0) and `kiseki_proto::lis2dw12` (DS11811 Rev 9) | `accel.rs` |
| transmit queue | the firmware's bounded queue and its drain rate (`SimTx`): datagrams per motion tick (the USB model), or the CAN path at a bit rate (`SimTx::can_bit_rate`, `SimTx::firmware_can`: one frame in flight, 135 bits and two frame times per frame, an idle bus) | `lib.rs` |
| CAN port | discovery and node id handling as CAN firmware does it | `can.rs` |

By default a simulated device has a 10 MHz device tick, a 20 kHz motion
tick, 3 motors and a queue depth of 64. `SimResources::from_board` takes
the motors, inputs, motion tick and board hash from a board file instead.
That is how a simulated printer matches its config.

A simulated device runs in one of two ways:

* **on a thread in real time** (`spawn`, `spawn_can`, `spawn_pty`), behind any link: an
  in-memory link, a pty with the serial framing, or SocketCAN. The
  `ks-sim` binary does this. The loop services the device every pass
  (about every 20 µs); when the thread was starved for more than a motion
  tick, it first runs each missed motion tick with the device clock held
  at that tick's scheduled time, as the virtual-time device runs them,
  then handles the datagram and services at real time (K-793: a late pass
  hit the catch-up cap and left the steps behind the clock the endstops
  are read on). At most 4000 missed ticks per pass; not while the clock
  is frozen (`freeze_clock` models a stalled timer, which jumps).
  `SimHandle::starve_motion(period, held)` holds the motion tick off for
  `held` of every `period` device ticks, in either mode, to test late
  motion ticks.
* **as events in a virtual-time world** (`spawn_virtual`, `spawn_can_virtual`): each motion tick
  and each link delivery is a scheduled callback.

`kiseki_machine::sim::SimPrinter` (feature `sim`) builds every device of a
printer config, connects simulated toolhead position to the endstop inputs
and the probe, and optionally models a tilted or uneven bed. This is what
`ks-printer serve --sim` uses.

For a config with an `accelerometer`, and in virtual time only,
`SimPrinter` also runs the **mechanical plant**
(`kiseki_machine::sim::plant`, `SimOptions::plant`): an event of the
world every 50 µs reads every device's emitted steps, takes the commanded
toolhead through the kinematics, and advances a linear system by its exact
one-step solution (`exp(A h)` in coordinates relative to the command, which
is linear within a step): one mode per axis (the default, X 48 Hz zeta 0.08,
Y 37 Hz zeta 0.12), two masses in a chain (true modes from the eigenvalues),
or either with a CoreXY cross term (a fraction of X at the sensor in Y). The
accelerometer reads the plant's velocity history. The plant is the
independent reference for the resonance analysis: it shares no code with
it and is not built from a frequency response. A config without an
accelerometer runs no plant and no sensor (the device holds no stream
state either).

`SimHandle::reboot` resets a simulated chip: every fw-core context starts
afresh on the same link at the next run (the tick counter keeps counting
and the peripheral chips keep their state: a simplification).

### Scheduling the cores

`SimConfig::schedule` selects how the simulated device runs its three cores:

* `SimSchedule::Firmware` (default): each request is handled on arrival, then
  one motion tick, with every exchange settled in between.
* `SimSchedule::Interleaved { seed, max_lag }`: the cores run one at a time
  in a seeded pseudo-random order that a preemptive firmware could produce.
  Requests land before M, between M and H, or after H; H's chores and L's
  transmit work run late by up to `max_lag` ticks.

## End-to-end tests in virtual time

A test creates its own world and builds everything from it:

```rust
let clock = kiseki_time::World::new(seed);          // one world per test
let (host_end, dev_end) = kiseki_link::vlink::link_pair(&clock, 255, seed);
let sim = kiseki_sim::spawn_virtual(dev_end, SimConfig::default());
let mut client = kiseki_host::Client::new(host_end);
```

Machine-level tests use `tests/common` (`sim_opts`, `bring_up`), which
builds a `SimPrinter` and a `Machine` from one of the example configs.

Properties that follow from virtual time (chapter 9):

* Tests are deterministic. `crates/kiseki-machine/tests/integration/determinism.rs` runs
  one scenario three times, once with random real delays injected at every
  thread hand-off, and requires bit-identical traces.
* Bounds are exact. A test derives its bound from the drift, delay and
  jitter it injected, never from a scheduling margin.
* A hang is a failure with a message, not a stuck test run.

Rules for a virtual-time test:

* machine tests: `SimOptions { clock: Some(World::new(1)), .. }`
  (`tests/common::sim_opts` does it), optional `delay`, `delay_up`
  (asymmetric), `jitter` (seeded by `seed`), `record_steps`;
* host tests: `kiseki_link::vlink::link_pair(&clock, mtu, seed)` or
  `vlink::can_pair` under `CanLink::with_clock`, devices with
  `kiseki_sim::spawn_virtual`;
* waiting in the test: an explicit clock, `clock.sleep`, `clock.now()`,
  `clock.elapsed(t)` (machine tests use `m.clock()`); extra threads with
  `clock.spawn(..)` (`clock.spawn_daemon(..)` for a periodic housekeeping
  loop) or, inside `std::thread::scope`, `clock.spawn_scoped(s, name, ..)`
  joined before the scope ends. There are no ambient
  `kiseki_time::{now, sleep, elapsed}`;
* a custom link wrapper must forward `BlockingLink::clock` (`Hub::attach`
  refuses a link on another clock with `HostError::ClockMismatch`);
* no serial execution, no retries for scheduler noise.

A virtual world fails fast instead of hanging (`docs/host-architecture.md`,
"Time"): a deadlock (every non-daemon participant blocked without a
deadline: at once when nothing is scheduled, else after the stall limit,
default 60 s virtual) panics every participant with "virtual world
deadlocked: ..." listing each thread, its wait kind, source location and
deadline; a panicking scheduled callback poisons the world; a participant
holding the run token for 30 s of real time (real sleep, real I/O, `std`
mutex deadlock) trips the watchdog; `World::set_time_budget` caps virtual
time. Tests of these run the failing world on a helper thread with a
real-time timeout (`kiseki-time` `fails_within`).

**Limitation: zero host processing time.** In virtual time the host is
infinitely fast: "host too slow to feed a stream", "start lead too short
because of real processing" and relay latency that depends on OS
scheduling cannot happen in any virtual test. Only the real-time tests
below exercise them.

A few tests deliberately run in real time, because they are about real
threads or real file descriptors:

* the serial link and the relay over ptys (`kiseki-host`
  `tests/serial_pty.rs`, `triggered_links.rs`),
* two whole-machine runs (`kiseki-machine` `tests/realtime.rs`),
* the daemon binary over a pty (`kiseki-printer` `tests/real_device.rs`,
  `ownership.rs`, `signal.rs`, `oneshot_bin.rs`),
* the client binary against a daemon (`kiseki-cli` `tests/`),
* the flash tool against simulated bootloaders over ptys (`kiseki-flash`
  `tests/`).

nextest runs these one at a time among themselves (the `realtime` test
group in `.config/nextest.toml`), except those with absolute latency
bounds: `realtime.rs`, `real_device.rs` and two of the `triggered_links.rs`
tests run only in the serial step `cargo test-realtime` (profile
`realtime`, one test at a time, nothing else of the suite running; a
per-user machine-wide lock taken by a nextest wrapper keeps two serial
steps from different workspaces apart too, but not from other load;
[development](../development.md) "Checks").

Real-time tests mark themselves with `#![allow(clippy::disallowed_methods)]`.
The real-time machine tests (`tests/realtime.rs`) retry an operation the
clock policy refused ("try again") at most three times, as a real caller
would. Five relay tests in `triggered_links.rs` are `#[ignore]`d real-time
variants of logic covered in virtual time; `pty_relay_latency_distribution`
among them is the only measurement of the real relay latency distribution:

```sh
cargo test --release -p kiseki-host --test triggered_links \
    pty_relay_latency_distribution -- --ignored --nocapture
```

### Where the tests are

| area | where |
|---|---|
| evaluator: loop against closed form, error bounds, frozen reference | `crates/kiseki-motion-eval/src/lib.rs`, `tests/prop.rs`, `src/reference.rs` |
| protocol: key uniqueness, sizes, hash | `crates/kiseki-proto/src/lib.rs` |
| framing with loss and duplication | `crates/kiseki-link/src/can.rs`, `cobs.rs`, `tests/` |
| device logic by subject | `crates/kiseki-fw-core/src/tests*.rs` (streams, groups, drivers, host loss, probe, thermal, prepared enqueue) |
| host and one or two simulated devices | `crates/kiseki-host/tests/` (`e2e.rs`, `triggered.rs`, `thermal.rs`, `tmc.rs`, `can_discovery.rs`, `host_loss.rs`, `tick_overrun.rs`, ...) |
| whole simulated printers | `crates/kiseki-machine/tests/` (bring-up, planner, lookahead, continuous motion, extruder, homing, probe, Z tilt, mesh, thermal, telemetry, the accelerometer stream against the plant: `accel.rs`) |
| G-code and jobs | `crates/kiseki-gcode/tests/` (`gcode.rs`, `print.rs`, `job.rs`, `job_console.rs`, `safety.rs`, `mesh.rs`) |
| the daemon | `crates/kiseki-printer/tests/` ([chapter 9](09-host.md#tests)) |
| the client | `crates/kiseki-cli/src/tests_client.rs`, `crates/kiseki-cli/tests/client_bin.rs` |
| the firmware build tool | `crates/kiseki-fwbuild/tests/` |
| config and board loaders | `crates/kiseki-config/tests/config.rs`, `crates/kiseki-board/src/tests.rs` |
| the flash step: flow, refusals, identity rules, faults at each stage, interrupts | `crates/kiseki-flash/src/tests*.rs` and `picoboot/`, in virtual time against simulated bootloaders; `crates/kiseki-flash/tests/` runs the tool end to end against fakes. No test touches a real device. |
| UF2 and ELF image handling | `crates/kiseki-uf2/src/lib.rs` (segments, E14 fill and check, hostile input) |
| firmware support code | `fw/kiseki-fw-support/src/` (unit tests in each module) |
| the virtual-time scheduler: sleeps, interleaving with perturbation, fail-fast worlds | `crates/kiseki-time/src/lib.rs` |
| the API fixture for the web types (`KISEKI_UPDATE_FIXTURE=1` rewrites it) | `crates/kiseki-api/tests/fixture.rs` |

### Kinematics golden tests

`crates/kiseki-machine/tests/integration/kin_golden.rs` (K-588). Six
simulator jobs in virtual time: the Ender 3 (cartesian: homing, `move_to`,
`force_move`, a shaped print with pressure advance), the Trident (CoreXY,
three Z: sensorless homing and Z tilt; a bed mesh and a shaped print with
pressure advance under it; limits made to bind with a homing that backs
off on both belts and a CoreXY `force_move`), the eddy Trident (eddy Z homing, a guarded
probe, a probe the travel guard stops) and the four-Z CoreXY with an
accelerometer (a resonance excitation). They pin, per device and motor,
every segment request the simulated device received (with each stream's
start tick; count and FNV-1a digest of the debug text, with a checkpoint
every 16 entries), the TMC2209 register writes per chip, and the reports
and final positions (f64 as `to_bits`; the machine's, the status's and the
telemetry's); a table test pins both
position maps and the shares bit for bit. Each job runs twice, the second
time with random real-time yields at every thread hand-off, and the two
must agree. A failure names fixture, device, motor and the first
divergence (the exact entry for the short streams, a 16-entry window for
segment streams), and dumps every stream under
`target/tmp/kin-golden/` for a diff against the same dump on the base.
`KISEKI_GOLDEN_PRINT=1` with `--no-capture` prints the constants.
Re-record them only for an intended change of motion output, with the
reason in the commit; never to make a kinematics change pass. A change to
a config the jobs read (`trident-manta-ebb36.kdl`, the Ender 3 fixture,
`configs/sim/`) moves them too and re-records on `main` in the commit that
changes the config.

### The test-only kinematics

`kiseki_config::kinematics::testing` (K-593; used by the `kin_nonlinear.rs`
tests of `kiseki-machine`, `kiseki-gcode` and `kiseki-printer`). A test that needs a
kinematics answering what no cartesian or CoreXY does (a point it cannot
reach, no toolhead position, no constant share, wider shares, motor-space
homing, no exact map) installs it on a loaded config:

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

The rows come from the config's steppers (cartesian or CoreXY); every
option is off by default, and then the variant runs exactly as the linear
kinematics. `TestOptions` documents each option: `warp` (no exact map:
bring-up refuses it), `reach` (a disc it reaches, or one it does not),
`blind` (no position while a motor's travel is in a band: `(i, -inf, 1.0)`
on every motor of a printer homing to 0 gives none until every axis is
homed), `no_position` (a `Switch` the test sets at any moment), `varying`
(no constant share along an axis), `spread` and `worst_extra` (wider
shares), `motors_homing` (`HomeKind::Motors`), `gate` (a `Switch` that
turns `varying` and `motors_homing` on after the printer homed). The
variant keeps the exact map wherever it offers one, so the simulator's
physics (which runs on `linear()`) agrees with the host. It exists only
in test builds: the `test-kinematics` feature of `kiseki-config` is
turned on by the dev-dependencies of `kiseki-config`, `kiseki-machine`,
`kiseki-gcode` and `kiseki-printer`, never by a normal or release build
(not by `sim`, which the daemon always builds), and its config names
(`kinematics "test-warp"`, `"test-varying-x"`) parse only there. Not even
the `kiseki-printer` binary of a workspace test build has it (another
member depends on `kiseki-printer` normally): test it in process.

## Schedule and interleaving tests

The firmware runs M and H in an interrupt and L in thread mode, so L can be
interrupted between any two of its steps. Three test layers check that the
lock-free exchanges of chapter 5 hold under that:

| layer | what it does | where |
|---|---|---|
| cores one at a time | drives the three cores in hand-written adversarial orders through `Device::run_m`, `run_h`, `run_l_*` (test builds only): ring edges, stop epochs, lock-out re-send, bounded drain, starved link work | `tests_schedule.rs`, `schedule.rs` |
| preemption inside L | L calls `preempt::point` after each announcement it makes and between the steps of its transmit path; the tests run the interrupt's work exactly at a chosen point. Outside tests the hook is empty | `tests_ctx_schedule.rs`, `preempt.rs` |
| whole stack, interleaved | end-to-end streaming with `SimSchedule::Interleaved` | `crates/kiseki-host/tests/e2e.rs` |

## Miri

The device crates allow `unsafe` where it is necessary
([chapter 5](05-firmware-architecture.md#every-unsafe)), and in that code
the compiler no longer rules out undefined behaviour. The modules that
contain or directly support `unsafe` are therefore run under Miri. This is
the only check that needs the nightly toolchain.

```sh
(cd fw && CARGO_TARGET_DIR=$HOME/.cache/kiseki-miri timeout 600 cargo +nightly miri test \
    -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu -- log_ring spsc irq_cell mailbox)
timeout 600 cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule
```

The first command covers the logger ring, the SPSC rings, the motion
interrupt's `IrqCell` and the statistics mailbox. The second covers the
code in fw-core that uses them. A new module with `unsafe` must be added
to the filter.

Miri is part of the landing gate only (`scripts/check-miri.sh`, the
`miri` word of `scripts/landing-gate.sh`).

## The bench image

The feature `bench-stream` builds a firmware image for measuring the
motion tick on a real board, with motors streaming and **nothing able to
move**. The driver ENABLE pins are never driven active, there is no driver
bus traffic, and heater and PWM output pins are never written. Everything
else is the normal image: the evaluator, queues, credit, real STEP and DIR
writes, the thermal chore and the overrun guard.

`ks-device tick-bench` drives the image with several load profiles
and reads the device's own tick statistics. The same command runs against
a simulated bench device with `--sim`. That checks the tool but
measures nothing.

Two further features exist: `bench-lean` compiles out most of the per-tick
statistics, to measure the cost of the instrumentation, and `tick-profile`
adds per-phase costs to the log. See "Bench image" in `fw/README.md`.

## The tick-code guard

[`fw/check-tick-code.sh`](../../fw/check-tick-code.sh) disassembles the
default SKR image and fails if any function of the motion tick
(`motion::run_chore`, `start_segment`, `segment_done`, `SysTick`,
`BoardHal::emit_pending`, `pulse_run_one`):

* calls a wide-arithmetic helper (64-bit multiply or divide, 32-bit divide,
  128-bit helpers) beyond the listed exceptions, or
* grows beyond its instruction bound.

The script guards against regressions in tick cost without needing
hardware. It sees only the listed functions, not the functions they call,
and only the SKR image. To change a bound, edit `CHECKS` in the script in
the same change that grew the code, and give the reason.

```sh
scripts/check-fw.sh skr            # builds fw/test-configs/skr.kdl, then the tick check on its ELF
# or by hand: the ELF is the `elf:` line of `cargo fw plan`
cargo fw build --test-config fw/test-configs/skr.kdl && fw/check-tick-code.sh fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32
```

## The firmware size budget

The firmware link fails when an image uses more than 85 % of its flash
region, so growth is noticed when it happens
([chapter 11](11-build-system.md#size-budget)).

## The hardware test queue

Every test that needs real hardware is a Lific issue titled `hwtest NNN:
...` (label `hwtest`), naming the equipment, the commands, the expected
results, the recorded results and the implementation issue it checks.
Nothing has run on hardware unless its hwtest issue says so; whenever the
firmware gains something only hardware can confirm, an hwtest issue is
added. [`docs/hardware-test-queue.md`](../hardware-test-queue.md) "How
hwtest issues work" has the rules and the common setup;
[chapter 12](12-status.md) summarises the results.

## How to run each check

From the repository root unless noted.

There are two levels of checking:

Both go through `scripts/landing-gate.sh`, which runs one check run at a
time per machine under one lock (a waiting landing goes first;
`docs/development.md` "The gate runner").

* A **validation run** (the gate without `land`) is what you run on your
  own work: `scripts/check-fw-config.sh` and `scripts/check-host.sh` (fmt,
  clippy, the no_std build, then `cargo test-quick`, every test except the
  slow ones listed in `.config/nextest.toml`, and the doc-tests), plus the
  words `fw` and `web` when the change touches what they build.
* The **landing gate** (`land`) runs once, on the rebased result, before
  `main` is advanced. It runs the full test run (`cargo test-gate`)
  instead, then the serial step (`cargo test-realtime`: the real-time
  tests with absolute latency bounds that parallel load breaks, one at a
  time, run once the gate run has finished), and the firmware, web and
  Miri checks named by its words; it advances `main` before releasing the
  lock.
* The firmware checks have a **normal** set (one image per chip family
  and feature) and a **full** set (`scripts/check-fw.sh full`: every
  variation), run on demand or daily.

A task that touches the area of a slow test runs that test itself. A new
test that takes 10 s or more goes on the slow list. See "Slow tests" in
`docs/development.md`.

| what | command |
|---|---|
| all host tests | `cargo test-gate`, then `cargo test-realtime` (the serial step, run on its own after the gate run); `cargo test-quick` leaves out the slow tests |
| one crate or test | `cargo test-quick -E 'package(kiseki-host) & binary(e2e)'` (add `--profile gate` for a slow test, `--profile realtime` for a serial-step test; `binary(triggered_links)` without it runs only two of its four tests); not `-p`, which builds a second copy of the dependencies (`docs/development.md` "Checks") |
| machine tests on the simulator | `cargo test-quick -E 'binary(integration) & package(kiseki-machine) & test(/^machine::/)'`; `cargo test-quick -E 'binary(integration) & package(kiseki-gcode) & test(/^print::/)'` (one `integration` binary per crate, nextest only: `docs/development.md` "Checks") |
| lints, including the no-OS-clock rule | `cargo clippy --workspace --all-targets` |
| formatting | `cargo fmt --check` |
| doc-tests (nextest does not run them) | `cargo test --workspace --doc` |
| device crates stay `no_std` | `cargo build --release --target thumbv6m-none-eabi -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core` |
| firmware support tests | `(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)` |
| firmware images | `scripts/check-fw.sh` (normal set), `scripts/check-fw.sh full` (every variation); one image: the build commands of chapter 11 |
| build tool and flash plan, resolve only | `scripts/check-fw-config.sh`; one: `cargo fw plan --board <board>`, `cargo fw flash --config <config> --device NAME --dry-run` (chapter 11) |
| tick-code guard | `scripts/check-fw.sh skr` (every test config with `tick-code` in its header, in `scripts/check-fw.sh`) |
| Miri | `scripts/check-miri.sh` (the two commands above) |
| web front end | `scripts/check-web.sh` |
| validation run, landing gate | `scripts/landing-gate.sh [no-host] [no-fw-config] [affected] [fw\|fw-full] [web] [miri\|skip-miri] [land]` (`--help`) |

Tests that need a virtual CAN interface (`vcan0`) skip themselves when it is
absent.

Run each check once. Iterate on a single crate or test until it passes,
then do the one full run.

## Invariants

| invariant | why |
|---|---|
| fw-core has no chip dependency | the simulator and the firmware must run the same logic |
| every end-to-end test builds from its own `World` | tests run in parallel and must not share time |
| a test bound is derived from injected parameters | scheduling margins hide regressions |
| the tick's functions call no unlisted wide-arithmetic helper | tick cost on a Cortex-M0+ |
| every hardware-dependent claim has a queue entry | so that "tested" always means what it says |
