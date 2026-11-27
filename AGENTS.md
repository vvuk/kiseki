**IMPORTANT**: before you do anything else, run the `beans prime` command and heed its output.

This repository uses `jj` for version control. Use `jj` commands, do not use `git` commands.

Commit after every finished large task. You can always squash changes into that commit if
additional work is needed.

You do not need to use `beans` to track exploratory work or exploratory discussions. Only use beans to track
actual work, either current or future. The result of an exploration may be to create a bean to track that future
work, but the exploration itself does not need to be tracked.

## What Bullet is

A new 3D-printer firmware + host control stack in Rust, with Klipper/Kalico as
the feature baseline. A host daemon on a small Linux machine does G-code,
kinematics and planning; microcontroller devices (Embassy firmware) execute
per-motor polynomial segments, pin schedules and sensors over a
transport-abstract protocol (USB, CAN, later others). Status: hardware-free
spike done (protocol, CAN framing, simulated device, bit-exact streaming;
triggered stops with host relay, simulator only);
first hardware bring-up (SKR Mini E3 V3.0 over USB): firmware speaks the
protocol over USB CDC-ACM, not yet verified on hardware. First host machine
slice on the simulator: printer config (KDL), bring-up from it, cartesian and
CoreXY kinematics, a rest-to-rest move planner, homing, a G-code subset
(`bullet-cli --config printers/<x>.kdl --sim machine`). The host daemon,
lookahead, heaters/extruders, extensions and API are design only.

## Repo map

| path | contents |
|---|---|
| `crates/bullet-proto` | no_std wire types = the schema; endpoints/topics, `SCHEMA_HASH`, codec; `bullet-schema-dump` bin |
| `crates/bullet-motion-eval` | no_std canonical integer segment evaluator shared by host and device |
| `crates/bullet-link` | `Link` trait, CAN framing codec, stream framing codec (COBS + CRC, for USB CDC-ACM/UART), in-memory links, SocketCAN I/O, serial/pty `SerialLink` |
| `crates/bullet-fw-core` | no_std, no alloc, HAL-independent device logic; TMC UART datagram codec (`tmc_uart`) |
| `crates/bullet-sim` | fw-core on a thread with a drifting simulated clock, simulated TMC2209 register files (fault injection); `bullet-sim` bin |
| `crates/bullet-host` | host client, clock model, credit streamer, bit-exact mirror, dynamic JSON calls, TMC2209 configuration (`tmc2209`) |
| `crates/bullet-kdl` | shared strict-KDL machinery (diagnostics, did-you-mean, include/replace/remove layering) for board files and printer configs |
| `crates/bullet-config` | printer config loader (format 1: devices, steppers, endstops, kinematics, axes, homing), validated against board files |
| `crates/bullet-machine` | machine layer: bring-up from a config, supervision/faults, clock service, kinematics, single-move planner, homing; `sim` feature: simulated printer from a config |
| `crates/bullet-gcode` | thin motion-only G-code subset over `bullet-machine` |
| `crates/bullet-board` | loads board definition files (`boards/*.board.kdl`): KDL parse, `based-on`, validation, board hash; used by host and firmware build |
| `crates/bullet-cli` | `bullet-cli` debug tool (simulated device in-process by default); `--config FILE [--sim] config\|machine\|gcode` drives a whole printer |
| `printers/` | example printer configs (+ `printers/boards/`: simulator-only board) and a test G-code file |
| `fw/` | separate Cargo workspace (not in the root workspace) for device firmware: Embassy, one crate per chip family (`fw/bullet-fw-stm32`); boards differ only by data from the board file, read via `bullet-board` in `build.rs`; `fw/README.md` |
| `boards/` | board definition files `<id>.board.kdl` |
| `docs/` | agent-facing source of truth for design and decisions |
| `.beans/` | work tracking (beans); completed beans carry change summaries |

## Docs index

| doc | answers |
|---|---|
| `docs/overview.md` | goals, motivation, host/firmware split, timing domains, glossary |
| `docs/decisions.md` | **every key decision with reason and status; start here** |
| `docs/protocol.md` | wire protocol as implemented: header, endpoints, schema hash, link, CAN framing, streams, credit, faults, sizes |
| `docs/motion.md` | segment format, fixed point, limits, error bounds, bit-exactness rule |
| `docs/board-definition.md` | board file format and decisions (id from file stem, links, jumpers, device instance) and how host and firmware build use it |
| `docs/host-architecture.md` | host layering, machine state machine, fault policy, clock service, moves, homing (implemented); daemon design (DESIGN) |
| `docs/config.md` | printer config: format 1 as implemented (motion); overlays, conditionals, macros (DESIGN) |
| `docs/extensions-and-api.md` | extensions and API layering (DESIGN, NOT IMPLEMENTED) |
| `docs/prior-art.md` | Prunt and printhor compared with Bullet: approaches, licensing limits, ideas, references |
| `docs/tmc2209.md` | TMC2209 support: device/host split, every datasheet fact used with page, current formula and worked examples, enable timing, VM-absent behaviour |
| `docs/triggered-stops.md` | homing/probing: stop groups, trigger-tick reference, keepalive, host relay (implemented, sim only); CAN stop broadcast (design) |
| `docs/development.md` | checks, test layout, lints, workflow, hardware on hand, open beans |
| `docs/katapult-interface.md` | Katapult bootloader interface facts (entry request, app offset, USB ids, flashtool) and their sources |
| `docs/hardware-test-queue.md` | ordered checklist of every hardware test still owed: commands, expected results, equipment, bean closed |
| `fw/README.md` | building and flashing firmware |

## Working rules

- Clean-room: never read or port Klipper, Kalico, Marlin or grbl code. Narrow
  exception (user-granted): Katapult's docs, and minimal source, may be read for
  its external interface facts only (`docs/katapult-interface.md`); no code.
- Licence MPL-2.0. No personal names or emails in files.
- The code is the truth. If a doc disagrees with code, fix the doc or open a bean.
  Record new decisions in `docs/decisions.md` (plus the detailed doc); mark
  undecided items OPEN and unconfirmed ones PROPOSED.
- Device crates are no_std, no alloc, no panics on any input; `unsafe` is forbidden.
- Wire or evaluator changes change `SCHEMA_HASH` or need a `PROTOCOL_VERSION`
  bump; host and device evaluators must stay bit-exact.
- Build structure and capability first; record optimisation ideas as beans.
- When other agents share the working copy, commit only your own paths:
  `jj commit <paths> -m "..."`.

## Checks

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --check
cargo build --release --target thumbv6m-none-eabi \
    -p bullet-proto -p bullet-motion-eval -p bullet-link -p bullet-fw-core
(cd fw && cargo build --release)
```

Details and optional SocketCAN tests: `docs/development.md`.
