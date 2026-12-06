# 4. Talking to a device

`kiseki-device` talks to one board without a printer config: identify it,
set up a driver, move a motor, reboot it into its bootloader, measure it.
It runs one command and exits. To run a printer use `kiseki-printer`
([page 6](07-other-commands.md), [page 9](06-running-kiseki.md)). The full usage
is at the top of `crates/kiseki-device/src/main.rs`.

```text
kiseki-device [--serial PATH | --can IFNAME [--id ID] | --sim-bench] [--schema-dir DIR] COMMAND
```

| option | talks to |
|---|---|
| none | a simulated device inside the tool, for this one command |
| `--serial PATH` | a USB device (`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`) or a `kiseki-sim --pty` |
| `--can IFNAME [--id ID]` | a device on CAN (Linux, SocketCAN); the bus is brought up as a host does, with discovery |
| `--sim-bench` | a simulated bench device, for `bench stream` only |

A board owned by another Kiseki program (a running `kiseki-printer`, a
flash) is refused before anything is sent: `... is in use by another Kiseki
process (pid N, kiseki-printer)`. The check follows the board's USB id, so
another `/dev/ttyACM*` name for the same board is refused too. Ask the
daemon instead (`kiseki-cli`), or stop it.

A simulated device that keeps its state between commands:

```sh
cargo build -p kiseki-sim --features serial
target/debug/kiseki-sim --pty                 # prints the pty, e.g. /dev/pts/17
kiseki-device --serial /dev/pts/17 identify
```

## Commands

| command | does |
|---|---|
| `devices [--can IF]... [--usb-details] [--sim-bus N]` | list Kiseki devices: USB by id, CAN by a passive scan. The `id` is what goes into a printer config's `link ... id=` |
| `identify` | identity, capabilities, schema check, bootloader, reset cause, watchdog, any latched fault. On an RP2040 board it also prints a `Katapult CAN UUID` line, which means nothing there |
| `clock` | estimate the device clock against the host's |
| `halt`, `clear-fault` | stop all motion (a latched fault stays); clear the fault and re-arm. A lock-out (`TickOverrun`, `BootCheck`, `InterruptPriority`, `InternalError`) ends only by reset |
| `host-timeout [off\|SECONDS]` | query or set the host-loss timeout (RAM only; a reset restores 5 s) |
| `driver info\|status\|read\|write\|setup\|attach\|unconfigure ...` | TMC2209 drivers (below) |
| `motor enable\|disable M` | energise or release a motor |
| `move M USTEPS SECONDS [--poll-driver M]`, `stream` | move a motor; `stream` a demo move on motor 0 |
| `pwm INDEX DUTY [--hold SECS]` | set a board PWM output (`pwm-output` order; `0..1`, `N%` or `A/B`); no printer config |
| `led info`, `led HEX... [--repeat N] [--every MS]` | addressable LED chain 0, raw bytes in wire order |
| `bootloader` | reboot into Katapult (STM32) or the RP2040 ROM's BOOTSEL, and print the next step ([Flashing](05-flashing.md)) |
| `call PATH [JSON]` | call an endpoint by name |
| `bench stream ...` | measure the motion tick on a bench image (below) |
| `board check FILE` | load a board file and print a summary and its hashes |
| `home-sim`, `home ...`, `sync-toggle ...` | triggered stop and cross-device clock tests on two devices. `home --sensor-serial PATH\|--sensor-can IF --motor-serial PATH --motors 0[,1] --distance USTEPS --speed USTEPS_PER_S [--input N] [--level high\|low] [--accel A] [--keepalive-ms T]`; `sync-toggle --a-serial PATH --b-serial PATH --pin-a N --pin-b M [--count K] [--period-ms T]` (`--a-can`/`--b-can IF` for CAN); full usage in `crates/kiseki-device/src/main.rs` |

## identify

```text
id sim  build hash 0000000000000000  firmware 0.1.0  compatible
DeviceInfo { schema_hash: ..., protocol_version: 12, board_hash: 0, link: Virtual,
    caps: Capabilities { tick_rate_hz: 10000000, motion_tick_ticks: 500, motors: 3, ... max_steps_per_tick: 25, ... }, uid_hash: 0 }
SystemInfo { bootloader: Simulated, reset_cause: ResetCause { ... }, watchdog: true, bench: false }
```

| field | meaning |
|---|---|
| first line | device id, build hash, firmware version; `compatible` when the protocol matches this host |
| `board_hash` | the build hash: board file, link and firmware options of the image |
| `tick_rate_hz`, `motion_tick_ticks` | device tick and motion tick. STM32G0: 8 MHz and 800 (10 kHz); H723: 400 (20 kHz); a timed-step G0 image 1600 (5 kHz); RP2040: 1 MHz |
| `max_steps_per_tick` | the step limit per motor per motion tick (SKR Mini 12, EBB36 25) |
| `max_message` | 512 on USB, 255 on CAN |
| `uid_hash` | hash of the chip's unique ID; on CAN its low 6 bytes are the Katapult UUID |
| `bootloader` | decides whether `bootloader` works |
| `watchdog` | `true` on every default image; `false` only for an image built with `firmware { watchdog #false }`: such a device refuses to heat |

The device's own clock rate should be within about 100 ppm of nominal and
the `clock` residual a few hundred device ticks or less.

## Host-loss timeout

When a device hears no command for its timeout (5 s by default) it stops
motion and releases every driver. Only commands count (enable, a move,
halt, heater, PWM output and LED commands, a register write); reads (`identify`,
`clock`, `driver status`, ...) never restart the timer. Because
`kiseki-device` exits after each command, a motor enabled with
`motor enable` is released about 5 s later unless another command follows.

```sh
kiseki-device --serial $DEV host-timeout 30       # 1 to 86400 s
kiseki-device --serial $DEV host-timeout off      # never release (care: Z)
```

## Drivers and motors

A motor with a TMC2209 refuses to enable or move until its driver has been
configured since the device started (motor supply on).

```sh
kiseki-device --serial $DEV driver setup 0 --current 0.6     # RMS amperes
kiseki-device --serial $DEV driver status 0
kiseki-device --serial $DEV motor enable 0
kiseki-device --serial $DEV move 0 3200 1                     # 3200 microsteps in 1 s
kiseki-device --serial $DEV motor disable 0
```

```text
motor 0: run 0.581 A, hold 0.275 A rms (sense 0.11 ohm), 16 microsteps (interpolated), StealthChop; ...
motor 0: moved 3200.107 microsteps in 1 s (peak 0.2133 usteps/tick), final position 6950.107 (bit-exact)
```

`driver setup` options: `--current A` (required), `--hold F`,
`--microsteps N`, `--spreadcycle`, `--no-interpolate`, and the sense
resistor as `--sense-ohm R` or `--board FILE` (default the SKR Mini's).
`driver read M REG` and `driver write M REG VAL` access one register.
`driver attach M [ADDR]` declares a socket module with its own line
(Octopus). `bit-exact` means the device's position equals the host's own
computation. **These commands move motors on a real board.**

## Calling an endpoint by name

```sh
kiseki-device call kiseki/motion/pos '{"motor":0}'
```

`call` needs no schema file: a device on the schema the binary was built with
uses the one built into it, so it works on a deployed host. Only a device on
another schema reads `schema-out/kiseki-schema-<hash>.json` (`--schema-dir`),
written by `cargo run -p kiseki-proto --features std --bin kiseki-schema-dump`.

## bench stream

Measures the motion tick while motors stream. Refused unless the device is
a bench image (`cargo build-fw ... --features bench-stream`), whose driver
enables are held off so nothing moves.

```sh
kiseki-device --serial $DEV bench stream --profile a --seconds 30
kiseki-device --sim-bench bench stream --profile a --seconds 2
```

| profile | streams |
|---|---|
| `a` | one motor at 1000 steps/s |
| `b` | every motor of a printer's first device, replaying a real print (`--config`, `--gcode`) |
| `c` | up to four motors at the step limit, reversing every 20 ms (`--steps N`) |
| `d` | one motor replaying the extruder of that print |
| `s` | a sweep of step counts over 1 to 4 motors, then `c`; a PASS/FAIL line per run and a summary table |

In the report, `tick (whole body)` must stay well below `period`;
`motion ticks lost`, `enqueue replies lost` and `guard tripped` must be 0
or `false`; `fault: none; final positions bit-exact` is the healthy end.
To measure above the build's limit, build with `--set burst-limit=25`.
More options: `--repeat K` (repeat the profiles), `--series NAME` and
`--from N` (the sweep), `--leds MS` (frames on the LED chain while
streaming), `--profile all`; the `bench-lean` and `tick-profile` features
are explained in [`fw/README.md`](../../fw/README.md).
