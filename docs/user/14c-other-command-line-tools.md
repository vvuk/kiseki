# 14c. Other command line tools

Beside [`ks`](10-ks-tool.md), Kiseki has these command-line tools. This page
lists their commands and options.

| tool | for |
|---|---|
| [`ks-printer`](#ks-printer) | the daemon, checking a config, printing without the daemon |
| [`ks-fw`](#ks-fw) | building firmware and flashing |
| [`ks-device`](#ks-device) | talking to one board, for bringing up hardware |
| [`ks-moonraker`](16-fluidd-and-mainsail.md) | using Fluidd or Mainsail |

`--help` after any command prints its options.

## ks-printer

```text
ks-printer serve  [--config FILE] [OPTIONS]
ks-printer check  [--config FILE] [OPTIONS]
ks-printer run    [--config FILE] [OPTIONS] FILE
ks-printer exec   [--config FILE] [OPTIONS] LINE...
ks-printer exec   [--config FILE] [OPTIONS] --file FILE [--stats]
ks-printer token  add|list|remove [--config FILE] [--data DIR] [NAME]
ks-printer replay [OPTIONS] FILE
```

### serve

Runs the daemon, which [Running Kiseki](06-running-kiseki.md) describes.

| option | meaning | default |
|---|---|---|
| `--board-dir DIR`, `--include-dir DIR` | Further directories to search for board files and included files, before the others ([Which printer config](06-running-kiseki.md#which-printer-config)). Repeatable. | none |
| `--sim` | Simulate the config's boards. | real boards |
| `--socket PATH` | The Unix socket for clients, mode 0600. Required when `XDG_RUNTIME_DIR` is not set. | `$XDG_RUNTIME_DIR/kiseki.sock` |
| `--listen ADDR[:PORT]` | The address of the web pages, the WebSocket API, uploads and the monitor's feed. A bare IP address (`0.0.0.0`, `192.168.1.5`, `::`) uses port 8780. `--listen 127.0.0.1` keeps the port on this computer. | `0.0.0.0:8780`, every address; `127.0.0.1:8780` with `--disable-web-auth` |
| `--no-listen` | Open no TCP port. Not with `--listen`. | |
| `--allow-origin ORIGIN` | On a port that needs a login: the only web origins that may connect, beside the printer's own addresses. On a loopback port without a login: a further origin that may connect. Repeatable ([Access in detail](06a-access-in-detail.md)). | every origin where a login is needed |
| `--require-token` | Require the password or an API token on a loopback port too. | only off loopback |
| `--disable-web-auth` | Require no login on any address, and allow pages from any origin. The port then stays on this computer unless `--listen` says otherwise. Not with `--require-token` or `--no-listen`. | off |
| `--static DIR` | The built web pages. | `web/dist`, if found |
| `--fw-tool PATH` | The `ks-fw` the daemon runs for the firmware build request, the images upload ([Through the daemon](04a-building-on-another-machine.md#through-the-daemon)) and flashing from the Setup page ([Flashing from the Setup page](05-flashing.md#flashing-from-the-setup-page)). In a checkout, give `target/debug/ks-fw` after `cargo build --bin ks-fw`. | the `ks-fw` beside `ks-printer` in a release package or a `scripts/deploy.sh` deploy; none in a checkout |
| `--sim-flash` | With `--sim` and `--fw-tool`: let the Setup page flash, running the `--fw-tool` program. For tests only: the daemon runs only a tool whose dry run says it touches no board, such as `crates/kiseki-printer/tests/fw-standin.sh`, and refuses a real `ks-fw`, which would reach a real board on this computer. A successful flash of a device named with `--sim-firmware-mismatch` makes it report the build its config needs. | a `--sim` daemon does not flash |
| `--no-telemetry` | No telemetry, and no feed for the web interface's Monitor tab. | telemetry on |
| `--telemetry-history-mb N` | Memory for the monitor's history, in MB, 4 to 1024. Not with `--no-telemetry` or `--no-listen`. | 32 |
| `--data DIR` | The [data directory](14d-installer.md#the-data-directory): print files in `DIR/files/`, shared by every printer; this printer's tokens, emergency-stop latch and job journal in `DIR/state/<printer>/`. | `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki` |
| `--no-rt` | Do not ask for real-time thread priority, as `realtime-priority #false` in the config. | asked for |
| `--force-can-reset` | Reset the CAN node ids even if another host seems active ([Losing a board](06-running-kiseki.md#losing-a-board)). Not with `--sim`. | |

The simulator's options (`--sim-pace` and the others) and the remaining
machine options (`--unknown`, `--stop-at-corners`, `--merge-tolerance`,
`--allow-firmware-mismatch`) are the same as for the
[one-shot commands](#options). Under `serve`, a simulated printer runs at
real time unless `--sim-pace` says otherwise.

The daemon exits with 0 after a clean shutdown, 1 for a usage error or
when it cannot start, and 70 when an internal error stopped it. After an
internal error the printer was halted and the emergency stop stays
latched.

### One-shot commands

A *one-shot command* starts the same core as the daemon, does one thing
and exits. It is useful for checking a config, in scripts, and for
experiments on the simulator.

| command | does |
|---|---|
| `check` | Loads and checks the config and prints a summary, or its errors. Opens no device. With `--effective` it prints the merged config instead. `--overlay NAME` applies an overlay of the config first, and may be repeated. |
| `run FILE` | Prints FILE as a job, with progress, and with pause, resume and cancel. `print` is another name for it. |
| `exec LINE...` | Runs console lines in order, one per argument; `-` reads them from standard input. Stops at the first line that fails. |
| `exec --file FILE [--stats]` | Runs the file's lines as console G-code, with lookahead across them and no job; `-` reads standard input. `--stats` adds motion statistics. |

Every command but `check` brings the printer up, does its work and shuts
the printer down: every board is halted, the heaters are turned off and
the motors are released. As on the console, a move does not enable the
motors: start with `M17` or a `G28`, which turns them on before it
homes.

Unless you give `--socket` or `--listen`, a one-shot command opens no
socket, and no client can reach it. Unless you give `--data`, it uses a
temporary data directory of its own, removed when it exits.

On real boards, a one-shot command needs the boards for itself. If a
running daemon owns them, the command is refused: use `ks` instead. It is
also refused, with exit code 3, while the daemon's emergency stop is
latched. Start the daemon and run `ks recover` first.

On a terminal, `exec` shows on standard error how many lines it has run
(`250 lines`), redrawn every 100 lines and once more at the end when at
least 100 ran. The count is erased before any other output, and not
shown with `--quiet`.

#### Checking a config

`ks-printer check` loads the config with everything it includes and
checks it, as the daemon would, then prints a summary. It exits 0 when
the config loads and 1 when it does not. Without `--sim`, it also refuses
what a real start refuses before opening anything: something the config
describes for which no firmware can be built. With `--sim`, it checks the
config as the simulator loads it.

A config built from includes is hard to read in pieces. `ks-printer check
--effective` prints it as one file: the includes merged, `remove` lines
applied, one node per line with a comment naming the file and line that
wrote it, and each value on the line that was written elsewhere. Values
set in your file and values kept from the included one are then easy to
tell apart.

```text
device "toolhead" board="sovol-zero-toolhead" {  // ../printers/sovol-zero.kdl:50
    link "can" interface="can0" id="toolhead" bitrate=1000000  // crankyfrank.kdl:39
}
```

* The merged config goes to standard output, and nothing else does. The
  check's warnings and errors go to standard error, and the exit code is
  the check's. A config whose files do not merge, because of a syntax
  error or a `remove` of something that is not there, prints only the
  errors.
* The output is valid KDL that loads to the same printer when saved beside
  the original config. Boards are looked for from there. A relative path
  written in an included file in another directory, such as a plugin's
  `path=` or a macro's `gcode file=`, is rewritten relative to the
  original config, with a comment saying so.
* The saved data (`<printer>.saved-data.kdl`) is merged in as the last
  layer, so the output already holds the calibrations.
* `ks-device board check --effective FILE` prints a board file with its
  `based-on` chain merged the same way.

#### Running a G-code file

```sh
(echo M17; cat data/test-data/square.gcode) | ks-printer exec --config configs/printers/ender3-skr-mini-test-fixture.kdl \
    --sim --sim-start 20,20,3 --quiet --file - --stats
```

```text
18 lines ok; machine ready (motors enabled)
motion: 9 moves (9 queued), 1 dwells, 1 runs, 1 full stops inside runs; 689.6 mm planned over 7.975 s; junction speed mean 2.5 mm/s, max 5.0 mm/s; 0 unknown commands skipped
  device main: least queued motion 149.9 ms, 0.000 s below the 100 ms guarantee
  device main: 67 segments (4/s), 871 B (58 B/s), 176 classic CAN frames (12/s, plus one ack frame per segment back)
```

`least queued motion` is the smallest amount of motion a device had in
its queue during the run. It should stay above 100 ms; segments lost on
the link lower it until they have been sent again. If the run set
heater targets, `--stats` also reports how closely each heater held its
target; `data/test-data/heat.gcode` is an example.

#### Running a print job

```sh
ks-printer run --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim data/test-data/small-print.gcode
```

```text
running  53.7% line 26/58 layer 1 Z0.20 0:03:24 left ~0:02:56 hotend 200/200 bed 60/60
done 100.0% line 58/58 layer 2 0:03:38 left ~0:00:00 hotend 199/200 bed 60/60
job done: 58 lines of 58, 0:03:38 elapsed (0:00:00 paused); machine configured
```

On a terminal the progress is one live line, and the keys `p`, `r` and `c`
pause, resume and cancel. Otherwise a line is printed every 10 s of machine
time. A simulated run goes too fast for the keys; add `--sim-pace 1` to run
it at real time. Pause, cancel and the end of a job behave as in the daemon
([Pause, cancel and how a job ends](06-running-kiseki.md#print-jobs)).

For the large `data/test-data/test-print.gcode`, 23 000 lines, use a
release build.

#### Options

`--config` may be left out when `$KISEKI_CONFIG` or the XDG file names the
printer config
([Which printer config](06-running-kiseki.md#which-printer-config)). It
may stand before or after the command. The command's other
options and arguments may come in any order:
`ks-printer run --config CONFIG --sim FILE`. `ks-printer run --help`
lists them.

`check` takes only `--board-dir`, `--include-dir`, `--sim` and
`--effective`. `run` and `exec` take all of these:

| option | meaning |
|---|---|
| `--sim` | Simulate the config's boards. |
| `--sim-pace N` | Run simulated time at N times real time. Without it a one-shot command runs as fast as the computer allows. |
| `--sim-realtime` | Run the simulator on the real clock. Unlike `--sim-pace 1`, the run is not repeatable. |
| `--sim-seed N` | The simulation's random seed, for link jitter and bed bumps. The same seed gives the same run. Default 1. |
| `--sim-start X,Y,Z` | Where the simulated toolhead is before homing, in mm. |
| `--sim-bed-tilt C,BX,BY` | Tilt the simulated bed: an offset C in mm, and slopes BX and BY. |
| `--sim-bed-surface BOWL,TWIST,BUMPS` | Shape the simulated bed, in mm. |
| `--sim-rotor-error MOTOR:HARMONIC[:up\|:down]:POINTS` | Give a simulated motor a position error that repeats with its electrical cycle (four full steps), as a real stepper has. `HARMONIC` is the number of periods per cycle; `up` or `down` limits it to one direction of rotation (up: the driver's microstep counter counts up). `POINTS` is `SPEED/AMPLITUDE/PHASE[,...]` with rising speeds, in mm/s of motor travel (0.1 to 10000), µm (at most one full step) and degrees (at most 3600 either way). Between two points the phase goes straight from one number to the other: to pass 360, write `350` and `370`. `HARMONIC` is at most 64. Repeatable; errors of one motor add up. The motor must be one that moves the toolhead. Example: `belt-x:1:20/15/30,60/5/0`. Only the simulated accelerometer feels it: the config needs an `accelerometer`. Not with `--sim-realtime`. |
| `--sim-mscnt MOTOR:COUNTS` | Where the microstep counter (`MSCNT`, 0 to 1023) of a simulated motor's driver stands at the start. A real driver keeps its counter while it has power, also when the board or Kiseki restarts, so it can stand anywhere. Repeatable, once per motor. Default 0. Example: `belt-x:400`. |
| `--sim-firmware-mismatch DEVICE` | The simulated device `DEVICE` runs firmware that was not built for the config: it reports another build hash, and the bring-up refuses it as it would a real board. Repeatable. For trying the Setup page's Firmware tab. A name that is not a device of the config is refused at start, or, when the config does not load then, by each bring-up. |
| `--sim-pty`, `--sim-scale S` | With `--sim-realtime`: put each simulated device on a pseudo-terminal; run simulated time at S times real time. |
| `--unknown POLICY` | What to do with unknown G-code: `harmless` (the default: skip the harmless ones, refuse the rest), `error`, `warn` (skip all; unsafe on a real printer) or `ignore=M201,...`. A tool change `T<n>` is not skipped unless `ignore=` names it. See [Supported G-code](14b-supported-gcode.md). |
| `--stop-at-corners` | Stop at every junction: lookahead off. |
| `--merge-tolerance U` | The segment merge tolerance of every motor, in microsteps, 0 to 1. Default: each device's `merge-tolerance` in the config. |
| `--allow-firmware-mismatch` | Bring a device up although its firmware was not built for this config (other options, board, link or chip), with a warning for each. With an RTD converter in the config or the image, a heater may then follow another sensor. For development. |
| `--force-can-reset` | Reset the CAN node ids although another host seems active, and do not wait for the boards' previous host to time out. Needed after a restart when a CAN device has `host-loss-timeout "off"`. Not with `--sim`. |
| `--board-dir DIR`, `--include-dir DIR` | Further search directories. Repeatable. |
| `--no-rt` | Do not ask for real-time thread priority. |
| `--socket PATH` | Serve the API on this Unix socket while the command runs, so that `ks --socket PATH` can watch or cancel it. |
| `--listen ADDR[:PORT]` | Serve the API on this TCP address while the command runs. A bare IP address uses port 8780. |
| `--telemetry` | Serve the monitor's feed on the `--listen` port, for `ks monitor`. Needs `--listen`. |
| `--data DIR` | The [data directory](14d-installer.md#the-data-directory). The default is a temporary one, removed at exit, with no latch and no job journal. On real boards the daemon's emergency-stop latch is still read from the default data directory. |
| `--quiet` | Print only errors and the final line. |

The daemon takes the same simulator and machine options ([serve](#serve)).

#### Exit codes and signals

| code | meaning |
|---|---|
| 0 | Done: the job finished, every line succeeded, or the config loads. |
| 1 | A line or the job failed, the printer faulted (an emergency stop included), `check` found errors, or the file cannot be read. |
| 2 | The job was cancelled, by a key or by another client. |
| 3 | Not ready: a config error, a missing device, a failed bring-up, a latched emergency stop, or a board owned by another program. |
| 64 | Usage error. |
| 70 | An internal error. The printer was halted. |
| 130 | A first Ctrl-C or SIGTERM: the job was cancelled, or the queue was cleared and the running line aborted. |
| 131 | A second Ctrl-C or SIGTERM: an emergency stop. When the second signal came during the shutdown, the boards were already halted. |

SIGUSR1 is an emergency stop, and the command then exits 1. A third
Ctrl-C or SIGTERM exits at once, with 131. SIGHUP is ignored: a one-shot
command does not reload its config.

### token

```sh
ks-printer token add laptop          # prints the token, once
ks-printer token list                # the names only
ks-printer token remove laptop
```

Manages the [API tokens](06-running-kiseki.md#api-tokens) that let a program
log in. It works whether or not the daemon runs. `--config` gives the
printer whose tokens are meant, by the config file's name, and `--data DIR`
the data directory that holds them.

### Playing back a recording

`ks-printer replay FILE` serves a recording made with `ks monitor
--record`, together with the web pages, on `127.0.0.1:8780`. It needs no
config and no printer. The web interface opens on the Monitor tab, says
that it shows a recording, and disables its emergency stop, since there
is nothing to stop.

| option | meaning | default |
|---|---|---|
| `--speed N` | Playback speed; 0 is as fast as possible. | 1 |
| `--no-skip` | Play the gaps in the recording instead of skipping them. | skip |
| `--listen ADDR[:PORT]` | The address to serve on. An address that is not loopback is open to the network with no login. | `127.0.0.1:8780` |
| `--static DIR` | The built web pages. | `web/dist`, if found |

Watch a replay in a terminal with `ks monitor`. With `--plain`, it ends
by itself when the recording does. To try the monitor without a printer,
play the recording that comes with the source:

```sh
ks-printer replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 &
ks monitor --plain
```

[`docs/monitor.md`](../monitor.md) describes the feed, the recording
format and every figure the monitor shows.

## ks-fw

`ks-fw` builds firmware and writes it to the boards. In a checkout it is
`cargo fw`. [Building firmware](04-building-firmware.md#the-commands) lists
the commands that build, and [Flashing](05-flashing.md) explains how to
flash. These are the options of `ks-fw flash`, beside those of
`ks-fw build`:

| option | meaning |
|---|---|
| `--dry-run` | Print the build and flash plans; build and touch nothing. |
| `--yes` | Answer the question before the reset. It does not answer when the tool cannot tell which board it is about to write, unless you named the board with `--port`, `--usb-path`, `--katapult-uuid`, `--probe` or `--uf2-dir`. |
| `--force-release` | Reset the board although a stepper driver is enabled. |
| `--accept-unknown-state` | Flash although the board's state could not be read. |
| `--force-rebuild` | Build even when a saved image of this build exists. |
| `--out DIR` | Copy the image to `DIR`; without `--device`, save every image there. Required in a checkout to flash every board. |
| `--can-interface IF` | The CAN interface, for a board without a printer config. |
| `--backup-dir DIR`, `--no-backup` | Where the [backup before a flash](05a-backing-up-firmware.md#the-backup-before-a-flash) goes, or none. |

These say something about one board, and need `--device`:

| option | meaning |
|---|---|
| `--port TTY` | The board's serial device, or a Katapult waiting there. |
| `--katapult-uuid UUID` | A CAN board waiting in Katapult, or running Klipper. |
| `--usb-path PATH` | An RP2040 in its bootloader on this USB port path, such as `1-1.3`. |
| `--uf2-dir DIR` | An RP2040 boot drive mounted at `DIR`. |
| `--probe VID:PID[:SN]` | The debug probe, when more than one is attached. |
| `--flash-method M` | `katapult`, `rp2040-rom` or `probe-rs`. |
| `--klipper-baud BAUD` | On a UART, the rate of a board that runs Klipper. |
| `--dead-board` | Do not expect the board to answer: a blank or crashed image. |
| `--allow-link-change` | Flash an image for another kind of link. |
| `--force-firmware-change` | Flash an image for another chip, flash size, bootloader or board. |
| `--elf FILE` | Flash this image instead of building one. |

`ks-fw flash`, `backup` and `restore` exit with:

| status | meaning |
|---|---|
| 0 | Done and checked. |
| 1 | A build error, or a failure after the board was reset; the message says whether anything was written. |
| 2 | Refused, nothing written. The last line says whether the board was touched. |
| 3 | The board was left in its bootloader, possibly with a partial image. The message gives the command to run again. |

Ctrl-C during a write stops cleanly and leaves the board in its bootloader.
With a debug probe, the first Ctrl-C lets the write finish.

## ks-device

`ks-device` talks to one board directly, without a printer config. It
can identify the board, configure a stepper driver, move a motor, set an
output, reboot the board into its bootloader and measure it. Each
invocation runs one command and exits.

You do not need `ks-device` to run a printer. Use it when you bring up a
new board, or look into a problem below the level of the printer.

### Choosing the device

```text
ks-device (--serial PATH [--baud BAUD] | --can IFNAME [--id ID] | --sim) [COMMAND]
```

| option | talks to |
|---|---|
| `--serial PATH` | a board on USB: `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`, or `-if01` for an image with a CAN bridge |
| `--serial PATH --baud BAUD` | a board on a UART, at the rate of its config's `link "uart" baud=` (250000 for the Sovol SV06 ACE main board on `/dev/ttyS1`) |
| `--can IFNAME [--id ID]` | a board on a Linux SocketCAN interface such as `can0`; without `--id`, the only device on the bus |
| `--sim` | a simulated device inside the tool, in virtual time, for this one command |

One of the three is required. The command defaults to `identify`, and
the options may come before or after it. Three more options go with
`--can` and are refused with `--sim`:

| option | effect |
|---|---|
| `--bitrate BIT/S` | The bus bit rate, for discovery timeouts. The interface's own rate is set with `ip link`. |
| `--force-can-reset` | Reset the bus's node ids even when another host's traffic is seen. |
| `--can-fixed-ids` | Skip discovery and use the fixed ids 0x100/0x101, for a simulated device started with `ks-sim --can`. |

A UART has no sign that a previous host has gone, so with `--baud`
the tool leaves the port silent for 7 s after opening it (the default
host-loss timeout plus 2 s) before the first request, and says so;
`--uart-quiet SECONDS` sets another time (0 skips it). Give a longer
one when the device runs a longer `host-timeout` from an earlier
session. The daemon waits the same way for the longest timeout in its
config. `--baud` and `--uart-quiet` are refused with `--can` and
`--sim`, and `--baud 1200` always.

```sh
ks-device --serial /dev/ttyS1 --baud 250000 identify
ks-device --serial /dev/ttyS1 --baud 250000 bootloader   # then: ks-fw flash --port /dev/ttyS1
```

`bootloader` on a UART board resets it into Katapult on the same
port, at the rate Katapult was built for, and prints the `ks-fw flash`
step.

A board that another Kiseki program has open, such as a running
`ks-printer`, is refused before anything is sent. Use `ks` instead, or
stop that program.

A usage error (a missing, unknown or conflicting argument) exits with 2.
A command that fails exits with 1.

### Before you move anything

A device that hears no command for its *host-loss timeout*, 5 s by
default, stops motion and releases every motor driver. Only commands
restart the timer; reads such as `identify` and `clock` do not.

Because `ks-device` exits after each command, a motor enabled with
`motor enable` is released about 5 s later unless another command
follows. To work on a board for longer, raise the timeout first. The
setting is lost when the board resets.

```sh
ks-device --serial $DEV host-timeout          # show it
ks-device --serial $DEV host-timeout 30       # 1 to 86400 s
ks-device --serial $DEV host-timeout off      # never release
```

On a UART nothing but this timer tells the device that `ks-device`
has exited: a `move` still running when the tool ends is not stopped
at once, as it is on USB, but only when the timeout runs out.
`--uart-quiet` cannot end a session that runs `host-timeout off`:
only a reset does.

> **Note:** with `host-timeout off`, an enabled motor stays energised
> after `ks-device` exits, until you release it.

### Identifying a board

`identify` shows the board's identity, what its firmware can do, which
bootloader it was built for, why it last reset, and any fault it latched
while no host was listening. On the simulated device, shortened:

```text
$ ks-device --sim identify
id sim  build hash 0000000000000000  image id none  firmware 0.2.4  compatible
DeviceInfo {
    schema_hash: 13590743651427879034,
    protocol_version: 12,
    board_hash: 0,
    caps: Capabilities { tick_rate_hz: 10000000, motion_tick_ticks: 500, motors: 3, ... max_steps_per_tick: 25, ... },
    uid_hash: 0, ...
}
SystemInfo { bootloader: Simulated, reset_cause: ResetCause { ... }, watchdog: true, bench: false }
```

| field | meaning |
|---|---|
| first line | The device id, build hash, image id and firmware version. `compatible` means the firmware speaks this host's protocol. |
| image id | Which firmware image the board runs: eight hex digits, the same as the `image id:` line that `ks-fw build` printed. Two images built from different code for the same board and options have the same build hash but different image ids. `none` comes from the simulator, from older firmware, and from an image built without `ks-fw`. |
| `board_hash` | The build hash. It covers the board file, the link and the firmware options of the image. |
| `tick_rate_hz`, `motion_tick_ticks` | The device's clock rate, and the length of a motion tick in clock ticks. An STM32G0 has 8 MHz and 800, a 10 kHz motion tick; an H723 has 400 (20 kHz). |
| `max_steps_per_tick` | The most steps one motor may make in one motion tick. |
| `uid_hash` | A hash of the chip's unique id. On CAN its low 6 bytes are the Katapult UUID. |
| `bootloader` | The bootloader the image was built for. |
| `reset_cause` | Why the chip last reset. A reset by the watchdog gets a warning. |
| `watchdog` | `false` only for an image built without the hardware watchdog. Such a device refuses to heat. |
| `bench` | `true` for a bench image, which `tick-bench` needs. |

`clock` measures the device's clock against the host's. On a healthy
board the rate is within about 100 ppm of nominal, and the residual is a
few hundred ticks or less:

```text
rate 10000749.0 Hz (+74.90 ppm), max residual 1 ticks (all samples), uncertainty 0.4 us
```

### Drivers and motors

> **Warning:** these commands move motors on a real board. Make sure the
> axis has room to move.

A motor refuses to enable or move until `driver setup` has configured
its driver since the board started, with the motor supply on. A typical
session:

```sh
ks-device --serial $DEV driver setup 0 --current 0.6
ks-device --serial $DEV motor enable 0
ks-device --serial $DEV move 0 3200 1
ks-device --serial $DEV motor disable 0
```

```text
motor 0: run 0.581 A, hold 0.275 A rms (sense 0.11 ohm), 16 microsteps (interpolated), StealthChop; ...
motor 0: moved 3200.107 microsteps in 1 s (peak 0.2133 usteps/tick), final position 6950.107 (bit-exact)
```

`bit-exact` means that the position the device reports equals the one
the host computed for the same move.

The motor number `M` is the motor's index on the board, counted from 0.
The `driver` commands work with TMC2209 and TMC5160 drivers.

| command | effect |
|---|---|
| `driver setup M --current A` | Configure the driver from physical units, check it and mark the motor configured. The motor must be released. |
| `driver status M` | Show GSTAT and DRV_STATUS decoded. A driver that has reset since its setup is marked unconfigured and released. |
| `driver info M` | Show the driver kind and bus address that the image has for the motor. |
| `driver read M REG` | Read one register, by number or by name: `gconf`, `gstat`, `ifcnt`, `slaveconf`, `ioin`, `ihold_irun`, `tpowerdown`, `chopconf`, `drv_status`. |
| `driver write M REG VALUE` | Write one register and check the write. `VALUE` is decimal or `0x` hex. |
| `driver unconfigure M` | Mark the motor unconfigured, which releases it. |
| `motor enable M`, `motor disable M` | Energise or release the motor. |
| `move M USTEPS SECONDS` | Enable the motor, wait for the driver to settle, and move `USTEPS` microsteps in `SECONDS` seconds with a trapezoidal profile. A negative `USTEPS` moves the other way. `--poll-driver M` reads that driver's status throughout the move. |

The options of `driver setup`:

| option | meaning |
|---|---|
| `--current A` | RMS run current in amperes. Required; never exceeded. |
| `--hold F` | Hold current as a fraction of the run current, 0 to 1. Default 0.5. |
| `--microsteps N` | Microsteps per full step: 1, 2, 4 and so on up to 256. Default 16. |
| `--spreadcycle` | Use SpreadCycle instead of StealthChop. |
| `--no-interpolate` | Do not interpolate to 256 microsteps. |
| `--sense-ohm R` | The sense resistor, in ohms. |
| `--board FILE` | Read the sense resistor from this board file instead. Default `configs/boards/btt-skr-mini-e3-v3.0.board.kdl`. |

Which drivers an image has is fixed when it is built: those of the board
file, plus the socket modules of the printer config. With
`ks-fw build --board`, give the socket modules as
`--config-node 'firmware { socket-modules "M1=tmc2209" }'`.

### Other device commands

| command | effect |
|---|---|
| `halt` | Stop all motion. A latched fault stays latched. |
| `clear-fault` | Clear a latched fault and re-arm the device. A lock-out fault ends only with a reset; the command then says so and fails. |
| `pwm INDEX DUTY [--hold SECS]` | Set PWM output `INDEX`, in the board file's order, to a duty given as `0..1`, `N%` or `A/B`. It is a raw setting: no printer config is used and no heater or motor is touched. `--hold` keeps the session open that many seconds. |
| `led info` | Report the addressable LED chain. |
| `led HEX...` | Send one frame of raw bytes, in wire order: `led 00ff00 ff0000`. `--repeat N` sends it N times, rotated by 3 bytes each time, `--every MS` apart (default 20). |
| `bootloader` | Reboot into Katapult, or an RP2040 without it into its ROM bootloader, and print the flashing command. It also works on an image built for another schema. Refused while a motor moves, and for a bootloader that software cannot enter. See [Flashing](05-flashing.md). |
| `call PATH [JSON]` | Call a protocol endpoint by name: `call kiseki/motion/pos '{"motor":0}'`. `--schema-dir DIR` holds the schemas of other builds (default `schema-out`). |

### Commands that need no device

`devices`, `board`, `home`, `home-sim` and `sync-toggle` open their own
devices, or none, and take no transport option. Give the command word
first: `ks-device devices --can can0`. `ks-device COMMAND --help` lists
each command's options.

`devices` lists the Kiseki devices on USB and CAN, and the CAN
interfaces that Kiseki mainboards bridge. The `id` it shows is what
goes into a printer config's `link ... id=`.

| option | effect |
|---|---|
| `--can IFNAME` | Scan this CAN interface; give it once per bus. The scan is passive and changes nothing. |
| `--bitrate BIT/S` | The bus bit rate, for timeouts. |
| `--usb-details` | Open each USB device to read its identity, including the image id. |
| `--reset` | Reset every node id of the scanned buses first. Refused while another host is active, unless `--force` is also given. |
| `--sim-bus N` | List a simulated bus of `N` devices instead. |

```text
$ ks-device devices --sim-bus 2
simulated CAN bus (passive scan, 86 ms bus time): 2 device(s)
  key 9b497f938e84  node  -  id sim-2  build hash 0000000000000000  image id none  firmware 0.2.4  compatible
  key d93d615feb9f  node  0  id sim-1  build hash 0000000000000000  image id none  firmware 0.2.4  compatible
```

`board check FILE` loads a board file and prints a summary and its
hash. With `--effective` it prints the board file instead, with its
`based-on` chain merged and each line marked with the file and line that
wrote it.

`home`, `home-sim` and `sync-toggle` test triggered stops and clock
synchronisation across two devices. They are for developers checking
the firmware.

### A simulated device that keeps its state

`--sim` creates a fresh simulated device for every command. For one that
lasts across commands, run `ks-sim` on a pseudo-terminal:

```sh
cargo build -p kiseki-sim --features serial
target/debug/ks-sim --pty                 # prints the pty, such as /dev/pts/17
ks-device --serial /dev/pts/17 identify
```

`ks-sim --id` sets the device id. `ks-sim --can IFNAME`, with `--tx-id`
and `--rx-id`, puts it on a CAN interface with a fixed pair of ids.

### Measuring the motion tick

`tick-bench` measures how long the firmware's motion tick takes while
motors stream. It needs a *bench image*, built with
`ks-fw build ... --features bench-stream`, which keeps the drivers
disabled so that nothing moves. Any other image refuses. `--sim` gives a
simulated bench device.

```sh
ks-device --serial $DEV tick-bench --profile a --seconds 30
ks-device --sim tick-bench --profile b --seconds 2 \
    --config configs/printers/ender3-skr-mini-test-fixture.kdl \
    --gcode data/test-data/test-print.gcode
```

| profile | streams |
|---|---|
| `a` | one motor at 1000 steps/s |
| `b` | every motor of a printer's first device, replaying a print |
| `c` | every motor at the step limit, reversing every 20 ms |
| `d` | one motor replaying that print's extruder |
| `s` | a sweep of step counts over 1, 2, ... up to all motors, pass or fail per run |

`--profile` takes one profile, several separated by commas, or `all`,
which means `a` to `d` and is the default. `--seconds` is the streaming
time per profile, up to 3600; default 20.

On an image with motor groups, `--joined` joins them first. A group then
counts as one motor, and the limit is that of the joined groups. Without
it the groups are split. It works with profiles `a`, `c` and `s`. The
first line of the output names the grouping. A joined pass covers the
time that all the motors took, but not that each motor of a group stepped:
the device reports their position from the first one's.

Profiles `b` and `d` replay a print, so they need a G-code file
(`--gcode`, no default) and a printer config. `--config` is looked up as
for `ks-printer`: `$KISEKI_CONFIG`, then
`$XDG_CONFIG_HOME/kiseki/printer.kdl`. Without them `tick-bench` refuses
before it opens a device.

A healthy report shows `tick (whole body)` well below `period`, zero
`motion ticks lost` and `enqueue replies lost`, `guard tripped` false,
and ends `fault: none; final positions bit-exact`. The other options are
in `ks-device tick-bench --help` and [`fw/README.md`](../../fw/README.md).

`halt-test` reads the self-test that the RP2040 bench image with
`step-output "precise-pio"` runs once at boot, and judges it: one line
per check, `PASS` or `FAIL`, and an error exit unless every check
passes. Other bench images report that the test did not run; any other
image refuses ([`docs/rp2040.md`](../rp2040.md), "Tick statistics and
the bench image").

```sh
ks-device --serial $DEV halt-test
```
