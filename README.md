# Kiseki

Kiseki is control software for 3D printers, written in Rust. A host
program on a small Linux computer, such as a Raspberry Pi, reads G-code
and plans every move. Firmware on the printer's controller boards carries
the moves out at the planned times. The feature baseline is
Klipper/Kalico; the design and code are new.

[![Discord](https://img.shields.io/badge/Discord-join%20the%20chat-5865F2?logo=discord&logoColor=white)](https://discord.gg/E65Nm6PwWa)

Questions, test reports and discussion go on the
[Kiseki Discord](https://discord.gg/E65Nm6PwWa).

## Status

Kiseki is young, and meant for people willing to test it. Two printers
print with it: a Sovol Zero and an Ender 3. Several more boards have
firmware but have not yet run on a printer, and some features have so
far run only on the simulator.
[Hardware status](docs/user/14-hardware-status.md) says which. Read
[Safety and limits](docs/user/02-safety-and-limits.md) before you connect
motors or heaters.

## Install

On 64-bit Linux (x86 or ARM, glibc 2.31 or newer: Debian 11 or newer, or
the 64-bit Raspberry Pi OS) or on a Mac with Apple silicon:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
```

This installs the latest release into `~/kiseki` and puts `~/kiseki/bin`
on your `PATH`; open a new shell afterwards. To install a particular
release or a pre-release, add `KISEKI_VERSION=<tag>` before `bash`.
[Getting started](docs/user/01-getting-started.md) explains the rest,
including how to set up a real printer.

## Try it on the simulator

You need no printer. Every shipped printer config also runs on simulated
boards, which run the same device logic as the firmware. Start the
printer daemon on a simulated Sovol Zero:

```sh
ks-printer serve --config ~/kiseki/configs/printers/sovol-zero.kdl --sim
```

If you installed the service, stop it first with
`systemctl --user stop kiseki`. The daemon keeps running in this
terminal; Ctrl-C stops it.

Then open the web interface at `http://127.0.0.1:8780/` in a browser on
the same computer, or at `http://<this computer>:8780/` from another
one. The password is `kiseki` until you set your own. Type `M17` in the
Console panel to enable the motors, then press **Home all** in the
Toolhead panel. After that you can move the toolhead, heat, and upload
and print a G-code file.

The same printer answers on the command line. In a second terminal, try
`ks status`, or `ks console` for a G-code prompt.
[A first session on the simulator](docs/user/01-getting-started.md#a-first-session-on-the-simulator)
goes further.

## Documentation

* The [user guide](docs/user/README.md) explains how to install Kiseki,
  describe your printer, flash its boards and print.
* The [developer guide](docs/dev/README.md) explains how Kiseki works
  inside. [`docs/overview.md`](docs/overview.md) is the place to start,
  and [`docs/decisions.md`](docs/decisions.md) records what is decided.
* The firmware is described in [`fw/README.md`](fw/README.md).

## Building from source

Building needs stable Rust 1.95 or newer, and on x86_64 Linux the `mold`
linker. From the repository root:

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-tui -p kiseki-device
cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

The programs are then in `target/release/`, and `cargo fw` builds and
flashes firmware. [Building from source](docs/user/01-getting-started.md#building-from-source)
lists what firmware and the web interface need, and
[`docs/development.md`](docs/development.md) explains the checks and
tests.

## Licence

Mozilla Public License 2.0 (MPL-2.0); see [`LICENSE`](LICENSE).
