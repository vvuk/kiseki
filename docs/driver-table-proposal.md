# Driver table: every stepper driver known at build time (proposal)

Status: **design accepted 2026-12-08**; the user's seven decisions are
recorded at the end ("Decisions (user, 2026-12-08)") and the constraints
among them are in [decisions.md](decisions.md). Implementation details
that are not decisions stay PROPOSED here; the points marked OPEN are
unresolved. All four slices are built (sections "As built: slice 1" to
"As built: slice 4" at the end): the firmware runs every driver job in one
task dispatched by the table, every entry is gated from boot, and
`kiseki/driver/attach` is gone.

Direction agreed with the user (2026-12-08):

- Socketed and soldered drivers are treated alike. What sits in a socket
  cannot change while the device runs; a new image when it changes is
  acceptable.
- `kiseki/driver/attach` is a leftover: socket lines (2026-11-28) were
  designed before images were built from the printer config (2026-12-01/02).
  It goes, with the unattached state.
- An image carries only the drivers the printer config uses: a per-motor
  table generated at build time from the board file plus the config.
- One driver task takes fw-core's single driver job, looks up the motor's
  entry and runs it on its transport; any mix of SPI and UART drivers on a
  device works. Buses are still opened only when declared
  ([decisions.md](decisions.md), declared buses, 2026-12-08).
- Every built-in driver's motor is gated from boot. Wire change: the
  attach endpoint goes, `SCHEMA_HASH` changes, `PROTOCOL_VERSION` does not.

This retires ksk-4oze (soldered SPI beside a UART driver bus), covers
ksk-pukh (soldered line TMC2209 gated from boot) and makes ksk-2g0h (what
is valid before an attach) moot.

**Older text this contradicts**: none left. Slices 1 to 3 rewrote
[protocol.md](protocol.md), [tmc2209.md](tmc2209.md),
[tmc5160.md](tmc5160.md), [board-definition.md](board-definition.md),
[config.md](config.md) and
[docs/dev/06-step-output-and-drivers.md](dev/06-step-output-and-drivers.md);
slice 4 checked each (see "As built: slice 4"). Sentences that say "before
slice 3 ..." are history.

## 1. What it is and is not

| is | is not |
|---|---|
| a build-time table: per motor, driver kind, address and transport, from board file + printer config | a run-time discovery of modules (no probing a socket to see what answers) |
| one build option, `socket-modules`, carrying the config's socket modules into the image and the build hash | a new printer-config syntax: configs keep `driver "tmc2209" sense-ohm=0.11` on the stepper |
| one driver task per STM32 image owning every driver transport the image opens | a change to how buses are declared, or to which chips support which transport (UART bus G0 only, lines H7 only, as today) |
| gating from boot for every motor with a table entry | a change to the configuration gate itself (protocol 8 rules stay) |
| removal of `kiseki/driver/attach`, the attach state in fw-core and the host's attach step | a change to driver setup, retune or StallGuard code on the host |

## 2. The table

### 2.1 What one entry holds

Per motor index (board order, as today):

| field | values | source |
|---|---|---|
| kind | `Tmc2209`, `Tmc5160` (the wire `DriverKind`) | board file for soldered drivers; config module for sockets |
| address | TMC2209 0..3; 0 for SPI chips | board (`uart-bus ... address=`, `comm-pin ... address=`) or the module's `address=` |
| route | `Uart` (the board's UART driver bus), `Line` (the motor's own single-wire line, its comm pin), `Spi` (the image's SPI bus, chip select = the soldered `cs=` or the socket's comm pin) | board file: the driver node, or for a socket its `comm-pin` / `spi-bus` and the module kind |

No entry: plain STEP/DIR (a soldered driver without a register bus, a
socket with no module or a `plain` module). Inert (unused) motors never
have an entry.

| board driver | config | entry |
|---|---|---|
| `tmc2209 { uart-bus address=N }` | any stepper on it | `Tmc2209, N, Uart` |
| `tmc2209 { comm-pin address=N }` (Sovol Z) | any | `Tmc2209, N, Line` |
| `tmc5160 { spi-bus cs= }` | stepper with `driver bus=` on the declared bus | `Tmc5160, 0, Spi` |
| `socket { comm-pin }` | `driver "tmc2209" [address=N]` | `Tmc2209, N, Line` |
| `socket { comm-pin; spi-bus }` | `driver "tmc5160" bus=` | `Tmc5160, 0, Spi` (cs = comm pin) |
| `socket` | none, `driver "plain"` | none |
| soldered `tmc5160`, bus not declared | (config refuses the stepper, [config.md](config.md) "SPI buses") | motor parked unused, as today (`select_driver_spi`) |

### 2.2 How the config reaches the build: `socket-modules`

Soldered drivers are board facts, already in the board hash. Socket
modules are config facts, so they need a build option (PROPOSED):

- name `socket-modules` (`socket-modules`), value a comma list
  `<motor>=<kind>[@<address>]`, e.g. `M0=tmc2209,M1=tmc2209,M3=tmc5160`;
  address omitted for 0; `plain` modules and sockets without a module are
  not listed. Canonical order: board motor order, so the hash is stable.
- derived by `kiseki-config` `firmware_options::derive`
  (`crates/kiseki-config/src/firmware_options.rs:67`) from the steppers'
  module nodes on that device, never written by hand in a printer config
  (the `firmware` node refuses it there, naming the stepper `driver`
  line instead). Board mode (decision 2): `firmware { socket-modules
  "M0=tmc2209" "M3=tmc5160" "M5=tmc2209@1" }`, accepted only in the
  in-memory config of `cargo build-fw <board> --board`; each entry is
  checked like a config module (socket with a comm pin, SPI bus for a
  `tmc5160`, address 0..3).
- Motors no stepper names (decision 1) are inert: `derive` adds them to
  `unused-motors` (union with the `firmware` node's own list, board
  order), so the image holds ENABLE inactive, never steps or addresses
  them, and reports them unavailable. Board mode adds none (a bench image
  keeps every motor).
- folded into the build hash like every option
  (`ExpectedBuild`, `firmware_options.rs:390`), so the host's existing
  build-hash check proves the image's table matches the config. No extra
  host check is needed; bring-up's per-motor `driver/info` comparison stays
  as a second line (`crates/kiseki-machine/src/machine.rs:1379`).
- `FirmwareView` (`crates/kiseki-config/src/lib.rs:1618`) gains the
  socket modules per device (motor index, kind, address, origin):
  `load_firmware` must then read the stepper nodes' `motor=` and `driver`
  module (today it reads devices, buses, probe, neopixels, accelerometers
  only). The full loader's validation of modules (comm line present, SPI
  bus named and declared, `run-current`) stays where it is
  (`crates/kiseki-config/src/lib.rs:2693`..`2735`); the firmware view
  reuses the same checks so `cargo build-fw` refuses what bring-up would.
- The option parser lives in `kiseki-board` (`build_options.rs`, beside
  `OptionKey`, `crates/kiseki-board/src/build_options.rs:62`), shared by
  `build.rs` (through `kiseki-fw-support`) and the simulator.

Configs change hash where they name socket modules: the Trident's Manta
(`configs/printers/trident-manta-ebb36.kdl`, `configs/machines/bigfoot.kdl`)
and the Octopus simulations. The Manta needs a new image before its next
bring-up (it needs one for every slice that changes its image anyway).

### 2.3 Where it lives

| piece | place |
|---|---|
| resolver: board resources + parsed `socket-modules` -> per-motor entries, all refusals | `fw/kiseki-fw-support/src/tables.rs`: a `driver_table(&mut Resources, &SocketModules, family)` beside `resources` (`tables.rs:300`) and `driver_spi` |
| rendered constants | `board.rs` (build.rs output): `DRIVER: [Option<(DriverKind, u8)>; MOTOR_COUNT]`, `DRIVER_ROUTE: [Route; MOTOR_COUNT]`; pin macros `driver_lines!(p)` (Flex per `Line` entry), `driver_cs!(p)` (Output push-pull high from boot per `Spi` entry, a socket module's comm pin included: decision 4), `idle_comm_pins!(p)` (section 2.4, decision 3) |
| replaced | `DRIVER_ADDRESS`, `DRIVER_SPI`, `SOCKET_SPI`, `SOCKET_LINE`, `SOCKET_LINE_PINS`, `SOCKET_LINE_PORT_PIN` (`tables.rs:1734`, `2156`..`2199`) and `Motor::{driver_address, comm_pin, spi_cs, socket_spi}` (`tables.rs:64`..`87`) become one `Motor::driver: Option<DriverEntry>` plus the comm pin for idling |
| build refusals | resolver: module on a motor without a socket, on a soldered driver, on an unused motor; `Line` on a non-H7 chip (`build.rs:1184`); `Uart` on a non-G0 chip (`build.rs:1196`); `tmc5160` module on a socket whose board names no SPI bus or whose bus is not the image's (`spi-bus`); TMC2209 address > 3. The two "one driver task" refusals (`build.rs:1113`, `build.rs:1174`) go |

`Route` is a small `#[repr(u8)]` enum in `kiseki-fw-support` (host-tested),
used by firmware only; fw-core never sees routes.

### 2.4 Comm pins of sockets with no module: `comm-pin-idle`

Decision 3: such a pin is an input with the MCU pull-up from boot, and the
config can choose another state. No generic pin-state node exists
([config.md](config.md): `spare-pins` and `unused-motors` in the
`firmware` node are the nearest pattern, name lists of image properties
that nothing else in the config says), so this follows that pattern
(syntax PROPOSED):

```kdl
device "main" board="btt-manta-m8p-v2.0" {
    firmware {
        comm-pin-idle "M2=low" "M6=float" "M7=untouched"
    }
}
```

| value | pin from boot |
|---|---|
| `pull-up` (default; may be written) | input, MCU pull-up |
| `pull-down` | input, MCU pull-down |
| `float` | input, no pull |
| `untouched` | never configured by the image (the chip's reset state; analog on the STM32 families here) |
| `low`, `high` | push-pull output at that level, for the life of the image |

- **Where.** A key of the device's `firmware` node, one entry per socket
  by its board stepper name (the socket, not the stepper: an inert motor
  has no stepper node). Board mode takes the same key (the firmware node
  is shared). Each socket at most once.
- **Build option.** `comm-pin-idle` (`KISEKI_COMM_PIN_IDLE`), value
  `M2=low,M6=float` in board motor order, `pull-up` entries dropped (so
  writing the default does not change the hash); in the build hash.
  Without it every module-less comm pin is `pull-up`.
- **Validation** (the loader for what it knows, `cargo build-fw` with
  build.rs's own functions for board facts, each with the key's line):
  the name is a board stepper whose driver is `socket` with a `comm-pin`;
  that socket has no table entry (no `tmc2209`/`tmc5160` module on a
  stepper using it: its pin is then the driver's); unknown value,
  duplicate socket; the comm pin claimed by anything else in the config is
  an error (two owners). `low` (and `pull-down`, which asserts the chip select too) on a socket whose board names the SPI bus
  this image opens is refused: a fitted SPI module would be selected and
  answer every datagram on the bus. `float` and `untouched` there give a
  build warning (a fitted SPI module's CSN has no pull of its own).
  Fix round 2026-12-09: a board file's pull-up on the comm line
  (`comm-pin ... pull-up-ohm=`, the Manta's 470 ohm) makes `low` and
  `pull-down` errors (see "As built: slice 2b"). `low`/`high` on a socket
  whose module is fitted but not configured reach that module (config.md).
- **Soldered line drivers** (`driver "tmc2209" { comm-pin address= }`) are
  not sockets: a used one is in the table, an inert one keeps `pull-up`
  (refused in `comm-pin-idle`).
- **Firmware.** `idle_comm_pins!(p)` takes every module-less comm pin
  whose state is not `untouched` and holds it as given for the life of the
  image (a `Flex` or `Output` kept alive in `main`, as the parked chip
  selects are today, `main.rs:536`). The simulator does not model comm pin
  levels; nothing there changes.

It is its own small slice (2b), after slice 2, which rewrites comm-pin
handling in the firmware: an option that the firmware did not yet apply
would put a false claim into the build hash.

## 3. fw-core: the table replaces attach

fw-core keeps learning a motor's driver through `StepOutput::driver`
(`crates/kiseki-fw-core/src/lib.rs:366`); only its source changes (the
generated `DRIVER` table instead of `DRIVER_ADDRESS`/`DRIVER_SPI`,
`fw/kiseki-fw-stm32/src/hal.rs:1817`). Removed:

| removed | at |
|---|---|
| `StepOutput::comm_line`, `StepOutput::comm_spi` | `lib.rs:373`, `lib.rs:380` |
| `DriverJob::socket` (board code finds the route by motor) | `lib.rs:406` |
| `LMotor::attached`; `bus()` collapses to `hal.driver(motor)` | `link.rs:207`, `link.rs:1141` |
| `driver_attach` and its dispatch | `link.rs:1220`, `link.rs:934` |

`gated` (`link.rs:1151`) is then "has a table entry and not configured",
true from boot for every entry. Nothing else in the gate changes
(`driver_request`, `finish_driver_job`, `cancel_driver_job`,
`driver_configured`: `link.rs:1269`..`1400`).

## 4. Firmware: one driver task

`fw/kiseki-fw-stm32/src/drivers.rs` (new) holds the loop; the transports
keep their transaction code where it is:

| transport | transaction (kept) | owned by the task |
|---|---|---|
| UART driver bus (G0) | `driver_bus::transact` (`driver_bus.rs:98`) | the `BufferedUart`, or the error if it failed to configure (every `Uart` job then `Bus`, as `run_failed` today, `driver_bus.rs:56`) |
| lines (H7) | `socket_bus::transact` (`socket_bus.rs:386`) | TIM6, TIM7, DMA2 ch0/ch1 (`socket_bus::Hw`), the `Line` entries' pins as `Flex` |
| SPI (any family whose SPI is built) | `driver_spi::transact` (`driver_spi.rs:162`) | the declared bus (`driver_spi::Bus`, hardware or bit-banged), the `Spi` entries' chip selects as `Output` held high |

```text
loop {
    wait outbox room
    job = take_driver_job()              // fw-core's single slot
    r = match DRIVER_ROUTE[job.motor] {
        Uart => uart transact (or Err(Bus) if the UART failed)
        Line => line transact (or Err(Bus) if the line hardware is absent)
        Spi  => spi transact with cs[job.motor] (or Err(Bus) if the bus is out of service)
        None => Err(NoBus)               // fw-core never issues this
    }
    wait outbox room; finish_driver_job(r)
}
```

cfgs from build.rs: `drivers` (any entry: the task is built), and per
transport `driver_uart` (today `driver_bus`), `driver_lines` (today
`socket_bus`), `driver_spi`, `driver_spi_hw`. `driver_bus::run`,
`driver_bus::run_failed`, `socket_bus::run` (`socket_bus.rs:303`) and
`driver_spi::run` (`driver_spi.rs:207`) go; `main.rs:477`..`556` builds one
`drivers::Transports` and runs one future.

Per chip family:

| family | transports the table may use | notes |
|---|---|---|
| G0 (G0B1: SKR, EBB36) | `Uart`, `Spi` | the new mix (ksk-4oze): USART + SPI in one task; no `Line` (G0 DMA cannot reach GPIO, RM0444 Rev 6 section 2.1, p. 58) |
| H7 (H723, H750: Octopus, Manta, Sovol main) | `Line`, `Spi` | as the socket task today; no `Uart` (the USART driver bus is G0 only so far) |
| F1 (Sovol toolhead) | none today | a table entry is refused; SPI on F1 is ksk-nadl |
| RP2040 (Eddy USB) | none | no steppers |

The SPI bus is the image's one declared SPI bus (`spi-bus`); the
accelerometer bus rule (one SPI bus per device, `build.rs:703`..`730`) is
unchanged, so an image cannot have SPI drivers and an accelerometer on two
buses (today's rule, not this proposal's).

## 5. Safety: gating, failures, host loss

**Gating rule (user, 2026-12-08; extends the 2026-11-26 decision without
changing it).** At boot every motor with a table entry is unconfigured: enable,
stream start and group join are refused (`NotConfigured`,
`DriverUnconfigured`) until a register write succeeded and the host sent
`driver/configured`. There is no window in which a register-bus driver is
ungated: the unattached state is gone, for sockets and soldered lines alike.
Motors without an entry (plain STEP/DIR) are ungated, as today, with the
config's load-time warning that VREF sets their current. Inert motors are
never enabled, stepped or addressed.

| situation | device | host |
|---|---|---|
| boot | every driver released (ENABLE inactive from first GPIO init, unchanged); every entry unconfigured | - |
| driver setup fails (no reply, wrong VERSION, IFCNT, read-back, status) | motor stays unconfigured, so it cannot be enabled; a failed write after the first leaves it unconfigured (any write clears the flag) | every setup (TMC2209 and TMC5160, `kiseki_host::tmc2209::setup`, `tmc5160::setup`) first marks the motor unconfigured when the device reports it configured (`driver/configured` false, after the idle check and the `driver/info` kind check, before any register access; nothing is sent for a motor already unconfigured), so a setup that fails anywhere, even at a first read, leaves it gated whatever an earlier session left; bring-up fails naming the stepper, as today; the machine does not start |
| transport cannot open (UART config error, SPI above 1 MHz, line hardware missing) | every job on that route `Bus`; those motors never get configured, so stay gated | bring-up fails |
| module in the table but not fitted, wrong jumpers, VM off | `NoReply`/`BadEcho`; gated | bring-up fails naming socket and what to check (existing message) |
| config names a driver the image lacks (image built for another config) | - | refused by the build-hash check before any driver traffic; `driver/info` mismatch as a second check |
| a TMC module fitted where the config says `plain` or nothing | no entry: ungated, VREF current, comm pin per section 2.4 (pull-up by default) | load-time VREF warning (unchanged) |
| a socket no stepper names | inert motor (decision 1): ENABLE held inactive, never enabled; comm pin per section 2.4 | nothing to check: no stepper uses it |
| host loss | unchanged: after the host-loss timeout halt and release every driver; configured flags stay (RAM) | a new host re-runs setup and verification at bring-up (unchanged), each setup clearing the flag first, so a driver that fails its re-setup is gated again; there is no attach state left to survive |
| device reset | all flags cleared; gated again | full bring-up |
| driver-only reset (VM dip) | unchanged known gap (blt-svab) | GSTAT.reset at the next bring-up |

What current a driver runs at is unchanged: a configured TMC runs at the
host's IRUN/IHOLD (GCONF.I_scale_analog = 0 verified), and a gated one can
never be energised. The only change is that sockets and soldered lines no
longer have a pre-attach window at the power-on default (VREF) current.

## 6. Wire change

| change | effect |
|---|---|
| `kiseki/driver/attach` (key 0x16), `DriverAttach`, `DriverAttachEp` removed (`crates/kiseki-proto/src/lib.rs:1190`..`1213`, `2822`, `3141`; `schema_file.rs:99`) | key 0x16 stays unused (not reassigned) |
| `DriverError::BoardDriver`, `DriverError::BadAddress` removed (`lib.rs:1274`..`1277`): only attach produced them | |
| `SocketBusy` variants (`EnqueueError`, `GroupError`, `PinError`), no longer produced since ksk-exc3 | removed in the same change (decision 6, user 2026-12-08) |
| `SCHEMA_HASH` changes; `PROTOCOL_VERSION` unchanged | every image must be rebuilt (the host refuses a schema mismatch) |

## 7. Host, tools, simulator

- **Bring-up** (`crates/kiseki-machine/src/machine.rs:1346`..`1378`): the
  attach branch goes; every driver is read with `driver/info` and set up
  alike. `DriverConfig::socket` (`crates/kiseki-config/src/lib.rs:708`)
  stays only for error messages (rename to `line_of`, or drop: implementer's
  choice). Messages that suggest "firmware without socket lines" become
  "rebuild the image: `cargo build-fw <config> --device <name>`".
- **kiseki-host**: `Client::attach_driver` goes
  (`crates/kiseki-host/src/lib.rs:1037`).
- **kiseki-device**: `driver attach` goes
  (`crates/kiseki-device/src/main.rs:33`, `689`..`713`, `1381`); `driver
  info` reports the image's entry (no change in code); docs say the module
  is a build fact (`docs/user/10-talking-to-a-device.md:117`). `driver
  setup`, `read`, `write`, `status`, `unconfigure` work on every entry.
- **Simulator** (`crates/kiseki-sim/src/lib.rs`): `SimResources`'s
  `comm_lines`, `comm_spi`, `line_addresses`, `spi_drivers` (`lib.rs:150`..`171`,
  `251`..`266`) become one per-motor `drivers: Vec<Option<(DriverInfo,
  SimRoute)>>` built from the board plus the parsed `socket-modules`
  (`SimResources::from_device` takes the modules; `kiseki-machine`'s
  `sim.rs:617` passes the config's, from the same derivation the image
  uses). `driver()` (`lib.rs:1244`) reads it; `comm_line`/`comm_spi`
  (`lib.rs:1236`, `1240`) go; the job loop (`lib.rs:1995`..`2014`) picks the
  simulated bus by route instead of `job.socket`. Every socket still holds a
  simulated chip (tests change address or fault it through
  `SimHooks::tmc`), so a fitted module the config calls `plain` is
  simulated too.

## 8. Tests (virtual time where timed)

| level | tests |
|---|---|
| `kiseki-board` | `socket-modules` parse/print round trip, canonical order, bad values; hash changes with the option |
| `kiseki-config` | derivation from `trident-manta-ebb36.kdl` (`M0=tmc2209,...`); `plain` and module-less sockets not listed; refused in a printer `firmware` node; board-mode node (decision 2); automatic unused motors (decision 1) |
| slice 2b | `comm-pin-idle` parse and every refusal of section 2.4 (loader and `cargo build-fw`); `pull-up` entries leave the hash unchanged; rendered idle states pinned for the Manta; the `low`-on-the-image's-SPI-bus refusal |
| `kiseki-fw-support` `tables` | entries for SKR (all `Uart`), EBB36, Octopus/Manta with modules (`Line`, `Spi` with comm-pin cs), Sovol main (`Spi` + `Line`); a G0 board with a UART bus and a soldered TMC5160 (in-test KDL: the new mix); every refusal of 2.3; rendered constants pinned |
| `kiseki-fw-core` `tests_driver` | an entry is gated from boot (enable, stream, group refused); no entry ungated; jobs carry the table's kind/address; host-loss release keeps the flags; the attach tests go |
| `kiseki-machine` e2e (`tests/octopus.rs`, `tests/tmc5160.rs`, Sovol simulation) | bring-up sends no attach (none exists) and configures every module; a fresh session's enable before setup refused `NotConfigured` on a socket motor and on the Sovol Z line (today it is allowed before attach: the regression test for ksk-pukh); a module absent (`SpiFault::Absent`, UART no reply) fails bring-up and leaves the motor gated; a fitted module the config calls `plain` is never addressed |
| firmware | the test configs (`fw/test-configs/`), plus direct-build lines with `socket-modules` for the Octopus and Manta (without the option they build no line task, so the line code would go unchecked); `check-tick-code.sh` unchanged |
| hardware | hwtests in slice 4 (below) |

## 9. Costs

| | estimate |
|---|---|
| flash | table: 2 B + 1 B per motor (≤ 24 B); attach handler and its codec removed (estimate 0.3 to 0.5 KiB saved, unmeasured); one task instead of two or three on the Sovol main board (small saving, unmeasured). EBB36 (tightest, 72 %) not worse |
| RAM | `LMotor::attached` gone (4 B per motor); task futures merged (unmeasured, small) |
| wire | one endpoint fewer; bring-up saves one round trip per socket motor |
| CPU | none (a table index instead of a flag test) |
| build | one more build option; the firmware view reads stepper nodes |

## 10. Slices

Each lands on its own; main works after each (decision 7). Order: 1, 2, then 2b and 3 in either order, then 4.

| slice | what | crates | size (rough) |
|---|---|---|---|
| **1. The table at build time** | `socket-modules` option (key, parser, hash); `FirmwareView` reads socket modules; `derive` sets it; board-mode `firmware { socket-modules }` (decision 2); derived `unused-motors` for motors no stepper names (decision 1); `tables::driver_table` resolver and rendering; build.rs emits `DRIVER`/`DRIVER_ROUTE` (firmware does not use them yet); `cargo build-fw` check lines; tests | kiseki-board, kiseki-config, kiseki-fwbuild, fw-support, fw-stm32 `build.rs` | ~600 lines with tests |
| **2. One driver task** | `drivers.rs`; dispatch by `DRIVER_ROUTE`; `driver_bus`/`socket_bus`/`driver_spi` keep only transactions; the two "one driver task" refusals lifted (ksk-4oze); module-less comm pins input with pull-up (the default of section 2.4), a socket SPI module's chip select push-pull high from boot (decision 4). Attach still exists: a job for an attached motor runs if the table routes it, else `NoBus` | fw-stm32, fw-support | ~500 lines (mostly moved) |
| **3. Gated from boot, attach removed** | `hal.driver()` from `DRIVER` (firmware) and from `SimResources::drivers` (simulator); fw-core drops attach state, `comm_line`/`comm_spi`, `DriverJob::socket`; proto drops the endpoint and variants (`SCHEMA_HASH`); host bring-up, kiseki-host, kiseki-device; e2e tests of section 8; `SocketBusy` variants removed (decision 6). Covers what ksk-pukh was for (scrapped 2026-12-08); ksk-2g0h scrapped | kiseki-proto, kiseki-fw-core, kiseki-sim, kiseki-host, kiseki-machine, kiseki-device, fw-stm32 | ~400 added, ~700 removed |
| **2b. Comm pin idle states** | `comm-pin-idle` in the `firmware` node (config parse, loader checks), build option and hash (kiseki-board), `cargo build-fw` checks, resolver and `idle_comm_pins!` states (fw-support), firmware holds them; tests (section 2.4) | kiseki-board, kiseki-config, kiseki-fwbuild, fw-support, fw-stm32 | ~250 lines with tests |
| **4. Docs and hwtests** | the older text listed at the top rewritten (each slice updates what it changes; this slice sweeps the rest); open hwtest beans that use `driver attach` (122, 329, 330, 339, 340, 341, 149) rewritten to build the image from the config (or board mode with `socket-modules`); new hwtests: a socket motor refused before setup on the Manta, the Sovol Z line refused before setup | docs, .beans | docs only |

Overlaps:

- **ksk-nadl** (F1 SPI, workspace `f1-usb`, in progress) touches
  `fw/kiseki-fw-stm32/build.rs` (SPI pin table, SWD check) and
  `spi_open.rs`; slices 1 and 2 touch `build.rs`'s driver sections and
  `driver_spi.rs`. Land ksk-nadl first, or rebase slice 1 on it; the F1
  row of section 4 then follows whatever ksk-nadl builds.
- **ksk-pukh** (soldered line TMC2209 gated from boot): scrapped
  2026-12-08 (decision 5); slice 3 covers it.

## Decisions (user, 2026-12-08)

1. Motors no config stepper uses are inert slots automatically (derived
   `unused-motors`; board mode adds none).
2. Board mode names socket modules with `firmware { socket-modules
   "M0=tmc2209" ... }`, accepted in board mode only.
3. Comm pins of sockets with no module are inputs with pull-up from boot
   by default, and the config can declare another state per pin (syntax
   in section 2.4: `comm-pin-idle`, slice 2b).
4. An SPI module's chip select in a socket is push-pull high from boot.
5. ksk-pukh is scrapped; slice 3 covers it.
6. The `SocketBusy` wire variants are removed in slice 3.
7. Slices 1, 2, 3 and 4 land separately (2b added for decision 3).

The constraints among these (drivers fixed at build time from the printer
config, no runtime attach, only the config's drivers in an image, unused
motors inert, every in-table driver's motor gated from boot) are recorded
in [decisions.md](decisions.md).

The `DriverConfig::socket` rename was left open; slice 3 kept the name
(error messages only). (The G0 UART + SPI mix got a fixture image as a
test config in slice 2.)

## As built: slice 1 (ksk-2056)

- **Option.** `OptionKey::SocketModules` (`socket-modules`,
  `socket-modules`) in `kiseki-board` `build_options.rs`, in the
  build hash; its parser and printer there too (`SocketModule`,
  `SocketModuleKind`, `parse_socket_modules`, `render_socket_modules`),
  used by `kiseki-config`, `cargo build-fw` and build.rs (the simulator in
  slice 3). The parser refuses `plain`, an unknown kind, a TMC2209 address
  above 3, any address on a `tmc5160`, a motor listed twice. The hash takes
  the parsed value re-rendered (`canonical_value`: spaces gone, `@0`
  dropped; a value that does not parse keeps its list form and is refused
  by the build); the canonical board order is written by `derive`, and the
  resolver refuses another order, so a direct build cannot get a second
  hash for the same modules.
- **Config.** `FirmwareView` gains `socket_modules` (device, motor index,
  socket name, kind, address, origin), `motors_used` and `board_mode`. The
  firmware view reads every stepper's motor and module: a module on a
  board stepper that is no socket and one motor used by two steppers are
  refused as in the full load (shared code: `socket_tmc`,
  `module_without_socket`); only modules Kiseki configures are listed (a
  TMC2209 on a socket with a line, a TMC5160 on a socket with a line and
  an SPI bus). `PrinterConfig::firmware_view` fills the same from the full
  load, so the host's expected hash is the image's. `derive` sets
  `socket-modules` and `unused-motors`: the firmware node's list joined
  with every motor no stepper uses (decision 1), board order; board mode
  adds none. A motor past index 7 that no stepper uses is refused by
  `derive` (fix round: it cannot be left unused, the availability mask on
  the wire is 8 bits, and leaving it live would break decision 1; widening
  the mask is a wire change; no repo board has more than 8 motors). Both
  loads refuse `firmware { unused-motors }` naming a motor a stepper uses,
  at that line (`unused_motors_in_use`), so the resolver's "unused motor"
  refusal is not reachable from a config. `step-output "precise-interrupt"` on a
  device whose image drives no motor is refused by `derive` (and build.rs).
- **No driven motor.** A device whose config uses none of its motors (an
  EBB36 for heaters, fans and a probe only) gets every motor unused. On
  the G0 the compiler then drops the step path, so build.rs (fix round)
  writes memory.x once the motor table is known: with no driven motor
  `tick-in-ram` places only SysTick and the segment functions, and the
  image carries the absolute symbol `__kiseki_no_motors`, from which
  `check-tick-code.sh` picks its list without the step functions. The
  test config `full/ebb36-unused-e` builds and checks such an EBB36 image.
- **Board mode.** `firmware { socket-modules "M1=tmc2209" ... }` is parsed
  in every config and refused by the loader outside board mode (the error
  names the stepper `driver` line). In board mode each entry is checked
  against the board (a socket with a `comm-pin`, the socket's `spi-bus` for
  a `tmc5160`, each socket once); entries may be given in any order and
  `@0` is dropped.
- **Resolver.** `kiseki_fw_support::tables::driver_table(board, res,
  modules, family)` sets `Motor::driver: Option<DriverEntry>` (`kind`:
  `kiseki_proto::DriverKind`, `address`, `route`), run after
  `park_motors`, `select_driver_spi` and `driver_spi`; `Route` is
  `kiseki_fw_support::driver_route::Route` (no_std, `#[repr(u8)]`,
  `None`/`Uart`/`Line`/`Spi`). Refusals as section 2.3, with F1 following
  ksk-nadl: an `Spi` entry is refused on the F1's hardware SPI and
  allowed on a bit-banged bus. `driver_table_render` gives `board::DRIVER`
  and `board::DRIVER_ROUTE` (`#[allow(dead_code)]`); build.rs emits them
  for every STM32 image. `cargo build-fw`'s `check_stm32` runs the same
  resolver, with the derived unused motors and the build script's SPI bus
  selection, so its refusals carry the option's source.
- **Not in this slice** (smaller option taken): the pin macros
  `driver_lines!`, `driver_cs!` and `idle_comm_pins!` are not rendered yet
  (nothing would expand them; slice 2 and 2b add them with their users);
  the old per-motor fields and constants (`DRIVER_ADDRESS`, `DRIVER_SPI`,
  `SOCKET_SPI`, `SOCKET_LINE*`) stay until slice 2 reads the table; the
  "one driver task" refusals stay in build.rs until slice 2; the simulator
  does not mark the derived unused motors unavailable (slice 3 builds its
  table from the same option).
- **Hashes.** Of the repo's configs only the Trident's Manta
  (`trident-manta-ebb36.kdl` and `machines/bigfoot.kdl`, device `main`)
  changes its build hash (`unused-motors "M6,M7,M8"`, `socket-modules
  "M1=tmc2209,...,M5=tmc2209"`: now `0x80f00419b2a8e299`); the SKR, EBB36
  and Eddy USB images keep theirs (every motor used, no socket). Any
  config with a device whose motors are not all used gets a new hash, as
  does any config whose `unused-motors` were not written in board order
  (now rendered in board order).
- **Tests.** `kiseki-board` `tests_build` (parse, print, refusals, hash);
  `kiseki-config` `tests/firmware.rs` (the Trident's derivation and the
  full load's agreeing, module kinds and the unused-motor union, the
  view's refusals, the printer-config refusal, board mode and its
  refusals, `unused-motors` naming a used motor in both loads, a ninth
  unused motor, timed output without a motor); `kiseki-machine`
  `tests/identity.rs` (two chip-suffixed toolheads, the second using no
  motor: options equal but `unused-motors`); `kiseki-fwbuild` `tests/tool.rs` and `tests/printer.rs`
  (options, board-mode equivalence of the Trident's Manta, resolver
  refusals through `cargo build-fw`); `kiseki-fw-support` `tables` (SKR,
  EBB36, Manta and Octopus modules, Sovol main, a G0 board with a UART bus
  and a soldered TMC5160, every refusal, rendered constants pinned).

## As built: slice 2 (ksk-0dnm)

- **One driver task.** `fw/kiseki-fw-stm32/src/drivers.rs`: one loop
  (wait for outbox room, `take_driver_job`, run, wait, `finish_driver_job`;
  the link lock only around the take and the finish) and one
  `drivers::Transports` built in `main.rs`, holding what the image builds:
  the UART driver bus (`Option<BufferedUart>`, `None` when its
  configuration failed: every `Uart` job `Bus`), the lines' `socket_bus::Hw`
  (`None` without usable timing: every `Line` job `Bus`) and the per-motor
  lines, the declared SPI bus (`driver_spi::Bus`, `Refused` above 1 MHz:
  every `Spi` job `Bus`) and the per-motor chip selects. The route is
  `kiseki_fw_support::driver_route::job_route(&DRIVER_ROUTE, motor,
  kind.spi())` (host-tested): the table's route when it carries the job's
  chip, else `NoBus`. `driver_bus::run`, `driver_bus::run_failed`,
  `socket_bus::run`, `driver_spi::run`, `driver_spi::transact_socket` and
  `socket_bus::idle_line` are gone; the transactions are unchanged
  (`driver_bus::transact`, `socket_bus::transact`, `driver_spi::transact`).
  The lock site is `DriverBus` for every transport (`SocketBus` kept in the
  site list, no longer marked).
- **cfgs** from the table (build.rs): `drivers` (any entry), `driver_uart`
  (a `Uart` entry; was `driver_bus`), `driver_lines` (a `Line` entry; was
  `socket_bus`), `driver_spi` (an `Spi` entry), `driver_spi_hw`;
  `driver_spi_board` is gone. A transport no entry uses is not built: an
  Octopus or Manta image without socket modules has no line hardware
  (TIM6, TIM7, DMA2 free) and no driver task at all, an EBB36 image whose
  motor is unused no USART, and the UART's interrupt is bound only with a
  `Uart` entry. A declared SPI bus no entry uses is opened by
  `spi_open.rs` (`spi_bus_open` now asks the table). The two "one driver
  task" refusals are gone (ksk-4oze); `tables::socket_lines` (comm pins of
  used motors off the H7) stays.
- **Pins** (rendered by `driver_table_render`, taken in `main.rs` right
  after the power outputs are held, before any driver traffic, held for
  the life of the image): `driver_cs!` (per `Spi` entry: the soldered `cs=`
  or the socket module's comm pin, push-pull high: decision 4),
  `driver_lines!` (per `Line` entry: input with pull-up, with its (port,
  pin)), `parked_cs!` (unused soldered SPI drivers' chip selects while
  their bus is selected, push-pull high; before, they were taken only with
  the driver task), `idle_comm_pins!` (every comm pin with no entry, an
  unused motor's included: input with pull-up, decision 3; before, only
  the comm pins of used motors on an H7 image were taken). Before this
  slice a socket SPI module's line was driven high only for its job and
  otherwise an input with pull-up.
- **Constants.** `DRIVER_ADDRESS`, `DRIVER_SPI`, `SOCKET_SPI`,
  `SOCKET_LINE`, `SOCKET_LINE_PINS`, `SOCKET_LINE_PORT_PIN` and the
  macros `socket_lines!`, `driver_spi_cs!`, `driver_spi_parked_cs!` are
  gone; new are `DRIVER_ATTACH` (per motor: its entry is on a comm pin,
  reached through attach until slice 3) and `DRIVER_PINS` (the log). The
  resolver's input fields on `tables::Motor` (`driver_address`,
  `comm_pin`, `spi_cs`, `socket_spi`) stay: they are what the resolver
  reads (smaller option than folding them into `Motor::driver`).
- **Attach until slice 3** (`hal.rs`): `StepOutput::driver` is the table
  entry of a motor not on a comm pin (the soldered UART and SPI drivers,
  as before); `comm_line` is "the comm pin carries a table entry" and
  `comm_spi` "that entry is `Spi`". So an attach is accepted only for a
  socket the image has a module for (else `NoBus`, before: accepted on any
  socket line), with a TMC5160 only on an `Spi` entry; a TMC2209 attached
  on an `Spi` entry is accepted by fw-core and its jobs answered `NoBus` by
  the task. The job's address is the attach's (the Sovol Z address check
  of hwtest 340 still works). A board-mode image therefore needs
  `firmware { socket-modules }` for any socket attach.
- **The simulator keeps the old attach set** until slice 3
  (`kiseki-sim` `SimResources::comm_lines`/`comm_spi`: every socket with a
  comm pin or `spi-bus`). So it still accepts what the firmware now
  refuses: an attach on a module-less socket, a TMC5160 on a `Line` entry,
  and a TMC2209 on an `Spi` entry (answered, where the device answers
  `NoBus`). No current host flow hits the difference (host and config
  derive the same modules); slice 3 builds the simulator's table and its
  attach/route rules from the same options as the firmware.
- **The dispatch** (`driver_route::dispatch`, generic over a
  `Transports` trait the task implements) is host-tested with recording
  fakes: each route reaches its own transport with the job's motor index,
  refused jobs reach none (`transport_per_route_and_motor`).
- **Unused UART bus pins.** `driver_uart!` and `DRIVER_BUS` are rendered
  only when a `Uart` entry exists; a declared bus no entry uses (the
  EBB36 with `E` unused) has its pin(s) idled with pull-up with the other
  entry-less comm pins (`idle_comm_pins!`), as the bus did on `main`
  before the slice (there USART2 was open with PA15 idle high).
- **Images** (flash = `llvm-size` text + data, bytes, before -> after):
  SKR 134 756 -> 134 768; EBB36 (`build-small`) 89 036 -> 88 764; Sovol
  Zero main 134 880 -> 134 824, with `DRV-SPI` 136 616 -> 136 628; Manta
  with `MOT-SPI` and `M1=tmc2209,M2=tmc5160` 144 312 -> 144 304; Octopus
  without modules 141 656 -> 135 480 (no line hardware; RAM 47 248 ->
  39 560). The `cargo build-fw` hashes do not change (no build option
  changed); images differ.
- **Check block.** New: the G0 fixture board
  `fw/test-configs/boards/stm32g0b1-uart-spi-check.board.kdl` (a TMC5160 on SPI1
  beside a TMC2209 on the USART4 bus; build, `check-tick-code.sh`,
  clippy), the Octopus with mixed modules
  (`MOTOR0=tmc2209,MOTOR1=tmc5160,MOTOR2=tmc2209@1` on SPI1; build,
  clippy), and the Manta with `MOT-SPI` and no module (the bus opened by
  `spi_open.rs`; the slice 1 review's note 8).
- **Tests.** `kiseki-fw-support` `driver_route::tests::route_selection`
  (`job_route`), `tables::tests::driver_table_pins` (Manta, Sovol main,
  SKR: line, chip-select, parked and idle macros, `DRIVER_ATTACH`,
  `DRIVER_PINS`, the bus opened by the drivers only with an `Spi` entry);
  the SPI bus tests follow the new rendering.
- **Hardware:** hwtest 354 (SKR, EBB36 UART bus through the one task), 355
  (Manta: a TMC2209 line and a TMC5160 module in one image, the chip select
  high from boot, module-less comm pins pulled up); notes on 122, 329,
  330, 339, 341 and 346.

## As built: slice 2b (ksk-d7w0)

- **Option.** `OptionKey::CommPinIdle` (`comm-pin-idle`,
  `KISEKI_COMM_PIN_IDLE`) in `kiseki-board` `build_options.rs`, in the build
  hash; `CommPinIdle` (`pull-up`, `pull-down`, `float`, `untouched`, `low`,
  `high`), `parse_comm_pin_idle` and `render_comm_pin_idle` there too. The
  hash takes the parsed value re-rendered with the `pull-up` entries
  dropped (`canonical_value`), so spelling the default, spaces or `M2 =
  low` leave the hash alone; a value that does not parse keeps its list
  form and is refused by the build. No repo config sets it: no build hash
  of the repo's printers or test configs changed.
- **Config.** `firmware { comm-pin-idle "M2=low" "M6=float" }`
  (`FirmwareConfig::comm_pin_idle`, a name list like `unused-motors`),
  accepted in a printer config and in board mode. `check_comm_pin_idle`
  (`kiseki-config` `lib.rs`), called by the firmware view and the full
  load, refuses an entry that is malformed, an unknown state, a name that
  is no board stepper (with the board's sockets), a soldered driver, a
  stepper with no socket, a socket without a `comm-pin`, a socket with a
  module in the table (a stepper's `driver` or board mode's
  `socket-modules`) and a duplicate, each at the key's line. The full
  load also claims the comm pin like any other pin (`MCU pin ... is used
  twice`). `derive` sorts the entries into board motor order and sets the
  option, `pull-up` entries dropped.
- **Resolver** (`tables::comm_pin_idle`, after `driver_table`; run by
  build.rs and by `cargo build-fw`'s check): board facts again (the name,
  a socket with a comm pin and no table entry, board motor order, the pin
  used once in the build: other socket pins, endstop and header inputs and
  the opened bus's wires) plus the SPI rule: a socket whose SPI bus has the
  same wires as the bus the image opens (`bus_option_pins` of the `spi-bus`
  option: a board bus by name, or the same wires by pins; the
  accelerometer's bus too) refuses `low` and `pull-down` and warns for
  `float` and `untouched` (build.rs prints it as `cargo::warning`).
  `Motor::comm_idle` carries the state.
- **Pull-up on the line (user decision 2026-12-09; fix round).** The board
  file can say `comm-pin "PC13" pull-up-ohm=470` (the Manta's 470 ohm to
  3.3 V per line; not in the board hash). `low` and `pull-down` on such a
  socket are refused by both loads and the resolver, naming the resistor
  and the board file: `low` sinks about 13 mA per socket for the life of
  the image (PC13 is specified for 3 mA) and the resistor overpowers a
  pull-down; `float` and `untouched` read high too, so only `pull-up` and
  `high` have an effect there. A TMC2209 fitted where the config names no
  module is on PDN_UART: `low` enables its standstill current reduction
  (config.md).
- **Firmware.** `idle_comm_pins!` takes each entry-less comm pin in its
  state through `drivers::idle` (pull-up), `idle_pull_down`, `idle_float`,
  `idle_low` and `idle_high`; an `untouched` pin is left out of the macro
  (never configured). The UART driver bus's unused pins keep their
  pull-up. `main.rs` and the rest of `drivers.rs` are unchanged. The
  simulator models no comm pin levels.
- **Choices beyond the design.** `pull-down` is refused with `low` on the
  image's SPI bus (it too asserts a fitted module's chip select); the
  design named `low` only. The pin-clash check in the firmware view is the
  full load's claim (the firmware view has no claims); the resolver
  counts the pin in the build's other users.
- **Test config** `fw/test-configs/full/manta-comm-pin-idle.kdl` (every
  state on the Manta, one TMC2209 module, no SPI bus; full set), a
  `check-fw-config.sh` line for the option and for the SPI refusal.
- **Tests.** `kiseki-board` `tests_build` (parse, print, hash);
  `kiseki-config` `tests/firmware.rs` (both modes, the loads'
  refusals at the line, the default's hash); `kiseki-fwbuild`
  `tests/tool.rs` (option, hash, the SPI refusal with its source, the
  warning case, a module on the socket); `kiseki-fw-support` `tables`
  (`comm_pin_idle_states_and_refusals`: the Manta's rendered macro,
  refusals, warnings).
- **Hardware:** hwtest 356.

## As built: slice 3 (ksk-bg41)

- **fw-core.** `StepOutput::driver` is the table entry of every motor
  (soldered or socket module); `StepOutput::comm_line`/`comm_spi`,
  `DriverJob::socket`, `LMotor::attached` and `driver_attach` are gone.
  `gated` is `hal.driver(motor).is_some() && !configured`, true from boot
  for every entry; the rest of the gate is unchanged. Host loss releases
  every driver and keeps the flags (RAM).
- **Wire.** `kiseki/driver/attach` (key 0x16, not reassigned),
  `DriverAttach`, `DriverError::{BoardDriver, BadAddress}` and the
  `SocketBusy` variants of `EnqueueError`, `GroupError`, `PinError`
  removed. `SCHEMA_HASH` 0x676b10889b7a5b78 -> 0xcc2634bfa22a7cb4;
  `PROTOCOL_VERSION` unchanged; every image must be rebuilt. Build hashes
  unchanged (no build option changed).
- **Firmware.** `hal.rs` `driver()` reads `board::DRIVER` (none in a
  `bench-stream` image, as before); `DRIVER_ATTACH` is no longer rendered.
  Nothing else in the firmware changed (pins, task, routes as slice 2).
- **Host.** `Client::attach_driver` and bring-up's attach branch are gone:
  bring-up reads `driver/info` for every stepper and sets every driver up
  alike. A motor the config gives a driver but the image does not (or the
  other way round) fails bring-up with "rebuild the image: `cargo build-fw
  <printer config> --device <name>`" (the build-hash check normally refuses
  such an image first). `DriverConfig::socket` keeps its name, for error
  messages. `kiseki-device driver attach` answers with an error naming
  `cargo build-fw` and board mode's `socket-modules`.
- **Simulator.** `SimResources::motors` is the image's table
  (`Vec<Option<SimDriver>>`: kind, address, `Route`, UART bus number),
  built by `SimResources::from_device(device, modules, unused)` from the
  board plus the `socket-modules` and `unused-motors` the config derives
  (`kiseki-machine` `sim.rs` `image_drivers`, from the firmware view, plus
  a test's `SimOptions::unused_motors`, which stand for an image built from
  another config and so drop modules on those motors). The simulated chips
  are separate (`line_chips`, `spi_chips`: every socket with a line holds a
  TMC2209, at its entry's address or 0, so a fitted module the config calls
  `plain` is simulated and never addressed). Jobs run on the transport
  `driver_route::job_route` gives (the firmware's function); an `Spi`
  entry without a simulated chip answers `NoReply`, as hardware with the
  module absent. The simulator applies the resolver's board refusals, not
  the chip-family rules (simulated boards need not follow them); motors no
  stepper uses are now unavailable on the simulator as in the image
  (decision 1). Cross-checks: `kiseki-fwbuild` `tests/sim_table.rs` (the
  simulator's table and unavailable mask equal the build script's
  resolver's for every buildable device of the repo's configs and an
  Octopus with mixed modules: 18 devices) and `kiseki-machine` `sim.rs`
  `image_drivers_are_the_derived_build_options`.
- **Tests.** fw-core `tests_driver`: `a_table_entry_is_gated_from_boot`
  (TMC2209 and TMC5160 entries: enable, stream, join refused; a failed
  write leaves it gated; jobs carry the table's chip and address; no entry
  ungated), `host_loss_releases_and_keeps_the_flags`,
  `spi_entry_jobs_carry_the_kind`; the attach tests went. `kiseki-machine`
  `octopus.rs` `socket_modules_are_gated_from_boot_and_after_a_failed_setup`
  (fresh session before setup: enable and join refused, the `plain`
  socket enables; a silent module fails bring-up and stays gated; host loss
  releases and keeps the flags; a new host comes up), `tmc5160.rs`
  `every_table_driver_is_gated_before_setup` (the Sovol Z line, the Sovol
  TMC5160s and the Octopus TMC5160/TMC2209 modules: ksk-pukh's regression
  test). With `gated` forced to `false`, six fw-core tests and four
  end-to-end tests fail (tried, then restored).
- **Hardware:** hwtests 357 (Manta socket modules, bigfoot) and 358 (Sovol
  Z line); the attach-using hwtests (122, 149, 329, 330, 339, 340, 341,
  355) carry a note, slice 4 rewrites them. ksk-2g0h scrapped (moot).

## As built: slice 4 (K-566, ksk-qu3g)

Docs and tracker only; no code changed.

- **Sweep.** `attach`/`unattached` grepped in protocol.md, tmc2209.md,
  tmc5160.md, board-definition.md, config.md, dev/06, the user guide and
  fw/README.md: every remaining mention is the removal note or a
  "before slice 3" history sentence. This proposal's header, the status
  chapter (`dev/12-status.md`) and the AGENTS.md index row now say all
  slices are built.
- **Hwtests rewritten** (attach steps dropped, the image built with its
  drivers from the printer config or board mode's `socket-modules`, and
  where relevant the motor expected to be refused before `driver setup`):
  122, 329, 330, 339, 340, 341, 355 and 149 (its `driver attach 0` step
  became a refused `driver setup`-less enable check).
- **Gated-from-boot hwtests:** 357 (Manta socket motor refused before
  setup), 358 (Sovol Zero Z line refused before setup) and 356
  (comm-pin-idle states, read from the GPIO registers) exist from
  slices 2b and 3; none has run on hardware.
