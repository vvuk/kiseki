# 3e. Devices and links

This page describes the nodes that tell Kiseki which controller boards a
printer has and how the host reaches them: `device` with its `link`, its
jumpers and its other settings, the bus nodes `i2c-bus` and `spi-bus`,
and `machine`. Read
[Boards and printers](03-printer-configuration.md#boards-and-printers)
first.

## The `device` node

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="replace-with-your-id"
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}
```

A `device` node declares one controller board. Its argument is the
device's name, which you choose: `main`, `tool`, `eddy`. `board=` names
the board file by its id. From here on the file refers to the board's
connectors as `main:<name>`.

A printer has one `device` node for each board that runs Kiseki
firmware. A device must have a `link`. Everything else in the block is
optional.

## Links

`link` says how the host reaches the device:

| link | meaning |
|---|---|
| `link "usb" id="<device id>"` | USB, found by its device id |
| `link "usb" path="/dev/serial/by-id/..."` | a serial port, by its path |
| `link "can" interface="can0" id="<device id>"` | CAN, through a Linux SocketCAN interface, found by its device id |
| `link "uart" path="/dev/ttyS1" baud=250000` | a serial line from the host's own UART to the board (a printer with a Linux host on board, such as the Sovol SV06 ACE) |
| `link "process"` | the printer's own computer, for a sensor wired to it (below) |
| `link "usb" sim=#true` | a simulated device |

The board file lists the links a board has, and the firmware for a
device is built for the one its `link` names. A board on CAN needs a CAN
interface on the host. That is a USB CAN adapter, or a mainboard that
carries the bus; see
[A mainboard as the CAN adapter](03j-can-adapter.md). A CAN link also
takes `bitrate=`, which must be the rate the interface is set to.

A board with an RP2040, such as the Mellow Fly SHT36 V3, has no CAN
hardware in its chip: Kiseki's firmware does that work. It uses the part of
the chip that would drive addressable LEDs, so a `neopixel` on such a
board stays dark while the board is on CAN. The configuration check warns
about it. When the board is the only device on the bus, the adapter
repeats a frame now and then while both send. `ip -details -statistics
link show can0` then counts a few bus errors, and nothing is wrong. A
count that keeps rising while the printer is idle is a wiring fault: check
the termination and the two bus wires. This has not yet been tested on a
printer.

A UART link needs `path=`: a UART cannot be searched for. `baud=` is its
rate, 57600 to 12000000, default 250000. The firmware is built with that
rate, so after changing `baud=` build and flash the board again; a board
that runs another rate does not answer, and the error says so. The
first flash after a change meets the old image: enter Katapult at the
old rate with `ks-device --serial /dev/ttyS1 --baud 250000 bootloader`,
then run `ks-fw flash --device main --port /dev/ttyS1 --yes`
([Katapult over a UART](05-flashing.md)). The host
checks the rate its serial port reports and refuses one more than 2 %
off. Rates the board's clock divides exactly are best (250000, 500000,
1000000, 1500000 on the SV06 ACE); the firmware build refuses a rate it
misses by more than 1 %.

A UART tells the board nothing when the host stops or starts. So each
time `ks-printer` starts on a UART board, and at each config reload, it
first waits without a word to the board for the board's host-loss
timeout plus 2 s (7 s by default) before bringing it up. A board whose
previous host died, crashed or was restarted has then stopped and
released its motors and turned its heaters off, and the new session
starts from that state. With `host-loss-timeout "off"` the board never
ends the old session itself, and this wait does not help.

### A sensor on the printer's own computer

On some printers a sensor is wired to the computer that runs Kiseki, not to
a board: the accelerometer under the Sovol SV06 ACE's bed is on the SPI pins
of its built-in Linux computer. That computer is then a device too:

```kdl
device "host" board="sovol-sv06-ace-host" {
    link "process"
}
```

There is nothing to build or flash. `ks-printer` starts the device as a
second process each time it brings the printer up, and ends it with the
session. It needs two things of the computer:

* the SPI bus turned on with its `spidev` driver, so that the sensor's file
  exists: `/dev/spidev1.0` on the SV06 ACE. On most computers this is a
  setting of the boot configuration (a device-tree overlay);
* read and write access to that file for the user that runs `ks-printer`.
  Look with `ls -l /dev/spidev*`. If a group such as `spi` owns the file,
  `sudo usermod -aG spi $USER` and a new login give it; otherwise write a
  udev rule.

Without them the printer does not come up, and the error names the file and
what is wrong. If the sensor is not needed, remove the device, its
`spi-bus`, its `accelerometer` and the `resonance-test` from your file.
Like any other device, one that stops answering stops the printer: half a
second of silence is enough. The process therefore asks for the same
real-time priority as `ks-printer`'s own link threads.

## Device ids

The *device id* is a name you choose for the board. It is built into the
board's firmware ([Building firmware](04-building-firmware.md)), and the
host finds the board by it. `ks-device devices` lists the ids of the
boards connected to the computer.

When you change an id, add `previous-id="<old id>"` to the link. A board
that still runs the old firmware is then reported as needing new
firmware, not as missing.

Several identical boards, such as the toolheads of a toolchanger, can
share one firmware image; see
[Identical boards with one image](05-flashing.md#identical-boards-with-one-image-toolchangers).

## Jumpers

`jumper` states the position of a jumper on the board, `on` or `off`.
On the SKR Mini E3 a jumper can connect each endstop input to the
stepper driver's stall output, which sensorless homing uses. With
switches as endstops the jumpers must be off, and the config says so.
The board file lists the jumpers a board has; see
[Jumpers](03b-example-board.md#jumpers) in the board example.

## Other device settings

| setting | meaning |
|---|---|
| `host-loss-timeout` | Seconds without word from the host before the device stops and releases its motors: 1 to 86400, or `"off"`. The default is 5. See [Safety and limits](02-safety-and-limits.md). |
| `max-clock-uncertainty-us` | Moves and homing wait, and are then refused, while the host's estimate of this board's clock is less certain than this many microseconds: 50 to 5000, default 350. Raise it for a board on a noisy link. |
| `heat-without-watchdog #true` | Allows heating with a firmware image built without the watchdog. |
| `firmware { }` | Options of the board's firmware image; see [Firmware options](04-building-firmware.md#firmware-options). |
| `bridge "can" interface="can0"` | The board carries a CAN bus to the host; see [A mainboard as the CAN adapter](03j-can-adapter.md). |
| `bootloader`, `flash-kib` | Replace the board file's bootloader and flash size, for a board whose bootloader differs from the usual one. |
| `merge-tolerance` | How far the host may simplify a board's motion; see [`docs/config.md`](../config.md). |

## Several devices

A printer with more than one board has a `device` node for each, and
the rest of the config says which board a thing is on by the first half
of its reference. In `configs/printers/trident-manta-ebb36.kdl` the
mainboard is on USB and the toolhead board on CAN. Shortened:

```kdl
device "main" board="btt-manta-m8p-v2.0" {
    link "usb" id="trident-manta"
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="trident-ebb36-7572" id-suffix="chip"
}

stepper "extruder" motor="tool:E" { ... }
heater "hotend" output="tool:HE0" sensor="tool:TH0" { ... }
heater "bed" output="main:HE0" sensor="main:TB" { ... }
```

`id-suffix="chip"` marks an id that identical boards share, each adding
a suffix of its own; see [Device ids](#device-ids).

Motors on different boards move together: the host plans every move and
sends each board its part. A few things must be on one board. A heater's
output and its thermistor are on the same device, and so are the motors
of a [motor group](03f-motion.md#several-motors-on-one-role).

Each device needs firmware of its own, built with `--device <name>`
([Building firmware](04-building-firmware.md)).

## Buses

A device's firmware opens an I2C or SPI bus only when the config
declares it. Two nodes do that.

`i2c-bus` declares an I2C bus, which an
[eddy probe](03h-probes-and-bed-levelling.md#the-eddy-probe) needs. It
names the bus by its two pins, or takes a bus that the board file
describes:

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {
    speed-khz 400
}

i2c-bus "ldc-i2c" from="eddy:LDC-I2C-BUS"
```

The firmware is built for the bus you declare, and the board refuses any
other. The bus speed, 400 kHz by default or 100 kHz for a sensor board
without pull-up resistors, and `internal-pull-ups`, which turns on the
chip's weak pull-ups, are set at run time and need no new firmware.

`spi-bus` declares an SPI bus, for TMC5160 stepper drivers or for an
[accelerometer](03i-other-settings.md#accelerometer-and-resonance-test):

```kdl
spi-bus "accel" from="tool:SPI2-BUS"
```

A device has at most one `i2c-bus` and one `spi-bus`. The node that
uses a bus names it with `bus=`.

## Machine settings

```kdl
machine {
    faulted-release-timeout 600
    password "kiseki"
}
```

`machine` holds the settings of the printer as a whole. The node is
optional, and so is each of its children.

| setting | meaning |
|---|---|
| `faulted-release-timeout` | Seconds a faulted machine keeps its motor drivers enabled before the host releases them: 1 to 86400, or `"off"` to keep them enabled until you act. The default is 600. See [Faults](02-safety-and-limits.md#faults). |
| `idle-timeout` | Seconds without activity after which an idle machine releases its motors and switches its heaters and free fans off: 1 or more, or `"off"` (the default). See [Releasing an idle printer](#releasing-an-idle-printer). |
| `password` | The password of the daemon's network port. The default is `"kiseki"`. `#false` turns the password off, so that only API tokens are accepted. See [Access](06-running-kiseki.md#access). |
| `realtime-priority` | `#false` stops the host asking the operating system for real-time priority for the threads that pass a probe's trigger between boards. The default is `#true`. |

### Releasing an idle printer

```kdl
machine { idle-timeout 1800; }
```

`idle-timeout` makes a printer that nobody uses switch itself off: once
nothing has acted on it for this many seconds, Kiseki releases the
motors and turns every heater and every free fan off, as `M84` and the
end of a print do. A *free fan* is one you set yourself, without a
`heater`, `with-motors` or `cool` rule. The axes lose their homing, and
the printer is `idle` with its motors released, not faulted: `ks
enable` energises them again before the next homing. An open eddy calibration
session is closed. The default is `"off"`: an idle printer keeps its
motors and heaters as you left them. The example,
`configs/printers/ender3-skr-mini-eddy.kdl`, has the line commented
out, because that printer's Z drops when its motors are released.

The clock starts when the last command has finished and nothing moves
any more. A running or paused print never counts as idle. A temperature
wait (`M109`, `M190`, `TEMPERATURE_WAIT`), a homing or a dwell counts as
a command until it ends. A heater that has reached its target with
nothing else running is idle. Reading the state, `M105`, `M114`,
`GET_GCODE_OFFSET` and lines that do nothing (such as `G21`) leave the
clock running; every other G-code line and every change from a client (a
heater target, a fan, a jog) starts it again. The countdown only runs
while something is on that the release would switch off. A command sent
in the same instant as the release runs after it, on the released
printer. Firmware retraction starts over after a release, as after
`M84`. The time left is in the state
document (`machine.idle_release_in_s`), and the release is logged as one
event.
