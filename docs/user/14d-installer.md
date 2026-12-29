# 14d. Installer

This page describes the installer in full: the settings it takes, what it
does, what a release package holds, and where Kiseki keeps its files. To
install Kiseki for the first time, follow
[Getting started](01-getting-started.md#installing).

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
```

That is the installer for Linux and macOS. Windows has
[its own](#on-windows), which installs only the firmware builder.

## Settings

The installer reads its questions' answers from the terminal; without a
terminal every answer is no. These environment variables answer or
override them. `install.sh --help` lists them too.

| variable | effect |
|---|---|
| `KISEKI_VERSION=<tag>` | install this release instead of the latest |
| `KISEKI_DIR=<path>` | install here instead of `~/kiseki`. No `.` or `..` components. The unit is written only for a path without white space or any of `% $ \ " '`. |
| `KISEKI_SERVICE=yes\|no` | install and enable the service, or neither, without asking |
| `KISEKI_RUST=yes\|no` | set up Rust for firmware builds, or not, without asking |
| `KISEKI_FW_DEPS=yes\|no` | download the [sources for offline firmware builds](#sources-for-offline-firmware-builds), or not, without asking |
| `KISEKI_YES=1` | answer every question yes, but leave a service you disabled as it is |
| `KISEKI_FORCE=1` | reinstall the release that is already installed |
| `KISEKI_NO_MODIFY_PATH=1` | leave the shell profiles alone |
| `NO_COLOR=1` | no colours |

The variables go before `bash`. This installs one particular release, or a
pre-release, which "latest" never picks:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | KISEKI_VERSION=<tag> bash
```

## What the installer does

`scripts/install.sh` picks the package for the machine and checks it
before it changes anything. It refuses an existing `~/kiseki` that is not
a release install, such as a checkout or a `deploy.sh` tree. It needs no
root, and warns when it runs as root.

### Checking the download

Every release after v0.2.0 has a file `SHA256SUMS` with the SHA-256 of its
packages. The installer checks the package against it before unpacking, and
installs nothing when the hash differs or the package is not listed. When it
cannot get the file, as for older releases, it warns and installs the package
unchecked. With
`curl`, every download uses HTTPS with TLS 1.2 or newer, redirects
included.

The check finds a damaged or mixed-up download. It does not protect against
someone who can change the release on GitHub, because they can change
`SHA256SUMS` too.

To read the installer before it runs, download it first:

```sh
curl -fsSLO https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh
less install.sh
bash install.sh
```

To check a package you downloaded by hand, put it beside its `SHA256SUMS`
and run `sha256sum --check --ignore-missing SHA256SUMS`.

Packages after v0.2.0 also carry a build attestation: a record, signed
through GitHub, that Kiseki's release workflow built this exact file for that
release. It does protect against a package that was swapped on the releases
page. The installer does not check it. To check a downloaded package
yourself, with the [GitHub CLI](https://cli.github.com) logged in to any
account:

```sh
gh attestation verify kiseki-<tag>-<target>.tar.gz --repo vvuk/kiseki \
    --signer-workflow vvuk/kiseki/.github/workflows/release.yml \
    --source-ref refs/tags/<tag>
```

### Upgrades

An upgrade, or a downgrade, moves the old tree to `~/kiseki.prev`, and the
next upgrade replaces that. Copy out anything else you keep in `~/kiseki`.
If `~/kiseki.prev` exists and is not a release install, the upgrade stops
before it changes anything.

The installer carries your files in `configs/` into the new tree:

* a file or link the release does not ship is copied over (empty
  directories are not);
* a file the release ships and you changed stays yours, and the
  release's copy is written beside it as `<name>.new`. The installer
  lists these at the end, for you to merge. It tells your changes from
  the shipped files by `CONFIGS.sha256`; an old install without that
  list counts any file that differs as changed;
* a file you did not change takes the release's copy.

Saved firmware images, the firmware build cache and print files live in the
[data directory](#the-data-directory), which an upgrade leaves alone. A
`builds/` or `fw/target/` directory of an older install is not carried over.

A running `kiseki` service is stopped only after the installer asks,
because that cancels a print. It is started again afterwards, also when
the install fails. A `ks-printer serve` you started by hand is not
stopped; the installer warns about it.

> **Note:** older releases kept the daemon on its own computer unless
> told otherwise. The daemon now listens on every address of the
> computer. After an upgrade from such a release,
> [set your own password](06-running-kiseki.md#access), or add
> `--listen 127.0.0.1` to the service's `ExecStart` line.

### The PATH

The installer appends one line, marked `# kiseki-install`, to each of
`~/.profile`, `~/.bash_profile` and `~/.bashrc` that exists, creating
`~/.profile` when none does. It adds the line to zsh's `.zshenv` (in
`$ZDOTDIR` when that is set) when your login shell is zsh or the file
exists. The line adds `~/kiseki/bin` only when `PATH` does not have it yet,
so a profile read twice does not grow `PATH`. Details:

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

### The printer config

Every program reads `~/.config/kiseki/printer.kdl` (under `$XDG_CONFIG_HOME`
when that is set) when given no `--config`. When the file does not exist,
the installer creates it and its directory, on every platform. It holds a
few comment lines, `format-version 1` and the line
`// include "printers/<name>.kdl"`, and no printer. `ks-printer check` then
answers that no printer is configured yet, and says how to fix it. An
existing file, or a symbolic link, is never touched.

The package's programs look for included files in its `configs/`
directory, and for board files in `configs/boards/`, by themselves.

### The service

The installer asks two questions: whether to install the systemd user
service, and then whether to enable it. An enabled service starts when you
log in, and the installer starts it at once if a printer is configured. If
you say no to the second question, the service is installed and does not
run until you enable it:

```sh
systemctl --user enable --now kiseki
```

To have an enabled service start at boot, without a login, run
`loginctl enable-linger`. If your user may not use real-time priority, the
installer also prints how to allow it
([Real-time priority](06-running-kiseki.md#real-time-priority)).

The unit, `~/.config/systemd/user/kiseki.service`, runs `ks-printer serve`
with `KISEKI_CONFIG` set to the printer config and no other option. It also
sets `KISEKI_DATA` to the data directory the installer found
([The data directory](#the-data-directory)).

While the printer config has no printer in it (nothing but comments,
blank lines and a `format-version` line, as the installer wrote it), the
service is enabled but not started, and the installer prints how to
start it. An enabled service also starts at your next login, or at boot
with lingering. It then waits, showing the "no printer is configured
yet" error, until you configure the file.

The installer writes the unit only when there is none. An existing unit,
whoever wrote it, is kept on every upgrade, like your printer config. If it
is disabled and was not running, the installer offers to enable it, but
`KISEKI_YES=1` does not answer that: only `KISEKI_SERVICE=yes` does. A
unit of an older install that passes `--board-dir` keeps working. To have
the next install write a new unit (after changing `KISEKI_DIR`, for
example), remove the old one. When the systemd user manager cannot be
reached, as under `sudo` or over `ssh` without a login session, the
installer skips the service with a warning.

### Rust

After that, the installer checks what a firmware build on this computer needs
([below](#rust-for-firmware-builds)): `rustup`, Rust 1.99 or newer, the
three firmware targets and `llvm-tools`. It checks the toolchain `ks-fw`
will build with, which is the one `cargo` picks in the package's `fw/`
directory: your default toolchain unless an override says otherwise.
`rustup show active-toolchain` in that directory names it, and so does the
installer.

If something is missing, the installer says what, says that this step is
optional, and offers to install it into your home directory. If you
agree, it:

* installs `rustup` with its official installer (from
  `https://sh.rustup.rs`, run with `-y`) when there is none;
* installs the stable toolchain and makes it the default when no
  toolchain is active, and installs the active toolchain when it is named
  but missing;
* runs `rustup update` on the toolchain only when it is a stable one
  that is too old;
* adds the missing targets and `llvm-tools` to that toolchain.

A toolchain it installs has rustup's `minimal` profile, which leaves out the
Rust documentation, `clippy` and `rustfmt`: a firmware build needs none of
them. A `rustup` it installs keeps that profile for the toolchains you add
later. `rustup component add rust-docs clippy rustfmt` adds them.

An active toolchain older than 1.99 that an update does not bring
forward, such as a pinned `1.85.0` or an old dated nightly, is only
reported, with the commands to switch to stable. When `cargo` is in
`~/.cargo/bin` but not on the shell's `PATH`, the installer says so:
open a new shell, or run `. ~/.cargo/env`. It never uses `sudo`, so a
missing C compiler is only reported, with the command that installs it.

A failure in this step leaves the installed package as it is, exits with
status 0 and prints the commands to finish by hand. A rerun of the same
release stops before this step. To be offered Rust again later, run the
installer with `KISEKI_FORCE=1 KISEKI_RUST=yes`.

### Sources for offline firmware builds

A firmware build uses crates (Rust libraries) from crates.io. Without a
local copy, the build downloads the ones it needs, so it needs a network the
first time. The installer offers to download a copy of all of them, for a
computer that builds firmware without a network. You do not need it if you
[build firmware on another machine](04a-building-on-another-machine.md).

The download is about 40 MB. Unpacked, the files take about 400 MB on disk,
and unpacking them may take a while on a slow drive. If the download fails,
Kiseki stays installed without them.

An upgrade does not carry them over, because each release has its own: the
installer asks again. To be offered them later for the installed release, run
the installer with `KISEKI_FORCE=1 KISEKI_FW_DEPS=yes`, or unpack the
release's `kiseki-<tag>-fw-deps.tar.gz` over the install by hand:

```sh
tar -xzf kiseki-<tag>-fw-deps.tar.gz -C ~/kiseki --strip-components=1
```

## On Windows

On Windows, Kiseki builds firmware for a printer and does nothing else
([Building on another machine](04a-building-on-another-machine.md)). It needs
64-bit x86 Windows 10 version 1803 or newer, or Windows 11. In PowerShell:

```powershell
irm https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.ps1 | iex
```

The installer needs no administrator rights. It:

* downloads the release's Windows package, checks it against the release's
  `SHA256SUMS`, and unpacks it into `kiseki` in your user directory. The
  previous install, with any file you put there, moves to `kiseki.prev`, and
  the next upgrade replaces that. If either directory is not a Kiseki
  install, the installer stops and leaves it alone;
* installs `rustup` when there is none, and then the stable Rust toolchain
  `x86_64-pc-windows-gnu` with the firmware targets and `llvm-tools`. This
  toolchain needs no Visual Studio. If you already use Rust, your default
  toolchain stays as it is: only the package's `fw` directory uses this one;
* adds the package's `bin` directory to your `PATH`.

It asks no questions. Set these variables before you run it, for example
`$env:KISEKI_VERSION = '<tag>'`:

| variable | effect |
|---|---|
| `KISEKI_VERSION` | install this release instead of the latest |
| `KISEKI_DIR` | install here instead of `kiseki` in your user directory. A full path. |
| `KISEKI_RUST=no` | leave Rust alone |
| `KISEKI_FORCE=1` | reinstall the release that is already installed |
| `KISEKI_NO_MODIFY_PATH=1` | leave your `PATH` alone |

If a step fails, run the installer again: it goes on from there. The first
build downloads the crates it needs, so it needs a network.

The build cache is in `%LOCALAPPDATA%\kiseki`, or in `KISEKI_DATA` when that is
set. To uninstall, delete it, the install directory and `kiseki.prev`, and remove the `bin`
directory from your `PATH`. `rustup self uninstall` removes Rust, with every
toolchain you have.

## Release packages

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
| `kiseki-<tag>-x86_64-pc-windows-gnu.tar.gz` | 64-bit x86 Windows, to [build firmware for a printer](#on-windows) only |
| `kiseki-<tag>-fw-deps.tar.gz` | every computer, in addition: the [sources for offline firmware builds](#sources-for-offline-firmware-builds) |

The Linux programs run with glibc 2.31 or newer (Debian 11 or newer). On
macOS, plugin programs and motion stages, CAN, sensors wired to the
computer itself (`link "process"`) and flashing an RP2040 through its ROM
bootloader are not available. The Windows package has one program, `ks-fw`, and no web interface.

### What a package holds

A package for a computer unpacks to a directory `kiseki/`:

| path | contents |
|---|---|
| `bin/` | `ks-printer`, `ks`, `ks-tui`, `ks-device`, `ks-fw`, `ks-moonraker`, and in a Linux package `ks-gui` |
| `configs/` | the shipped configs. The programs search it for included files, and `configs/boards/` for board files, after every other place, so `include "printers/<name>.kdl"` works from a config anywhere. |
| `web/dist/` | the web interface |
| `fw/`, `crates/`, `Cargo.toml` | the firmware source, and the host crates it uses |
| `.cargo/config.toml` | a comment. The `fw-deps` package replaces it with one that tells cargo to take the crates from `fw/vendor/`, which that package adds. |
| `CONFIGS.sha256` | the SHA-256 of every file under `configs/`; an upgrade tells your changes from shipped files by it |
| `RELEASE` | the version, the target, the build time and the commit |
| `LICENSE` | the Mozilla Public License 2.0: the licence of Kiseki's source and of every program but `ks-gui` |
| `NOTICE` | which licence covers what. `ks-gui` links the Slint toolkit, which it uses under the GNU General Public License version 3, so the `ks-gui` binary is distributed under that licence; its source is the Kiseki repository at the commit `RELEASE` names. |
| `licences/` | `GPL-3.0.txt` (the licence of `ks-gui`) and `Inter-OFL.txt` (the licence of the font built into it), in a Linux package; `THIRD-PARTY-<program>.txt` for every program in `bin/`: the crates it is built from, their licences and licence texts |

## Rust for firmware builds

To build firmware on a computer you need:

* Rust from `rustup`, stable 1.99 or newer;
* a C toolchain for the host (`apt install build-essential`, or your
  distribution's `gcc`);
* the three firmware targets and the LLVM tools:

  ```sh
  rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi
  rustup component add llvm-tools
  ```

The installer offers all of these but the C toolchain. The first build
downloads the crates it needs, unless you have the
[sources for offline builds](#sources-for-offline-firmware-builds).

`ks-fw` finds `fw/` and `configs/` beside its own `bin/` directory. To run
it from somewhere else, make a symbolic link to it; a copy does not find
them.

## The data directory

Kiseki keeps what it makes at run time in one *data directory*:

* `$KISEKI_DATA`, when it is set;
* otherwise `$XDG_DATA_HOME/kiseki`;
* otherwise `~/.local/share/kiseki`, or on Windows `%LOCALAPPDATA%\kiseki`.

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
