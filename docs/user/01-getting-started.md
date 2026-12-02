# 1. Getting started

> **Hardware status:** nothing on this page needs hardware. Everything here
> was run while writing it.

This page gets the host tools built and runs the first commands against a
simulated device.

## What you need

| for | you need |
|---|---|
| host tools and tests | a stable Rust toolchain, 1.90 or newer (`rustup`); Linux |
| firmware | the Rust targets `thumbv6m-none-eabi` (STM32G0 boards) and `thumbv7em-none-eabihf` (STM32H723) |
| turning an ELF into a `.bin` | `arm-none-eabi-objcopy` (GNU Arm binutils), or `llvm-objcopy`, or `rust-objcopy` from cargo-binutils |
| image sizes, the tick-code check | `arm-none-eabi-size` or `llvm-size`; `llvm-objdump` |
| flashing and logs with a debug probe | [`probe-rs`](https://probe.rs) and an SWD probe |
| flashing without a probe | the Katapult bootloader on the board and Katapult's `scripts/flashtool.py` from your own Katapult checkout (Python 3) |
| first install or recovery over USB | `dfu-util` (STM32 ROM bootloader) |
| CAN | Linux SocketCAN and a USB-CAN adapter; build the CLI with `--features socketcan` |
| the web monitor | Node 22 |
| the Miri check only | the nightly toolchain with the `miri` component |

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf
```

Kiseki does not include or build Katapult. Install it on the board yourself,
following Katapult's own instructions, with the settings on the
[Flashing](03-flashing.md) page.

## Build the host tools

From the repository root:

```sh
cargo build -p kiseki-cli -p kiseki-monitor
```

This produces `target/debug/kiseki-cli` and `target/debug/kiseki-monitor`.
For simulated prints of large files use a release build, which is several
times faster:

```sh
cargo build --release -p kiseki-cli
```

Two optional features:

```sh
cargo build -p kiseki-cli --features socketcan     # CAN links through SocketCAN
cargo build -p kiseki-sim --features serial        # the simulator binary on a pty
```

The examples on the following pages write `kiseki-cli` for
`target/debug/kiseki-cli`; `cargo run -p kiseki-cli -- <arguments>` is
equivalent.

## First commands, no hardware

Without `--serial` or `--can`, `kiseki-cli` starts a simulated device inside
its own process and talks to that.

```sh
kiseki-cli identify
kiseki-cli clock
```

`identify` prints the device's identity and capabilities; `clock` estimates
the device's clock against the host's:

```text
rate 10000699.5 Hz (+69.95 ppm), max residual 391 ticks
```

The simulated device's clock is deliberately off by about 70 ppm, as a real
crystal might be. [Talking to a device](04-talking-to-a-device.md) explains
the output.

## A whole simulated printer

A printer config describes a machine; `--sim` simulates every device in it.

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl config
kiseki-cli --config configs/printers/ender3-skr-mini.kdl --sim gcode configs/printers/square.gcode
```

The first command loads and checks the config and prints a summary. The
second brings the simulated printer up, homes it and runs a short motion
program in virtual time:

```text
machine configured (motors released)
X:170.0000 Y:160.0000 Z:8.0000 E:0.0000
15 lines; machine time 14.431 s, wall 0.517 s (27.9x); ... virtual time
```

[Running a print on the simulator](06-running-a-print.md) continues from
here.

## Run the tests

```sh
cargo test --workspace
```

This runs every host test, including end-to-end tests of whole simulated
printers. Tests that need a virtual CAN interface skip themselves when
`vcan0` is absent. The firmware workspace has its own tests:

```sh
(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)
```

The full set of checks the project runs before landing a change is in
`AGENTS.md` ("Checks") and explained in the developer guide's
[Simulator and tests](../dev/10-simulator-and-tests.md).

## Where things are

| path | what |
|---|---|
| `configs/printers/` | printer configs for real hardware (they also run under `--sim`) and test G-code |
| `configs/boards/` | board definition files |
| `configs/sim/` | simulator-only boards and the example printers that need them |
| `fw/` | the firmware workspace (its own Cargo workspace) |
| `web/` | the web front end for the monitor |
| `docs/` | design documents; these guides |

## Not yet

There is no host daemon, no API and no installer. `kiseki-cli` is a debug
tool that runs one session and exits; it is the only way to drive a printer
today.
