# 1. Getting started

Kiseki has two parts. A host program, `ks-printer`, runs on a Linux
computer. It reads the printer config, interprets G-code and plans every
move. Firmware runs on each of the printer's controller boards and carries
out what the host sends. Kiseki calls each such board a *device*.

This chapter installs Kiseki and runs a simulated printer, so you can try it
without any hardware.
[Setting up your printer](02-setting-up-your-printer.md) continues with a
real one.

## Installing

Kiseki runs on 64-bit Linux on x86 and ARM, and on macOS on Apple silicon.
Linux needs glibc 2.31 or newer: Debian 11 or newer, or the 64-bit Raspberry
Pi OS. Run:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
```

This installs the latest release into `~/kiseki` and puts `~/kiseki/bin` on
your `PATH`. Open a new shell afterwards so that the programs are found. The
installer asks two questions:

* whether to install the systemd user service `kiseki.service`, which runs
  the printer when the computer starts. Say yes on the printer's computer.
  If the printer runs Klipper today, say no for now and read
  [Migrating from Klipper](02a-migrating-from-klipper.md);
* whether to install Rust, so that this computer can build firmware. A small
  computer can have its firmware
  [built on another machine](04a-building-on-another-machine.md) instead.

Neither is needed to try the simulator. To upgrade, run the same command
again: your configs, your data and the service are kept.
[Installer](14d-installer.md) describes the settings, such as choosing a
particular release, and what is installed where.

### The programs

This guide calls the programs by name. In a checkout of the source they are
in `target/release/`, and `ks-fw` is `cargo fw`, run from the repository
root.

| program | what it does | chapter |
|---|---|---|
| `ks-printer` | Runs the printer a config describes, on real devices or, with `--sim`, on simulated ones. | [Running Kiseki](06-running-kiseki.md) |
| `ks` | A command-line client for a running `ks-printer`, for scripts and for looking into a problem. | [The ks tool](10-ks-tool.md) |
| `ks-tui` | A full-screen terminal front end for a running `ks-printer`. `ks tui` starts it. | [The terminal interface](08-terminal-interface.md) |
| `ks-fw` | Builds firmware images and flashes them to the boards. | [Building firmware](04-building-firmware.md), [Flashing](05-flashing.md) |
| `ks-device` | A debugging tool that talks to one board, without a printer config. | [Other command line tools](14c-other-command-line-tools.md#ks-device) |
| `ks-moonraker` | A Moonraker-compatible API, for the Fluidd and Mainsail web front ends. | [Fluidd and Mainsail](16-fluidd-and-mainsail.md) |
| `ks-gui` | A touchscreen front end for a running `ks-printer`, on a display attached to the printer's computer. Linux only. | [The touchscreen interface](09-touchscreen-interface.md) |

## A first session on the simulator

Kiseki includes a simulator that runs a complete printer on your computer.
Every printer config that Kiseki ships also runs on it when you add `--sim`.
The installed configs are in `~/kiseki/configs/printers/`. This session uses
`sovol-zero.kdl`, a small CoreXY printer with a toolhead board on CAN and an
eddy probe.

A printer is run by a *daemon*, `ks-printer serve`: a program that keeps
running and owns the printer. The web interface and the `ks` command both
talk to it. If you installed the service, stop it first with
`systemctl --user stop kiseki`, because only one daemon can use the port.
Then start the daemon on the simulator:

```sh
ks-printer serve --config ~/kiseki/configs/printers/sovol-zero.kdl --sim
```

After the config's warnings it prints where it listens:

```text
sim: virtual time, paced at 1x real time

Printer `sovol-zero`
Print files in /home/you/.local/share/kiseki/files
      api: /run/user/1000/kiseki.sock (mode 0600)
      api: ws://0.0.0.0:8780/api/ws
telemetry: http://0.0.0.0:8780/#/monitor
  web app: http://0.0.0.0:8780/
```

The daemon stays in this terminal. Ctrl-C stops it.

### The web interface

Open `http://127.0.0.1:8780/` in a browser on the same computer, or
`http://<this computer>:8780/` from another one on the network. Enter
the password `kiseki`; the daemon warns that it is the default.

The Dashboard shows the simulated printer: its state, temperatures, toolhead
position and a console. Press **Home all** in the Toolhead panel. Homing
takes about 20 seconds, because the daemon runs the simulator at real speed.
After that you can jog the toolhead, and set a heater target in the
Temperatures panel. [The web interface](07-web-interface.md) describes every
panel.

### A print

A release ships no G-code to print. Slice a part for a 152 mm bed, the bed
of this printer, drop the file on the Files panel and press **Print**. The
Job panel follows it to the end.

The print takes as long as it would on a printer, heating included. To run
20 times faster, add `--sim-pace 20` to the `serve` command.

### Next

[Setting up your printer](02-setting-up-your-printer.md) takes you to a real
machine. To explore the simulator further, read
[The web interface](07-web-interface.md) and [The ks tool](10-ks-tool.md),
which does the same from a terminal.
