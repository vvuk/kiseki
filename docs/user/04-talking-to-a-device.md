# 4. Talking to a device

> **Hardware status:** every command on this page was run against the
> simulator while writing it, and the output shown is from those runs. On a
> real board, on the SKR Mini E3 V3.0 over USB in an Ender 3 (2026-11-30):
> `identify`, `clock`, `bench stream`, `driver status` and `driver setup`,
> `motor enable` and `move` on X and Y. `stream`, the two-device `home` and
> `sync-toggle`, CAN and the host-loss release have **not** run on
> hardware.

`kiseki-device` talks to one device at a time with the commands on this page
(it was the device half of `kiseki-cli`; `kiseki-cli` keeps the printer client,
`docs/binaries-proposal.md`).
Driving a whole printer from a config is on
[Running a print on the simulator](06-running-a-print.md).

## Choosing the device

| option | talks to |
|---|---|
| none | a simulated device started inside the tool's own process; it lives for that one command |
| `--serial PATH` | a USB serial device (`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`), or the pty of a `kiseki-sim --pty` |
| `--can IFNAME [--id DEVICE-ID]` | a device on a CAN interface (needs `kiseki-device` built with `--features socketcan`); the bus is brought up as a host does, with discovery |
| `--sim-bench` | a simulated bench device, for `bench stream` only |

A device another Kiseki program owns (a running `kiseki-printer`, another
`kiseki-device` or `kiseki-cli`) is refused before anything is sent: `... is in use by
another Kiseki process (pid N, kiseki-printer); stop that process ...`.
There is no override: two programs on one serial port steal each other's
replies. Ask the daemon (`kiseki-cli --daemon status`) or stop it first.
This holds for every name of the board: before opening a path, the tool
reads the USB id of the board behind it from the kernel (nothing is sent)
and is refused if another program owns that id, even while that program
has no port open (the board just reset or came back as another
`/dev/ttyACM*`). A `kiseki-cli --config ... machine` session owns its
boards the same way until it ends.

A simulated device that keeps its state between commands, as a real board
does:

```sh
cargo build -p kiseki-sim --features serial
target/debug/kiseki-sim --pty          # prints the pty path, for example /dev/pts/17
kiseki-device --serial /dev/pts/17 identify
```

## Finding devices

```sh
kiseki-device devices                     # Kiseki USB devices by id
kiseki-device devices --can can0          # passive scan of a CAN bus (changes nothing)
kiseki-device devices --sim-bus 2         # the same scan on a simulated bus with 2 devices
```

```text
simulated CAN bus (passive scan, 86 ms bus time): 2 device(s)
  key 9b497f938e84  node  -  id sim-2  build hash 0000000000000000  firmware 0.1.0  compatible
  key d93d615feb9f  node  0  id sim-1  build hash 0000000000000000  firmware 0.1.0  compatible
```

The `id` is what goes into a printer config's `link ... id="..."`.

## A printer config and its firmware image

`kiseki-cli --config <printer.kdl> machine|gcode|print` brings the printer up
from its config and first checks every device in the config: identify, the device
id, the build hash and the link, **before any device is cleared, armed or
enabled**. An image is accepted when its build hash is the one the config implies:
built by `cargo build-fw <printer.kdl> --device D` (the hash folds in the board,
the link, the firmware options the config derives and the cargo features, so a
bench or test image, an image of another config or an image from before this
check is refused with `ERROR: device ... runs firmware that was not built for this
config`; see `03-flashing.md`).

For development and bench tests that deliberately run a config against another
image, add `--allow-firmware-mismatch` (kiseki-cli only; the daemon has no such
option):

```sh
kiseki-cli --config configs/printers/ender3-hwtest.kdl --allow-firmware-mismatch machine status
# WARNING: device `main` runs firmware that was NOT built for this config (reports build hash
#   0x..., the config implies 0x...: ...); continuing because --allow-firmware-mismatch was given. ...
```

The hash mismatch becomes that one WARNING line (naming the device and both
hashes) and the machine comes up; every other check stays (schema hash, device
id and previous id, link kind, and what the device itself refuses, for example an
eddy probe bus built for other pins). The image may lack what the config relies
on: use it for tests, not for printing. `kiseki-device` talks to any
image.

## identify

```sh
kiseki-device identify
```

```text
id sim  build hash 0000000000000000  firmware 0.1.0  compatible
DeviceInfo {
    schema_hash: 5595032824587931831,
    protocol_version: 12,
    board_hash: 0,
    link: Virtual,
    caps: Capabilities {
        tick_rate_hz: 10000000,
        motion_tick_ticks: 500,
        max_segment_order: 3,
        motors: 3,
        queue_depth: 64,
        pins: 4,
        pin_schedule_depth: 8,
        sensors: 1,
        inputs: 2,
        groups: 2,
        max_message: 255,
        max_steps_per_tick: 25,
        unavailable_motors: 0,
    },
}
schema hash 4da58cb5d036d0b7, board hash 0000000000000000, link Virtual, max message 255 (client uses 255)
SystemInfo {
    bootloader: Simulated,
    reset_cause: ResetCause { power: false, pin: false, software: false, independent_watchdog: false, ... },
    watchdog: true,
    bench: false,
}
```

This is the built-in simulated device without a board file: its
`max_steps_per_tick` is the simulator's default, 25. A real G0 board
reports the limit its build computed for its driven motors (SKR Mini with
four motors 14, EBB36 25; not yet confirmed on hardware at the 10 kHz
tick), and a simulated printer from a config takes its firmware's limit
per board.

How to read it:

| field | meaning |
|---|---|
| first line | device id, device build hash, firmware version, and whether the firmware's protocol matches this host tool. `compatible` is what you want |
| `schema_hash`, `protocol_version` | must equal the host's, or `identify` fails with a message to reflash |
| `board_hash` | the device build hash: identifies the board file, the link and the firmware options the image was built with. `kiseki-device board check <file>` prints the board and link part; `kiseki-cli --config <printer.kdl> machine status` refuses an image built with other options than the config asks for, `kiseki-cli` without `--config` does not check it |
| `tick_rate_hz`, `motion_tick_ticks` | device tick rate and the motion tick in device ticks. A real STM32G0 board (SKR Mini, EBB36) reports 8 000 000 and 800 (10 kHz), the Octopus H723 400 (20 kHz); an experimental timed-step G0 image 1600 (5 kHz) |
| `motors`, `queue_depth` | motor channels and segment queue slots per motor |
| `pins` | host-controllable toggle pins; 0 on a default firmware image |
| `inputs`, `groups` | trigger inputs and stop-group slots |
| `max_message` | largest message the device accepts on this link: 512 on USB, 255 on CAN |
| `max_steps_per_tick` | the step-rate limit per motor per motion tick |
| `bootloader` | the bootloader the image was built for; decides whether `bootloader` works |
| `reset_cause` | why the chip last reset. After a watchdog reset a `WARNING` line follows |
| `watchdog` | whether the image runs the hardware watchdog. `false` on default (Katapult) images: such a device refuses to heat |
| `bench` | `true` on a bench image |

If the device holds a fault, `identify` ends with it:

```text
fault reported: Fault { source: System, code: TickOverrun, ... }
locked out until reset: ...
```

## clock

```sh
kiseki-device clock
```

```text
rate 10000699.5 Hz (+69.95 ppm), max residual 391 ticks
```

Fifty clock exchanges and a fit. The rate should be within about 100 ppm of
nominal on a crystal board, and the residual a few hundred device ticks or
less (8 ticks are 1 us on the STM32 boards).

## Faults and stopping

```sh
kiseki-device halt             # stop all motion, discard queues; a latched fault stays
kiseki-device clear-fault      # clear the latched fault and re-arm
```

```text
HaltAck { tick: 3221429128 }
no fault was latched
```

`clear-fault` does nothing for a lock-out (`TickOverrun`, `BootCheck`,
`InterruptPriority`, `InternalError`): only a reset ends those.

## Host-loss timeout

```sh
kiseki-device host-timeout             # query
kiseki-device host-timeout 30          # seconds, 1 to 86400
kiseki-device host-timeout off         # never release (use with care)
```

```text
host-loss timeout: 5 s (motion stops and every driver is released after that long without a host message)
```

The setting is in RAM only; a device reset restores 5 s. Because the tool
exits after each command, a motor enabled with `motor enable` is released
about 5 s later unless the next command arrives in time.

Only commands count as "a host message" here (enable, a move, halt,
`clear-fault`, heater, fan and LED commands, setting the timeout, a
driver register write). Reads do not: `identify`, `describe`, `clock`,
`position`, `inputs`, `driver status` and the other queries leave the
timer running, so polling a board with them never keeps its motors
energised. (Before 2026-12-01 every command but `identify` and
`describe` counted; a loop of `clock` or `position` could hold a motor
enabled indefinitely. It cannot any more.) A printer session
(`--config`, the daemon) keeps its boards alive by itself.

## Drivers and motors

A motor with a TMC2209 refuses to be enabled or to move until its driver has
been configured since the device started. On real hardware this needs the
motor supply on.

```sh
kiseki-device --serial $DEV driver info 0
kiseki-device --serial $DEV driver setup 0 --current 0.6
kiseki-device --serial $DEV driver status 0
kiseki-device --serial $DEV motor enable 0
kiseki-device --serial $DEV motor disable 0
```

```text
motor 0: Tmc2209 at address 0
motor 0: run 0.581 A, hold 0.275 A rms (sense 0.11 ohm), 16 microsteps (interpolated), StealthChop; GCONF 0x000001c0 CHOPCONF 0x14030045 IHOLD_IRUN 0x00081208; IFCNT 6; was reset true
```

`driver setup` options: `--current A` (RMS, required), `--hold F` (hold
current as a fraction of run), `--microsteps N`, `--spreadcycle`,
`--no-interpolate`, and `--sense-ohm R` or `--board FILE` for the sense
resistor (default: the SKR Mini E3 V3.0 board file). `driver read <motor>
<reg>` and `driver write <motor> <reg> <value>` access single registers.
`driver attach <motor> [address]` declares a TMC2209 module in a socket that
has its own line (Octopus).

Without the configuration the device answers:

```text
error: motor 0: driver not configured since the device started; run `kiseki-device driver setup 0 --current <A>` first
```

## Streaming a test move

```sh
kiseki-device --serial $DEV stream                 # a demo move on motor 0
kiseki-device --serial $DEV move 0 3200 1          # motor 0, 3200 microsteps in 1 s
```

```text
streamed 201 segments, 9 checks, final position 135107988821114880000 (bit-exact)
motor 0: moved 3200.107 microsteps in 1 s (peak 0.2133 usteps/tick), final position 6950.107 (bit-exact)
```

Both enable the motor first. `bit-exact` means the position the device
reported equals the host's own computation exactly. These need a device that
keeps its state after `driver setup`, so on the simulator use `kiseki-sim
--pty`; with the in-process simulator each command starts a fresh,
unconfigured device and `stream` is refused.

**On real hardware these commands move a motor.** They have not been run on
hardware.

## Calling an endpoint by name

```sh
cargo run -p kiseki-proto --features std --bin kiseki-schema-dump   # once: writes schema-out/
kiseki-device call kiseki/clock
kiseki-device call kiseki/motion/pos '{"motor":0}'
```

```text
{"tick":3221459327}
{"Ok":{"enabled":false,"last_completed_seq":null,"motor":0,"moving":false,"position":0,"stream_ticks":0,"tick":3221462107}}
```

`call` needs the schema file that matches the device's schema hash, which
`kiseki-schema-dump` writes for the tree it is built from.

## bench stream

`bench stream` measures the device's motion tick while motors stream. It is
refused unless the device is a **bench image** (firmware feature
`bench-stream`), in which the driver enables are held off so nothing can
move.

```sh
kiseki-device --serial $DEV bench stream --profile a --seconds 30     # a real bench image
kiseki-device --sim-bench bench stream --profile a --seconds 2        # the simulated one
```

| profile | what streams |
|---|---|
| `a` | one motor at a constant 1000 steps/s |
| `b` | every motor of the config's first device, replaying the segments a real print produces (`--config`, `--gcode`; defaults `configs/printers/ender3-skr-mini.kdl` and `configs/printers/test-print.gcode`) |
| `c` | up to four motors at the step-rate limit, reversing every 20 ms |
| `d` | one motor replaying the extruder's segments of the same print |

The report, from the simulated device (where every cost reads 0, because
nothing is measured there):

```text
profile a: motor 0, constant 1000 steps/s
  streaming window: 4 samples, 0 motion ticks; 3 segments sent; device ticks (us), period 500 (50.0 us)
                                    max   typical (running mean) min / median / max
  tick (whole body)           0 (  0.0)   0 / 0 / 0 (0.0 / 0.0 / 0.0)
  fast path                   0 (  0.0)   0 / 0 / 0 (0.0 / 0.0 / 0.0)
    segment-start ticks       0 (  0.0)   0 / 0 / 0 (0.0 / 0.0 / 0.0)
    other moving ticks        0 (  0.0)   0 / 0 / 0 (0.0 / 0.0 / 0.0)
  chore thermal               0 (  0.0)   0 / 0 / 0 (0.0 / 0.0 / 0.0)
  ...
  entry lateness max 0 (0.0 us) after the previous tick body ended, site unmarked
  motion ticks lost (merged) since boot: 0; received frames dropped since boot: 0
  enqueue replies lost (host count): 0
  overrunning ticks while moving (whole profile): 0 (since boot 0), guard tripped: false
  queue low-water (host count): m0 all queued before the start
  fault: none; final positions bit-exact
```

How to read a report from a real board:

| line | meaning | what to look for |
|---|---|---|
| `period` | the motion tick in device ticks (400 on STM32 boards) | every cost is compared with it |
| `tick (whole body)` | cost of the whole interrupt body: maximum, and the typical value as min / median / max over the samples | the maximum should stay well below the period; at or above 7/8 of it repeatedly, the overrun guard trips |
| `fast path` | the part that runs every tick: evaluation and step output | grows with the number of moving motors and the step rate |
| `segment-start ticks` / `other moving ticks` | the fast path split by whether a segment started in that tick | |
| `chore ...` | each housekeeping item's cost | thermal is the largest |
| `entry lateness` | how late the interrupt was entered, and which thread-mode code was running | a masked section somewhere in thread mode |
| `motion ticks lost (merged)` | ticks that were so late they merged into the next | 0 is healthy |
| `enqueue replies lost` | replies the host never received | must be 0 |
| `overrunning ticks while moving` | ticks whose body exceeded the period | a few are counted; three in a row raise `Late` |
| `guard tripped` | whether the overrun guard latched `TickOverrun` | must be `false` |
| `queue low-water` | the least the host saw queued on the device | |
| `fault` and `final positions` | any fault, and the bit-exact position check | `none`, `bit-exact` |

Known result on the SKR Mini E3 V3.0: profiles `a`, `b` and `d` run
bit-exact; profile `c` fails at once with `System/Late` at the
advertised 25 steps per tick (four motors at 25 cost more than the tick
period; the device stops motion with a defined fault). The advertised limit
is unchanged and known too high for several motors stepping together; the
real limit is to be set from hardware test #73's sweep.

`--steps N` runs profile `c` at N steps per tick (at most the device's
limit). Profile `s` sweeps five series, each from `--from` (default 1)
up to the device's limit, `--seconds` per run: steady stepping (exactly N
steps every tick, one direction) on 1, 2, 3 and 4 motors, then profile `c`.
Each run prints a `PASS`/`FAIL` line. Pass means no fault, bit-exact, no
lost tick, the guard not tripped and the typical tick within 7/8 of the
period. Single ticks over the period are counted and shown, not failed:
the firmware tolerates them. A failed count is run once more; a second
failure ends that series once two step counts have run (a slope needs
two). The output ends with a table of every run (typical, longest tick,
ticks over the period) and, per series, the highest clean pass and the
counts that passed only on retry (failed first: intermittent, never
reported as a clean pass). To measure the real limit, build the bench
image with `--set burst-limit=25` (`cargo build-fw`, bench images only; the
image's build hash differs from a normal one, so a printer config will not
bring it up). A bench image built without it is hashed by its options like
any other image: a printer config accepts it only when its options are the
config's.

## Reboot into the bootloader

```sh
kiseki-device --serial $DEV bootloader      # not run while writing this
```

An STM32 board resets into Katapult; an RP2040 board (Eddy USB) reboots into
its ROM's USB bootloader. `cargo build-fw ... --flash` sends this request
itself after its safety checks, so you need it only for flashing by hand.
See [Flashing](03-flashing.md).

## Two-device commands

`home-sim [ms-delay]` runs a triggered stop on two simulated devices (motors
on one, endstop on the other, the stop relayed by the host) and prints the
`TriggeredReport`. `home ...` and `sync-toggle ...` do the equivalent on two
real devices; they have not been run on hardware. Their options are in the
usage text at the top of `crates/kiseki-device/src/main.rs`.
