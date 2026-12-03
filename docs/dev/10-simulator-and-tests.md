# 10. Simulator and tests

Almost everything in Kiseki is tested without hardware. That is possible
because the device logic (`kiseki-fw-core`) is independent of any chip and
runs unchanged in a simulator, and because the host takes time from a clock
that can be virtual. This chapter describes the simulator, how the tests are
built, the checks that guard the firmware, and how to run each.

Reference: [`docs/development.md`](../development.md) ("Checks", "Test
layout", "Time in tests"); the full check block is in `AGENTS.md`.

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

The simulator runs the same fw-core code as the firmware, so protocol
behaviour, stream rules, faults, stop groups, thermal rules and the driver
gate are the same code in both. What the simulator cannot show is anything
in `fw/kiseki-fw-stm32` and `fw/kiseki-fw-rp` themselves and anything about
real time. Those are in
the hardware test queue (below and chapter 12).

## The simulator

Code: [`crates/kiseki-sim/src/lib.rs`](../../crates/kiseki-sim/src/lib.rs).

A simulated device is fw-core's `Device` plus simulated hardware behind the
HAL traits:

| part | what it models | where |
|---|---|---|
| clock | a tick counter that deliberately drifts (75 ppm by default) and starts three quarters of the way to the 32-bit wrap (`initial_tick`) | `SimConfig` |
| step output | counts steps per motor; can record every step with its tick; enforces a step limit; burst (default) or timed steps (`SimConfig::step_output`: fw-support's `step_interval` filler and handler on a simulated counter, a tick per step) | `lib.rs`, `timed.rs` |
| inputs | digital inputs driven by the test or by the simulated toolhead position | `lib.rs` |
| TMC2209s | a register file per motor with fault injection (no reply, reset, bad CRC) | `tmc.rs` |
| thermal | a first-order plant per heater, with sensor fault injection | `thermal.rs` |
| eddy probe | an LDC1612 with a frequency-against-height model | `probe.rs` |
| transmit queue | the firmware's bounded queue and its drain rate (`SimTx`) | `lib.rs` |
| CAN port | discovery and node id handling as CAN firmware does it | `can.rs` |

Defaults: 10 MHz device tick, 500 ticks per motion tick (20 kHz; a simulated printer takes its board's firmware tick: 1000 = 10 kHz for a G0 board with burst steps, 500 for the H723, 2000 = 5 kHz, the G0 timed firmware's rate, when the simulated printer uses timed steps), 3 motors,
queue depth 64. `SimResources::from_board` takes motors, inputs and the board
hash from a board file instead, which is how a simulated printer matches its
config. A board with no steppers (the Eddy USB) gives a motorless device, and
an RP2040 board runs the RP2040's 1 MHz device tick.

A simulated device runs in one of two ways:

* **on a thread in real time** (`spawn`, `spawn_can`, `spawn_pty`), behind any link: an
  in-memory link, a pty with the serial framing, or SocketCAN. The
  `kiseki-sim` binary does this.
* **as events in a virtual-time world** (`spawn_virtual`, `spawn_can_virtual`): each motion tick
  and each link delivery is a scheduled callback.

`kiseki_machine::sim::SimPrinter` (feature `sim`) builds every device of a
printer config, connects simulated toolhead position to the endstop inputs
and the probe, and optionally models a tilted or uneven bed. This is what
`kiseki-printer --sim` (and the hidden standalone `kiseki-cli --config
FILE --sim`) uses.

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

* Tests are deterministic. `crates/kiseki-machine/tests/determinism.rs` runs
  one scenario three times, once with random real delays injected at every
  thread hand-off, and requires bit-identical traces.
* Bounds are exact. A test derives its bound from the drift, delay and
  jitter it injected, never from a scheduling margin.
* A hang is a failure with a message, not a stuck test run.

A few tests are deliberately real time, because they are about real threads
or real file descriptors: the serial link over a pty
(`kiseki-host/tests/serial_pty.rs`), the relay over ptys
(`triggered_links.rs`), and two whole-machine runs (`kiseki-machine`
`tests/realtime.rs`), the daemon binary over a pty (`kiseki-printer`
`tests/real_device.rs`, `ownership.rs`, `signal.rs`, `oneshot_bin.rs`), the
client binary against a daemon (`kiseki-cli` `tests/`) and the flash tool
against fakes over ptys (`kiseki-flash` `tests/`). nextest runs them one at
a time (the `realtime` test group in `.config/nextest.toml`).

### Where the tests are

| area | where |
|---|---|
| evaluator: loop against closed form, error bounds, frozen reference | `crates/kiseki-motion-eval/src/lib.rs`, `tests/prop.rs`, `src/reference.rs` |
| protocol: key uniqueness, sizes, hash | `crates/kiseki-proto/src/lib.rs` |
| framing with loss and duplication | `crates/kiseki-link/src/can.rs`, `cobs.rs`, `tests/` |
| device logic by subject | `crates/kiseki-fw-core/src/tests*.rs` (streams, groups, drivers, host loss, probe, thermal, prepared enqueue) |
| host and one or two simulated devices | `crates/kiseki-host/tests/` (`e2e.rs`, `triggered.rs`, `thermal.rs`, `tmc.rs`, `can_discovery.rs`, `host_loss.rs`, `tick_overrun.rs`, ...) |
| whole simulated printers | `crates/kiseki-machine/tests/` (bring-up, planner, lookahead, continuous motion, extruder, homing, probe, Z tilt, mesh, thermal, telemetry) |
| G-code and jobs | `crates/kiseki-gcode/tests/` (`gcode.rs`, `print.rs`, `job.rs`, `job_console.rs`, `safety.rs`, `mesh.rs`) |
| the daemon | `crates/kiseki-printer/tests/` (core in virtual time through `LocalClient`: `daemon.rs`, `devices.rs`, `control.rs`, `files.rs`, `batch.rs`, `gaps.rs`, `eddy.rs`, `oneshot.rs`, `fatal.rs`, `failed_bringup.rs`, `outside_wake.rs`; real sockets and the binary: `server.rs`, `upload.rs`, `real_device.rs`, `ownership.rs`, `signal.rs`, `panic_hook.rs`, `oneshot_bin.rs`) |
| the client | `crates/kiseki-cli/src/tests_client.rs` (commands and console over an in-process daemon), `crates/kiseki-cli/tests/` (`client_bin.rs`, `eddy_session.rs`, `interactive_liveness.rs`) |
| the firmware build tool | `crates/kiseki-fwbuild/tests/` (`tool.rs`, `printer.rs`, `pinned_hash.rs`: the options and build hash a config derives) |
| config and board loaders | `crates/kiseki-config/tests/config.rs`, `crates/kiseki-board/src/tests.rs` |
| the flash step (`cargo build-fw --flash`): flow, refusals, identity rules, faults at each stage, interrupts | `crates/kiseki-flash/src/tests.rs` (probe-rs), `tests_katapult.rs` (Katapult, over a simulated Katapult), `tests_can.rs` (Katapult over CAN, on an in-memory bus with a simulated Katapult node), `tests_rp2040.rs` (RP2040 ROM: a fake Eddy USB that re-enumerates as the simulated ROM on the same fake port path; the terminal x `--yes` matrix, the `--uf2-dir` drive that vanishes after the last byte, a replugged boot device), `picoboot/` (command vectors, client against `SimRom` with NOR semantics and faults, sysfs scan); all in virtual time; `tests/pty.rs`, `katapult_pty.rs`, `katapult_interrupt.rs` (the `realtime` group) and `dead_host.rs` run the tool end to end against fakes with private roots, never a real device; nothing constructs the real USB backend |
| UF2 and ELF image handling | `crates/kiseki-uf2/src/lib.rs` (segments, E14 fill and check, hostile input) |
| firmware support code | `fw/kiseki-fw-support/src/` (unit tests in each module) |

## Schedule and interleaving tests

The firmware runs M and H in an interrupt and L in thread mode, so L can be
interrupted between any two of its steps. Three test layers check that the
lock-free exchanges of chapter 5 hold under that:

| layer | what it does | where |
|---|---|---|
| cores one at a time | drives the three cores in hand-written adversarial orders through `Device::run_m`, `run_h`, `run_l_*` (feature `schedule`): ring edges, stop epochs, lock-out re-send, bounded drain, starved link work | `tests_schedule.rs`, `schedule.rs` |
| preemption inside L | L calls `preempt::point` after each announcement it makes and between the steps of its transmit path; the tests run the interrupt's work exactly at a chosen point. Outside tests the hook is empty | `tests_ctx_schedule.rs`, `preempt.rs` |
| whole stack, interleaved | end-to-end streaming with `SimSchedule::Interleaved` | `crates/kiseki-host/tests/e2e.rs` |

## Miri

`unsafe` is allowed in device crates where necessary (chapter 5), so the
compiler no longer rules out undefined behaviour there. The modules that
contain or directly support `unsafe` are run under Miri, on the nightly
toolchain. This is the only check that needs nightly.

```sh
(cd fw && CARGO_TARGET_DIR=$HOME/.cache/kiseki-miri cargo +nightly miri test \
    -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu -- log_ring spsc irq_cell mailbox)
timeout 600 cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule
```

(the first line also runs under `timeout 600`). Miri is part of the landing
gate only, run once on the rebased result before `main` moves; a timeout is
a failure to diagnose, never a reason to retry. The first covers the logger
ring, the SPSC rings, the motion interrupt's `IrqCell` and the statistics
mailbox; the second covers
fw-core's users of them (the sequence-locked cell and the rings under
interleaved cores). A new module with `unsafe` must be added to the filter.

## The bench image

Feature `bench-stream` builds a firmware image for measuring the motion tick
on a real board with motors streaming and **nothing able to move**: driver
ENABLE pins are never driven active, there is no driver bus traffic, and
heater and fan pins are never written. Everything else is the normal image:
evaluator, queues, credit, real STEP and DIR writes, the thermal chore, the
overrun monitor and guard.

`kiseki-device bench stream` drives it with four profiles (one slow motor; a
replay of a real print's segments on every motor; four motors at the step
limit; the extruder's segments) and reads the device's own tick statistics
from `kiseki/system/timing`. The same command runs against a simulated bench
device with `--sim-bench`, which checks the tool but measures nothing (all
costs read 0).

`bench-lean` is the same image with the per-tick statistics compiled out
except the whole-tick cost, to measure the cost of the instrumentation.
`tick-profile` adds per-phase costs to the log. Details and the measured
tables: `fw/README.md` "Bench image"; hardware test 163.

## The tick-code guard

[`fw/check-tick-code.sh`](../../fw/check-tick-code.sh) disassembles the
default SKR image and fails if any function of the motion tick
(`motion::run_chore`, `start_segment`, `segment_done`, `SysTick`,
`BoardHal::emit_pending`, `pulse_run_one`):

* calls a wide-arithmetic helper (64-bit multiply or divide, 32-bit divide,
  128-bit helpers) beyond the listed exceptions, or
* grows beyond its instruction bound.

It is a regression guard for tick cost that needs no hardware. It sees only
the listed functions, not their callees, and only the SKR image. To change a
bound, edit `CHECKS` in the script in the same change that grew the code and
give the reason.

```sh
(cd fw && cargo build --release && ./check-tick-code.sh)
```

## The firmware size budget

The firmware link fails when an image uses more than 85 % of its flash
region (90 % on the EBB36 without the probe; the EBB36 with the eddy probe
is a listed exception, bean ksk-01vg), so growth shows when it happens (chapter 11).

## The hardware test queue

Every test owed on real hardware is a bean titled `hwtest NNN: ...`
(about 240 of them, grouped under hwtest epics by area; `beans list -S
hwtest`), each with equipment, commands, expected results, recorded results
and the implementation bean it checks.
[`docs/hardware-test-queue.md`](../hardware-test-queue.md) keeps the common
setup and how the beans are used. Whenever firmware gains something that
only hardware can confirm, an hwtest bean is added. The rule in this
repository is that nothing has run on hardware unless its hwtest bean says
so. Chapter 12 summarises what it records as run.

## How to run each check

From the repository root unless noted.

There are two levels (user decision 2026-12-01). An agent checking its own
work runs the **everyday checks**: `cargo test-quick` (every test except
the slow list in `.config/nextest.toml`), clippy, fmt, and the firmware and
web blocks when the change touches them. The **landing gate**, run once on
the rebased result before `main` is advanced, adds the full test run
(`cargo test-gate`) and both Miri lines. A task that touches a slow test's
area runs those tests itself (`docs/development.md` "Slow tests"); a new
test that takes 10 s or more goes on the slow list.

| what | command |
|---|---|
| all host tests | `cargo test-gate` (cargo-nextest, every test in parallel; `cargo test-quick` leaves the slow list out; plain `cargo test --workspace` still works, one binary after another; `docs/development.md` "Checks") |
| one crate or test | `cargo nextest run -p kiseki-host --test e2e` (add `--profile gate` for a slow test) or `cargo test -p kiseki-host --test e2e`; `cargo test -p kiseki-fw-core tests_ctx_schedule` |
| machine tests on the simulator | `cargo test -p kiseki-machine --features sim --test machine`; `cargo test -p kiseki-gcode --features sim --test print` |
| lints, including the no-OS-clock rule | `cargo clippy --workspace --all-targets` |
| formatting | `cargo fmt --check` |
| doc-tests (nextest does not run them) | `cargo test --workspace --doc` |
| device crates stay `no_std` | `cargo build --release --target thumbv6m-none-eabi -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core` |
| firmware support tests | `(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)` |
| every firmware image | the build commands of chapter 11 |
| build tool and flash plan, resolve only | `cargo build-fw <board> --board --print`, `cargo build-fw <config> --device NAME --flash --print` (chapter 11) |
| tick-code guard | `(cd fw && cargo build --release && ./check-tick-code.sh)` |
| Miri | the two commands above |
| web front end | `(cd web && npm ci && npm run check && npm run lint && npm test && npm run build)` |

Tests that need a virtual CAN interface (`vcan0`) skip themselves when it is
absent.

Project rules for running checks: run each once; iterate on a single crate or
test until it is green before the one full run; no repeated-run or
"under load" passes as routine verification.

## Invariants

| invariant | why |
|---|---|
| fw-core has no chip dependency | the simulator and the firmware must run the same logic |
| every end-to-end test builds from its own `World` | tests run in parallel and must not share time |
| a test bound is derived from injected parameters | scheduling margins hide regressions |
| the tick's functions call no unlisted wide-arithmetic helper | tick cost on a Cortex-M0+ |
| every hardware-dependent claim has a queue entry | so that "tested" always means what it says |
