# 13. Talking to a device

`ks-device` talks to one board directly, without a printer config. It
can identify the board, configure a stepper driver, move a motor, set an
output, reboot the board into its bootloader and measure it. Each
invocation runs one command and exits.

You do not need `ks-device` to run a printer. Use it when you bring up a
new board, or look into a problem below the level of the printer.

## Choosing the device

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

## Before you move anything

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

## Identifying a board

`identify` shows the board's identity, what its firmware can do, which
bootloader it was built for, why it last reset, and any fault it latched
while no host was listening. On the simulated device, shortened:

```text
$ ks-device --sim identify
id sim  build hash 0000000000000000  image id none  firmware 0.1.0  compatible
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

## Drivers and motors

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

## Other device commands

| command | effect |
|---|---|
| `halt` | Stop all motion. A latched fault stays latched. |
| `clear-fault` | Clear a latched fault and re-arm the device. A lock-out fault ends only with a reset; the command then says so and fails. |
| `pwm INDEX DUTY [--hold SECS]` | Set PWM output `INDEX`, in the board file's order, to a duty given as `0..1`, `N%` or `A/B`. It is a raw setting: no printer config is used and no heater or motor is touched. `--hold` keeps the session open that many seconds. |
| `led info` | Report the addressable LED chain. |
| `led HEX...` | Send one frame of raw bytes, in wire order: `led 00ff00 ff0000`. `--repeat N` sends it N times, rotated by 3 bytes each time, `--every MS` apart (default 20). |
| `bootloader` | Reboot into Katapult (STM32) or the ROM bootloader (RP2040) and print the flashing command. It also works on an image built for another schema. Refused while a motor moves, and for a bootloader that software cannot enter. See [Flashing](05-flashing.md). |
| `call PATH [JSON]` | Call a protocol endpoint by name: `call kiseki/motion/pos '{"motor":0}'`. `--schema-dir DIR` holds the schemas of other builds (default `schema-out`). |

## Commands that need no device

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
  key 9b497f938e84  node  -  id sim-2  build hash 0000000000000000  image id none  firmware 0.1.0  compatible
  key d93d615feb9f  node  0  id sim-1  build hash 0000000000000000  image id none  firmware 0.1.0  compatible
```

`board check FILE` loads a board file and prints a summary and its
hash. With `--effective` it prints the board file instead, with its
`based-on` chain merged and each line marked with the file and line that
wrote it.

`home`, `home-sim` and `sync-toggle` test triggered stops and clock
synchronisation across two devices. They are for developers checking
the firmware.

## A simulated device that keeps its state

`--sim` creates a fresh simulated device for every command. For one that
lasts across commands, run `ks-sim` on a pseudo-terminal:

```sh
cargo build -p kiseki-sim --features serial
target/debug/ks-sim --pty                 # prints the pty, such as /dev/pts/17
ks-device --serial /dev/pts/17 identify
```

`ks-sim --id` sets the device id. `ks-sim --can IFNAME`, with `--tx-id`
and `--rx-id`, puts it on a CAN interface with a fixed pair of ids.

## Measuring the motion tick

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
| `c` | up to four motors at the step limit, reversing every 20 ms |
| `d` | one motor replaying that print's extruder |
| `s` | a sweep of step counts over 1 to 4 motors, pass or fail per run |

`--profile` takes one profile, several separated by commas, or `all`,
which means `a` to `d` and is the default. `--seconds` is the streaming
time per profile, up to 3600; default 20.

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
