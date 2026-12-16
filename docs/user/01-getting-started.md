# 1. Getting started

Kiseki has two parts. A host program, `ks-printer`, runs on a Linux
computer: it reads the printer config, interprets G-code and plans motion.
Firmware runs on each of the printer's controller boards and executes what
the host sends. Kiseki calls each board a *device*.

You can try everything on this page without a printer. Kiseki includes a
simulator that runs a whole printer, with the same device logic as the
firmware, on your computer.

## What you need

Linux and stable Rust 1.95 or newer (`rustup`) are enough for the host
programs and the simulator. The rest depends on what you want to do:

| to | you need |
|---|---|
| build firmware | the Rust targets `thumbv6m-none-eabi` (STM32G0, RP2040), `thumbv7em-none-eabihf` (STM32H723) and `thumbv7m-none-eabi` (STM32F103) |
| flash an STM32 board | Katapult installed on the board, or [`probe-rs`](https://probe.rs) and an SWD probe |
| install Katapult the first time, or recover a board | `dfu-util` |
| flash an RP2040 board | nothing extra; the chip's ROM bootloader is used |
| make a `.bin` to flash by hand | `arm-none-eabi-objcopy`, `llvm-objcopy` or `rust-objcopy` |
| use CAN | Linux SocketCAN and a USB-CAN adapter |
| build the web pages | Node 22 |

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi
```

Kiseki does not build or ship Katapult. Install it on the board yourself,
with the settings given in [Flashing](05-flashing.md).

## Build the programs

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-device
```

| program | what it does | chapter |
|---|---|---|
| `ks-printer` | Runs the printer described by a config, on real devices or, with `--sim`, on simulated ones. | [Running Kiseki](06-running-kiseki.md), [Other commands](07-other-commands.md) |
| `ks` | Talks to a running `ks-printer`: status, G-code, files, prints, calibration, an interactive console and a full-screen TUI, and `ks monitor`, the live statistics of a running printer. | [Running Kiseki](06-running-kiseki.md), [Other commands](07-other-commands.md#telemetry-and-the-monitor) |
| `cargo fw` | Builds and flashes firmware. Run it from the repository root. | [Building firmware](04-building-firmware.md), [Flashing](05-flashing.md) |
| `ks-device` | Debug tool that talks to one board without a printer config. | [Talking to a device](10-talking-to-a-device.md) |

In this guide a program name such as `ks-printer` stands for
`target/release/ks-printer`. Every program starts with `ks`; the crates keep
their `kiseki-` names (`-p kiseki-cli` builds `ks`), `cargo fw` runs
`ks-fw`, and the systemd unit is `kiseki.service`.

## First commands, no hardware

Check a printer config. This loads and validates the file and opens no
device:

```sh
ks-printer check --config configs/printers/ender3-skr-mini-test-fixture.kdl
```

Run the same printer on the simulator: enable the motors, home, move and
report the position.

```sh
ks-printer exec --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim \
    M17 G28 "G1 X50 Y50 F6000" M114
```

```text
sim: virtual time, as fast as possible
X:50.0000 Y:50.0000 Z:3.9991 E:0.0000
machine time 36.8 s, wall time 0.4 s, 95.7x real time
```

The simulator runs in virtual time, so 37 seconds of printer time take
less than a second.

From here:

* [Running Kiseki](06-running-kiseki.md) starts the same simulated printer
  as a long-running service with a console and web pages.
* [Printer configuration](03-printer-configuration.md) explains the config
  file.
* [Safety and limits](02-safety-and-limits.md) is required reading before
  you connect a real motor or heater.

## Installing on the printer's computer

You can build the programs on the computer attached to the printer, exactly
as above. On a small computer such as a Raspberry Pi that is slow, so
`scripts/deploy.sh` builds on your own Linux machine and copies the result
over. It supports a 64-bit ARM computer running Debian 12 (Raspberry Pi OS
bookworm) or newer, which needs only `ssh` and `rsync`.

Once, on your machine:

```sh
cargo install cargo-zigbuild --locked
rustup target add aarch64-unknown-linux-gnu
# and install zig (ziglang.org) so that it is on PATH
```

For every deploy, give the ssh host name and the printer config:

```sh
scripts/deploy.sh printer-host configs/printers/trident-manta-ebb36.kdl
```

This copies the host programs, the firmware images for the config's
devices, the web pages and `configs/` to `~/kiseki/<version>/` on the
printer's computer. Then, on that computer:

```sh
cd ~/kiseki/current
./bin/ks-printer serve --config configs/printers/trident-manta-ebb36.kdl
```

Things to know:

* `~/kiseki/current` points at the last complete deploy. A failed deploy
  leaves it unchanged. The five newest deploys are kept.
* The programs are in `~/kiseki/current/bin/` and the firmware images in
  `~/kiseki/current/fw/`.
* Each deploy replaces `configs/`. Edit configs in your source tree, not on
  the printer's computer. If a config was edited there since the last
  deploy, the deploy stops and lists the files. Copy the change back into
  your tree, or pass `--overwrite-host-edits`, which keeps the edited file
  beside the new one as `<file>.host-edit-<old version>`.
* Files that exist only on the printer's computer, such as the saved
  data with the eddy probe's calibration (`<printer>.saved-data.kdl`),
  are carried into the new deploy.

`scripts/deploy.sh --help` lists the other switches. The host asks for
real-time priority for some of its threads; to grant it, see "Real-time
priority for the relay threads" in
[`docs/development.md`](../development.md).

### Installing from a release package

A release package is a single tarball you copy to the printer's computer
and unpack. Unlike a deploy it holds no firmware images. It holds the
firmware source, so firmware can be built on that computer.

Every tagged release (`v*`) has packages attached on its GitHub releases
page, built by `.github/workflows/release.yml`:
`kiseki-<tag>-x86_64-unknown-linux-gnu.2.31.tar.gz` (64-bit x86 Linux),
`kiseki-<tag>-aarch64-unknown-linux-gnu.2.31.tar.gz` (64-bit ARM Linux,
such as a Raspberry Pi) and `kiseki-<tag>-aarch64-apple-darwin.tar.gz`
(macOS on Apple silicon). The Linux programs run with glibc 2.31 or newer
(Debian 11 or newer). On macOS, CAN and RP2040 (PICOBOOT) flashing are
not available. There is no Windows package yet.

**The installer.** `scripts/install.sh` picks the package for the machine,
unpacks it to `~/kiseki`, puts `~/kiseki/bin` on your `PATH`, creates an
empty printer config if you have none, if you say yes installs the
systemd user unit, and last offers to install what a firmware build on
this computer needs:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
```

It checks the package before touching anything, and refuses an existing
`~/kiseki` that is not a release package install (a `deploy.sh` tree, a
checkout). An upgrade (a downgrade works the same way) moves the old
tree to `~/kiseki.prev`, which the next upgrade replaces, so copy out
anything else you keep there; an existing `~/kiseki.prev` that is not a
release install stops the upgrade before anything is changed. It carries
over only the files and links in `configs/` the release does not ship (not
empty directories); saved firmware images, the firmware build cache and
print files are in the [data directory](#the-data-directory), outside
`~/kiseki`, and an upgrade leaves them alone (a `builds/` or `fw/target/`
of an older install is not carried over). A file in `configs/` that
the release ships and you changed (told by `CONFIGS.sha256`, below; with no
such list in the old install, any that differs) stays yours, and the
release's copy is written beside it as `<name>.new`; the installer lists
those at the end, for you to merge. Unchanged files take the release's
copy. A running `kiseki` service is stopped only after asking (that
cancels a print) and started again, also when the install fails. A
`ks-printer serve` you started by hand is not stopped; the installer warns
about it.

After the install (and after every upgrade) the package's `bin/` goes on
your `PATH`, as `rustup` does for `~/.cargo/bin`: one line, marked
`# kiseki-install`, is appended to each of `~/.profile`,
`~/.bash_profile` and `~/.bashrc` that exists (`~/.profile` is created
when none does) and to zsh's `.zshenv` (in `$ZDOTDIR` when set) when
your login shell is zsh or that file exists. The line adds the directory
only when `PATH` does not have it yet, so a profile read twice does not
grow `PATH`. A rerun changes nothing; an install into another
`KISEKI_DIR` rewrites the marked line; a profile that already names the
directory is left alone; a symlinked profile is written through. The
installer names the files it changed: open a new shell (or `. ~/.profile`)
and `ks-printer`, `ks-fw`, `ks`, `ks-device` and `ks-moonraker` run by
name, as this guide writes them. `KISEKI_NO_MODIFY_PATH=1` skips this
step; a `KISEKI_DIR` with characters other than letters, digits and
`. _ / + @ , -` is not written into a profile (the installer says so).

Your printer config is `~/.config/kiseki/printer.kdl`
(`$XDG_CONFIG_HOME` of the installing shell), the file every program
reads when given no `--config`. When there is none, on every platform,
the installer creates it (and its directory) and says so: a few comment
lines, `format-version 1` and `// include "printers/<name>.kdl"`, no
printer. `ks-printer check` then answers "no printer is configured yet"
and how to fix it: include the shipped config of your printer and set
what differs on yours ([Printer configuration](03-printer-configuration.md#the-example-configs)).
The programs of the package look for included files in its `configs/` and
for boards in its `configs/boards/` by themselves. An existing file (or
symlink) there is never touched. The unit runs `ks-printer serve` with
`KISEKI_CONFIG` set to that file and no other option. While the file has
no printer in it (comment lines and blank lines aside, nothing but a
`format-version` line, as the installer wrote it), the service is enabled
but not started, and the installer prints how to start it once
configured; an enabled service also starts at the next login (or boot,
with lingering), and then waits, showing the "no printer is configured
yet" error, until the file is configured. The unit is written only when
there is none: an existing `~/.config/systemd/user/kiseki.service`,
whether the installer wrote it or not, is kept as it is on every
upgrade, like your printer config (the installer says so). A unit of an
older install that passes `--board-dir` keeps working. Remove the unit
to have the next install write a new one (after a `KISEKI_DIR` change,
for one). If the systemd user manager is not reachable (no session bus:
`ssh` without a login session, `sudo`), the service steps are skipped
with a warning.

Last, the installer checks what a firmware build on this computer needs
(below): `rustup`, Rust 1.95 or newer, the three targets and
`llvm-tools`, all for the toolchain `ks-fw` builds with: the one `cargo`
picks in the package's `fw/` (`rustup show active-toolchain` there; your
default toolchain unless an override says otherwise), which the
installer names. If something is missing it says what and offers to install
it into your home directory, saying first that this is optional: a small
computer does not need it when the firmware is built on another Linux or
macOS machine ([Building on another machine](05-flashing.md#building-on-another-machine)).
Yes installs `rustup` with its official installer (downloaded from
`https://sh.rustup.rs`, run with `-y`) when there is none, runs `rustup
default stable` when no toolchain is active, installs the active
toolchain when it is named but missing, and runs `rustup update` on it
only when it is a stable toolchain that is too old; then it adds the
missing targets and component to that toolchain. An active toolchain
older than 1.95 that an update does not bring forward (a pinned `1.85.0`,
an old dated nightly) is only reported, with the commands to switch to
stable. When `cargo` is in `~/.cargo/bin` but not on this shell's `PATH`
(a fresh `rustup`, or one installed without changing the profile), the
installer says so: open a new shell, or `. ~/.cargo/env`. No `sudo`: a
missing C compiler is only reported, with the command to install it. A
failure here leaves the installed package as it is (exit status 0) and
prints the commands to finish by hand. A rerun of the same version stops
before this step: to get the offer later, run the installer again with
`KISEKI_FORCE=1 KISEKI_RUST=yes`.

Questions are read from the terminal; without one the answer is no.
`KISEKI_VERSION`, `KISEKI_DIR` (no `.` or `..` components; the unit is
written only for a path without white space or `% $ \ " '`),
`KISEKI_SERVICE=yes|no`, `KISEKI_RUST=yes|no`, `KISEKI_YES=1`,
`KISEKI_FORCE=1` (reinstall the same version) and
`KISEKI_NO_MODIFY_PATH=1` answer or override;
`--help` lists them. The releases carry no checksum of the download: it is
trusted on HTTPS alone. `scripts/test-install.sh` tests the installer
against fake packages.

To make a package yourself, from your own checkout, your machine needs
the same tools as for `deploy.sh` plus `jj`, `python3` and Node 22 for
the web pages:

```sh
scripts/build-release-package.sh aarch64-unknown-linux-gnu.2.31
```

The argument is the target: a Rust target triple, optionally followed by
the oldest glibc version the programs must run with (cargo-zigbuild's
form). `aarch64-unknown-linux-gnu.2.31` runs on 64-bit ARM with Debian 11
or newer. The script prints the path of
`target/release-package/kiseki-<version>-<target>.tar.gz`, where
`<version>` is named as for a deploy. On the printer's computer:

```sh
tar xzf kiseki-<version>-aarch64-unknown-linux-gnu.2.31.tar.gz
cd kiseki
./bin/ks-printer check --config configs/printers/trident-manta-ebb36.kdl
```

The package unpacks to `kiseki/`:

| path | contents |
|---|---|
| `bin/` | `ks-printer`, `ks`, `ks-device`, `ks-fw`, `ks-moonraker` |
| `configs/` | the configs of the tree it was made from; the package's programs search it for included files and `configs/boards/` for boards after every other place (`include "printers/<name>.kdl"` from a config anywhere) |
| `web/dist/` | the web pages |
| `fw/`, `crates/`, `Cargo.toml` | the firmware source and the host crates it uses |
| `.cargo/config.toml` | (vendored packages) tells cargo to take the crates.io dependencies from `fw/vendor/` |
| `CONFIGS.sha256` | sha256 of every file under `configs/` (paths from the package root, as `deploy.sh`'s list): an upgrade tells your edits from shipped files by it |
| `RELEASE` | version, target, commit, and whether the sources are vendored |

To build firmware on the printer's computer, install Rust with `rustup`
(stable 1.95 or newer: the vendored `kdl` crate requires it), a C
toolchain for the host (`apt install build-essential` or `gcc`; rustc
links the build scripts with `cc`), the targets and the LLVM tools. The
installer offers to do all but the C toolchain (above; `KISEKI_RUST=yes`
without asking); by hand:

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi
rustup component add llvm-tools
```

The LLVM tools are needed only for images that run the stack frame check
(the Sovol Zero toolhead). Nothing else is needed beyond that: `fw/.cargo/config.toml`
uses only a shell script in `fw/`. Then build with `ks-fw`, which takes the
same arguments as `cargo fw`, from anywhere:

```sh
./bin/ks-fw build --config configs/printers/trident-manta-ebb36.kdl --device main --out images
./bin/ks-fw flash --config configs/printers/trident-manta-ebb36.kdl --device main
```

Every image `ks-fw` builds is kept in the [data
directory](#the-data-directory), in
`firmware-builds/<YYYYMMDD>-<release id>/` (the release package's build
date and id; `ks-fw build --config <config>` without
`--device` builds every device of the config and keeps them there, or
only in `--out DIR` when given); `ks-fw flash` and `ks-fw debug-run`
use a kept image when it was built from exactly the same firmware source
(`ks-fw source-id`), config and options, instead of building again (`--force-rebuild` builds anyway;
[Flashing](05-flashing.md#saved-images-in-a-release-package)). Removing
older `firmware-builds/` directories, or all of `firmware-builds/`, is
safe: a missing image is built again.

`ks-fw` finds `fw/` and `configs/` beside its own `bin/` directory (to
use it from elsewhere, symlink it; a copy does not find them); every
program of the package finds the `configs/` it searches for includes and
boards by the same rule. The
build writes cargo's output to `fw-target/` and the images to
`firmware-builds/` in the data directory (an explicit `CARGO_TARGET_DIR`
or `build.target-dir` still moves cargo's output). By
default the package holds every crates.io dependency of the firmware
(`fw/vendor/`), so the build needs no network. A package made with
`--no-vendor` is about a fifth of the size, but the first firmware build
downloads the dependencies.

## The data directory

Kiseki keeps what it makes at run time in one data directory:
`$KISEKI_DATA` when set, else `$XDG_DATA_HOME/kiseki`, else
`~/.local/share/kiseki` (a variable set to the empty string counts as
unset; a relative path is taken from the current directory).
`ks-printer --data DIR` names another one for that daemon.

**The daemon's service must see the same data directory as your shell.**
The systemd user manager reads no shell profile, so a `KISEKI_DATA` set
in `~/.profile` does not reach it. `install.sh` writes the data directory
it resolved into the unit (`Environment=KISEKI_DATA=...`); if you set or
change `KISEKI_DATA` later, change the unit too (or set it for the user
manager in `~/.config/environment.d/`). A one-shot on real devices
(`ks-printer exec`/`run` without `--data`) refuses if the emergency-stop
latch is set in any of `$KISEKI_DATA`, `$XDG_DATA_HOME/kiseki` and
`~/.local/share/kiseki`, so a mismatch cannot make it skip the daemon's
latch; but uploads, tokens and saved firmware images would be in two
places.

| path | contents |
|---|---|
| `files/` | the print files, shared by every printer (uploads land here) |
| `state/<printer>/` | one printer's state, named after its config file: API tokens, the emergency-stop latch, the job journal, firmware upload staging |
| `firmware-builds/` | made by a release package's `ks-fw`: every image it builds, kept for a later flash, one directory per release |
| `fw-target/` | a release package's firmware build cache (cargo's target directory); a checkout keeps `fw/target/` |

Nothing is moved from where older versions kept these (`<printer>/` for
the state, `<printer>/gcode/`, a package's `builds/` and `fw/target/`);
move print files into `files/`, and a `tokens` file into
`state/<printer>/`, by hand if you want them (the daemon and `ks-printer
token` warn when they see an old `tokens` file and the new place has
none). One exception keeps a stop: an older daemon kept its
emergency-stop latch at `<printer>/estop-latched` in the data directory,
or at `DIR/estop-latched` when it ran with `--data DIR` (`-sim` for the
simulator). A daemon that finds a latch at either place comes up latched
and says so on every start until you delete the old file (or move it
into `state/<printer>/`) and run `ks recover`; a one-shot on real devices
refuses on it as on the current one.

## Where things are

| path | contents |
|---|---|
| `configs/printers/` | printer configs for real hardware (they also run with `--sim`) and test G-code files |
| `configs/boards/` | board definition files |
| `configs/sim/` | simulator-only boards and the example printers that use them |
| `fw/` | the firmware source |
| `web/` | the web pages (control, calibration, monitor) |
| `docs/user/examples/` | a systemd unit and the RP2040 udev rule |

To run the tests, see [`docs/development.md`](../development.md).
