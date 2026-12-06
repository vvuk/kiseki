# 1. Getting started

## What you need

| for | you need |
|---|---|
| host tools and tests | stable Rust 1.90 or newer (`rustup`), Linux |
| firmware | the targets `thumbv6m-none-eabi` (STM32G0, RP2040) and `thumbv7em-none-eabihf` (STM32H723) |
| a `.bin` for flashing by hand | `arm-none-eabi-objcopy`, `llvm-objcopy` or `rust-objcopy` |
| flashing with a debug probe | [`probe-rs`](https://probe.rs) and an SWD probe |
| flashing without a probe | Katapult on the board (STM32), or nothing (RP2040 ROM); see [Flashing](05-flashing.md) |
| first install or recovery of an STM32 | `dfu-util` |
| CAN | Linux SocketCAN and a USB-CAN adapter |
| the web pages | Node 22 |
| the test runner | `cargo-nextest` (`cargo install cargo-nextest --locked`) |

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf
```

Kiseki does not build or include Katapult; install it on the board
yourself with the settings on the [Flashing](05-flashing.md) page.

## The programs

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-device -p kiseki-monitor
```

CAN (SocketCAN) support is built in on Linux; nothing extra to enable.

| program | what it is | page |
|---|---|---|
| `kiseki-printer` | the printer: runs a printer config on its devices or, with `--sim`, on simulated ones. A daemon by default; `check`, `run FILE` and `exec ...` run one command and exit | [6](07-other-commands.md), [9](06-running-kiseki.md) |
| `kiseki-cli` | the client of a running `kiseki-printer`: status, G-code, files, prints, calibration, an interactive `console` and a full-screen `tui` | [9](06-running-kiseki.md) |
| `kiseki-device` | device-level debug tool: talks to one board without a printer config | [4](10-talking-to-a-device.md) |
| `kiseki-monitor` | live statistics of a print (terminal UI, web feed) | [6](07-other-commands.md#telemetry-and-the-monitor) |
| `cargo build-fw` | builds and flashes firmware, from the repository root | [2](04-building-firmware.md), [3](05-flashing.md) |

The pages write the program name for `target/release/<name>`
(`cargo run --release -p <name> -- ...` is the same).

## On the printer's computer

The programs can be built on the computer the printer is attached to, as
above. A small one (a Raspberry Pi) need not build anything: build on your
own Linux machine and copy the result over. `scripts/deploy.sh` does that
for a 64-bit ARM computer running Debian 12 (Raspberry Pi OS bookworm) or
newer:

```sh
# once, on your machine
cargo install cargo-zigbuild --locked
rustup target add aarch64-unknown-linux-gnu
# and zig on PATH (ziglang.org)

# every time: host programs, the firmware images of the config's devices,
# the web pages and configs/ go to ~/kiseki/<version>/ on the printer's computer
scripts/deploy.sh printer-host configs/printers/trident-manta-ebb36.kdl

# then, on the printer's computer
cd ~/kiseki/current
./bin/kiseki-printer --config configs/printers/trident-manta-ebb36.kdl
```

`printer-host` is the name you `ssh` to; the printer's computer needs only
ssh and rsync. `~/kiseki/current` always points at the last complete copy
(a failed or interrupted copy leaves it as it was), the five newest are
kept. Each copy replaces `configs/` wholesale: edit configs in your tree,
not on the printer's computer. Files written there that your tree does not
have (the eddy probe's calibration file) are carried into the new copy and
listed. A config file changed on the printer's computer since the last copy
stops the deploy with a list; copy the change back into your tree, or
deploy with `--overwrite-host-edits`, which keeps the changed file beside
the new one as `<file>.host-edit-<old version>`. The program names on the other pages are
`~/kiseki/current/bin/<name>` there, and the images to flash are in
`~/kiseki/current/fw/`. For real-time priority of the relay threads, grant
`rtprio` to the user there (the developer guide,
`docs/development.md` "Real-time priority for the relay threads"). Details
and the switches (`--no-fw`, `--keep N`, ...): `scripts/deploy.sh --help`
and `docs/development.md` "Developing for a printer host that cannot build".

## First commands, no hardware

`kiseki-device` without `--serial` or `--can` talks to a simulated device
inside its own process:

```sh
kiseki-device identify
kiseki-device clock        # e.g. rate 10000766.8 Hz (+76.68 ppm), max residual 268 ticks (all samples), uncertainty 13.0 us (simulated)
```

A whole simulated printer from a config, homed and moved in virtual time:

```sh
kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl check
kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim \
    exec M17 G28 "G1 X50 Y50 F6000" M114
```

```text
sim: virtual time, as fast as possible
X:50.0000 Y:50.0000 Z:3.9991 E:0.0000
machine time 36.8 s, wall time 0.4 s, 95.7x real time
```

[Page 6](07-other-commands.md) continues from here; [page 9](06-running-kiseki.md)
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
