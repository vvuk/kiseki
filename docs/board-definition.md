# Board definition files

Status: **format 1, implemented** by `crates/kiseki-board` (bean `blt-6k02`).
`kiseki-device board check <file>` loads a file and prints a summary or the errors.
Examples: `configs/boards/btt-skr-mini-e3-v3.0.board.kdl`, `configs/boards/btt-ebb36-v1.2.board.kdl`,
and `configs/boards/btt-octopus-v1.1.board.kdl` (abstract base, driver sockets) with its MCU
variants `btt-octopus-v1.1-{f446,f429,f407,h723}`.

## Goals

* One standalone KDL v2 file per board, or per board revision when the wiring
  differs. A board cannot be used until it has one.
* **Describes the board, not the printer.** The file records what is soldered on
  and how the connectors are labelled. What the printer attaches to each connector
  belongs in the printer config.
* The same file serves two consumers:
  * **Host.** It provides the named resources that the printer config refers to.
  * **Firmware build.** It provides the chip, clocks, link, buses, flash layout and
    the pin table.
* Declarative only: no includes, conditionals or expressions. Those stay in the
  printer config.
* Small: the vocabulary covers what the first boards need, and the format can grow
  through `format-version`.

## Conventions

* **Names are silkscreen labels** (`"XM"`, `"HE0"`, `"EXP1"`). Where the schematic
  net name differs, the silkscreen wins and a comment records the net.
* **MCU pins** are strings in the vendor's notation (`"PA8"`; for STM32 `P<A-K><0-15>`,
  checked for form only until the chip database exists). There is no inversion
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
| `mcu` R | chip name as in the chip database (`"STM32G0B1RE"`) | `hse-hz` O (absent means internal oscillator), `bootloader` R `"none"`\|`"<kind>" offset=`, `flash-kib` R (total flash, bootloader included), `swd swdio= swclk=` O, `tick-in-ram #true\|#false` O (firmware build option, see "How the firmware build uses it") | RAM size and pin capabilities come from the chip database; `flash-kib` and `bootloader` can be overridden per device instance |
| `link` | `"usb"`\|`"can"`\|`"uart"`\|any name | exactly one of `usb dp= dm=`, `can "<periph>" rx= tx=`, `uart "<periph>" tx= rx=` (`tx=`/`rx=` each optional, at least one); `connector "<label>"` O, `termination jumper=` O | at least one; the first listed is the default |
| `uart-bus`/`spi-bus`/`i2c-bus` | name | `uart "<periph>" tx= rx=` (as above), `spi "<periph>" sck= miso= mosi=`, `i2c "<periph>" scl= sda=`; `mode` O (`uart-bus` only: `"single-wire"`\|`"single-wire-resistor"`); `i2c-bus` only: `speed-khz` O (100 or 400; unset: 400) and `internal-pull-ups` O (`#true`/`#false`; unset: `#false`), the bus's clock and the MCU's pull-ups as the board needs them (ksk-i5di, names PROPOSED). The device applies them at run time when a probe on the bus is configured; a printer config overrides them child by child (`i2c-bus "<n>" from="<device>:<bus>" { speed-khz 100 }`, `docs/config.md` "I2C buses"). Not in the board hash (no image holds them) | only buses that the board wiring dedicates to something |
| `stepper` | name, `connector=` R | `step` R, `dir` R, `enable` R (each `"<pin>"`, `active-low=` O), `also-connector` O (repeatable), `driver` O | |
| `driver` (in `stepper`) | `"tmc2209"`\|`"socket"` | `uart-bus "<bus>" address=` O, `comm-pin "<pin>"` O (dedicated single-wire UART line; not with `uart-bus`), `sense-ohm` O, `diag "<pin>" jumper=` O | `"socket"` = a module slot: no `sense-ohm` and no `uart-bus` (module facts; the printer config names the module, see below); more kinds are added as boards need them |
| `heater`, `fan` | name, `pin=`, `connector=` O, `active-low=` R (required: polarity from the schematic, no default); `fan` only: `pwm="TIMx_CHy"` O, `pwm-hz=` O (10..=50 000, default 100; only with `pwm=`) | | PWM-capable switched power output. `pwm=` names the timer channel (datasheet alternate-function name; no complementary `CHyN`) that drives the fan by hardware PWM; without it the fan is on the device's software PWM. Checked against the chip's timer table (`crates/kiseki-board/src/timers.rs`, from the datasheet; a pin not listed is an error naming the file), one fan per channel, one frequency per timer. A heater takes neither (heaters stay on software PWM, user decision 2026-11-30). The firmware build also refuses timers it uses itself (TIM2, TIM3, on the G0 TIM16): `docs/thermal.md` "Fan PWM". Absent `pwm=` is left out of the hash |
| `thermistor` | name, `pin=`, `pullup-ohm=` (integer ohms), `series-ohm=` O (resistance in the sensor leg inside the divider; a resistor between the divider node and the ADC pin carries no DC current and is not one) | `jumper "<name>" pullup-ohm=` O (repeatable; declares that jumper) | the sensor type belongs to the printer config; firmware ADC channel i = i-th `thermistor`, heater i = i-th `heater`, fan i = i-th `fan` (`Board::thermal_index`) |
| `input` | name, `pin=`, `external-pull=` R (`none`\|`up`\|`down`: resistor fitted on the board), `pull=` O (default MCU pull, `none`\|`up`\|`down`, default `none`), `filter=` O (`"rc"`), `connector=` O | | endstops, detect lines |
| `output`, `led` | name, `pin=`, `active-low=` O | | |
| `neopixel` | name, `pin=`, `timer=` O (`"TIMx_CHy"` or `"TIMx_CHyN"`) | | addressable LED data line. `timer=` names the timer output (datasheet alternate-function name; the complementary `CHyN` is allowed here) that makes the waveform; checked against the chip's timer table like a fan's `pwm=`; without it the firmware only holds the pin low and a printer config cannot use it. The firmware build refuses timers it cannot use or uses itself (G0: only TIM1, TIM16, TIM17 have the update DMA request the driver needs, TIM16 is reserved) and a hardware-PWM fan's timer: `fw/README.md` "Addressable LEDs". SKR Mini E3 V3.0 `Neopixel1` PA8 = TIM1_CH1, EBB36 `RGB` PD3 = TIM1_CH2N. Absent `timer=` is left out of the hash |
| `eeprom`, `sd-card`, `accelerometer`, `rtd` | name, `kind=` (optional for `sd-card` only), exactly one of `spi-bus= cs=` or `i2c-bus= address=`, `connector=` O; `sd-card`: `detect=` O (name of an `input`) | `rtd`: `reference-ohm` O | on-board devices |
| `header` | name | `label` O; `pin <n> "<mcu pin>" label= external-pull= pull=` (all O; pulls as on `input`, default `none`) or `pin <n> power=`\|`gnd=#true`\|`reset=#true` | generic connectors |
| `jumper` | name, `connects=`, `to=` (references) | | a user-selectable shared path; the position is set in the printer config |
| `shared` | name, `connects=`, `to=` (references) | | a fixed shared path (no jumper), e.g. a status LED on SWDIO |
| `eddy-probe` | name, `bus=` R (a board `i2c-bus`) | only `chip`, `reference-clock` (each once; the bus's clock and pull-ups are children of the `i2c-bus`, and `i2c-khz`/`i2c-internal-pull-ups` here are refused with that pointer; the printer config's grammar, `docs/config.md` "Eddy-current probe") | an eddy-current probe fitted to the board (ksk-m73k). At most one. Board facts only: every other child (`offset`, coil settings, calibration) is refused as a printer setting. `kiseki-board` checks the names; the values are read by the printer config's parser (at printer load, in board mode and by `kiseki-device board check`). Not a printer object until a printer config names it with `eddy-probe "<n>" from="<device>:<name>"`; a board-mode build (`cargo build-fw <board> --board`) compiles it in. In the hash as its children in a canonical text (formatting and comments do not count); absent from the hash when the board has none. Replaceable and removable in a `based-on` file |
| `remove` | `"<type>" "<name>"` | | only in a `based-on` file (see below) |

Names may not contain `.`, `:` or `@`.

### One namespace per board

User decision 2026-12-02 (ksk-xnrj): every named node of a board file
shares one namespace, so a name alone says which object it is. After
`based-on` layering (a node of the same type and name replaces the
earlier one and is one node; a `remove` frees the name), no two nodes may
share a name, whatever their types. A clash is refused at the later node,
naming both nodes with their file and line:

```text
error: name `S` is used twice: spi-bus "S" at base.board.kdl:7:1 and i2c-bus "S" here
  help: every named node of a board shares one namespace; rename one of them
```

What is in the namespace (the inventory, from `crates/kiseki-board/src/parse.rs`
`NAMED_TYPES`):

| kind | nodes |
|---|---|
| links | `link` |
| buses | `uart-bus`, `spi-bus`, `i2c-bus` |
| resources | `stepper`, `heater`, `fan`, `thermistor`, `rtd`, `input`, `output`, `led`, `neopixel`, `eeprom`, `sd-card`, `accelerometer`, `header` |
| wiring | `jumper`, `shared` |
| devices | `eddy-probe` |
| MCU pins | every well-formed MCU pin name (`PA9`, `GPIO21`, `USB_DP`): no node may be named like a pin, whether or not the chip has it |

Not names of the namespace: `board` and `mcu` (singletons); a header's
pins, which are numbered inside the header (`EXP1.8`: pin 8 of the object
`EXP1`; named header pins `EXP1.foo` would live inside the header too);
the parts of a stepper (`X.diag`); the chip peripheral named inside a bus
(`spi "SPI1"`), which is a fact about the chip, not an object; jumper
positions. A reference resolves by name alone and still checks the kind:
`sd-card ... spi-bus="SD"` where `SD` is the card says ``"`SD` is an
sd-card on board <id>, not a spi-bus"``, and a printer reference to a pin
without `@` says it is an MCU pin. The check is `kiseki_kdl::check_namespace`,
shared with the printer config (`docs/config.md` "One namespace per
config").

Renamed for the rule: the SKR Mini E3 V3.0's `spi-bus "SPI1"` is
`"SPI1-BUS"` (the header `SPI1` keeps its silkscreen name), the Eddy
USB's `i2c-bus "LDC"` is `"LDC-I2C"` (the probe keeps `LDC`), and the
EBB36's inputs `PB6`, `PB5`, `PB7` are `ENDSTOP-PB6`, `ENDSTOP-PB5`,
`ENDSTOP-PB7` (PROPOSED names).

The jumper named by `diag jumper=` must be a top-level `jumper` node. A
`termination jumper=` and a thermistor's `jumper` child *declare* their jumper;
there is no top-level node for those.

```kdl
stepper "X" connector="XM" {
    step "PB13"; dir "PB12"; enable "PB14" active-low=#true
    driver "tmc2209" {
        uart-bus "TMC" address=0
        sense-ohm 0.11
        diag "PC0" jumper="X-DIAG"
    }
}
heater "HE0" pin="PC8" connector="E0"
thermistor "TH0" pin="PA0" pullup-ohm=4700
```

Unknown nodes and properties are errors, not warnings, so that typos are caught.
A newer `format-version` is how the vocabulary grows.

## How the printer config uses it

The printer config instantiates a board under a device name. It then refers to the
board's resources as `<device>:<resource>`, or to a sub-part as
`<device>:<resource>.<part>`.

Where the board file is (user decision 2026-12-01): `board=` is a bare id (never a
path); it is looked for in each `--board-dir`, the config's directory, `boards/`
beside the config and `../boards/` from it, first match wins. The id is the file
stem, so the board hash is the same wherever the file was found. A board's `based-on`
id is looked for beside the board file only. Details:
`docs/config.md`.

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="q0eysk1s87ex"   // which physical board this is (device id)
    jumper "X-DIAG" off              // shorthand for fitted=#false
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="toolhead"
}

stepper "stepper-x" motor="main:X" {
    microsteps 16
    rotation-distance 40
    run-current 0.8                // amps, sent to the TMC2209 over main:TMC
    endstop "main:X-STOP" trigger="low"
}

heater "hotend" output="tool:HE0" {
    sensor "tool:TH0" type="generic-3950"
    max-power 1.0
}
fan "part" output="main:FAN0"
eddy-probe "bltouch" input="main:EXP1.9" servo="main:Z-PROBE.3"   // header pins by number
neopixel "case" output="main:Neopixel1" { count 8; }
```

Implemented as printer config format 1 (`crates/kiseki-config`,
[config.md](config.md)) with two differences from this sketch: a USB link
is named by `path=` (the `/dev/serial/by-id/` path) rather than
`serial=`, and the endstop sits on the `axis`, not the `stepper` (any free
`input`, header or raw pin; see [config.md](config.md)).
`heater`, `fan`, `eddy-probe` and `led` are not in format 1 yet.

The host checks the following:
* that each resource exists and has the right kind (`motor=` requires a `stepper`,
  `output=` a `heater`/`fan`/`output`, and so on);
* that no MCU pin is claimed twice (see conflicts below);
* that properties fit the board facts. For example, `run-current` needs a driver
  with UART and a sense resistor, and a fan declared as 5V on a VIN-only output
  produces a warning.

## How the firmware build uses it

A `kiseki-board` crate (std; used from `build.rs`, not linked into firmware) reads the file in
`build.rs` and generates the following:

1. **Chip selection.** The build checks that the `mcu` name matches the
   embassy-stm32 chip feature that the board crate enables, for example
   `stm32g0b1re`. Cargo features cannot be set from `build.rs`, so the board crate
   names the feature and the build checks that it agrees with the file.
2. **`memory.x`**. FLASH ORIGIN is `0x0800_0000 + bootloader offset` and its length
   is `flash-kib` minus that offset, so the build fails if the image does not fit,
   without decoding the part number. RAM length comes from the chip database.
3. **Clock setup** (`rcc::Config`): HSE at `hse-hz`, or internal if absent. The
   system clock and PLL settings are firmware policy per chip family, not board data.
   **Build option `tick-in-ram`** (DECIDED 2026-11-29): run the motion
   tick's code from SRAM. Absent = the family's default (STM32G0 on,
   H723 off: not implemented there, OPEN); `KISEKI_TICK_IN_RAM=on|off`
   overrides it per build, like the other device-instance choices. A build
   option, not a board fact: not in the board hash. Details:
   `fw/README.md` "Tick from SRAM".
4. **Link init** for the chosen `link` (a build option, defaulting to the first
   listed): the USB driver on the given pins, FDCAN with its pins, or a UART.
5. **Bus init** for the declared buses, such as the single-wire USART for the TMC
   drivers. The build fails if the chip database says a pin cannot serve that
   peripheral function.
   Implemented (STM32 firmware, PROPOSED): steppers whose `driver` is
   `"tmc2209"` with `uart-bus "<bus>" address=N` report `DriverInfo {
   Tmc2209, N }` (`kiseki/driver/info`) and get the driver register bus. All
   of them must share one `uart-bus`, either `mode "single-wire-resistor"`
   with both `tx` and `rx`: TX joins the driver line through a resistor, RX
   taps it directly, so the USART runs full duplex and the MCU receives its
   own bytes (TMC2209 datasheet figure 4.1, see [tmc2209.md](tmc2209.md));
   or `mode "single-wire"` with exactly one pin, named by its USART function
   (`tx=` or `rx=`): the USART runs half duplex on that pin (an `rx=` pin
   with TX/RX swapped, STM32 CR2.SWAP), open drain with the internal
   pull-up, reading its own bytes back (EBB36: `rx="PA15"`). Several driver
   buses are refused at build time until implemented. The
   host takes `sense-ohm` from the board file. Pin validity is left to the
   HAL's type checks (the chip database does not exist yet).
6. **A resource table** (`static RESOURCES: [Resource; N]`) of resource index, kind,
   pins and fixed facts (active level, sense resistor, TMC address), plus a hash of
   the board file. The device reports the hash in `identify`, and the host refuses
   to drive a device whose board hash differs from the file it loaded. At runtime
   the host configures resources by **index**. Names never go over the wire.
   Implemented so far (STM32 firmware, PROPOSED): motor index = order of the
   `stepper` nodes; toggle-pin index = the build's spare header pins
   (`KISEKI_SPARE_PINS`, not in the board hash) in the order given, and
   nothing else, so a default image has **zero** toggle pins. `led`s belong
   to the firmware (the first one is the status LED, used for state
   patterns; user decision 2026-11-26); heaters, fans and `output`s are not
   toggle pins either; heaters and fans are held inactive from boot,
   `output`s (e.g. the SKR's PS-ON, a generic output for an external PSU
   whose polarity the printer config gives) are left hi-Z. The simulator's
   board-derived device (`SimResources::from_board`) follows the same rule
   (0 pins). Input index (trigger
   conditions): the device's **input table** (below). Code and tests:
   `fw/kiseki-fw-support/src/tables.rs`, `crates/kiseki-board/src/inputs.rs`.

## Pulls and the input table

Decided by the user 2026-11-26 (bean blt-hrs4); spelling and table order
PROPOSED.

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
  (`Device::input_table`): first every `input` resource in board order,
  then every header signal pin in board order (headers in resource order,
  pins in file order) whose MCU pin is not used on-board with the chosen
  link (`reserved_pins`: SWD, the chosen link, buses, steppers, heaters,
  fans, LEDs, outputs, on-board devices) and not already listed (aliases
  appear once). At most 32 (the width of the `kiseki/input/levels` masks).
  Guard: the device reports a **device build hash** in identify
  (`DeviceInfo::board_hash` = SHA-256 over the board hash and the chosen
  link's name, `Device::build_hash`, with the image's firmware-shaping build
  options folded in on top: `docs/firmware-build-proposal.md` section 6;
  `kiseki-device board check` prints the base per link), and bring-up compares it
  with the one computed from the config.
  The exact link name is covered, not only its kind (two links of one kind
  have different tables). **Any board-file change, or another link, means
  reflashing the device.** A raw pin
  (`@PC14`) names the slot with that MCU pin; MCU pins the board file does
  not break out have no slot (no chip database yet; add them with a board
  file `based-on` the vendor one). A slot whose pin is a build-time spare
  output pin (`KISEKI_SPARE_PINS`) or the build-time status LED pin
  (`KISEKI_STATUS_PIN`, boards without an `led`; an `led` is a resource and
  so never in the table) keeps its index but is unavailable
  (`kiseki/input/cfg` answers `Unavailable`, bring-up fails with that), so
  indices never depend on those unhashed build options. SKR with USB: 23
  slots (6 inputs, EXP1 x7, TFT x2, Z-PROBE x2, SPI1 NSS, IO x5); EBB36
  with CAN: 7 slots (3 inputs, Probe x2, I2C x2).
* **Run time.** Every slot boots released: input, MCU pull off. The host
  configures the slots the printer config uses (`kiseki/input/cfg`, pull
  up/down/none, or release) at bring-up and checks the `configured` mask
  of `kiseki/input/levels`. Reads report 0 for unconfigured slots and
  arming a trigger on one is refused (`InputNotConfigured`); reconfiguring
  an armed trigger input is refused (`Armed`). STM32: each slot is an
  Embassy `Flex` pin; configuring calls `set_as_input(pull)` (PUPDR
  rewrite, no `unsafe`), a read stays one IDR read. Cost on the SKR image:
  +1236 B flash, +80 B RAM (23 slots).


Steppers get their timer or motion-tick binding from firmware policy, not from the
board file.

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

Boards with stepstick sockets (Octopus) describe the socket, not the module
(PROPOSED 2026-11-27):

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
is a claimed MCU pin (`MOTOR0.comm` in references). The
printer config says which module is plugged in, on the stepper:
`driver "tmc2209" sense-ohm=0.11` ([config.md](config.md)). The socket's
mode jumpers (step/dir, UART, SPI) are not modelled. A `tmc2209` module
on a socket with a `comm-pin` is configured over that line: the firmware
build gets the line per motor (`SOCKET_LINE`, idle as input with pull-up),
the host attaches the module at bring-up (`kiseki/driver/attach`) and
configures it ([tmc2209.md](tmc2209.md) "Socket lines"). A board with both
a driver bus and socket lines is refused by the firmware build (one
driver task).

## Revisions and variants

* Electrically different revisions get **separate files**: `btt-skr-mini-e3-v3.0`
  and later `-v3.0.1`. Duplication is cheap, and so is reviewing it.
* Population options that cannot be told apart in software (for example the
  RCT6/RET6 question on the SKR) are a comment, plus the stricter assumption or an
  open question.
* User-selectable jumpers stay in the board file as `jumper` nodes, and the printer
  config states their position.
* **One PCB sold with several MCUs** (DECIDED by the user 2026-11-27): a chip-independent
  **abstract base** without an `mcu` node, plus one thin variant per chip,
  `<base>-<chip>`, `based-on` the base and carrying only the `mcu` node and
  chip-dependent links (the CAN peripheral name). Loading the base itself
  fails ("missing `mcu` node", with a pointer to the variants), so a printer
  config can only name a variant. Example: `btt-octopus-v1.1` and
  `btt-octopus-v1.1-{f446,f429,f407,h723}`.

## Board mods and unlisted pins

* **Raw pin escape hatch.** `main:@PB9` in the printer config refers to the bare MCU
  pin. It is allowed for any pin the chip has. If the board file already names that
  pin, the host warns. If the board uses it for something on-board (USB, SWD, SPI1),
  the host errors unless the config adds `override=#true`.
* **Larger mods** (a re-wired driver, an added thermistor pull-up): a new file
  `<new-id>.board.kdl` that is `based-on` the vendor board (see below).

## Alternatives considered

1. **Connector-centric names (silkscreen) vs. function-centric names (`x_step`,
   `extruder_heater`).** Function names presume a printer role, but the board does
   not know whether `ZBM` drives Z2 or a second extruder.
   **Recommendation: silkscreen names.** Printer roles live in the printer config.
2. **Soldered drivers nested under the motor port vs. separate `driver` nodes linked
   by name.** Nesting matches the hardware: the soldered driver *is* the port. A
   separate node only helps boards where one driver feeds several ports, and
   `also-connector` covers that case.
   **Recommendation: nest.** Socketed boards use `driver "socket"`, and the printer
   config names the module plugged in.
3. **MCU capability data in the board file vs. a chip database.** Listing AF numbers,
   ADC channels, timers and flash sizes in each board file duplicates
   stm32-data, which embassy already depends on. It also invites copy errors.
   **Recommendation: chip database.** The board names the part, and the build and
   host query stm32-metapac metadata. The host needs this data too, which raises
   packaging questions (see open questions). For RP2040 and later non-STM32 chips, a
   small hand-written table per family is enough.
4. **Typed resource nodes (`heater`, `fan`, `thermistor`) vs. generic `pin`
   nodes with a `kind=` tag.** Generic nodes keep the schema tiny, but every kind
   needs different required facts (pull-up, level), and these end up as
   ad-hoc optional properties.
   **Recommendation: typed nodes** with a closed vocabulary, plus `header` for
   anything not dedicated.

## Decided (2026-11-25)

* **References** are `main:X`, `main:EXP1.8` and the raw-pin escape `main:@PB9`.
  A stepper's signals are `main:X.step`, `.dir`, `.enable`, `.diag`. Header pins
  are referred to by number only; a pin's `label=` is informational.
* **Peripheral instances are named explicitly** (`"USART4"`). The build does not
  search for a peripheral that fits the pins.
* **The bootloader is recorded** as the board ships. A device instance in the
  printer config can override it (`bootloader "can" offset=0x2000`).
* **Total flash is stated** as `flash-kib`, so the firmware build has a size to
  check against. A device instance can override it, for chips that have more flash
  than their part number says.
* **The host reads the board file at runtime** and checks its hash against the one
  the device reports.
* **No MCU package, no supply or voltage information.** `connector=` stays as a
  reference-only label.
* **No tiers.** What fits on a board is found per board, not by class. An optional
  `constrained #true` under `board` marks a board that is short of flash or RAM,
  so the build can leave out optional features such as extensive logging. What it
  turns off is firmware policy and is not yet defined.

## Basing one board on another

KDL has no include, override or delete of its own, so these are rules we define.
A board file may start from another and change it:

```kdl
format-version 1
based-on "btt-ebb36-v1.1"

board {
    name "BigTreeTech EBB36 CAN V1.2"
    vendor "BigTreeTech"
    revision "1.2"
}

// Same type and name as a node in the base: replaces that node whole.
thermistor "TH0" pin="PA3" pullup-ohm=2200

// New name: added.
accelerometer "ADXL345" spi-bus="SPI2" cs="PB12"

// Deletes a node of the base.
remove "fan" "FAN2"
```

* A node is identified by its type and name (`thermistor "TH0"`). `mcu` and `board`
  have no name and are identified by type alone.
* A node in the derived file **replaces the base node whole**. Properties and
  children are not merged, so the derived file always shows the complete truth
  for anything it touches.
* `remove "<type>" "<name>"` deletes a base node. Removing something the base
  does not have is an error, so a stale `remove` is noticed when the base changes.
* A base may itself have a base. Cycles are an error.
* The board hash is taken over the resolved result, not the file text. It is
  the first 8 bytes (big-endian u64) of SHA-256 over `"kiseki-board-hash-v1\n"`
  followed by the compact JSON serialization of the resolved model in
  `kiseki-board` (board id included; comments, whitespace, number spelling and
  property order do not matter). See the `kiseki-board` crate docs.
* Resolved order: base nodes in base order, a replaced node keeps its base
  position, new nodes are appended in file order.
* `based-on "<id>"` is looked up as `<id>.board.kdl` beside the board file
  being loaded, and nowhere else (`Board::load`). The host loader, `cargo
  build-fw` and the firmware build script all call that one function on the
  resolved board file, so they cannot disagree. A derived board and its base
  therefore live in one directory; where the derived file itself is found
  (`--board-dir`, the config's directory, `boards/`, `../boards/`) is the
  printer config's search rule (`docs/config.md`). The build option `board`
  carries the resolved file's path to the build script; the path is not part
  of the build hash or of the image (impl, DECIDED-consistent with the search
  decision of 2026-12-01).
* The same mechanism covers user board mods: a user file based on the vendor
  board, kept beside the printer config.

Decided 2026-11-25: whole-node replacement and explicit `remove`. Includes in the
printer config follow the same rules.

## File naming and validation

* A board file is named `<board id>.board.kdl`.
* `based-on` works like an include: the named base is resolved first, then this
  file's nodes are applied on top. The file you name is the board definition; its
  bases only contribute nodes.
* **The board id is the file stem and nothing else.** `btt-ebb36-v1.2.board.kdl`
  defines the board `btt-ebb36-v1.2`. The `board` node takes no id argument, so
  there is no second name to disagree with the filename, and a base's id never
  leaks into a board derived from it.
* Each file has **exactly one `board` node** (`board { name ...; vendor ...;
  revision ... }`). In a derived file it replaces the base's `board` node whole,
  like any other node, so a derived board always states its own name and revision.
* `based-on` appears at most once, before any other node except `format-version`.
* `based-on` takes a plain board id: no path separators, no `..`, no `.board.kdl`.
* Value checks: `flash-kib` 1..=16384; the bootloader offset is a multiple of
  2 KiB (conservative: the STM32G0 flash page, and enough for any vector-table
  alignment) and below the flash size; `hse-hz`, `pullup-ohm` and `sense-ohm`
  are positive (and finite); a TMC2209 `address` is 0..=3 and unique per
  `uart-bus`; a `jumper`/`shared` may not join a reference to itself; jumper
  names are unique across `jumper` nodes, link terminations and thermistor
  jumpers; a property may appear only once per node.
* Nesting deeper than 32 `{` levels is rejected before parsing (the KDL parser
  is recursive).

## Choosing a link

Decided 2026-11-25.

* **The board lists every link it can offer.** Links may share pins with each
  other (USB and CAN both on PA11/PA12, with no jumper), because a firmware image
  is built with exactly one of them.
* **The device instance in the printer config picks one**: `link "can"
  interface="can0" id="..."` or `link "usb" id="..."` (device id; see
  config.md). With no `link` given, the first
  one listed in the board file is used.
* **The firmware build is per device instance.** It reads the board file plus that
  instance's choices (link, and any `bootloader` or `flash-kib` override) and builds
  only the chosen link.
* **The device reports its link** in identify, along with the board hash, so the
  host can tell when an image was built for a different link than the config says.
* **Pin conflicts are checked against the chosen link.** Pins of links that were
  not chosen are free, and can be used through the raw-pin escape. The board file
  on its own is checked with link-to-link overlaps allowed and every other
  overlap an error. `kiseki-board` implements this as
  `Board::resolve(&DeviceChoices { link, bootloader, flash_kib, jumpers })`,
  which returns the overridden MCU, the chosen link and the reserved-pin set
  (non-chosen links' pins are left out). The firmware scaffold takes these
  choices from `KISEKI_LINK`, `KISEKI_BOOTLOADER` and `KISEKI_FLASH_KIB` (see
  `fw/README.md`) until the printer config is parsed.

## Jumper shorthand

In a device instance, `jumper "X-DIAG" on` and `jumper "X-DIAG" off` are shorthand
for `fitted=#true` and `fitted=#false`. Giving both forms on one node is an error.

## Open questions

1. **Chip database on the host.** Should the host vendor a pruned copy of
   stm32-data JSON, or should the build emit a per-board capability file next to the
   firmware image?

## Deferred

* Expansion modules or daughter boards (EXP1-attached displays, CAN toolheads on a
  mainboard's CAN port) as composable fragments.
* Current and thermal ratings per output (MOSFET limits, fuse ratings).
* USB-to-CAN bridge description. It needs a link-to-link `bridge` node once a bridge
  board exists.
* Display and encoder descriptions. Displays are attachments and belong in printer
  config or a module file.
* Non-STM32 capability tables (RP2040).
* LED/status-pin policy (heartbeat, fault indication).
* Machine-checkable source citations per fact (currently comments).


On-board eddy probe (`eddy-probe "NAME" bus=...`): PROPOSAL in `docs/board-mode-config-proposal.md` section 3 (ksk-g6xe), not built.
