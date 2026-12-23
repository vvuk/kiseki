# 1. Getting started

Kiseki has two parts. A host program, `ks-printer`, runs on a Linux
computer. It reads the printer config, interprets G-code and plans every
move. Firmware runs on each of the printer's controller boards and carries
out what the host sends. Kiseki calls each such board a *device*.

You can try Kiseki without a printer. It includes a simulator that runs a
whole printer on your computer, with the same device logic as the
firmware.

This chapter takes you from nothing to a simulated printer, and then to a
real one. Read it in order. The sections after
[Setting up a real printer](#setting-up-a-real-printer) are reference:
what the installer does in detail, the data directory, building from
source and deploying from a checkout.

## Installing a release

Releases are built for 64-bit Linux on x86 and ARM, and for macOS on
Apple silicon. On Linux they need glibc 2.31 or newer: Debian 11 or
newer, or the 64-bit Raspberry Pi OS. The 32-bit Raspberry Pi OS is not
supported.

On the computer that will run the printer, or on any of these computers
if you only want to try the simulator, run:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
```

This installs the latest release into `~/kiseki` and puts `~/kiseki/bin`
on your `PATH`. Open a new shell afterwards so that the programs are
found. The installer then asks two questions:

* whether to install the systemd user service `kiseki.service`, which
  runs the printer when the computer starts. Say yes on the printer's
  computer. It will not start until you have described your printer;
* whether to install Rust, so that this computer can build firmware.
  This is optional. A small computer can have its firmware built on
  another machine instead (step 3 of
  [Setting up a real printer](#setting-up-a-real-printer)).

The installer also creates an empty printer config,
`~/.config/kiseki/printer.kdl`, if you have none.

To install a particular release, or a pre-release (which "latest" never
picks), name its tag:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | KISEKI_VERSION=<tag> bash
```

Running the installer again upgrades Kiseki. Your printer config, the
service, your changes to the shipped configs and the
[data directory](#the-data-directory) are kept.
[Installing from a release package](#installing-from-a-release-package)
describes everything the installer does.

> **Note:** older releases kept the daemon on its own computer unless
> told otherwise. The daemon now listens on every address of the
> computer by default, behind the password `kiseki` unless your config
> sets its own. A kept service without `--listen` is therefore on the
> network after an upgrade from such a release. Set your own password
> ([Access](06-running-kiseki.md#access)), or add `--listen 127.0.0.1`
> to the service's `ExecStart` line to keep the daemon local. A config
> with `machine { password #false }` and no API token stops the daemon
> from starting until you do one of these, and the journal says so.

### The programs

After an install the programs are on your `PATH`, and this guide calls
them by name. In a checkout of the source they are
`target/release/ks-printer` and so on, and `ks-fw` is `cargo fw`, run
from the repository root.

| program | what it does | chapter |
|---|---|---|
| `ks-printer` | Runs the printer a config describes, on real devices or, with `--sim`, on simulated ones. | [Running Kiseki](06-running-kiseki.md), [Other commands](10-other-commands.md) |
| `ks` | Talks to a running `ks-printer`: status, G-code, files, prints, calibration, an interactive console. `ks monitor` shows a running printer's live statistics. | [Running Kiseki](06-running-kiseki.md), [Other commands](10-other-commands.md) |
| `ks-tui` | A full-screen terminal front end for a running `ks-printer`. `ks tui` starts it. | [The terminal interface](08-terminal-interface.md) |
| `ks-fw` | Builds firmware images and flashes them to the boards. | [Building firmware](04-building-firmware.md), [Flashing](05-flashing.md) |
| `ks-device` | A debugging tool that talks to one board, without a printer config. | [Talking to a device](13-talking-to-a-device.md) |
| `ks-moonraker` | A Moonraker-compatible API, for the Fluidd and Mainsail web front ends. | [Fluidd and Mainsail](16-moonraker-shim.md) |
| `ks-gui` | A touchscreen front end for a running `ks-printer`, on a display attached to the printer's computer. Linux only. | [The touchscreen interface](17-touchscreen-interface.md) |

## A first session on the simulator

Every printer config that Kiseki ships also runs on simulated devices
when you add `--sim`. The installed configs are in
`~/kiseki/configs/printers/`. This session uses `sovol-zero.kdl`, a
small CoreXY printer with a toolhead board on CAN and an eddy probe.

A printer is run by a *daemon*, `ks-printer serve`: a program that keeps
running and owns the printer. The web interface and the `ks` command
both talk to it. If you installed the service, stop it first with
`systemctl --user stop kiseki`. The service starts at your next login,
even while the printer config is still empty, and a running service
holds the socket and port that a second daemon needs. Then start the
daemon on the simulator:

```sh
ks-printer serve --config ~/kiseki/configs/printers/sovol-zero.kdl --sim
```

After the config's warnings it prints where it listens:

```text
sim: virtual time, paced at 1x real time

Printer `sovol-zero`
G-code files in /home/you/.local/share/kiseki/sovol-zero/gcode
      api: /run/user/1000/kiseki.sock (mode 0600)
      api: ws://127.0.0.1:8780/api/ws
telemetry: http://127.0.0.1:8780/#/monitor
  web app: http://127.0.0.1:8780/
```

The daemon stays in this terminal. Ctrl-C stops it.

### The web interface

Open `http://127.0.0.1:8780/` in a browser on the same computer, or
`http://<this computer>:8780/` from another one on the network. Enter
the password `kiseki`; the daemon warns that it is the default.

The Dashboard shows the simulated printer: its state, temperatures,
toolhead position and a console. The motors start released; homing turns
them on. Press **Home all** in the Toolhead panel.
Homing takes about 20 seconds, because the daemon runs the simulator at
real speed. After that you can jog the toolhead and set a heater target
in the Temperatures panel.
[The web interface](07-web-interface.md) describes every panel.

### The command line

`ks` talks to the same daemon. In a second terminal:

```sh
ks status
ks enable
ks home
ks console
```

`ks console` gives you a prompt that accepts G-code and `ks` commands.
Type `quit` or press Ctrl-D to leave it.

### A print

A release ships no G-code to print. Slice a part for a 152 mm bed, the
bed of this printer, and upload it in the web interface's Files panel,
or send it from the command line:

```sh
ks upload part.gcode
ks print part.gcode
```

The print takes as long as it would on a printer, heating included.
`ks print` follows it to the end. Add `--sim-pace 20` to the `serve`
command to run 20 times faster.

### Without a daemon

`ks-printer` also has one-shot modes that need no daemon. They run the
simulator in virtual time, as fast as your computer allows. `check`
loads and validates a config and opens no device:

```sh
ks-printer check --config ~/kiseki/configs/printers/sovol-zero.kdl
```

`exec` runs a few commands and exits. These enable the motors, home,
move, and report the position:

```sh
ks-printer exec --config ~/kiseki/configs/printers/sovol-zero.kdl --sim \
    M17 G28 "G1 X50 Y50 F6000" M114
```

```text
sim: virtual time, as fast as possible
X:50.0000 Y:50.0000 Z:4.0004 E:0.0000
machine time 23.3 s, wall time 2.3 s, 9.9x real time
```

The last line shows the virtual time at work: 23 seconds of printer time
pass in a few seconds or less, depending on your computer.

`run` prints a whole file the same way:

```sh
ks-printer run --config ~/kiseki/configs/printers/sovol-zero.kdl --sim part.gcode
```

[Running Kiseki](06-running-kiseki.md) explains the daemon and `ks`;
[The web interface](07-web-interface.md) and
[The terminal interface](08-terminal-interface.md) describe the two
front ends.

## Setting up a real printer

Read [Safety and limits](02-safety-and-limits.md) before you connect a
real motor or heater. [Hardware status](14-hardware-status.md) lists the
boards and features that have run on real printers.

Depending on your printer, you may need more than the release:

| to | you need |
|---|---|
| flash an STM32 board | Katapult installed on the board, or [`probe-rs`](https://probe.rs) and an SWD debug probe |
| install Katapult, or recover a board | `dfu-util` |
| flash an RP2040 board | the udev rule `60-kiseki-rp2040.rules`, installed once per computer ([Flashing](05-flashing.md)) |
| use CAN | Linux SocketCAN, and a USB CAN adapter or a mainboard that bridges CAN |

Kiseki neither builds nor ships Katapult. Install it on the board
yourself, with the settings in
[Installing Katapult](05-flashing.md#installing-katapult).

The steps are these.

1. **Install** Kiseki on the printer's computer, as in
   [Installing a release](#installing-a-release). The daemon and `ks-fw`
   open the boards' serial devices, so your user must be in the `dialout`
   group (`uucp` on some distributions). Add yourself and log in again:

   ```sh
   sudo usermod -aG dialout $USER
   ```

   `id` shows your groups. The first user of Raspberry Pi OS is already
   in `dialout`.

2. **Describe the printer** in `~/.config/kiseki/printer.kdl`. Include
   the shipped config of your printer, and set what belongs to your
   machine alone. The most common such setting is each board's *device
   id*: a name you choose, which is built into the board's firmware and
   lets the host find it. For a Sovol Zero:

   ```kdl
   format-version 1
   include "printers/sovol-zero.kdl"
   device "main" { link "usb" id="my-zero"; }
   ```

   The `device` line replaces only the mainboard's `link`. The rest of
   the shipped device stays, and the toolhead keeps its own id,
   `zero-toolhead`. The programs find `printers/<name>.kdl` in the
   installed package by themselves.
   [Printer configuration](03-printer-configuration.md) explains every
   setting, and
   [Your own printer's file](03d-your-own-printers-file.md) lists the
   shipped configs. Check the file:

   ```sh
   ks-printer check
   ```

   `ks-printer` and `ks-fw` read this file whenever you give them no
   `--config`.

3. **Get the firmware images.** There are three ways.

   * **On the printer's computer.** If you let the installer set up
     Rust, there is nothing to do now: `ks-fw flash` in step 5 builds
     what it needs. A build on a small computer can take more than
     ten minutes. If you said no to Rust and want it now, run the
     installer again with `KISEKI_FORCE=1 KISEKI_RUST=yes` before `bash`.
   * **With a remote builder,** when the printer's computer cannot build.
     On a Linux or macOS desktop, install the same release as the
     printer: its tag is the `id` line of `~/kiseki/RELEASE` on the
     printer, and a desktop with another release is refused. Say yes to
     Rust there, and no to the service. Then run, in either order:

     ```sh
     ks-fw build --use-remote-builder                # on the printer
     ks-fw remote-builder --printer <printer-host>   # on the desktop
     ```

     The printer waits on port 8781 and prints the exact command for the
     desktop. The desktop builds the images and sends them back; the
     printer stores them where `ks-fw flash` finds them, and exits. The
     desktop keeps waiting for more builds until you press Ctrl-C. There
     is no authentication, so use this only on a network you trust.
   * **By hand,** with one zip file in each direction: run
     `ks-fw build-request --out req.zip` on the printer,
     `ks-fw build req.zip --out images.zip` on the desktop, and
     `ks-fw import images.zip` on the printer.

   Building on another machine has not yet been tested with a real
   printer. [Building firmware](04-building-firmware.md) and
   [Building on another machine](05-flashing.md#building-on-another-machine)
   have the details.

4. **Set up the CAN interface,** if a board is on CAN, so that it comes
   back after every reset.
   [A mainboard as the CAN adapter](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset)
   explains how.

5. **Flash** every board of the config. Stop the daemon first, because it
   owns the boards: `systemctl --user stop kiseki`. Then look at the
   plan, which touches nothing, and flash:

   ```sh
   ks-fw flash --dry-run
   ks-fw flash
   ```

   If the printer runs Klipper now,
   [Migrating from Klipper](20-migrating-from-klipper.md) goes through
   the whole move.

   Plain `ks-fw flash` reaches a board's bootloader only through a
   running Kiseki image. A board that still runs other firmware, such as
   Klipper or the maker's own, needs a different first flash.

   A board that runs Klipper and already has Katapult can be moved in
   one run, by naming its serial port or its Katapult UUID; see
   [A USB board running Klipper](05-flashing.md#a-usb-board-running-klipper)
   and [A CAN board running Klipper](05-flashing.md#a-can-board-running-klipper).
   For every other board:

   * stop and disable the other firmware's services on this computer, so
     that nothing holds the serial ports or `can0`;
   * install Katapult first on an STM32 board that does not have it;
   * put each board into its bootloader by hand, and flash it alone,
     with `--device NAME`, `--yes` and the option that names the waiting
     board (`--port`, `--katapult-uuid` or `--usb-path`);
   * on a printer whose mainboard bridges CAN, flash the mainboard
     first, then set up the CAN interface (step 4), then flash the
     toolhead.

   [First flash from other firmware](05-flashing.md#first-flash-from-other-firmware)
   gives the commands. From then on, `ks-fw flash` alone updates every
   board.

6. **Start the service** and check the printer:

   ```sh
   systemctl --user start kiseki
   sudo loginctl enable-linger $USER
   ks status
   ```

   `kiseki` is a user service. Without *lingering* it stops when you log
   out, cancelling any print, and it does not start at boot.
   `enable-linger` changes that, once and for all. To see the daemon's
   messages, for example why it did not start, use
   `systemctl --user status kiseki` or `journalctl --user -u kiseki -f`.

   The daemon listens on every address of the printer's computer. Open
   `http://<printer-address>:8780/` from any computer on the network; a
   host name such as `http://printer.local:8780/` works too. Log in with
   the password, or with an API token made by
   `ks-printer token add --config CONFIG laptop`. Set your own password
   in the printer config, `machine { password "..." }`. Until you do,
   the password is `kiseki`, and the daemon warns about it.

   To keep the daemon on the printer's computer only, add
   `--listen 127.0.0.1` to the `ExecStart` line of
   `~/.config/systemd/user/kiseki.service`, then run
   `systemctl --user daemon-reload` and
   `systemctl --user restart kiseki`. The installer never rewrites an
   existing unit, so the change stays. From another computer, forward
   the port over ssh and open `http://127.0.0.1:8780/` there:

   ```sh
   ssh -L 8780:127.0.0.1:8780 <printer-host>
   ```

   [Access](06-running-kiseki.md#access) explains the password, API
   tokens and origins.

7. **Calibrate, home and print.** If the printer homes Z with an eddy
   probe, calibrate it first
   ([Calibrating the eddy probe](19a-eddy-probe.md#calibrating-the-eddy-probe)). Then
   home ([Homing](06-running-kiseki.md#homing)), upload a file and print
   it ([Printing](06-running-kiseki.md#printing)). You can upload in the
   web interface, or with `ks upload part.gcode`. From another computer,
   or to a port that needs a login, add `--http <printer>:8780` and give
   the password or a token in `KISEKI_TOKEN`:

   ```sh
   read -rs KISEKI_TOKEN && export KISEKI_TOKEN
   ks upload --http <printer>:8780 part.gcode
   ```

   `--token` works as well, but shows the secret in the process list.

## Installing from a release package

This section describes what [the installer](#installing-a-release) does,
for when you need the detail.

A *release package* is a single archive that holds the programs, the
shipped configs, the web interface and the firmware source. It holds no
firmware images: firmware is built for your printer, on the printer's
computer or elsewhere.

Every tagged release (`v*`) has packages on its GitHub releases page:

| package | for |
|---|---|
| `kiseki-<tag>-x86_64-unknown-linux-gnu.2.31.tar.gz` | 64-bit x86 Linux |
| `kiseki-<tag>-aarch64-unknown-linux-gnu.2.31.tar.gz` | 64-bit ARM Linux, such as a Raspberry Pi |
| `kiseki-<tag>-aarch64-apple-darwin.tar.gz` | macOS on Apple silicon |

The Linux programs run with glibc 2.31 or newer (Debian 11 or newer). On
macOS, plugin programs and motion stages, CAN, sensors wired to the
computer itself (`link "process"`) and flashing an RP2040 through its ROM
bootloader are not available. There is no Windows package.

### What the installer does

`scripts/install.sh` picks the package for the machine and checks it
before it changes anything. It refuses an existing `~/kiseki` that is not
a release install, such as a checkout or a `deploy.sh` tree. The
releases carry no checksum: the download is trusted on HTTPS alone.

**Upgrades.** An upgrade, or a downgrade, moves the old tree to
`~/kiseki.prev`, and the next upgrade replaces that. Copy out anything
else you keep in `~/kiseki`. If `~/kiseki.prev` exists and is not a
release install, the upgrade stops before it changes anything.

The installer carries your files in `configs/` into the new tree:

* a file or link the release does not ship is copied over (empty
  directories are not);
* a file the release ships and you changed stays yours, and the
  release's copy is written beside it as `<name>.new`. The installer
  lists these at the end, for you to merge. It tells your changes from
  the shipped files by `CONFIGS.sha256`; an old install without that
  list counts any file that differs as changed;
* a file you did not change takes the release's copy.

Saved firmware images, the firmware build cache and print files live in
the [data directory](#the-data-directory), outside `~/kiseki`, and an
upgrade leaves them alone. A `builds/` or `fw/target/` directory of an
older install is not carried over.

A running `kiseki` service is stopped only after the installer asks,
because that cancels a print. It is started again afterwards, also when
the install fails. A `ks-printer serve` you started by hand is not
stopped; the installer warns about it.

**The `PATH`.** The installer appends one line, marked
`# kiseki-install`, to each of `~/.profile`, `~/.bash_profile` and
`~/.bashrc` that exists, creating `~/.profile` when none does. It adds
the line to zsh's `.zshenv` (in `$ZDOTDIR` when that is set) when your
login shell is zsh or the file exists. The line adds `~/kiseki/bin` only
when `PATH` does not have it yet, so a profile read twice does not grow
`PATH`. Details:

* a rerun changes nothing, and an install into another `KISEKI_DIR`
  rewrites the marked line;
* a profile that already names the directory is left alone, and a
  symbolic link to a profile is written through;
* a `KISEKI_DIR` with characters other than letters, digits and
  `. _ / + @ , -` is not written into a profile, and the installer says
  so.

The installer names the files it changed. Open a new shell, or run
`. ~/.profile`, and `ks-printer`, `ks`, `ks-tui`, `ks-fw`, `ks-device`,
`ks-moonraker` and, on Linux, `ks-gui` run by name.

**The printer config.** Every program reads
`~/.config/kiseki/printer.kdl` (under `$XDG_CONFIG_HOME` when that is
set) when given no `--config`. When the file does not exist, the
installer creates it and its directory, on every platform. It holds a
few comment lines, `format-version 1` and the line
`// include "printers/<name>.kdl"`, and no printer. `ks-printer check`
then answers that no printer is configured yet, and says how to fix it.
An existing file, or a symbolic link, is never touched.

The package's programs look for included files in its `configs/`
directory, and for board files in `configs/boards/`, by themselves.

**The service.** The unit, `~/.config/systemd/user/kiseki.service`,
runs `ks-printer serve` with `KISEKI_CONFIG` set to the printer config
and no other option. It also sets `KISEKI_DATA` to the data directory
the installer found ([The data directory](#the-data-directory)).

While the printer config has no printer in it (nothing but comments,
blank lines and a `format-version` line, as the installer wrote it), the
service is enabled but not started, and the installer prints how to
start it. An enabled service also starts at your next login, or at boot
with lingering. It then waits, showing the "no printer is configured
yet" error, until you configure the file.

The installer writes the unit only when there is none. An existing unit,
whoever wrote it, is kept on every upgrade, like your printer config. A
unit of an older install that passes `--board-dir` keeps working. To have
the next install write a new unit (after changing `KISEKI_DIR`, for
example), remove the old one. When the systemd user manager cannot be
reached, as under `sudo` or over `ssh` without a login session, the
installer skips the service with a warning.

**Rust.** Last, the installer checks what a firmware build on this
computer needs ([below](#building-firmware-on-the-printers-computer)):
`rustup`, Rust 1.95 or newer, the three firmware targets and
`llvm-tools`. It checks the toolchain `ks-fw` will build with, which is
the one `cargo` picks in the package's `fw/` directory: your default
toolchain unless an override says otherwise. `rustup show
active-toolchain` in that directory names it, and so does the installer.

If something is missing, the installer says what, says that this step is
optional, and offers to install it into your home directory. If you
agree, it:

* installs `rustup` with its official installer (from
  `https://sh.rustup.rs`, run with `-y`) when there is none;
* runs `rustup default stable` when no toolchain is active, and installs
  the active toolchain when it is named but missing;
* runs `rustup update` on the toolchain only when it is a stable one
  that is too old;
* adds the missing targets and `llvm-tools` to that toolchain.

An active toolchain older than 1.95 that an update does not bring
forward, such as a pinned `1.85.0` or an old dated nightly, is only
reported, with the commands to switch to stable. When `cargo` is in
`~/.cargo/bin` but not on the shell's `PATH`, the installer says so:
open a new shell, or run `. ~/.cargo/env`. It never uses `sudo`, so a
missing C compiler is only reported, with the command that installs it.

A failure in this step leaves the installed package as it is, exits with
status 0 and prints the commands to finish by hand. A rerun of the same
release stops before this step. To be offered Rust again later, run the
installer with `KISEKI_FORCE=1 KISEKI_RUST=yes`.

### Installer settings

The installer reads its questions' answers from the terminal; without a
terminal every answer is no. These environment variables answer or
override them. `install.sh --help` lists them too.

| variable | effect |
|---|---|
| `KISEKI_VERSION=<tag>` | install this release instead of the latest |
| `KISEKI_DIR=<path>` | install here instead of `~/kiseki`. No `.` or `..` components. The unit is written only for a path without white space or any of `% $ \ " '`. |
| `KISEKI_SERVICE=yes\|no` | install the service, or not, without asking |
| `KISEKI_RUST=yes\|no` | set up Rust for firmware builds, or not, without asking |
| `KISEKI_YES=1` | answer every question yes |
| `KISEKI_FORCE=1` | reinstall the release that is already installed |
| `KISEKI_NO_MODIFY_PATH=1` | leave the shell profiles alone |

### What a package holds

A package unpacks to a directory `kiseki/`:

| path | contents |
|---|---|
| `bin/` | `ks-printer`, `ks`, `ks-tui`, `ks-device`, `ks-fw`, `ks-moonraker`, and in a Linux package `ks-gui` |
| `configs/` | the shipped configs. The programs search it for included files, and `configs/boards/` for board files, after every other place, so `include "printers/<name>.kdl"` works from a config anywhere. |
| `web/dist/` | the web interface |
| `fw/`, `crates/`, `Cargo.toml` | the firmware source, and the host crates it uses |
| `.cargo/config.toml` | in a package with vendored sources: tells cargo to take the crates.io dependencies from `fw/vendor/` |
| `CONFIGS.sha256` | the SHA-256 of every file under `configs/`; an upgrade tells your changes from shipped files by it |
| `RELEASE` | the version, the target, the commit, and whether the sources are vendored |
| `LICENSE` | the Mozilla Public License 2.0: the licence of Kiseki's source and of every program but `ks-gui` |
| `NOTICE` | which licence covers what. `ks-gui` links the Slint toolkit, which it uses under the GNU General Public License version 3, so the `ks-gui` binary is distributed under that licence; its source is the Kiseki repository at the commit `RELEASE` names. |
| `licences/` | `GPL-3.0.txt` (the licence of `ks-gui`) and `Inter-OFL.txt` (the licence of the font built into it), in a Linux package; `THIRD-PARTY-<program>.txt` for every program in `bin/`: the crates it is built from, their licences and licence texts |

### Building firmware on the printer's computer

To build firmware on the printer's computer, you need:

* Rust from `rustup`, stable 1.95 or newer (the vendored `kdl` crate
  requires it);
* a C toolchain for the host, because rustc links the build scripts with
  `cc` (`apt install build-essential`, or your distribution's `gcc`);
* the three firmware targets, and the LLVM tools.

The installer offers all of these but the C toolchain
([What the installer does](#what-the-installer-does)). By hand:

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi
rustup component add llvm-tools
```

The LLVM tools are needed only for images that run the stack frame
check, which today is the Sovol Zero toolhead. Nothing else is needed:
the firmware's cargo configuration calls only a shell script in `fw/`.

By default a package holds every crates.io dependency of the firmware,
in `fw/vendor/`, so a build needs no network. A package made with
`--no-vendor` is about a fifth of the size, but its first firmware build
downloads the dependencies.

`ks-fw` takes the same arguments as `cargo fw` and runs from anywhere:

```sh
ks-fw build --config configs/printers/trident-manta-ebb36.kdl --device main --out images
ks-fw flash --config configs/printers/trident-manta-ebb36.kdl --device main
```

`ks-fw` finds `fw/` and `configs/` beside its own `bin/` directory. To
run it from somewhere else, make a symbolic link to it; a copy does not
find them. Every program of the package finds its `configs/` directory
by the same rule.

Every image `ks-fw` builds is kept in the data directory, in
`firmware-builds/<YYYYMMDD>-<release id>/`, named after the package's
build date and id. `ks-fw build --config <config>` without `--device`
builds every device of the config, and with `--out DIR` it puts the
images only in `DIR`. `ks-fw flash` uses a kept image when it was built
from exactly the same firmware source (`ks-fw source-id` names it),
config and options, instead of building again; `--force-rebuild` builds
anyway. You may delete old `firmware-builds/` directories, or all of
them: a missing image is built again.
[Flashing](05-flashing.md) says more about saved images.

A build writes cargo's output to `fw-target/` in the data directory,
unless `CARGO_TARGET_DIR` or cargo's `build.target-dir` says otherwise.

### Making a package yourself

To make a package from your own checkout, your machine needs the tools
of [`deploy.sh`](#deploying-from-a-checkout), and also `jj`, `python3`
and Node 22 for the web interface. Name the target:

```sh
scripts/build-release-package.sh aarch64-unknown-linux-gnu.2.31
```

The target is a Rust target triple, optionally followed by the oldest
glibc version the programs must run with, in cargo-zigbuild's form.
`aarch64-unknown-linux-gnu.2.31` runs on 64-bit ARM with Debian 11 or
newer. The script prints the path of the package,
`target/release-package/kiseki-<version>-<target>.tar.gz`, where
`<version>` is named as for a deploy. Copy it to the printer's computer
and unpack it there:

```sh
tar xzf kiseki-<version>-aarch64-unknown-linux-gnu.2.31.tar.gz
cd kiseki
./bin/ks-printer check --config configs/printers/trident-manta-ebb36.kdl
```

## The data directory

Kiseki keeps what it makes at run time in one *data directory*:

* `$KISEKI_DATA`, when it is set;
* otherwise `$XDG_DATA_HOME/kiseki`;
* otherwise `~/.local/share/kiseki`.

A variable set to the empty string counts as unset, and a relative path
is taken from the current directory. `ks-printer --data DIR` gives one
daemon another data directory.

| path | contents |
|---|---|
| `files/` | the print files, shared by every printer. Uploads land here. |
| `state/<printer>/` | one printer's state, named after its config file: API tokens, the emergency-stop latch, the job journal, firmware upload staging |
| `firmware-builds/` | every image a release package's `ks-fw` builds, kept for a later flash, one directory per release |
| `fw-target/` | a release package's firmware build cache. A checkout uses `fw/target/` instead. |

**The service must see the same data directory as your shell.** The
systemd user manager reads no shell profile, so a `KISEKI_DATA` set in
`~/.profile` does not reach it. The installer writes the data directory
it found into the unit, as `Environment=KISEKI_DATA=...`. If you set or
change `KISEKI_DATA` later, change the unit as well, or set the variable
for the user manager in `~/.config/environment.d/`.

A mismatch cannot make a one-shot command skip the daemon's emergency
stop: `ks-printer exec` or `run` on real devices, without `--data`,
refuses to start if the latch is set in any of the three places above.
But uploads, tokens and saved firmware images would be split between two
directories.

### Files from older versions

Older versions kept these files elsewhere: the state in `<printer>/`,
print files in `<printer>/gcode/`, and a package's `builds/` and
`fw/target/`. Nothing is moved from there. Move print files into
`files/`, and a `tokens` file into `state/<printer>/`, by hand if you
want them. The daemon and `ks-printer token` warn when they see an old
`tokens` file and the new place has none.

An old emergency-stop latch still counts. An older daemon kept it at
`<printer>/estop-latched` in the data directory, or at
`DIR/estop-latched` when it ran with `--data DIR` (with `-sim` appended
for the simulator). A daemon that finds a latch in either place comes up
latched, and says so at every start, until you delete the old file (or
move it into `state/<printer>/`) and run `ks recover`. A one-shot command
on real devices refuses to start on it, as on the current latch.

## Building from source

The host programs and the simulator need Linux and stable Rust 1.95 or
newer, from `rustup`. On x86_64 Linux the repository links host programs
with `mold` (set in `.cargo/config.toml`), so `mold` must be on your
`PATH`. Building firmware and the web interface needs more:

| to | you need |
|---|---|
| build firmware | the Rust targets `thumbv6m-none-eabi` (STM32G0, RP2040), `thumbv7em-none-eabihf` (STM32H723, STM32H743, STM32H750) and `thumbv7m-none-eabi` (STM32F103) |
| make a `.bin` file to flash by hand | `arm-none-eabi-objcopy`, `llvm-objcopy` or `rust-objcopy` |
| build the web interface | Node 22 |

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi
```

Build the programs:

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-tui -p kiseki-device
```

The [first session on the simulator](#a-first-session-on-the-simulator)
works the same from the repository root, with `target/release/ks-printer`
and the configs in `configs/printers/`:

```sh
target/release/ks-printer serve --config configs/printers/sovol-zero.kdl --sim
```

The daemon serves the web interface once it is built:

```sh
(cd web && npm ci && npm run build)
```

Firmware is built with `cargo fw` from the repository root
([Building firmware](04-building-firmware.md)). To run the tests, see
[`docs/development.md`](../development.md).

## Deploying from a checkout

A small computer such as a Raspberry Pi is slow to build Kiseki.
`scripts/deploy.sh` builds on your own Linux machine instead, and copies
the result to the printer's computer. The printer's computer must be
64-bit ARM Linux with glibc 2.31 or newer (Debian 11 or newer), and needs
only `ssh` and `rsync`.

Once, on your machine:

```sh
cargo install cargo-zigbuild --locked
rustup target add aarch64-unknown-linux-gnu
```

and install zig (from ziglang.org) so that it is on your `PATH`.

For every deploy, give the printer's ssh host name and its config, which
must be under `configs/`:

```sh
scripts/deploy.sh printer-host configs/printers/trident-manta-ebb36.kdl
```

This copies the host programs, the firmware images for the config's
devices, the web interface and `configs/` to `~/kiseki-dev/<version>/` on the
printer's computer. There, run:

```sh
cd ~/kiseki-dev/current
./bin/ks-printer serve --config configs/printers/trident-manta-ebb36.kdl
```

* `~/kiseki-dev/current` points at the last complete deploy. A failed deploy
  leaves it unchanged. The five newest deploys are kept (`--keep N`
  changes that).
* The programs are in `~/kiseki-dev/current/bin/` and the firmware images in
  `~/kiseki-dev/current/fw/`.
* The programs look in the deploy's own `configs/` for boards and included
  files, after every other place. A printer config kept elsewhere, such as
  `~/.config/kiseki/printer.kdl`, needs no `--board-dir` or
  `--include-dir`. To flash a deployed image with it:

  ```sh
  ~/kiseki-dev/current/bin/ks-fw flash --device tool
  ```

  `ks-fw` finds the image in the deploy's `fw/` and asks before it uses it
  ([Flashing a prebuilt image](05-flashing.md#flashing-a-prebuilt-image)).
* Each deploy replaces `configs/`, so edit configs in your source tree,
  not on the printer's computer. If a config was edited there since the
  last deploy, the deploy stops and lists the files. Copy the change back
  into your tree, or pass `--overwrite-host-edits`, which keeps the
  edited file beside the new one as `<file>.host-edit-<old version>`.
* Files that exist only on the printer's computer, such as the saved data
  with the eddy probe's calibration (`<printer>.saved-data.kdl`), are
  carried into the new deploy.

`scripts/deploy.sh --help` lists the other options. The daemon asks for
real-time priority for some of its threads; to grant it, see "Real-time
priority for the relay threads" in
[`docs/development.md`](../development.md).

## Where things are

In a checkout of the repository (a release package holds only part of
this; see [What a package holds](#what-a-package-holds)):

| path | contents |
|---|---|
| `configs/printers/` | printer configs for real printers; they also run with `--sim` |
| `configs/boards/` | board files |
| `configs/sim/` | boards that exist only in the simulator, and the printers that use them |
| `data/test-data/` | G-code files for trying things out |
| `fw/` | the firmware source |
| `web/` | the web interface |
| `docs/user/examples/` | systemd units for `ks-printer` and `ks-gui`, the RP2040 udev rule, and a `ks-gui` settings file |
