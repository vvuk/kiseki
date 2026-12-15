# 10. Talking to a device

`ks-device` is a debug tool. It talks to one board directly, without a
printer config: it can identify the board, set up a driver, move a motor,
reboot the board into its bootloader and measure it. Each invocation runs
one command and exits.

You do not need this tool to run a printer. Use it when you bring up a new
board or look into a problem.

```text
ks-device [--serial PATH | --can IFNAME [--id ID] | --sim] COMMAND
```

| option | talks to |
|---|---|
| `--sim` | a simulated device inside the tool, in virtual time, for this one command (not with `--serial` or `--can`); for `tick-bench` it is a simulated bench device |
| `--serial PATH` | a USB device, at `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00` (`-if01` for an image with a CAN bridge) |
| `--can IFNAME [--id ID]` | a device on CAN (Linux SocketCAN) |

One of the three is required; without any, `ks-device` refuses and names them
(nothing is simulated unless you give `--sim`). Without a command, `ks-device`
runs `identify`. The transport options go before or after the command. The
CAN options `--force-can-reset`, `--can-fixed-ids` and `--bitrate N` go with
`--can` (they are refused with `--sim`).

`devices`, `board`, `home`, `home-sim` and `sync-toggle` take their own options
and no `--serial` or `--sim`: give the word first (`ks-device devices --can
can0`). `ks-device COMMAND --help` lists the options of one command. A usage
error (a missing, unknown or conflicting argument) exits with 2, a failed
command (also a bad argument of `led`) with 1.

A board that another Kiseki program owns, such as a running
`ks-printer`, is refused before anything is sent. Use `ks`
instead, or stop that program.

## Commands

| command | does |
|---|---|
| `devices [--can IF]...` | List Kiseki devices on USB and CAN, and the CAN interfaces that Kiseki mainboards bridge (found by their USB strings). The `id` shown is what goes into a printer config's `link ... id=`. |
| `identify` | Show the board's identity, capabilities, bootloader, reset cause, watchdog and any latched fault. |
| `clock` | Estimate the device's clock against the host's. |
| `halt` | Stop all motion. |
| `clear-fault` | Clear a latched fault. A lock-out ends only with a reset: the command then names it and fails. |
| `host-timeout [off\|SECONDS]` | Show or set the host-loss timeout. |
| `driver ...` | TMC2209 drivers; see [below](#drivers-and-motors). |
| `motor enable\|disable M` | Energise or release a motor. |
| `move M USTEPS SECONDS` | Move a motor by a number of microsteps. |
| `pwm INDEX DUTY [--hold SECS]` | Set a PWM output of the board. The duty is `0..1`, `N%` or `A/B`. |
| `led info`, `led HEX...` | The addressable LED chain: raw bytes in wire order. |
| `bootloader` | Reboot into Katapult (STM32) or the ROM bootloader (RP2040); see [Flashing](05-flashing.md). |
| `call PATH [JSON]` | Call a protocol endpoint by name, for example `call kiseki/motion/pos '{"motor":0}'`. |
| `board check FILE` | Load a board file and print a summary and its hashes. `--effective` prints the board file with its `based-on` chain merged instead, each line with the file and line that wrote it. |
| `tick-bench ...` | Measure the motion tick on a bench image; see [below](#measuring-the-motion-tick). |

There are also commands for testing triggered stops and clock
synchronisation across two devices (`home`, `home-sim`, `sync-toggle`).
`ks-device --help` gives the full usage.

## identify

```text
id sim  build hash 0000000000000000  image id none  firmware 0.1.0  compatible
DeviceInfo { schema_hash: ..., protocol_version: 12, board_hash: 0, link: Virtual,
    caps: Capabilities { tick_rate_hz: 10000000, motion_tick_ticks: 500, motors: 3, ... max_steps_per_tick: 25, ... }, uid_hash: 0 }
SystemInfo { bootloader: Simulated, reset_cause: ResetCause { ... }, watchdog: true, bench: false }
```

| field | meaning |
|---|---|
| first line | The device id, build hash, image id and firmware version. `compatible` means the firmware's protocol matches this host. |
| image id | Which firmware image the board runs: eight hex digits, the same as the `image id:` line `cargo fw build` printed for that image. Two images of other code for the same board and options have the same build hash but different image ids. `none` from firmware older than the image id, from an image built without `cargo fw`, and from the simulator. `ks-device devices` shows it too (USB with `--details`, and CAN). |
| `board_hash` | The build hash: the board file, link and firmware options of the image. |
| `tick_rate_hz`, `motion_tick_ticks` | The device's clock rate and the length of a motion tick in clock ticks. An STM32G0 has 8 MHz and 800 (10 kHz); an H723 has 400 (20 kHz). |
| `max_steps_per_tick` | The step limit per motor per motion tick. |
| `uid_hash` | A hash of the chip's unique ID. On CAN its low 6 bytes are the Katapult UUID. |
| `bootloader` | Which bootloader the image was built for. |
| `watchdog` | `false` only for an image built without the watchdog. Such a device refuses to heat. |

As a health check, `clock` should report a rate within about 100 ppm of
nominal and a residual of a few hundred ticks or less.

## Host-loss timeout

A device that hears no command for its timeout, 5 s by default, stops
motion and releases every driver. Only commands restart the timer; reads
such as `identify` and `clock` do not.

Because `ks-device` exits after each command, a motor enabled with
`motor enable` is released about 5 s later unless another command follows.
To work on a board for longer, raise the timeout:

```sh
ks-device --serial $DEV host-timeout 30       # 1 to 86400 s
ks-device --serial $DEV host-timeout off      # never release; take care with Z
```

The setting is lost when the board resets.

## Drivers and motors

> **These commands move motors on a real board.**

A motor with a TMC2209 refuses to enable or move until its driver has been
configured since the board started, with the motor supply on.

```sh
ks-device --serial $DEV driver setup 0 --current 0.6     # RMS amperes
ks-device --serial $DEV driver status 0
ks-device --serial $DEV motor enable 0
ks-device --serial $DEV move 0 3200 1                     # 3200 microsteps in 1 s
ks-device --serial $DEV motor disable 0
```

```text
motor 0: run 0.581 A, hold 0.275 A rms (sense 0.11 ohm), 16 microsteps (interpolated), StealthChop; ...
motor 0: moved 3200.107 microsteps in 1 s (peak 0.2133 usteps/tick), final position 6950.107 (bit-exact)
```

`bit-exact` means that the position the device reports equals the
position the host computed.

| `driver` subcommand | does |
|---|---|
| `setup M --current A` | Configure the driver. Options: `--hold F`, `--microsteps N`, `--spreadcycle`, `--no-interpolate`, and the sense resistor as `--sense-ohm R` or `--board FILE`. |
| `status M`, `info M` | Show the driver's state. `info` shows the image's driver for the motor: which drivers an image has is fixed when it is built (the board file plus the socket modules of the printer config, `cargo fw build --config <config>`, or in board mode `--config-node 'firmware { socket-modules "M1=tmc2209" }'`); every one of them refuses to be enabled until `setup` has configured it. There is no `attach`. |
| `read M REG`, `write M REG VAL` | Access one register. |
| `unconfigure M` | Forget the driver's configuration. |

## A simulated device that keeps its state

With `--sim`, `ks-device` creates a fresh simulated device for each
command. For a simulated device that lasts across commands, run
`ks-sim` on a pty (`ks-sim --help`: `--id`, `--can IFNAME` with `--tx-id`/`--rx-id`
for a fixed CAN id pair, `--pty`):

```sh
cargo build -p kiseki-sim --features serial
target/debug/ks-sim --pty                 # prints the pty, such as /dev/pts/17
ks-device --serial /dev/pts/17 identify
```

## Measuring the motion tick

`tick-bench` measures how long the motion tick takes while motors
stream. It needs a bench image (`cargo fw build ... --features
bench-stream`), which keeps the drivers disabled so that nothing moves.

```sh
ks-device --serial $DEV tick-bench --profile a --seconds 30
ks-device --sim tick-bench --profile a --seconds 2
ks-device --sim tick-bench --profile b --seconds 2 \
    --config configs/printers/ender3-skr-mini-test-fixture.kdl \
    --gcode data/test-data/test-print.gcode
```

`--gcode` has no default and `--config` has the printer-config lookup
(`$KISEKI_CONFIG`, then `$XDG_CONFIG_HOME/kiseki/printer.kdl`;
[Running Kiseki](06-running-kiseki.md), "Which printer config"): both are
needed for the recorded profiles `b` and `d` (so for `all`), and
`tick-bench` refuses to start without them, before it opens a device or
sends anything. Profiles `a`,
`c` and `s` need neither.

| profile | streams |
|---|---|
| `a` | one motor at 1000 steps/s |
| `b` | every motor of a printer's first device, replaying a real print (`--config`, `--gcode`) |
| `c` | up to four motors at the step limit, reversing every 20 ms |
| `d` | one motor replaying the extruder of that print |
| `s` | a sweep of step counts over 1 to 4 motors, with a pass or fail line per run |

A healthy report shows `tick (whole body)` well below `period`, zero
`motion ticks lost` and `enqueue replies lost`, `guard tripped` false, and
ends with `fault: none; final positions bit-exact`.

The remaining options and the bench build features are described in
[`fw/README.md`](../../fw/README.md).
