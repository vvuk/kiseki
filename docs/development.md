# Development

## Checks

Host workspace (repo root; `fw/` is a separate workspace and not included):

```sh
cargo test --workspace                     # all tests; vcan tests skip if vcan0 absent
cargo clippy --workspace --all-targets
cargo fmt --check
cargo build --release --target thumbv6m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core   # device crates stay no_std
cargo test -p kiseki-host --test e2e -- --nocapture   # end-to-end, prints measurements
# no direct system clock / sleeps / std blocking in host code: enforced by
# the clippy run above (clippy.toml `disallowed-methods`, see "Time in tests")
cargo test -p kiseki-machine --features sim -- --nocapture   # machine on the sim, prints skew/homing numbers
```

Run a whole printer on the simulator:

```sh
cargo run -p kiseki-cli -- --config printers/ender3-skr-mini.kdl config
cargo run -p kiseki-cli -- --config printers/ender3-skr-mini.kdl --sim --sim-start 20,20,3 \
    machine "home; move X100 Y100 Z10 F6000; status"
cargo run -p kiseki-cli -- --config printers/corexy-4z-ebb36.kdl --sim --pty machine   # interactive, devices on ptys
cargo run -p kiseki-cli -- --config printers/ender3-skr-mini.kdl --sim --sim-start 20,20,3 \
    gcode printers/square.gcode      # virtual time: reports machine time, wall time, speed-up
```

With `--sim`, `gcode FILE` and `machine "COMMANDS"` run in **virtual time**
(as fast as the CPU allows; `--seed N` seeds the simulated link jitter);
the interactive `machine` prompt, `--pty` and `--realtime` run in real time
(`--sim-scale` applies there only).

Firmware (`fw/`, target thumbv6m-none-eabi set in `fw/.cargo/config.toml`):

```sh
cd fw && cargo build --release     # default board: SKR Mini E3 V3.0
cd fw && cargo clippy --release && cargo fmt --check
cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu
```

See `fw/README.md` for board selection (`KISEKI_BOARD`), chip features and
flashing (probe-rs or SD card).

SocketCAN tests (optional):

```sh
sudo ip link add dev vcan0 type vcan && sudo ip link set up vcan0
cargo test -p kiseki-link --features socketcan
cargo test -p kiseki-host --features socketcan --test triggered_links   # relay over vcan + pty
```

Without the interface the vcan tests print `SKIP` and pass. `KISEKI_VCAN`
picks another interface name.

## Test layout

| where | what |
|---|---|
| `crates/kiseki-motion-eval/src/lib.rs`, `tests/prop.rs` | evaluator unit + property tests (sample loop == closed form, error bounds) |
| `crates/kiseki-proto/src/lib.rs` | key uniqueness, size bounds (`max_messages_fit`), hash stability |
| `crates/kiseki-link/src/can.rs`, `tests/can_prop.rs`, `tests/socketcan_vcan.rs` | CAN framing incl. loss/duplicate property tests; vcan |
| `crates/kiseki-fw-core/src/tests.rs` | device logic: streams, seq, faults, credit, pins |
| `crates/kiseki-fw-core/src/tests_groups.rs` | stop groups, triggers, filter, keepalive, idempotent/stale stops |
| `crates/kiseki-fw-core/src/tests_driver.rs`, `src/tmc_uart.rs` | motor enable, driver register jobs; TMC UART datagrams and CRC |
| `crates/kiseki-sim/src/tmc.rs` | simulated TMC2209 register file and faults |
| `crates/kiseki-host/src/tmc2209.rs`, `tests/tmc.rs` | current/CS/vsense worked examples, register values; apply/verify and enable against the simulator |
| `crates/kiseki-host/tests/e2e.rs` | host + simulated device over in-memory CAN with fault injection: end_to_end, lost credits, >2^31-tick streams, stalls, schema mismatch, wire sizes |
| `crates/kiseki-host/tests/triggered_links.rs` | triggered stops through the hub over real link types: sim devices behind ptys (serial framing), vcan opt-in; clean trigger, latency distribution, lost stop, sensor link dies, sensor silent, stalled motor link vs healthy one, already triggered after a move, clock-sample timestamp placement |
| `crates/kiseki-host/tests/triggered.rs` | triggered stops on two sim devices with drift and injected link delay: local and relayed paths, reference vs sim ground truth, latency, keepalive loss, races |
| `crates/kiseki-board/src/tests.rs` | board file loader |
| `crates/kiseki-kdl/src/lib.rs` | did-you-mean, line/column |
| `crates/kiseki-config/tests/config.rs` | printer config: both examples, include/replace/remove, error messages with locations and suggestions |
| `crates/kiseki-machine/tests/planner.rs` | trapezoid -> order-2 segments exactly (cartesian, CoreXY) within the rounding bound, ends at rest, wire limit |
| `crates/kiseki-machine/tests/bringup.rs` | board-hash mismatch, missing device, driver not answering, state machine, background clock service |
| `crates/kiseki-machine/tests/machine.rs` | both example printers end to end on the sim: home, square, diagonal; sim motors == host == kinematic targets |
| `crates/kiseki-machine/tests/motion.rs` | cross-device start/end skew vs stated bound, device vanishing mid-move, homing outcomes, relayed 4-Z reference accuracy |
| `crates/kiseki-gcode` (`src/lib.rs`, `tests/gcode.rs`) | G-code parsing; `printers/square.gcode` on the sim |

| `crates/kiseki-machine/tests/determinism.rs` | the same scenario (relayed homing, moves, device vanishing, recovery) three times, once with random real yields/sleeps at every thread hand-off: bit-identical traces (step logs with ticks, relay records, clock models, reports) |
| `crates/kiseki-gcode/tests/gcode.rs` | generated 300-move program through the whole stack in virtual time (2000-move variant `--ignored`) |
| `crates/kiseki-time/src/lib.rs` | scheduler: virtual sleeps, deterministic interleaving with perturbation; fail-fast tests (deadlock with daemons, budget, stale deadlines, panicking callbacks and participants, watchdog, shutdown) |
| `crates/kiseki-fw-core/src/tests_thermal.rs` | device thermal: gate, PWM duty, deadlines and the 3 s cap, every limit and runaway rule, stale ADC, host loss, disconnect, fault latching and recovery, tighten-only reconfiguration, linked fans |
| `crates/kiseki-thermal` (`src/sensor.rs`, `tests/control.rs`) | datasheet spot values and round trips; controllers on the plant (bang-bang band, model overshoot, ±30 % mismatch, part fan), identification, monitor |
| `crates/kiseki-host/tests/thermal.rs` | protocol level on the sim plant: hold, detached sensor, host silence, open/short sensor, stuck heater + cut-off |
| `crates/kiseki-machine/tests/thermal.rs` | whole machine: waits, linked fan, model vs bang-bang, calibration, fault injection with time bounds, heaters off on machine faults, control during homing |

The simulator (`crates/kiseki-sim`) runs `kiseki-fw-core` with a
deliberately drifting clock (default 75 ppm): on a thread in real time, or
as virtual-time events (`spawn_virtual`).

## Time in tests

Tests run in **virtual time** unless they are about real threads or real
links (see `docs/host-architecture.md`, "Time"). A test creates its own
world on the test thread, `let clock = kiseki_time::World::new(seed);`
(each test its own; tests run in parallel), and builds everything from it:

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
  `kiseki_time::{now, sleep, elapsed}`: they fell back to real time on a
  stray thread;
* a custom link wrapper must forward `BlockingLink::clock` (`Hub::attach`
  refuses a link on another clock with `HostError::ClockMismatch`).

Bounds become exact: derive them from the injected drift, delay and jitter
(host processing takes zero virtual time), never from scheduling margins;
no serial execution, no retries for scheduler noise.

A virtual world fails fast instead of hanging (details:
`docs/host-architecture.md`, "Time"): deadlock (every non-daemon
participant blocked without a deadline: at once when nothing is scheduled,
else after the stall limit, default 60 s virtual) panics every participant
with "virtual world deadlocked: ..." listing each thread, its wait kind,
source location and deadline; a panicking scheduled callback poisons the
world ("virtual world poisoned: a scheduled callback panicked: ...");
a participant holding the run token for 30 s of real time (real sleep, real
I/O, `std` mutex deadlock) trips the watchdog ("virtual world watchdog:
participant `x` held the run token ..."); `World::set_time_budget` caps
virtual time. Tests that exercise these run the failing world on a helper
thread with a real-time timeout (`kiseki-time` `fails_within`), so a
regression fails instead of hanging the suite.

**LIMITATION: zero host processing time.** In virtual time the host is
infinitely fast: "host too slow to feed a stream", "start lead too short
because of real processing" and relay latency that depends on OS
scheduling cannot happen in any virtual test. Only the real-time tests
below exercise them; a per-hop host processing cost for the virtual model
is bean ksk-7q0o (not implemented).

Deliberately real time (real threads, ptys, real clocks), and what each
covers:

| test | covers |
|---|---|
| `kiseki-host` `tests/serial_pty.rs` | identify, clock fit and a dynamic call over a real pty with the stream framing |
| `kiseki-host` `tests/triggered_links.rs` (4 run by default) | clean trigger over ptys, stalled and dying links, timestamp placement right after the read |
| same file, `#[ignore]`d: `pty_relay_latency_distribution`, `pty_lost_first_stop_is_resent`, `pty_sensor_silent_stops_via_keepalive`, `pty_already_triggered_after_a_move`, `pty_error_path_stops_the_healthy_device_promptly` | real-time variants of logic covered in virtual time |
| `kiseki-machine` `realtime.rs::real_time_home_and_move_over_ptys` | whole machine, homing and a move, devices on ptys |
| `kiseki-machine` `realtime.rs::fault_from_an_earlier_session_is_reported_and_cleared_at_connect` | fault latched across sessions over ptys |

The real-time machine tests live in their own binary (`tests/realtime.rs`),
run one at a time, so no heavy virtual test competes with them for the CPU,
and retry an operation the clock policy refused ("try again") at most three
times, as a real caller would; the 250 us limit is unchanged.
| relay unit tests in `kiseki-host/src/relay.rs`, link unit tests | real reader/writer threads, real link timing |

`pty_relay_latency_distribution` is the **only** measurement of the real
relay latency distribution (OS scheduling, pty I/O). It is `#[ignore]`d;
run it with

```sh
cargo test --release -p kiseki-host --test triggered_links \
    pty_relay_latency_distribution -- --ignored --nocapture
```

Real-time tests mark themselves with `#![allow(clippy::disallowed_methods)]`.

Virtual-time speed-up, measured once (2026-11-27, release profile:
opt-level "s", LTO; `kiseki-cli --sim --sim-start 150,150,10`, default
100 us link delay and 50 us jitter):

| printer | idle (`machine "sleep 61"`, 60 s virtual) | 1000-move zig-zag G-code (~1750 s machine time) |
|---|---|---|
| ender3-skr-mini (1 device) | ~350x (0.17 s wall) | 168x (10.5 s wall) |
| corexy-4z-ebb36 (2 devices) | ~118x (0.51 s wall) | 81x (21.6 s wall) |

A dev (unoptimised) build is slower (a reviewer saw ~70x there). Where the
time goes and ideas: bean ksk-4ynw.

The virtual `--sim` CLI gives every link a 100 us delay and up to 50 us
jitter each way (seeded by `--seed`). With ideal links the printed clock
uncertainty was 0.0 us, which is not representative of any real link; the
small default makes the printed numbers look like a USB link at no cost in
virtual time. Tests choose their own links and are not affected.

## Lints policy

Workspace `Cargo.toml`: `unsafe_code = forbid`, `missing_docs = warn`,
`unused_must_use = deny`; clippy `unwrap_used`, `expect_used`, `panic` warn
(allowed in tests). Device crates (`kiseki-motion-eval`, `kiseki-fw-core`,
`kiseki-link::can`) additionally warn on `indexing_slicing` and
`arithmetic_side_effects`: no panics on any input; errors are typed replies
or faults. Device crates are no_std, no alloc. Release profile: opt-level
"s", LTO, 1 codegen unit.

## How work is done

- Tracking: `beans` (`.beans/`). Run `beans prime` first. Every piece of
  real work has a bean; completed beans hold a `## Summary of Changes`, which
  is the history of why code looks as it does. `beans list`, `beans show <id>`.
- Version control: `jj` only, never `git`. Commit after each finished large
  task; commit only your own paths when others work in the same working copy
  (`jj commit <paths> -m ...`).
- Larger changes: one agent builds, a separate agent independently verifies
  (re-runs checks, re-derives numbers, reviews against the docs).
- Code is the truth; when docs and code disagree, fix the doc or open a bean.
- Clean-room: never read or port Klipper, Kalico, Marlin or grbl code.
- No personal names or emails in files.
- Build structure and capability first; put optimisation ideas in beans.

## Hardware on hand

- Ender 3 with BTT SKR Mini E3 V3.0 (STM32G0B1), first target, over USB.
- Sovol SV06 Ace (GD32F425 toolboard + Linux-GPIO mainboard), later.
- Debug probe, logic analyser, spare USB and CAN boards.
- Board files in `boards/`: `btt-skr-mini-e3-v3.0`, `btt-ebb36-v1.2`.

Nothing in `fw/` is verified until it has run on the board. Every hardware
test still owed is in `docs/hardware-test-queue.md` (ordered, with commands
and expected results); add an entry whenever firmware gains something that
needs hardware to check, and tick it with the measured numbers.

Host tests for firmware logic: `fw/kiseki-fw-support` (step timing, board ->
resource tables) runs on the host with
`(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)`.

## Bootloader and flashing

Decided 2026-11-25, not implemented (bean blt-0fv4): assume the Katapult
bootloader for now, so a printer can be switched between Klipper and Kiseki
firmware quickly. It affects only flashing. Firmware gets a low-level
reboot-into-bootloader path: on USB, opening the CDC port at 1200 baud; on
CAN, a magic frame caught early, below the Kiseki protocol; plus a normal
protocol endpoint. Flashing then uses Katapult's own flashtool. Kiseki never
speaks Klipper's or Katapult's protocol. The bootloader may be replaced with
our own later. Current flashing steps (probe-rs, SD card): `fw/README.md`.

## Open follow-ups (beans)

| bean | topic |
|---|---|
| blt-ekw6 | SKR Mini E3 V3.0 firmware on Embassy (scaffold blt-s6xx in progress; USB + Identify blt-afx2; clock sync blt-wqu8; motion tick in timer IRQ blt-dram; stepper blt-2twi; pin toggles on logic analyser blt-8ygf; motor enable concept blt-p0ew; TMC2209 UART blt-7gto; sensorless homing blt-mupm; host-loss release blt-pqc3 (sim done, hardware tests 40-42), per-motor hold blt-vpu7; TMC tuning blt-svab; compare-channel toggles blt-ek1u) |
| blt-njl3 | CAN on real hardware (blt-1x5e, blt-jwrg; F042/F072 size proof blt-6qce; CAN stop broadcast blt-q5qq) |
| blt-fy93 | triggered stops: STM32 side blt-omot; relay over real links blt-c2gb (code complete, hardware check pending); long triggered moves blt-em7r; threshold condition blt-bt37 |
| blt-0fv4 | reboot into bootloader for Katapult flashing |
| blt-32c6 | measure device sizes on thumbv6m |
| blt-epcd | chip database (pin AFs, ADC, RAM size) |
| blt-kfxp | remove duplicate heapless / atomic-polyfill from postcard-rpc |
| ksk-11g0 | thermal subsystem: hardware tests ksk-ps5w (#51-#60); PS-ON binding ksk-jlm3; MAX31865/PT100 ksk-kddy; thermocouples ksk-5mk2; chamber/temperature sensors ksk-ttnj; model controller roadmap ksk-w77m; fan tach ksk-04vg; hardware fan PWM ksk-l3nj |
| blt-qxvy | host machine layer (config, bring-up, planner, homing, G-code, sim printer); follow-ups: continuous motion across moves blt-uofd, lookahead blt-03eq, shaping/PA blt-8pad, header/raw-pin trigger inputs blt-hrs4, input query blt-0wj2, faster lost-device detection blt-ii22, USB lookup by serial blt-ftxm, phase-boundary rounding blt-9vvg, per-board current limit blt-spey |

Check `beans list` for the current state; this table is a snapshot.

## Real-time priority for the relay threads

A real machine's relay (hub) threads ask for `SCHED_FIFO` priority 10 by
default (`machine { realtime-priority #false }` in the printer config or
`kiseki-cli --no-rt` turns it off; simulators never ask). Without the
privilege the threads run normally and the CLI prints one note. To grant it
to the user that runs the host:

```sh
# /etc/security/limits.d/kiseki.conf (log in again afterwards)
<user>  -  rtprio  20
# check: ulimit -r   (prints 20)
```

or give the binary the capability (applies to anyone running it):

```sh
sudo setcap cap_sys_nice=ep target/release/kiseki-cli
```

Under systemd: `LimitRTPRIO=20` (or `AmbientCapabilities=CAP_SYS_NICE`) in
the service unit. Tests and the simulator never request it.
