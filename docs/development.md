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
cargo test -p kiseki-machine --features sim -- --nocapture   # machine on the sim, prints skew/homing numbers
```

Run a whole printer on the simulator:

```sh
cargo run -p kiseki-cli -- --config printers/ender3-skr-mini.kdl config
cargo run -p kiseki-cli -- --config printers/ender3-skr-mini.kdl --sim --sim-start 20,20,3 \
    machine "home; move X100 Y100 Z10 F6000; status"
cargo run -p kiseki-cli -- --config printers/corexy-4z-ebb36.kdl --sim --pty machine   # interactive, devices on ptys
cargo run -p kiseki-cli -- --config printers/ender3-skr-mini.kdl --sim --sim-start 20,20,3 \
    gcode printers/square.gcode
```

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

The simulator (`crates/kiseki-sim`) runs `kiseki-fw-core` on a thread with a
deliberately drifting clock (default 75 ppm); tests may slow simulated time
(`time_scale`) to tolerate loaded machines.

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
| blt-qxvy | host machine layer (config, bring-up, planner, homing, G-code, sim printer); follow-ups: continuous motion across moves blt-uofd, lookahead blt-03eq, shaping/PA blt-8pad, header/raw-pin trigger inputs blt-hrs4, input query blt-0wj2, faster lost-device detection blt-ii22, USB lookup by serial blt-ftxm, phase-boundary rounding blt-9vvg, per-board current limit blt-spey |

Check `beans list` for the current state; this table is a snapshot.
