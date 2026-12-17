# 3b. An example board configuration

This page goes through one board file from top to bottom:
`configs/boards/btt-skr-mini-e3-v3.0.board.kdl`, the file for the
BigTreeTech SKR Mini E3 V3.0. It is a board of middling complexity, with
four soldered stepper drivers, two heaters, three fan outputs, an LED
output, five headers and four jumpers. Read
[Boards and printers](03-printer-configuration.md#boards-and-printers)
first.

You seldom write a board file, but you read one whenever you set up a
printer. It tells you which names your printer config can use, what each
of them is connected to, and which choices the board leaves to you. The
snippets below are taken from the file. The file itself carries a
comment on almost every line, saying which page of the vendor's
schematic the fact comes from; most of those comments are left out here.

The format is described in full in
[`docs/board-definition.md`](../board-definition.md).

## What a board file is

A board file describes what is soldered on the board and how its
connectors are labelled. It says nothing about what a printer connects
to them. Three rules follow from that, and they hold for every board
file.

**Names are the labels on the board.** A node is called what the
silkscreen beside its connector says: `X`, `HE0`, `FAN0`, `EXP1`. You
can find the thing a config names by looking at the board.

**Pins are given here.** A board file gives the chip's pin for every
signal, as `"PB13"` or `"PA8"`. A printer config uses the names, and
seldom needs a pin.

**Nothing is guessed.** A fact that was not confirmed from the vendor's
documents is marked with a comment that begins `UNVERIFIED:`. When you
bring up a board for the first time, those are the lines to check
against your own board.

The file's name is the board's *id*. This file is
`btt-skr-mini-e3-v3.0.board.kdl`, so a printer config names the board as
`board="btt-skr-mini-e3-v3.0"`.

## The board and its chip

```kdl
format-version 1

board {
    name "BigTreeTech SKR Mini E3 V3.0"
    vendor "BigTreeTech"
    revision "3.0"
}

mcu "STM32G0B1RE" {
    hse-hz 8_000_000
    bootloader "katapult" offset=0x2000
    flash-kib 512
    swd swdio="PA13" swclk="PA14"
}
```

`board` gives the name that the programs print. A new revision of a
board whose wiring differs gets a board file of its own.

`mcu` names the chip. Its children are the facts about the chip that
depend on this board:

* `hse-hz` is the frequency of the crystal on the board, here 8 MHz. A
  board without one leaves the line out, and the chip runs from its
  internal oscillator.
* `bootloader` says which bootloader the firmware expects to find, and
  `offset` how much flash it occupies. The firmware image is built to
  start after it. This file assumes Katapult in the first 8 KiB.
* `flash-kib` is the size of the chip's flash, bootloader included.
* `swd` names the pins of the debug connector.

A printer config can replace `bootloader` and `flash-kib` for one
device, when your board has another bootloader or a chip with less
flash. Everything else about the chip is fixed.

## Links to the host

```kdl
link "usb" {
    usb dp="PA12" dm="PA11"
}
link "tft-uart" {
    uart "USART2" tx="PA2" rx="PA3"
    connector "TFT"
}
```

A `link` is one way the board can talk to the host. This board has two:
its USB socket, and a serial port on the header labelled `TFT`. A
board's firmware is built for one link. The printer config chooses it
with the device's own `link` node, and the first link in the board file
is the one used when a build names none.

A toolhead board would list a CAN link here, with `can "FDCAN1" rx=
tx=`.

## Buses on the board

```kdl
uart-bus "TMC-UART-BUS" peripheral="USART4" tx="PC10" rx="PC11" {
    mode "single-wire-resistor"
}

spi-bus "SPI1-BUS" peripheral="SPI1" sck="PA5" miso="PA6" mosi="PA7"

i2c-bus "I2C1-BUS" peripheral="I2C1" scl="PB6" sda="PB7"
```

These are the buses that the board's own wiring dedicates to something.
The four stepper drivers share one serial line, `TMC-UART-BUS`, over
which the firmware sets their current. `SPI1-BUS` goes to the SD card
socket and to the `SPI1` header. `I2C1-BUS` carries a small memory chip.

Each bus line names the chip's peripheral that runs it (`peripheral=`,
from the chip's datasheet) and its pins. A setting, such as the serial
line's `mode`, goes inside the braces.

Every bus name ends in `-BUS`. All the named nodes of a board file share
one set of names, so that a name alone says which thing is meant, and
the suffix keeps a bus apart from the header beside it, which is
labelled `SPI1` on the board.

## Stepper drivers

```kdl
stepper "X" connector="XM" {
    step "PB13"
    dir "PB12"
    enable "PB14" active-low=#true
    driver "tmc2209" {
        uart-bus "TMC-UART-BUS" address=0
        sense-ohm 0.11
        diag "PC0" jumper="X-DIAG"
    }
}
```

There is one `stepper` node for each driver on the board. This one is
called `X`, and its motor connector is labelled `XM`. A printer config
puts a motor on it with `motor="main:X"`.

`step`, `dir` and `enable` are the three pins that every stepper driver
has. `active-low=#true` says that the driver is enabled when the pin is
low.

The `driver` block says that the driver is a TMC2209 soldered to the
board. It answers on the bus `TMC-UART-BUS` at address 0. Its sense resistors are
0.11 Ω, which fixes the largest current the driver can be set to. Its
stall output, `diag`, reaches the chip's pin PC0 only when the jumper
`X-DIAG` is fitted.

Because the driver is soldered on, the board file knows everything about
it, and a printer config sets only the motor's current. The file has
three more nodes of the same shape, `Y`, `Z` and `E`. The Z driver feeds
two motor connectors wired in parallel, which the file records with
`also-connector "ZBM"`.

A board with driver sockets, such as the BTT Octopus, writes `driver
"socket"` instead and leaves out the chip and the sense resistor. The
printer config then says which module is plugged in; see
[Driver modules in sockets](03f-motion.md#driver-modules-in-sockets).

## Heater and fan outputs

```kdl
heater "HB" pin="PC9" active-low=#false connector="HB"
heater "HE0" pin="PC8" active-low=#false connector="E0"

pwm-output "FAN0" pin="PC6" active-low=#false pwm="TIM3_CH1"
pwm-output "FAN1" pin="PC7" active-low=#false pwm="TIM3_CH2"
pwm-output "FAN2" pin="PB15" active-low=#false pwm="TIM15_CH2"
```

A `heater` is a power output meant for a heating element, and a
`pwm-output` one meant for a fan or a light. Both switch the supply
voltage through a transistor. `active-low` states the polarity, and the
file must always write it: a heater output with the wrong polarity would
be on whenever the firmware meant it to be off.

`pwm=` names a timer channel of the chip that can drive the output. An
output that has one runs on hardware PWM. An output without one runs on
software PWM at 100 Hz. Heaters always use software PWM.

The board file does not say that `FAN0` cools the part or that `FAN1`
cools the hotend. That is the printer's business, and its config assigns
each output with a `fan` node.

## Thermistor inputs

```kdl
thermistor "TH0" pin="PA0" pullup-ohm=4700
thermistor "THB" pin="PC4" pullup-ohm=4700
```

A `thermistor` is an analogue input with a pull-up resistor. The
resistor's value is a fact about the board, and Kiseki needs it to turn
a reading into a temperature. The type of thermistor is not here: it
depends on what you plugged in, and the printer config's `heater` gives
it with `sensor-type`.

## Digital inputs

```kdl
input "X-STOP" pin="PC0" external-pull="up" filter="rc"
input "Y-STOP" pin="PC1" external-pull="up" filter="rc"
input "Z-STOP" pin="PC2" external-pull="up" filter="rc"
input "E0-STOP" pin="PC15" external-pull="up" filter="rc"

input "PWR-DET" pin="PC12" external-pull="none" pull="up"
```

An `input` is a pin that reads a switch. `external-pull` records the
resistor fitted on the board. The endstop inputs have a pull-up, so an
open connector reads high. `pull=` is different: it asks the chip to
turn on its own weak pull resistor, as the default for an input that has
none on the board. A printer config can change the chip's pull for an
endstop it uses, but not the resistor on the board.

The file does not say that `X-STOP` is the X endstop. A printer config
may use any of these inputs for any axis.

## Other outputs

```kdl
output "PS-ON" pin="PC13"
led "STATUS" pin="PD8"
neopixel "Neopixel1" pin="PA8" timer="TIM1_CH1"
```

`led` is the board's status LED, which the firmware blinks by itself.
`neopixel` is the data output for a chain of addressable LEDs. Its
`timer=` names the timer that makes the signal, and a printer config can
use the output only when the board file gives one.

## Devices soldered to the board

```kdl
eeprom "EEPROM" kind="at24c32" i2c-bus="I2C1-BUS" address=0x50
sd-card "SD" spi-bus="SPI1-BUS" cs="PA4" detect="SD-DET"
```

These nodes record what else sits on the board's buses. Kiseki uses
neither the memory chip nor the SD card, but the file lists them so that
the pins they occupy are known to be taken.

Other boards have devices here that a printer does use. The EBB36
toolhead board lists its accelerometer, and the BTT Eddy USB its
eddy-current sensor. A printer config takes such a device with `from=`,
as in `eddy-probe "probe" from="eddy:LDC"`.

## Headers

```kdl
header "EXP1" {
    pin 1 power="5V"
    pin 2 gnd=#true
    pin 3 "PD6" label="LCD-EN"
    pin 4 "PB8" label="A3"
    pin 5 "PB9" label="A1"
    pin 6 "PA10" label="RX1"
    pin 7 reset=#true
    pin 8 "PA9" label="TX1"
    pin 9 "PA15" label="BTN-ENC"
    pin 10 "PB5" label="BEEPER"
}
```

A `header` is a connector of plain pins with no fixed purpose. Each
`pin` line gives the pin's number on the connector and what it carries:
a pin of the chip, a supply voltage, ground or the reset line. The
label is the vendor's name for the signal, and is there for you to read.

A printer config names a signal pin as `<device>:<header>.<number>`. On
this board `main:EXP1.4` is PB8. Header pins are how a printer uses
whatever the board has no connector for. The test config
`ender3-skr-mini-test-fixture.kdl` wires an eddy probe's I2C bus to
`EXP1.4` and `EXP1.5`.

The file has four more headers: `TFT`, `Z-PROBE`, `SPI1` and `IO`.

## Jumpers

```kdl
jumper "X-DIAG" connects="X.diag" to="X-STOP"
jumper "Y-DIAG" connects="Y.diag" to="Y-STOP"
jumper "Z-DIAG" connects="Z.diag" to="Z-STOP"
jumper "E0-DIAG" connects="E.diag" to="E0-STOP"
```

A `jumper` records a choice the board leaves to you. On this board each
jumper connects a driver's stall output to the endstop input of the same
axis, so that the two share one pin of the chip. The board file can only
say that the jumper exists. Whether it is fitted is a fact about your
board, and the printer config states it:

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    jumper "X-DIAG" off
}
```

Kiseki uses the stated position to catch mistakes. With `X-DIAG` on, an
endstop switch on `X-STOP` would share its pin with the driver, and the
config is refused.

## Checking a board file

`ks-device board check` loads a board file and prints what it describes:

```sh
ks-device board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl
```

```text
btt-skr-mini-e3-v3.0: BigTreeTech SKR Mini E3 V3.0 (BigTreeTech 3.0)
  hash      5177c7892f5dcbef
  mcu       STM32G0B1RE, 512 KiB flash, app at +0x2000, HSE 8000000 Hz
  links     usb, tft-uart (default usb)
  buses     TMC-UART-BUS, SPI1-BUS, I2C1-BUS
  stepper       X
  stepper       Y
  stepper       Z
  stepper       E
  heater        HB PC9
  heater        HE0 PC8
  pwm-output    FAN0 PC6
  ...
  header        EXP1
  ...
  jumpers   4, shared 0
  link usb: device base build hash (board and link) 015c0944b61c767d, inputs 23: 0:X-STOP ext-up, 1:Y-STOP ext-up, 2:Z-STOP ext-up, 3:E0-STOP ext-up, 4:PWR-DET pull-up, 5:SD-DET ext-up, 6:EXP1.3, 7:EXP1.4, ...
```

The list is everything the file names. A printer config uses the
drivers, outputs, inputs, headers and jumpers in it; the
[overview](03a-configuration-overview.md#the-board-file-at-a-glance)
says which. The last lines give, for each link, the pins that can serve as an
endstop input: the named inputs first, then every free signal pin of the
headers. A pin that the chosen link occupies is missing from that link's
list.

The *board hash* on the second line is computed from everything the file
describes. It goes into the firmware built for the board, and the host
compares it when it connects, so a board never runs with firmware built
from a different description of it. Comments and layout do not change
the hash.

## A board that differs from the file

When your board is not quite the one a file describes, because it is a
later revision or because you have modified it, write a small board file
that is *based on* the original and gives only the differences:

```kdl
format-version 1
based-on "btt-skr-mini-e3-v3.0"

board { name "SKR Mini E3 V3.0, 2.2 kΩ hotend pull-up"; }
thermistor "TH0" pullup-ohm=2200
```

A node with the type and name of one in the original merges into it, a
node with a new name is added, and `remove <type> "name"` takes one out.
These are the rules a printer config's `include` follows; see
[Sharing settings between configs](03d-your-own-printers-file.md#sharing-settings-between-configs).
Save the file under a name of its own, as `<id>.board.kdl`, in
`boards/` beside your printer config (or anywhere boards are looked for),
and name that id in your printer config. The original is found where
boards are looked for, the shipped boards included; a board of the
original's id earlier in that search, or beside your file, would be used
in its place (with a warning).
`ks-device board check --effective FILE` prints the board that the two
files add up to.

## The board files that come with Kiseki

Board files are in `configs/boards/`. Kiseki has firmware for these
boards:

| board id | board |
|---|---|
| `btt-skr-mini-e3-v3.0` | BTT SKR Mini E3 V3.0 |
| `btt-ebb36-v1.2` | BTT EBB36 V1.2 toolhead board |
| `btt-octopus-v1.1-h723` | BTT Octopus V1.1 with the STM32H723 |
| `btt-manta-m8p-v2.0` | BTT Manta M8P V2.0 |
| `btt-eddy-usb` | BTT Eddy USB probe |
| `sovol-zero-main` | the Sovol Zero's main board |
| `sovol-zero-toolhead` | the Sovol Zero's toolhead board |

Board files also exist for the Octopus V1.1 with an F407, F429 or F446,
and for the two boards of the Sovol SV06 ACE, but Kiseki has no firmware
for those boards yet. [Hardware status](14-hardware-status.md) says which
boards have run a printer.

[Where board files are found](03d-your-own-printers-file.md#where-board-files-are-found)
gives the directories that the programs search.
