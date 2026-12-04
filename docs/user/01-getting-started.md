# 1. Getting started

## What you need

| for | you need |
|---|---|
| host tools and tests | stable Rust 1.90 or newer (`rustup`), Linux |
| firmware | the targets `thumbv6m-none-eabi` (STM32G0, RP2040) and `thumbv7em-none-eabihf` (STM32H723) |
| a `.bin` for flashing by hand | `arm-none-eabi-objcopy`, `llvm-objcopy` or `rust-objcopy` |
| flashing with a debug probe | [`probe-rs`](https://probe.rs) and an SWD probe |
| flashing without a probe | Katapult on the board (STM32), or nothing (RP2040 ROM); see [Flashing](03-flashing.md) |
| first install or recovery of an STM32 | `dfu-util` |
| CAN | Linux SocketCAN and a USB-CAN adapter |
| the web pages | Node 22 |
| the test runner | `cargo-nextest` (`cargo install cargo-nextest --locked`) |

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf
```

Kiseki does not build or include Katapult; install it on the board
yourself with the settings on the [Flashing](03-flashing.md) page.

## The programs

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-device -p kiseki-monitor
cargo build --release -p kiseki-device --features socketcan   # kiseki-device on CAN
cargo build --release -p kiseki-printer --features socketcan  # kiseki-printer for a printer with a CAN device
```

| program | what it is | page |
|---|---|---|
| `kiseki-printer` | the printer: runs a printer config on its devices or, with `--sim`, on simulated ones. A daemon by default; `check`, `run FILE` and `exec ...` run one command and exit | [6](06-running-a-print.md), [9](09-daemon.md) |
| `kiseki-cli` | the client of a running `kiseki-printer`: status, G-code, files, prints, calibration, an interactive `console` | [9](09-daemon.md) |
| `kiseki-device` | device-level debug tool: talks to one board without a printer config | [4](04-talking-to-a-device.md) |
| `kiseki-monitor` | live statistics of a print (terminal UI, web feed) | [6](06-running-a-print.md#telemetry-and-the-monitor) |
| `cargo build-fw` | builds and flashes firmware, from the repository root | [2](02-building-firmware.md), [3](03-flashing.md) |

The pages write the program name for `target/release/<name>`
(`cargo run --release -p <name> -- ...` is the same).

## First commands, no hardware

`kiseki-device` without `--serial` or `--can` talks to a simulated device
inside its own process:

```sh
kiseki-device identify
kiseki-device clock        # rate 10000638.2 Hz (+63.82 ppm), max residual 59 ticks
```

A whole simulated printer from a config, homed and moved in virtual time:

```sh
kiseki-printer --config configs/printers/ender3-skr-mini.kdl check
kiseki-printer --config configs/printers/ender3-skr-mini.kdl --sim \
    exec M17 G28 "G1 X50 Y50 F6000" M114
```

```text
sim: virtual time, as fast as possible
X:50.0000 Y:50.0000 Z:3.9991 E:0.0000
machine time 36.8 s, wall time 0.4 s, 95.7x real time
```

[Page 6](06-running-a-print.md) continues from here; [page 9](09-daemon.md)
runs the same printer as a daemon.

## Tests

```sh
cargo test-quick     # every host test except the slow ones
cargo test-gate      # every host test
(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)
```

Tests that need a `vcan0` interface skip themselves without it. The full
check list is in `AGENTS.md` ("Checks").

## Where things are

| path | what |
|---|---|
| `configs/printers/` | printer configs for real hardware (they also run with `--sim`) and test G-code |
| `configs/boards/` | board definition files |
| `configs/sim/` | simulator-only boards and the example printers that use them |
| `fw/` | the firmware workspace |
| `web/` | the web pages (control, calibration, monitor) |
| `docs/user/examples/` | a systemd unit and the RP2040 udev rule |
