# Board definition files

Board file format 1 is implemented by `crates/kiseki-board`.
`ks-device board check <file>` loads a file and prints a summary or
the errors; with `--effective` it prints the file with its `based-on`
chain merged, each line with the file and line that wrote it (saved as
`<id>.board.kdl` it loads to the same board).

Examples, in `configs/boards/`: `btt-skr-mini-e3-v3.0.board.kdl`,
`btt-ebb36-v1.2.board.kdl`, `btt-eddy-usb.board.kdl` (RP2040, with an
on-board eddy probe), `btt-skr-pico-v1.0.board.kdl` (RP2040 main board) and `btt-octopus-v1.1.board.kdl` (an abstract base
with driver sockets) with its MCU variants
`btt-octopus-v1.1-{f446,f429,f407,h723}`; `btt-manta-m8p-v2.0` and
`sovol-zero-main` (STM32H750; no schematic published, sourced from the
vendor's pin definition and the stock configuration).

## Scope

One standalone KDL v2 file per board (or per revision when the wiring
differs) that **describes the board, not the printer**: what is soldered on
and how the connectors are labelled. Two consumers: the host (the named
resources the printer config refers to) and the firmware build (chip,
clocks, link, buses, flash layout, pin table). Declarative only: the one
layering mechanism is `based-on` ("Basing one board on another"); no
conditionals or expressions.

## Conventions

* **Names are silkscreen labels** (`"XM"`, `"HE0"`, `"EXP1"`). Where the schematic
  net name differs, the silkscreen wins and a comment records the net.
* **MCU pins** are strings in the vendor's notation (`"PA8"`; for STM32 `P<A-K><0-15>`,
  for the RP2040 `GPIO0` to `GPIO29` and `USB_DP`/`USB_DM`). The loader refuses a
  name of the other family; whether the package has the pin is not checked until
  the chip database exists). There is no inversion
  or pull-up syntax inside the string; those are properties.
* **Units are in property names**: `pullup-ohm=4700`, `sense-ohm=0.11`, `hse-hz`.
* **Default level is active-high.** `active-low=#true` marks the exceptions.
* **Every fact that is not confirmed from a vendor source** gets a
  `// UNVERIFIED:` comment. The header comment cites the source URLs.
* Resource names share one namespace per board. A header pin also has the name
  `"<header>.<n>"` (for example `"EXP1.3"`).

## Schema

R = required, O = optional. Every top-level node is optional unless marked R.

| node | args / props | children | notes |
|---|---|---|---|
| `format-version` R | `1` | | |
| `board` R | none (the board id is the file stem) | `name` R, `vendor` R, `revision` R, `constrained` O (see below), `simulated` O (`#true`: simulator-only board; the firmware build and real host links refuse it; not in the hash when absent) | |
| `mcu` R | chip name as in the chip database (`"STM32G0B1RE"`) | `hse-hz` O (absent means internal oscillator), `bootloader` R `"none"`\|`"<kind>" offset=` (`"katapult"` also `baud=` O, see below), `flash-kib` R (total flash, bootloader included), `swd swdio= swclk=` O, `tick-in-ram #true\|#false` O (a firmware build option) | `"linux"` without children is the Linux host itself ("A sensor on the Linux host" below); RAM size and pin capabilities come from the chip database; `flash-kib` and `bootloader` can be overridden per device instance |
| `link` | `"usb"`\|`"can"`\|`"uart"`\|any name | exactly one of `usb dp= dm=`, `can "<periph>" rx= tx=` (an STM32's controller; on an RP2040 always `"PIO1"`, with any two of `GPIO0` to `GPIO29`), `uart "<periph>" tx= rx=` (`tx=`/`rx=` each optional, at least one), `process` (`mcu "linux"` only); `connector "<label>"` O, `termination jumper=` O | at least one; the first listed is the default |
| `uart-bus`/`spi-bus`/`i2c-bus` | name (`<X>-BUS` by convention, "One namespace per board" below), `peripheral=` R (the chip's peripheral instance; on an `spi-bus` `"none"` means plain pins the firmware bit-bangs, for SPI drivers or an accelerometer), the pins: `uart-bus` `tx= rx=` (each O, at least one), `spi-bus` `sck= miso= mosi=` R, `i2c-bus` `scl= sda=` R | `uart-bus` only: `mode` O (`"single-wire"`\|`"single-wire-resistor"`), `idle` O (`"pull-up"`\|`"driven"`, `driven` with `mode "single-wire"` only); `i2c-bus` only: `speed-khz` O, `internal-pull-ups` O; an `spi-bus` takes none | only buses that the board wiring dedicates to something; "Buses" and "I2C bus settings" below |
| `stepper` | name, `connector=` R | `step` R, `dir` R, `enable` R (each `"<pin>"`, `active-low=` O), `also-connector` O (repeatable), `driver` O | |
| `driver` (in `stepper`) | `"tmc2209"`\|`"tmc5160"`\|`"socket"` | `uart-bus "<bus>" address=` O, `spi-bus "<bus>" cs=` O (`tmc5160`: required, with its chip select; `socket`: without `cs=`, the socket's SPI bus, its `comm-pin` being an SPI module's chip select), `comm-pin "<pin>"` O (dedicated single-wire UART line; not with `uart-bus`; `address=` required on a `tmc2209`, refused on a `socket`; `idle="pull-up"`\|`"driven"` O, `driven` on a `tmc2209` only), `sense-ohm` O, `diag "<pin>" jumper=` O | `"socket"` = a module slot: no `sense-ohm` and no `uart-bus` (module facts; the printer config names the module, see below); a soldered `tmc2209` on its own line is `comm-pin "<pin>" address=<0..3>` (see "Socketed drivers"); more kinds are added as boards need them |
| `heater`, `pwm-output` | name, `pin=`, `connector=` O, `active-low=` R (polarity from the schematic, no default); `pwm-output` only: `pwm="TIMx_CHy"` (RP2040: `pwm="PWM<s>_<A\|B>"`) O, `pwm-hz=` O | | PWM-capable switched power output; a `pwm-output` is generic (a fan or a light is a printer-config role placed on one; the old keyword `fan` is an error); "Hardware PWM" below |
| `thermistor` | name, `pin=`, `pullup-ohm=` (integer ohms), `series-ohm=` O | `jumper "<name>" pullup-ohm=` O (repeatable; declares that jumper) | the sensor type belongs to the printer config; "Thermistors" below |
| `input` | name, `pin=`, `external-pull=` R (`none`\|`up`\|`down`: resistor fitted on the board), `pull=` O (default MCU pull, `none`\|`up`\|`down`, default `none`), `filter=` O (`"rc"`), `connector=` O | | endstops, detect lines |
| `output`, `led` | name, `pin=`, `active-low=` O; `led` only: `normal=` O (`"blink"` default, or `"steady"`) | | `normal="steady"`: the status LED is a light (Sovol Zero chamber light) and stays on in normal operation; see the `led` paragraph below. In the board hash |
| `neopixel` | name, `pin=`, `timer=` O (`"TIMx_CHy"` or `"TIMx_CHyN"`; none on an RP2040) | | addressable LED data line; "Neopixel timer" below |
| `eeprom`, `sd-card`, `accelerometer`, `rtd` | name, `kind=` (optional for `sd-card` only), exactly one of `spi-bus= cs=` or `i2c-bus= address=`, `connector=` O; `sd-card`: `detect=` O (name of an `input`) | `rtd`: `reference-ohm` O | on-board devices; an `accelerometer kind="adxl345"` or `kind="lis2dw12"` on a `spi-bus` is what the STM32G0 and STM32F103 firmware reads (the kind picks the driver) (`accelerometer` with its bus in `spi-bus`, `fw/README.md`; its bus's pins must be an SPI peripheral's of the chip, or the bus bit-banged; `cs=` is driven as a GPIO) |
| `header` | name | `label` O; `pin <n> "<mcu pin>" label= external-pull= pull=` (all O; pulls as on `input`, default `none`) or `pin <n> power=`\|`gnd=#true`\|`reset=#true` | generic connectors |
| `jumper` | name, `connects=`, `to=` (references) | | a user-selectable shared path; the position is set in the printer config |
| `shared` | name, `connects=`, `to=` (references) | | a fixed shared path (no jumper), e.g. a status LED on SWDIO |
| `eddy-probe` | name, `bus=` R (a board `i2c-bus`) | `chip`, `reference-clock` (each once) | an eddy-current probe fitted to the board, at most one; "On-board eddy probe" below |
| `remove` | `<type> [<name>]` | | at any depth; removes a node of the result so far ("Basing one board on another") |

Names may not be empty or contain `.`, `:`, `@`, `"` or a control
character (the same rule as a printer config's names).

Unknown nodes and properties are errors, not warnings, so that typos are
caught. A newer `format-version` is how the vocabulary grows.

```kdl
stepper "X" connector="XM" {
    step "PB13"; dir "PB12"; enable "PB14" active-low=#true
    driver "tmc2209" {
        uart-bus "TMC-UART-BUS" address=0
        sense-ohm 0.11
        diag "PC0" jumper="X-DIAG"
    }
}
heater "HE0" pin="PC8" connector="E0" active-low=#false
thermistor "TH0" pin="PA0" pullup-ohm=4700
```

### Notes on nodes

**Jumpers.** The jumper named by `diag jumper=` must be a top-level
`jumper` node. A `termination jumper=` and a thermistor's `jumper` child
*declare* their jumper; there is no top-level node for those.

**Buses.** A bus is one line: its name, the chip peripheral and the pins.
Settings are children:

```kdl
uart-bus "TMC-UART-BUS" peripheral="USART4" tx="PC10" rx="PC11" {
    mode "single-wire-resistor"
}
spi-bus "SPI1-BUS" peripheral="SPI1" sck="PA5" miso="PA6" mosi="PA7"
spi-bus "DRV-SPI-BUS" peripheral="none" sck="PB4" miso="PB5" mosi="PB6"   // bit-banged
i2c-bus "I2C1-BUS" peripheral="I2C1" scl="PB6" sda="PB7"
```

`peripheral=` is required on every bus. `peripheral="none"` is a bus
bit-banged on its pins; only an `spi-bus` has that mode, so a `uart-bus` or
`i2c-bus` refuses it. An empty `peripheral=""` is refused.

The earlier form, with the peripheral and pins in an inner node
(`spi-bus "SPI1-BUS" { spi "SPI1" sck= ... }`, `gpio sck= ...`), is refused
with the line it becomes:

```text
error: `spi` inside `spi-bus` is no longer read: the peripheral and pins go on the bus line
  help: write `spi-bus "SPI1-BUS" peripheral="SPI1" sck="PA5" miso="PA6" mosi="PA7"`
```

**I2C bus settings**. `speed-khz` (100 or 400;
unset: 400) and `internal-pull-ups` (`#true`/`#false`; unset: `#false`)
give the bus's clock and the MCU's pull-ups as the board needs them. The
device applies them at run time when a probe on the bus is configured. A
printer config overrides them child by child (`i2c-bus "<n>"
from="<device>:<bus>" { speed-khz 100 }`, [config.md](config.md) "I2C
buses"). They are not in the board hash: no image holds them.

**Hardware PWM.** `pwm=` names the timer channel (the datasheet's
alternate-function name; no complementary `CHyN`) that drives a
`pwm-output` by hardware PWM; without it the output is on the device's
software PWM. `pwm-hz`
is 10..=50 000, default 100, and only allowed with `pwm=`.

* The pin is checked against the chip's timer table
  (`crates/kiseki-board/src/timers.rs`, from the datasheet; a pin not
  listed is an error naming the file). One `pwm-output` per channel, one frequency
  per timer.
* On an RP2040 `pwm=` names the pin's PWM slice channel,
  `"PWM<slice>_<A|B>"`: checked by the datasheet's formula (GPIO n is
  slice (n / 2) mod 8, channel A for an even n; RP2040 datasheet
  2.19.2, Table 280); a timer channel is refused there, and a slice
  channel on an STM32. One frequency per slice.
* A heater takes neither property: heaters stay on software PWM.
* The firmware build also refuses timers it uses itself (G0: TIM2,
  TIM4, TIM16; H7: TIM2, TIM3, and TIM5 and TIM8 with `step-output
  "precise-dma"`) and timers it does not drive for PWM (it drives TIM1,
  TIM3, TIM4, TIM8, TIM15, TIM16, TIM17): [thermal.md](thermal.md) "PWM
  outputs: hardware timer or software". The board check warns about such
  a channel (`timers::pwm_refusal`, the table the build reads); a warning,
  not an error, since the channel is the chip's and `hardware-pwm "off"`
  builds it on software PWM.
* An absent `pwm=` is left out of the hash.

**Thermistors.** `series-ohm=` is a resistance in the sensor leg inside
the divider; a resistor between the divider node and the ADC pin carries
no DC current and is not one. Firmware ADC channel i is the i-th
`thermistor`, heater i the i-th `heater` and PWM output i the i-th
`pwm-output`
(`Board::thermal_index`).

**Neopixel timer.** `timer=` names the timer output (the datasheet's
alternate-function name; the complementary `CHyN` is allowed here) that
makes the waveform, checked against the chip's timer table like a `pwm-output`'s
`pwm=`. Without it the firmware only holds the pin low and a printer
config cannot use it.

* The firmware build refuses timers it cannot use or uses itself (G0: only
  TIM1, TIM16 and TIM17 have the update DMA request the driver needs, and
  TIM16 is reserved) and a hardware-PWM output's timer: `fw/README.md`
  "Addressable LEDs". The board check warns about a timer the driver
  cannot use (`timers::led_refusal`), and on a family without the driver.
* SKR Mini E3 V3.0 `Neopixel1` PA8 = TIM1_CH1; EBB36 `RGB` PD3 =
  TIM1_CH2N.
* An RP2040 drives the line from a PIO state machine on any GPIO: a
  `neopixel` there has no `timer=` (one is refused) and a printer config
  can use it.
* An absent `timer=` is left out of the hash.

**On-board eddy probe**. The node holds board facts only: its
children are `chip` and `reference-clock`, in the printer config's grammar
([config.md](config.md) "Eddy-current probe").

* Every other child (`offset`, coil settings, calibration) is refused as a
  printer setting. The bus's clock and pull-ups are children of the
  `i2c-bus`; `i2c-khz` and `i2c-internal-pull-ups` here are refused with
  that pointer.
* `kiseki-board` checks the names; the values are read by the printer
  config's parser (at printer load, in board mode and by `ks-device
  board check`).
* It is not a printer object until a printer config names it with
  `eddy-probe "<n>" from="<device>:<name>" bus="<printer i2c-bus>"`, the
  bus declared on the probe's board bus (`i2c-bus "<printer i2c-bus>"
  from="<device>:<board i2c-bus>"`; a device opens a bus only when the
  config declares it). A board-mode build (`cargo fw build --board <board>
  --board`) declares that bus, under the board bus's name, and compiles
  the probe in.
* It is in the hash as its children in a canonical text (formatting and
  comments do not count), and absent from the hash when the board has
  none.
* A `based-on` file can merge into it, or remove it.

### One namespace per board

Every named node of a board file
shares one namespace, so a name alone says which object it is. After
`based-on` layering (a node of the same type and name merges into the
earlier one and is one node; a `remove` frees the name), no two nodes may
share a name, whatever their types. A clash is refused at the later node,
naming both nodes with their file and line:

```text
error: name `S-BUS` is used twice: spi-bus "S-BUS" at base.board.kdl:7:1 and i2c-bus "S-BUS" here
  help: every named node of a board shares one namespace; rename one of them
```

What is in the namespace (the inventory, from `crates/kiseki-board/src/parse.rs`
`NAMED_TYPES`):

| kind | nodes |
|---|---|
| links | `link` |
| buses | `uart-bus`, `spi-bus`, `i2c-bus` |
| resources | `stepper`, `heater`, `pwm-output`, `thermistor`, `rtd`, `input`, `output`, `led`, `neopixel`, `eeprom`, `sd-card`, `accelerometer`, `header` |
| wiring | `jumper`, `shared` |
| devices | `eddy-probe` |
| MCU pins | every well-formed MCU pin name (`PA9`, `GPIO21`, `USB_DP`): no node may be named like a pin, whether or not the chip has it |

Not names of the namespace: `board` and `mcu` (singletons); a header's
pins, which are numbered inside the header (`EXP1.8`: pin 8 of the object
`EXP1`; named header pins `EXP1.foo` would live inside the header too);
the parts of a stepper (`X.diag`); the chip peripheral a bus names
(`peripheral="SPI1"`), which is a fact about the chip, not an object; jumper
positions. A reference resolves by name alone and still checks the kind:
`sd-card ... spi-bus="SD"` where `SD` is the card says ``"`SD` is an
sd-card on board <id>, not a spi-bus"``, and a printer reference to a pin
without `@` says it is an MCU pin. The check is `kiseki_kdl::check_namespace`,
shared with the printer config (`docs/config.md` "One namespace per
config").

Every bus of a board file is named `<X>-BUS` (`SPI1-BUS`, `I2C1-BUS`,
`TMC-UART-BUS` for the drivers' shared UART, `MOT-SPI-BUS`,
`LDC-I2C-BUS`), so a bus never clashes with a header, a device or a
peripheral that carries the silkscreen or datasheet name: the SKR Mini E3
V3.0's header `SPI1` and its bus on SPI1 are `SPI1` and `SPI1-BUS`, the
Eddy USB's probe and its bus `LDC` and `LDC-I2C-BUS`. This is a
convention: the parser takes any name. A printer config names its own
buses as it likes (`spi-bus "accel" from="tool:SPI2-BUS"`). Other names
this rule chose: the EBB36's inputs on PB6, PB5 and PB7 are `ENDSTOP-PB6`,
`ENDSTOP-PB5` and `ENDSTOP-PB7`.



## How the printer config uses it

The printer config instantiates a board under a device name. It then refers to the
board's resources as `<device>:<resource>`, or to a sub-part as
`<device>:<resource>.<part>`.

Where the board file is: `board=` is a bare id (never a
path); it is looked for in each `--board-dir`, the config's directory, `boards/`
beside the config, `../boards/` from it and, for a program run from a
release package or a deploy tree, that tree's `configs/boards/`, first
match wins. The id is the file stem, so the board hash is the same wherever the file was found. A board's `based-on`
id is looked for in that same list first, then beside the board file
("Basing one board on another"). Details: `docs/config.md`.

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="q0eysk1s87ex"   // which physical board this is (device id)
    jumper "X-DIAG" off            // shorthand for fitted=#false
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="toolhead"
}

stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    run-current 0.8                // amps, sent to the TMC2209 over main:TMC-UART-BUS
}
axis "x" {
    position-min 0; position-max 235
    endstop "main:X-STOP" trigger="low"
}
heater "hotend" output="tool:HE0" sensor="tool:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 285; max-target 270
}
fan "part" output="main:FAN0"
neopixel "case" output="main:Neopixel1" { count 8; }
```

In a device instance, `jumper "X-DIAG" on` and `jumper "X-DIAG" off` are
shorthand for `fitted=#true` and `fitted=#false`. Giving both forms on one
node is an error. The printer config format is described in
[config.md](config.md).

The host checks the following:
* that each resource exists and has the right kind (`motor=` requires a `stepper`,
  `output=` a `heater`/`pwm-output`/`output`, and so on);
* that no MCU pin is claimed twice (see conflicts below);
* that properties fit the board facts. For example, `run-current` needs a driver
  with UART and a sense resistor, and a fan declared as 5V on a VIN-only output
  produces a warning.

## How the firmware build uses it

The `kiseki-board` crate (std; used from `build.rs`, not linked into the
firmware) reads the file in `build.rs` and generates the following:

1. **Chip selection.** The build checks that the `mcu` name matches the
   embassy-stm32 chip feature that the board crate enables, for example
   `stm32g0b1re`. Cargo features cannot be set from `build.rs`, so the board crate
   names the feature and the build checks that it agrees with the file.
2. **`memory.x`**. FLASH ORIGIN is `0x0800_0000 + bootloader offset` and its length
   is `flash-kib` minus that offset, so the build fails if the image does not fit,
   without decoding the part number. RAM length comes from the chip database.
3. **Clock setup** (`rcc::Config`): HSE at `hse-hz`, or internal if absent. The
   system clock and PLL settings are firmware policy per chip family, not board data.

   The `mcu` node's `tick-in-ram` is a build option, not a board fact
   run the motion tick's code from SRAM. Absent means
   the family's default (STM32G0 on; H723 off, not implemented there,
   OPEN). `tick-in-ram "on|off"` overrides it per build, like the
   other device-instance choices. It is not in the board hash. Details:
   `fw/README.md` "Tick from SRAM".
4. **Link init** for the chosen `link` (a build option, defaulting to the first
   listed): the USB driver on the given pins, FDCAN with its pins, or a UART
   (a host link needs both `tx=` and `rx=`; its baud rate is not a board fact:
   the printer config's `link "uart" baud=`, default 250 000; built on the
   STM32F4 only, `fw/README.md` "UART link").
5. **Bus init** for the declared buses, such as the single-wire USART for the TMC
   drivers. Pin validity is left to the HAL's type checks (the chip database
   does not exist yet).

   Steppers whose `driver` is `"tmc2209"` with `uart-bus "<bus>" address=N`
   report `DriverInfo { Tmc2209, N }` (`kiseki/driver/info`) and get the
   driver register bus. All of them must share one `uart-bus`; several
   driver buses are refused at build time until implemented. The bus is one
   of:

   * `mode "single-wire-resistor"` with both `tx` and `rx`: TX joins the
     driver line through a resistor and RX taps it directly, so the USART
     runs full duplex and the MCU receives its own bytes (TMC2209 datasheet
     figure 4.1, see [tmc2209.md](tmc2209.md));
   * `mode "single-wire"` with exactly one pin, named by its USART function
     (`tx=` or `rx=`): the USART runs half duplex on that pin (an `rx=` pin
     with TX/RX swapped, STM32 CR2.SWAP), open drain with the internal
     pull-up, reading its own bytes back (EBB36: `rx="PA15"`). On the
     STM32F103 a `tx=` pin only, the default TX pin of USART1, USART2 or
     USART3 (PA9, PA2, PB10): the USART sends in its normal mode (a
     push-pull high between bytes) and takes the pin in half duplex only
     to hear a reply, so there is no echo; between datagrams the pin is an
     input with pull-up (Sovol SV06 ACE toolhead: `tx="PB10"`;
     [tmc2209.md](tmc2209.md) "Single wire on the STM32F103").
     A single-wire bus may say `idle "driven"`: the line is driven high
     by the MCU between datagrams and released only for a read's reply,
     for a board whose line the MCU pull-up cannot hold high (the SV06
     ACE toolhead, where a pull-down on the line is assumed, UNVERIFIED).
     `idle "pull-up"` is the default. The firmware builds `driven` for
     the STM32F103 only (the STM32G0 and the RP2040 refuse it; a
     single-wire-resistor bus refuses it in the board file, its TX idling
     high already), and it changes the board hash (the default leaves it
     as it was).

   The host takes `sense-ohm` from the board file.
6. **A resource table** (`static RESOURCES: [Resource; N]`) of resource index, kind,
   pins and fixed facts (active level, sense resistor, TMC address), plus a hash of
   the board file. The device reports the hash in `identify`, and the host refuses
   to drive a device whose board hash differs from the file it loaded. At runtime
   the host configures resources by **index**. Names never go over the wire.

   How the indices are assigned (STM32 firmware; code and tests
   in `fw/kiseki-fw-support/src/tables.rs` and
   `crates/kiseki-board/src/inputs.rs`):

   * **Motors**: the order of the `stepper` nodes.
   * **Toggle pins**: the build's spare header pins (`spare-pins`,
     not in the board hash) in the order given, and nothing else, so a
     default image has **zero** toggle pins. The simulator's board-derived
     device (`SimResources::from_board`) follows the same rule.
   * **Inputs** (trigger conditions): the device's input table (below).
   * `led`s belong to the firmware: the status LED is the `led` named
     `STATUS`, else the first `led` (`Board::status_led()`, used by both
     firmware builds), used for state patterns. A `status-pin` build option replaces it. A board without an `led`
     (and a build without `status-pin`) has no status LED: the image
     drives no pin. `normal="steady"` on the status `led` shows it steady
     on while the host is connected instead of the 1 s / 1 s blink (K-595);
     every irregular pattern is unchanged. A panic holds the LED on until
     the watchdog resets (about 0.5 s), and a hang freezes it on, so on
     such a board a panic or a hang looks like normal operation until the
     watchdog resets. The property is refused on `output` and on any `led`
     that is not the status LED (a load error naming the node). With a
     `status-pin` build option the board's LED is not used, so its
     `normal=` does not apply and the image blinks normally.
   * Heaters, `pwm-output`s and `output`s are not toggle pins. Heaters and
     `pwm-output`s are held inactive from boot; `output`s (e.g. the SKR's PS-ON, a generic
     output for an external PSU whose polarity the printer config gives)
     are left hi-Z.

Steppers get their timer or motion-tick binding from firmware policy, not
from the board file.

## Pulls and the input table

* **Two different things.** `external-pull=` is a board fact: a resistor
  fitted on the board (SKR endstop inputs: 10K to 3.3V; EBB36 `Probe.1`
  PB8: 4.7K to 3.3V). `pull=` is configuration: the MCU's internal pull
  that the firmware applies when the pin is used as an input; the board
  file gives the default and the printer config can override it per use
  (`endstop "main:Z-PROBE.2" trigger="low" pull="up"`). Both take `none`,
  `up`, `down`; in a board file an MCU pull against the external one is
  refused (the file would contradict itself); in the printer config it is
  allowed with a warning (see config.md). The old
  `pull="up-external"` spelling is refused with a pointer to
  `external-pull=`.
* **RP2040 rest pull.** An input the host has not configured rests on
  the pad pull-down when `external-pull` is `none` (also when a header pin
  leaves it out), and with no MCU pull otherwise. The default `pull=` is
  not the rest pull: it applies only once the host configures the input.
* Defaults recorded in the shipped files: SKR `PWR-DET` and `Z-PROBE.2`
  (PC14, no resistor on the schematic) default to `pull="up"`; every other
  pin defaults to `none`. These are UNVERIFIED like the facts they rest on
  (hardware test queue: measure with a multimeter).
* **Hash.** `external-pull` and the default `pull` are part of the board
  model, so the board hash covers them (changing a default changes the
  hash). Printer-config overrides are not in the hash: the host sends them
  at bring-up.
* **Input table.** Every pin a device image can use as a digital input,
  with a stable index computed by the same code on host and firmware build
  (`Device::input_table`). At most 32 (the width of the
  `kiseki/input/levels` masks). In order:
  1. every `input` resource in board order;
  2. every header signal pin in board order (headers in resource order,
     pins in file order) whose MCU pin is not used on-board with the
     chosen link (`reserved_pins`: SWD, the chosen link, buses, steppers,
     heaters, fans, LEDs, outputs, on-board devices) and is not already
     listed (aliases appear once).

  SKR with USB: 23 slots (6 inputs, EXP1 x7, TFT x2, Z-PROBE x2, SPI1 NSS,
  IO x5); EBB36 with CAN: 7 slots (3 inputs, Probe x2, I2C x2).
* **Build hash.** The device reports a **device build hash** in identify
  (`DeviceInfo::board_hash`): SHA-256 over the board hash and the chosen
  link's name (`Device::build_hash`), with the image's firmware-shaping
  build options folded in on top. `ks-device board check` prints the base per link, and
  bring-up compares the reported hash with the one computed from the
  config. The exact link name is covered, not only its kind: two links of
  one kind have different tables. **Any board-file change, or another
  link, means reflashing the device.**
* **Raw pins.** A raw pin (`@PC14`) names the slot with that MCU pin. MCU
  pins the board file does not break out have no slot (no chip database
  yet; add them with a board file `based-on` the vendor one).
* **Unavailable slots.** A slot whose pin is a build-time spare output pin
  (`spare-pins`) or the build-time status LED pin
  (`status-pin`, an optional LED for boards without an `led`; an `led` is a
  resource and so never in the table) keeps its index but is unavailable:
  `kiseki/input/cfg` answers `Unavailable` and bring-up fails with that.
  Indices therefore never depend on those unhashed build options.
* **Run time.** Every slot boots released: input, MCU pull off. The host
  configures the slots the printer config uses (`kiseki/input/cfg`, pull
  up/down/none, or release) at bring-up and checks the `configured` mask
  of `kiseki/input/levels`. Reads report 0 for unconfigured slots and
  arming a trigger on one is refused (`InputNotConfigured`); reconfiguring
  an armed trigger input is refused (`Armed`). STM32: each slot is an
  Embassy `Flex` pin; configuring calls `set_as_input(pull)` (PUPDR
  rewrite, no `unsafe`), a read stays one IDR read. Cost on the SKR image:
  +1236 B flash, +80 B RAM (23 slots).

## Pins: aliases, sharing, alternate functions

* **Aliases.** One MCU pin may appear under several names, for example `PA9` as
  `EXP1.8`, and `PC0` as both `X-STOP` and the X driver's `diag`. Tools build a
  pin-to-names map from the file, so aliases need no extra syntax.
* **Conflicts in the board file.** Header pins are aliases and never conflict.
  Every other use of an MCU pin (the `swd` pins, link pins, bus pins, stepper
  step/dir/enable/diag, the pin of a one-pin resource, a device's `cs=`) is
  checked: two uses of the same pin are an error unless a `jumper` or `shared`
  node has both its ends (`connects=`, `to=`) resolving to that pin. So the SKR's
  `jumper "X-DIAG" connects="X.diag" to="X-STOP"` (both PC0) allows the pair, and
  the EBB36 declares its status LED on SWDIO with
  `shared "STATUS-SWDIO" connects="STATUS" to="@PA13"`. A `shared` node whose ends
  are different pins is an error.
* **Conflicts in the printer config.** The printer config may *use* each MCU pin
  only once. Two used resources on the same MCU pin is an error unless they are
  the same resource, and the error message can name the jumper ("fit/remove jumper
  X-DIAG"). Buses are the exception: `sd-card` and `header "SPI1"` both use SPI1,
  and that is fine because they share the bus with separate CS lines.
* **Alternate functions.** The board file does **not** list what a pin can do. The
  build and the host look that up in the chip database (stm32-data/stm32-metapac for
  STM32), so the printer config can use `EXP1.8` as a GPIO, a PWM output, or a UART
  TX, and the tools reject `EXP1.8` as an ADC input if the chip says the pin cannot
  do that. The board file names a peripheral instance (`"USART4"`) only when the
  board wiring dedicates it.
* **Electrical limits** that the chip database cannot know (5V level shifting,
  external pull-ups, RC filters, VIN-switched outputs) are properties on the
  resource.

## Socketed drivers

Boards with stepstick sockets (Octopus) describe the socket, not the module:

```kdl
stepper "MOTOR0" connector="MOTOR0" {
    step "PF13"; dir "PF12"; enable "PF14" active-low=#true
    driver "socket" {
        comm-pin "PC4"                    // the socket's own UART/CS line
        diag "PG6" jumper="MOTOR0-DIAG"
    }
}
```

`comm-pin` (named so it also fits SPI chip-select use of the same line)
may carry `pull-up-ohm=<ohms>`: a pull-up resistor the board puts on the
line on the MCU side (the Manta M8P: 470). It is read by the `comm-pin-idle`
checks (config.md "Idle comm pins": `low` and `pull-down` are refused on
such a line) and is not in the board hash.
It may also carry `idle=`, how the line is held between transfers:
`"pull-up"` (the default) is an input with the MCU pull-up; `"driven"`
is driven high by the MCU from boot and released only for a read's reply,
for a board whose lines the MCU pull-up cannot hold high (the Sovol SV06
ACE main board, where a pull-down on each line is assumed, UNVERIFIED). `driven` is accepted on a soldered
`tmc2209`'s line only (a socket's line stays a pull-up line), the firmware
builds it for the STM32F4 only (the H7 and the F103 lines refuse it; a
single-wire `uart-bus` has its own `idle`, "How the firmware build uses
it" above), and it
changes the board hash (the default leaves it as it was)
([tmc2209.md](tmc2209.md) "Socket lines", the STM32F4 lines).
`comm-pin` is a claimed MCU pin (`MOTOR0.comm` in references). The
printer config says which module is plugged in, on the stepper:
`driver "tmc2209" sense-ohm=0.11` ([config.md](config.md)). The socket's
mode jumpers (step/dir, UART, SPI) are not modelled. A `tmc2209` module
on a socket with a `comm-pin` is configured over that line: the firmware
build puts the module in the image's driver table (`socket-modules`,
derived from the config; a `Line` entry, the line idle as input with
pull-up), so its motor is gated from boot, and bring-up configures it
([tmc2209.md](tmc2209.md) "Socket lines"). A module fitted
where the config names none (or `plain`) is not in the table: never
addressed, ungated, current from VREF.
The comm pin of a socket without a module is an input with pull-up from
boot (the printer config's `firmware { comm-pin-idle }` can set another
state per socket, [config.md](config.md)). Socket lines are built for the
STM32H7, the STM32F4 (with the GD32F425) and, one on PA12, the STM32F103;
the firmware build refuses them on the STM32G0 (they are moved by DMA to
and from the GPIO port, which the G0's DMA cannot reach). One driver task runs every
driver of an image, so any mix of a UART driver bus, lines and SPI
drivers builds (only the chips decide which transports exist).

A **soldered TMC2209 on its own line** (the Sovol Zero main board's Z:
PA6, not a USART pin) is written

```kdl
driver "tmc2209" {
    comm-pin "PA6" address=3              // its own single-wire line; MS1/MS2 give 3
    sense-ohm 0.150
}
```

Address and sense resistor are board facts here, as for a driver on a
`uart-bus`: the printer config names no module for it (a `driver "..."`
module line on that stepper is an error) and gives only the settings
(`run-current`, `driver-mode`, ...). Below the config it runs exactly
like a socket line: the firmware build gives it a `Line` entry in its
driver table with the board's address, so the motor is gated from boot,
and bring-up configures it. `address=` (0..3) is required on a
`tmc2209`'s `comm-pin` and refused on a `socket`'s. An absent address is
left out of the board hash.

A socket that also takes SPI modules names its SPI bus: `driver "socket" {
comm-pin "PC4"; spi-bus "SPI1-BUS" }`. A `tmc5160` module there talks SPI on
that bus with the `comm-pin` as its chip select (the Octopus sockets on
SPI1, the Manta's on the bit-banged bus `MOT-SPI-BUS`). A soldered SPI
driver is `driver "tmc5160" { spi-bus "<bus>" cs="<pin>"; sense-ohm ... }`.
The firmware build takes one SPI bus for all SPI drivers; a hardware bus's
pins must be its peripheral's pins on the chip; a bus on other pins has
`peripheral="none"` and is bit-banged ([tmc5160.md](tmc5160.md)). The board file only describes the
wiring: an image opens that bus only when the printer config declares it
(`spi-bus "<name>" from="<device>:<board spi-bus>"`, [config.md](config.md)
"SPI buses").

## Revisions and variants

* Electrically different revisions get **separate files**: `btt-skr-mini-e3-v3.0`
  and later `-v3.0.1`. Duplication is cheap, and so is reviewing it.
* Population options that cannot be told apart in software (for example the
  RCT6/RET6 question on the SKR) are a comment, plus the stricter assumption or an
  open question.
* User-selectable jumpers stay in the board file as `jumper` nodes, and the printer
  config states their position.
* **One PCB sold with several MCUs**: a chip-independent
  **abstract base** without an `mcu` node, plus one thin variant per chip,
  `<base>-<chip>`, `based-on` the base and carrying only the `mcu` node and
  chip-dependent links (the CAN peripheral name). Loading the base itself
  fails ("missing `mcu` node", with a pointer to the variants), so a printer
  config can only name a variant. Example: `btt-octopus-v1.1` and
  `btt-octopus-v1.1-{f446,f429,f407,h723}`.

## Load cell

A `load-cell` is a load-cell ADC on two GPIOs. Only the HX711 is known
(`chip="hx711"`):

```kdl
load-cell "HX711" chip="hx711" sck="PB13" dout="PB15" dout-pull="down" rate-sps=80
```

* `sck` is the chip's PD_SCK (clock and power-down), `dout` its data line.
* `dout-pull` is the MCU pull on `dout` (default none). A pull-down makes a
  missing or unpowered chip read "ready" with DOUT held low, which the
  firmware reports as a failed reading (`DoutStuckLow`) rather than data.
* `rate-sps` is 10 or 80: the level of the chip's RATE pin, which the board
  wires. It is a board fact because the firmware cannot set or read it.
* Both pins count as used on the board (no `input`, `output` or spare pin
  may take them).
* The image reads the cell only when the printer config declares a
  `load-cell` on it (build option `load-cell`, `fw/README.md`); every STM32
  family builds the reader, the RP2040 image has none.

## A sensor on the Linux host

Some printers wire a sensor to the computer `ks-printer` runs on: the Sovol
SV06 ACE's bed accelerometer is on the SPI pins of its built-in host. Such a
host has a board file of its own, with `mcu "linux"`:

```kdl
mcu "linux"
link "process" {
    process
}
spi-bus "SPI1-BUS" peripheral="spidev1"
accelerometer "BED-LIS2DW" kind="lis2dw12" spi-bus="SPI1-BUS" cs="CS0"
```

* The device is a process (`kiseki-linux`), started by `ks-printer`, that
  runs the firmware's own core and sampling task on the host. There is no
  image: nothing is built or flashed, and `mcu "linux"` takes no
  `flash-kib`, `bootloader` or other child.
* `link "process" { process; }` is its only link.
* `peripheral="spidev<n>"` is SPI bus `<n>` of the host, without pins, and
  `cs="CS<m>"` (0 to 9) its chip select: the example is `/dev/spidev1.0`.
* Such a board has accelerometers only (`adxl345` or `lis2dw12`); every
  other resource, bus and pin is refused, and so are `process`, `spidev<n>`
  and `CS<m>` on a microcontroller's board.

## Board mods and unlisted pins

* **Raw pin escape hatch.** `main:@PB9` in the printer config refers to the bare MCU
  pin. It is allowed for any pin the chip has. If the board file already names that
  pin, the host warns. If the board uses it for something on-board (USB, SWD, SPI1),
  the host errors unless the config adds `override=#true`.
* **Larger mods** (a re-wired driver, an added thermistor pull-up): a new file
  `<new-id>.board.kdl` that is `based-on` the vendor board (see below).

## Rules and why

* **Silkscreen names**, not printer roles: the board does not know whether
  `ZBM` drives Z2 or a second extruder; roles live in the printer config.
* **Soldered drivers nest under their motor port** (the driver *is* the
  port); socketed boards use `driver "socket"` and the printer config names
  the module.
* **Typed resource nodes** (`heater`, `fan`, `thermistor`, ...) with a
  closed vocabulary, plus `header` for anything not dedicated.
* **No MCU capability data in the file**: the board names the part;
  alternate functions, ADC channels and timers come from the chip data the
  build already uses.
* **References** are `main:X`, `main:EXP1.8` and the raw-pin escape
  `main:@PB9`; a stepper's signals are `main:X.step`, `.dir`, `.enable`,
  `.diag`. Header pins are referred to by number; `label=` is informational.
* **Peripheral instances are named explicitly** (`"USART4"`); the build does
  not search for one that fits the pins.
* **The bootloader is recorded** as the board ships; a device in the
  printer config can override it (`bootloader "katapult" offset=0x2000`).
  **Total flash is stated** (`flash-kib`), also overridable.
* **Katapult's UART rate** is recorded when it differs from the rate the
  image's link runs: `bootloader "katapult" offset=0x4000 baud=250000` on
  a board with a UART link. Katapult's rate is fixed when Katapult is built;
  the image's is the printer config's `link "uart" baud=`. `ks-fw flash`
  talks to Katapult at this rate and to the running image at the link's.
  Without `baud=` Katapult is taken to run the link's rate. It is not in
  the board hash and not a build option: it changes neither the image nor
  what the image runs on. The printer config's `bootloader` node takes no
  `baud=`; a board file's rate applies whenever the device's bootloader is
  Katapult.
* **The host reads the board file at run time** and checks its hash against
  the one the device reports.
* No MCU package, supply or voltage information; `connector=` is a label.

## Basing one board on another

KDL has no include, override or delete of its own, so these are rules we define.
A board file may start from another and change it:

```kdl
format-version 1
based-on "btt-ebb36-v1.1"

// Merged into the base's `board`: only the values that change.
board {
    name "BigTreeTech EBB36 CAN V1.2"
    revision "1.2"
}

// Same type and name as a node in the base: merged into it (here the
// pull-up changes, the pin stays the base's).
thermistor "TH0" pullup-ohm=2200

// New name: added.
accelerometer "ADXL345" spi-bus="SPI2-BUS" cs="PB12"

// Deletes a node of the base, or a child of one.
remove pwm-output "FAN2"
header "EXP1" { remove pin 3 }
```

The rule is the printer config's (user decisions 2026-12-14; `docs/config.md`
"Includes" has it in full, shared code in `crates/kiseki-kdl`):

* The base chain is read first (each file checked alone), the node trees are
  merged, then the merged board is parsed and checked once.
* A node is identified by its type and name (`thermistor "TH0"`). `mcu` and
  `board` have no name and are identified by type alone.
* A node with the identity of a base node **merges** into it: properties key
  by key, children recursively, new children appended. A child written
  without a block is one value and replaces the base's whole (`step "PB13"
  active-low=#true`); a child with a block (`driver "tmc2209" { ... }`)
  merges. Keyed children are identified by their first argument as well: a
  thermistor's `jumper`, a header's `pin` (by number), a stepper's
  `also-connector`. Arguments beyond the name may be left out; given, they
  replace (`mcu "STM32H723ZE"`).
* `remove <type> [<name>]` at the top level or inside a block deletes a node
  of the result so far; the type may be bare or quoted, the name is given for
  named and keyed nodes only. Removing something that is not there is an
  error, so a stale `remove` is noticed when the base changes; a `remove`
  after the same file's own definition removes it with a warning. A
  property cannot be removed on its own: remove the node and write it again
  (`remove thermistor "TH0"` then `thermistor "TH0" ...` defines it anew).
  A bus's `peripheral=` merges like any property: a derived board turns a
  base's hardware `spi-bus` into a bit-banged one by writing
  `peripheral="none"` (with the new pins), and back by naming a peripheral.
  Pins given without `peripheral=` keep the base's peripheral.
* The same node may be written more than once in one file: the later one
  merges into the earlier as a later layer would, so a child without a
  block (a header's `pin` line) replaces the earlier one whole. A property
  written twice on one node is an error. Type annotations are refused.
* A base may itself have a base. Cycles are an error.
* The board hash is taken over the resolved result, not the file text. It is
  the first 8 bytes (big-endian u64) of SHA-256 over `"kiseki-board-hash-v1\n"`
  followed by the compact JSON serialization of the resolved model in
  `kiseki-board` (board id included; comments, whitespace, number spelling and
  property order do not matter). See the `kiseki-board` crate docs. The
  change to merging (2026-12-14) changed no existing board's hash
  (`existing_board_hashes_are_pinned`).
* Resolved order: base nodes in base order, a merged node keeps its base
  position, new nodes are appended in file order. A diagnostic names the file
  and line each value was written at; a node's origin is where it was first
  defined.
* `based-on "<id>"` is looked up as `<id>.board.kdl` in the board search
  path of the program loading it first, in order, then beside the file
  that names it; the first such file that is not already in the chain
  wins (`Board::load_with_search_path`). The search path is the one a
  printer config's `board=` is looked up in (`--board-dir`s, the config's
  directory, `boards/` beside it, `../boards/`, a release package's or
  deploy tree's `configs/boards/`; `docs/config.md`). So a board of yours in
  `boards/` beside the printer config can be based on a shipped board,
  and a board of a shipped id earlier in the search overrides that
  shipped board as a base too, also for a board beside it that names it.
* An override may be based on the id it overrides (`boards/btt-skr-mini-
  e3-v3.0.board.kdl` with `based-on "btt-skr-mini-e3-v3.0"`): a file
  already in the chain is skipped, so it builds on the next file of that
  id in the search. When every file of the id is in the chain, it is a
  cycle (an error).
* A chain has at most 16 bases (a board, its base, that base's base
  ...); a longer one is an error naming the limit, wherever the board is
  loaded from. The shipped boards have one.
* A base that hides another file of its id (one later in the search or
  beside the naming file) is a warning naming both, as a shadowed board
  of `board=` is. `ks-printer check` lists each base and where it came
  from (`based on <id>: <file>`, `(from the board search)` when it is
  not beside the file naming it), `ks-fw plan` too, and the setup page's
  board summary shows it.
* With no search path, only the file beside is looked at: the firmware
  build scripts (`Board::load`), and `ks-device board check FILE`. A
  board file given to `ks-fw` alone (`--board FILE`) has its own
  directory, then `configs/boards` of the tree `ks-fw` builds from, as
  its search path.
* The firmware build script loads its board with no search path. When
  the files a load with no search path reads are the ones the tool
  resolved, the build script gets the board file itself; otherwise
  `ks-fw` writes the merged board (`Board::effective_with_search_path`,
  no `based-on`, the same board and so the same hash) to
  `<target>/kiseki-build/boards/<digest>/<id>.board.kdl` and the `board`
  option names that file (`ks-fw plan` shows it on a `merged:` line). The
  build option `board` carries the path; the path is not part of the
  build hash or of the image.

## File naming and validation

* A board file is named `<board id>.board.kdl`.
* `based-on` works like an include: the named base is resolved first, then this
  file's nodes are merged on top. The file you name is the board definition; its
  bases only contribute nodes.
* **The board id is the file stem and nothing else.** `btt-ebb36-v1.2.board.kdl`
  defines the board `btt-ebb36-v1.2`. The `board` node takes no id argument, so
  there is no second name to disagree with the filename, and a base's id never
  leaks into a board derived from it.
* The resolved board has **exactly one `board` node** (`board { name ...;
  vendor ...; revision ... }`). In a derived file it merges into the base's
  `board` node, like any other node; a derived board states its own name and
  revision by giving them (the shipped variants do).
* `based-on` appears at most once, before any other node except `format-version`.
* `based-on` takes a plain board id: no path separators, no `..`, no `.board.kdl`.
* Value checks: `flash-kib` 1..=16384; the bootloader offset is a multiple of
  2 KiB (conservative: the STM32G0 flash page, and enough for any vector-table
  alignment) and below the flash size; the bootloader's `baud=` is
  57 600..=12 000 000 (the UART link's range), only on `bootloader
  "katapult"` and only on a board that has a UART link; `hse-hz`,
  `pullup-ohm` and `sense-ohm` are positive (and finite); a TMC2209 `address` is 0..=3 and unique per
  `uart-bus`; a `jumper`/`shared` may not join a reference to itself; jumper
  names are unique across `jumper` nodes, link terminations and thermistor
  jumpers; a property may appear only once per node.
* Nesting deeper than 32 `{` levels is rejected before parsing (the KDL parser
  is recursive).

## The schema file

The board file vocabulary is also kept as data, in
`crates/kiseki-board/schema/board.schema.kdl` (format:
`crates/kiseki-kdl/src/schema.rs`): every node type with its arguments,
properties and value children, their types, units, defaults, allowed
words, help, a link to this document and an example. The Setup web page
builds its board editor from it (API method `setup.schema` with `kind
"board"`). Tests in `kiseki-board` hold it against the parser, as for
the printer config ([config.md](config.md), "The schema"): every node
and property of the boards in `configs/` is in the schema, and the
vocabulary the parser checks at each node path equals the schema's.

## Choosing a link

* **The board lists every link it can offer.** Links may share pins with each
  other (USB and CAN both on PA11/PA12, with no jumper), because a firmware image
  is built with exactly one of them.
* **The device instance in the printer config picks one**: `link "can"
  interface="can0" id="..."` or `link "usb" id="..."` (device id; see
  config.md). With no `link` given, the first
  one listed in the board file is used.
* **The firmware build is per device instance.** It reads the board file plus that
  instance's choices (link, and any `bootloader` or `flash-kib` override) and builds
  only the chosen link. Instances of one board with chip-suffixed ids
  (`id="<prefix>-xxxx" id-suffix="chip"`, config.md "Chip-suffixed ids") and the
  same choices resolve to one image: the board file holds no device id.
* **The device reports its link** in identify, along with the board hash, so the
  host can tell when an image was built for a different link than the config says.
* **Pin conflicts are checked against the chosen link.** Pins of links that were
  not chosen are free, and can be used through the raw-pin escape. The board file
  on its own is checked with link-to-link overlaps allowed and every other
  overlap an error. `kiseki-board` implements this as
  `Board::resolve(&DeviceChoices { link, bootloader, flash_kib, jumpers })`,
  which returns the overridden MCU, the chosen link and the reserved-pin set
  (non-chosen links' pins are left out). The firmware build script takes
  these choices as `link`, `bootloader` and `flash-kib`,
  which `cargo fw` sets from the printer config (`fw/README.md`).
