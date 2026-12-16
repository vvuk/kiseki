# Kiseki

Kiseki is a new 3D-printer control stack written in Rust: firmware for the
printer's microcontroller boards plus a host program on a small Linux machine
(e.g. a Raspberry Pi). The host does all planning; the boards execute timed
motion and I/O. The feature baseline is Klipper/Kalico; the design and code
are new.

## Status

Early, and meant for testers. A whole printer runs end to end on the
simulator. On real hardware two printers have printed: an Ender 3 (BTT
SKR Mini E3 V3.0 with a BTT Eddy USB probe) printed simple test files, and
a Sovol Zero (main board on USB, toolhead on CAN, Z homed on its eddy
probe) has printed several objects. The Voron Trident's boards (Manta M8P
V2.0, EBB36) and the Octopus H723 build but have never run. Input shaping,
pressure advance, Z tilt and bed mesh have run only on the simulator.
[Hardware status](docs/user/11-hardware-status.md) says exactly what has
run.

**Read [Safety and limits](docs/user/02-safety-and-limits.md) before you
connect real motors or heaters.**

## Install

On a Linux computer (64-bit x86 or ARM, glibc 2.31 or newer, such as Debian
11 or newer or the 64-bit Raspberry Pi OS; not a 32-bit OS) or a Mac with
Apple silicon:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
```

This installs the latest release into `~/kiseki` and puts `~/kiseki/bin`
on your `PATH` (open a new shell afterwards). For a specific or
pre-release tag, run the installer with `KISEKI_VERSION=<tag>`
(`... | KISEKI_VERSION=<tag> bash`). The details are in
[Getting started](docs/user/01-getting-started.md#installing-a-release).

## Try it with a simulated printer

No hardware needed. Every shipped printer config also runs with `--sim`,
on simulated boards that run the same device logic as the firmware.

Run a few commands once, in virtual time (much faster than real time):

```sh
ks-printer exec --config ~/kiseki/configs/printers/ender3-skr-mini-test-fixture.kdl --sim \
    M17 G28 "G1 X50 Y50 F6000" M114
```

Or start the daemon and talk to it, as you would with a real printer
(if you installed the service, `systemctl --user stop kiseki` first: it
holds the same socket and port):

```sh
ks-printer serve --config ~/kiseki/configs/printers/ender3-skr-mini-test-fixture.kdl --sim
```

In a second terminal:

```sh
ks status
ks console                 # type G-code and commands; `quit` or Ctrl-D leaves
```

and open `http://127.0.0.1:8780/` in a browser on the same computer for
the web pages. The release ships no test G-code: to print, take a file
from your slicer (for a 235 mm bed) and `ks upload part.gcode` then
`ks print part.gcode` (the daemon runs at real speed, so this takes as
long as on a printer; `serve --sim-pace 20` runs 20 times faster), or run
it in one shot, as fast as possible, with
`ks-printer run --config ... --sim part.gcode`. Ctrl-C stops the daemon.
[Getting started](docs/user/01-getting-started.md#a-first-session-on-the-simulator)
has more.

## Set up a real printer

1. **Install** on the printer's computer with the line above. The
   installer also writes an empty printer config
   `~/.config/kiseki/printer.kdl`, offers the systemd user unit
   (`kiseki.service`) and, optionally, the Rust toolchain for building
   firmware there. Your user must be in the `dialout` group (`uucp` on
   some distributions) to open the boards: `sudo usermod -aG dialout
   $USER`, then log in again.
   ([Getting started](docs/user/01-getting-started.md#installing-a-release))
2. **Describe your printer** in `~/.config/kiseki/printer.kdl`: include the
   shipped config of your printer (found in the package by its path under
   `configs/`) and set what is yours, such as each board's device id, then
   check it:
   ```kdl
   format-version 1
   include "printers/sovol-zero.kdl"
   device "main" { link "usb" id="my-zero"; }
   ```
   ```sh
   ks-printer check
   ```
   ([Printer configuration](docs/user/03-printer-configuration.md#the-example-configs))
3. **Get the firmware images**, one of three ways
   ([Building firmware](docs/user/04-building-firmware.md),
   [Building on another machine](docs/user/05-flashing.md#building-on-another-machine)):
   * on the printer's computer, if you let the installer set up Rust:
     `ks-fw flash` (step 5) builds what it needs; slow on a small computer
     (said no? `curl ... | KISEKI_FORCE=1 KISEKI_RUST=yes bash`);
   * **with a remote builder**, for a printer computer that cannot build
     Rust: install the printer's release on a Linux or Mac desktop
     (`... | KISEKI_VERSION=<tag> bash`, `<tag>` being the `id` line of
     `~/kiseki/RELEASE` on the printer; yes to Rust, no to the service),
     then run `ks-fw build --use-remote-builder` on the printer and the
     command it prints, `ks-fw remote-builder --printer <printer-host>`,
     on the desktop (either order). The printer waits on port 8781, the
     desktop builds and sends the images back, and the printer stores
     them for the flash; the desktop keeps waiting for more until Ctrl-C.
     No authentication: use it on a network you trust. New, not yet run
     with a real printer (hardware tests 400, 401, 416);
   * by hand: `ks-fw build-request --out req.zip` on the printer,
     `ks-fw build req.zip --out images.zip` on the desktop,
     `ks-fw import images.zip` on the printer.
4. **CAN toolhead**: set up the CAN interface so that it comes back after
   every reset
   ([Printer configuration](docs/user/03-printer-configuration.md#setting-up-the-interface-so-that-it-survives-a-reset)).
5. **Flash** every board of the config (`--dry-run` shows the plan first):
   ```sh
   ks-fw flash --dry-run
   ks-fw flash
   ```
   **Flashing resets the board, which releases the motors: a Z axis
   without a brake drops.** Stop the service first (`systemctl --user stop
   kiseki`). **A board that still runs other firmware** (Klipper, stock)
   is flashed once by hand: stop and disable that firmware's services,
   put the board into its bootloader (Katapult, or BOOT on an RP2040) and
   flash it alone with `--device NAME`, `--port`, `--katapult-uuid` or
   `--usb-path`, and `--yes`; a mainboard that is the CAN adapter first,
   then the CAN interface, then the toolhead. An STM32 board without
   Katapult needs it installed first. After that, plain `ks-fw flash`
   does every board
   ([First flash from other firmware](docs/user/05-flashing.md#first-flash-from-other-firmware),
   [Flashing](docs/user/05-flashing.md)).
6. **Start the service** and look at the printer:
   ```sh
   systemctl --user start kiseki
   sudo loginctl enable-linger $USER
   ks status
   ```
   Lingering keeps the user service running after you log out (else a
   print stops with your ssh session) and starts it at boot. Its messages:
   `journalctl --user -u kiseki -f`. The web pages are at
   `http://127.0.0.1:8780/` on the printer's computer. The daemon listens
   on loopback only; to reach it from another machine use `ssh -L
   8780:127.0.0.1:8780 <printer-host>`, or open it to the network: add
   `--listen 0.0.0.0` to `ExecStart` in
   `~/.config/systemd/user/kiseki.service`, make an API token
   (`ks-printer token add laptop`), then `systemctl --user daemon-reload`
   and restart the service
   ([Access](docs/user/06-running-kiseki.md#access)).
7. **Calibrate and print**: calibrate the eddy probe if the printer has
   one, home, then upload and print a file (with a token-protected port,
   upload through the web page or `curl`; `ks upload` cannot send a
   token yet)
   ([Calibrating the eddy probe](docs/user/06-running-kiseki.md#calibrating-the-eddy-probe),
   [Homing](docs/user/06-running-kiseki.md#homing),
   [Printing](docs/user/06-running-kiseki.md#printing)).

## For developers

Building from source needs a recent stable Rust (1.95 or newer):

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-device
cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

From a checkout the programs are `target/release/ks-printer` and so on,
and firmware is built with `cargo fw` from the repository root.
[Getting started](docs/user/01-getting-started.md#building-from-source)
covers the build, `scripts/deploy.sh` and release packages;
[`docs/development.md`](docs/development.md) the checks and tests. The
board-level debug tool `ks-device` (also with a simulated device, `--sim`)
is in [Talking to a device](docs/user/10-talking-to-a-device.md); the
firmware itself in [`fw/README.md`](fw/README.md).

## Documentation

The [user guide](docs/user/README.md) explains setting up and running a
printer. Design and internals are in [`docs/`](docs/): start with
[`docs/overview.md`](docs/overview.md). The wire protocol is in
[`docs/protocol.md`](docs/protocol.md).

## Licence

Mozilla Public License 2.0 (MPL-2.0); see [`LICENSE`](LICENSE).
