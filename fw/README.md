# Kiseki device firmware

> **Firmware is built with `cargo fw`** ("The build tool" below, run from the top directory). The per-option `KISEKI_*` variables, the default board and the `fw/` aliases are gone (user decision 2026-12-08): a bare `cargo build` in `fw/` fails at once, and a set `KISEKI_*` option variable is no longer read (ignored; K-775: only `KISEKI_FW_*` names are the tool's own, and those are refused). Every checked image is a test config in `fw/test-configs/` (`scripts/check-fw.sh`). Measurements below that name the old variables record how an image was built then.

A separate Cargo workspace (its own `Cargo.toml`, `Cargo.lock`, `target/` and
`.cargo/config.toml` with `target = "thumbv6m-none-eabi"` for rust-analyzer
and the step-time bench; images are built with `cargo fw`), so the host
workspace at the repository root and its `cargo test --workspace` are not
affected.

## Layout

```
fw/
  Cargo.toml             workspace + size-tuned release profile
  .cargo/config.toml     target thumbv6m-none-eabi (G0; rust-analyzer, step-time bench), rustc wrapper, DEFMT_LOG; no aliases or runners
  kiseki-fw-stm32/       the STM32 firmware crate, several chip families (Embassy HAL)
    build.rs             board file -> chip family, memory.x + board.rs (constants, pin tables)
    src/chip/            the chip boundary: mod.rs (what each family provides), g0.rs (STM32G0B1), h7.rs (STM32H723, STM32H743, STM32H750), f1.rs (STM32F103)
    src/main.rs          init order, pins, link choice, task wiring
    src/motion.rs        execution contexts: MotionCtx owned by SysTick (no lock), LinkCtx in thread mode
    src/outbox.rs        outgoing datagram channel shared by every link
    src/usb_link.rs      CDC-ACM + stream framing <-> kiseki-fw-core LinkCtx (link "usb")
    src/usb_link_common.rs
                         the USB link's HAL-independent half (ids, strings, session flag, transmit path), shared with kiseki-fw-rp by #[path]
    src/can_link_common.rs
                         the CAN link's receive and transmit loops around kiseki-fw-core's CanPort, and its monitor, shared with kiseki-fw-rp
    src/can_link.rs      CAN link (link "can") on the STM32: fw-core access, frames; the controller in can_link/fdcan.rs (G0, classic) or can_link/bxcan.rs (F103, F4)
    src/entropy.rs       per-boot CAN twin-check nonce (ADC noise, LSI jitter)
    src/hal.rs           fw-core traits in two halves: BoardHal (motion interrupt), BoardLink (thread mode)
    src/drivers.rs       the one driver task: every driver job dispatched by the driver table's route (UART bus, line, SPI); the drivers' pins at boot
    src/driver_bus.rs    TMC2209 UART transaction (USART4 + resistor on the SKR; USART2 half duplex on PA15 on the EBB36; the F103 single wire, sent in normal mode, no echo), outside the link lock; the exchange itself is `kiseki_fw_core::tmc_uart_bus`
    src/boot.rs          reboot into Katapult (1200-baud touch, kiseki/bootloader/enter)
    src/adc.rs           thermistor sampling task (ADC1), latest values for fw-core
    src/ldc1612.rs       LDC1612 driver seam: fw-support's shared task (ldc1612_task) with the fw-core hand-off (i2c-bus)
    src/i2c_bus.rs       the build's I2C bus as the task's BusPort: async driver at the build's clock, GPIO bus clear
    src/accel.rs         accelerometer seam: fw-support's shared task (accel_task) for the board's chip (ADXL345 or LIS2DW12) with the fw-core hand-off (accelerometer)
    src/spi_open.rs      a declared SPI bus nothing drives: opened, never used
    src/spi_bus.rs       the accelerometer's SPI bus as the task's SpiDevice: async SPI master (DMA), chip select as a GPIO
    src/soft_spi_bus.rs  the same bus bit-banged on GPIO pins (a board spi-bus with peripheral="none")
    src/status.rs        supervisor: IWDG feed, status LED patterns, reset cause, delayed reboot
    src/panic.rs         panic handler (outputs safe, LED on; the IWDG then resets)
    src/logger.rs        defmt global logger over a lock-free ring (RTT-compatible control block)
    src/ramtext.rs       boot copy of the motion tick's code into SRAM (`tick-in-ram`)
    src/sites.rs         lateness attribution: which thread-mode site held the motion interrupt off
    src/socket_bus.rs    H7 single-wire driver line transaction (Octopus, Manta sockets; Sovol Zero Z): TMC2209 per line by timer-paced DMA
    src/socket_bus_common.rs
                         the driver lines' chip-independent half (baud, fill, waits, decode), shared by every socket_bus*.rs
    src/driver_spi.rs    SPI driver transaction (TMC5160): hardware or bit-banged bus, two 40-bit datagrams per job
  kiseki-fw-rp/          RP2040 firmware crate (BTT Eddy USB; the SKR Pico; docs/rp2040.md)
    build.rs             board file -> memory.x (boot2 + flash + RAM), board.rs; refuses placeholder boards
    src/main.rs          clocks, flash unique id, priorities, task wiring
    src/motion.rs        fw-core contexts with no motors: MotionCtx on SysTick (10 kHz), LinkCtx in thread mode
    src/hal.rs           fw-core traits (no outputs), device tick = system timer (1 MHz)
    src/usb_link.rs      CDC-ACM + stream framing: the receive loop (suspend ends the session); identity and transmit are the shared usb_link_common.rs
    src/can_link.rs      CAN link (link "can"): rp-pio-can's controller on PIO1, under the shared can_link_common.rs
    src/ldc1612.rs       LDC1612 driver seams on embassy-rp I2C (bus port, fw-core hand-off) for fw-support's shared task
    src/status.rs        watchdog feed, LED, reset cause
    (outbox.rs, usb_link_common.rs, can_link_common.rs and logger.rs: the STM32 crate's files, by #[path])
  kiseki-fw-support/     host-testable: step timing, 1200-baud touch rule, CAN bit timing, nonce
                         mixer, LDC1612 registers + I2C bus recovery (no_std), board -> resource
                         tables and probe bus choice (feature `build`, used by build.rs)
  rp-pio-can/            a CAN controller for the RP2040 by PIO: a standalone crate (MIT OR Apache-2.0, no Kiseki dependency) with its own README, tested on the host, with an example and a bench image in `rp-pio-can-example/`; kiseki-fw-rp's CAN link uses it
```

Host tests, run from `fw/` (the workspace default target is thumbv6m, so the host target must be named): `(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)`. The unit-test line reports the tests (the count grows with the crate); the second `test result` line is the doc tests and reports 0. From the repo root without `cd fw` nothing of this crate runs (it is not in the root workspace).

One crate for every **STM32 chip family** (`kiseki-fw-stm32`; another vendor
would get its own crate, e.g. `kiseki-fw-rp2040`), not per board: boards
differ in data, and the data comes from the board file (`board`)
through `kiseki-board` in `build.rs`. `build.rs` maps the board's `mcu` to a
family (`kiseki_fw_support::chip::Family`: G0 = STM32G0B1, H7 = STM32H723,
STM32H743 and STM32H750, told apart by `cfg(h7_part)`, F1 = STM32F103, F4 =
STM32F407, F446, F429 and the GD32F425, told apart by `cfg(f4_part)`)
and sets `cfg(chip_family = "g0" | "h7" | "f1" | "f4")`; everything chip-specific is in
`src/chip/<family>.rs` behind the items listed in `src/chip/mod.rs` (clock
tree, GPIO clocks and blocks for the safe-pins-first sequence, IWDG, reset
cause, USB driver, thermistor ADC, post-init checks), the rest is shared.
The Rust target and the chip Cargo feature must be chosen before `build.rs`
runs, so `cargo fw` picks them from the board's `mcu`
(`kiseki_board::build_target`): G0 `thumbv6m-none-eabi` with `stm32g0b1re`,
H7 `thumbv7em-none-eabihf` with `stm32h723ze`, `stm32h750vb` or `stm32h743vi`, F1
`thumbv7m-none-eabi` with `stm32f103cb` ("Sovol Zero toolhead (STM32F103)"
below), F4 `thumbv7em-none-eabihf` with `stm32f407ze`, `stm32f446ze`,
`stm32f429zg` or `gd32f425re` ("STM32F4 and GD32F425" below). `build.rs` checks target and feature against the board file and, if
they do not fit, fails naming `cargo fw`.
G0 chip features: `stm32g0b1re` (the base feature, builds every STM32G0B1 package:
one die; memory.x takes the flash size from the board file; a cargo warning
names the exact feature), `stm32g0b1rc`, `stm32g0b1cb`. Adding a family:
`kiseki_fw_support::chip` (family, target, RAM, ports), a row
of `kiseki_board::build_target`, a feature, a test config, and
`src/chip/<family>.rs` with the same items.
HAL-independent logic stays in `crates/kiseki-fw-core`.

## Status

Talks the Kiseki protocol over USB (SKR Mini E3 V3.0; EBB36 for bench
bring-up) or CAN (EBB36 CAN V1.2, see "CAN link" below), generates step
pulses for the board's steppers and runs scheduled pin toggles. **Hardware:
only the SKR Mini E3 V3.0 has run, over USB** (boot, enumeration, identify,
clock exchange, motion-tick cost with a bench image and drivers held off);
no motor has been driven and no heater switched. Everything else here, and
every other board, has not run. What was observed and what is still owed is
in the hwtest beans (`beans list -S hwtest`).

* Clocks from the board file (HSE 8 MHz -> PLL -> 64 MHz on the SKR Mini E3
  V3.0). USB's 48 MHz comes from HSI48, trimmed by the CRS against the host's
  start-of-frame packets (the PLL cannot make 48 MHz alongside a 64 MHz
  SYSCLK from its 128 MHz VCO, and this works on crystal-less boards too).
* Boot checks (TIM2 clock on every chip; crystal start on the G0; H723:
  crystal before and after init, VDD33USB) never stop the boot: a failure latches `BootCheck`
  (locked out until reset, like `InterruptPriority`) and the link still
  comes up, except without VDD33USB (no USB possible; see "Octopus V1.1
  H723"). Not run on hardware (test 156).
* USB: a standard CDC-ACM serial device (`/dev/ttyACM*` on Linux) on the
  board file's `link "usb"` pins. Each Kiseki datagram is one frame of the
  stream framing (COBS, zero delimiters, CRC-16; `docs/protocol.md`). The
  device accepts messages up to 512 bytes (`usb_link::MAX_MESSAGE`, reported
  as `max_message`). Line-coding and DTR/RTS changes reach
  `usb_link::on_line_state`: closing the port while it is set to 1200 baud
  reboots into Katapult in a `katapult` build (see "Flash with Katapult").
* USB ids: VID 0x1209 / PID 0x0001, the pid.codes **test** id, a placeholder
  for private testing only (bean blt-pq1s). An image with a CAN bridge
  (`can-bridge`, see "CAN bridge") presents 1d50:606f, which
  the kernel's `gs_usb` table lists, with gs_usb at interface 0, so its tty
  is `-if01` instead of `-if00`. The host
  identifies Kiseki boards by the strings below, never by VID:PID.
  Manufacturer "Kiseki", product "Kiseki device", serial number = the
  device id (`docs/protocol.md` "Device id"; a printer config's
  `link "usb" id="..."`). `can-bridge` builds on the H723,
  the H743 and the H750 (the G0, the F1 and the RP2040 refuse it).
* Thermal (`docs/thermal.md`): every board `thermistor` is converted on
  ADC1 once per millisecond by a thread-mode task (`adc.rs`, 12 bit,
  160.5-cycle sample time, ~11 µs busy wait per conversion, never in the
  motion interrupt; ADCAL at start; ratiometric, no VREF correction);
  fw-core sums 16 per 250 ms report and runs the device-side safety
  rules from the motion interrupt. Heater and PWM output pins are still driven
  inactive right after init; fw-core switches them (software PWM) only
  for a heater the host configured and commanded with a deadline (at most
  3 s). Panic and the Katapult reboot force them inactive as before.
  Heater i / PWM output i / ADC channel i = board order (at most 4 each).
  `power_cutoff` (stuck MOSFET) drives nothing yet (bean ksk-jlm3).
  **No watchdog, no heating**: without the IWDG (an image built with
  `watchdog "off"`) fw-core
  refuses every heater configuration; `heat-without-watchdog "1"`
  overrides (build warning; the printer config must also say
  `heat-without-watchdog #true`). Independent of the IWDG the supervisor
  forces heater/PWM output/driver pins safe after 100 ms without motion ticks,
  and the motion interrupt turns heaters off after 300 ms without
  supervisor beats. The safe levels are driven through the PAC as the
  first thing in `main`; `HardFault` and `DefaultHandler` (`unsafe` by
  signature; the crate is `#![deny(unsafe_code)]` and every other `unsafe` is
  listed in `docs/decisions.md`) force them too. Sizes:
  see "Build" (table at opt-level 2).
  Hardware tests #51-#60.
* `kiseki-fw-core::Device` handles every message: Identify (schema hash,
  protocol version, board hash, link `Usb`, capabilities), clock, halt,
  clear-fault, `kiseki/system/info` (bootloader kind, reset cause,
  watchdog), `kiseki/bootloader/enter`, and typed errors for everything
  else.
* Device clock: TIM2, 32-bit, free-running at 8 MHz (64 MHz / 8), 125 ns per
  tick. It wraps every 2^32 / 8 MHz = 536.9 s; the wire carries the raw `u32`
  and the host extends it, which only needs readings < 268 s apart.
* Motors: one per board `stepper`, in board order (SKR: 0 X, 1 Y, 2 Z, 3 E).
  Segment queue depth 127 per motor (`motion::QUEUE_DEPTH`; see "Segment
  queue depth").
* Motion tick: 10 kHz on the G0 with burst steps (`motion_tick_ticks`
  800, `kiseki_fw_support::step::G0_BURST_PERIOD`; user decision
  2026-11-30, was 20 kHz), 5 kHz on the G0 with precise-ring steps (1600), 20 kHz
  on the H7 (400; 10 kHz, 800, with precise-ring steps), 10 kHz on the F4
  and the F103 (800, precise-ring on the F4 too; 5 kHz, 1600, on the F103
  with precise-ring steps), from **SysTick**, whose
  interrupt runs fw-core's `MotionCtx` (ksk-2v2n, ksk-dhie step 3): every tick the **fast path**
  (pin schedule, segment evaluation, step bursts, trigger and keepalive
  checks, `Triggered`/`GroupStopped`/fault messages), then exactly one
  **housekeeping** item of fw-core's `CHORE_ROTATION`: thermal (heater
  deadlines, heater/PWM output PWM, ADC sampling, checks and report) and credits
  every 4th tick (G0 burst 400 us, H723 200 us), host-loss watch,
  sensors, probe batches and the board chore (supervisor-beat check)
  every 8th (800 us, 400 us). Idle scans are
  skipped through hints. Since ksk-dhie step 3 SysTick owns `MotionCtx`
  outright (`motion.rs` `MOTION`, an `IrqCell`) and takes no lock; thread
  mode runs `LinkCtx` (requests, jobs, the transmit path) under a
  thread-mode mutex that masks nothing (see "Execution contexts" below).
  SysTick runs from the same SYSCLK as TIM2. A late tick loses nothing:
  fw-core works from TIM2 time and catches up.
* Step pulses (`kiseki-fw-support/src/step.rs`, design in
  `docs/motion.md` "Step output"): fw-core hands each motor's sample to the
  HAL, which buffers it; once per tick every changed DIR is set (then
  250 ns setup) and all motors pulse **in parallel** step slots: STEP of
  every motor with steps left goes active in one BSRR write per GPIO port,
  >= 250 ns, inactive, >= 250 ns (each wait timed on TIM2 from a read after
  the write; a slot is 1.0 us measured, #73). The steps of a tick leave
  back to back at the start of the burst, not spread across the tick.
  **Limit per motor and tick** from the burst cost model fitted by
  hardware test #73 (`kiseki_fw_support::step::G0_BURST_COST`,
  `docs/motion.md` "Burst cost model"), for the driven motors and STEP
  ports: SKR (four) **12 = 120 000 steps/s per motor**, EBB36 (one) 25
  = 250 000 (PROPOSED, pending hardware test #186; cap 25); a larger
  sample is emitted in full (position stays right) and then raises a `Late` / `StopMotion` fault on
  that motor (detail = step count).
* Tick overrun: a motion interrupt body longer than its period (G0 burst
  800, timed 1600, H723 400 device ticks) on 3 consecutive ticks while a
  motor is busy raises
  `Late` / `StopMotion` from `System` (detail = cost in device ticks); a
  single long tick is only counted. A catch-up tick (fw-core runs two
  samples per motor after an entry a whole period late) merges a motor's
  second sample into its buffered count when the direction is the same
  (`step::StepBuffer`); second samples that reverse go to a second burst,
  so a catch-up tick is at most two `emit` calls (ksk-dphk; `impl`;
  hardware tests #188, #189). Due samples are decided on the tick's
  scheduled SysTick time (`BoardHal::tick_at`, `Clock::tick_time`), not on
  `now` after the intake. A `bench-stream` image logs the most `emit`
  calls in one tick and the ticks with a motor stepping twice every 10 s
  (`burst ticks: ...`).
* **Overrun guard** (ksk-2823; user requirement: USB must always come
  up): the SysTick wrapper (`motion.rs`) measures every tick body on TIM2
  from handler entry to its end (late entry because thread mode held the
  lock is not counted). It trips (`kiseki_fw_support::tick_guard`), moving
  or not, on 8 ticks in a row costing >= 7/8 of the period (G0 burst 700
  device ticks, 0.8 ms of overload; H723 350), or when 64 consecutive
  bodies cost >= 7/8 of the wall time they span (alternating long and
  short ticks); thread mode keeps about 1/8 of the core per 64 ticks (6.4
  ms on the G0 burst build, 3.2 ms on the H723) (less the uncounted exception entry and exit,
  1-1.5 % of the period: about 11 %). On a trip: heater, PWM output, driver and STEP pins
  forced safe by register writes, then `TickOverrun` (`System`,
  `Shutdown`, detail = cost) latched in fw-core for good (`ClearFault`
  clears nothing until reset: motion, enables, heating and configuration
  refused with `Faulted`), and
  from then on the interrupt only counts ticks and re-forces the safe
  levels, so USB, identify, the fault report and `kiseki/bootloader/enter`
  keep working; the status LED shows three flashes. A single
  tick that never returns is not caught (no second interrupt); the IWDG,
  when on, resets then. Before this guard the idle tick measured 443
  device ticks max (hardware test 17, ksk-sta8: USB never enumerated);
  after ksk-2823 (idle early-outs, flash prefetch on, see below) it is
  unmeasured (hardware test 148).
* Idle tick cost: fw-core skips empty probe, group and sensor slots by
  reference (no struct copies), the probe batch interval is computed once,
  the heater/PWM output PWM uses a subtraction (remainder only after a gap longer
  than a period), a latched `SupervisorLost` adds no per-tick work, the
  step output does nothing without buffered steps. The G0 turns flash
  prefetch on (FLASH_ACR.PRFTEN; embassy leaves it off) and logs
  FLASH_ACR at boot. TIM2 is frozen while a debug probe halts the core
  (both chips), so a halt no longer shows as tick cost (the 420 087 254
  `tick_cost_max` of hardware test 17).
* Everything M and H send (replies to forwarded requests, Triggered,
  GroupStopped, faults, thermal reports, Credits, sensor batches) goes into
  fw-core's transmit ring; the `link_work` thread-mode task (`motion.rs`,
  site `link-work`), woken by the motion interrupt, pumps it into `TX`
  (`LinkCtx::pump`, which numbers the topics), with fault records and H's
  messages. The status log's per-site line now gives how long each
  thread-mode site held the link lock (it no longer delays SysTick).
* `--features bench-stream`: a **bench measurement image** (see "Bench
  image" below): driver enables never driven, no driver bus, no heaters
  or PWM outputs; streams run with real STEP/DIR writes so `ks-device bench
  stream` can measure the motion tick with motors streaming. Not run on
  hardware (test 163).
* `kiseki/system/timing` (bench image only; other images answer
  `NotMeasured`, which keeps the 128 KiB EBB36 CAN image within flash): the 10 s log's tick statistics
  (whole tick, fast path, chores, entry lateness, lock holds, overruns,
  guard) for the host, in a window of their own (`hal::Window`; the tick
  records exactly as before, thread mode folds its maxima into the log's
  and the host's windows).
* `--features tick-profile`: per-phase max and typical cost of the tick
  (entry, m-intake, pins, motion, groups, h-intake, reports, chore,
  statistics; TIM2, 125 ns; per-chore costs are in the always-on split
  line) in the log every 10 s, through
  fw-core's `Clock::mark` hook (a no-op otherwise).
* Several STEP ports (`docs/motion.md`, "Several GPIO ports"): the slots
  write one BSRR per port that has a pulse; the build derives the step
  limit from the chip and the number of STEP ports
  (`board::MAX_STEPS_PER_TICK`, logged at boot and reported in identify):
  G0B1 one port only, 25 per tick (a multi-port G0 board is refused;
  25 is known too high for several motors together, hardware test #73);
  H723 20 / 19 / 17 / 16 for 1 / 2 / 3 / 4 ports (Octopus: 16 = 320 000
  steps/s per motor; upper-end estimates until hardware test 118).
  `unused-motors "MOTOR7,..."` makes named steppers inert slots:
  every motor keeps its board-file index, an unused one has ENABLE held
  inactive and STEP/DIR untouched, the device reports it in
  `Capabilities::unavailable_motors`, fw-core refuses every request to it
  (`Unavailable`), and host bring-up refuses a config that uses it.
  `cargo fw build --config <printer.kdl>` leaves every motor no stepper uses unused
  (user decision 2026-12-08; not in board mode). With every motor unused
  the image has no step path: `tick-in-ram` then places only SysTick and
  the segment functions, the image carries `__kiseki_no_motors` for
  `check-tick-code.sh`.
* Driver table:
  `socket-modules "M1=tmc2209,M3=tmc5160,M5=tmc2209@1"` names the
  register-bus modules in the board's sockets (board motor order, address
  0 left out; `cargo fw` derives it from the steppers' `driver`
  lines). build.rs resolves the board's soldered drivers and these modules
  into one entry per motor (`kiseki_fw_support::tables::driver_table`):
  chip, address and route (`Uart`: the G0's UART driver bus, `Line`: the
  motor's own line, H7, F4, the F103 high-density parts, and on the
  F103CB one on PA12, `Spi`: the image's SPI bus, chip select the
  soldered `cs=` or the socket's comm pin; F1 only on a bit-banged bus),
  rendered as `board::DRIVER` and `board::DRIVER_ROUTE`. It refuses a
  module on a motor that is no socket, on a socket without a line, on an
  unused motor, a `tmc5160` module whose socket's bus is not the image's
  `spi-bus`, and modules out of board order. The firmware runs
  every driver job in one task (`src/drivers.rs`, slice 2): the job's
  motor is looked up in `DRIVER_ROUTE` and the job runs on that
  transport, so any mix of UART bus, lines and SPI drivers builds and
  runs in one image. Each transport is built only when an entry uses it
  (`cfg(drivers)`, `cfg(driver_uart)`, `cfg(driver_lines)`,
  `cfg(driver_spi)`, `cfg(driver_spi_hw)`): an Octopus or Manta image
  without socket modules has no line hardware (TIM6, TIM7, DMA2 stay
  free) and no driver SPI bus (a declared bus is then only opened,
  `src/spi_open.rs`). Pins from boot (right after the power outputs are
  held): an SPI entry's chip select (a soldered `cs=` or a socket
  module's comm pin) push-pull high, a line input with pull-up, every comm
  pin without an entry (a socket with no module or a `plain` one, an
  unused motor's) input with pull-up or the state the `comm-pin-idle`
  option names (`pull-down`, `float`, `low`, `high`; `untouched` pins are
  not taken: `drivers::idle_*`, `idle_comm_pins!`; a board file with `pull-up-ohm` on the line refuses `low` and `pull-down`), an unused soldered SPI driver's chip
  select push-pull high while its bus is selected (user decisions
  2026-12-08). `StepOutput::driver` reads `board::DRIVER`, so every
  entry's motor is gated from boot until the host configured it (slice 3:
  no `kiseki/driver/attach`, no unattached state).
* ENABLE: every driver starts released (pins inactive from init); only
  `kiseki/motor/enable` energises one (fw-core calls
  `StepOutput::set_enabled`). Halt and `StopMotion` faults keep the drivers
  enabled; a stream start on a released motor is refused (`MotorDisabled`).
  Panic and the reboot into Katapult release all.
* Driver register bus (`kiseki/driver/reg`, `driver_bus.rs`): built when the
  driver table routes a TMC2209 to the board's `uart-bus`
  (`cfg(driver_uart)`). SKR: USART4,
  TX PC10 / RX PC11, full duplex at 115200 baud; the MCU reads back its own
  bytes (the line is shared through resistors) and checks them, then the
  reply. One transaction at a time in the one driver task (`drivers.rs`):
  the job is taken and finished under the link lock, the UART I/O runs
  without it. Datagram
  codec: `kiseki_fw_core::tmc_uart`. Facts and citations: `docs/tmc2209.md`.
  The drivers answer only with motor power (VM) on. If the UART cannot be
  configured every driver request is answered with `Bus`. A USB session
  change cancels a pending or running driver job (no stale reply).
* Configuration gate (protocol 8, fw-core): after every boot a motor with a
  TMC2209 refuses enable and streams until the host has configured it
  (`ks-device driver setup <motor> --current A`, which needs VM on).
  Register writes are refused while the motor is enabled or moving.
* **Hazard:** enabled drivers stay energised until `motor disable`; closing
  the host or a new USB session does not release them (bean blt-pqc3).
* Pins (`kiseki/pin/toggle`): only spare header pins named at build time
  with `spare-pins "IO.1,EXP1.3"` (header signal pins not used
  on-board; not covered by the board hash), in that order from index 0. **A
  default image has no pins** (`pins: 0`, `pin_schedule_depth: 0`;
  `kiseki/pin/toggle` is compiled out and answered as an unknown key,
  `WireError::UnknownKey`; with spare pins a pin index past them is
  `NoSuchPin`). The
  status LED (and any other `led`), heaters, PWM outputs and `output`s (PS-ON) are
  never exposed. No schedule slots without spare pins, 8 with. A toggle fires at the first motion tick at or
  after its tick, so 0..one motion tick late (100 us G0 burst, 200 us G0 timed, 50 us H723; compare-channel timing: bean blt-ek1u).
* Power outputs: every `heater` and `pwm-output` (SKR: HB PC9, HE0 PC8, FAN0 PC6,
  FAN1 PC7, FAN2 PB15) is driven to its inactive level as the first thing
  after `embassy_stm32::init` and held there; never exposed. `output`s (SKR:
  PS-ON PC13, a generic output intended to drive an external PSU; its
  polarity comes from the printer config, not the board) are configured as
  inputs without pull (hi-Z): undriven until a config assigns them
  (config-named outputs are later work). Between reset and that line every
  pin is in its reset state (hi-Z, floating); what the board does then is
  hardware test #20. This window recurs after every watchdog reset.
* Inputs (`Pins::read_input`, trigger conditions): board `input`s in order
  (SKR: 0 X-STOP PC0, 1 Y-STOP PC1, 2 Z-STOP PC2, 3 E0-STOP PC15,
  4 PWR-DET PC12, 5 SD-DET PC3), MCU pull off, read as the electrical level
  (the host's condition picks the active level). fw-core checks armed
  triggers in the fast path of `Device::tick` right after the motion
  samples, i.e. in the SysTick interrupt every motion tick.
* Panic: `src/panic.rs` (replaces panic-probe) masks interrupts, forces
  enables/STEP/heaters/PWM outputs inactive with direct GPIO writes, lights the
  status LED, logs the panic over defmt and executes `udf` (probe-rs
  reports it); the HardFault handler spins and the watchdog resets the chip
  about 0.5 s later. `--features panic-test` builds an image that panics
  0.1 s after a driver is enabled (hardware test #22 only).
* Independent watchdog (IWDG, `src/status.rs`). **On in every image**,
  whatever the bootloader (user decision 2026-12-03). Software cannot stop
  a started IWDG (RM0444 §28.3.1); Kiseki never jumps into Katapult but
  resets into it, and that reset stops the watchdog on the SKR Mini E3
  V3.0 (hardware test #45); the EBB36 (#88) and the Octopus H723 (#110)
  are not measured. On a board where it did not, Katapult would be reset
  after 0.5 s and could not flash; recovery: power
  cycle, then enter Katapult before Kiseki starts (bootloader button, or
  one reset press inside Katapult's double-reset window after power-on),
  flash a `watchdog "off"` image; a double press without the power
  cycle does not help; SWD as the last resort (`docs/katapult-interface.md`,
  hardware test #45). `watchdog "off"` (`firmware { watchdog #false }`)
  opts out for bench work, with a build warning. Started by
  register writes before `embassy_stm32::init`, so a hang during init (e.g.
  a dead HSE: embassy waits for it without a timeout) resets too. Timeout
  500 ms, fed every
  50 ms by the supervisor task (thread mode) **only if the SysTick motion
  interrupt ran since the previous feed**. So an executor hang (a spinning
  task, a stuck critical section), a dead motion interrupt, a dead Embassy
  time driver, a panic or any HardFault all end in a reset; long
  operations (driver UART, USB enumeration) are `await`s and do not
  block the feed. The IWDG is frozen while a debug probe halts the core
  (DBGMCU), so breakpoints do not reset the chip. `--features watchdog-test` builds an image whose executor hangs 10 s
  after boot (hardware test #44 only).
* Reset cause: RCC_CSR flags read and cleared at boot, logged
  (`reset cause ...`) and reported by `kiseki/system/info`;
  `ks-device identify` prints them and warns after a watchdog reset.
* There is no enable-to-first-step delay in the firmware: the host waits
  its settle time (`kiseki_host::tmc2209::ENABLE_SETTLE`) after the enable
  before the first step (hardware test 26).
* Sensors: none yet; `kiseki/sensor/cfg` is compiled out and answered as an
  unknown key (`UnknownKey`). The TMC2209s must be configured by the
  host (`ks-device driver setup <motor> --current A`) before a motor moves
  properly: VREF is unconnected on the SKR, so the power-up default current
  is undefined.
* Status LED (firmware-owned, never a host pin). The plain slow blink
  (1 s on / 1 s off) means normal operation; every other pattern, the fast
  blink included, means an irregular state. "N flashes" are 100 ms on,
  100 ms apart, then 1 s dark:

  | pattern | meaning |
  |---|---|
  | slow blink, 1 s on / 1 s off | host connected (port open and the host spoke within the host-loss timeout) |
  | 2 flashes | running, no host |
  | 3 flashes | motion tick overrun guard tripped (`TickOverrun`, until reset); wins over the others |
  | 5 flashes | a boot check failed (`BootCheck`, until reset: crystal, TIM2 clock, USB supply); wins over the others but the guard (PROPOSED) |
  | 4 flashes | interrupt priorities wrong (`InterruptPriority`, until reset); wins over the others but the guard and a boot check (PROPOSED) |
  | fast blink, 100 ms on / 100 ms off | fault latched (`clear-fault`); wins over "host connected" and "no host" |
  | steady on | panic; the watchdog resets ~0.5 s later (a board whose `led` has `normal="steady"`, the Sovol Zero's chamber light, shows this in normal operation too, so a panic or a hang, which freezes the LED on, looks like normal until the watchdog resets) |
  | frozen (on or off, not changing) | hang; the watchdog resets ~0.5 s later |
  | off | rebooting into the bootloader |

  A board whose status LED is a light sets `normal="steady"` on its `led`
  (`docs/board-definition.md`): "host connected" is then steady on instead of
  the slow blink; the other patterns are unchanged. Only the status LED
  (the `led` named `STATUS`, else the first) may carry it; on another `led`
  the board file is refused. A `status-pin` build option replaces the board's
  LED, so `normal=` does not apply and that image blinks normally.

  A board may have no status LED: with no `led` and no `status-pin` the
  image drives no pin and no pattern is shown (the supervisor, the watchdog
  and the panic and bootloader-entry paths run the same). `status-pin` names
  a pin for such a board; it also overrides a board `led` (EBB36: the LED is on SWDIO PA13, so a build
  with `status-pin "PB9"` keeps SWD and RTT usable). With a CAN link
  "host connected" means: a node id is assigned and the host spoke within
  the host-loss timeout.
  Every 10 s the log reports the longest and the typical
  motion tick (`motion tick cost max N typical T device ticks (period 800)` on a G0 burst image). defmt
  logs over RTT (the firmware's own logger, see "Logging" below; no
  `panic-probe`). The Embassy time driver uses TIM4 (G0B1, shared vector `TIM3_TIM4`) or TIM3 (H723) at 1 MHz
  (embassy-time `tick-hz-1_000_000`), independent of the device tick.

## Build

Every image is built with `cargo fw`, from the repository root (user
decision 2026-12-08; "The build tool" below, `docs/user/04-building-firmware.md`):

```sh
cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main   # the image for a printer config's device
cargo fw build --board btt-skr-mini-e3-v3.0                              # a board on its own (board mode)
cargo fw build --board configs/boards/other.board.kdl                    # another board file (path from where you are)
cargo fw build --board btt-ebb36-v1.2                                    # EBB36 CAN V1.2 toolhead, CAN link, 1 Mbit/s, logging off
cargo fw build --board btt-ebb36-v1.2 --config-node 'link "usb"'         # EBB36 on its USB-C port (bench)
cargo fw build --board btt-ebb36-v1.2 --config-node 'link "can" interface="can0" bitrate=500000'
cargo fw build --board btt-ebb36-v1.2 --config-node 'firmware { log #true; }'   # EBB36 with logging (debug image, "Logging on or off")
cargo fw build --board btt-octopus-v1.1-h723                             # Octopus V1.1 H723 (STM32H723ZE), USB
cargo fw build --board btt-manta-m8p-v2.0                                # Manta M8P V2.0 (STM32H723ZE), USB
cargo fw build --board sovol-zero-main                                   # Sovol Zero main board (STM32H750VB), USB
cargo fw build --board btt-manta-m8p-v2.0 --config-node 'bridge "can" interface="can0"'   # also the host's CAN adapter ("CAN bridge")
cargo fw build --test-config fw/test-configs/zero-toolhead-spi2.kdl                    # a test config (below)
cargo fw plan --test-config fw/test-configs/skr-precise-ring.kdl                                  # resolve and print, build nothing
```

The tool picks the crate, the target, the chip feature (a board file whose
`mcu` is `STM32G0B1RC` builds with `stm32g0b1rc`), the cargo profile
(`release-small` for 128 KiB boards, see "Size") and `DEFMT_LOG` itself;
`cargo fw plan` names them and the ELF:
`fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32` (G0),
`fw/target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32` (G0, 128 KiB
boards), `fw/target/thumbv7em-none-eabihf/release/kiseki-fw-stm32` (H7),
`fw/target/thumbv7m-none-eabi/release/kiseki-fw-stm32` (F1),
`fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp` (RP2040; `--out DIR`
also writes the UF2). `--out DIR` copies the image.

Targets: `rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi`.

A bare `cargo build` in `fw/` fails at once ("no build options: firmware
images are built with `cargo fw`"): there is no default board, the
firmware crates have no default features and `fw/.cargo/config.toml` has no
per-chip aliases or runners. It keeps `[build] target`, the rustc wrapper and
`[env] DEFMT_LOG` for rust-analyzer and `fw/step-time-bench`.

**Every image** (what a CI run builds): the test configs in
`fw/test-configs/` (the normal set) and `fw/test-configs/full/` (every
variation), each a `test-build` header (board or printer config and device,
`clippy`, `tick-code`, `features`, `set`) and the config nodes of one image.
`cargo fw plan --test-config <file>` shows the checks it asks for (`test:`) and
the equivalent command (`same as:`).

```sh
scripts/check-fw.sh                       # the normal set: one image per chip family and feature, clippy, the tick-code guard, fw-support tests
scripts/check-fw.sh full                  # also every variation
scripts/check-fw.sh skr-precise-ring eddy-usb         # only these test configs
scripts/check-fw.sh --out /tmp/images     # keep the images
```

Device-instance choices (a firmware image is built for one device instance;
see "Choosing a link" in `docs/board-definition.md`) are config nodes on the
device (a printer config, `--config-node` in board mode, or a test config's
body); `cargo fw` writes them to the options file `build.rs` reads:

| option | config node | default | meaning |
|---|---|---|---|
| `board` | the device's board; `<board-id> --board`; `test-build board=` | none (required) | board id (`btt-ebb36-v1.2` = `configs/boards/btt-ebb36-v1.2.board.kdl`) or board file path |
| `link` | `link "usb"` | first `link` in the board file | link to build: `usb`, `can` or `uart` (one link per image; `uart` on the STM32F4 only, other families fail the build) |
| `bootloader` | `bootloader "none"`, `bootloader "katapult" offset=0x2000` | board file | `none` or `<kind>@<offset>`, e.g. `sd-card@0x2000`, `katapult@0x2000` |
| `flash-kib` | `flash-kib 256` | board file | total flash in KiB (an RC part: `flash-kib 256`) |
| `can-bitrate` | `link "can" ... bitrate=500000` | `1000000` | CAN bit rate for CAN links (10000..=1000000); must be hit exactly with 8..25 quanta per bit from the CAN clock: the crystal on the G0 (8 MHz: 1000000, 800000, 500000, 250000, 125000, ...), 36 MHz on the F103 and F4 (1000000, 800000, 500000, 250000, 125000, ...); others fail the build; must match `ip link set <if> type can bitrate ...` |
| `uart-baud` | `link "uart" ... baud=1000000` | `250000` | baud rate of a UART link (8N1, no flow control); the USART's clock must hit it within 1 % (`kiseki_fw_support::uart_link::check_baud`; the F4's 72 MHz USART1 and USART6 are exact at 72 MHz / n: 250000, 500000, 1000000, 1500000, ...), else the build fails; the host opens the port at the same rate |
| `device-id` | `link "usb" id="eddy"` | derived from the MCU UID (12 base-32 characters) | device id: USB serial number and identify; 1 to 20 of `a-z 0-9 -` (checked); for boards whose UID is unusable or for readable names |
| `device-id-suffix` | `link ... id="tool-0000" id-suffix="chip"` | none | `chip`: `device-id` is a prefix (at most 15 characters) and the id is `<prefix>-xxxx`, `xxxx` the first 4 hex digits of the chip's Katapult CAN UUID (`-none` on a chip without a usable unique id: none, or all 0x00 / all 0xFF bytes, as an RP2040 whose flash unique id cannot be read): one image for identical boards (`docs/config.md`) |
| `status-pin` | `firmware { status-pin "PB9" }` | board's status `led` (named `STATUS`, else the first), else none | status LED pin instead of the board's `led` (or for a board without one, which otherwise has no status LED); must not be a pin used on-board (checked like spare pins) |
| `spare-pins` | `firmware { spare-pins "IO.1" "EXP1.3" }` | none | header pins exposed as toggle pins 0, 1, ... (the only host pins) |
| `watchdog` | `firmware { watchdog #false }` | `on` (every bootloader) | independent watchdog (see Status); `off` is for bench work and does not heat |
| `log` | `firmware { log #true }` | `off` at 128 KiB flash or less after the bootloader offset, `on` above (always stated, so it is in the build hash) | defmt logging over RTT; the tool sets `DEFMT_LOG` to match. See "Logging on or off" |

The other options (`i2c-bus`, `spi-bus`, `accelerometer`, `load-cell`, `can-bridge`,
`step-output`, `tick-in-ram`, `unused-motors`, `motor-groups`,
`socket-modules`, `comm-pin-idle`, `hardware-pwm`, `neopixel`, `heat-without-watchdog`) are described in their
sections below, and the bench options (`test-pwm-outputs`, `test-neopixel`,
`boot-marker`, `step-mirror`, `steps-per-tick-limit`, `motors-only`,
`allow-placeholder`, `opt-level`, `size-budget-pct`) are `--set name=value` (or `set "name"
"value"` in a test config).

### Build options file (`KISEKI_FW_BUILD_OPTIONS`)

Both `build.rs` files read every option through `kiseki_board::build_options::BuildOptions`
(`crates/kiseki-board/src/build_options.rs`) from one source, the options
file `KISEKI_FW_BUILD_OPTIONS` names (`cargo fw` writes it under
`fw/target/kiseki-build/` and sets the variable; a relative path is resolved
against `fw/`): KDL, one node per option, one string or integer argument:

```kdl
board "btt-ebb36-v1.2"
i2c-bus "I2C.3,I2C.4"
flash-kib 128
```

The first thing both build scripts do is read it: no file (a bare `cargo
build`) is an error naming `cargo fw`. The former per-option
variables (`KISEKI_LINK`, `KISEKI_STEP_OUTPUT`, ...) are no longer read:
they are ignored, with no message (user decision 2026-12-14, K-775; they
were refused with their config node from 2026-12-08). Other `KISEKI_*`
variables (`KISEKI_VCAN`, `KISEKI_REMOTE_HOST`) are not build options. The
file is strict (unknown option with a did-you-mean, duplicate, missing or
extra argument, with line and column). The build reruns when the file changes. A bare integer is accepted only for the numeric
options (`flash-kib`, `can-bitrate`, `heat-without-watchdog`, `steps-per-tick-limit`,
`allow-placeholder`, `size-budget-pct`); every other option takes a quoted
string (`device-id "0123456789ab"`), and a bare number there is an error that
says so. Before the variables were removed, the images from the file and from the
variables were measured byte-identical for the default SKR, the SKR with
the probe options, the SKR timed bench image, EBB36 (CAN, USB, probe), the
Octopus H723 and the RP2040. `cargo fw options-file PATH --test-config FILE` writes a
file without building (`fw/rust-analyzer.options.kdl`, below).

### Editor (rust-analyzer)

rust-analyzer runs cargo and the build scripts in `fw/` itself, so it needs
an options file, the chip feature, the target and `DEFMT_LOG`. The
checked-in `fw/rust-analyzer.toml` gives them for one image, the test
config it names (`test-configs/skr-i2c-exp1-4.kdl`: G0, USB, I2C), with the
checked-in options file `fw/rust-analyzer.options.kdl` (no machine paths;
`KISEKI_FW_BUILD_OPTIONS` may be relative, it is resolved against `fw/`).
After a change to that test config or to the build options, regenerate it
from the top directory:

```sh
cargo fw options-file fw/rust-analyzer.options.kdl --test-config fw/test-configs/skr-i2c-exp1-4.kdl
```

The test `rust_analyzer_view_is_current` (`kiseki-fwbuild`) fails until the
two files agree with the test config. The view checks one package
(`check.workspace = false`, `cargo.allTargets = false`, a
`buildScripts.overrideCommand` with `-p kiseki-fw-stm32 -p
kiseki-fw-support`): `cargo check --workspace` in `fw/` fails (the STM32
and RP2040 crates' dependencies unify into a conflicting `critical-section`
feature set), and the no_std binaries have no test target. One chip family
at a time: for the RP2040 crate, point the file at
`test-configs/eddy-usb.kdl` (feature `rp2040`, `-p kiseki-fw-rp`) and
regenerate.

Not verified: whether the rust-analyzer in your editor reads
`rust-analyzer.toml` (its manual calls that support work in progress). If
it does not, put the same keys in the editor's rust-analyzer settings,
prefixed `rust-analyzer.` (`rust-analyzer.cargo.target`,
`rust-analyzer.cargo.features`, `rust-analyzer.cargo.allTargets`,
`rust-analyzer.cargo.extraEnv`, `rust-analyzer.cargo.buildScripts.overrideCommand`,
`rust-analyzer.check.command`, `rust-analyzer.check.workspace`), with the
editor opened on `fw/` (the relative options path is resolved against
`fw/` either way).

### The build tool (`cargo fw`)

**Build hash, features and the config check** (slice 4 and its fix round): the
`BOARD_HASH` a build script writes folds in the board, the link, the firmware
options (canonical values: spacing, offsets, defaults stated or not) and the
sorted names of the cargo features other than the chip's, then a term for each
bench option that changes the image (`test-pwm-outputs`, `test-neopixel`,
`steps-per-tick-limit`, `step-mirror`, `boot-marker`, `motors-only`;
`BuildOptions::image_build_hash`, the function `cargo fw` computes the
hash it expects with). A printer config's bring-up accepts only the hash
`cargo fw build --config <config> --device D` gives (no features, no `--set`), so
`--features watchdog-test|panic-test|stack-overflow-test|bench-stream|tick-profile|driver-bus-probe` images (any feature) and
every image built with one of those bench options are refused by a config. To run a config against such an image on purpose, use
`ks-printer ... --allow-firmware-mismatch` (a WARNING with both hashes). `cargo fw build --config <config> --board-dir DIR` / `--include-dir DIR` add search
directories for boards and includes as `ks-printer` does. An image
built in board mode or from a test config matches a config only when its
options (and no extra features) equal the config's derived ones.

**From a printer config** (slice 3): `cargo fw build --config configs/printers/<x>.kdl --device <name>`
derives every option from the config's device (board, link, bootloader, flash-kib, the
`link id=` as the baked device id, CAN bit rate, the eddy probe bus, clock and pull-ups
only when the probe is on this device, the LED driver only when a `neopixel` is on it,
`heat-without-watchdog` and the `firmware { }` node: `docs/config.md`,
`docs/user/04-building-firmware.md`). `--config-node` is refused there; `--set`,
`--features` work with every subcommand, `--out` with `build`, `flash` and `debug-run`;
`cargo fw plan` names the config line of each option. The tool reads only the devices, the eddy probe bus and the `neopixel` nodes of the
config, so a config with PLACEHOLDERs elsewhere builds. The board-dependent checks of the
`firmware` node run with this crate's own `kiseki_fw_support::tables` functions. Measured
byte-identical (when the direct `fw/` builds still existed) to the direct builds with the
equivalent variables (same checkout path and target directory; table in
the slice 3 notes). The
EBB36 CAN image of `trident-manta-ebb36.kdl` `tool` (baked id, logging off) is 88 648
bytes of flash (text 88 480 + data 168; 72.1 % of its 120 KiB window; 2026-12-05).

**For a board** (board mode): a printer config
made in memory (one device `main` on the board, its first link) plus the
`--config-node` layers, then the printer-config path above; `cargo fw plan` shows the config made.

From the repository root (the root `.cargo/config.toml` aliases
`fw` to `run -q -p kiseki-fwbuild --`; the alias
needs the root workspace, so from a subdirectory of the root workspace it
works (give paths relative to where you are) and from `fw/` it does not:
cargo looks for the tool in the `fw/` workspace):

```sh
cargo fw build --board configs/boards/btt-skr-mini-e3-v3.0.board.kdl    # or the board id
cargo fw build --board btt-ebb36-v1.2 --config-node 'link "usb"'
cargo fw plan --board btt-octopus-v1.1-h723                            # resolve, print, build nothing
cargo fw build --board btt-eddy-usb --out /tmp/images                   # also writes the UF2
```

**Which tree** (K-722): the tool builds the `fw/` and reads the
`configs/boards/` of one tree. When the directory above its own binary
holds `fw/Cargo.toml` and `configs/` (a release package from
`scripts/build-release-package.sh`: `kiseki/bin/ks-fw` beside `kiseki/fw/`
and `kiseki/configs/`), that is the tree; otherwise it is the checkout the
tool was compiled in (`cargo fw` and a `target/*/ks-fw`, which have no
`fw/` beside their directory). A deploy, whose `fw/` holds images, builds
nothing. `plan::tree_root`. The package
carries the host crates `fw/` uses by path under `crates/` and the root `Cargo.toml`
(they inherit their package fields from it), and by default `fw/vendor/`
with the source replacement in the package root's `.cargo/config.toml`
(`directory = "fw/vendor"`, relative to the package root; cargo reads it
as an ancestor's config; K-785: `fw/` stays file for file the checkout's,
so the source id below is the same vendored or not), so it
builds offline (`docs/user/01-getting-started.md`, "Installing from a
release package"). An image built from a vendored package has the same
code as the checkout's but not the same bytes: panic locations in the
vendored crates read `/kiseki/fw/vendor/...` instead of
`/cargo/registry/src/...` (the SKR Mini E3 image of `deadender.kdl` `main`
was 752 bytes smaller, 2026-12-13); a `--no-vendor` package's image has
the checkout's size.

**Subcommands** (user decision 2026-12-14; `print` renamed `plan` and
`run` renamed `debug-run` by K-762, the old names refused with the new
one; `plan`, `clippy`, `options-file` and `debug-run` hidden from the
help, which lists `build`, `flash` and `source-id`): `build`, `plan`, `clippy`,
`flash`, `debug-run`, `options-file PATH`, and `source-id [--files]`
(K-785: the firmware source id below; `--files` adds one `<sha256>
<path>` line per file, to diff two machines); each but `source-id` takes the INPUT flag (`--config FILE`, `--board ID` or `--test-config FILE`; no positional INPUT since K-775), the mode
flags and `--features`/`--set`, and only its own flags besides (`--out` on
`build`, `flash`, `debug-run`; `--dry-run`, `--elf`, `--force-rebuild` and the
flash flags on `flash` and `debug-run`; the other flash methods' flags on
`flash` only). A flag of another subcommand, or one of the former
`--flash`/`--run`/`--print`/`--clippy`/`--options-file`, is clap's
unknown argument. The checkout's alias is `cargo fw` (`build-fw` and
`build-firmware` are gone).

**Saved builds** (release package only, user decisions 2026-12-14): a
`ks-fw` that found its tree beside its binary (`plan::package_root`, the
same test as the tree above) and a `RELEASE` with `id` and `built` lines
saves every image it builds (`build`, `flash`, `debug-run`; not `clippy`) as
`$KISEKI_DATA/firmware-builds/<YYYYMMDD>-<id>/<board>-<device>-<build
hash, 16 hex>.elf` (the data directory, `kiseki_config::data_dir`:
`$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki`,
user decision 2026-12-15; and `.uf2` for the RP2040; board mode's device is `main`), with
`<same stem>.key` beside it (`saved.rs`). `YYYYMMDD` is the package's
build date (UTC, RELEASE's `built`), so the directories sort by age and a
new release starts an empty directory. The key (format
2 since K-785) is everything that
goes into the image, since the build hash leaves out the device id and
most bench options (K-737 finding 2): `source <firmware source id>`,
board, one `board-file <name> <length> <FNV-64>` line per file of the
board's `based-on` chain (`kiseki_board::Board::files`, the files the
build script loads; one line for the merged board when its base comes
from the board search, `docs/board-definition.md`), device, build hash, target, crate, profile, each
cargo argument (features, `--config` opt-level), `DEFMT_LOG`,
`frame-check`, and each line of the options file; then `info` lines that
are not compared (`info rustc <version>`, `info built-on <host triple>`
from `rustc -vV` run in `fw/`, `info release <RELEASE id>`; the toolchain
is not in the key, user decision 2026-12-14); then one `file <ext>
<length> <FNV-64>` line per saved file. The **firmware source id**
(`source.rs`, computed by `ks-fw` each run that saves or looks up, about
0.1 s for this tree's 258 files) is SHA-256 over the root `Cargo.toml`,
every file under `fw/` but `fw/target/`, `fw/target-*/`, `fw/vendor/`,
`fw/*.bin` and `*.rs.bk`, and every file under `crates/<dir>/` (but its
`target/`) for each path package of `fw/Cargo.lock` that is not a member
of `fw/` (`<dir>` is found by the `Cargo.toml` naming the package; a
package found nowhere is an error); in a checkout the files on disk
count, so an untracked or ignored file under `fw/` (an editor's `*.swp`)
changes the id (a miss, never a false hit), and a link that does not
resolve is left out; sorted by path, each fed as `path \0 length \0 bytes`. A
checkout and an unpacked package of one source have one id (checked by
hand on a real vendored and an unvendored package, 2026-12-15). A key of
format 1 (the RELEASE text) is a miss ("saved by a ks-fw with key format
1"), rebuilt. Save checks that the
ELF carries the plan's build hash (another build in the package may have
replaced the shared target file; then nothing is saved), removes the old
key, writes each file to a per-process temporary name and renames it, and
writes the key last. A hit needs the key's lines equal up to its first
`info` or `file` line (a miss names the first that differs: another
source id, a board file, an option), every listed file of its length and
digest, and the ELF's own build hash equal to the plan's,
so a cut-short save, two interleaved saves or a damaged file are misses,
never a wrong pair (and `check_prebuilt` never sees a config-hash-only
difference on a saved image). `flash` and `debug-run` without `--elf` first plan
without asking cargo for the target directory (the key leaves out the
options file's path, which depends on it) and look up: a hit prints
`using saved image firmware-builds/... (built with rustc <version> on <host>)`,
copies the files to `--out DIR` if given,
and goes the `--elf` way (`plan::into_prebuilt`, the identity check of
`flash::check_elf`, no cargo); a stale file is named in a warning and
rebuilt; nothing there builds. After a build the image is saved; a failed
save is a warning and the flash goes on. `--force-rebuild` always builds
and replaces the saved files; with `--elf` it is refused (clap).
`--dry-run` prints `saved: ...` (whether a saved image would be used, or
which file a build would write). A package without a readable RELEASE
saves nothing (a warning). A checkout saves nothing. Nothing removes old
saved images; removing any `firmware-builds/` directory is safe. An edit of the
package's own `fw/` or crates changes the source id: a miss, rebuilt.
Not covered: another compiler (not in the key: an image of the same
source and options built by another rustc is a hit), cargo configuration
outside the tree (`$CARGO_HOME/config.toml`, a `.cargo/config.toml`
above the tree: `run::cargo_configs_outside`; recorded as `info
cargo-config <path>` lines, not compared), and two concurrent
builds in one package still share
the target directory as before (a save of the other build's ELF is refused or, for
the same build hash, a miss on the next lookup). On a hit, `--out DIR`
copies the saved ELF and makes the UF2 again from it (`kiseki-uf2` is
outside the source id, so a saved `.uf2` may come from another `ks-fw`).

**Built on another machine** (K-786; user guide: `docs/user/05-flashing.md` "Building on another
machine"). `ks-fw build-request [--config ...] --out FILE` plans every
device (no cargo, `target_dir: None`) and writes the **request zip**
(`bundle.rs`): first entry `KISEKI-BUILD-REQUEST` (`kiseki build request
1`, `source`, `release` (`checkout` from a checkout), `config` (file
name), one `request <stem> <device>` and one `skipped <device> <why>` line
per device), `requests/<stem>.key` (the key up to its last compared line,
`saved::key`) and `boards/<FNV-64>/<name>` for every file of every
device's `based-on` chain. `ks-fw build <zip> --out FILE` takes the one
positional that starts as a zip and holds that manifest (nothing else may
name what to build): source id equal to this tree's (else refused, both
ids named, before cargo), board files written (only when changed) to
`<target>/kiseki-build/request-boards/<source, 16 hex>-<FNV-64 of the
board-file lines>/<name>`, the options of the key parsed with `board`
pointing at that copy, features from the `--features` cargo argument,
`plan::assemble`, and the key of that plan equal to the request's but the
`option board` line (`remote::plan_request`); then every device built and
its files read right after its build; the **images zip** (`KISEKI-IMAGES`:
`kiseki images 1`, `source`, `release`, `image <stem>` lines; `<stem>.key`
= the request's key, `info` lines, `file` lines; `<stem>.elf`, `.uf2`) is
written only when every device built. `ks-fw import <zip> [--origin
TEXT]` (package only) checks per image: key format 2 and its parts in
order (compared, `info`, `file`), `source` equal to the package's, stem
equal to `saved::stem_of` of its board, device and build hash, each
`file` line's length and digest, no file the key does not name, the ELF's
build hash; then `saved::store` (the same order as a save) with `info
imported <UTC>` and `info origin <TEXT>` appended; prints `stored: <stem>`
or `refused: <stem>: <why>`, exit 1 when any was refused. The reader
(`bundle::read`) never extracts by name; limits (request / images): file
4 / 128 MiB, entries 128 / 64, one entry 256 KiB / 16 MiB and all 8 / 128
MiB counted while reading (and the crate's own check that an entry is no
larger than its header says), names of `[A-Za-z0-9._-]` segments of at
most 160 bytes, no `.`/`..`/empty segment, no `\`, no duplicate (also
ignoring ASCII case), regular files only (directory, symlink or other
Unix type refused), stored or deflate only, no encryption, CRC-32; every
entry named by the manifest and every named entry present. The writer
puts the manifest first, then the entries sorted, `.elf`/`.uf2`
deflated, fixed time and mode `0644`, and reads its own zip back under
the limits. Crate `zip` 9.9.0, `default-features = false`, `deflate`
(flate2 with zlib-rs, zopfli; pure Rust; `cargo check` passes for
`aarch64-unknown-linux-gnu` and `aarch64-apple-darwin`, 2026-12-15).
**`build --printer URL [--token TOKEN|PASSWORD] [--out FILE]`** (K-789,
proposal 6.4; `daemon.rs`): `GET /api/firmware/request` of the daemon
(K-788), the answer read with `bundle::read_bytes` and built by the same
`build_request` of `main.rs` that `build <zip>` runs (source compared
before cargo; any failure: "nothing was uploaded"); then one `PUT
/api/firmware/images` with a `Content-Length`, and the daemon's
`FirmwareImport` printed as `stored:`/`refused:` lines (exit 1 when any was
refused; any other status explained by `daemon::explain`). Plain HTTP/1.1
over `TcpStream`, `Connection: close`, socket timeouts (connect 10 s, each
read or write 90 s, the whole answer 120 s after the request is sent, the name lookup 10 s); `https://` refused; a host is a name or a bracketed IPv6 address (no zone, no whitespace); an interim `1xx` head is skipped, a malformed or repeated `Content-Length` refused; port 8780 by default; the token
`--token`, else `KISEKI_TOKEN`, through `kiseki_api::credential` (a
password hashed, 64 hex characters unchanged; K-920). `--out` keeps
a copy of the uploaded zip. No input flag (`--config`, `--device`, ...)
is taken with it.
**`build --use-remote-builder [--listen-port N]` and `remote-builder --printer
HOST[:PORT]`** (K-884; `listen.rs`, `main.rs`): the printer side makes
the request with `build-request`'s `make_request`, then a
`kiseki_httpd::serve` listener on `0.0.0.0:8781` serves the daemon's two
paths with its answer shapes (`kiseki_api` types), imports in-process
with `remote::import` (origin `remote builder <ip>`), and adds `POST
/api/firmware/failed` and the `Kiseki-Build-Session` header (16 hex
digits, random per run; checked on an upload that sends it, required on a
failure report). The main thread waits on the listener's events
(`kiseki_time::Monitor`) and ends at an import (or a panic in it, caught:
`500`) or a failure report; later requests get `503`. A body must arrive
within 60 s plus its size at 100 kB/s. The builder sends an unanswered
failure report again at each poll, without rebuilding. Upload bodies need a `Content-Length` (no chunked),
read into memory up to 128 MiB with the connection's 5 s per-read
timeout. The builder polls with `daemon::poll_request` (a refused
connection or a `503` is idle), builds each new session with
`build_request`, uploads with the session or sends the failure with
`daemon::report_failure`, and sleeps the poll interval (5 s; the hidden
`--poll-interval-ms` for tests) through `kiseki_time`. An answer without
a session (a daemon) ends it with exit 1.

**The daemon's firmware paths** (`crates/kiseki-printer/src/firmware.rs`;
user guide: `docs/user/05-flashing.md` "Through the daemon"). A daemon
run from a release package serves two paths on its HTTP port:

| path | what |
|---|---|
| `GET /api/firmware/request` | the request zip of the daemon's config file as it is on disk now, not the config the daemon has loaded |
| `PUT /api/firmware/images` | an images zip as the body, with a `Content-Length` or chunked, at most 128 MiB; stored as `ks-fw import` stores it |

Both take the same token or password as the rest of the API: none on
loopback without `--require-token`, and none at all with
`--disable-web-auth`. The daemon runs its package's own `ks-fw` for
both, with `KISEKI_DATA` set to its data directory, so the images land
where `ks-fw flash` with the same data directory finds them. The upload
answers:

| status | meaning |
|---|---|
| `200` | every image was stored: `{"stored": [...], "refused": [], "tool": {"exit": 0, "stderr": ""}}` |
| `422` | some image was refused; the others are stored. The body has the same shape |
| `400` | `ks-fw import` refused the zip whole; the body gives its exit status and standard error |
| `413` | the body passed 128 MiB, counted on the bytes received |
| `429` | another upload or request is being served; one at a time |
| `503` | the daemon is shutting down |
| `504` | `ks-fw` ran longer than 60 s (`TOOL_TIME_LIMIT`) and was stopped |
| `404` | code `unavailable`: the daemon does not run from a release package |

An upload is staged in `state/<printer>/firmware-upload/` in the data
directory and removed once `ks-fw` is done with it. Anything left there
is removed when the daemon starts. By hand, with `curl`, where `$TOKEN`
is a token or the password's hash (`docs/user/06-running-kiseki.md`
"Access"):

```sh
curl -H "Authorization: Bearer $TOKEN" -o req.zip http://printer:8780/api/firmware/request
ks-fw build req.zip --out images.zip
curl -H "Authorization: Bearer $TOKEN" -T images.zip http://printer:8780/api/firmware/images
```
**`flash` without cargo**: `flash` without `--device` plans every
device without asking cargo for the target directory and looks every
image up first; only on a miss is cargo asked. A miss (one device or
several) where no cargo can run (`$CARGO` names no file, or none on
`PATH`: `run::cargo_available`) is refused in a package before anything
is touched, naming each device and why, with the three commands above.

It loads the board, refuses a `simulated #true` board, takes crate, target,
chip feature and profile from `kiseki_board::build_target`, writes the options
file `<target dir>/kiseki-build/options-<hash of the text>.kdl` (only when
the text changed, so an unchanged build is not rebuilt; the path is the
cargo target directory: `fw/target`, or `CARGO_TARGET_DIR` or
`build.target-dir`; a release package whose cargo names none uses
`$KISEKI_DATA/fw-target` instead, `run::target_dir`, and the tool gives
cargo the plan's directory as `CARGO_TARGET_DIR`), and runs cargo in
`fw/` with `KISEKI_FW_BUILD_OPTIONS` set and the build variables
(`KISEKI_FW_*`, which the tool owns; other `KISEKI_*` variables such as `KISEKI_VCAN` are
passed) and the
`CARGO_MANIFEST_DIR`, `CARGO_PKG_*`, `CARGO_PRIMARY_PACKAGE`,
`CARGO_BIN_NAME`, `CARGO_CRATE_NAME` variables of the outer `cargo run`
removed from cargo's environment, and so is every variable that shapes the
build: `RUSTFLAGS`, `CARGO_ENCODED_*`, `RUSTC`, `RUSTC_WRAPPER`,
`RUSTC_WORKSPACE_WRAPPER`, `RUSTDOCFLAGS`, `CARGO_BUILD_*` (not
`CARGO_BUILD_TARGET_DIR`), `CARGO_TARGET_<triple>_*`, `CARGO_PROFILE_*`,
`CARGO_INCREMENTAL` (the tool says so in one line when it removed any), so
the image does not depend on the caller's environment: `fw/.cargo/config.toml`
is the one source of flags. Settings in a user `~/.cargo/config.toml`
(`build.rustflags`, ...) still apply, as to any cargo build. The target
directory is asked of cargo (`cargo metadata`), so `CARGO_TARGET_DIR` and a
`build.target-dir` are honoured and the printed ELF path is right. Options
files of other option sets stay in `<target dir>/kiseki-build/` (tiny, harmless,
removed by `cargo clean`). Do not run two `cargo fw` of the same
crate and profile at the same time (the EBB36 CAN and USB builds, say): cargo
serialises the compile, but the ELF is copied (`--out`) after cargo returns and
the other build may have replaced it by then; build them one after the other.
A non-empty `KISEKI_FW_*` variable (`KISEKI_FW_BUILD_OPTIONS`, ...) in the
tool's own environment is an error (naming it); the former per-option
variables (`KISEKI_LINK`, ...) are ignored: the tool takes its options from
its config only. It prints the ELF path (and, for the RP2040, writes
`kiseki-fw-rp.uf2` next to it with `kiseki-uf2`'s library). The firmware
options come from config nodes (`--config-node 'link "usb" id="eddy"'`,
`--config-node 'firmware { watchdog #false }'`; the table in
`docs/user/04-building-firmware.md`; the old flags `--link`, `--eddy-probe`,
`--watchdog`, ... are refused naming their node), `--set KEY=VALUE` for the
bench options, `--features F,..` for cargo features (bench-stream, ...),
`--out DIR`; `cargo fw --help` and `cargo fw <subcommand> --help` (`-h`: the
short form; the parser is clap, `crates/kiseki-fwbuild/src/args.rs`). A
flag's value may not be empty or another flag (`--flag=VALUE` may start
with dashes); `--features` may not name a chip feature (the
chip comes from the board's mcu).

The tool always passes the chip feature (the firmware crates have no
default features since slice 4): the crate's base feature whenever it fits
the part (the EBB36's STM32G0B1CB builds with `stm32g0b1re`, one die), the
part's own otherwise (`stm32h723ze`). Turning the old default features off
changed the crate's symbol hash once, so the ELF changed: its debug
sections, and the flash image too (the same code and section sizes, but
two small functions placed in the other order and the calls to them with
them: 1930 bytes of the Trident toolhead image differ, measured in the
review of ksk-kxs9). The build hash did not change (`extra_features` never
counted `default` or a chip feature), so a hardware result taken on an
image from before is on the same code, not on the same bytes.

History, from before the development path was removed: each image
was built by `cargo fw` and by the direct command from `fw/` with the
`KISEKI_*` variables (a clean environment, the same checkout path, the same
`fw/target`), whole ELF compared with `cmp`. Since ksk-npum the tool always
wrote `log` into the build options, so a plain direct command matched the
tool only with every variable `--print` (now `plan`) showed. Only the EBB36 CAN and H723
rows were re-measured (2026-12-05); the other rows are the slice 2 result.
The table keeps the commands of then; none of them runs now (the variables
are refused, the aliases are gone, `--eddy-probe*` and `--link` are
refused).

| image | direct command | tool | result |
|---|---|---|---|
| SKR default | `cargo build --release` | `btt-skr-mini-e3-v3.0 --board` | identical |
| SKR, probe on EXP1.4/EXP1.5 | `KISEKI_EDDY_PROBE=EXP1.4,EXP1.5 cargo build --release` | `--eddy-probe EXP1.4,EXP1.5` | identical |
| SKR, probe on EXP1.8/EXP1.6 (100 kHz, internal pull-ups; measured before ksk-i5di, which took the clock and pull-ups out of the image) | three variables | `--eddy-probe EXP1.8,EXP1.6 --eddy-probe-khz 100 --eddy-probe-pullups internal` | identical |
| EBB36 CAN | `KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small` | `btt-ebb36-v1.2 --board` | slice 2: identical. Since ksk-npum the plain `DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small` differs; `DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=can KISEKI_CAN_BITRATE=1000000 KISEKI_EDDY_PROBE=off KISEKI_NEOPIXEL=off KISEKI_LOG=off cargo build-small` is identical (flash image and ELF, measured 2026-12-05) |
| EBB36 USB | `... KISEKI_LINK=usb cargo build-small` | `--link usb` | identical |
| EBB36 CAN, probe on I2C.3/I2C.4 | `... KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small` | `--eddy-probe I2C.3,I2C.4` | identical |
| Octopus H723 | `KISEKI_NEOPIXEL=off KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7` | `btt-octopus-v1.1-h723 --board` | identical (flash image, hash `0x787251e7a27b26de`, measured 2026-12-05); without `KISEKI_NEOPIXEL=off` the bytes are the same but the hash differs (board mode states `neopixel "off"`) |
| RP2040 (BTT Eddy USB) | `cargo build-rp` | `btt-eddy-usb --board` | identical; the UF2 equals `kiseki-uf2`'s |

Two measured pitfalls of that time: building the default chip feature with
`--no-default-features --features stm32g0b1re` gave the same flash content
but a different crate symbol hash, so a different ELF (debug sections); and
the exact-part feature `stm32g0b1cb` for the EBB36 changes the code (1865
bytes of the flash image differ, same size), so the tool does not use it.
Byte identity was measured at one checkout path with an in-tree target
directory (ksk-1v7v).

The chip -> crate, target, chip feature and profile table is
`kiseki_board::build_target`;
`build.rs` takes its family, target and chip features from it.

Exactly one chip feature must be enabled; `cargo fw` passes it. The
HAL (`embassy-stm32`, `embassy-rp`) is an optional dependency that the chip
feature switches on, so with none (a bare `cargo build`) the HAL is not
built and our `build.rs` stops first, naming `cargo fw`. With two, the
build stops inside `stm32-metapac`'s build script. Our `build.rs` reports a
chip feature that disagrees with the board file's `mcu`.

The `stm32g0b1rc` feature also enables embassy-stm32's `single-bank`: the
256 KiB G0B1 supports single- and dual-bank flash and embassy-stm32 requires a
choice. It only affects the (unused) flash driver; the address range is the
same. The 512 KiB RE is dual-bank only and needs no such feature.

The bootloader offset must be a multiple of 2 KiB (the G0 flash page; see
`kiseki_board::APP_ALIGN`) and below the flash size; both are checked by
`kiseki-board` for the board file and for the config's `bootloader` node.

The ELF is `fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32`. Size:

```sh
arm-none-eabi-size target/thumbv6m-none-eabi/release/kiseki-fw-stm32
```

**Optimisation level per board** (ksk-184d; user decision 2026-11-28,
`docs/decisions.md`). Boards with more than 128 KiB of flash build the
`release` profile: `opt-level = 2` (speed) everywhere, fat LTO, 1 codegen
unit. Boards with 128 KiB or less (EBB36: STM32G0B1CB, 120 KiB after
Katapult) build `release-small` (`cargo fw` picks the profile): the firmware crate and every dependency at `s`,
`kiseki-motion-eval` at 2. `build.rs` reads the level Cargo built with
(`OPT_LEVEL`) and fails naming `cargo fw` when it does not fit the
board's `flash-kib`; the build prints `optimisation level ...` and the
boot log names it (`opt-level s`). For an experiment `--set opt-level=V`
(`2`, `s`, `z`) names the level expected instead, and the tool sets the
profile's level to match (cargo `--config`), e.g.
`cargo fw build --board btt-ebb36-v1.2 --set opt-level=z`.

Why only the evaluator keeps level 2: under fat LTO a per-package level
holds only for non-generic code (`validate`/`end_state` are byte for byte
the same at every image level). `kiseki-fw-core` is generic over the HAL
and embassy is generic or inlined, so their code is compiled at the
firmware crate's level, the motion tick included; firmware crate at 2
with every dependency at `s` saved 200 bytes. Measured on the SKR Mini
(G0B1, 64 MHz, idle, device ticks of 8 CPU cycles, period 400) at the
whole-image level 2 / `s` / `z`: tick typical 53 / 52-57 / 54-57, fast
path 24-25 / 25 / 23, thermal slot max (host silent / talking) 164/221 /
205/276 / 335/426, host-loss action 350 / 500 / 801, SysTick entry
lateness 43 / about 460 / about 860. `z` is not used: a tick exceeds the
period with a host connected. Streaming cost (the evaluator's 64-bit
arithmetic) is not measured at any level.

On 128 KiB boards the device itself lives in a zero-initialised static
(`small_flash` cfg, `src/motion.rs`): an `Option<Device>` static put its
whole initial image into flash as `.data` (6 KiB on the EBB36). The
other boards keep it in place (the reference costs the tick a pointer
load; their tick code is unchanged).

**Stack frame check** (K-618). For a chip whose image has the stack below
the statics (`kiseki_fw_support::chip::stack_below_statics`: the
STM32F103), `cargo fw` runs `fw/check-stack-frames.sh` on the
linked ELF and fails the build, and so `flash`, when it fails; `plan`
says `checks: stack frames after the link`. It needs `llvm-objdump`,
`llvm-nm` and `llvm-readobj`: on PATH or the Rust toolchain's
(`rustup component add llvm-tools`); without them the build fails with
that command in its message, it never skips the check. From a checkout the
check prints its largest frames; `ks-fw` from a release package passes
`--quiet`, so a pass prints nothing and a failure prints the whole report
on stderr (K-885). `clippy` links
nothing and checks nothing; `flash --elf FILE` (and a saved image) builds
nothing and does not check the file. Why and what it checks: "Sovol Zero toolhead
(STM32F103)" below.

**Size budget.** The link fails when an image uses more than 85 % of its
FLASH region, 90 % on the SV06 ACE toolhead, 96 % on the EBB36 (every EBB36 image, with or without the
eddy probe; user decision 2026-12-20, when the keepalive-lost
diagnostics took the image with the eddy probe and the accelerometer to
117 828 bytes, 95.9 %, 117 184 once the `LinkStats` encoder was written
by hand: 117 964 of its 122 880 bytes; 95 % from
2026-12-06, in place of the 85 % of 2026-12-05 and of the switched-off budget of the
eddy probe image described below) (the chip's flash after the bootloader offset,
`kiseki_board::model::Mcu::window_kib`, on every board; user decision
2026-12-05: Katapult's own default size is not modelled) (text + rodata + the `.data` load image; an `ASSERT` in the
generated `size_budget.x`, `build.rs` `SIZE_BUDGET_PCT`), on every board
the EBB36 included (user decision 2026-12-05, which replaced the EBB36's
90 % of 2026-12-01: its images build without logging by default). An image
built with logging asked for on a board that does not log by default
(`log "on"` at 128 KiB or less after the bootloader offset: a debug
image) is not held to the
budget, only to the FLASH region (PROPOSED in ksk-npum, not a user
decision yet). Debt exceptions, each with a bean that removes it: EBB36 with the eddy probe: budget off since 2026-11-29 (114 560 bytes, 93.2 %,
after contexts step 3; user decision: sort its size out later, bean ksk-01vg). Before that 92 % (raised from 90 % on 2026-11-29,
PROPOSED: 112 848 bytes, 91.8 %, after the transmit fix, the tick
from SRAM and the session-bounded wait; bean ksk-01vg). Since 2026-12-06
that image is held to the EBB36's budget like the others (it is at about
85 % with logging off). The Sovol Zero toolhead (STM32F103xB, 128 KiB)
builds at opt-level s like any board of 128 KiB or less and is held to
92 % since its extruder line (user decision 2026-12-11, K-639; "Sovol
Zero toolhead (STM32F103)" below).
`--set size-budget-pct=<1..100>` overrides the budget for an experiment.

**Panic locations do not carry the checkout path** (the image still differs
between two checkout directories through crate symbol hashes, which move
the size by tens of bytes: bean ksk-05n5; compare images only when built in
the same directory). Panic locations put
the path of each source file into `.rodata`, so the size (and the margin
under the budget) used to change with the directory the tree was checked
out in and with the home directory (the cargo registry path). The
`rustc-wrapper` in `fw/.cargo/config.toml` (`fw/rustc-remap.sh`) maps the
tree to `/kiseki` and the cargo home to `/cargo`; no host path is left in
the flash image (`objcopy -O binary -j .text -j .rodata -j .data | strings`).
Margin of the EBB36 default image (neopixel off): 104 368 of 104 448
bytes, 80 bytes (0.08 %) under the 85 % budget after ksk-dphk
(2026-12-01, +212 bytes: the two-bank step buffer and the scheduled due
time; 104 156 and 292 bytes before); 104 416, **32 bytes**, after the
shared LDC1612 task (2026-12-01; the eddy probe stats endpoint is
compiled out of images without the probe, `EddyProbes::EDDY_PROBE`): a very
small margin, to be handled with bean ksk-01vg. Since ksk-npum
(2026-12-05: logging off by default at 128 KiB, unserved endpoints
compiled out) the EBB36 CAN default image is 88 668 bytes: 15 780 bytes
(12.8 %) under the 85 % budget.

Sizes 2026-12-05 (ksk-npum; flash = vector table + `.kiseki_ramtext` +
`.text` + `.rodata` + `.data`, bytes; before = main before ksk-npum, the
EBB36 then logging):

| image | before | logging off | logging on | region | off / on |
|---|---|---|---|---|---|
| EBB36 CAN | 107 312 | 88 668 | 104 848 | 122 880 | 72.2 % / 85.3 % |
| EBB36 USB | 105 188 | 85 880 | 102 692 | 122 880 | 69.9 % / 83.6 % |
| EBB36 CAN, probe bus I2C.3/I2C.4 | 122 940 (does not link) | 104 192 | 121 700 | 122 880 | 84.8 % / 99.0 % |
| SKR Mini E3 V3.0 (default) | 160 388 | 138 480 | 158 784 | 516 096 | 26.8 % / 30.8 % |
| Octopus H723 | 141 124 | not measured | 137 504 | 393 216 | 35.0 % (on); 137 520 (34.97 %) for `--board` and 136 952 (34.8 %) for the Trident main image after the ksk-b7tb fix round; after ksk-exc3 (socket lines timed by DMA, 2026-12-06): 139 812 (35.6 %) for `--board`, 140 988 (35.9 %) for the Manta M8P V2.0 `--board`, 140 672 (35.8 %) for the Trident main image (review fix round) |

**EBB36 margin with the eddy probe, and the accelerometer (2026-12-06,
ksk-qrcv fix round 1).** `cargo fw build --board btt-ebb36-v1.2
--config-node 'i2c-bus "b" scl="main:I2C.3" sda="main:I2C.4"'` (built
then with the equivalent variables), `arm-none-eabi-size`
(text / data / bss, bytes; the budget is 104 448 bytes of text + data):

| image | before ksk-qrcv | ksk-qrcv as reviewed | after its fix round 1 |
|---|---|---|---|
| EBB36 CAN | 88 348 / 168 / 13 224 | 88 436 / 168 / 13 224 (15 844 left) | 88 428 / 168 / 13 224 (15 852 left) |
| EBB36 USB | 85 412 / 80 / 12 120 | 85 500 / 80 / 12 120 (18 868 left) | 85 492 / 80 / 12 120 (18 876 left) |
| EBB36 CAN, eddy probe | 103 800 / 168 / 14 064 (480 left) | 103 896 / 168 / 14 064 (384 left) | 103 888 / 168 / 14 064 (**392 left**) |

The accelerometer's wire costs every image the two rows of the shared
endpoint table (44 B each); its stream state and code are compiled out of
an image without the sensor. About eight more endpoint rows fit the eddy
image. The "left" figures in the table are against 85 % (104 448 bytes),
the nominal budget when they were measured. Since 2026-12-06 every EBB36
image is held to 95 % (116 736 bytes; user decision), which leaves the eddy
probe image about 12.4 KiB (12 680 bytes): room for the chip driver of the resonance
measurement's slice 5, estimated at 6 to 10 KiB (unmeasured until it is
built).

The SKR and H723 log by default (the "logging on" column); their gain is
Part 1 of ksk-npum (the eddy-probe config and stream endpoints of a
no-probe image, the sensor endpoint and chore, the pin schedule without
host pins). The probe image fits the 85 % budget with logging off by 256
bytes; it still runs under its listed exception (bean ksk-k1u0).

Sizes 2026-11-28 (ksk-184d; `arm-none-eabi-size`, bytes; flash used =
text + data):

| image | profile | text / data / bss | flash used | app region | used |
|---|---|---|---|---|---|
| SKR Mini E3 V3.0 (default, probe on I2C1) | `release` | 138 332 / 16 328 / 21 872 | 154 660 | 504 KiB | 30 % |
| SKR, `i2c-bus "EXP1.4,EXP1.5"` | `release` | 138 296 / 16 328 / 21 872 | 154 624 | 504 KiB | 30 % |
| EBB36 CAN | `release-small` | 95 996 / 272 / 18 560 | 96 268 | 120 KiB | 78 % |
| EBB36 CAN, `i2c-bus "I2C.3,I2C.4"` | `release-small` | 107 356 / 272 / 19 104 | 107 628 | 120 KiB | 88 % |
| EBB36 USB | `release-small` | 94 300 / 184 / 17 464 | 94 484 | 120 KiB | 77 % |
| EBB36 USB, `i2c-bus "I2C.3,I2C.4"` | `release-small` | 105 840 / 184 / 18 008 | 106 024 | 120 KiB | 86 % |
| Octopus H723 | `release` | 131 292 / 29 780 / 34 944 | 161 072 | 384 KiB | 41 % |

Before (2026-11-28, all at level 2): SKR 157 732, EBB36 CAN 119 580
(97 %), EBB36 CAN with the probe 2 716 bytes over the region, H723
164 668. Besides the level: the EBB36 device static moved to `.bss`
(6 KiB), panic and log formatting moved from `core::fmt` to defmt
(about 3 KiB; a panic always logs file and line; the message only for
`panic!("literal")` and `assert!(c, "literal")`; `unwrap`, `expect` (its
literal too), index and `assert_eq!` messages are lost; the safe-pin order is
unchanged), `sites::leave` out of line
(0.7 KiB). On the SKR and H723 every function of the motion tick
(`SysTick`, `fast_path_busy`, `settle_with`, the cores' `absorb_news`)
disassembles the same as before; only thread-mode code changed.

**Stack.** Fat LTO at level 2 inlines most of `Device::tick` into the
`SysTick` handler, whose frame sits on the main stack on top of whatever
thread mode holds (plus the 32-byte exception frame, 104 with FP state on
the H7). The worst case is the handler's own frame plus its deepest chain
of out-of-line callees (no indirect calls in the handler).

| image | `SysTick` frame | deepest callee chain | worst case |
|---|---|---|---|
| G0 SKR, before ksk-2v2n (ksk-2823) | 2 960 (5 registers + `add sp, -2940`) | `stop_group` (`raise` inlined) 2 680 + `memcpy8` 96 | 5 736 |
| G0 SKR, ksk-2v2n | 432 (5 registers + `sub sp, #412`) | `flush_group_reports` 224 -> `ChannelOutbox::commit` 24 -> defmt 96 -> `memcpy` 80 | 856 (960 on the panic path, which halts) |
| G0 SKR, ksk-dhie step 2 (core split) | 592 (5 registers + `sub sp, #572`) | not re-measured | about 1 020 (est.) |
| H723, ksk-2v2n | 360 (9 registers + `sub sp, #324`) | `emit_pending` 416 | 776 |

Why the frame went from 2 960 to 432 bytes: the old `Ring::clear` was
`*self = Self::new()`, which builds a whole empty 64-slot segment queue
(`0xa44` = 2 628 bytes) on the stack and `memcpy8`s it into place. Every
path that stops a motor (`halt`, `raise`, `stop_group`, inlined into
`SysTick` and into `raise`/`stop_group`) carried that temporary; the
SysTick frame and the separate `raise`/`stop_group` frames (2 680 each)
were the same 2.6 KB twice over, 5.7 KB in the worst chain. ksk-2v2n's
O(1) `Ring::clear` (indices only) removed the temporary; the rest of the
frame (about 330 bytes then, 412 now) is ordinary locals. Static RAM leaves about 114
KiB of stack on the G0B1 (144 KiB RAM), so it was not tight, but on the
G0 nothing guards an overflow: the stack is at the top of RAM, above the
statics, and an overflow writes over them (K-97: stack paint). The
STM32F103 links its stack at the bottom of RAM, below the statics (K-618,
"Sovol Zero toolhead"): an overflow there leaves the SRAM and faults into
the HardFault handler, as long as no frame jumps the 2032 reserved bytes
below the SRAM (`cargo fw` runs `fw/check-stack-frames.sh` on every
image it links for those chips). The H7 links its stack in the DTCM,
from the start of the motion statics (at the top of the DTCM) down to
0x2000_0000 ("H7 memory", K-665). That is 117 024 B on the Zero main and
100 456 B on the Manta at this commit; it depends on the statics' size and
is not a constant. An overflow runs into the 896 KiB reserved below the DTCM
and faults into the same HardFault entry (no frame check needed).
Method (frames from the prologues, chains by following `bl` targets that
are function symbols):

```sh
arm-none-eabi-objdump -d --no-show-raw-insn target/thumbv6m-none-eabi/release/kiseki-fw-stm32 \
  | awk '/<SysTick>:/{f=1} f&&/^$/{exit} f' | head -8
# frame = 4 x pushed registers + the `sub sp, #N` (G0 with a large frame:
# `ldr rX, =-N; add sp, rX`); then the same for every `bl <function>`
```

Hardware test 148 records the high-water mark once bean ksk-jtlj exists.

**Nesting since the priority scheme (ksk-dhie step 1).** SysTick now
preempts the HAL interrupt handlers, so the worst case is thread mode,
plus the deepest HAL handler and its exception frame, plus SysTick and
its exception frame (before, SysTick and the HAL handlers were at the same
level and never nested). Same method (`bl` chains, panic paths excluded
because they halt; indirect calls are wakers, 8 bytes in embassy-executor
0.10, and thread-mode task polls, followed from the executor's poll
of the main future):

| image | thread mode | deepest HAL handler | `SysTick` | worst case |
|---|---|---|---|---|
| G0 SKR (default) | 2 788 (`main` 8 + rt main 16 + `Executor::run` 16 + main-future poll chain 2 748, mostly `usb_link::run`/`rx_loop` locals) | 224 (`USART3_4_5_6_LPUART1` 32 -> a defmt line 192); USB 48, TIM3_TIM4 (time driver) 64, DMA 200 | 848 | 2 788 + 32 + 224 + 32 + 848 = 3 924 |
| H723 | not followed (same tasks; assume the G0's) | 216 (`OTG_HS`); TIM3 40 | 776 | about 2 800 + 104 + 216 + 104 + 776 = 4 000 (104-byte frames with FP state) |

The nesting adds one HAL frame plus one exception frame (about 260 bytes
on the G0) to the worst case; about 114 KiB of stack are free on the
G0B1, so nothing is tight. Re-run at steps 3 and 4 of the proposal (H
then nests between them).

**Boot stack (K-615).** The boot is deeper than the steady state: before
the tasks start, `motion::install` builds fw-core's two contexts and the
board halves and copies them into their statics. On the STM32F103
toolhead with logging on this overflowed the 5.1 KiB stack at boot (a
hard fault at pc 0 after the overflow had corrupted embassy's APB1 clock
and DMA wakers): the pair of contexts `ctx::split` returned was copied
once more into each side (a 4 KiB `install` frame), all inside the main
task's poll frame (1.1 KiB above `install`). Now:

* fw-core splits in steps (`ctx::MotionStore::init`, `ctx::split_parts`,
  then each context's `into_ctx`, then `LinkCtx::publish_gates`;
  `ctx::split` is the same steps). `MotionParts::into_ctx` and the cores'
  constructors are not inlined and take every large field from a constant
  (`HeaterState::OFF` and the like), so each is built straight into its
  caller's result.
* The parts that grow with the motor count are not in the motion context.
  `Shared` (the segment queues) is built at compile time in its static
  (`Shared::new` is a `const fn` whose value is all zero, so it is in
  `.bss` and costs no flash). M's core (about 130 bytes a motor) is a
  `ctx::MotionStore` in a static of its own (`M_CORE`, in the H7's DTCM
  with the other motion statics), built by `MotionStore::init` in a frame
  of its own; the context holds a reference to it.
* The compiler cannot do that for a static (it builds a callee's result in
  place only into a stack slot or another function's result, LLVM's
  `writable` destinations; a `&mut` parameter is not one), so each large
  part is stored by its own `store` call, never inlined: the motion
  context (its one stack copy, 0.9 KiB on the one-motor F103 toolhead),
  then the link side. The motion side (`MOTION`) holds the board half and
  a reference to the context (`MOTION_CTX`): `SysTick` loads the context's
  address once per tick (one `ldr`) instead of using `MOTION`'s fixed
  address. No `unsafe`.
* The synchronous boot runs in two `boot_step` calls, never inlined
  (main.rs), and the tasks are an async block polled through `poll_tasks`,
  never inlined either, so their poll frame is not above the boot (the
  main task then waits forever instead of returning, so the image has no
  drop code for the tasks). On a board with more than one motor the board
  halves and `motion::install` run in a third `boot_step` inside the
  second (`SPLIT_HALVES`): the board half grows with the motor count, and
  on the six-motor SV08 main board (STM32F103VE) the halves with the
  second step's logging took 1.7 KiB in one frame. Its frames there are
  now at most 1 416 bytes (the halves' step; the second step 592,
  `MotionStore::init` and the link side's `store` 1 136 each). A one-motor
  image keeps the halves inline: the extra step boundary costs about 350
  bytes of flash, which the F103 toolhead images at their size budget
  cannot spare.

Method: `llvm-objdump -d -C` of the image; frames from each prologue
(pushed registers plus `sub sp`; thumbv6m large frames `ldr rX, =-N; add
sp, rX`); chains by following `bl` and tail-call targets, the executor's
indirect calls resolved to the task polls, waker calls 8 to 16 bytes,
panic paths excluded; thread mode plus the deepest HAL handler plus
`SysTick`, each with a 36-byte exception frame (the F103 has no FP
state), for both phases, the boot's peak counted with SysTick running
though it starts only at the end of `install` (conservative). Stack =
`_stack_start - _stack_end`. Images: the toolhead of
`configs/machines/crankyfrank.kdl` with `firmware { log #true; }` added
(the image that faulted) and as it is (log off), the SKR Mini E3 V3 of
`deadender.kdl`, the Manta M8P of `bigfoot.kdl`; 2026-12-10, before (main
at K-608) and after K-615 (the review's fix round, where `install` lost
its copy of the motion side's error value, re-measured: the F103 rows in
full with `fw/check-boot-stack.sh`, the SKR and Manta rows' `install`
frame, stack and flash, their chains and peaks moved by `install`'s
change). `install` is its own frame, with the largest `store` in
brackets:

| image | stack | `POOL` | `.bss` | main poll | boot step | `install` | boot chain | steady chain | boot peak / margin | steady peak / margin |
|---|---|---|---|---|---|---|---|---|---|---|
| F103 log on, before | 5 228 | 3 232 | 15 052 | 1 112 | (in the poll) | 4 072 | 5 472 | 2 512 | 6 944 / **-1 716** | 3 984 / 1 244 |
| F103 log on, after | 5 628 | 2 824 | 14 652 | 264 (tasks 1 032) | 656 | 224 (1 232) | 2 744 | 2 664 | 4 280 / **1 348** | 4 200 / 1 428 |
| F103 log off, before | 6 404 | 3 232 | 13 980 | 1 096 | (in the poll) | 4 072 | 5 336 | 2 456 | 6 568 / -164 | 3 688 / 2 716 |
| F103 log off, after | 6 804 | 2 824 | 13 580 | 264 (tasks 1 000) | 640 | 224 (1 232) | 2 728 | 2 624 | 4 024 / 2 780 | 3 920 / 2 884 |
| G0 SKR, before | 113 252 | 4 472 | 24 556 | 1 392 | (in the poll) | 17 328 | 18 968 | 3 748 | 19 788 | 4 568 |
| G0 SKR, after | 115 012 | 3 152 | 23 244 | 3 216 (tasks 176) | 2 328 | 13 736 | 21 208 | 5 716 | 22 084 | 6 592 |
| H723 Manta, before | 83 688 | 5 736 | 47 008 | 1 824 | (in the poll) | 31 640 | 33 704 | 4 248 | 34 728 | 5 272 |
| H723 Manta, after | 85 536 | 3 872 | 45 160 | 3 928 (tasks 3 008) | 352 | 26 104 | 35 464 | 6 576 | 36 592 | 7 704 |

Peaks: chain + 36 + deepest HAL handler + 36 + `SysTick` (F103: CAN RX
360 with logging on, 240 off; `SysTick` 1 104 and 984, 64 more than
before: its frame grew 24 bytes with the context reference). The F103
boot chain stays about 100 bytes deeper than the steady-state chain: the
one copy of the motion context. `install` still copies `Shared` (12 KiB
on the SKR) through the stack on the G0 and H723; with 85 to 115 KiB of
stack that does not matter there. Flash: F103 log on 118 396 -> 118 996
bytes, log off 100 892 -> 101 524, SKR 129 768 -> 129 092, Manta
142 084 -> 143 560.

**The tasks' future (K-615 follow-up).** The main task's poll writes the
tasks' async block, not yet polled, into the task's state. When one of
the block's captured values is copied in as a block of bytes (the device
id, 21 bytes, captured by value), the compiler built the whole future, 1.3
to 4 KiB of mostly unwritten variant space, in a temporary on the poll's
stack and copied it into place: the USB images' main poll frame was the
future's size (F103 USB fixture 2 728 bytes, over the 1 536-byte frame
budget; SKR 3 216; Manta 3 928), while the CAN images', whose id is used
only before the first await, was 264. The block now takes the device id
as a reference to a static (`DEVICE_ID` in main.rs), so the future is
written in place: main poll 240 bytes on the F103 USB fixture, 248 on the
SKR (2026-12-10, `llvm-objdump` of the images). The Manta's CAN bridge
image still copies its future (3 920 bytes, other captured arrays on the
bridge and socket driver path); with 85 KiB of stack it is left as it is.
The driver lines (`[Option<Line>; MOTOR_COUNT]`) are captured the same
way, as a reference to a static (`DRIVER_LINES`): by value, the six-line
SV08 main board's main poll frame was 3 160 bytes; by reference, 280
(the one-line F103CB toolheads: 272, for 36 bytes of flash).
A new capture of an array or a struct by value can bring the copy back:
on the F103 the frame check catches it.

Two guards, neither covering the other's case:
`fw/check-stack-frames.sh` (K-618, run by `cargo fw` on every F103
image) fails any single frame over 1 536 bytes, so that an overflow
always faults (the largest is `store`'s 1 232); `fw/check-boot-stack.sh`
(run by `scripts/check-fw.sh` on every image; it checks the F103 ones)
fails an F103 image whose boot chain leaves less than 1 600 bytes of that
image's own stack (`_stack_start - _stack_end`), so that the boot keeps
room for what it does not walk. The chain is the main task poll's and the
boot step's frames plus the deepest chain of direct calls from
`motion::install` down (`store`, `into_ctx`, the cores' constructors,
memcpy), every push and `sub sp` of each function counted; an indirect or
recursive call, a branch into the middle of a function or a register
`sub sp` in that walk, a frame not found, a missing llvm tool or an ELF it
cannot classify fails it. The 1 600 bytes: main and the executor above the
poll (24), the deepest HAL interrupt (CAN RX, 360) and `SysTick` with its
callees (1 120, the review's walk, above the 1 104 here), each with its
36-byte exception frame, 1 576, rounded up. On the normal set it prints
2 720 bytes and 2 896 left (`zero-toolhead-eddy-lis2dw-log`, log on, the
smallest stack) and 2 704 and 4 088 left (`zero-toolhead-eddy-lis2dw`,
log off). **Redo this analysis whenever the boot code changes** (main.rs
up to `motion::install`, fw-core's constructors), an interrupt handler or
`SysTick` deepens (raise the margin), or the F103 image gains statics;
the boot guard does not walk the boot step's callees, the interrupts or
`SysTick`.

**Debugging.** TIM2 is frozen in a debug halt, so halting or
single-stepping inside SysTick adds no tick cost and cannot trip the
overrun guard (pending SysTick is not a criterion).

**Logging on or off (ksk-npum; user decision 2026-12-05).** Boards with
128 KiB flash or less after the bootloader offset
(`kiseki_board::build_options::SMALL_FLASH_KIB` against `Mcu::window_kib`;
the EBB36) build without defmt logging by default; the others log at `info`
as before. The printer config's `firmware { log #true }` (or
`log "on"` by hand) turns logging on for a debug session with a
probe; `log #false` / `log "off"` turns it off on a large board. The
option enters the build hash (the build script hashes the resolved value
when `log` is unset) and `cargo fw` always states it, so a
logging image never passes as the default one. defmt reads `DEFMT_LOG` in
every crate when its macros expand, and a build script cannot set it for
the dependencies: `cargo fw` sets `DEFMT_LOG` itself (`off` or
`info`), `fw/.cargo/config.toml` sets `info` as the default (a
variable in the environment wins), and both build scripts fail when it
does not fit (`off` needs `DEFMT_LOG=off`; `on` any level but `off`:
`debug`, `trace` or a per-crate filter give other images under the same
build hash as the tool's `info` one, a known property of logging-on
(debug and bench) builds),
naming the command that fits:
`cargo fw build --board btt-ebb36-v1.2`. With
logging off (`cfg(log)` unset) `src/logger.rs` is not compiled (no RTT
control block, ring, drop report or global logger), nor the 10 s
statistics lines; every log line's write is compiled out (defmt still
evaluates its arguments, which the optimiser removes when they have no
effect; nothing with an effect is written inside one all the same). What still
links of defmt: its default timestamp (6 bytes) and its default panic
hook (12 bytes, unreachable). The panic, HardFault and default handlers
keep their order (interrupts off, outputs safe, status LED on, then `udf`
or halt); only the message is gone. Every check and latch stays (boot
checks, priority check, tick overrun guard, watchdog, host-loss watch,
segment validation, CAN twin check); only their log lines go. The panic
locations' file paths drop out too (the handler no longer reads them; no
path is left in `.rodata`, checked with `strings`). The status LED is the only local sign of a fault then. A
debug rebuild with logging on uses SWD: move `status-pin` off PA13
on the EBB36 (hardware test 265).

**Logging (ksk-z0tu).** The firmware has its own defmt global logger
(`src/logger.rs`; rules in `kiseki-fw-support/src/log_ring.rs`, host
tested) instead of defmt-rtt, on the same RTT control block (`_SEGGER_RTT`,
one up-channel `defmt`, 1024 bytes), so `probe-rs run` decodes it as
before. Guarantees:

* A log line never masks interrupts while it is encoded or copied. The
  only critical sections are the logger's ownership and counter updates,
  about 50 instructions at most (under 1.6 us at 64 MHz) whatever the line
  length; defmt-rtt held one for the whole line (measured 2897 device
  ticks of SysTick lateness at the statistics lines).
* It never waits: not for the host (probe-rs's blocking-mode flag is
  ignored, `defmt::flush` returns at once), not for another context.
* A line is **dropped whole** when the ring has no room for all of it
  (host not reading, no probe attached), or when another context is
  mid-line: an interrupt (SysTick, a USB/CAN/DMA/timer interrupt through
  embassy) that logs while thread mode or a lower-priority interrupt is
  writing a line, or a line logged inside a line by the same context (a
  `Format` impl that logs; the outer line completes intact). Bytes go past the published write cursor and the
  cursor moves once at the end, so the reader never sees a torn frame.
* After the next line that is written, the logger adds
  `N log lines dropped (T since boot)` (a `println!`, so present at every
  `DEFMT_LOG` level): N lines were dropped
  since the last line written, T since boot; then N restarts. A dropped
  report line is counted too. The 10 s lateness line ends with
  `log lines dropped T`.
* The panic and HardFault handlers (interrupts off for good) take the
  logger whatever its state, on a frame state of their own: a line some
  context was writing is abandoned unpublished (counted) and the panic
  message is written after the last complete line. Without room it waits
  for the host to read, in steps of at most 1 ms (`asm::delay` passes sized
  for 6 cycles per pass; a pass is about 3 cycles, so a step is about
  0.5 ms on the G0 at 64 MHz and about 0.17 to 0.5 ms on the H723 at
  400 MHz), only while the host's read cursor still moves (it stops after
  3 steps without movement, so with no host the wait is about 1.5 ms) and
  at most 100 steps: 100 ms worst case on every chip (nominal 50 ms on the
  G0, 17 to 50 ms on the H723), checked at compile time against the 500 ms
  watchdog. Then it discards the oldest unread lines
  whole so the panic message is the newest in the ring for a probe that
  attaches later (dropped only if larger than the ring). Such a probe finds
  the message only if the watchdog is off or has not fired yet: the reset
  (about 0.5 s after the panic) clears the ring. Pins are already
  safe. A HardFault after a panic (its `udf`), or a fault
  while the panic message is written, logs nothing more.

No safety path depends on a log line (trips and faults reach the host over
the protocol and the LED). The 10 s statistics are three lines:
`motion tick cost`, `tick split` (fast path and each housekeeping item,
max/typical), and `max entry lateness L (site S)` with the longest
device-lock hold per thread-mode site (`src/sites.rs`): S is the site
marked while SysTick was held off at its worst entry (the `log` site is
kept to show that the lines no longer delay it). The `log-flood-test`
feature (hardware test only) floods the log to show the drop report.

Earlier figures (opt-level `"s"`): eddy probe driver (2026-11-27, `llvm-size`): SKR default (probe on I2C1)
text 93032, data 12032, bss 17244 (was 81340 / 12032 / 16720 before the
driver; `i2c-bus "EXP1.4,EXP1.5"` 92952 / 12032 / 17244, `off` 81436 /
12032 / 16728); EBB36 CAN 82552 / 4040 / 9668 (was 82420 / 4040 / 9660),
EBB36 USB 80636 / 3952 / 8556 (was 80484 / 3952 / 8548), EBB36 CAN with
`i2c-bus "I2C.3,I2C.4"` 93616 / 4040 / 10180. The driver costs about
11.6 KiB flash and 0.5 KiB RAM.
Thermal (heaters, PWM outputs, ADC) with the motion queue depth 64
(2026-11-27, `motion` on thermal `main`): text 77572, data 11832, bss 16456
(about 87 KiB flash, 27.6 KiB static RAM of 144 KiB).
Watchdog, LED patterns, bootloader endpoint (2026-11-27): text 64932,
data 6200, bss 10592 (about 69 KiB flash, 16.4 KiB static RAM).
As of the host-loss watchdog (protocol 9, 2026-11-27): text 64960, data
6192, bss 10560 bytes (`arm-none-eabi-size`), so about 69 KiB flash (text +
data) and 16.4 KiB static RAM; the rest of the 144 KiB is stack.
Configuration gate (protocol 8): text 62852, data 6168, bss 10536. Driver
bus and explicit enables (protocol 7): text 61520, data 6168, bss 10536.
Before (inputs and power-output holding): text 54292, data 6040, bss 10124. The 6 KiB `.data` is
the device static (`motion::DEVICE`, initialised as `None`, which is not
all-zero, so it is copied from flash); the device itself is mostly the four
32-slot segment queues. Previously (USB link only): text 35728, data 80,
bss 4352.

The flash region in the generated `memory.x` is `0x0800_0000 + bootloader
offset` with length `flash-kib * 1024 - offset`. For the SKR Mini E3 V3.0 that
is `0x0800_2000`, length `0x7e000`. **If the chip on your board is an
STM32G0B1RCT6 (256 KiB)**, build with `flash-kib "256"`, or change
`flash-kib 256` in the board file (and, to be exact, `mcu "STM32G0B1RC"` plus
`--no-default-features --features stm32g0b1rc`; that combination is verified to
build). The RE and RC differ only
in flash size, so either build runs on either chip as long as the image fits.

## Segment queue depth

Each motor's segment queue holds 127 segments (`motion::QUEUE_DEPTH`),
the most a device may advertise (`kiseki_proto::MAX_QUEUE_DEPTH`: the
8-bit sequence and completion counts stay unambiguous up to it). At that
depth the host's planner spends a quarter of the queue time on a burst
and the rest at a steady rate (`docs/host-architecture.md`, "Segment
rate limits"); at 64 it charges more cautiously, and dense short moves
run slower. The STM32F103 keeps 64: its 20 KiB of RAM leaves the Sovol
Zero toolhead image 5.3 KiB of stack at that depth, and 127 would take
another 3 KiB of it.

A slot is 48 bytes; fw-core's shared state is 2200 bytes plus 6192 per
motor at depth 127 (3168 at 64). Statics and the stack left beside them,
from the linked test-config images (`llvm-nm`, `SHARED` and
`_stack_start - _stack_end`):

| image (test config) | chip | motors | `SHARED` | stack |
|---|---|---|---|---|
| `skr` | G0B1RE | 4 | 26.3 KiB | 98.1 KiB |
| `trident-tool` | G0B1CB | 1 | 8.2 KiB | 122.8 KiB |
| `manta-sockets` | H723 | 8 | 50.5 KiB (DTCM) | 74.2 KiB (DTCM) |
| `zero-main-precise-dma` | H750 | 3 | 20.3 KiB (DTCM) | 105.1 KiB (DTCM) |
| `skr-pico` | RP2040 | 4 | 26.3 KiB | 81.8 KiB |
| `octopus-f446` | F446 | 8 | 50.5 KiB | 67.2 KiB |
| `sv06-ace-main` | GD32F425 | 4 | 26.3 KiB, UART ring 32 KiB | 48.3 KiB |
| `zero-toolhead-eddy-lis2dw` | F103 (depth 64) | 1 | 5.2 KiB | 5.3 KiB |

On the H7 the queues sit in the DTCM with the stack ("H7 memory"). The
UART link's receive ring is sized from the depth ("UART link"). The
host's in-flight limit (`kiseki_proto::MAX_REQUESTS_IN_FLIGHT`, 128
unanswered requests per device) does not bound the queue fill: credits
do, and a request is answered within the link's round trip, long before
the queue it filled drains.

## PWM outputs: hardware timer or software (ksk-l3nj)

A board `pwm-output` with `pwm="TIMx_CHy"` (board file;
`docs/board-definition.md`) is driven by that timer's PWM output; every other
PWM output stays on fw-core's
software PWM (100 Hz, edges on the thermal chore's grid). Heaters are always
software. Design, safety paths and the per-board pin table: `docs/thermal.md`
"PWM outputs: hardware timer or software".

* Build options: `hardware-pwm "on"` (default) or `off` (every PWM
  output on software PWM; printer config `firmware { hardware-pwm #false }`). A `bench-stream` image
  never sets a timer up (no PWM output pin is written there). The build fails
  with a message naming the `pwm-output` when the
  board file asks for a timer this firmware uses (TIM2 device tick,
  Embassy's time driver: TIM4 on the G0B1, TIM3 on the H723, G0: TIM16 CAN nonce entropy), one it cannot drive
  (only 16-bit TIM1, TIM3, TIM4, TIM8, TIM15, TIM16, TIM17), a channel the
  timer lacks, a channel twice or one timer at two frequencies.
* Generated in `board.rs` (`kiseki_fw_support::tables::hw_pwm_render`):
  `HW_PWM`, `hw_pwm_init!` (each timer via `hal::pwm_timer!`: clock
  on, PSC/ARR from `kiseki_fw_support::pwm::Timing`, PWM mode 1 with compare
  preload at compare 0, polarity from `active-low=`, update event, MOE where
  the timer has one, counter on, then the pin moves from its inactive GPIO
  output to the timer's alternate function), `hw_pwm_write` (one CCR store
  from the motion interrupt's thermal chore, divide-free compare) and
  `hw_pwm_safe` (compare 0 and an update event; called by
  `force_safe_levels` and `BoardHal::all_off`, so every forced-safe path
  covers it) and `hw_pwm_park` (each hardware-PWM output pin back to a
  GPIO output at its inactive level; `hal::force_safe_terminal`: panic,
  HardFault, unhandled exception, bootloader entry). The boot log prints
  each PWM output's timer, frequency and counts.
* Timer clock: read from Embassy at start-up. On the G0, TIM1 (no board
  uses it yet) can be clocked from PLLQ (RCC_CCIPR TIM1SEL); its timing is
  right only if Embassy's clock frequency honours that: check the boot log
  line the first time a G0 board uses TIM1. The timers are not frozen
  under a halted debugger.
* Frequency range and resolution: `pwm-hz` 10..=50 000 (default 100). G0
  (64 MHz timer clock): 100 Hz = divider 10, 64 000 counts per period;
  25 kHz = 2 560; 50 kHz = 1 280. 0 % and 100 % are exact (compare 0;
  compare = period, above ARR).
* Not run on hardware: hwtest 174 and 175.
* **RP2040** (`kiseki-fw-rp`, `pwm="PWM<s>_<A|B>"`, the pin's own slice
  channel): `kiseki_fw_support::tables::rp2040_power` builds the table
  (one frequency per slice, the channel the pin's), `pwm::Rp2040Slice`
  the divider (integer 1..=255) and TOP from `clk_sys` (125 MHz: 100 Hz
  = divider 20, 62 500 counts; 25 kHz = 5 000; 10 Hz = divider 191);
  `power.rs` resets the PWM block and starts each slice at compare 0
  (an active-low channel inverted; the reset's latched compare until
  the first wrap, the written one after) before the pin selects the PWM
  function, writes one CC per
  duty change from the motion interrupt, and `power::force_off` (compare
  0 on every slice, inactive from the next wrap) is part of the
  recoverable force; the terminal force's pad override needs no park
  step. `hardware-pwm "off"` puts every fan on software PWM through SIO.
  A `motors-only` image refuses `hardware-pwm`. Not run on hardware:
  hwtest 434.

### Bench test PWM outputs (`test-pwm-outputs`)

For measuring without switching a real board output:
`--set test-pwm-outputs=<pin>[:TIMx_CHy[:hz]],...` (one to four, free MCU pins)
makes those pins this image's PWM outputs 0, 1, ... (active high; hardware
PWM on the named channel, software PWM without one) and keeps the board's own
PWM outputs held inactive and unswitchable. Not with `bench-stream` (it drops
PWM output commands). On the SKR's EXP1 (DS13560 Rev 6 Tables 15/16, p. 58-59): PB9 has
TIM17_CH1 (AF2) and TIM4_CH4 (AF9); PB8 has TIM16_CH1 (reserved: CAN nonce
entropy) and TIM4_CH3 (AF9); PB5 only TIM3_CH2 (free since ksk-8syf, but the build's time driver is TIM4: TIM4 is refused). So:

```sh
# hardware PWM on PB9 (TIM17_CH1, 100 Hz) as output 0, software PWM on PB8 as output 1
cargo fw build --board btt-skr-mini-e3-v3.0 --set test-pwm-outputs=PB9:TIM17_CH1,PB8
# the same at 25 kHz
cargo fw build --board btt-skr-mini-e3-v3.0 --set test-pwm-outputs=PB9:TIM17_CH1:25000,PB8
# a general-purpose timer instead (TIM3_CH2 on PB5; TIM4 is the time driver)
cargo fw build --board btt-skr-mini-e3-v3.0 --set test-pwm-outputs=PB5:TIM3_CH2,PB8
```

Set a duty from the host without any printer config (no heater, no motor):
`ks-device --serial /dev/ttyACM0 pwm <index> <duty> [--hold SECS]`, duty as
`0..1`, `N%` or `A/B` (`1/255`). The spec enters the device build hash
reported by identify, so every test-PWM-output image differs from the normal
image (a printer config's bring-up refuses it) and from the others. The
test pins must be free: on-board use, motor pins, the driver bus
(TMC UART) and the build's other pins are refused.

### Addressable LEDs (`neopixel`, `test-neopixel`)

The board file's `neopixel "<name>" pin= timer="TIMx_CHy[N]"` is the
chain's data line: the timer makes one bit per period and DMA1 channel 3
reloads its compare register once per bit (`src/neopixel.rs`, STM32G0
only; `docs/thermal.md` "Addressable LEDs" for timing, the motion-tick
argument and pin states). One chain per device, frame buffer 256 bytes.
Build checks: the timer must be TIM1, TIM16 or TIM17 (main output enable
and an update DMA request, RM0444 Rev 6 Table 55), not a timer the build
uses itself (G0: TIM2, TIM4, TIM16) and not a hardware-PWM output's timer;
the pin/channel/AF is checked against the chip table like a `pwm-output`'s
`pwm=`. Further `neopixel` pins of the board rest low.

* The driver is built only when the config declares a `neopixel` on the
  device (`neopixel "led" output="main:Neopixel1" { count 1; }`;
  `cargo fw` then writes the option `neopixel` as the board's chain,
  otherwise `off`). On the EBB36 the image with the chain is above the 85 %
  size budget (104 156 bytes without it, +4.6 KiB with it; `--set
  size-budget-pct=N` for an experiment).
  `off` leaves the LED code out of fw-core's request handling (the
  device answers `kiseki/led/info` with "unknown key").
* RP2040 (`kiseki-fw-rp/src/neopixel.rs`): a `neopixel` without
  `timer=`; PIO1 state machine 0 makes the waveform and DMA channel 0
  feeds it the colour bytes (`docs/rp2040.md` "RGB LED chain"). Any GPIO
  works; the same fw-core LED port, frame buffer and reset gap.
  `test-neopixel` is not built there.
* H723: no driver yet (bean ksk-zp13). The Octopus's `neopixel` names
  no timer function, so PB0 is not touched (a reset input into the
  board's buffer) and the build says nothing.
* The LED state (2 x 256 bytes) and the waveform live only in an image
  with the driver: an image without it (no `neopixel` declared, or a
  family without the driver) has none of the LED RAM or code (EBB36:
  103 884 + 272 bytes, 4 bytes less than before the branch).

**Bench test chain** (`--set test-neopixel=<pin>:TIMx_CHy[N]`): the
chain's data line moves to a free pin the analyser reaches, the board's
own neopixel pin rests low. On the SKR's EXP1: PB9 = TIM17_CH1 (AF2,
DS13560 Rev 6 Tables 15/16, p. 58-59; `TIM17_UP` is DMAMUX request 49,
RM0444 Rev 6 Table 55, p. 298); PB8's TIM16 is reserved and PB5 has
only TIM3, which the driver cannot use. The spec enters the device build
hash like test PWM outputs (a printer config's bring-up refuses the image).

```sh
cargo fw build --board btt-skr-mini-e3-v3.0 --set test-neopixel=PB9:TIM17_CH1
ks-device --serial /dev/ttyACM0 led info
ks-device --serial /dev/ttyACM0 led ff0000 00ff00 0000ff        # raw bytes in wire order
ks-device --serial /dev/ttyACM0 led 00ff00 --repeat 50 --every 5
# motion tick with continuous frames (bench image, hardware test #183)
CARGO_TARGET_DIR=target-bench cargo fw build --board btt-skr-mini-e3-v3.0 --set test-neopixel=PB9:TIM17_CH1 --features bench-stream
ks-device --serial /dev/ttyACM0 tick-bench --profile all --config configs/printers/ender3-skr-mini-test-fixture.kdl --gcode data/test-data/test-print.gcode --leds 5
```

### Boot-stage marker (`boot-marker`)

`--set boot-marker=<pin>` (a free pin, as for test PWM outputs; for test and
bench images) drives that pin at named boot stages so an analyser shows
where in the boot another pin changes (`main.rs`): high at the first
statement of `main`, low once `safe_outputs_early` has driven every power
output inactive, high after `embassy_stm32::init`, low after the power
outputs are held (`hold_power_outputs!`), high after the PWM timers are set
up, then left high. The pin enters the device build hash (a printer
config's bring-up refuses the image). Hardware test #174b:

```sh
cargo fw build --board btt-skr-mini-e3-v3.0 --set test-pwm-outputs=PB9:TIM17_CH1,PB8 --set boot-marker=PB5
```

## Bench image (`bench-stream`)

A build for measuring the motion tick on the bench with motors
streaming, unattended, with the motor supply on and motors wired, and
nothing able to move (user decision 2026-11-28: build it, with the real
pin writes included). This section is the STM32 images'; the RP2040's
(the SKR Pico, on the `motors-only` image) is in `docs/rp2040.md`, "Tick
statistics and the bench image".

```sh
CARGO_TARGET_DIR=target-bench cargo fw build --board btt-skr-mini-e3-v3.0 --features bench-stream   # SKR Mini E3 V3.0, opt-level 2
CARGO_TARGET_DIR=target-bench-s cargo fw build --board btt-skr-mini-e3-v3.0 --set opt-level=s \
    --features bench-stream                                                       # the same at opt-level "s"
CARGO_TARGET_DIR=target-bench-ebb36 cargo fw build --board btt-ebb36-v1.2 --config-node 'firmware { log #true; }' --features bench-stream   # EBB36 (CAN), level s, logging on
```

ELFs: `target-bench/thumbv6m-none-eabi/release/kiseki-fw-stm32`,
`target-bench-s/thumbv6m-none-eabi/release/kiseki-fw-stm32`,
`target-bench-ebb36/thumbv6m-none-eabi/release-small/kiseki-fw-stm32`.
Run with `ks-device --serial DEV tick-bench` (`crates/kiseki-device/src/bench.rs`,
hardware test 163).

What the image guarantees (every difference from the normal image is a
`bench-stream` cfg at one of these points, or fw-core's `bench` feature
which `bench-stream` turns on; with the feature off the normal image's
motion tick and step code disassemble as before the bench work, up to
literal-pool addresses):

| site | bench image |
|---|---|
| `hal.rs` `StepOutput::set_enabled` | a separate empty function: the ENABLE pin is never written. It keeps the inactive level `safe_outputs_early` and `MotorPins::new` gave it at boot; the only other writers (`all_off`, `force_safe_levels`) drive it inactive |
| `hal.rs` `StepOutput::driver` | `None`: no driver register bus, so fw-core's "driver configured" gate does not apply (it gates only motors with a bus) and every `kiseki/driver/*` request is refused (`NoBus`): no UART datagram is ever sent to a driver |
| `hal.rs` `Thermal::set_heater`, `set_pwm_output` | the pin write is skipped (behind `core::hint::black_box(false)`, so the optimiser keeps the work before it); the pins stay at their boot-time inactive level. Heater and PWM output counts are the board's, so the thermal chore (ADC sampling, PWM bookkeeping, reports) runs as in the normal image |
| fw-core `link.rs` (feature `bench`, `Config::bench`) | `kiseki/heater/cfg` and `kiseki/pwm/cfg` refused (`ThermalError::Bench`): no heater is ever armed, no fan link set; `kiseki/heater/set` and `kiseki/pwm/set` dropped |
| `hal.rs` `Clock::timing`, fw-core `kiseki/system/timing` | answered (normal images: `UnknownKey`); statistics windows for it and the 10 s log (`hal::Window`, `status.rs` `log_stats`) exist only here |
| `hal.rs` `DeviceIdentity::firmware_version` | `0.1.0-bench` (shown by `ks-device identify`) |
| `main.rs` `CoreConfig::bench` | `true`: `kiseki/system/info` reports `bench: true` (the host's `tick-bench` refuses any other device); boot log `BENCH IMAGE (bench-stream): ...` (warn) |
| `status.rs` `pattern` | host connected: one 300 ms flash, one 100 ms flash, then 1 s dark (instead of the slow blink) |

Everything else is the normal image: fw-core's evaluator, queues,
credits, the step-slot code and its timing writing STEP and DIR through
BSRR, the thermal chore, the overrun monitor and guard (`Late`,
`TickOverrun`), lock-outs, host-loss, faults and the IWDG.

What the measured tick then excludes: the GPIO stores for heater and PWM output
pins (a few cycles each) and, because no heater can be configured
without arming it, the per-heater safety checks (`thermal::check`: range,
jump, stuck, runaway) that a print runs on every report; the thermal
chore's ADC sampling, report assembly and PWM bookkeeping (at duty 0) are
included. Fan links (forced outputs) are excluded likewise.

Tick equivalence (SKR, level 2, `llvm-objdump` of both builds,
literal-pool words ignored): the normal image's `SysTick` (3244
instructions), `emit_pending`, `pulse_run_one`, `all_off`, `TIM3_TIM4`,
`HardFault` and `DefaultHandler` are instruction for instruction those
of `main` before the bench work. The bench image's `SysTick` calls
exactly the same functions as the normal one (`thermal::check`,
`Pwm::advance`, `Pwm::set_duty`, `__aeabi_uldivmod`, ...) and is 156
instructions shorter (3088), the inlined heater and PWM output GPIO stores (6
fewer BSRR stores, with their pin-mask arithmetic); `emit_pending`
(STEP/DIR), `pulse_run_one`, `all_off`, `TIM3_TIM4`, `HardFault` and
`DefaultHandler` are identical (the bench statistics windows live in a
static outside `BoardHal`, so its layout is the normal one).

The TMC2209's UART and registers stay accessible while ENN is high: the
datasheet's application figure says to start with ENN high and set GCONF
before enabling the driver (TMC2209 datasheet Rev. 1.09 p. 12), and the
normal firmware configures every driver over UART before it enables it.
The bench image nevertheless sends no UART traffic by design: driver
configuration is not on the per-tick path, so leaving it out changes
nothing the measurement is for. GCONF bit 9 `test_mode` would make the
driver treat ENN as enabled (p. 23); it resets to 0 at power-on and
Kiseki's host never sets it.

**Why nothing can move.** Every supported board drives its motors with
TMC2209s whose ENN input switches the power stage off, all motor outputs
floating, when high (TMC2209 datasheet Rev. 1.09 p. 9;
`docs/tmc2209.md`); the board files give every `enable` as active-low
(SKR Mini E3 V3.0: PB14, PB11, PB1, PD1; EBB36: PD2), so the inactive
level the image holds is high. STEP and DIR pulses into a disabled
TMC2209 move nothing. What could contradict it on a board: a wrong
`active-low` in the board file (then the "inactive" level enables the
driver; every image would energise the motors at boot, which hardware
test 20 checks), an EN line strapped or solder-bridged to GND, or a
driver module of another kind (an external driver with an inverted
enable, a driver without ENN). The SKR Mini E3 V3.0 and the EBB36 have
the drivers on board, each with its own EN pin.

### Tick code guard and bench variants (ksk-t9n3)

`fw/check-tick-code.sh <elf>` (in `scripts/check-fw.sh`, right after the
build of each test config whose header names `tick-code`: the SKR images,
the EBB36 eddy probe + accelerometer image, the Sovol Zero toolhead's, and
the burst images with STEP on several ports, the SV08 main board's and
the G0 fixture `full/g0-burst-ports.kdl`, where it also fails an
`emit_pending` that calls anything: the several-port slot loop must be
inlined into it, in RAM on the G0)
disassembles the image and fails if
`motion::run_chore` (the chore of the tick, out of line; since ksk-dhie
step 3 the fast path is inlined into `SysTick`), `motion::start_segment`,
`motion::segment_done`, `SysTick`, `BoardHal::emit_pending` or `pulse_run_one` call a
wide-arithmetic helper (`__multi3`, `__aeabi_lmul`,
`__aeabi_[u]ldivmod`, the 32-bit `__aeabi_[u]idiv[mod]`, the 128-bit
helpers; `bl` and `blx <symbol>`) beyond the allowed ones (the allowed
counts are maxima since 2026-11-30, so an image with less
instrumentation, such as the `bench-lean` precise-ring image, passes; SysTick: one
`__aeabi_uldivmod`, the thermal chore, and one `__aeabi_uidiv`, the
entry-lateness statistics) or grow beyond their bounds (lines of code,
literal words included). Symbols are matched demangled by path, so
hashes do not matter. It does not see: callees of the listed functions
(a helper call moved into a new out-of-line function passes until that
function is listed), calls through a register, and images other than the
SKR. Counts at `b3bd30b7`: fast_path_busy 1482, start_segment 145,
segment_done 143, SysTick 3453, emit_pending 638, pulse_run_one 50.
Bounds are tight as of ksk-dphk (fix round, 2026-12-01: start_segment
195/200, segment_done 176/180, SysTick 3397/3550, emit_pending 630/700):
the next change to the segment path will likely trip them; raise a bound
only with the reason and a review, never to make the check pass.

To change a bound or the allowed set: build (`cargo fw build --test-config fw/test-configs/skr.kdl`),
run the script, read the counts it prints, edit `CHECKS` in the script in
the same change that grew the code, with the reason in the commit
message (and a bench run if the per-tick path grew). An allowed helper is
added only with its call site named in the script.

Normal-image cost of the statistics (review minor 7): the entry-lateness
bookkeeping (`hal.rs` `note_tick_entry`, the grid arithmetic in
`kiseki_fw_support::tick_grid`, inlined) is in every image except
`bench-lean`: a lost-tick counter on every tick and a 32-bit division,
only when an entry is a whole period or more late. Hardware numbers
attributed to "statistics fixes" in #163 include it.

Bench variants (SKR, level 2, each into its own target dir; #163 says
what each comparison isolates). The tick runs from SRAM by default (see
"Tick from SRAM"); `tick-in-ram "off"` builds it from flash:

```sh
CARGO_TARGET_DIR=target-bench4 cargo fw build --board btt-skr-mini-e3-v3.0 --features bench-stream    # full instrumentation, tick from SRAM (default)
CARGO_TARGET_DIR=target-bench4-flash cargo fw build --board btt-skr-mini-e3-v3.0 --config-node 'firmware { tick-in-ram #false; }' --features bench-stream # the same from flash
CARGO_TARGET_DIR=target-bench4-lean cargo fw build --board btt-skr-mini-e3-v3.0 --features bench-lean # per-tick statistics compiled out except the whole-tick cost
```

(Earlier rounds: `target-bench` at `18f917c2`; `target-bench2`,
`target-bench-lean`, `target-bench-ram` at `fe319bc0`; `target-bench3*`
at `b3bd30b7`, where `tick-in-ram` was a bench-only Cargo feature.) ELF:
`<dir>/thumbv6m-none-eabi/release/kiseki-fw-stm32`. `bench-lean` implies
`bench-stream`.

## Tick from SRAM

User decision 2026-11-29 (DECIDED): running the motion tick's code from
SRAM is a board build option, default on. Measured on the SKR (#163,
bench3 images): one moving motor's tick typical 124 -> 98 device ticks,
fast path 79 -> 63 (the G0 runs SRAM with no wait states, flash with 2
at 64 MHz).

* **Option.** `mcu { tick-in-ram #true|#false }` in the board file
  (`docs/board-definition.md`; not in the board hash), absent = the
  family's default: on for the STM32G0 (every SKR and EBB36 image,
  size profile included), off for the H723 (see below).
  `tick-in-ram "on|off"` overrides it for one build. `#true` on a
  family without support fails the build.
* **Placement** (`build.rs` `ramtext_sections`): an output section
  `.kiseki_ramtext` inserted before link.x's `.text` (`INSERT BEFORE
  .text`, so its input patterns win; no `#[link_section]`, fw-core
  untouched), VMA at the start of RAM, load image in FLASH right after
  the vector table (`_stext` moved past it), so it is ordinary flash: the
  size budget counts it and a `.bin` has no padding. Contents
  (`RAMTEXT_FUNCTIONS`): `SysTick` (with the fast path inlined since
  ksk-dhie step 3; `Device::fast_path_busy` before),
  `motion::start_segment`, `motion::segment_done`, `motion::step_out`,
  `BoardHal::emit_pending`, `step::pulse_run_one`, each named by its
  v0-mangled path (length-prefixed identifiers; wildcards only for crate
  disambiguators, generic arguments and the `.text.unlikely.` prefix of
  `#[cold]` functions) with an `ASSERT` per function that it matched (a
  rename or an inlined function fails the link) and ASSERTs on the
  placement. lld adds long-branch thunks for calls between flash and RAM.
* **Boot copy** (`src/ramtext.rs`, the one `unsafe` item, listed in
  `docs/decisions.md`): first thing in `main` (after the early safe
  levels), before the watchdog and before SysTick is started: a word
  copy, then a read-back of every word against the load image. A
  mismatch is boot check `RAM_CODE` (9): the device is locked out
  (`BootCheck`, as every boot check), the motion interrupt is never
  started (its vector points into this RAM) and the watchdog is not
  started (the supervisor feeds it only while the tick runs), so the
  board comes up on its link, locked out, and nothing jumps into the
  RAM code. Test build: `--features boot-ramtext-test` fakes the failure.
* **Check tool.** `check-tick-code.sh` takes the function ranges from the
  symbol table (the section's marker symbols hide the local names in
  objdump's labels) and counts a call through a long-branch thunk as a
  call to its target; counts are the same from flash and from SRAM.

Sizes 2026-11-29, after the review-round-4 fixes (`llvm-size`, bytes;
text includes the load image;
flash used = text + data; RAM used = RAM code + data + bss, the rest of
the 144 KiB is the stack):

| image | tick | text / data / bss | RAM code | flash used (of the app region) | RAM used / left |
|---|---|---|---|---|---|
| SKR (release) | flash | 141 512 / 16 488 / 22 336 | 0 | 158 000 (30.6 %) | 38 824 / 108 624 |
| SKR (release) | SRAM | 142 296 / 16 488 / 22 336 | 12 924 | 158 784 (30.8 %) | 51 748 / 95 700 |
| SKR + probe (`i2c-bus "EXP1.4,EXP1.5"`) | flash | 141 536 / 16 488 / 22 336 | 0 | 158 024 (30.6 %) | 38 824 / 108 624 |
| SKR + probe | SRAM | 142 304 / 16 488 / 22 336 | 12 924 | 158 792 (30.8 %) | 51 748 / 95 700 |
| EBB36 CAN (`build-small`) | flash | 100 324 / 272 / 19 080 | 0 | 100 596 (81.9 %) | 19 352 / 128 096 |
| EBB36 CAN | SRAM | 100 980 / 272 / 19 080 | 8 408 | 101 252 (82.4 %) | 27 760 / 119 688 |
| EBB36 USB | flash | 98 284 / 184 / 17 968 | 0 | 98 468 (80.1 %) | 18 152 / 129 296 |
| EBB36 USB | SRAM | 98 856 / 184 / 17 968 | 8 428 | 99 040 (80.6 %) | 26 580 / 120 868 |
| EBB36 CAN + probe | flash | 111 944 / 272 / 19 664 | 0 | 112 216 (91.3 %) | 19 936 / 127 512 |
| EBB36 CAN + probe | SRAM | 112 576 / 272 / 19 664 | 8 232 | 112 848 (91.8 %) | 28 168 / 119 280 |

Flash delta of SRAM execution: +0.6 to +0.8 KiB (thunks, the copy and
check); RAM: +8.2 KiB (EBB36, size profile) to +12.6 KiB (SKR). RAM
left assumes the whole 144 KiB minus the Katapult slot (8 B) for the
stack; nothing else bounds it. The session-bounded, waker-driven wait
for a transmit slot (review round 4, `kiseki_fw_support::tx_room`)
replaced the 50 us polling wait and gave no flash back: against
`e52ca555` (tick from SRAM) it costs SKR +1 684 B, EBB36 CAN +1 100 B,
EBB36 USB +1 116 B, EBB36 CAN + probe +916 B (waker registry and
session end about 0.6 KiB, the select against the line state and the
USB write abort, the CAN split of reassembly and handling); bss +72 to
+96 B. RAM code columns are those of `e52ca555` (the tick code did not
change: `check-tick-code.sh` counts the same fast path).

**H723: off, OPEN.** Not implemented: the M7 runs flash code through the
ART/cache and has ITCM (zero-wait-state instruction RAM at 0x0000_0000)
where a copy would go, so neither the gain nor the mechanism carries over
from the G0, and nothing is measured. `tick-in-ram #true` fails the H723
build. Recorded OPEN in `docs/decisions.md`.

## Execution contexts (ksk-dhie step 3)

`docs/proposals/firmware-contexts-proposal.md` section 13 has the design and the
list of remaining interrupt-masked sections. In short:

* `motion::install` splits fw-core's `Shared` (a `StaticCell`, .bss) once
  into `MotionCtx` (stored with the motion half of the HAL in `MOTION`,
  used by SysTick alone) and `LinkCtx` (with the link half in `LINK`, a
  `ThreadModeRawMutex` mutex: masks nothing).
* SysTick: liveness note, then (not tripped) `MotionCtx::fast_path`
  inline, `motion::run_chore` out of line, step-overrun and tick-overrun
  checks, the guard, then a pending statistics request
  (`hal::STATS`). Tripped: safe levels and `MotionCtx::intake_only`
  (answers forwarded requests), nothing else.
* Thread mode: USB/CAN receive loops handle a request only once
  `motion::link_ready` (the ring pumped, every forwarded command taken in)
  and a TX slot is free; a host session end waits (at most 2 ms) for
  the old session's answers and drops them before TX is cleared
  (`motion::end_session`). Boot lock-outs are latched on `MotionCtx`
  before SysTick starts; the after-start priority re-check forwards its
  lock-out (`LinkCtx::lock_out`, latched by M on its next tick). If the
  motion interrupt never started (boot check `RAM_CODE`), thread mode
  runs `intake_only` itself.
* Statistics: `kiseki/system/timing` (bench image) and the 10 s log ask
  the interrupt for a snapshot and wait at most four motion periods; the
  interrupt resets its own maxima when it serves one. The per-site
  "holds" are now thread-mode link-lock holds (they no longer delay M).
* Sizes (2026-11-29, `size`, text / data / bss, flash used = text + data;
  tick from SRAM as by default): SKR 146 680 / 184 / 24 840
  (146 864, 28.5 %; RAM code 9 316; .data 16 488 -> 184: the
  `Option<Device>` static's initial image is gone), SKR bench image
  152 200 / 184 / 25 472, EBB36 CAN 103 112 / 272 / 14 208 (103 384,
  84.1 %, budget 85 %), EBB36 USB 101 160 / 184 / 13 096 (101 344,
  82.5 %), **EBB36 CAN + probe 115 416 / 272 / 14 792 (115 688, 94.1 %):
  over its 92 % budget by 2 639 bytes, does not link** (the step-3
  round-1 base was 113 956, already over by 907; not raised, OPEN for the
  user).
* Sizes after the review fix round (flash used = text + data): SKR
  146 544 (-320), EBB36 CAN 101 920 (-1 464), EBB36 USB 100 172
  (-1 172), **EBB36 CAN + probe 114 560: still over its 92 % budget by
  1 511 bytes** (was 2 639), H723 136 356. Saved: `motion::install` out
  of line with the halves never dropped (`ManuallyDrop`, no drop glue for
  `BoardHal`/`BoardLink`), `IrqCell::install_with` (built in place),
  `end_session`'s wait out of line. Measured and rejected:
  `with_link_at` out of line (generic `#[inline(never)]`: +1 980 B;
  `&mut dyn FnMut` body: +3 240 B: the closures then stop inlining into
  the task state machines), package-level `opt-level = "z"` for the
  non-tick dependencies (+2 160 B).

## Interrupt priorities

The scheme of `docs/proposals/firmware-contexts-proposal.md` section 2, step 1
(ksk-dhie): set explicitly at boot, the same logical levels on every chip
(`kiseki_fw_support::irq_prio`, host-tested):

| level | G0B1 (M0+, 2 bits) | H723 (M7, 4 bits: its top four of 16) | what |
|---|---|---|---|
| 0 | 0x00 | 0x00 | SysTick: the motion tick |
| 1 | 0x40 | 0x10 | free: the future housekeeping interrupt (step 4) |
| 2 | 0x80 | 0x20 | every NVIC line: USB (`USB_UCPD1_2` / `OTG_HS`), FDCAN IT0 and IT1 (EBB36), embassy's time driver (`TIM3_TIM4` / `TIM3`), the driver-bus USART, the probe I2C and its DMA channels, every other DMA line embassy unmasks in `init` |
| 3 | 0xC0 | 0x30 | free (a future interrupt executor for link work) |
| thread | | | Embassy thread executor (link, supervisor, ADC, buses, probe) |

With precise-ring step output (every STM32, "Precise-ring step output"
below): 0 TIM2 (step events), 1 SysTick, 2 every other line
(`irq_prio::Scheme::precise_ring`).

How (`src/chip/<family>.rs`, called from `main` straight after
`embassy_stm32::init` and before SysTick starts):

* `hal_interrupt_config`: embassy-stm32 0.6.0 sets the DMA lines' priority
  itself in `init` from `Config` (`bdma_`/`dma_`/`mdma_interrupt_priority`,
  default P0; `src/dma/dma_bdma.rs` lines 443-456); set to the HAL level
  through `chip::hal_priority()`.
* `set_interrupt_priorities`: every implemented NVIC line (G0B1 31 lines,
  H723 163, both checked at compile time against stm32-metapac 21.0.0's
  last `Interrupt` variant) to level 2 by direct IPR stores, then SysTick
  to level 0 (`SCB::set_priority`). Nothing else in the firmware or
  embassy sets a priority afterwards: embassy's `enable` only unmasks
  (embassy-hal-internal 0.5.0 `src/interrupt.rs` line 151), and the CAN
  link sets FDCAN IT0 and IT1 to the HAL level again
  (`can_link::set_can_priorities`).
* **Never a named `Priority::P<n>`** (ksk-azro): embassy-stm32 0.6.0
  enables embassy-hal-internal's `prio-bits-4` for every chip, so
  `Priority::P2` is the byte 0x20 on the G0B1 too, which its two
  priority bits store as 0x00, level 0. The CAN link did exactly that
  until ksk-azro: every EBB36 CAN image latched `InterruptPriority`
  detail 22 (line 21, TIM16/FDCAN1_IT0) at the "after start" re-check
  (hwtest 268). Every priority handed to embassy goes through
  `chip::hal_priority()` (`irq_prio::embassy_stm32_byte`, which fails the
  build for a chip the enum cannot carry); the host test
  `irq_prio::tests::no_named_embassy_priorities_in_firmware` fails on any
  `Priority::P` in the firmware sources, and
  `g0_can_image_lines_after_driver_start` checks a driver's store on
  every G0B1 driver line (`irq_prio::G0B1_DRIVER_LINES`, line numbers
  checked against embassy-stm32 in `chip/g0.rs` at compile time),
  including both FDCAN lines.
  Before this, every line was at its reset value 0, equal to SysTick
  (FDCAN IT0 was P1, IT1 0).
* Log line `interrupt priorities read back (boot, levels of N): SysTick 0,
  NVIC lines 0..31 min 2 max 2 (0 not at 2; first None)` (H723: `0..163`),
  read from the registers, at boot and again 2 s after start (`after
  start`: the link, buses and probe have created their drivers by then).
  Any other result (or no core peripherals to run the check) latches
  `InterruptPriority` (`System`, `Shutdown`, locked out until reset like
  `TickOverrun`: motion, enables, heating and configuration refused) and
  logs an error, but the board keeps running and the link comes up, so
  identify, the fault report and `kiseki/bootloader/enter` work. The
  status LED shows four flashes (PROPOSED). A wrong
  priority is not a hazard by itself (pins are safe; it changes jitter).
* **A dependency upgrade (embassy-stm32, embassy-hal-internal, cortex-m,
  stm32-metapac) must re-verify** that nothing sets a priority after
  `init` (the read of 0.6.0 / 0.5.0 / 0.7.10 / 21.0.0 above), that the
  DMA `Config` fields still exist, and that `NVIC_LINES` still matches;
  the after-start re-check catches a driver that changes one at creation,
  not one that changes it later.

What changes: SysTick preempts a running HAL handler instead of waiting
for it, so a handler's body no longer delays the motion tick; only
critical sections still do (the TX channel, embassy's
internal state locks such as the whole FDCAN interrupt body, the software
UART's byte timing). Checked for handlers that assumed they could not be
preempted by SysTick:

* Nothing SysTick touches is shared with a HAL handler: since ksk-dhie
  step 3 SysTick owns `MotionCtx`, the motion half of the HAL, the overrun
  guard and the supervisor watch (`MOTION`), and shares only fw-core's
  single-writer words and rings with thread mode, plus single-writer
  atomics (`TICK_TRIPPED`, `MOTION_TICKS`, the statistics mailbox) and the
  `LINK_WORK` signal.
  The HAL handlers (embassy USB, FDCAN, time driver, buffered USART, I2C,
  DMA) touch only their own driver state and wakers, under embassy's own
  critical sections, and SysTick calls none of those drivers (no
  `embassy_time`, no USB or CAN access; it only queues into `TX`).
* Triggered stops and Triggered/GroupStopped messages are produced inside
  SysTick into fw-core's transmit ring; thread mode pumps them into `TX`
  and the CAN and USB transmit tasks drain it. No CAN stop broadcast exists in firmware yet
  (`docs/triggered-stops.md`, design). Unchanged.
* Logger: exceptions still nest strictly (a preempted handler resumes
  only after the preempting one returns), now up to three deep (thread,
  HAL handler, SysTick). The gate's owner is the context that started the
  frame; any context that finds it owned by another drops its line and
  counts it, whatever the depth. Unchanged rules; a HAL handler's line (at
  `DEFMT_LOG=info` only embassy warnings and errors) can now be the one
  SysTick finds busy.
* Overrun guard: SysTick is the top level, so nothing but a fault
  preempts its body; the cost it measures (TIM2 at entry to TIM2 at the
  end) includes nothing new and excludes nothing new. A HAL handler
  pending during the tick waits, as before (at equal priority SysTick won
  on its lower exception number anyway).
* Lateness attribution (`sites.rs`): the site is thread mode's mark. A
  late entry now means a critical section somewhere; one taken inside a
  HAL handler (for example the FDCAN drain) still shows the thread-mode
  site that handler interrupted, or `unmarked`, as before. Lateness from a
  HAL handler's body outside its critical sections is gone.

## Analyser mirrors and a hand-set step limit (bench)

**Mirror pins for a logic analyser** (any image, burst or precise): the
build option `step-mirror`, from a printer config's `stepper-mirror` node
([docs/config.md](../docs/config.md) "Analyser mirror pins") or, for a
bench image, `--set step-mirror=<marker>,<motor 0>,<motor 1>...` (not
both: `--set` on top of a config's mirrors is refused). MCU pin names;
`-` for no marker or no mirror on a motor; a motor's entry is `<step>`,
`<step>/<dir>` or `-/<dir>`. Each pin must be free; a STEP mirror is on
that motor's STEP port and switches in the same BSRR write as STEP, a
DIR mirror is on its DIR port and switches in the DIR write (burst: the
`set_dir` write; precise-ring: the precomputed DIR words). Their input slots
become unavailable. STEP pins may be on several ports (each mirror is
folded into its own port's word). In burst output the mirror bits are
folded into the edge words once per run of step slots, before the pulse
loop (`StepIo::port_word`), so the loop stores the same number of words
as without mirrors; an image without mirrors builds to the same code
(checked by comparing the SKR and Sovol Zero flash images). The test
config `fw/test-configs/skr-mirror.kdl` (normal set) runs the tick-code
guard on a G0 burst image with STEP and DIR mirrors;
`fw/test-configs/full/skr-precise-ring-mirror.kdl` builds the ring's DIR
mirror words. The mirrors are not in the safe levels: after a panic, fault or
lock-out the real STEP pins are forced inactive but a STEP mirror keeps
its last level, so a capture across a fault can show a high mirror with
the STEP pin low. On the SKR Mini E3 V3.0 use
`PB5,PB8,PB9` (STEP X PB13, Y PB10, Z PB0, E PB3 are all on port B):

| EXP1 pin | MCU | signal |
|---|---|---|
| 4 | PB8 | copy of motor 0's (X) STEP level, set and reset in the same BSRR write as the real STEP pin |
| 5 | PB9 | copy of motor 1's (Y) STEP level, same write |
| 10 | PB5 | marker: toggles at each motion tick's entry (burst and precise-ring alike; never in the step event interrupt) |
| 2 | GND | analyser ground |

Sample at 24 MHz or more (pulses are >= 375 ns). The real driver enables
stay off in bench images, so no motor moves (VM may stay off).

```sh
# (1) precise-ring bench image with mirrors, (2) burst bench image with the same mirrors
cargo fw build --board btt-skr-mini-e3-v3.0 --config-node 'firmware { step-output "precise-ring"; }' --set step-mirror=PB5,PB8,PB9 --features bench-stream
cargo fw build --board btt-skr-mini-e3-v3.0 --set step-mirror=PB5,PB8,PB9 --features bench-stream
```

On the Sovol Zero main board (K-631; built, not run on hardware) the
STEP pins are on three ports (X PE1, Y PD3, Z PA5) and the DIR pins on
two (X PD7, Y PD2, Z PA4). Free header pins on those ports
(`configs/boards/sovol-zero-main.board.kdl`): EXP1.1 PA8, EXP1.3 PA10,
EXP1.4 PA9 (port A); EXP1.7 PD8, PRESSURE.5 PD10, PRESSURE.6 PD9 (port
D); none on port E, so X STEP cannot be mirrored (its DIR can), except
in a precise-ring image, which may mirror it on another STEP port's pin
(PA10; "Precise-ring step output", "On the STM32H7"). The test
config `fw/test-configs/full/zero-main-mirror.kdl` builds this set:

| header pin | MCU | signal |
|---|---|---|
| EXP1.2 | PC9 | marker: toggles at each motion tick's entry |
| EXP1.7 | PD8 | Y STEP (PD3) |
| PRESSURE.6 | PD9 | Y DIR (PD2) |
| EXP1.1 | PA8 | Z STEP (PA5) |
| EXP1.4 | PA9 | Z DIR (PA4) |
| PRESSURE.5 | PD10 | X DIR (PD7) |
| EXP1.9 or PRESSURE.2 | GND | analyser ground |

In a printer config (the Zero's step-mirror option then reads
`PC9,-/PD10,PD8/PD9,PA8/PA9`):

```kdl
stepper-mirror {
    motion-tick "main:EXP1.2"
    stepper "belt-y" step="main:EXP1.7" dir="main:PRESSURE.6"
    stepper "stepper-z" step="main:EXP1.1" dir="main:EXP1.4"
    stepper "belt-x" dir="main:PRESSURE.5"
}
```

Connect nothing to a mirror pin but the analyser (a mirror is a
push-pull output): EXP1 carries the Zero's display and knob, so unplug
the display cable; PRESSURE is the pressure sensor connector, so unplug
the sensor. The firmware drives nothing else on those pins.

**Steps-per-tick limit by hand** (bench images only, every step output,
the RP2040's burst output too;
named `burst-limit` before K-697, which is now refused with this name):
`--set steps-per-tick-limit=N` (1..=25) advertises N steps per motor per tick
instead of the build's own (25 on the G0), with a build
warning; refused without `--features bench-stream`. The image's build hash includes N
(`kiseki_board::build_options::steps_per_tick_limit_hash`), so a printer config's bring-up refuses it
(board hash mismatch) and never plans to the hand-set limit. With N = 25,
`ks-device tick-bench --profile s` sweeps steady stepping on 1, 2, 3 and
4 motors and then profile c, each from 1 step per tick upward, and prints a
table for the refit of the (unvalidated) cost model (hardware test #73).
On precise-dma and precise-ring (K-697) the option replaces the
advertised fitted limit (`h7_dma`, `g0_ring`, `h7_ring`) the same way (`full/zero-main-precise-dma-limit.kdl`, N = 25);
`TickOverrun` (the motion tick's cost guard) stays in force, so the sweep finds where it trips.
The sweep's verdict (K-702) also fails a run whose precise-dma late, not-placed, dropped, desync or gate-trip counters, or burst catch-up counter, rose during it, and on a precise-ring image steps lost (table column `late-steps`; `entry-late` is the tick entry lateness, not step lateness). On a precise-ring image `late-steps` is the device's count of steps written over 1 us late: shown, not judged (no agreed threshold). A lock-out `Shutdown` fault (any `Shutdown` but `HostLost`, which is cleared and the sweep goes on) ends the sweep with "reset the device"; the reports collected so far stay.
The build's compile-time check that the capability equals the fitted
limit is skipped for bench-stream images only. The hash term's salt is
renamed with the option, so a sweep image built before K-697 has another
hash than one built now (normal images are unchanged).
A plain bench image (`--features bench-stream`, no `steps-per-tick-limit`)
has a hash of its own too (the feature is in it): a printer config brings it up
only with `--allow-firmware-mismatch`; it holds
drivers, heaters and PWM outputs off, so the host moves nothing and heat-ups time
out (low hazard). The sweep image:

```sh
CARGO_TARGET_DIR=target-burstsweep cargo fw build --board btt-skr-mini-e3-v3.0 --set steps-per-tick-limit=25 --features bench-stream
```

## Precise-ring step output (`step-output "precise-ring"`, every STM32) -- EXPERIMENTAL, not run on hardware

**Experimental option; the default is `burst`. Never run on hardware**
(hwtests of K-736 slice 3 on the SKR, 394 to 396 on the Sovol Zero,
491 on the F4, 490 on the F103, below). Design and decisions: K-736
and, for the STM32H7, `docs/proposals/h7-precise-ring-proposal.md` (K-764),
for the family table, the F4 and the F103
`docs/proposals/step-output-consolidation-proposal.md` (section 3); the
rules: `docs/motion.md` "Precise-ring step output"; the shared code:
`kiseki-fw-support` `step_event_ring` (host-tested, and run by the
simulator).

```sh
cargo fw build --test-config fw/test-configs/skr-precise-ring.kdl                      # SKR, normal set
cargo fw build --test-config fw/test-configs/full/skr-bench-precise-ring-mirror.kdl    # SKR bench image (mirrors, bench stream)
cargo fw build --test-config fw/test-configs/full/ebb36-precise-ring.kdl               # EBB36, size check
cargo fw build --test-config fw/test-configs/zero-main-precise-ring.kdl                # Sovol Zero main (H750), normal set
cargo fw build --test-config fw/test-configs/full/zero-main-precise-ring-mirror.kdl    # Zero bench image (crankyfrank's mirrors + X STEP on PA10)
cargo fw build --test-config fw/test-configs/full/zero-main-precise-ring-limit.kdl     # Zero sweep image (steps-per-tick-limit 25)
cargo fw build --test-config fw/test-configs/full/octopus-precise-ring.kdl             # Octopus H723: eight motors, four STEP ports
cargo fw build --test-config fw/test-configs/octopus-f446-precise-ring.kdl             # Octopus F446: eight motors, four STEP ports (normal set)
cargo fw build --test-config fw/test-configs/full/gd32f425-precise-ring-groups.kdl     # SV06 ACE main (GD32F425), its Z group
cargo fw build --test-config fw/test-configs/sv08-main-precise-ring.kdl                # Sovol SV08 main (F103VE), normal set
cargo fw build --test-config fw/test-configs/sv08-main-precise-ring-groups.kdl         # SV08 main, its Z group (normal set)
cargo fw build --test-config fw/test-configs/full/f1-precise-ring.kdl                  # F103CB build check board, one motor
```

Refused (by `cargo fw` at the option's line, and by `build.rs`) on the
RP2040, with no driven motor, and with STEP pins on more than five
ports (`tables::precise_ring_bits`). An image whose statics leave the
F103's stack less than its 5 KiB floor fails its link with the reason
("On the STM32F103"; the Sovol Zero's toolhead, `check-fw.sh full`).
Every family writes an event word per STEP port (below, "On the
STM32H7"); `fw/test-configs/full/g0-precise-ring-ports.kdl` builds a G0
check board with STEP on two ports. Every family takes its
pin words from `tables::precise_ring_bits` (`board::RING_STEP_WORDS`, a
STEP set word per motor and STEP port, and `board::RING_BITS`, the DIR
words), the analyser mirrors folded in (`step-mirror` parsed by
`tables::step_mirror_with`).

The shared `step_event_ring` code is generic over the STEP ports of an
event (`EventRing<N, W>`, `Merger<M, W>`, `RingPlayer<W>`;
`docs/proposals/h7-precise-ring-proposal.md`, K-765): the G0 image uses the
defaults, W = 1, with the same slot layout and the same BSRR writes as
before (`StepIo::step_port_word` and `StepIo::settle` keep their default
bodies here). A `StepIo` declares its STEP ports (`StepIo::STEP_PORTS`,
default 1): a `RingPlayer<W>` over an I/O of fewer ports, and an I/O of
several ports that keeps the one-port defaults, do not compile. The H7
side (`step_event_ring::h7_ring`, `H7_RING_PERIOD`, `RingTiming::for_h7`,
`tables::precise_ring_bits` with its per-port words and every analyser
mirror) is host-tested and run by the simulator; the H7 image is below
("On the STM32H7").

What a precise-ring image runs (`src/precise_ring.rs`, `cfg(step_precise_ring)`):

* **Motion tick 5 kHz** (1600 device ticks) and the evaluation two ticks
  ahead (`StepOutput::step_lead` = 3 200 ticks). The housekeeping
  rotation keeps its eight slots, so every chore runs at a quarter of the
  burst build's rate (PWM edge resolution 800 us, credit kicks 800 us,
  minimum sensor interval 1.6 ms).
  `MAX_STEPS_PER_TICK` = `step_event_ring::g0_ring(available motors,
  motor slots, STEP ports)`: SKR 5 (25 000 steps/s per motor, four
  motors), EBB36 26, from cost ESTIMATES (`G0_RING_COST`: the event 23
  ticks plus 2 per STEP port, the per-port 2 an estimate of its own; the
  merge grows with the motor slots) until hwtest 390 measures them. Compile-time asserts: the build's
  limit is `g0_ring`'s (bench images may set `steps-per-tick-limit`),
  within the event budget, the player within its share, the modelled tick
  within the overrun guard's budget, a catch-up tick within 3/2 of the
  period, the least period at the limit within the tick, the merger
  constructible. Above the limit a sample still plays in full
  and `Late` is raised.
* **Motion tick's side** (`TimedOut`, owned by `BoardHal`): `step_timed`
  stages one entry per motor sample (`Merger::stage`, O(1)); after the
  fast path `timed_tick_end` merges the tick's entries into `RING` (256
  events, 3 KiB, `.bss`; `Merger::tick_end`, out of line) and, when the
  tick pushed, arms the compare from idle in a PRIMASK section of a few
  instructions (`EventRing::arm_idle`). Steps the merger could not place
  (full ring, a third sample of a motor in one tick, a sample above
  `i16::MAX`) latch `InternalError` (`INTERNAL_STEPS_LOST`).
* **Step event interrupt** (TIM2 capture/compare 1, level 0, the
  device clock itself; `RingPlayer::service` inlined): the head event,
  the wait for its tick, the write (STEP: set word, 3 ticks high, reset
  word; DIR: its port's word), the next compare `lead` (5 ticks, an ESTIMATE on the G0; the H7
  keeps 5, the lead hwtest 394 was measured at, and raises it with a
  refit of `event` after the re-run) before the next event, or the next
  event in the same run when it is within 2 us (at most 4 STEP writes per
  run on the G0, 8 on the H7). Its state (`PLAYER`)
  is owned by the handler (`unsafe` register in `docs/decisions.md`).
* **Stops.** `force_safe_levels` (panic, hard fault, bootloader entry,
  a refused tick, the overrun guard's trip, the stall supervisor) and
  `all_off` (the guard's trip, bootloader entry) call `precise_ring::stop`
  (the stop latch stopped, CC1IE off, TIM2 masked: until reset) before
  forcing the STEP pins;
  the player never returns with STEP active. The stall's `MotionStalled`
  can be cleared, so once stopped the first tick with steps handed over
  or waiting drops them and latches `InternalError` at once
  (`step_interval::EventIrqStop`): a motion stall on a precise-ring
  image needs a reset before it moves again (the boot's own
  `safe_outputs_early` stop, before `start`, leaves it startable).
  Lock-outs and `Shutdown`
  faults discard (`discard_steps`: under PRIMASK the ring dropped in O(1),
  the staged entries cleared, the compare disarmed, by reading 2-3 us;
  the dropped steps counted afterwards; every motor's next entry writes
  DIR first) but do not stop the interrupt. Ordinary stops (halt,
  triggered stop, host stop or loss) let the ring play out (at most the
  two-tick lead plus the current tick).
* **`tick-in-ram`**: `TIM2`, `motion::step_timed_out`,
  `Merger::tick_end` and `step_interval::recip_change` run from SRAM
  (`RAMTEXT_RING` in `build.rs`); the capped run's return (`yield_at`,
  cold) and the bench's lateness note stay in flash.
  `fw/check-tick-code.sh` bounds the four on the SKR image.
* **Bench statistics** (`bench-stream`, no wire change): the timing
  page's step words (pages 3 and 4 of `kiseki/system/timing`, printed by
  `ks-device tick-bench`), with `precise_interrupt` set (the flag keeps
  the name of the output that first used the pages). The player's:
  entries, STEP writes, steps, busy time (each run's time plus its entry
  estimate; the overrun guard's per-tick rule subtracts it from SysTick's
  cost), longest run, entry lateness (TIM2 CNT at entry minus the armed
  CCR1) as a maximum and a histogram (<= 1, 2, 4, 8, 16, > 16 us), late
  steps, DIR writes, capped runs; the merger's in the fill
  words: `step_held` = events moved later for the ring's order
  (`MergeStats::clamped`), `step_merged` = coarsened ticks (`coarse`),
  `step_lost` = lost steps, `step_queue_max` = [most events in one tick,
  most events in the ring (capped at 255), 0, 0]; `step_fill` = the
  motion tick's own cost per tick with steps (staging and merge, the
  player's preemptions taken out). The lean bench feature
  (`bench-step-events`) gives the same three cost counters.

Sizes (2026-12-14, flash = vector table + `.kiseki_ramtext` + `.text` +
`.rodata` + `.data`; RAM = `.kiseki_ramtext` + `.data` + `.bss`; bytes):

| image | flash | of region | RAM (static) |
|---|---|---|---|
| SKR `skr-precise-ring` (after the review fix round) | 137 660 | 26.7 % of 516 096 | 41 176 |
| SKR `skr` (burst) | 132 744 | 25.7 % | 35 076 |
| EBB36 `full/ebb36-precise-ring` (after the review fix round) | 90 724 | 73.8 % of 122 880 (budget 95 %) | 24 804 |
| EBB36 `full/ebb36` (burst) | 87 084 | 70.9 % | 19 212 |

K-774 left the G0 image as it was: `skr-precise-ring` built at `main`
before it and after it have the same section sizes (text 137 596, data
184, bss 29 804) and the same `TIM2` and every other function's code
(only the crate hashes in symbol names differ).

### On the STM32H7 (K-764; EXPERIMENTAL, not run on hardware)

The same module (`src/precise_ring.rs`) and the same glue; what differs
(`docs/proposals/h7-precise-ring-proposal.md`, decisions of 2026-12-14):

* **Motion tick 10 kHz** (`step_event_ring::H7_RING_PERIOD`, 800 device
  ticks; user decision 2), reported as `motion_tick_ticks` 800: the
  evaluation lead is 1 600 ticks (200 us), a stop plays out up to about
  300 us of steps, and the housekeeping rotation runs every chore at half
  the burst and precise-dma rate (the rotation follows the motion tick).
* **An event writes a word per STEP port** (`W` = `board::STEP_PORTS`,
  at most 5): the H7's `Io` declares `STEP_PORTS = W`, writes each
  non-zero word to its port's BSRR (`step_port_word`) and settles after
  each run of writes (`settle`: an ODR read of the last STEP port, then
  DSB, `chip::settle_gpio`; the burst path's argument, hwtest 118). The
  Zero: three ports (A: Z, D: Y, E: X), one motor each.
* **Limit** `step_event_ring::h7_ring(available motors, motor slots,
  STEP ports)` from `H7_RING_COST` (`event` and `fill` fitted to hwtest
  394, `step`, `step_track`, push and other still ESTIMATES): the Zero 14
  steps per motor per tick (140 000 steps/s, event budget 14), the
  Octopus and the Manta 1 with all eight motors moving (more with fewer;
  no shape above its pre-refit limit). Player rules
  `RingTiming::for_h7` (lead 5 ticks as measured; run cap 8 writes,
  computed from the measured event, entry overhead 1 tick, kept). No DIR
  settle (user decision 2026-12-14, hwtest 394 measured 992 ns DIR setup
  on Z). Compile-time asserts as on the G0, with the H7 period and `LEAD`
  = two ticks.
* **Priorities** (`chip/h7.rs` `PRIO_SCHEME`): the G0's timed scheme,
  TIM2 (NVIC position 28) at level 0, SysTick 1, every other line 2;
  written at boot and read back (the `InterruptPriority` latch). Locks
  stay PRIMASK sections (decision 4).
* **DTCM.** `RING` (5 KiB on the Zero), `PLAYER` and `PLAY_STATS` are
  linked in the DTCM after the motion statics (`build.rs`, by section
  name, an `ASSERT` each; `fw/check-h7-ram.sh` checks the image). A
  DTCM static must be `.bss` (`__pre_init` zeroes the DTCM; no load
  image), so on the H7 `PLAYER` starts as a player of an all-zero timing
  and `precise_ring::start` writes `RingPlayer::new(TIMING)` with
  interrupts masked before it unmasks TIM2. The code runs from flash
  through the I-cache (no `tick-in-ram` on the H7; decision 3).
* **Stops** as on the G0: `force_safe_levels` and `all_off` call
  `precise_ring::stop` before forcing STEP; the player at level 0 never
  returns with STEP active. On the H7 `stop` ends with DSB and ISB after
  the NVIC mask, so a TIM2 request already pending cannot be taken after
  it returns (the M7 can take one for a few instructions after the
  `ICER` store otherwise); the G0's `stop` is unchanged.
* **Mirrors.** In a precise-ring image a STEP mirror may be on any STEP
  port of the image (decision 7): its bit is in that port's word of the
  motor's events. The bench image mirrors X's STEP on PA10 (EXP1.3, port
  A's word), with crankyfrank's other mirrors; port E's own edge is not
  seen. `MIRROR_OUTPUTS` names the followed pin's port for that case.
* A boot warning says the output is experimental, with the limit.

Sizes (2026-12-14, flash = vector table + `.text` + `.rodata` +
`.data`; AXI RAM = `.data` + `.bss` + `.uninit`; DTCM statics =
`.kiseki_dtcm_bss`; bytes):

| image | flash | of region | AXI RAM | DTCM statics |
|---|---|---|---|---|
| Zero `zero-main-precise-ring` (SPI drivers, CAN bridge) | 156 788 | 17.1 % of 917 504 | 18 292 | 19 576 |
| Zero `zero-main-precise-dma` (the same options) | 157 568 | 17.2 % | 24 440 | 14 032 |
| Zero `full/zero-main-precise-ring-mirror` (bench) | 155 212 | 16.9 % | 14 964 | 19 968 |
| Octopus H723 `full/octopus-precise-ring` | 140 512 | | 7 096 | 38 408 |
| Octopus H723 `full/octopus` (burst) | 134 996 | | 7 096 | 30 568 |

### On the STM32F4 and the GD32F425 (K-1235; EXPERIMENTAL, not run on hardware)

The same module and glue; the family's parts are `chip/f4.rs`'s
`RING_FAMILY` (`step_event_ring::F4_RING`), `ring_mask_barrier` and
`PRIO_SCHEME` (decisions of 2026-12-20,
`docs/proposals/step-output-consolidation-proposal.md` section 3):

* **The compare.** TIM2 is the F4's 32-bit device clock at 8 MHz (RM0090
  Rev 23 section 18.1, p. 586; the GD32F425's TIMER1, GD32F4xx User
  Manual Rev 3.0 Table 18-1, p. 365, CH0CV 32-bit, p. 454); the player
  arms CC1 on it as on the G0 and H7, the channel in its reset (frozen)
  mode. Same SR bits and rc_w0 clear (RM0090 18.4.5, p. 630; GD32
  TIMERx_INTF, p. 441). TIM2 is reserved in every F4 image (no PWM or
  LED chain takes it).
* **Motion tick 10 kHz** (`step_event_ring::F4_RING_PERIOD`, 800 device
  ticks, the F4 burst rate; user decision 2026-12-20), so a ring image
  changes no housekeeping rate against burst.
* **Limit** `step_event_ring::f4_ring(available motors, motor slots, STEP
  ports)` from `F4_RING_COST`: every term an ESTIMATE, the G0's measured
  and estimated costs scaled by the core clock (64 to 144 MHz) with a
  margin, until hwtest 491 measures them: event 15 ticks plus 2 per STEP
  port, step 3, step per track 1, push 3, fill 18, other 26 plus 15 per
  motor; player run cap 8 writes, entry overhead 1 tick, the group
  merger's DIR cost 2. The Octopus F446 (eight motors, four ports) 1
  step per motor per tick (10 000 steps/s); the SV06
  ACE main (four motors, two ports) 4, its Z group joined 6.
* **Priorities** (`chip/f4.rs` `PRIO_SCHEME`): TIM2 (NVIC position 28,
  RM0090 Table 62, p. 375, Table 63, p. 379; GD32 TIMER1 IRQ 28, p. 162)
  at level 0, SysTick 1, every other line 2: the time driver (TIM3),
  USB, the UART link's USART and its DMA2 streams, the driver lines'
  DMA2 streams (TIM1 and TIM8 pace them by DMA requests; they raise no
  interrupt). Written at boot and read back as on the other families.
  PRIMASK sections elsewhere (Embassy's critical sections, the UART
  link's wake enable, the driver lines' start and release) hold the
  player off for a few microseconds: those steps go late, counted on a
  bench image.
* **Code in flash**, as F4 burst: the STM32F4's ART accelerator
  (prefetch and caches, on at boot); the GD32F425 has neither and reads
  flash with no wait states (FMC_WS unused; "GD32F425" below). No
  `tick-in-ram`.
* **Stops** as on the H7: `precise_ring::stop` ends with DSB and ISB
  after the NVIC mask (Cortex-M4 as M7).
* A boot warning says the output is experimental, with the limit and
  that its costs are estimated.

Sizes (2026-12-21, flash = vector table + `.text` + `.rodata` +
`.data`; RAM = `.data` + `.bss`; bytes):

| image | flash | RAM |
|---|---|---|
| Octopus F446 `octopus-f446-precise-ring` | 136 372 | 45 428 |
| Octopus F446 `octopus-f446` (burst) | 133 976 | 38 076 |
| SV06 ACE main `full/gd32f425-precise-ring-groups` (UART, Z group) | 130 756 | 58 204 |
| SV06 ACE main `sv06-ace-main` (its printer, burst, Z group) | 122 240 | 53 156 |

### On the STM32F103 (K-1236; EXPERIMENTAL, not run on hardware)

The same module and glue; the family's parts are `chip/f1.rs`'s
`RING_FAMILY` (`step_event_ring::F1_RING`), the counter hooks
(`ring_now`, `ring_now_short`, `ring_compare`), `ring_mask_barrier` and
`PRIO_SCHEME` (decisions of 2026-12-20,
`docs/proposals/step-output-consolidation-proposal.md` stage 5). Both
densities build it (CB and VE/RE).

* **A 16-bit counter.** The F103 has no 32-bit timer: the device tick
  is TIM2 (low half) cascaded into TIM3 ("Device clock"). The player
  reads the whole tick once per entry (`TickTimer::now_raw`, three
  loads); every read inside a run is TIM2's CNT alone, extended from the
  run's previous reading (`step_event_ring::extend_short`: never above
  the true tick, exact while consecutive reads are less than 2^16 ticks,
  8.19 ms, apart; the player runs at level 0, so they are microseconds
  apart, and a debug halt freezes TIM2 and TIM3 together), and its waits
  compare the 16-bit difference (never shorter than asked). A gap of
  more than 8.19 ms inside a run cannot happen; if it did, the guards of
  the next entry would not see the run's last writes, and only the
  arming (a compare `lead` ahead of a fresh read) would keep a step from
  going early (`extend_short`'s doc). The other families keep their code
  (`StepIo::SHORT_MASK` is the whole counter there).
* **A 16-bit compare.** CCR1 holds the low 16 bits of the armed instant
  (RM0008 Rev 21 section 15.4.13, p. 419; taken at once, OC1PE 0,
  section 15.4.7, pp. 413-414). CC1IF is set when CNT equals it
  (section 15.3.8, p. 386; SR rc_w0, section 15.4.5, pp. 410-411): at
  the instant when it is less than 2^16 ticks ahead, which the player
  always arms (at most three motion ticks, 600 us, ahead:
  `step_event_ring::short_counter_valid`). A compare armed further
  ahead would only match early: the entry finds nothing due on the whole
  counter and arms again, so a step is never written early and never
  lost (host-tested). With nothing armed, CCR1's old value matches once
  per 8.19 ms: an entry that finds the ring empty and returns. The
  compare does not disturb the cascade: TIM2's TRGO is its update event
  (CR2.MMS = 010; a compare reaches TRGO only with MMS 011 or 100,
  section 15.4.2, p. 406), so TIM3 counts TIM2's overflows only. The
  channel stays in frozen mode with CC1E 0: no pin is driven.
* **Motion tick 5 kHz** (1 600 device ticks, the G0's; user decision
  2026-12-20); the burst image keeps 10 kHz. The housekeeping rotation
  runs every chore at half the burst rate.
* **Limit** `step_event_ring::f1_ring(available motors, motor slots,
  STEP ports)` from `F1_RING_COST`, every term an ESTIMATE until hwtest
  490 measures them, derived from the G0's at the same 64 to 72 MHz
  class of core: event 37 ticks plus 2 per STEP port (an instruction
  count of a one-port event, about 220 to 280 cycles with the entry's
  three-load read and the two settles, plus 25 %), step 5,
  step per track 2, push 6, fill 40, other 58 plus 33 per moving motor;
  player run cap 4 writes, entry overhead 2 ticks, the group merger's
  DIR cost an event per DIR port. The SV08 main board (six motors on
  four STEP ports) 2 steps per motor per tick (10 000 steps/s), 6 with
  its Z group joined (30 000 steps/s); one motor on one port 16 (80 000
  steps/s). Burst on the SV08 main board: 2 split, 8 joined.
* **The ring** holds 128 events on the F103 (`RingFamily::ring_events`;
  256 elsewhere): the SV08 main board's statics fit its 44 KiB above
  the Katapult slot with it, not with 256. `step_event_ring::ring_holds`
  checks at build time that the lead's ticks at the event budget fit
  (four ticks of the budget plus a DIR event per motor: 76 on the SV08,
  68 on one motor). The merger is a static of its own
  (`MERGER_CELL`, built at compile time, taken once): in `BoardHal` it
  made the SV08's boot frame 2.3 KiB, over the frame budget.
* **Priorities** (`chip/f1.rs` `PRIO_SCHEME`): TIM2 (NVIC position 28,
  RM0008 Table 63, p. 205, the same position in every density's table)
  at level 0, SysTick 1, every other line 2: the time driver (TIM4), USB
  or the bxCAN lines, the USARTs, I2C, the DMA lines embassy binds. The
  driver lines raise no interrupt (TIM1 with ETR and DMA1 on the CB,
  TIM6, TIM7 and DMA2 on the high density: DMA-paced, which the player
  does not hold up). PRIMASK sections elsewhere hold the player off for
  a few microseconds: those steps go late.
* **Settles** after each run of STEP writes, as the F103 burst path
  (`chip::settle_gpio`: an ODR read then DSB; the GPIO is behind the
  APB2 bridge). Code in flash; no `tick-in-ram`.
* **Stops** as on the H7 and F4: `precise_ring::stop` ends with DSB and
  ISB after the NVIC mask.
* **RAM.** The ring image adds the ring, the merger and the player
  (about 4 KiB at W = 4 with 128 events). The F103CB's 20 KiB keeps the
  5 KiB stack floor with one motor (the build check board, and the SV08
  toolhead with its accelerometer); the Sovol Zero's toolhead (CB,
  eddy probe and accelerometer, or the plain board) does not, and its
  link fails with "step-output precise-ring (its event ring and merger)
  does not fit the RAM of this image; build it with burst". `cargo fw
  plan` cannot size the statics; for a ring on a 20 KiB F103 it prints
  a `ram:` line saying the link decides. On the high
  density the stack is the 20 KiB below the Katapult slot and the
  statics are above it (DS5319 Rev 20 Table 2, p. 10: 20 KiB on the CB;
  DS5792 Rev 13 Table 2, p. 11: 64 KiB on the VE/RE). The TIM2
  handler's frame is 56 bytes, 72 when a capped run calls
  `RingPlayer::yield_at` (104 with the exception frame), on top of the
  deepest chain the floor covers.
* A boot warning says the output is experimental, with the limit and
  that its costs are estimated.

Sizes (2026-12-21, flash = vector table + `.text` + `.rodata` +
`.data`; RAM = `.data` + `.bss`; stack = the stack below the statics,
or the 20 KiB below the Katapult slot; bytes):

| image | flash | RAM | stack |
|---|---|---|---|
| SV08 main `sv08-main-precise-ring` | 143 308 | 41 936 | 20 472 |
| SV08 main `sv08-main` (burst) | 137 988 | 37 912 | 20 472 |
| SV08 main `sv08-main-precise-ring-groups` (Z group) | 150 556 | 42 616 | 20 472 |
| SV08 main `sv08-main-groups` (burst, Z group) | 142 160 | 37 936 | 20 472 |
| F103CB build check `full/f1-precise-ring` (one motor) | 80 620 | 13 224 | 7 248 |
| SV08 toolhead with `step-output "precise-ring"` (not a test config) | 92 876 | 13 932 | 6 536 |
| SV08 toolhead `sv08-toolhead` (burst) | 89 720 | 12 060 | 8 408 |

### Motor groups (`motor-groups`; EXPERIMENTAL, not run on hardware)

An image of any step output (precise-ring, precise-dma, precise-pio,
burst; STM32 and RP2040) may carry **motor groups**
(`docs/proposals/motor-groups-proposal.md`, `docs/config.md` "Motor
groups"): motors that always get identical steps (bigfoot's three Z)
share one schedule when the host joins them. `cargo fw` derives the
option from the config, `motor-groups "M3+M4+M5"` (board motor names,
groups by `,`, members by `+`, board order), for a device with a group,
whatever its step output; a test config or board
mode writes `firmware { motor-groups "M3+M4+M5" }`. An image without the
option is a **plain image** and has none of what follows (decision 10).

```sh
cargo fw build --test-config fw/test-configs/manta-precise-ring-groups.kdl        # Manta, bigfoot's shape: Z group M3+M4+M5 (normal set)
cargo fw build --test-config fw/test-configs/skr-precise-ring-groups.kdl          # SKR, X+Y a pair (normal set; tick-code)
cargo fw build --test-config fw/test-configs/full/octopus-precise-ring-groups.kdl # Octopus H723, three groups (A+A', B+B', four Z)
cargo fw build --test-config fw/test-configs/full/gd32f425-precise-ring-groups.kdl # SV06 ACE main (GD32F425), Z+Z1
cargo fw build --config configs/printers/trident-manta-ebb36-precise-ring.kdl --device main   # the Trident on precise-ring
cargo fw build --test-config fw/test-configs/sv08-main-groups.kdl                 # SV08 main (F103, burst), Z1+Z2+Z3+Z4 (normal set)
cargo fw build --config configs/printers/trident-manta-ebb36.kdl --device main    # the Trident on burst, Z group M3+M4+M5
cargo fw build --test-config fw/test-configs/full/octopus-precise-dma-groups.kdl  # Octopus H723 on precise-dma, four groups
cargo fw build --test-config fw/test-configs/skr-pico-precise-pio-groups.kdl      # SKR Pico on precise-pio, Z+E (normal set)
cargo fw build --test-config fw/test-configs/full/skr-pico-groups.kdl             # SKR Pico on burst, Z+E
```

* **build.rs** reads the option (`tables::motor_groups`, which `cargo fw`
  runs too, with the config's line): at most four groups, each of two or
  more driven motors 0 to 7, each motor in one group, board order;
  refused with `steps-per-tick-limit` (a group
  image's `Late` check follows its table, so a bench limit by hand would
  be advertised and not checked; `cargo fw plan` refuses it too). It
  writes `board::MOTOR_GROUPS` (a motor mask per group) and
  `cfg(motor_groups)`, and `MAX_STEPS_PER_TICK` is the boot grouping's
  limit (every group split). On burst it also writes `cfg(burst_groups)`
  and `board::BURST_GROUP_LIMITS`, the limit of each of the 16 groupings
  (`burst_group::burst_grouping_limits`; `docs/motion.md` "Motor groups
  on burst"), checking entry 0 against `MAX_STEPS_PER_TICK` and no entry
  0; a compile-time assert in `hal.rs` checks the same.
* **hal.rs** under `cfg(burst_groups)`: `BoardHal` holds a
  `burst_group::BurstGroups` (the group table, the joined and inversion
  masks, the limit table). `emit_pending` fans each burst out to the
  joined members before the inert-motor clearing and `emit`; `step`'s
  `Late` check compares with `BurstGroups::limit`, the entry of the
  grouping in force; `motor_group_switch` refuses `Busy` while the step
  buffer holds anything and otherwise switches the two masks. The switch
  runs in the motion interrupt's intake, the fan-out and the check in its
  flush: one context, no lock. An image without the option builds none of
  this.
* **precise_dma.rs** under `cfg(dma_groups)` (precise-dma with the
  option): `DmaOut` holds a `dma_group::DmaGroups` (the grouping's bytes
  and refusals as burst's, each joined group's pin words built at join by
  `step_ring::GroupPins`); `push` renders a joined group's sample once
  (`Renderer::render_group`), its words in every member's rings, and
  counts a joined member's own sample lost (fw-core never hands one).
  `GROUP_LIMITS` (`dma_group::dma_grouping_limits` with the driven
  motors' STEP rings and the cross-port flag) is computed at compile time
  with const asserts: entry 0 is `MAX_STEPS_PER_TICK`, no zero entry. The
  `Late` check in `hal.rs` uses the limit in force; `motor_group_switch`
  needs no idle-ring condition (every member's renderer track is its
  pins' state after each render: `docs/dev/06a-dma-step-output.md` "Motor
  groups"). The switch, the render and the check run in the motion
  interrupt: one context, no lock.
* **The RP2040** (`fw/kiseki-fw-rp`, `cfg(motor_groups)`): `build.rs`
  writes `board::MOTOR_GROUPS` and `board::GROUP_LIMITS`
  (`burst_group::burst_grouping_limits` with `RP2040_BURST_COST` on
  burst, `pio_group::pio_grouping_limits` on precise-pio; entry 0 checked
  against `MAX_STEPS_PER_TICK`). `stepper.rs` fans burst's counts out as
  the STM32's `hal.rs` does; `pio_step.rs` encodes a joined group once
  and writes its words into every member's FIFO (`pio_group::FanOut`),
  padding the members onto one cursor at a join or an arm. `hal.rs`
  implements the hooks on the motion half (core 1); the link half
  answers `NoSuchGroup` to a switch, which fw-core never sends it
  (`docs/rp2040.md` "Precise step output", "Motor groups").
* **precise_ring.rs** under `cfg(motor_groups)` on precise-ring: the merger is
  `motor_group::GroupMerger` (live tracks: one per schedule) built with
  the group table, every group split, and the limit table; `GROUP_LIMITS`, the limit of each
  of the 16 groupings (`motor_group::grouping_limits`, entry `j` with the
  groups of mask `j` joined), computed at build time. Compile-time
  asserts for **every** entry: at least 1, within the event budget, the
  tick, the catch-up and the overrun guard's budget, the player within its
  share, the least period of the graceful burst within the tick, the same
  event budget as the boot grouping's (the one the merger is built with),
  and a join never lowers the limit; `MAX_STEPS_PER_TICK` = entry 0; the
  group table valid for the driven motors and the merger constructible.
* **The `StepOutput` hooks** (slice 2's): `MOTOR_GROUPS` true on both
  halves (fw-core's group code compiled in; asserted at compile time to
  equal `cfg(motor_groups)` on both), `motor_groups()` the table,
  `motor_group_switch` the merger's join or split through
  `motor_group::switch_grouping` (the simulator's too), `grouping_limit`
  the merger's table entry. The `Late` check (`step_timed`) compares a
  sample with the limit of the grouping in force (`TimedOut::limit`: the
  merger's `GroupMerger::limit`, its table's entry of the joined mask, so
  it follows every switch with no copy to keep in step). The boot log
  (with `log`) names the groups and the split and all-joined limits.
* **Where the switch runs (the handover).** `kiseki/motor-group/set`
  reaches the link core (thread mode), which forwards it through the
  command ring like every motion request; the motion core applies it in
  its intake, inside the motion interrupt (SysTick), with every motor
  idle (its `Busy` refusal: nothing active, staged or queued), and only
  then calls `motor_group_switch` on `BoardHal`, the motion interrupt's
  own board half. The schedule table, the live tracks and the limit in
  force are fields of `precise_ring::TimedOut` inside `BoardHal`, which
  the motion interrupt owns (`motion::MOTION`, an `IrqCell`): the
  rewrite and every reader of that state (`stage`, `tick_end`, the
  `Late` check) run in this one context, in program order. So nothing is
  handed between contexts: no lock, no atomic and no `unsafe` beyond the
  existing ones. The step event interrupt (TIM2, which preempts SysTick)
  reads only the ring, whose events carry ready-made port words of the
  grouping they were merged under: events already queued play unchanged
  across a switch (proposal section 7), and the merger refuses a rewrite
  while an affected track has anything staged or loaded (`Busy`), a
  second guard under the motion core's. Thread mode reads only the
  constant table and the follower word the motion core publishes
  (fw-core, slice 2). With the motion interrupt not started (boot
  check), thread mode runs the intake through the same cell
  (`intake_only`), so the rewrite still runs with the state held
  exclusively; a lock-out's discard runs under PRIMASK.
* **Stack** of a switch, in the motion interrupt: the merger's
  `rebuild` holds a new schedule table and track set (measured frames,
  2026-12-15: Manta `GroupMerger<8, 3>::rebuild` 1 800 bytes,
  `motor_group_switch` 160, `run_chore` 200, `SysTick` 288: about 2.5
  KiB with the exception frame, against the image's DTCM stack of
  92 552 bytes; SKR `GroupMerger<4>::rebuild` 768, `motor_group_switch` 208,
  `run_chore` 280, `SysTick` 360: about 1.6 KiB against about 103 KiB of
  stack below the statics).
* **tick-in-ram** (G0): `GroupMerger::tick_end` in place of
  `Merger::tick_end` (`RAMTEXT_GROUP_RING`); `fw/check-tick-code.sh` has
  a group list (`CHECKS_GROUP_RING`, picked by the image's `GroupMerger`
  symbol) and checks `skr-precise-ring-groups`: `GroupMerger::tick_end`
  1 104 instructions (bound 1 460, `Merger`'s; the plain image's
  `Merger::tick_end` 1 343), `step_timed_out` 250 (bound 270; the plain
  image's 209), `SysTick` 3 029 (bound 3 200, about 5 % room; the plain
  image's 3 022), no wide-arithmetic call. The H7 images are not checked
  (no H7 list in the script, as for the plain H7 images). The G0's
  `tick_end` resets every track of the merger (a loop without a
  division); the H7's resets the live ones only.
* **Limits** (steps per tick, from the cost models' ESTIMATES; the H7 fit
  is the H750's, applied to the H723 unmeasured): Manta with bigfoot's
  shape 3 split, 13 joined; SKR with X+Y 5 split, 8 joined; Octopus with
  A+A', B+B' and four Z 1 split, 12 all joined (Z only 3). The group
  limits add the group merger's own costs to the plain model
  (`motor_group::group_extra`, ESTIMATES): a joined group's DIR events
  beyond one at each reversal (one per DIR port of the group: bigfoot's
  Z 2), and on the G0 the reset of every track. bigfoot joined uses 689
  of the tick's 700 device ticks and 398 of the player's 400 at 13 per
  tick; hwtest (proposal section 12, item 2) must measure the H723's
  tick at the joined shape, with Z reversals, and refit both estimates
  before a print at it.

Sizes (2026-12-15; flash = vector table + `.kiseki_ramtext` + `.text` +
`.rodata` + `.data`, the budget's measure; RAM = `.kiseki_ramtext` +
`.data` + `.bss` + `.uninit` (H7: the AXI SRAM); DTCM statics =
`.kiseki_dtcm_bss`; bytes):

| image | flash | of the window (budget 85 %) | RAM | DTCM statics (stack) |
|---|---|---|---|---|
| Manta `manta-precise-ring-groups` | 158 984 | 40.4 % of 393 216 | 14 916 | 38 504 (92 552) |
| SKR `skr-precise-ring-groups` | 145 020 | 28.1 % of 516 096 | 41 480 | - |
| SKR `skr-precise-ring` (plain, for comparison) | 138 624 | 26.9 % | 41 556 | - |
| Octopus H723 `full/octopus-precise-ring-groups` | 150 968 | 38.4 % of 393 216 | 7 104 | 39 592 (91 464) |
| Octopus H723 `full/octopus-precise-ring` (plain) | 141 528 | 36.0 % | 7 104 | 38 512 (92 544) |

A group image is 6.4 KiB (SKR) to 9.2 KiB (Octopus) of flash over its
plain image: the group merger and its rewrites, and fw-core's group code
(join and split in the motion core, the follower paths in both cores),
which plain images compile out. RAM: the SKR's group merger and the
smaller tick-in-RAM code about even; the Octopus's DTCM statics +1 080.

**Plain images are unchanged** in code and data: every image of
`fw/test-configs/` without the option was built at this change and at
`main` before it and compared by its loadable binary (`objcopy -O
binary`) and its allocated sections: 42 of 53 identical, the other 11
differ only in defmt ids permuted among log calls of the same text (two
ids in the SKR images, up to five in two families in the Octopus ones)
and in the image id: "identical up to defmt ids", the check the user
decided (the motor groups proposal, "As built: slice 4";
`docs/development.md` "Comparing images", "defmt ids"). Repeat it with
`scripts/compare-images.sh main` (`docs/development.md` "Comparing
images") for any change to `step_event_ring`, `motor_group`, `tables` or
fw-core's group code.

## Precise-dma step output (`step-output "precise-dma"`, STM32H7) -- run on the Sovol Zero only

Built for the H723, the H743 and the H750 (`src/precise_dma.rs`, K-650; how it works,
`docs/dev/06a-dma-step-output.md`). Run on the Sovol Zero's H750 only:
bench hardware tests 374 to 376 and 380, mostly with the drivers released;
the Zero's config uses it (user, 2026-12-11), and the owner has printed
with it. The H723 image has never run. Other boards' default stays
`burst` until the driven-motor hardware tests (377 to 379) have run
(decision 8). `cargo fw` and `build.rs` refuse it on the G0
(its DMA cannot reach the GPIO ports; use `precise-ring`) and the
F1.

* **Rings.** One 512-word ring of BSRR words per GPIO port that carries a
  STEP or DIR pin of a driven motor, numbered in order of first use
  (`tables::precise_dma`, rendered as `board::DMA_RING_PORTS` and
  `DMA_PINS`): the Sovol Zero has three (E: X STEP; D: X DIR, Y STEP and
  DIR; A: Z), the Octopus five. More than five ports is refused. The
  rings are `AtomicU32` statics in the AXI SRAM (2 KiB each).
* **Pacing and transfer.** TIM5 (PSC 0, ARR 199: one 1 us slot per period)
  raises one DMA request per ring per slot: the update for ring 0,
  compares CH1..CH4 at 100 ns steps for rings 1..4 (frozen channels, no
  pin). DMA1 stream `k` (DMAMUX1 channel `k`, requests 59, 55..58) copies
  ring `k`'s next word to its port's BSRR: memory to peripheral, 32-bit,
  circular, direct mode, priority very high. No DMA or timer interrupt is
  enabled: nothing here runs in an interrupt, **no interrupt priority
  changes** (the table above holds).
* **Dead-man gate.** TIM5 counts only while TIM8 runs (gated slave mode on
  ITR1, TIM8's TRGO = CNT_EN). TIM8 is a 200 us one-pulse timer (4 motion
  ticks); the last thing in every motion tick writes its CNT = 0. A tick
  that stops for 200 us stops playback in hardware. The next tick finds
  it: with motion in flight (fw-core streaming, or steps placed and not
  played) it latches `StepGateClosed` (the count of placed steps dropped,
  usually 0); idle, it re-arms silently.
* **Motion tick.** 20 kHz as the H7 burst build; fw-core hands every sample
  over two ticks ahead (`step_lead`). Per tick: the gate and every ring's
  position (NDTR, and the stream's EN) are checked (a ring more than 2
  slots off latches `StepStreamStopped` with its port and the count; a
  lag of up to 3 slots passes, and the renderer keeps a cross-ring
  motor's DIR hold and setup 3 slots longer so it is harmless), the
  renderer moves to the DMA's slot and the
  played words are cleared, each sample is rendered
  (`kiseki_fw_support::step_ring`, with the device tick read just before
  it plus one slot for the stream's read-ahead), steps that could not be
  placed latch `StepRingOverflow`, then the retrigger. Limit per motor
  (`step_ring::h7_dma`): the pulse rule's 25 lowered to the fill's cost
  model (`H7_DMA_COST`: step 45, sample 500, moving motor 300, rest of
  the tick 1000 cycles, fitted by K-703 to hardware test 380 on the
  Sovol Zero after K-660 and K-665), which gives 25 for one to seven
  motors and 21 for eight (the split between the per-tick and per-motor
  terms is not pinned by the bench, so the eight-motor figure is an
  extrapolation: other splits that fit the data give 17 to 18, or sit
  100 to 400 cycles over the 3/4 line at 21; the Octopus H723 image has
  never run); then lowered to the reversal rule
  (`step_ring::reversal_limit`, user decision 2026-12-12, K-702): a tick
  at the limit must also hold one reversal, which costs the DIR hold and
  setup (plus `SKEW` on each when DIR is on another port than STEP), so
  21 when any driven motor has DIR on another port than STEP and 24
  otherwise. The build script computes it from the driven motors' pins
  (`tables::precise_dma_cross_port`) and `precise_dma.rs` asserts it from
  `board::DMA_PINS`: Sovol Zero 21 (X: STEP PE1, DIR PD7), Octopus H723
  with every motor 21, Manta M8P V2.0 21 (M6), 24 without the
  cross-port motors. Bench images may set up to 25
  (`steps-per-tick-limit`); above the rule a stream reversing every
  tick ends in `StepRingOverflow`.
* **Idle ticks matter.** The renderer's `advance` and `clear` run on
  every motion tick, idle ones too, before anything is rendered: they
  move the present, each ring's cleared span and frontier, and (in
  `clear`) forget the last STEP set of a motor idle for a ring's length.
  That is what keeps every remembered slot near the present, so no idle
  can leave one looking ahead when the slot line wraps (2^32 slots, 71
  minutes at 1 us); without it the first move after such an idle would
  be clamped past the horizon and lost. The K-808 audit found no other
  remembered instant here: the renderer's state is slots on that line,
  `DmaOut` keeps only the last retrigger (rewritten every tick), and
  every path that skips `advance`/`clear` either re-arms (which rebases
  the slot line and forgets every motor's state) or stops playback. A
  host test pins it (`step_ring_tests.rs`
  `a_long_idle_leaves_no_stale_slot`); the burst output keeps no instant
  across calls at all.
* **DIR pins.** The rings are their only writer while playback runs; the
  burst path (which writes DIR by CPU) is not built in such an image.
* **Stops.** Lock-outs and `Shutdown` faults stop playback and drop the
  unplayed steps (counted); after a lock-out playback stays stopped
  until reset (no re-arm; user decision 2026-12-11). Every playback stop (lock-out, gate trip,
  ring out of step) and every arm waits for the streams to stop (EN
  reads 0, bounded) and then writes every STEP pin inactive by CPU, at
  least one slot after the stop: a stop between a step's set and reset
  words would leave STEP active. The safe-level paths (panic, hard fault,
  overrun guard trip, refused tick, bootloader entry) call
  `precise_dma::stop` (the same bounded wait) and force STEP low at once,
  without the 1 us wait (decision 11 of the design covers the motion
  path's stops only): a pulse they shorten does not matter, the board is
  then faulted and must re-home. A debug
  halt freezes TIM5 and TIM8. Ordinary stops (halt, triggered stops, host
  loss) let the placed steps play out, as decided for the interval
  mechanism.
* **Resources.** TIM5, TIM8 and DMA1 streams 0..4 are taken at boot (their
  `Peri` tokens); TIM5 and TIM8 are added to the reserved timers, so a
  board's `pwm=` or LED chain on them is refused (no repo board has one).
* **Mirrors.** `stepper-mirror` bits go into the same ring words as their
  STEP or DIR bit, so a mirror stays on its pin's port (the Zero's X STEP
  on PE1 still has no mirror; a mirror on another ring's port is not
  built).
* **Bench.** `bench-stream` images answer timing page 5 (`TimingPage::StepDma`:
  steps, moved, late, DIR changes, not placed, dropped, high-water, gate
  trips, re-arms, rings out of step, fill cost); `ks-device bench`
  prints it. Feature `gate-stall-test` stalls the motion tick 300 us
  once idle and once in a move (hardware test 375).
* **Images.** `fw/test-configs/zero-main-precise-dma.kdl` (normal set: with
  the drivers' SPI bus and the CAN bridge), `full/zero-main-precise-dma-mirror.kdl`
  (bench, mirrors), `full/octopus-precise-dma.kdl`. Sovol Zero image:
  156 924 bytes of flash (896 KiB window), 38 108 bytes of `.bss`; the
  same image with burst output is 150 064 and 31 520.

## Eddy probe (LDC1612 coil board)

Design and register facts: `docs/eddy-probe.md`. **Not run on hardware**
(hardware tests 90 to 105).

The probe bus is the image's I2C bus, `i2c-bus` (options file:
`i2c-bus`). The image opens an I2C bus only with the option, and `cargo
fw` sets it only from a printer config's `i2c-bus` declaration on the
device (user decision 2026-12-08); a declared bus no probe uses is built in
all the same. The option was `KISEKI_EDDY_PROBE` until 2026-12-08 (now
refused with this name); unset no longer means the board's first `i2c-bus`.

| `i2c-bus` | bus |
|---|---|
| unset or `off` | no bus, no probe (`eddy_probe_count` 0; the probe cfg, stream and stats endpoints are compiled out and answered as an unknown key, `UnknownKey`); no I2C block clocked, no pin taken |
| `<name>` | the board's `i2c-bus` of that name (`cargo fw`: `i2c-bus "x" from="<device>:<name>"`) |
| `<scl>,<sda>` | header pins (`EXP1.4,EXP1.5`) or `@PB8,@PB9`; must be free and have a hardware I2C function (build error otherwise); `cargo fw` writes the MCU pins (`@PB8,@PB9`) of `i2c-bus "x" scl= sda=` |

The RP2040 image (Eddy USB) takes a board bus by name only
(`i2c-bus "LDC-I2C-BUS"`); without it, it has no probe either. STM32F103
(Sovol Zero toolhead, K-553): I2C2 only (`i2c-bus "I2C2-BUS"` or
`@PB10,@PB11`), DMA1 CH4 (TX) / CH5 (RX), interrupts I2C2_EV/I2C2_ER, no
internal pull-ups (the F1's GPIO has none on an I2C pin: the config
refuses `internal-pull-ups` there); with the LIS2DW12 in the same image the
two share DMA1 channels 4 and 5, one sensor at a time
(`docs/eddy-probe.md` "DMA shared with the accelerometer"). STM32H7:
refused (bean ksk-19g5).

The printer config names the bus too (`i2c-bus "probe" scl=... sda=...` or
`from=` a board bus, used by `eddy-probe "eddy" bus="probe"`); the host sends it with the probe configuration and the firmware
**refuses a bus it was not built for** (`EddyProbeError::Bus` at bring-up,
a warning in the device log naming the pins it was built for). So the
config and the build must agree: `configs/printers/ender3-skr-mini-test-fixture.kdl` uses
`i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5"`, which needs the build line below.

Hardware I2C only (async, DMA1 CH1/CH2 on the G0, CH4/CH5 on the F103, 400 kHz, 1 ms timeout per
transfer, 9-clock bus recovery after a failure); a bit-banged master is
bean ksk-7j8t, not needed on these boards.

Bus clock and pull-ups are set at run time (user decision 2026-12-02,
ksk-i5di; the build options `KISEKI_EDDY_PROBE_KHZ`/`_PULLUPS` of
2026-12-01 are removed and refused): the printer config's `i2c-bus {
speed-khz 100; internal-pull-ups #true }` reaches the device in the probe
configuration's `bus_mode` byte, and the task rebuilds the driver at that
clock and with the STM32's own pull-ups (25..55 kOhm, DS13560 p. 93) when
asked. At 100 kHz the poll period is 2 ms (at least 0.5 ms idle after each
poll) and the per-transfer timeout 4 ms (1 ms, 0.25 ms and 1 ms at 400 kHz;
`kiseki_proto::eddy_probe_timing`). Before any configuration: 400 kHz,
pull-ups off. `docs/eddy-probe.md` "Firmware".

### Wiring on the SKR Mini E3 V3.0

```sh
cargo fw build --board btt-skr-mini-e3-v3.0 --config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'
```

| coil board | SKR Mini E3 V3.0 | note |
|---|---|---|
| SCL | EXP1 pin 4 (PB8, I2C1_SCL AF6) | label "A3" |
| SDA | EXP1 pin 5 (PB9, I2C1_SDA AF6) | label "A1" |
| GND | EXP1 pin 2 | |
| VCC | SPI1 pin 7 (3.3 V) | EXP1 pin 1 is **5 V**: only for a coil board with its own regulator. A bare LDC1612 needs 2.7 to 3.6 V (SNOSCY9A §6.3). VERIFY the coil board |

Alternative: EXP1 pin 8 (PA9, SCL) and pin 6 (PA10, SDA), also I2C1 at
AF6 (`i2c-bus "EXP1.8,EXP1.6"`; DS13560 Rev 6 Table 13, p. 56; the
image uses no USART1, whose TX/RX these pins also carry). **The user's
Ender 3 uses this** (user-stated 2026-12-01): a BTT Eddy coil board with
its own 3.3 V regulator fed from EXP1 pin 1 (5 V), GND pin 2, address
0x2A, own 12 MHz oscillator, and no pull-ups (none can be added), built
with `i2c-bus "EXP1.8,EXP1.6"` (100 kHz and internal pull-ups from the config's `i2c-bus`); its config was removed 2026-12-03 (the printer now uses the Eddy USB, `configs/printers/ender3-skr-mini-eddy.kdl`). Either uses the display header: no Ender
display at the same time. Not PB6/PB7: no header has them; they carry the
on-board AT24C32 EEPROM (0x50, never used by this firmware) with 4.7 kOhm
pull-ups R75/R76 to 3.3 V ([SCH], board file).

**Pull-ups**: I2C needs them on both lines. The board file records none
on PB8/PB9 (EXP1 is the encoder header; any pull-ups there are on the
display side). **VERIFY** on the SKR schematic and on the coil board:
if neither has them, fit 2.2 to 4.7 kOhm from SCL and SDA to 3.3 V (to
3.3 V, never 5 V). The MCU's ~40 kOhm internal pull-ups are too weak
for 400 kHz; they are enabled only by `internal-pull-ups #true` on the config's bus,
meant with `speed-khz 100` (rise time about 1.7 µs at 50 pF,
still above the 1 µs the I2C specification allows at 100 kHz:
hardware test 195 measures it; `docs/eddy-probe.md` "Firmware").
Hardware test 92 checks the rise time with external pull-ups. Keep the cable short (a few tens of cm); the
coil board's ADDR pin picks 0x2A (low) or 0x2B (high).

### EBB36 V1.2

The board file has a 4-pin `I2C` header (PB3 SCL, PB4 SDA, 5 V, GND)
but no `i2c-bus`: default EBB36 images have no probe.
`i2c-bus "I2C.3,I2C.4"` builds one (I2C2, AF8); the toolhead-probe
flow over CAN is bean ksk-b255.

## Driver SPI bus (TMC5160) -- not run on hardware

SPI stepper drivers (TMC5160; docs/tmc5160.md) on the board's driver SPI
bus: soldered drivers (`driver "tmc5160" { spi-bus cs= }`) and socket
modules (`driver "socket" { comm-pin; spi-bus }`, from the config's
`socket-modules`).
**Only with the build option** `spi-bus "<value>"` (`spi-bus`),
which `cargo fw` derives from the printer config's `spi-bus`
declaration on the device (user decision 2026-12-08; docs/config.md "SPI
buses"): the board bus name (`SPI1-BUS`, `MOT-SPI-BUS`), or `@<sck>,@<miso>,@<mosi>`
for the same wires bit-banged. Without it the image never clocks,
configures or takes the pins of the bus: no socket takes SPI modules
(a `tmc5160` module is refused by the build), and soldered SPI
drivers are left unused (parked, with a build warning; a printer config
with a TMC5160 and no declared bus is refused at load, so only a direct
`fw/` build gets there). The option may also name any other board
`spi-bus`: the image then has no driver SPI bus, and unless the
accelerometer is on it (below) only opens it (`src/spi_open.rs`: clocked,
configured, pins taken, no transfer, no chip select; user decision
2026-12-08). The pin form is only the driver bus's wires. While the bus
is selected, the chip selects of soldered SPI drivers the image leaves
unused are held high (`parked_cs!`). The drivers' task opens the bus
only when the driver table routes a driver to it (a soldered driver in
use, or a `tmc5160` socket module); a selected bus with no such driver
(e.g. the Manta's `MOT-SPI-BUS` with only TMC2209 modules) is opened by
`src/spi_open.rs` instead.
`cargo fw build --board <board>` declares nothing, so a board-mode image
has no bus; `--config-node 'spi-bus "drivers" from="main:MOT-SPI-BUS"'` builds
it in. `src/driver_spi.rs`:

- the bus is a hardware SPI (`spi-bus "..." peripheral="SPI1" ...`; embassy's
  blocking `Spi`, mode 3, no DMA, no interrupt, MISO pulled up;
  `cfg(driver_spi_hw)`; SCK exactly 1 MHz from a 64 MHz kernel clock:
  on the H723 `pll1_tree` sets SPI123SEL to per_ck = HSI, whose reset
  value pll1_q_ck is not running and would make embassy panic at boot,
  RM0468 Rev 3 §8.7.19 p. 393; the build asserts embassy's divider gives
  at most 1 MHz and start-up checks it again) or bit-banged (`peripheral="none"`;
  `kiseki_fw_support::soft_spi::SoftSpi`, mode 3, half period at least
  500 ns by a core-clock cycle wait, so at most 1 MHz); a hardware bus's
  pins are checked against the chip's SPI pin sets (G0B1, H723 SPI1 and SPI3);
- a job is two 40-bit datagrams with the chip select low for each (at
  least 500 ns before the first clock edge) and high at least 1 us after (`soft_spi::datagrams`, `kiseki_fw_core::tmc_spi`),
  in thread mode from the driver task, never from the motion interrupt,
  nothing masked (`./check-tick-code.sh` unchanged);
- every SPI job runs in the one driver task (`drivers.rs`) beside the
  image's UART and line jobs: a socket module's comm pin is its chip
  select, push-pull high from boot like a soldered driver's `cs=` (user
  decision 2026-12-08); soldered SPI drivers beside a UART driver bus
  build (the G0 fixture board `fw/test-configs/boards/stm32g0b1-uart-spi-check`,
  no real board; ksk-4oze) and beside lines (the Sovol Zero: X/Y TMC5160s
  and the Z TMC2209's own line).

Boards with a driver SPI bus: Octopus V1.1 H723 (SPI1, PA5/PA6/PA7),
Manta M8P V2.0 (bit-banged on PG8/PG7/PG6) and the Sovol Zero main board
(`DRV-SPI-BUS`, bit-banged); their images contain it only with
`spi-bus "SPI1-BUS"` / `=MOT-SPI-BUS` / `=DRV-SPI-BUS` (`scripts/check-fw.sh` builds
the Manta (with and without socket modules) and Sovol images with their
bus in the normal set, the Octopus ones in the full set). No G0 board has
SPI drivers; the G0 fixture board (UART bus plus a TMC5160) is a normal
test config. Hardware tests 329 to 332, and 341 for the Sovol Zero.

## Load cell (HX711, `load-cell`) -- not run on hardware

Design and chip facts: `docs/load-cell.md`. The option names the board's
`load-cell` resource; `cargo fw` sets it only from a printer config's
`load-cell` node on the device. Without it nothing of the reader is built
and the load-cell endpoints are compiled out (answered as an unknown key).
Every STM32 family builds it; the RP2040 image has no reader.

* `fw/kiseki-fw-support/src/hx711.rs` holds the reader's decisions;
  `fw/kiseki-fw-stm32/src/load_cell.rs`
  drives the two pins and hands readings to fw-core.
* A thread-mode task: PD_SCK an output (low), DOUT an input with the
  board's `dout-pull`. DOUT is polled every 0.5 ms; a reading is stamped
  with the device tick of the poll that saw data-ready.
* Each clock pulse: PD_SCK high, a busy wait asked for 1 µs, DOUT
  sampled, PD_SCK low, all with interrupts masked
  (`cortex_m::interrupt::free`), then the same wait low with interrupts
  on. `cortex_m::asm::delay` takes 3 to 5 cycles per asked cycle on the
  F103 with its flash wait states, so a high phase is about 3 to 5 µs
  (T3 allows 50 µs) and a reading about 0.2 to 0.3 ms. An interrupt can
  never stretch a high phase towards the chip's 60 µs power-down; the
  motion interrupt waits at most one high phase per pulse, 25 to 27 per
  reading.
* A new configuration resets the chip (PD_SCK high 200 µs, then low); the
  first four readings after it, and four more after a gain other than
  A128 takes effect, are dropped (the settling time is four conversion
  periods). The first data-ready after a reset may take three ready
  timeouts.
* DOUT still low after the last pulse is `DoutStuckLow`; no data-ready
  for the ready timeout is `NoDataReady`, once per timeout while it lasts.
* Cost on the SV06 ACE toolhead (STM32F103CB, `release-small`): 4 676 bytes
  of flash and 88 bytes of RAM, the fw-core endpoints included.
* The SV06 ACE toolhead: PD_SCK PB13, DOUT PB15 with the pull-down. PB5,
  a third line of the front end, is never driven (it may be tied to the
  probe input PB6).

## Accelerometer (ADXL345, LIS2DW12, `accelerometer`) -- not run on hardware

Resonance measurement slice 5. `accelerometer "<board resource>"` (EBB36: `ADXL345`)
builds the accelerometer task for the resource's chip (`kind=`) into the image; its bus must be opened too,
`spi-bus "<the resource's board spi-bus>"` (EBB36: `SPI2-BUS`), else the
build fails. `cargo fw` sets the first from the printer config's
`accelerometer` node (the resource only) and the second from its `spi-bus`
declaration; the bus alone builds no task (user decision 2026-12-08).
One SPI bus per image: a bus carrying both
the board's SPI drivers and an accelerometer is refused, and an image with
the accelerometer's bus has no driver SPI bus (bean ksk-lcxp). The pin form
on the accelerometer's wires is refused (the board bus is named). The
resource must be an `accelerometer kind="adxl345"` or `kind="lis2dw12"`
(the kind picks the chip the task reads: build.rs writes
`board::AccelChip`, ksk-bthe; proposal section 17) on a board `spi-bus`
whose SCK, MISO and MOSI a SPI of the chip serves
(`kiseki_fw_support::tables::STM32G0B1_SPI`, from DS13560 Rev 6 Tables 13 to
18; on the F103 `STM32F103_SPI`, and SPI2 only, see "STM32F103" below),
or a bit-banged one on any port pins ("Bit-banged bus" below).
STM32G0 and STM32F103 only (the F103 since ksk-iwoq): `cargo fw`
refuses an accelerometer on an H7 or RP2040 device, the STM32 build an H7
one, and the RP2040 build any `spi-bus` (no sensor is fitted to
such a board; slice 7). Without the option nothing of it is
built, and the accelerometer endpoints answer as unknown keys: the EBB36
CAN, USB and eddy-probe images and the RP2040 image are byte for byte those
of the branch's base, built in the same directory (flash image compared,
2026-12-07); the SKR image differs only in two panic-location line numbers
of `main.rs`.

* **LIS2DW12** (ksk-bthe): no real board in the repo carries one yet; the
  Sovol Zero toolhead's (F1) is built (ksk-iwoq, "STM32F103" below). The build-check fixture
  `fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl` (the EBB36 with a
  LIS2DW12 for its ADXL345, never flashed) builds the image:
  `cargo fw build --test-config fw/test-configs/g0-lis2dw.kdl`
  (100 352 + 168 bytes, 2026-12-09, after ksk-iwoq). Same SPI mode, clock, pins and DMA as
  below; 800 or 1600 Hz only; the first 3 entries of a stream are dropped
  (DS11811 Rev 9 Table 13 p. 22).
* **EBB36 V1.2:** `ADXL345` on `SPI2`: SCK PB10 (AF5), MISO PB2 (AF1), MOSI
  PB11 (AF0) (DS13560 Rev 6, Table 15 "Port B alternate function mapping
  (AF0 to AF7)", p. 58), chip select PB12 driven as a GPIO. The INT pins
  are not used (their wiring is not in the board file): the task polls.
* **SPI:** embassy-stm32's async master, mode 3 (CPOL 1, CPHA 1), 4 MHz
  (the 64 MHz bus clock / 16; the chip's maximum is 5 MHz), DMA for both
  directions, no SPI interrupt. Each transaction is one chip-select-low
  `transfer_in_place`; a drop guard raises chip select also when the
  task's 1 ms timeout drops a transfer.
* **DMA channels (STM32G0B1):**

  | channel | user | image |
  |---|---|---|
  | DMA1 CH1, CH2 | eddy probe I2C (TX, RX), embassy | `i2c-bus` |
  | DMA1 CH3 | addressable LED chain (timer-paced, own code) | `neopixel` |
  | DMA1 CH4, CH5 | accelerometer SPI (TX, RX), embassy; interrupt vector `DMA1_CH4_7_DMA2_CH1_5_DMAMUX1_OVR` (shared, at the HAL level like every driver line) | `accelerometer` |

  Every combination builds (probe + chain + accelerometer use disjoint
  channels; DMAMUX routes any request to any channel).
* **STM32F103 (Sovol Zero toolhead, ksk-iwoq):** `LIS2DW` on `SPI2`: SCK
  PB13, MISO PB14, MOSI PB15 (SPI2's only pin set, no AFIO remap; DS5792
  Rev 13, Table 5, pp. 33-34), chip select PB12 as a GPIO. The F1 has no
  DMAMUX: SPI2's requests are fixed, RX on DMA1 channel 4 and TX on
  channel 5 (RM0008 Rev 21, section 13.3.7, Table 78 "Summary of DMA1
  requests for each channel", p. 282), each with its own interrupt line
  (`DMA1_CHANNEL4`, `DMA1_CHANNEL5`, at the HAL level like every line).
  The same two channels carry I2C2 (TX 4, RX 5) and USART1 (Table 78):
  an image with the toolhead's eddy probe on I2C2 too shares them, one
  sensor at a time (K-553, `cfg(shared_sensor_dma)`; the accelerometer
  task builds its SPI master only while it has work, from the channels it
  takes out of the image's `sensor_dma::DmaShare`, and gives them back
  when idle; refusals both ways: `docs/eddy-probe.md` "DMA shared with
  the accelerometer"). No other F1 user takes them (no LED chain, no DMA
  on the link or the driver line). SPI1 and
  SPI3 are refused for the accelerometer on the F1 (their DMA mappings are
  not wired up). SPI2 is clocked from APB1 (DS5792 Rev 13, Table 20,
  p. 56; RM0008 section 7.3.8, SPI2EN, p. 116), 36 MHz on the crystal
  tree: the SPI clock is the fastest divider at or below the chip's 4 MHz,
  36 MHz / 16 = **2.25 MHz** (RM0008 section 25.5.1, SPI_CR1 BR,
  pp. 742-743; /8 would be 4.5 MHz), 32 / 8 = 4 MHz on the 64 MHz
  fallback tree (`accel_chip::spi_clock_at_most`; the G0 stays 64 / 16 =
  4 MHz). A poll at 1600 Hz (2 + 7 x 8 bytes) is then about 0.21 ms of
  bus time, plus embassy's per-transfer set-up. Image
  (CAN, logging on, motor E unused, 2026-12-09): 125 508 + 188 bytes, 24 %
  of the 504 KiB window (+17.8 KiB over the image with SPI2 only opened).
  `cargo fw build --test-config fw/test-configs/zero-toolhead-lis2dw.kdl`, or
  `cargo fw` with a printer config's `spi-bus` and `accelerometer`
  nodes.
* **Bit-banged bus (SV06 ACE toolhead):** a board `spi-bus` written
  `peripheral="none"`, for a sensor on pins no SPI peripheral has: the
  LIS2DW on SCK PB9, MISO PA10, MOSI PB12, chip select PB8
  (`src/soft_spi_bus.rs` over `kiseki_fw_support::soft_spi::SoftSpiDevice`,
  `cfg(accel_spi_gpio)`). Mode 3, the only mode built; SCK at most the
  chip's 4 MHz. No DMA and no interrupt, so it shares nothing with the
  eddy probe. The core clocks every bit in thread mode with interrupts on:
  the motion tick preempts it (a stretched bit is harmless to an SPI
  slave), and the other tasks run between two transactions, so they wait
  for one FIFO entry at most, not for a whole FIFO. CPU cost of the
  clocking alone on the F103 at 72 MHz, computed from the image's code and
  not measured: 1.2 to 2.0 us a bit, so 70 to 115 us an entry, and about 5
  to 10 % of the CPU at 800 Hz, 11 to 19 % at 1600 Hz, only while a stream
  runs; polling the other tasks after each transaction comes on top. 3200 Hz (ADXL345) is refused by the
  config and by a recording. The STM32G0 takes such a bus too; only a
  build-check board has one (`fw/test-configs/full/g0-soft-spi.kdl`).
* **Where it runs:** a thread-mode task joined with the eddy probe task in
  `main.rs` (the local `eddy_probe_task` holds both then; not renamed,
  because editing `main.rs` moves bytes of the SKR image); nothing in the
  motion interrupt. While no stream runs it makes
  no bus traffic (one standby write at boot and after each stream) and
  wakes every 1 ms to look for work. While streaming it polls every 8
  nominal sample periods (10 / 5 / 2.5 ms at 800 / 1600 / 3200 Hz): one
  2-byte FIFO_STATUS transfer, then one 7-byte transfer per entry (at most
  33), each entry pushed to fw-core under the link lock (site `other`,
  constant work) with the tick read before its transfer. On the wire at
  4 MHz: 4 µs for the status, 14 µs per entry, and at least 6 µs between an
  entry's end and the next FIFO read (the chip's 5 µs pop time, Rev. 0
  p. 13, waited on a timer, the CPU free): a normal poll at 1600 Hz (8
  entries) is about 0.17 ms of bus time, a full FIFO about 0.7 ms, plus
  embassy's per-transfer set-up (unmeasured; hwtest).
* **A chip that reset** (power glitch, cable): every stream start writes the
  run's whole configuration again and reads it back (7 writes, 5 reads;
  `NotConfigured` on a mismatch). During a stream a chip that delivers fewer
  than 16 samples (half the rate) in 4 polls is checked, so a reset is
  reported (`NotConfigured`) within 8 poll periods (80 / 40 / 20 ms at 800
  / 1600 / 3200 Hz), at no bus cost to a healthy stream. Samples read in
  that time may be in the reset format.
* **Motion tick:** unchanged except one compare. The batch flush runs in
  the link work task woken by the tick's existing eddy-probe flush slot:
  the tick's wake-up condition now also holds in an accelerometer image
  (`cfg!(any(eddy_probe_bus, accelerometer))`), two instructions in
  `SysTick` (`cmp`, `beq`) that the eddy image already had; `run_chore` is
  instruction for instruction the same, and in the eddy + accelerometer
  image `SysTick` is the eddy image's (compared by disassembly,
  2026-12-07). `check-tick-code.sh` runs in `scripts/check-fw.sh` on that image
  too (`SysTick` 2 396 instructions; 2 440 on the CAN + accelerometer
  image).
  The tick cost with a stream running on hardware is a hwtest.
* **Sizes** (2026-12-07, the EBB36 CAN image built then with the
  equivalent variables, `arm-none-eabi-size`, text / data / bss; budget 95 %
  = 116 736 bytes of text + data; both columns built in the same directory,
  another checkout path moves them by tens of bytes, ksk-05n5):

  | image | without | with `spi-bus "SPI2-BUS" accelerometer "ADXL345"` | flash cost | left of 116 736 |
  |---|---|---|---|---|
  | EBB36 CAN | 88 572 / 168 / 13 232 | 99 516 / 168 / 14 160 | +10 944 | 17 052 |
  | EBB36 USB | 85 652 / 80 / 12 128 | 97 300 / 80 / 13 056 | +11 648 | 19 356 |
  | EBB36 CAN, eddy probe I2C.3/I2C.4 | 103 968 / 168 / 14 072 | 114 252 / 168 / 14 848 (at `9393620a`, before the rebase) | +10 284 | **2 136 bytes left (114 600 of 116 736) when slice 5 landed** |

  Through `cargo fw build --board btt-ebb36-v1.2 --config-node
  'accelerometer "toolhead" from="main:ADXL345"'`: 99 516 / 168 / 14 160;
  with the eddy probe on I2C.3/I2C.4 as well: 114 252 / 168 / 14 848 (at `9393620a`, before the rebase)
  (2 136 bytes left (114 600 of 116 736) when slice 5 landed). RAM: +928 bytes (+776 beside the probe):
  fw-core's stream state (`AccelPort`, a static) and the task.

## CAN link (EBB36 CAN V1.2)

`cargo fw build --board btt-ebb36-v1.2` builds the CAN image
(the board's first link; USB is not compiled in). What it does
(`src/can_link.rs`, `kiseki_fw_core::can_port`; **not run on hardware**,
hwtest 75-87):

* FDCAN2 on PB0 (RX) / PB1 (TX), **classic CAN only** (no FD frames, no
  bit-rate switching), kernel clock = the 8 MHz crystal. Bit timing is
  derived at build time (`kiseki_fw_support::can_timing`) and logged at
  boot:

  | bit rate | prescaler | quanta (1 + TSEG1 + TSEG2) | sample point | SJW | tolerance |
  |---|---|---|---|---|---|
  | 1 Mbit/s (default) | 1 | 1 + 5 + 2 = 8 | 75 % | 2 | 9803 ppm |
  | 500 kbit/s | 1 | 1 + 13 + 2 = 16 | 87.5 % | 2 | 4854 ppm |
  | 250 kbit/s | 2 | 1 + 13 + 2 = 16 | 87.5 % | 2 | 4854 ppm |

  The sample point follows the rate (CiA 301, also the Linux default):
  75 % above 800 kbit/s, 80 % above 500 kbit/s, 87.5 % at and below
  500 kbit/s. Set the host adapter to the same point and check what it
  really uses (`ip -details link show can0` prints `sample-point`).
  A rate the crystal cannot hit exactly fails the build. The tolerance is
  the per-node oscillator deviation the timing allows (ISO 11898-1
  conditions); the crystal is good to well under 100 ppm.
* Hardware accept filters: discovery commands `0x7E0` (RX FIFO 1) and,
  once assigned, the node's host -> device id (RX FIFO 0); everything else
  (other nodes, extended and remote frames) is rejected by the controller.
* Discovery and node id exactly as `docs/protocol.md` ("CAN discovery",
  "CAN firmware duties"): silent until a host assigns a node id, the
  outbox dropped meanwhile; identity by key on `READ_ID` (rate-limited);
  discovery frames never count as host traffic. Discovery key from the
  96-bit UID and the device id; twin-check nonce mixed at boot from ADC
  noise and LSI-vs-crystal jitter (`src/entropy.rs`, logged at boot).
* Transmit: queue mode (priority by id), one frame in flight, node traffic
  before discovery replies; a frame nobody acknowledges is cancelled after
  50 ms (a lone board does not spin or block anything). Receive-FIFO
  overruns, bus-off and error-passive are logged; bus-off recovers by
  itself.
* Link loss: CAN has no disconnect event. A pulled cable, a stopped host
  or a bus-off all look like silence; the device's host-loss timer
  (default 5 s) and the heater deadlines (at most 2 s) act from the motion
  interrupt without any frame, as on USB. A `RESET`/`FORGET` that drops
  the node id is treated like a USB disconnect (motion stops at once).
* TMC2209: one wire, PA15 (USART2_RX), run as USART2 half duplex with TX
  and RX swapped, open drain with the internal pull-up, own bytes read
  back for the echo check.
* Reboot to bootloader: Katapult (`bootloader "katapult" offset=0x2000`,
  user decision 2026-11-27: every board has Katapult).
  `ks-device --can can0 --id <ID> bootloader` sends
  `kiseki/bootloader/enter` over CAN; the device turns heaters and drivers
  off, answers, and resets into Katapult by the same RAM request as on USB
  (the request does not depend on the transport). Flashing: below.

Host side (Linux SocketCAN, USB-CAN adapter or CAN bridge board). These
`ip link` lines last until the adapter leaves USB; a printer sets the
interface up with systemd-networkd instead (`docs/user/03j-can-adapter.md`,
"Setting up the interface so that it survives a reset"), which a Kiseki
mainboard's CAN bridge needs (a new interface after every reset):

```sh
sudo ip link set can0 type can bitrate 1000000 sample-point 0.75   # = can-bitrate; 0.875 at 500k and below
ip -details link show can0                       # record the adapter's actual sample-point
sudo ip link set can0 txqueuelen 128             # default 10: bursts hit ENOBUFS (the host backs off, slower)
sudo ip link set up can0
cargo build -p kiseki-device
target/debug/ks-device devices --can can0       # passive scan: lists the EBB36
```

A printer config names the toolhead by device id on the CAN interface
(`configs/sim/corexy-4z-ebb36.kdl`: `link "can" interface="can0" id=...`).

### Flash the EBB36

**Normal path: Katapult over CAN** (untested on hardware: tests 88, 89).
Prerequisites, the user's job once per board: Katapult built for the
STM32G0B1 with **CAN on PB0/PB1** as its interface (offered by Katapult's
`src/stm32/Kconfig`, although its README lists CAN for F-series only:
unverified on this chip until test 88), the **8 KiB** application offset
(`0x2000`, the board file's value) and the **same CAN bit rate** as Kiseki
(1 Mbit/s: Katapult's `CANBUS_FREQUENCY`, default 1000000; Katapult does
not autobaud), installed through ROM DFU (below) with Katapult's own
instructions. Katapult's `scripts/flashtool.py` on the host. Then:

```sh
cargo fw build --board btt-ebb36-v1.2
arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32 kiseki-ebb36.bin
# Kiseki running: reboot it into Katapult (refused while a motor moves)
target/debug/ks-device --can can0 --id <ID> bootloader
# Katapult speaks its own CAN protocol and addresses nodes by its own UUID:
python3 flashtool.py -i can0 -q                       # lists the node(s) waiting in Katapult
python3 flashtool.py -i can0 -u <UUID> -f fw/kiseki-ebb36.bin
```

Katapult's README says to query only with a single Katapult node waiting.
The build tool does all of this itself (`cargo fw flash --config <printer.kdl>
--device tool`, flash slice 4, `docs/user/05-flashing.md`;
simulator only, not run on hardware): it addresses the node by the UUID
computed from the board's `uid_hash` (`ks-device ... identify` prints it
as `Katapult CAN UUID`), so other waiting nodes do not matter.
A board with no valid application (first install, or a failed flash)
stays in Katapult by itself. Over USB-C (bench image, `link "usb"`)
the USB flow of the SKR applies ("Flash with Katapult").

**Recovery path: ROM DFU over USB-C** (no probe, also the way to install
Katapult itself). Writing a Kiseki image at `0x0800_0000` over DFU
replaces Katapult; for that build with `bootloader "none"`.

* **ROM DFU over USB-C**: with the board powered off, hold
  BOOT, plug in USB-C (or press RESET while holding BOOT), release BOOT;
  the STM32 system bootloader enumerates as `0483:df11` "STM32 BOOTLOADER".
  Then:

  ```sh
    cargo fw build --board btt-ebb36-v1.2 --config-node 'bootloader "none"'
  arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32 kiseki-ebb36.bin
  dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D kiseki-ebb36.bin
  ```

  If the BOOT button is ignored (the board boots the application
  instead): on the STM32G0 the BOOT0 pin counts only when the option bit
  nBOOT_SEL is 0; check the option bytes with STM32CubeProgrammer over SWD
  (hardware test 75).

  `:leave` starts the application after the download (dfu-util may report
  an error at the very end when the device detaches; check that the image
  runs). Some EBB36 batches need a jumper to power the board from USB-C
  (see the vendor manual); without it, power the board from 24 V.
* **SWD** (SWDIO PA13, SWCLK PA14 on the SWD pads): PA13 is also the
  status LED, which the firmware drives, so after the first boot the probe
  cannot attach while the firmware runs. Flash under reset:
  `probe-rs download --chip STM32G0B1CBTx --connect-under-reset
  target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32`, and build with
  `status-pin "PB9"` (probe header pin 3) when you want RTT logs.

Bench bring-up before any CAN wiring: `link "usb"` builds the same
firmware with the USB link on the USB-C port (one link per image), so the
board can be tested with `ks-device --serial ...` like the SKR.

## Sovol Zero toolhead (STM32F103) -- not run on hardware

Bean ksk-ve3r; board file `configs/boards/sovol-zero-toolhead.board.kdl`;
chip module `src/chip/f1.rs`, CAN controller `src/can_link/bxcan.rs`.
References: RM0008 Rev 21, DS5319 Rev 20 (F103x8/xB, the toolhead's
part) and DS5792 Rev 13 (F103xC/D/E), in `~/proj/kiseki-docs/`.

```sh
cargo fw build --board sovol-zero-toolhead
```

* **What is known and built.** STM32F103 with an 8 MHz crystal, run at
  72 MHz (PLL x9; AHB 72, APB1 36, APB2 72 MHz, ADC 12 MHz), CAN on PB8
  (RX) / PB9 (TX) at 1 Mbit/s through the bxCAN (AFIO remap), Katapult
  of 8 KiB with the application at 0x0800_2000. These facts come from the
  user's working stock setup (2026-12-08), not from a document or a
  measurement. The toolhead stays CAN: PA11/PA12, the F103's USB pins,
  are the extruder's enable and its driver's line on this board, so the
  board file has no USB link (the F1 USB link is below, "USB link
  (ksk-pirk)", on a fixture board).
* **The pins (ksk-fxtx).** From the user's stock setup, checked against
  DS5792 Rev 13 Table 5: the hotend heater PB7, the part fan PB0 and the
  hotend fan PA6 (software PWM; the hotend fan's tachometer PA1 is not
  modelled), the thermistor PA5 (ADC12_IN5, 11 500 ohm pull-up), the X
  endstop PA10 (MCU pull-up), the extruder (step PA8, dir PA9, enable
  PA11 active low) with a soldered TMC2209 on its own line PA12 (address
  3, 0.150 ohm), I2C2 (SCL PB10, SDA PB11) for the LDC1612 and the
  LIS2DW's chip select PB12 on SPI2. The image holds the heater and fans
  inactive from boot, drives them for the host and reads the thermistor
  and the endstop.
* **The extruder line (K-639).** The TMC2209's own line PA12 is a socket
  line (`docs/tmc2209.md` "Socket lines"), built for the F1 by
  `src/socket_bus_f1.rs`: TIM1 at the bit rate paces DMA1 channel 6 (CC3,
  one BSRR word per bit out) and channel 2 (CC1, one IDR sample per bit
  in, at its centre), and once the request is out TIM1 runs in reset mode
  on its external trigger ETR, which is PA12, so each falling edge of the
  reply restarts the bit grid (the decoder: `kiseki_fw_support::sw_uart::
  resync`). Only PA12 can be such a line on the F1 (`tables::socket_lines`
  refuses any other), and one. The motor is gated from boot like every
  line driver. Channels 4 and 5 stay the sensors'. 1 KiB of statics
  (372 bytes of transmit words, 418 of samples, the task). Not run on
  hardware (hardware tests in K-PLAN-11).
* **What is not.** No status LED is known (the stock
  setup names none), so the image has none (a `status-pin` would be a
  guess at a free pin). The I2C2 bus is
  built when a config declares it (K-553: the LDC1612, no internal
  pull-ups on the F1, its DMA shared with the LIS2DW12's; "Eddy probe"
  and `docs/eddy-probe.md`); the LIS2DW12 on SPI2 is read (ksk-iwoq,
  "Accelerometer"); hardware PWM is not built for the F1 yet.
* **Part number and size.** An **STM32F103xB**-class part, 128 KiB flash
  and 20 KiB RAM (hwtest 333, K-549, 2026-12-09, read through the
  toolhead's Katapult over CAN: F_SIZE reads 128 KiB, the first block
  above it does not read back, and the Katapult and stock vector tables
  both put the stack at the top of 20 KiB). Built as the STM32F103CB
  (LQFP48, feature `stm32f103cb`: the smallest package with every pin the
  board file names). Not read yet: the package marking and DEV_ID (they
  need SWD) and the RAM size directly. (It was first assumed an xE, 512
  KiB / 64 KiB, user decision 2026-12-08; the stock setup's "stm32f103xe"
  is Katapult's default name for every F103, `docs/katapult-interface.md`
  "STM32F103", not evidence of the part.) With 120 KiB after Katapult the
  F1 builds at opt-level s (`release-small`, as for any board of 128 KiB
  or less) with the standard 85 % budget (104 448 bytes) and logging off
  by default. 2026-12-09, CAN link only: the build-check image 73 412
  bytes of flash, 12.2 KiB of statics; with the LIS2DW12 on SPI2 85 124
  bytes and 13.1 KiB (logging off), 101 056 bytes and 14.2 KiB with
  `log #true` (96.8 % of the budget). 2026-12-09 (K-553, logging off):
  the LDC1612 on I2C2 alone 88 520 bytes, 12.9 KiB of statics; with the
  LIS2DW12 too (`fw/test-configs/zero-toolhead-eddy-lis2dw.kdl`) 101 012
  bytes (82.2 % of the window, 3 436 bytes left of the budget) and
  13.7 KiB of statics; the LIS2DW12 image alone measured 85 728 bytes then.
  2026-12-11 (with K-614, the F1 I2C bring-up): both sensors 102 432
  bytes (83.4 %, 2 016 bytes left of the budget). 2026-12-11 (K-639,
  the extruder driven: the driver task, its line and motor E's step code):
  both sensors 109 936 bytes (89.5 %; the budget is 92 % since, user
  decision, 3 113 bytes left), 14.3 KiB of statics and a stack of 5 792
  bytes; the LIS2DW12 alone 94 352 bytes; nothing opened 81 512 bytes.
  Logging on with both sensors is a debug image (budget off); it has no
  room for the extruder (5.4 KiB over the flash with it), so
  `fw/test-configs/zero-toolhead-eddy-lis2dw-log.kdl` keeps it unused. The medium-density parts have 43
  NVIC lines (`chip::NVIC_LINES`), no SPI3
  (`tables::STM32F103_SPI`) and no TIM5 (the entropy note below).
* **RAM and the Katapult request slot.** Katapult's F103 build is
  configured for 20 KiB of RAM on every F103 but the x6 (its Kconfig
  `RAM_SIZE` 0x5000), so it reads a request from 0x2000_4FF8, the last 8
  bytes of the xB's 20 KiB. The image's RAM is 0x2000_0000..0x2000_4FF8
  with the stack at its bottom and the statics above it (K-618): the
  section `.kiseki_stack` starts the RAM and takes what `.data`, `.bss`
  and `.uninit` leave (rounded down to their alignment, so the statics
  end at most a few bytes below the slot); `_stack_end` is 0x2000_0000
  and `_stack_start`, the initial SP, the start of `.data`. The size is
  derived at link time from the statics' own span (`build.rs`: a forward
  reference lld resolves by re-running its address assignment; ASSERTs
  check the stack starts the RAM, ends 8-byte aligned where `.data`
  starts, and that the statics end below the slot). Every F103 image has
  this layout (`kiseki_fw_support::chip::stack_below_statics`), the
  Katapult-less fixture images too; the split layout, statics above the
  slot and the stack below it, ksk-151w, applies instead to a part with
  more RAM than Katapult's (the STM32F103RE behind Katapult, a fixture:
  `fw/test-configs/full/f1-xe-usb-katapult.kdl`). The stack has what
  the statics leave, measured 2026-12-10 on the crankyfrank toolhead
  (`configs/machines/crankyfrank.kdl --device toolhead`, the LDC1612 and
  the LIS2DW12, after K-615 and its tasks-future change): 6 792 bytes
  with logging off, 5 616 with `log #true` (4 bytes less than with the
  stack on top, the rounding).
  An overflow runs off the bottom of the SRAM: the write below
  0x2000_0000 faults, and the HardFault entry (`panic.rs`, assembly)
  finds SP below `_stack_end`, moves it back to `_stack_start` before any
  Rust code runs and enters the usual handler, which forces the outputs
  safe, logs `hard fault: stack overflow (sp ...)` and halts until the
  IWDG resets the chip. (SP above `_stack_start - 32`, where no exception
  frame fits, logs `sp ... above the stack`; any other fault reads the
  stacked PC first. On all three paths the Rust handler runs from
  `_stack_start`, never on the faulting SP, so an ordinary fault with SP
  just above `_stack_end` cannot lock up in the handler's first push; a
  debugger halted there sees the handler's stack, not the faulting chain.)
  **The bound.** That holds only when the first write below the SRAM
  lands in the 2032 reserved bytes 0x1FFF_F810..0x1FFF_FFFF. Below them
  are the option bytes (0x1FFF_F800..0x1FFF_F80F) and the system memory
  (0x1FFF_F000..0x1FFF_F7FF, the ROM bootloader) (RM0008 Rev 21, section
  3.3, p. 50, and Table 5, p. 55; DS5319 Rev 20, Figure 11, p. 34), and
  what a data write there does is not documented: if it is ignored, the
  function runs on with ROM bytes for locals and may write the statics
  through them. A function whose frame is larger than the gap can write
  there first. So `cargo fw` runs `fw/check-stack-frames.sh` on
  every image it links for a chip with this layout, and the build (and
  `flash`) fails when it fails (see "The build tool"): every frame,
  pushes plus SP adjustments, at most 1536 bytes, and at most 448 for a
  frame with an SP adjustment not preceded by a push (a leaf whose top is
  not written first); 1536 + 448 + 36 (an exception frame with its
  alignment word) is within 2032, the reasoning is in the script's
  header. An SP write the script cannot size (`mov sp`, `sub sp` by a
  register not set right before) fails it, and so does a disassembly it
  cannot make sense of. It sizes frames, not call chains; the chains are
  `fw/check-boot-stack.sh`'s ("Three guards" below). On every F103 image
  the largest frame is `motion::store` of the motion context: 1 232 bytes
  on the CAN toolhead images, 1 088 on the USB fixture
  (`fw/test-configs/f1-usb.kdl`,
  whose main task poll frame was 2 728 bytes until the tasks' future was
  built in place, "The tasks' future" above). The one exemption is the
  large test frame below, in its own image. Its self-test is
  `fw/check-stack-frames-test.sh` (run with `scripts/check-fw.sh`'s fixed
  steps). An image flashed with `flash --elf FILE` is not checked
  (nothing is built): build it with
  `cargo fw`.
  **The floor.** The link fails when the statics leave less than 5 KiB of
  stack (`STACK_MIN_BYTES` in `build.rs`): the deepest peaks measured
  ("Boot stack" above, K-615) are 4 280 bytes at boot and 4 200 in the
  steady state with logging on, the deepest HAL handler and SysTick
  nested, so 5 KiB keeps about 800 bytes over them; the tightest image,
  the crankyfrank toolhead with logging on, has 5 616 bytes.
  **Three guards.** `fw/check-stack-frames.sh` (`cargo fw`, F103
  images): any single frame at most 1 536 bytes, so an overflow cannot
  jump the 2 032-byte reserved gap. `fw/check-boot-stack.sh`
  (`scripts/check-fw.sh`, every image, checks the F103 ones): each
  image's stack minus its boot chain leaves at least 1 600 bytes for the
  interrupts. The link ASSERT: the stack floor above. All three find the
  LLVM tools on PATH or in the Rust toolchain (`fw/llvm-tools.sh`).
  **The entry's own stack.** Why the entry needs its own stack: the core
  enters HardFault even when stacking the exception frame faults, with
  SP already lowered past the bottom, and a push at the HardFault's
  priority would lock the core up (ARM DDI 0403E.b, B1.5.6, B1.5.11 and
  B1.5.15, pp. B1-588, B1-603/604, B1-613). Hardware-dependent: that a
  write just below the SRAM (0x1FFF_F810..0x1FFF_FFFF, reserved in the
  memory map, RM0008 Rev 21 section 3.3, p. 50, and DS5319 Rev 20
  Figure 11, p. 34) is a bus error on this part, which ST does not state
  (hwtest 363, K-619, image
  `fw/test-configs/full/zero-toolhead-stack-overflow.kdl`, feature
  `stack-overflow-test`), and what a write to the system memory does
  (same hwtest, image
  `fw/test-configs/full/zero-toolhead-stack-overflow-large.kdl`, feature
  `stack-overflow-large-test`: with interrupts off, one 3 KiB frame
  entered just above the bottom of the SRAM and filled from its lowest
  word, in the system memory, upwards; the statics `LARGE_TEST_FRAME`
  and `LARGE_TEST_WRITTEN` say where the frame is and how far the fill
  got, so a fault in the system memory, in the option bytes or only in
  the reserved gap can be told apart; the function is exempt from the
  frame check by name, and exists only in that image). Nothing measures
  the stack's depth yet (K-97).
* **Stack at boot (K-615).** The toolhead image of
  `configs/machines/crankyfrank.kdl` with `log #true` overflowed its
  stack at boot (hard fault at pc 0, a boot loop on the watchdog) because
  the boot needed about 5.5 KiB against a 5.2 KiB stack. Since K-615 its
  boot chain is 2.7 KiB of a 5.5 KiB stack (1 348 bytes left with the
  deepest CAN handler and SysTick on top), the log-off image's 2.7 KiB of
  6.6 KiB ("Boot stack" above, the numbers and method;
  `fw/check-boot-stack.sh` checks each F103 image's boot against its own
  stack). Not run on hardware: hwtest 365.
* **Katapult's flash window.** Katapult's F103 `FLASH_SIZE` is 0x10000
  (64 KiB) on every F103 (not a menuconfig choice), and every image above
  is larger than the 56 KiB behind its 8 KiB. Its write path refuses only
  addresses below the application start, so the image is probably
  written past 0x0801_0000 (`docs/katapult-interface.md` "STM32F103");
  the flash window assumes it (user decision 2026-12-05). hwtest 335
  flashes such an image and verifies it; if Katapult refuses, it needs a
  build for the part.
* **Debug pins.** The image keeps SWD and releases JTAG (AFIO_MAPR.SWJ_CFG
  = 010, `chip::release_jtag_pins`, before the safe levels are written,
  and embassy's `Config::swj = SwdOnly` so its init keeps it): PA15, PB3
  and PB4 are ordinary GPIO; build.rs refuses anything on PA13/PA14
  (`kiseki_fw_support::tables::f1_swd_pin_users`), the pins a `spi-bus`
  or `i2c-bus` option names included (`f1_swd_bus_pins`; `cargo fw`
  runs the same check with the config's file and line).
* **SPI** (ksk-nadl). A hardware SPI bus is checked against the F1's own
  pin table (`kiseki_fw_support::tables::STM32F103_SPI`, RM0008 Rev 21
  Table 56 p. 181 and DS5792 Rev 13 Table 5): SPI1 on PA5/PA6/PA7 or, with
  the AFIO remap, PB3/PB4/PB5; SPI2 on PB13/PB14/PB15; SPI3 on PB3/PB4/PB5
  (no remap on an F103). A bus mixing the two SPI1 sets is refused.
  embassy-stm32 writes the remap when it takes the pins (its F1 pin traits
  carry it as a type parameter, `spi_open.rs`). The board file has SPI2
  (the LIS2DW's bus); a printer config that declares it
  (`spi-bus "accel" from="tool:SPI2-BUS"`) only opens it, unless its
  `accelerometer` node asks for the LIS2DW12 on it (ksk-iwoq,
  "Accelerometer"). SPI drivers (TMC5160, socket modules) on a hardware SPI
  bus are refused on the F1 (no F1 board has them; their SPI1 and
  SPI2/SPI3 run from different bus clocks); a bit-banged bus builds.

  ```sh
  cargo fw build --board sovol-zero-toolhead --config-node 'spi-bus "s" from="main:SPI2-BUS"'
  ```
* **Device tick.** The F103 has no 32-bit timer: TIM2 counts the low 16
  bits at 8 MHz, TIM3 the high 16 bits, clocked by TIM2's update through
  its internal trigger ITR1 (RM0008 Rev 21, section 15.3.15, p. 398; Table
  86, p. 409). `TickTimer::now_raw` reads low, high, low and keeps the high
  half only when the low half did not wrap between its reads and the first
  is at least 2 ticks past a wrap (the slave's few clocks of trigger delay;
  the margin is a design argument, checked on hardware). The step
  output's short waits inside a burst (DIR setup, high and low times)
  read TIM2 alone (`TickTimer::now_low`, one APB1 load), the tick's low
  16 bits, as differences modulo 2^16: never shorter than the wait, and
  exact while less than 8.19 ms pass (`docs/motion.md` "Several GPIO
  ports"). TIM4 is the embassy time driver.
* **Clocks.** A PLL a bootloader left running is stopped before the clock
  setup (SYSCLK to the HSI, PLL off, each wait bounded; a failure is
  `BootCheck` `RCC_RESET`), because embassy's F1 RCC would otherwise write
  its PLL settings while the PLL runs, where they are ignored. After a
  failed crystal check the fallback tree is HSI / 2 x 16 = 64 MHz (the
  F103's PLL cannot make 72 MHz from the HSI): the device tick stays
  8 MHz, the bxCAN uses its own 32 MHz timing, the motion tick keeps its
  rate (SysTick reload and the grid check's cycles per tick from
  `chip::sysclk_hz`); the device is locked out (`BootCheck`) there anyway.
* **CAN bit timing** (`kiseki_fw_support::can_timing::nominal_bxcan`): the
  bxCAN's fields are narrower than the FDCAN's (TSEG1 <= 16, TSEG2 <= 8,
  SJW <= 4), and the timing with the sample point closest to the target is
  taken: 1 Mbit/s from 36 MHz is prescaler 3, 1 + 8 + 3 quanta, 75 %, SJW
  3, 9803 ppm (the same point as the G0 and the host adapter's
  `sample-point 0.75`).
* **CAN receive.** A frame's DLC of 9..15 is taken as 8 bytes
  (`kiseki_fw_support::can_rx`; embassy's bxCAN frame would otherwise
  panic in `data()`). FIFO overruns are latched in the RX interrupts
  before embassy's drain clears the flag (`FovrLatch`) and counted as
  `rx lost`; the `can-overrun-test` feature forces some for the hardware
  test.
* **IWDG** from the LSI of 30..60 kHz (40 typical): /8, reload 2499, so
  500 ms typical, 333..667 ms over the LSI's range.
* **Thermistor ADC** by register writes (ADC1, 12 bit, 239.5 ADC clocks of
  sample time, calibrated at start; DS5792 Table 5 for the channels). The
  CAN nonce mixes ADC noise (temperature sensor and VREFINT) and the tick;
  the LSI jitter source of the G0 is not built for the F1 (only the
  high-density parts' TIM5 channel 4 can take the LSI; the xB has none).
* **Motion tick** 10 kHz (the G0's burst period; the burst cost model
  `step::F1_BURST_COST` takes the G0's terms with a one-port `slot` and
  a per-port slot estimate of its own, 12 and 2 device ticks from
  instruction counts, all unmeasured on the F103). Interrupt priorities:
  4 bits, the H723's
  register values.
* **USB link (ksk-pirk).** An F1 image runs USB (the USB FS device,
  CDC-ACM like the other STM32 images) or CAN, never both: the F103's USB
  device and bxCAN share one 512-byte packet SRAM (RM0008 Rev 21, section
  23.2, p. 622). Refused at every layer with that reason: the printer
  config (`kiseki_board::build_target::usb_can_refusal`, through
  `can_bridge_refusal`: a USB link with a `bridge`), build.rs
  (`link "usb"` with `can-bridge`), and a `compile_error!` in
  `main.rs`. The Sovol SV06 ACE toolhead (an STM32F103CB, below) is the
  one F103 board on USB; the USB path is also built on a fixture board,
  `fw/test-configs/boards/stm32f103-usb-check.board.kdl` (the toolhead's MCU
  facts, the chip's only USB pins PA12/PA11, no other pin; never flash
  it):

  ```sh
  cargo fw build --board fw/test-configs/boards/stm32f103-usb-check.board.kdl --config-node 'firmware { status-pin "PC13"; }'
  ```

  2026-12-09: 94 876 bytes with logging (18.4 % of the 504 KiB window),
  79 260 without (15.4 %); the CAN image of the toolhead is 90 388 with
  logging. Details:
  * *Clock.* 48 MHz from the 72 MHz PLL / 1.5 (RCC_CFGR.USBPRE, RM0008
    section 7.3.2, p. 101; embassy's F1 RCC sets it). On the 64 MHz
    crystal-free fallback tree no 48 MHz exists (and the HSI's 1 % is far
    outside USB's 0.25 % anyway), so the USB link is **not started** there
    (`chip::usb_clock_ok`, `kiseki_fw_support::clock::f1_usb_prescaler_1_5`;
    embassy's driver would panic without a USB clock). The device runs
    locked out (`BootCheck`, the crystal failure) with the link down: the
    status LED shows the lock-out, the watchdog stays fed, Katapult stays
    reachable by double reset. D+ is left floating (not held low), which is
    the choice (user, 2026-12-08): with the fixed pull-up the hub sees an
    attach, the host logs enumeration errors (e.g. "device descriptor read
    error"), and no device or tty appears. That is the diagnostic clue for
    an F1 USB device stuck on the fallback clock; with no pull-up powered,
    nothing is seen.
  * *D+ pull-up.* The F103 has none inside. A fixed 1.5 kOhm resistor is
    assumed: before the driver starts, D+ is driven low for 10 ms as a GPIO
    output, so the host sees a detach and enumerates afresh after every
    reset (`chip::usb_driver`). Only a fixed D+ pull-up is supported
    (user, 2026-12-08); a GPIO-switched one is not.
  * *Interrupt.* `USB_LP_CAN1_RX0` (all transfers and bus events, RM0008
    section 23.3.1, p. 624), at the HAL level like every NVIC line.
  * *Flashing.* Katapult over USB, the same plan as the G0's (`cargo
    fw flash ... --dry-run`: `method katapult (bootloader katapult,
    USB link)`); Katapult's F103 build names itself `stm32f103xe`, which
    the client accepts for an STM32F103CB. The request slot stays at
    0x2000_4FF8.
  * Hardware tests: hwtest 343 (USB link on an F103 board) and 344 (the
    exclusion on hardware); the SV06 ACE toolhead's own are below.
* Hardware tests: the Sovol Zero toolhead hwtest epic (part number and
  sizing first, then boot and clocks, CAN at 1 Mbit/s with Katapult
  flashing, ADC/thermistor, IWDG and reset cause, safe pins).

## Sovol SV06 ACE toolhead (STM32F103CB) -- runs its printer config, idle; motion and heaters not run

Board file `configs/boards/sovol-sv06-ace-toolhead.board.kdl`; the same
chip module and the same part as the Sovol Zero toolhead (`src/chip/f1.rs`,
above). References: RM0008 Rev 21 and DS5319 Rev 20 (F103x8/xB), in
`~/proj/kiseki-docs/`.

```sh
cargo fw build --config configs/printers/sovol-sv06-ace.kdl --device toolhead
cargo fw build --board sovol-sv06-ace-toolhead
```

* **The part.** An STM32F103CB (LQFP48, medium density, feature
  `stm32f103cb`), by the owner's reading of the chip marking
  ("STM32F103CBT6", read under poor light; a C8T6 would be a 64 KiB part
  that usually carries 128 KiB). The name "stm32f103xe" is only that of
  the owner's Katapult build, which names every F103 so. 128 KiB of
  flash and 20 KiB of SRAM; every pin the board file uses is on the
  LQFP48 (DS5319 Rev 20, Table 5). It is an F103 like the Sovol Zero
  toolhead's: the stack below the statics and its frame check ("RAM and
  the Katapult request slot" above) apply. At 128 KiB the image builds at
  opt-level s (`release-small`), logging off by default. Not read on the
  board yet: F_SIZE, DEV_ID (hwtest 442).
* **Size.** The printer config's toolhead image (USB, the extruder's
  driver bus, heater, thermistor, three fan outputs, the probe input,
  the load cell, the accelerometer, logging off): 104 716 bytes of flash
  (85.2 % of the 120 KiB behind the bootloader; this board's budget is
  90 %) and 12 876 bytes of statics, of the 20 KiB of SRAM.
* **USB link.** The F103 USB device on PA12/PA11 ("USB link (ksk-pirk)"
  above): 48 MHz from the 72 MHz PLL / 1.5, the 10 ms SE0 at start for a
  fixed D+ pull-up, so a reset, a watchdog reset or a power cycle each
  look like a fresh attach to the host. Whether the board's pull-up is
  fixed is not known (no schematic read); a GPIO-switched one is not
  supported and would leave the device unseen. A lost host link is the
  host-loss timeout's, as on every USB device (`docs/protocol.md`).
* **Bootloader.** Katapult at 8 KiB, over USB: the
  board file says `bootloader "katapult" offset=0x2000`, the image is
  linked at 0x0800_2000 and flashed through Katapult with `cargo fw flash`
  (the device's USB serial id, `configs/machines/clawcar.kdl`), and the
  `kiseki/bootloader/enter` request reboots into it. The toolhead has no
  SWD access in practice, so there is no probe flashing and no RTT log on
  it. The owner's Katapult build configuration (stm32f103xe name, 8 MHz
  PLL reference (not yet checked against the crystal's marking), 72 MHz,
  USB on PA11/PA12, double-reset entry,
  application start 0x0800_2000) sets 20 KiB of RAM, so the request slot
  is 0x2000_4FF8. Its flash size is 64 KiB ("Katapult's flash window"
  above), which leaves 56 KiB behind the bootloader: this image is over
  that, so the owner rebuilds Katapult with a `FLASH_SIZE` of 128 KiB
  (0x20000), the part's whole flash, before flashing it. The 128 KiB
  build is not verified on hardware. Katapult drives PB0 and PA7 (the
  FAN3 and FAN2 outputs) low at start.
* **Fans.** Three fan connectors, FAN1 (PA6), FAN2 (PA7), FAN3 (PB0),
  each with a tachometer pin (PA1, PA2, PA3; not read: no board-file node
  for one). All three are held low from boot whether the printer config
  uses them or not; the stock setup uses FAN3 for the part fan and FAN2
  for the hotend fan, and its firmware drives the unused FAN1 low at
  boot too.
* **The extruder's driver bus.** The soldered TMC2209 (address 3) sits on
  PB10, USART3_TX without a remap: a single-wire UART bus
  (`uart-bus ... mode "single-wire"`, `src/driver_bus.rs`,
  `F1HalfDuplex`), not a socket line (the F1 line needs PA12 as
  TIM1_ETR). The USART sends in its normal mode, where its transmitter
  holds the pin high between bytes; in half-duplex mode the F103 releases
  the pin outside frames, so the line would fall onto the board before
  the first start bit. Its receiver is off while it sends (in normal mode
  it would listen on PB11, the extruder's enable), and half duplex is
  switched on only to hear a read's reply, so the bus has no echo: writes
  are confirmed by the host's IFCNT read-back. The line reads low when
  nothing drives it (a pull-down is assumed, UNVERIFIED), so the board
  file says `idle "driven"`: the pin is a push-pull output, high, between
  datagrams, alternate-function push-pull while one goes out, and a
  floating input only for a read's reply, with the receiver started on
  the fallen line, so the first start bit it takes follows the module's
  own high; after the read the line is driven again (`docs/tmc2209.md`
  "Single wire on the STM32F103", "Driven bus"). Without `idle` the pin
  is an input with pull-up between datagrams. The bytes go out by
  registers from thread mode, which polls TXE and TC with interrupts
  enabled and does not yield before the switch at TC, so only interrupts
  delay it (a motion tick, at most 87.5 us; the driver's reply comes
  69 us after our stop bit at the reset SENDDELAY, 208 us at the 2 the
  host writes first). The single wire on the F103 is built on the
  default TX pins of USART1 (PA9), USART2 (PA2) and USART3 (PB10) only
  (`kiseki_fw_support::tables::stm32f103_usart_tx`); a two-pin bus, a
  remapped pin or UART4/5 is refused.
* **Driver bus probe (`--features driver-bus-probe`, bench only).** An
  image for finding out what the bus pin and the USART do, without a log
  or a debug probe: reads of register numbers the TMC2209 does not have
  are answered by the firmware (`kiseki_fw_support::driver_bus_probe`),
  through the ordinary driver read, with no wire change:

  ```sh
  cargo fw build --config configs/machines/clawcar.kdl --device toolhead --features driver-bus-probe
  ks-device driver read 0 ifcnt    # a real transaction first
  ks-device driver read 0 0x78     # its summary
  ks-device driver read 0 0x79     # its received bytes 0..3 (0x7A: 4..7, 0x7B: 8..11)
  ks-device driver read 0 0x7C     # the line probe
  ```

  | register | answer |
  |---|---|
  | `0x78` | the last transaction: bits 0..7 bytes received, 8..15 datagram length, 16 pin level before the pin went to the USART, 17 after it (before the first byte), 18 at TC, 19 when the receiver started, 20 the receiver started too late, 21 a receiver was started (a read), 24..31 when, in us after the earliest end of the request's stop bit |
  | `0x79`..`0x7B` | the first 12 bytes received (the reply; there is no echo), four per register, the first in bits 0..7 |
  | `0x7C` | the pin's level 20 us into each state, bit `i` for state `i`: 0 floating input, 1 input pull-up, 2 input pull-down, 3 push-pull output high, 4 alternate function with the USART in normal mode, 5 alternate function in half duplex; bits 8..15 the number of states (6) |

  The line probe drops the line low in some states (the module sees
  noise; the next transaction's recovery wait covers it) and ends with
  the pin in its idle state. Expected on a line whose pull-down beats
  the MCU pull-up: `0x0618`, high only where the MCU drives it (a 0 in
  bit 4 would mean the normal mode does not drive the pin either). The
  feature is in no normal image; a printer config refuses its image as
  any feature image (`--allow-firmware-mismatch`).
* **Accelerometer.** The LIS2DW on its bit-banged SPI bus
  ("Accelerometer" above, "Bit-banged bus").
* **Not built.** Hardware PWM is not built for the F1. The probe trigger
  PB6 is an ordinary input.
* Hardware tests: under "Hardware tests" in the SV06 ACE bring-up plan.

## Sovol SV08 boards (STM32F103CB toolhead, STM32F103VE main board) -- not run on hardware

Board files `configs/boards/sovol-sv08-toolhead.board.kdl` and
`configs/boards/sovol-sv08-main.board.kdl`; the chip module is
`src/chip/f1.rs` (above). No printer config uses them yet.

```sh
cargo fw build --board sovol-sv08-toolhead
cargo fw build --test-config fw/test-configs/sv08-main.kdl   # all six motors (below)
```

* **Toolhead.** An STM32F103CB (LQFP48, by its schematic sheet) behind
  Katapult, USB on PA12/PA11, the extruder's TMC2209 on the USART3 single
  wire (PB10), the heater, the thermistor, four fan outputs and the SPI2
  bus. Its most complete image is `fw/test-configs/sv08-toolhead.kdl`.
  The owner's stock configuration for the board has not been read, so
  the crystal, the Katapult offset, the output polarities, the driver's
  address and sense resistor and the thermistor's pull-up are
  placeholders in the board file, not evidence.
* **The STM32F103VE.** The main board's part: the high-density die of
  the STM32F103RE (512 KiB flash, 64 KiB SRAM) in LQFP100, built with its
  own chip feature `stm32f103ve` (embassy's pin set for the package, which
  has ports D and E in full; the RE's LQFP64 has PD0..PD2 only). The
  rest is the RE's: 60 NVIC lines, the same timers, Katapult's 20 KiB of
  RAM with the split layout ("RAM and the Katapult request slot" above).
  The firmware maps ports A to E (`chip::gpio_block`) and clocks D and E
  at boot.
* **Driver lines.** The six TMC2209s, each on a line of its own (PE1,
  PB7, PD2, PD6, PE6, PD10, none a USART pin), are the high-density
  F103's lines: TIM6/TIM7 and DMA2 channels 3/4 (`socket_bus_f1hd.rs`,
  `docs/tmc2209.md` "The STM32F103 high-density lines"); the line check
  of `cargo fw plan` accepts them.
* **Four STEP ports.** The board's STEP pins are on four GPIO ports
  (X PE2, Y PB8, Z1/Z2/Z4 PD3/PD7/PD11, Z3 PC0); the F103's burst output
  writes them in the several-port slot loop, every port on every edge by
  constant index, the waits on TIM2 alone (`step::F1_BURST_COST` at
  four ports, a slot of about 16 device ticks by count, 20 in the model;
  `docs/motion.md` "Several GPIO ports"). Its limit with all six motors
  is **2 steps per 10 kHz tick** (20 000 steps/s per motor, 250 mm/s at
  80 steps/mm; ESTIMATE, the reversal catch-up tick deciding at 1 196 of
  its 1 200 budget, 4 device ticks of headroom on terms borrowed from the
  G0 without margin; hardware test 489 checks it); with fewer driven
  motors (`firmware { unused-motors ...; }`) it rises: port D's three motors alone (X, Y and Z3 unused, the
  single-port loop; `fw/test-configs/full/sv08-main-port-d.kdl`) 16. Its
  most complete image is `fw/test-configs/sv08-main.kdl` (all six
  motors and six lines; `check-tick-code.sh` bounds its `emit_pending`).
* **Precise-ring** (`step-output "precise-ring"`, EXPERIMENTAL; "On the
  STM32F103"): **2 steps per 5 kHz tick** with all six motors (10 000
  steps/s per motor; burst: 20 000 at its 10 kHz), 6 with the Z group
  joined (burst: 8), ESTIMATES until hwtest 490. Images
  `fw/test-configs/sv08-main-precise-ring.kdl` and
  `sv08-main-precise-ring-groups.kdl`; the toolhead's ring image also
  fits (one motor, 16 steps per tick), the printer keeps burst there.
* **Frames.** That image passes the stack frame check
  (`check-stack-frames.sh`, budget 1 536 bytes): the largest frame is the
  boot step of the board halves (1 408 bytes, "Boot stack"). The driver
  lines reach the tasks through a static ("The tasks' future").
* **The VE build check.** `fw/test-configs/f1-ve-usb-katapult.kdl` on
  the fixture board `fw/test-configs/boards/stm32f103ve-usb-check.board.kdl`
  (no real board) compiles the `stm32f103ve` feature with one motor, a
  heater, a fan and an input on ports D and E, at the default
  optimisation level 2 (largest frame 896 bytes, `motion::install`).

## RP2040 (`kiseki-fw-rp`, BTT SKR Pico, BTT Eddy USB) -- the SKR Pico image not run on hardware

Design, board facts and latency: `docs/rp2040.md`. Build (board mode
declares the board probe's bus, `i2c-bus "LDC-I2C-BUS"`):

```sh
cargo fw build --board btt-eddy-usb --out /tmp/images   # the ELF and the UF2
cargo fw build --test-config fw/test-configs/eddy-usb.kdl              # the checked image, with clippy
```

Without `i2c-bus` the image has no I2C bus and **no probe** (its
probe endpoints answer `UnknownKey`): do not flash such an image onto an
Eddy USB. `cargo fw build --board btt-eddy-usb` (from the repository root)
sets the option itself.

Toolchain: stable Rust with the `thumbv6m-none-eabi` target (the same as
the G0). Flash budget 512 KiB (user decision 2026-12-01; the link fails
above it); the Eddy USB image is about 105 KiB.

The whole image runs from SRAM: the boot code copies code and read-only
data there before anything else runs, and the stack sits at the bottom of
the SRAM below them (`docs/rp2040.md` "Image in SRAM"). RAM budget: the
link fails when the stack would be smaller than 16 KiB, i.e. above
240 KiB of static RAM (code, read-only data, the vector table copy and the
statics). Eddy USB, `--board btt-eddy-usb` and `--test-config
fw/test-configs/eddy-usb.kdl` alike (two cores, log on): 109 508 bytes of
code and read-only data, 252 of `.data`, 18 704 of `.bss` with core 1's
stack and its pad, 133 376 bytes of core 0's stack; the flash image ends
at 0x1001_b000. The boot copy takes about a second
on the ring oscillator, before USB enumerates. `fw/check-rp-ram.sh` (run by
the firmware check) fails an image that leaves anything but the boot path
in flash (self-test `fw/check-rp-ram-test.sh`, run with the fixed steps; a
parser that finds no branch or literal word fails). Pins: the board's safe levels are driven from the first
microseconds of the boot and forced on every fault path
(`docs/rp2040.md` "Safe states"; the Eddy USB has none). `device-id`,
`watchdog "on|off"` (default on) work as on the STM32 images; a board
file with `placeholder` is refused unless `--set allow-placeholder=1`
(test image, never flash it).

Two cores (`docs/rp2040.md` "Two cores"): core 1 runs the motion tick
(its own SysTick, nothing else), core 0 the executor and every HAL
interrupt. Core 1 has an 8 KiB stack (a static, painted, an MPU guard on
its lowest 32 bytes, a 1 KiB unused pad below it) and takes no critical
section and logs nothing. `fw/check-rp-ram.sh` walks the code reachable
from SysTick and `core1_main` in every executable section and fails on
a `cpsid`, the spinlock 31 address, the critical-section acquire, the
logger or an indirect transfer there (the compiler's jump tables
excepted). It also bounds core 1's worst-case stack use from the image
and fails above half the stack (the SKR Pico image: 1 056 bytes).

**SKR Pico V1.0** (`docs/rp2040.md` "A main board"): the image drives
the four motors (burst output, cycle-counted pulse waits from SRAM), the
TMC2209s on UART1, the heaters (software PWM through SIO), the fans
(hardware PWM on PWM slices 0, 1, 2, or software PWM with
`hardware-pwm #false`), the thermistors, the inputs and the RGB LED
chain (PIO1 state machine 0 fed by DMA channel 0; `docs/rp2040.md` "RGB
LED chain"). Board mode and a config without a `neopixel` node derive
`neopixel "off"` and build without the LED code. What is not built on
the RP2040 is listed in `docs/rp2040.md` "What the image drives". The
`motors-only` bench image
(`--set motors-only=1`) drives only the motors and drivers, holds the
heater, fan and LED gates at their safe levels, reads no input, reports
`<version>-motors` in identify and has its own build hash term. On it,
`--features bench-stream` builds the bench measurement image (driver
enables held inactive, no driver register traffic, the motion tick's
statistics on `kiseki/system/timing` for `ks-device tick-bench`, and
`steps-per-tick-limit`; `docs/rp2040.md` "Tick statistics and the bench
image"):

```sh
cargo fw build --test-config fw/test-configs/skr-pico.kdl               # the most complete image (the LED chain, log on), with clippy
cargo fw build --config configs/machines/skr-pico-bench.kdl --device main  # the bench board's image (hardware tests)
cargo fw build --board btt-skr-pico-v1.0 --set motors-only=1            # the motors-only bench image
cargo fw build --test-config fw/test-configs/full/skr-pico-log-off.kdl  # the most complete image with logging off
cargo fw build --test-config fw/test-configs/full/skr-pico-mirror.kdl   # motors-only, analyser mirrors on GPIO29 (marker), GPIO0 (X STEP), GPIO1 (X DIR)
cargo fw build --test-config fw/test-configs/full/skr-pico-software-pwm.kdl  # fans on software PWM, no watchdog, marker on GPIO29
cargo fw build --test-config fw/test-configs/skr-pico-bench.kdl         # bench-stream on motors-only, steps-per-tick-limit 25 (the tick-bench sweep image), with clippy
cargo fw build --test-config fw/test-configs/skr-pico-precise-pio.kdl   # step-output "precise-pio", the most complete image of it (the LED chain, log on), with clippy
cargo fw build --test-config fw/test-configs/skr-pico-precise-pio-bench.kdl  # its bench image (the halt's self-test, `ks-device halt-test`), with clippy
cargo fw build --test-config fw/test-configs/full/skr-pico-precise-pio-bench-mirror.kdl  # its bench image with the PIO1 analyser mirrors
cargo fw build --test-config fw/test-configs/full/skr-pico-precise-pio-mirror.kdl  # precise-pio motors-only, PIO1 mirrors of X STEP (GPIO0) and X DIR (GPIO1), marker GPIO29
cargo fw build --test-config fw/test-configs/full/skr-pico-precise-pio-log-off.kdl  # precise-pio with logging off
cargo fw build --test-config fw/test-configs/full/skr-pico-precise-pio-software-pwm.kdl  # precise-pio, fans on software PWM
cargo fw build --test-config fw/test-configs/sht36-v3.kdl               # Mellow Fly SHT36 V3, the most complete image (driver on a PIO line, LDC1612, log on), with clippy
cargo fw build --test-config fw/test-configs/sht36-v3-can.kdl           # on its CAN link with precise-pio: the CAN controller on PIO1, the driver line beside the step output on PIO0, with clippy
cargo fw build --test-config fw/test-configs/full/sht36-v3-can-burst.kdl  # on its CAN link at 500 kbit/s with burst
cargo fw build --test-config fw/test-configs/full/sht36-v3-precise-pio.kdl  # its precise-pio image: one motor, LED chain and driver line on PIO1
cargo fw build --test-config fw/test-configs/full/sht36-v3-unused-e.kdl  # its extruder left unused
```

`step-output "precise-pio"` (`docs/rp2040.md` "Precise step output")
replaces the burst output with one PIO0 state machine per board stepper
(a board with more than four steppers, used or not, or with an
active-low STEP pin, and a device without motors, are refused by the
config check and again by the build). It enters the build hash as any option. Every RP2040
image is checked by `fw/check-rp-ram.sh` (core 1's code and stack, and
in a precise-pio image the exact halt's settles and hold).

Sizes (`skr-pico.kdl`, log on, the LED chain): 129 016 bytes of code and
read-only data in SRAM, 252 of `.data`, 32 836 of `.bss` with core 1's
8 KiB stack and 1 KiB pad (162 308 bytes of static RAM with the vector
table copy, 66 % of the 240 KiB core 0's stack floor leaves), 99 584
bytes of core 0's stack (16 384 the floor); the flash image ends at 0x1001_fd00
(130 304 bytes, 25 % of the 512 KiB budget). The proposal's estimate was
180 to 205 KB with a 16 KiB stack. Core 1 cost 1.3 KB of code and 9.3 KB
of statics. Logging off: 118 000 bytes of code, 111 872 of stack. The
budgets were not changed. `fw/check-rp-ram.sh` also checks
the step pulse wait's instructions (`docs/rp2040.md` "Step pulse
timing"). Step limit 25 per motor per tick (the cap of every build; the fitted
cost model alone allows 46 to 64; `docs/rp2040.md` "Burst cost model").

Probe bus: the clock and the internal pull-ups are set at run time from
the printer config's bus, as on the STM32 images (the Eddy USB's board
file: 400 kHz, pull-ups off, hardware test #217); before any
configuration 400 kHz with the pull-ups off.

Flash by UF2 (the ROM bootloader; nothing else to install): hold BOOTSEL
while plugging in USB (or while pressing reset), the board appears as a
USB drive `RPI-RP2`; convert with the in-repo `ks-uf2` (no network,
no other tool; it checks the file it wrote: magics, RP2040 family id
0xe48bff56, block numbering, first block at 0x1000_0000) and copy:

```sh
cargo fw build --board btt-eddy-usb --out /tmp/images   # writes the UF2 with ks-uf2
cp /tmp/images/*.uf2 /media/$USER/RPI-RP2/
# or by hand (ks-uf2 IN.elf OUT.uf2): cargo run -q -p kiseki-uf2 -- fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp kiseki-eddy.uf2
```

(`elf2uf2-rs` 2.1.1 refuses rustc's ELF: "Unrecognized ABI", OS/ABI byte
GNU.) Once a Kiseki image runs, `ks-device --serial /dev/serial/by-id/usb-Kiseki_*
bootloader` reboots it into the same ROM drive (BOOTSEL by software; the
ROM's `reset_to_usb_boot`), so the button is needed only the first time.

The device then enumerates as the same CDC-ACM `Kiseki device` as the
STM32 images, serial number = device id from the flash chip's 64-bit
unique id. defmt logs go over RTT (SWD debug probe only). Hardware tests
#210 to #219.

## Flash and run with a debug probe (probe-rs)

To build a printer config's image and flash it with the board-state checks
and the build-hash check afterwards, use the tool instead:
`cargo fw flash --config <printer.kdl> --device NAME --flash-method probe-rs`
(`docs/user/05-flashing.md`, "Debug probe"; flash slice 1, run on
the simulator only, hardware test 229). To run an image under the probe and
stream its defmt log, `debug-run` does the same checks and the same write
(`probe-rs download --verify`, a Ctrl-C held until it ends), then `probe-rs
run --preverify` (reads the image back, no second write; Ctrl-C passed on as
SIGINT ends it normally) (hardware test 352). A board-mode or test-config
image has no device id: name the board's serial device with `--port TTY`
(its state is read as for a config's device), or, for a board that does not
answer (or on a CAN link, which `debug-run` does not search), `--dead-board`:
state and identity unknown, asked on a terminal (or `--accept-unknown-state
--probe VID:PID:SERIAL --yes`).

Wire the probe to the SKR's SWD header (SWDIO PA13, SWCLK PA14, GND, and RST if
available). Power the board (USB or 12/24 V). Then:

```sh
cargo fw debug-run --board btt-skr-mini-e3-v3.0 --port /dev/ttyACM0           # or --dead-board
# runs, after the pre-flight checks:
probe-rs download --chip STM32G0B1RE --probe <probe> --non-interactive --verify fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32
probe-rs run --chip STM32G0B1RE --probe <probe> --non-interactive --no-catch-reset --preverify fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32
```

`--no-catch-reset` is passed because Katapult hands over with a second
reset; the first defmt lines may be lost.

This writes only the sectors from `0x0800_2000` up, so the bootloader at
`0x0800_0000` (Katapult, the board file's assumption since 2026-11-27, or
the stock SD-card bootloader) stays in place. After reset the bootloader
runs first, then jumps to `0x0800_2000`; the firmware sets
VTOR and the stack pointer itself (`cortex-m-rt` `set-vtor`, `set-sp`), so it
does not rely on the bootloader for that.

What you should see:

* The red **Status** LED (D16, PD8) shows two short flashes, then 1 s
  dark (a slow blink, 1 s on / 1 s off, once a host is connected).
* defmt output in the terminal, like (serial and timestamps differ):

  ```
  0.000000 INFO  kiseki-fw-stm32 0.1.0 on btt-skr-mini-e3-v3.0 (STM32G0B1RE), board hash b969263cc63160f6, serial 2E0019000F50533135363620
  0.000000 INFO  app at 0x08002000 (bootloader katapult), link usb, clock HSE -> 64 MHz, status LED PD8
  0.000000 INFO  device tick 8000000 Hz on TIM2 (timer clock 64000000 Hz)
  0.3xxxxx INFO  USB configured
  ```

  `USB configured` appears once the board is plugged into a host (with a
  data cable). The logged hash is the device build hash (board hash plus
  link name); it must match the `device build hash` line for link `usb` of
  `cargo run -p kiseki-device -- board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl`
  run from the repository root.
* A panic prints its message over defmt and probe-rs exits with an error.

Use `probe-rs attach --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32`
to reconnect to running firmware without reflashing.

## Flash without a probe (stock SD-card bootloader)

Only for a board that still has the vendor's SD-card bootloader instead of
Katapult (the board file assumes Katapult since 2026-11-27):

```sh
cargo fw build --board btt-skr-mini-e3-v3.0 --config-node 'bootloader "sd-card" offset=0x2000'
arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32 firmware.bin
# or: llvm-objcopy -O binary ... / rust-objcopy -O binary ... (cargo-binutils)
```

The `.bin` starts at `0x0800_2000` (the link address), which is where the
bootloader writes it. Copy `firmware.bin` to the root of a FAT32 micro-SD
card, put the card in the board with the power off, and power on. The
bootloader flashes the file and renames it to `FIRMWARE.CUR`
(UNVERIFIED: the rename is the vendor's documented behaviour, not tested here).
Then the status LED shows two flashes. Without a probe there is no log output;
use the USB check below.

To go back to stock firmware, flash the vendor's `firmware.bin` the same way.

## Octopus V1.1 H723

**Nothing here has run on hardware** (hwtest 106-115;
do hwtest 74 first). Read the chip marking:
this is for an STM32H723ZET6 only.

What the image does: USB link (CDC-ACM, same framing and 1200-baud
Katapult rule as the G0), clock sync on the 8 MHz device tick, thermal
(heaters BED, HE0..HE2, PWM outputs FAN0..FAN3, thermistors TB, T0..T2 on ADC3),
inputs (DIAG0..7, PWR-DET, SENSOR, free header pins), status LED (PA13,
which is SWDIO: `status-pin "<free pin>"` keeps SWD/RTT), IWDG
(on by default, as everywhere; the reset into Katapult stopping it is not measured on the H723, hardware test 110). Motors: all 8 sockets (MOTOR0..MOTOR7) are steppers, STEP pins on ports
C, E, F, G: 16 steps per motor per tick = 320 000 steps/s (estimate,
`docs/motion.md`). Socket modules: a socket whose stepper names
`driver "tmc2209" sense-ohm=...` is in the image's driver table
(`socket-modules`, which `cargo fw` derives from the config), gated
from boot, and configured at bring-up over the socket's own
line (DRIVERn_CS: PC4, PD11, PC6, PC7, PF2, PE4, PE1, PD3) at 115200
baud, moved by timer-paced DMA (TIM6, TIM7, DMA2 streams 0 and 1; no
interrupt; `src/socket_bus.rs`, design in `docs/tmc2209.md` "Socket
lines"), reads also during motion; other sockets (no module, `plain`)
keep their VREF current, ungated. Lines and the comm pins of sockets
without a module idle as inputs with pull-up; an image without socket
modules has no line hardware (TIM6, TIM7, DMA2 free).
**Jumpers for UART mode** (per socket, the board's 2x4 mode block, J1A..J1D
for MOTOR0, per the vendor user guide section 3 and schematic sheet 1 as
read for the board file): fit the UART jumper that joins DRIVERn_CS to
the module's CS/MS2 position (MOTOR0: J1C, pin 7 = DRIVER0_CS to module
pin 4, where TMC2209 modules have PDN_UART); no microstep (MS) jumpers
(address 0; else set `address=` on the module); no SPI jumpers. The
DIAG jumpers (J16..J23) only matter for sensorless homing (not
supported yet). UNVERIFIED on hardware: tests 122-126. **MOTOR7's
DIR is PA14 = SWCLK**: with MOTOR7 in the image SWD is gone after init
(build warning); `unused-motors "MOTOR7" status-pin "<free pin>"`
keeps SWD/RTT for a debug session. What it does not do yet: HE3, FAN4, FAN5, T3 held
off (wire limit 4 each, ksk-fqp8); no CAN (ksk-no9u); no eddy probe bus
(ksk-19g5).

Clocks and power (`src/chip/h7.rs`): internal **LDO** supply (the H723 has no
SMPS: ST's CMSIS header defines no SMPS bits for it), 400 MHz SYSCLK from the 12 MHz crystal
(PLL1 M 3, N 200, P 2; voltage scale 1), AHB 200 MHz, APB 100 MHz,
TIM2 at 200 MHz / 25 = 8 MHz device tick, 20 kHz motion tick as on the
G0; USB 48 MHz from HSI48 + CRS; I-cache on, D-cache off. The crystal is
checked against the internal 64 MHz RC at boot, **before** the PLL is set
up from it, so a board file with a wrong `hse-hz` (crystal faster or
slower than declared) runs locked out on the HSI (`BootCheck`, below;
LED five flashes, outputs safe); a second check after init remains. Before that check the
clock tree is brought back to its reset state from whatever a bootloader
(Katapult) left (`kiseki_fw_support::rcc_reset`: flash latency up, SYSCLK
to the HSI, prescalers / 1, PLLs off, HSE off and on again without bypass;
every wait bounded, a step that does not complete is a failure), so the
check always runs; there is no skip path.
The image also checks VDD33USB (USB33RDY within 100 ms) instead of
hanging in the USB driver.

**Boot checks never stop the boot** (ksk-naox; user requirement: the link
must always come up for recovery). Every failure is logged (`boot check
failed: ...`) and the first one latches `BootCheck` (`System`,
`Shutdown`, the `Device::lock_out` of `InterruptPriority`: motion,
enables, heating and configuration refused until reset; detail = cause
in the top byte, `kiseki_proto::boot_check`). Per check:

| check | clocks afterwards | link |
|---|---|---|
| G0 crystal start (HSERDY within 10 ms, through the PAC before init: embassy's own wait has no bound) | fallback tree: the same 64 MHz PLL from HSI16 (/ 4), TIM2 64 MHz, USB from HSI48 + CRS; CAN: FDCAN from PLLQ 16 MHz with the build's prescaler doubled (same bit timing) | up; CAN at HSI16 accuracy (below) |
| H723 crystal before the PLL (or the clock reset before it) | fallback tree: the same 400 MHz PLL1 from the HSI (M 16, N 200), TIM2 200 MHz, USB from HSI48 + CRS (needs no crystal) | up |
| TIM2 clock not `TIM2_CLOCK_HZ` (any chip) | as configured (tick rate wrong, clock sync off) | up (USB on HSI48, CAN on the crystal: neither uses TIM2) |
| H723 crystal re-check after init | as configured | up (USB on HSI48) |
| H723 VDD33USB absent | as configured | **none possible**: the USB driver is not started (the transceiver has no supply); the board runs locked out, LED only |

In each of these cases the supervisor keeps feeding the IWDG (motion
tick and executor run), so there is no reset loop. Recover with
`ks-device bootloader` (or by double-tapping reset when VDD33USB is
absent).

**CAN on the fallback clock (EBB36).** The bit rate is then as accurate
as HSI16. The EBB36 timing at 1 Mbit/s (75 % sample point, SJW 2)
tolerates 9803 ppm (about 1 %, `CAN_TOLERANCE_PPM` in the boot log; the
CAN rule assumes both nodes off by that much, and the host adapter's
clock is accurate). HSI16's accuracy is ASSUMED, not read: about 1 % near
room temperature and more over the full temperature range (the G0B1
datasheet is not in `~/proj/kiseki-docs`; VERIFY). So the link may or may
not work at 1 Mbit/s (lower rates do not change the ratio); the board is
locked out either way, and a USB-linked G0 is unaffected (HSI48 + CRS).
Hardware test 157.

**Cases that still keep the link down** (chip faults, not configuration;
bean ksk-tx09): embassy's init waits without a bound for HSIRDY, PLLRDY
and HSI48RDY (G0), and HSIRDY, the SYSCLK switch, PLLRDY (on and off,
which an incomplete H723 clock reset leaves running) and the regulator's
VOS ready (H723). If one never comes, the boot hangs there: with
the IWDG (the default) it resets every 500 ms (a reset loop, outputs
safe), without it a silent hang with the LED dark. Recover by
double-tapping reset into Katapult. Likewise, if `cortex_m::Peripherals`
were unavailable (only if something took them first; nothing does), the
motion tick would not start and the supervisor would not feed the IWDG:
a reset loop. Build features `boot-crystal-test`, `boot-tick-clock-test`, `boot-after-test`
and `boot-usb-supply-test` fake one failed check each (hardware test
156). Leave Katapult's "GPIO pins to set at startup" option empty for
this board.
Memory: application at `0x0802_0000` (Katapult's 128 KiB), RAM = the
128 KiB AXI SRAM at `0x2400_0000` with Katapult's request slot in its
last 8 bytes (`0x2401_FFF8`), the stack in the DTCM ("H7 memory" below). The request is written there as one 64-bit
store (`STRD`, then `DSB`, then a dummy write to another word of the same
SRAM, which must stay): the AXI SRAM's ECC word is 64 bits and a narrower
write is held until the next write and lost across a reset (ST AN5342
Rev 9 §2 p. 4, the general rule and the dummy-write remedy; RM0468 Rev 3
p. 140, this part), which is why two 32-bit stores left the Manta in Kiseki (ksk-rjfh, `docs/katapult-interface.md`
"STM32H723"; on the board: hwtest 273).

```sh
cargo fw build --board btt-octopus-v1.1-h723
arm-none-eabi-objcopy -O binary fw/target/thumbv7em-none-eabihf/release/kiseki-fw-stm32 kiseki-h723.bin
```

**First time (no Katapult yet): ROM DFU.** Build Katapult for the
STM32H723 with the 128 KiB application offset and "USB (on PA11/PA12)"
(its menuconfig; docs/katapult-interface.md). Unpowered board: fit the
BOOT0 jumper (J75, "B2S"), connect USB-C, power up; `dfu-util -l` shows
the ST ROM bootloader (`0483:df11`). Then
`dfu-util -a 0 -s 0x08000000:leave -D katapult.bin`, remove the jumper,
power-cycle. Katapult enumerates (`1d50:6177` by default). The vendor
SD-card bootloader at `0x0800_0000` is overwritten by this; to keep it
instead, build Kiseki with `bootloader "sd-card@0x20000"` and flash
`firmware.bin` from the SD card.

**With Katapult:** `python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f fw/kiseki-h723.bin`;
afterwards `ks-device --serial <kiseki dev> bootloader` returns to
Katapult for the next flash (as below for the G0). Build Katapult with
`CONFIG_FLASH_SIZE=0x80000` (the whole 512 KiB): Kiseki's FLASH region,
size budget and `flash` end are the chip's flash after the offset
(`0x0802_0000..0x0808_0000`, 384 KiB; user decision 2026-12-05). Katapult's
own `FLASH_SIZE` default for the H723 is 256 KiB, and with it an image over
128 KiB (the H723 image is about 137 KiB) is rejected part-way through the
write and the board stays in Katapult (docs/katapult-interface.md).

**Debug probe:** `cargo fw debug-run --board btt-octopus-v1.1-h723 --config-node 'firmware { status-pin "<free pin>"; }' --port <tty>`
(or `--dead-board` for a board that does not answer)
(probe-rs, chip `STM32H723ZETx`; writes from `0x0802_0000` only).

## Manta M8P V2.0 (the Trident's main board)

Board file `configs/boards/btt-manta-m8p-v2.0.board.kdl`: the same chip
(STM32H723ZE, the H7 chip code above) with a 25 MHz crystal, Katapult at
the 128 KiB offset, USB through the board's hub to its compute module.
Its five thermistors are ADC1/ADC2 inputs (PB1 INP5, PB0 INP9, PC5 INP8,
PC4 INP4, PA7 INP7; DS13313 Rev 5 Table 7, p. 61), so `build.rs` picks
ADC1 for this board (`cfg(h7_adc = "adc1")`,
`kiseki_fw_support::chip::h7_thermistor_adc`; the Octopus's port F pins
pick ADC3; a board with thermistors on both is refused). ADC1 runs at
16 bit, reported as 12 on the wire (`chip/h7/adc1.rs`: clock, calibration,
BOOST, sample time, the enable that keeps the linearity-calibration
bits and the read-back check, with their RM0468 sections).
The wire's limit of four thermistors holds TH3 off (bean ksk-fqp8). The
status LED is on PC3 (active low), not on an SWD pin.

Sizes 2026-12-05 (ksk-eipv after its fix round; flash = vector table +
`.text` + `.rodata` + `.data`, bytes; region = 512 KiB - the 128 KiB
Katapult = 393 216; budget 85 %): `cargo fw build --config btt-manta-m8p-v2.0
--board` 138 604 (35.2 %), `cargo fw
configs/printers/trident-manta-ebb36.kdl --device main` 138 028 (35.1 %).
The Octopus H723 image is unchanged in size by the ADC1 path (137 520).
Before the first Kiseki power-up: hardware test 270 (board facts), then
271 (first boot).

## H7 memory (H723, H743, H750; K-665) -- not run on hardware

Every H7 image links two RAM regions (`build.rs` writes `memory.x` from
`kiseki_fw_support::chip::ram` and `chip::dtcm`):

| region | address | what |
|---|---|---|
| `DTCM` | 0x2000_0000..0x2001_FFF0 | the motion statics at the top (`motion::MOTION`, `MOTION_CTX`, `SHARED`, `M_CORE`: about 14 KiB on the Zero main, 30 KiB on the Manta), the stack below them, from their start down to 0x2000_0000 |
| (not linked) | 0x2001_FFF0..0x2002_0000 | the H750's second Katapult slot and its dummy word (`chip::DTCM_TOP_RESERVED`) |
| `RAM` (AXI SRAM) | 0x2400_0000..0x2401_FFF8 | `.data`, the rest of `.bss`, `.uninit`: the embassy task pool, every DMA buffer, `motion::LINK_STORE` (thread mode only, not read by the tick) |
| `BOOTREQ` | 0x2401_FFF8..0x2402_0000 | Katapult's request slot (Katapult images) |

Why: the D-cache is off (no DMA coherency question), so every AXI SRAM
access is an uncached bus access of several cycles; the DTCM is the M7's
own single-cycle data RAM. Hardware facts (the references are in
`kiseki_fw_support::chip::dtcm`):

* only the core and the MDMA reach the DTCM; DMA1, DMA2, BDMA and the USB
  OTG cores do not (RM0433 Rev 9 Table 3 p. 104, RM0468 Rev 3 Table 2
  p. 106). So nothing a DMA stream or the OTG core reads or writes may be
  on the stack or in one of the three statics (the audit below);
* it needs no clock enable and works from reset (a memory implicitly
  allocated to the CPU, RM0433 p. 369, RM0468 p. 349);
* its content after power-on is undefined, and its ECC (7 bits per
  32-bit word, always on; off on the H723 only with the CPUFREQ_BOOST
  option byte, which no image sets) is checked on every read and every
  partial-word write. What a never-written word gives is not stated, so
  `__pre_init` (`src/chip/h7.rs`) writes every word of the `DTCM` region
  with zero, by whole-word stores, before cortex-m-rt initialises RAM and
  before any Rust code runs (16 382 two-word stores at the reset clock, a
  few milliseconds at most). That is also
  the three statics' initialisation: they are zero-initialised (`.bss`),
  outside cortex-m-rt's one `.bss` range;
* 0x1FF2_0000..0x1FFF_FFFF below it is reserved (memory map: RM0433
  Table 7 p. 131, RM0468 Table 6 p. 133). The manual's "accessing a
  reserved area results in a bus error" is note 1 of the register
  boundary address table (RM0433 Table 8 p. 135, RM0468 Table 7 p. 139),
  not of the memory map; applying it to this region is an inference, and
  the fault itself is confirmed only by hwtest 383 (K-679). If it holds, a
  stack overflow leaves the DTCM and faults into the HardFault entry the F103 uses
  (`cfg(stack_below_statics)`, `src/panic.rs`), which logs "stack
  overflow" and puts the outputs in their safe state. The 896 KiB gap is
  larger than any frame, so the H7 needs no frame check. Before K-665
  the stack was at the top of the AXI SRAM, above the statics, and an
  overflow ran over them. The bench image `full/zero-main-stack-overflow`
  checks this on the board.

How the statics get there: `memory.x` takes their `.bss` input sections
by symbol name (v0 and legacy mangling; no `#[link_section]`) into
`.kiseki_dtcm_bss` before cortex-m-rt's `.bss` rule sees them, with one
linker ASSERT per static (a rename, or a static that stops being
zero-initialised, fails the link), and sizes the stack section below them
to the rest of the region. `fw/check-h7-ram.sh` (run by
`scripts/check-fw.sh` on every image) checks the linked image: the stack
bounds, the three statics in the DTCM and every other static in the AXI
SRAM. Why these three: the motion tick reads and writes them every 50 us
(the motion context, its board half with the step renderer, fw-core's
shared queues); `LINK_STORE` is thread mode's (`motion.rs`), so it stays.

**The audit (K-665): every buffer a DMA stream or the USB core touches in
an H7 image, and where it lives.**

| user | buffer | where |
|---|---|---|
| precise-dma playback (DMA1 streams 0..4, TIM5 requests) | `precise_dma::RINGS` (`AtomicU32` static) | AXI SRAM `.bss` |
| socket lines (DMA2 streams 0/1, TIM7/TIM6) | `socket_bus::TX_BUF`, `RX_BUF` (statics) | AXI SRAM `.bss` |
| USB (OTG_HS on the H723, OTG_FS on the H743 and H750; embassy-usb-synopsys-otg 0.3.3) | none: the device driver runs the core in slave mode, the CPU copies every packet through the FIFO registers (it never sets GAHBCFG.DMAEN or a DIEPDMA/DOEPDMA address) | - |
| CAN bridge (FDCAN1) | the FDCAN message RAM (a peripheral, 0x4000_AC00), copied by the CPU (`can_bridge.rs`); its rings are CPU-only statics | peripheral / AXI SRAM |
| thermistors (ADC1, or ADC3 on the Octopus) | none: DR read by the CPU (CFGR.DMNGT = 00) | - |
| driver UART (`BufferedUart`) | none: interrupt-driven, CPU copies | - |
| driver SPI (TMC5160, hardware or bit-banged) | none: `Spi::new_blocking`, no DMA channel | - |
| eddy probe I2C, accelerometer SPI, addressable LEDs | not built for the H7 (`build.rs` refuses them; neopixel is G0 only) | - |

No DMA buffer is a local: the ones above are statics, and the embassy
futures (whose locals live across an `.await`) are in the task pool,
`__embassy_main::POOL`, in the AXI SRAM. The board half in `MOTION`
holds the step renderer's state (`precise_dma::DmaOut`), CPU-only.

What the checks cannot see: `fw/check-h7-ram.sh` reads symbols, so a DMA
buffer that is a local of a synchronous function, or a field inside one
of the three statics, passes it (and `cargo fw flash ...` of a
machine config runs only the linker ASSERTs, not that script). Before
K-665 such a buffer worked, because the stack was in the AXI SRAM; now
DMA1/DMA2 would get a transfer error on a 0x2000_xxxx address. A new H7
DMA user (the I2C eddy bus, ksk-19g5; accelerometer slice 7)
must use its own static in the AXI SRAM. Not guarded by an assert at the
three DMA setup sites: release builds have debug assertions off.

The H7 images must also contain no FP code (`fw/check-h7-ram.sh` fails
one that does): the HardFault entry does not handle lazy FP stacking
(`src/chip/h7.rs` module doc, K-681).

What stays where it was: the Katapult slot (last 8 bytes of the 128 KiB
AXI SRAM), the D-cache (off), the MPU (default map), the cost constant
`H7_SLOT_COST` and the burst step limits, until the bench measures the
tick again. `H7_DMA_COST` was refitted to the after-K-665 bench by K-703
(hardware test 380; the precise-dma limit above).

## STM32H750 (Sovol Zero main board) -- not run on hardware

Board file `configs/boards/sovol-zero-main.board.kdl`, built with `cargo
fw build sovol-zero-main --board` (chip feature `stm32h750vb`, target
`thumbv7em-none-eabihf`). The H750 is the H743 die (RM0433 Rev 9, DS12556
Rev 8); it shares `src/chip/h7.rs` with the H723, and `build.rs` sets
`cfg(h7_part = "h743")` (the die) for what differs (`kiseki_fw_support::chip::H7Part`;
`src/chip/h7.rs` module docs, section "STM32H750 and STM32H743", has the sources):

* **Clock tree**: the H723's, 400 MHz at VOS1 from PLL1; the board's 25 MHz
  crystal / 4 x 128 = 800 MHz VCO, / 2. TIM2 200 MHz, the 8 MHz device
  tick, the 20 kHz motion tick and the step-rate estimate are the H723's
  (same core and clock). The supply is the LDO: embassy-stm32 writes it
  itself for RM0433 parts.
* **Flash**: DS12556 says 128 KiB; the board file says `flash-kib 1024`
  (user decision 2026-12-08: the part is treated as 1 MiB, flash bank 1 of
  the H743 die). Katapult takes the first 128 KiB, so the FLASH region is
  0x0802_0000 + 896 KiB (917 504 bytes) and the 85 % budget is 779 878
  bytes. probe-rs knows the part's flash as 0x0800_0000..0x0801_FFFF, so
  flashing with a debug probe (`--flash-method probe-rs`, `debug-run`)
  cannot write any image linked at 0x0802_0000, whatever its size: the
  flash plan refuses it (K-646); Katapult is the path. An image built
  with `bootloader "none"` starts at 0x0800_0000 and is refused for
  probe-rs too once it ends past 0x0802_0000 (checked when the image is
  read, before the board is touched). The board has an SWD header
  (SWDIO PA13, SWCLK PA14; stated by the user 2026-12-11, its place on
  the PCB not recorded yet), so `probe-rs attach` should read the defmt
  log: UNVERIFIED, nobody has attached yet (hwtest 403).
* **Katapult**: installed by Sovol. It enumerates as plain USB serial
  (CDC-ACM), not as a USB-to-CAN bridge (stated by the user 2026-12-08, not
  measured; hardware test 323 records its VID:PID). Katapult offers the
  128 KiB offset only for H7 parts other than the H750
  (docs/katapult-interface.md), so it is probably built as an H743: Kiseki's
  Katapult client accepts the MCU strings `stm32h750`, `stm32h743` and
  `stm32h753` for this board (user decision 2026-12-08;
  `kiseki_flash::mcu_matches`), and refuses any other chip.
* **RAM**: the first 128 KiB of the 512 KiB AXI SRAM at 0x2400_0000, as on
  the H723 (every DMA master reaches it; `kiseki_fw_support::chip::ram`),
  with the Katapult request slot at 0x2401_FFF8, and the stack in the
  DTCM ("H7 memory" below). The stock firmware uses
  the DTCM at 0x2000_0000, and the installed Katapult may have been built
  the same way, so the request is also written at the DTCM's end,
  0x2001_FFF8 (user decision 2026-12-08; `store_katapult_request_dtcm` in
  `src/chip/h7.rs`: the image links nothing in the DTCM's last 16 bytes,
  0x2001_FFF0..0x2002_0000). A Katapult reads
  only its own slot; which one this one reads is hardware test 325. The
  way back that does not depend on the running image is hardware test 323
  (required before the first Kiseki flash, 324).
* **USB**: PA11/PA12 are the OTG_FS core's (OTG2), not OTG_HS
  (`USB_OTG_FS`, interrupt `OTG_FS`); the same synopsys core and endpoint
  count, so the bus-reset recovery is unchanged. USB's 48 MHz is HSI48
  trimmed by the CRS, whose sync input must be OTG2's SOF:
  CRS_CFGR.SYNCSRC = 00, not the 10 embassy writes (OTG HS1 on RM0433
  parts; RM0433 Rev 9 Table 87 "CRS interconnection", p. 507). The image
  rewrites it, with the counter stopped, before the USB driver starts;
  hardware test 325 checks the trim.
* **ADC**: thermistors on ADC1 only (`chip/h7/adc1.rs`); the H750's ADC3
  is not the H723's 12-bit ADC3 and is not built. ADC1's register use is
  the H723's except ADC_CR's BOOST, which the image writes by silicon
  revision (DBGMCU_IDC REV_ID): revision V (0x2003) BOOST\[1:0\] = 10 as
  on the H723, revision Y (0x1003) its one BOOST bit = 1 (RM0433 Rev 9
  §25.6.3). On any other revision ADC1 stays out of service and nothing
  heats. The host sees only stale readings (`SensorStale` once a heater
  uses one), the same as any other ADC1 bring-up failure; the revision and
  the cause go to the defmt log (over SWD, `probe-rs attach`, UNVERIFIED
  on this board: hwtest 403; bean ksk-1y34).
* **NVIC**: 150 lines (the H723 has 163).
* **Drivers** (ksk-on50): the Z TMC2209 on its own line PA6 runs as a
  socket line (timer-paced DMA, `socket_bus.rs`; the H750's DMA2, DMAMUX1
  and TIM6/TIM7 as the H723's, RM0433 Rev 9 section 17.3.2 p. 696, Table
  124 p. 697), in the driver table with the board's address, so gated from
  boot until the host has configured it at bring-up (before driver-table
  slice 3 it was ungated until attached). The X/Y TMC5160s on
  the bit-banged `DRV-SPI-BUS` are in the image only when the printer config
  declares the bus (`--config-node 'spi-bus "drivers"
  from="main:DRV-SPI-BUS"'`); without it X and Y are unused motors and do not
  run at all (a TMC5160 keeps its driver off, CHOPCONF.TOFF = 0, until
  configured). Their jobs and the Z line's run in the one driver task
  (`drivers.rs`). Hardware tests 339 to 341.
* **CAN bridge** (ksk-px0s): the USB-to-CAN bridge to the toolhead, as
  the stock firmware runs it, is built: FDCAN1 on PB8/PB9 as a gs_usb
  interface (`can-bridge "can"`, a config's `bridge "can"`; section
  "CAN bridge" below; hardware tests 347, 348 and 353). **Not built here**: the
  CAN link (the board as a CAN node, bean ksk-dg21).
  The board has no status LED: its `led` is the `LED1` light on PD13.

Size 2026-12-08 (flash = vector table + `.text` + `.rodata` + `.data`,
bytes): `cargo fw build --board sovol-zero-main` 129 560 of 917 504
(14.1 %, logging on); with `--features bench-stream` 137 884. Since
ksk-on50 (the Z line's socket-line task, 2026-12-09): 134 868 (14.7 %),
and 136 620 (14.9 %) with the X/Y SPI bus declared. Since the one driver
task (driver table slice 2, ksk-0dnm): 134 824 without the bus, 136 628
with it (`llvm-size` text + data; on the same measure the images before
were 134 880 and 136 616). Any application at
`0x0802_0000` is already past the datasheet's 128 KiB (which Katapult
fills); the normal image is now larger than 131 072 bytes, so it also ends
past `0x0804_0000`. That region is what hardware test 327 is about, and
the first boot (hardware test 324) now writes it first. The
hardware tests are 323 to 328 (epic `hwtest: Sovol Zero main board
(H750)`), the way back to the stock firmware first.

## STM32H743 -- not run on hardware

No supported board uses the STM32H743. It is the H750's die (RM0433 Rev 9
covers both) and builds the H750's code, `cfg(h7_part = "h743")`: everything
in "STM32H750" above holds except the flash. The STM32H743VI (chip feature
`stm32h743vi`) has 2 MiB, which probe-rs knows, so a debug probe can write
an image behind Katapult; Katapult is accepted when it reports `stm32h743`.
As on the H750, thermistors are on PA7, PB0, PB1, PC4 and PC5 only, and
there is no timer-channel table: a board's `pwm=` is refused and fans run
software PWM. Pins and electrical limits are taken from the H750's datasheet
(DS12556); the H743's own (DS12110) has not been read.

The build check is `fw/test-configs/h743.kdl` on a fixture board
(`fw/test-configs/boards/stm32h743vi-check.board.kdl`; never flash it).
It is compiled with embassy's `stm32h750vb`: embassy's own `stm32h743vi`
computes the PLL in `f32`, and `fw/check-h7-ram.sh` refuses FP code in an H7
image (K-681).

Another 2 MiB part (xI) in the V, Z, I or X package needs a row in
`kiseki_board::build_target::BUILD_TARGETS` and a Cargo feature on embassy's
H750 of the same package; the A and B packages have no H750 there. The 1 MiB
parts (xG) have two banks of 512 KiB with a hole between them (0x0800_0000
and 0x0810_0000, RM0433 Rev 9 Table 16, p. 154): their board file would have
to say `flash-kib 512`.

## STM32F4 and GD32F425 -- not run on hardware

`src/chip/f4.rs` builds the STM32F407ZE, STM32F446ZE and STM32F429ZG (the
Octopus V1.1 F4 variants, `configs/boards/btt-octopus-v1.1-f4*.board.kdl`)
and the GigaDevice GD32F425RE, an STM32F407 clone (the Sovol SV06 ACE main
board), each with its own chip feature (`stm32f407ze`, `stm32f446ze`,
`stm32f429zg`, `gd32f425re`; the last is embassy's STM32F407VE). Target
`thumbv7em-none-eabihf`. The module docs have the sources; this is the
summary. The F407 and F429 board files take the F446's 12 MHz crystal
without a document for those variants, and nothing measures it (below).

* **Link**: USB, the OTG_FS core on PA11/PA12, no VBUS sensing, a
  UART (USART1, USART2, USART3 or USART6 with DMA; "UART link" below) or
  CAN ("CAN" below). The I2C bus, the accelerometer, hardware SPI, the UART
  driver bus and the `precise-dma` step output are not built for the F4:
  `build.rs` and the printer config refuse them.
* **Driver single-wire lines** (TMC2209s on a line of their own, any
  number, any pins: the SV06 ACE main board's four, the Octopus sockets):
  TIM1 and TIM8 pace DMA2 streams 5 and 1 to the line's BSRR and from its
  IDR (`src/socket_bus_f4.rs`, `docs/tmc2209.md` "Socket lines"). TIM1
  and TIM8 are reserved in every F4 image; the capture buffer takes
  13.9 KiB of RAM in an image with lines. A board's `comm-pin ...
  idle="driven"` lines (the SV06 ACE main board) are driven high between
  transfers and released only for a read's reply (F4 only).
* **Clock tree**: 144 MHz from the crystal (/ M to 2 MHz, x 144, / 2),
  USB's 48 MHz from PLLQ (/ 6), APB1 36 MHz, TIM2 72 MHz (the 8 MHz device
  tick exact), APB2 72 MHz. Not 168 or 180 MHz: neither gives TIM2 a
  multiple of 8 MHz together with an exact 48 MHz. An F4 image needs a
  crystal of 4..26 MHz in steps of 2 MHz (`build.rs`). The crystal's start
  is waited for with a bound (16..160 ms, under half the IWDG's shortest
  period); its frequency is not measured (no LPTIM), so a crystal faster
  than `hse-hz` overclocks the chip unnoticed. A crystal that does not
  start leaves the image on the same tree from the HSI, locked out, with
  no USB link (the HSI is far from USB's 0.25 %): the LED says why, as on
  the F103.
* **CAN** (`link "can"`; the STM32 parts, not the GD32F425): CAN1, the
  F103's bxCAN and backend (`src/can_link/bxcan.rs`), on any of its pins;
  the Octopus's CAN port is PD0/PD1. Its clock is APB1, 36 MHz as on the
  F103, so the bit timing is the same: 1 Mbit/s is prescaler 3,
  1 + 8 + 3 quanta, 75 %. The CAN has its own interrupt lines and shares
  no memory with USB. The nonce mixes ADC1's temperature sensor and VREFINT
  (also when ADC3 reads the thermistors) with the LSI captured by TIM5
  channel 4. On the crystal-free fallback tree the link is started, but at
  1 Mbit/s the timing tolerates 0.98 % and the HSI is off by up to 1 % at
  25 °C and 4 % from -10 to 85 °C: the node may be unreachable and disturb
  the bus with error frames. A crystal other than `hse-hz` gives a
  wrong bit rate, and the node then disturbs the bus with error frames.
* **Bootloader state**: before init the boot resets the USB core (a
  bootloader's own USB device and its D+ pull-up are gone, so on the
  fallback tree the host sees no device) and the CAN controllers (a
  controller left on the bus would run at a wrong bit rate once the PLL
  stops), stops the PLL and clears the
  timer-clock multiplier (TIMPRE on the F446 and F429, TIMERSEL on the
  GD32F425). After init a boot check compares TIM2's clock as the RCC
  registers give it with 72 MHz, and reads back the prescalers of TIM2
  (the device tick) and TIM3 (the time driver) against the values
  written (`TICK_CLOCK` on either).
* **Motion tick** 10 kHz, burst step output on any number of STEP ports,
  25 steps per motor per tick from an estimated slot cost
  (`kiseki_fw_support::step::F4_SLOT_COST`, not measured).
* **IWDG** 500 ms (LSI 17..47 kHz: 340..941 ms), frozen in debug halt with
  TIM2. **Reset cause** from RCC_CSR, `pin` only alone (the F4 drives NRST
  on every internal reset).
* **ADC**: ADC1 (PA0..PA7, PB0, PB1, PC0..PC5) or ADC3 (PF3..PF10, the
  Octopus) by register writes, 12 bit, 480-cycle sample time at 18 MHz,
  software start, every wait bounded; a conversion that does not end
  power-cycles the ADC so it cannot be read as the next channel's (and
  calibrates the GD32 again). After 16 such failures in a row the ADC is
  out of service until reset, as on the G0 and H7.
* **RAM**: 128 KiB at 0x2000_0000 on every part, Katapult's F4 layout
  (request slot 0x2001_FFF8); the stack at its top, as on the G0, so an
  overflow runs into the statics without a fault (93 KiB of headroom).
* **PWM**: software PWM only. `kiseki-board` has no timer-channel table
  for the F4 chips, so a board or config that asks for hardware PWM
  (`pwm=`) is refused; the Octopus F4 board files name none.

**GD32F425.** Checked against the GD32F4xx User Manual Rev 2.8 and the
GD32F425xx datasheet Rev 1.7 (`~/proj/kiseki-docs/`):

| what | finding |
|---|---|
| maximum clock | 200 MHz core, PLL input 1..4 MHz, VCO 64..500 MHz (datasheet Table 4-20, p. 77): the 144 MHz tree is inside, with a 2 MHz input and a 288 MHz VCO, as for the STM32F407 |
| flash wait states | FMC_WS holds a wait-state count where FLASH_ACR has LATENCY, used only with FMC_WSEN set (reset: none); no prefetch or cache bits (manual pp. 69, 76). embassy's LATENCY write is harmless; the ART bits are written on STM32 parts only |
| supply | PMU_CTL LDOVS where ST has VOS, reset 11 = what embassy writes; to be written with the PLL off (p. 87), which the boot does. High-driver mode (p. 84) not entered at 144 MHz |
| device id | DBG_ID at the DBGMCU_IDCODE address, value not documented (p. 268); not read |
| word-only registers | timer registers (sections 18.1.4, 18.2.4) and the USART data register (19.4.2, p. 534) take word access only; embassy writes timer PSC as a halfword and the UART link moves bytes to USART1's data register, which the manual leaves undefined. The boot reads both prescalers back and locks out on a mismatch; a USART that misbehaves leaves no link |
| RAM and Katapult slot | 112 + 16 + 64 KiB from 0x2000_0000 (datasheet Table 2-2, pp. 14-16); the first 128 KiB used, slot 0x2001_FFF8 as for a Katapult built for the STM32F407 |
| IWDG | FWDGT: the same registers, keys and prescaler codes (pp. 324-326); IRC32K 32 kHz typical, no range given |
| ADC | the same registers, sample-time codes and clock prescaler codes (pp. 295-297, 304); a calibration (ADC_CTL1 CLB, reserved on ST) is asked for before converting (p. 277): done on the GD32 only |
| USB | USBFS with ST's OTG_FS registers, core id 0x0000_1000 (p. 955), 4 IN and 4 OUT endpoints (p. 919); PA11/PA12 |
| debug freeze, reset flags, UID | the same bits and addresses (pp. 269, 138, 52) |
| interrupt lines | more than the STM32F407's 82; the image sets the F407's and unmasks no other |

The SV06 ACE main board's image builds from its printer config
(`fw/test-configs/sv06-ace-main.kdl`: the UART link and the four driver
lines; 110 552 bytes of flash, 52 604 of statics, not run on hardware).
`fw/test-configs/gd32f425-usb.kdl` builds the GD32F425 code on a
build-check board with a USB link (never flash it). A debug probe
(`--flash-method probe-rs`, `debug-run`) is given the chip name
`STM32F407VE` for the GD32F425, which probe-rs has no target for
(`kiseki_board::build_target::probe_rs_chip`); `debug-run` adds
`--no-catch-reset` to `probe-rs run` on any board with a bootloader. `flash`
by probe on the SV06's UART link is refused (no come-back check over it);
`debug-run --dead-board` writes and runs it. The Octopus F4
variants build with `link "usb"` (`fw/test-configs/octopus-f446.kdl`, the
F407 and F429 and an F446 with two TMC2209 modules on lines in `full/`)
and with `link "can"` (`octopus-f446-can.kdl`, `full/octopus-f407-can.kdl`).

## UART link (STM32F4) -- not run on hardware

A board's `link` with a `uart` child (`uart "USART1" tx="PA9" rx="PA10"`)
is built as the host link on the STM32F4 family (`src/uart_link.rs`; the
Sovol SV06 ACE main board, whose Linux host talks to it on its
`/dev/ttyS1`). Other families refuse it at build time. The link carries
the same stream framing as USB (`kiseki_link::cobs`), so fw-core, the
outbox and the host see no difference beyond the link kind reported at
identify (`Uart`).

* **Line**: 8 data bits, no parity, one stop bit, no flow control, at the
  `uart-baud` rate (the printer config's `link "uart" baud=`, default
  250 000, the rate the SV06 ACE's stock firmware and Katapult run). The
  board file names the USART and the pins, not the link's rate (the
  config's). Katapult need not run the same rate: the board file names
  Katapult's own (`bootloader "katapult" baud=`, the SV06 ACE main
  board's 250 000), and `ks-fw flash` talks to each at its rate; it is
  not a build option. The RX pin has the MCU pull-up, so an undriven
  line reads idle.
* **Baud rate error**: the USART runs at `f_ck / BRR`, `BRR =
  round(f_ck / baud)` with 16x oversampling. On the F4 tree USART1 and
  USART6 run from APB2 (72 MHz), USART2 and USART3 from APB1 (36 MHz).
  From 72 MHz every rate that divides it is exact: 115 200 (BRR 625),
  250 000 (288), 500 000 (144), 1 000 000 (72), 1 500 000 (48),
  2 000 000 (36), 3 000 000 (24), 4 500 000 (16, the top). 230 400 is off
  by 0.16 %, 921 600 by 0.16 % from 36 MHz. The build refuses a rate off
  by more than 1 % (a 16x receiver tolerates about 3.75 % between both
  ends; the rest is the host's). On the crystal-free fallback tree (a
  crystal that did not start) the rate is only as good as the HSI (1 % at
  25 degC, several per cent over temperature): the device is locked out
  then anyway and the link may not work.
* **Host side**: the host opens the port at the same rate (termios, any
  rate through the kernel's arbitrary-rate interface). How close the
  host's UART comes to the rate depends on its clock and divider, which
  the firmware cannot see: a Linux UART clocked at 24 MHz with a 16x
  divider hits 250 000 (divisor 6), 500 000 (3) and 1 500 000 (1)
  exactly, but not 1 000 000 (1.5). The SV06 ACE's host runs 1 500 000
  on the owner's machine (`configs/machines/clawcar.kdl`); 250 000 is the
  default because the stock firmware and Katapult run it there.
* **Throughput**: 10 bits per byte, so 25 000 bytes/s at 250 000 baud in
  each direction, against roughly 400 000 bytes/s usable on USB. The
  host's planner limits the segment rate to the link's
  (`docs/host-architecture.md`, "Segment rate limits", from the config's
  `baud=`).
* **Receive** (`src/uart_link.rs`; the index logic and its tests in
  `kiseki_fw_support::uart_rx`): the USART's receive DMA stream runs
  circular into a static ring of 16 KiB in main SRAM (never the CCM RAM,
  which the F4's DMA cannot reach), programmed by register. embassy builds
  a transmit-only USART and transmits; the RX pin, RE and the stream are
  set up by register, so no embassy handler is bound on the receive
  stream's interrupt line. The stream's interrupt counts each
  half-transfer and transfer-complete flag as half a ring and clears it;
  NDTR gives the place in the ring; together they give the bytes written
  since the stream started, which only grows. The receive task takes the
  bytes from its own count to that one, at once while bytes keep coming,
  decodes frames and hands each request to fw-core exactly as the USB
  link does (room for the reply first, then the link side ready); a
  request's arrival tick is when its bytes were read from the ring. It
  never reads the USART's data register, which the DMA owns. The stream's
  interrupt reads its flags back after clearing them, so a still-raised
  line cannot run it again and count a half pass twice. DMA streams:
  USART1 receives on DMA2 stream 2, transmits on DMA2 stream 7 (USART6: 2
  and 6; USART2: DMA1 5 and 6; USART3: DMA1 1 and 3), the same requests
  on the GD32F425 (its manual's Tables 10-2 and 10-3); DMA2 streams 1 and
  5 stay free for the driver lines' timers.
* **Woken by the line**: on an empty ring the receive task enables, from
  the status register it read before the ring, the USART's IDLEIE (a
  frame is in progress: its end wakes it) or RXNEIE (the line is quiet:
  the next byte, which raises the interrupt though the DMA takes it,
  wakes it, and it reads that byte and arms IDLEIE for the frame's end),
  reads the ring once more and sleeps (`kiseki_fw_support::uart_rx::arm`,
  `on_line_irq`, with a model test of the USART's flags, the receive
  loop's steps and the two handlers on the line, line events between any
  two of them). The USART interrupt turns off each enable that fired, so
  a flag that stays set cannot repeat it, and never turns one on:
  embassy's USART handler, which runs after it on the same line, would
  take an IDLEIE that met an IDLE rising between the two handlers (a
  motion tick can preempt between them) and wake no one of ours. An
  isolated frame costs two interrupts and two wakes. A half-ring pass
  wakes the task too. A 1 ms timer (embassy's time driver) is only the
  backstop, for continuous traffic with no idle gap and for an overrun
  flag on a quiet line (RXNEIE would fire on it at once, so nothing is
  armed). Line errors are counted at every status register read, the
  task's and the interrupt's, in one count under a critical section, so
  each is counted once; one that rises between the interrupt's status
  read and embassy's USART handler's own (a few cycles, or a motion tick
  when SysTick preempts between them) can go uncounted if the DMA's next
  byte clears it first. The wake relies on the DMA's data register read
  clearing IDLE after a status read, as the RM0090 and GD32F4xx manuals
  say; were it not so on a part, the task would be woken once per byte
  instead (model-tested, no wake lost). The UART link is built for the F4
  family only (build.rs), and this code reads the F4's USART registers
  (SR, CR1 RXNEIE and IDLEIE).
* **Read latency**: one character time after a request's last byte when
  the line goes quiet after it, plus the interrupt and the time other
  tasks hold the executor; at most 1 ms under continuous traffic.
* **Back-pressure**: there is no flow control. The device never stalls
  the line: while the receive task waits for room to reply, the DMA keeps
  writing the ring. Every unread byte is a request or topic the host has
  no answer to. The host's queue runner keeps at most 128 tracked
  requests in flight per device; a triggered move (homing, probing) keeps
  at most the queue depth, 127, per motor, for every motor of the board at
  once (four on the SV06 ACE; a UART board with more is refused at build
  time). Each is a segment enqueue of at most 45 bytes framed; with one
  request of the largest size and half a second of topics beside them
  that is at most 23 891 bytes unanswered (triggered moves; 6791 for the
  queue runner): the ring holds that (a test checks the sums and the
  receiver at that fill). RAM: the ring takes 32 KiB; the SV06 ACE main
  image's statics (ring and driver lines included) are 79.7 KiB of the
  128 KiB used, leaving 48.3 KiB of stack.
* **Errors**: a line error (framing, noise, overrun, parity) is counted and
  logged (the first 16, then every 1024th) and nothing else: the DMA keeps
  receiving, the framing's CRC drops the one frame the bad byte is in, and
  the next delimiter resynchronises. A break is a zero byte with a framing
  error, which ends the frame in progress. A ring overrun (the receive
  task more than a ring behind) skips what was overwritten, drops the
  frame in progress and the bytes up to the next delimiter. A stream that
  stopped (a transfer error) is stopped for good, its flags cleared, its
  count zeroed and its address and length written again before it is
  enabled, and what it held is dropped. A write count that reads behind
  the reader's (a half pass whose flag was cleared uncounted, which
  nothing on the line should do) restarts the stream the same way, so the
  reader never moves back. No byte is delivered twice in any of these:
  the counts only grow, and a stream restart starts both at 0 (a disabled
  stream's transfer-complete flag, RM0090 10.3.14, cannot be taken for a
  wrap). The tests run each case against a model of the DMA that follows
  RM0090 and the GD32F4xx manual, uncounted flags included.
* **Counters and warnings**: `kiseki/link/stats` reports the line errors
  by kind, the ring overruns and stream restarts, the frames the framing
  dropped, fw-core's refused frames and alives for no arming, and the
  longest time the receive task went without reading the ring since the
  previous request, a quiet line not counted (a sleep on an empty ring
  counts only past its 1 ms backstop; tens of milliseconds means the task
  was held off). The line-error warning names the kinds of the
  new error and the totals per kind. A frame that decoded but that fw-core
  refused (no message, an undecodable body, no room for the motion core)
  is logged with its length and first bytes. A keepalive expiry logs one
  warning from the motion interrupt (every STM32 link): the arming, the
  alives it took, the last one's tick, the deadline, the expiry tick and
  the same receive counters
  ([docs/triggered-stops.md](../docs/triggered-stops.md) "Device (fw-core)"),
  then a second one naming where the receive task was waiting at the
  expiry and the longest wait it has completed. The receive task marks
  each place it can wait (the line or the backstop timer while the ring
  is empty, a free
  transmit slot, the link core ready, segment preparation, the request's
  handling) with the frame's key and the start tick, and logs a wait over
  5 ms when it ends, with its place, the key and the part spent waiting
  for a transmit slot.
* **Transmit**: each datagram is framed and written by DMA. The line
  drains at its own rate whatever the host does, so a host that stops
  reading never blocks the device; what it does not read is lost on its
  side.
* **Link loss**: a UART has no connect, disconnect or port-open signal,
  and nothing ends a session on the device's side. A host that stops
  talking is found by fw-core's host-loss timer (motion halted, drivers
  released, heaters off, a `HostLost` fault) and the heater deadlines. A
  new host (`ks-printer` started again or reloaded) stays silent on the
  port for the longest host-loss timeout the device may run plus 2 s
  before its first request, so the old session has always ended when it
  starts; it then discards what the old session left. With the timeout
  `off` the old session never ends and the new host meets it. The status
  LED shows a host session while the host-loss timer runs.
* **Flashing**: `ks-fw flash` writes through Katapult over the same
  UART, opened at the link's `baud=`, which Katapult's UART must be built
  for (its rate is a Katapult build option). The tool asks for Katapult
  on the port first (a CONNECT), then asks the running image into it
  with `kiseki/bootloader/enter`; the port stays the same, so the
  come-back check identifies the board on it again. There is no
  1200-baud touch: a board that answers neither is refused
  (`docs/user/05-flashing.md`, "Katapult over a UART").

## CAN bridge (`can-bridge`, H723, H743 and H750) -- not run on hardware

An H723, H743 or H750 image can also be the host's CAN adapter: the board's CAN
link (FDCAN1; on the Manta PD0/PD1 through its SN65HVD1050, on the Sovol
Zero main board PB8/PB9, transceiver not documented) as a gs_usb
interface beside the CDC-ACM link, so Linux's `gs_usb` driver makes it
`can0` (user setup in
`docs/user/03j-can-adapter.md`, "A mainboard as the CAN
adapter"). A printer config's `bridge "can" interface="can0"` on the
device makes `cargo fw` build it; by hand:

```sh
cargo fw build --board btt-manta-m8p-v2.0 --config-node 'bridge "can" interface="can0"'
cargo fw build --board sovol-zero-main --config-node 'bridge "can" interface="can0"'
```

* The value is the board file's CAN link name. Refused: G0, F1, RP2040,
  a CAN host link, an FDCAN other than FDCAN1, CAN pins shared with the USB
  link, a board without `hse-hz` (the FDCAN kernel clock is the crystal).
  No build-time bit rate: the OS sets it (`ip link`, systemd-networkd).
* USB: 1d50:606f (in the kernel's gs_usb table; no udev rule), gs_usb at
  interface 0 (bulk IN 0x81, OUT 0x02), CDC-ACM at 1 and 2, so the tty is
  `usb-Kiseki_Kiseki_device_<id>-if01`. Same strings as any image. Three
  interfaces and three handlers against embassy-usb's default
  `MAX_INTERFACE_COUNT` and `MAX_HANDLER_COUNT` of 4: one spare each; a
  fifth would make the builder panic at start-up.
* FDCAN1 stays off the bus (INIT) from boot until the host brings the
  interface up, and returns to INIT+CCE when it goes down (everything
  pending dropped), and the same on a USB reset, deconfiguration, suspend
  (a pulled cable) or power removal; resume waits for the host's MODE
  start. A frame is written to the Tx FIFO only when the put index's
  buffer has no pending request (TXBRP), else the next host frame waits. Bus off recovers by itself. A failed crystal check
  refuses `ip link set can0 up`; other boot-check lockouts and the
  Manta's own faults do not stop forwarding.
* `src/can_bridge.rs`: own register-level FDCAN driver and
  `FDCAN1_IT0` (HAL level, below the motion tick; its only critical
  sections are the waker wakes) into SPSC rings; the gs_usb state
  (`kiseki_fw_support::gs_usb`) in thread mode; the message RAM layout and
  element formats in `kiseki_fw_support::fdcan_bridge` (host-tested). Two
  `unsafe` items: the clock calibration unit's CCFG register, which
  `stm32-metapac` does not describe, and `NVIC::unmask(FDCAN1_IT0)`, done
  only once the interrupt priorities were set and read back
  (`docs/decisions.md`, register).
* Log: `CAN bridge on FDCAN1 ...` at boot, `started (prescaler ...)` and
  `stopped (MODE reset)`, bus state changes, counters every 10 s when they
  moved.
* Size (2026-12-08): Manta `--board` with the bridge 154 808 / 364 /
  50 712 (text / data / bss), 39.5 % of the 384 KiB window (+12.1 KiB
  flash, +3.7 KiB RAM against the plain image, 142 452 / 364 / 46 952).
  The bridge and a driver SPI bus combine (both H723 boards build with
  `can-bridge` and `spi-bus`; no shared pins). Sovol Zero
  main board `--board` with the bridge 146 908 / 364 / 32 568, 16.1 % of
  the 896 KiB window (+12.1 KiB flash, +3.7 KiB RAM against 134 492 /
  364 / 28 792; 2026-12-09); with the bridge and DRV-SPI-BUS 148 148 / 364 / 32 592.
* H750 (ksk-px0s): the same driver; FDCAN, CCU, message RAM, timestamp
  source and OTG_FS checked against RM0433 Rev 9 and DS12556 Rev 8
 .

Hardware tests, in order: 322 (pins, clock, CCU bypass, transceiver),
316 (enumeration and binding), 317 (EBB36 through the bridge), 318 (flow
control, bus faults, the tick), 319 (Manta reset and faults), 320
(flashing), 321 (ksk-g0ot). Sovol Zero: 353 (pins, clock, CCU bypass,
enumeration on OTG_FS), 347 (toolhead session, flow control, faults,
timestamps, tick), 348 (flashing).

## Flash with Katapult (switching between Klipper and Kiseki)

**hwtest 16-19 are not completed.** The first SKR
image was flashed with flashtool through Katapult (test 17 observation, bean
ksk-sta8) and did not enumerate (fixed); the other commands in this section
are untested on hardware. Katapult interface facts and their sources:
`docs/katapult-interface.md`.

**With the build tool (flash slice 2, simulator and ptys only; first real
run is hardware test 231):** `cargo fw flash --config <printer.kdl> --device NAME`
flashes a Katapult USB board through Kiseki's own Katapult client
(bootloader request, Katapult matched on the same USB port path, every
block read back, build hash checked after); a board already waiting in
Katapult with `--port <node>`. `docs/user/05-flashing.md`. The manual flashtool path
below stays the fallback.

Prerequisite: Katapult is installed on the board (built for STM32G0B1, USB,
with the same application offset, `0x2000` here), and Katapult's
`scripts/flashtool.py` is on the host (below as `flashtool.py`).

Build Kiseki for Katapult. The bootloader kind must be `katapult` (the
board files' default since 2026-11-27, user decision "every board has
Katapult"): only then does the 1200-baud touch reboot into it, and the
build reserves the last 8 bytes of RAM for Katapult's request (`boot.rs`;
`memory.x` gets a `BOOTREQ` region and RAM ends 8 bytes early). A
`katapult` build has the IWDG on like every image (hardware test #45
measured on the SKR that the reset into Katapult stops it):

```sh
cargo fw build --board btt-skr-mini-e3-v3.0   # bootloader "katapult" offset 0x2000 (board file)
arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32 kiseki.bin
```

**Klipper -> Kiseki.** Klipper firmware: flashtool does the reboot itself.

```sh
python3 flashtool.py -d /dev/serial/by-id/usb-Klipper_<...>-if00 -f fw/kiseki.bin
```

**Kiseki -> Kiseki (update) or Kiseki -> Klipper.** Flashtool does not
recognise Kiseki's USB id, so Kiseki reboots itself into Katapult on
request (from the repository root):

```sh
DEV=$(ls /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if0[01])   # -if01: an image with a CAN bridge
cargo run -p kiseki-device -- --serial "$DEV" bootloader
# device accepted: resetting into Katapult in 100 ms; it leaves the link now
# (then prints the flashtool command below)
sleep 2
ls /dev/serial/by-id/          # Katapult's entry (USB id 1d50:6177; name not confirmed)
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f fw/kiseki.bin
# or, back to Klipper:
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f ~/klipper/out/klipper.bin
```

`bootloader` is refused while a motor stream runs (`halt` first) and on an
image whose bootloader kind cannot be entered by software (`sd-card`,
`none`): the device keeps running.

Fallback without `ks-device` (or with an image older than the endpoint):
the 1200-baud touch by hand: open the port, set 1200 baud, close it (DTR
drops on close because `hupcl` is on by default):

```sh
stty -F "$DEV" 1200            # Kiseki turns all outputs off and resets into Katapult
```

`lsusb | grep 1d50:6177` confirms Katapult is running. If `stty` returns but
the Kiseki device stays (no re-enumeration), check the boot log line `app at
... (bootloader katapult)`: an image built for another kind logs
"bootloader request ignored" instead. A double press of the reset button also
enters Katapult when it was built with that option.

Rules (decided 2026-11-26, PROPOSED):

* Trigger: DTR falls (port closed) while the line coding is 1200 baud.
  Opening at 1200 and staying open, setting 1200 while closed, a USB
  disconnect, and any other baud rate do nothing. The host's `SerialLink`
  never uses 1200 (`kiseki_link::serial::DEFAULT_BAUD`). A plain terminal
  (`cat`, `screen`) opened on the port right after `stty ... 1200` inherits
  1200 baud and would trigger it when closed.
* Before the reset, in one critical section: every driver enable released,
  STEP idle, every exposed output pin and the status LED inactive.
* Other bootloader kinds (`sd-card`, `none`, ...): the touch is ignored
  (logged), no reset: a plain reset cannot reach those bootloaders.
* Protocol endpoint `kiseki/bootloader/enter` (`ks-device bootloader`):
  same reset path; refused for other bootloader kinds (`NotSupported`) and
  while any motor stream runs or is queued (`MotorsMoving`); accepted: halt,
  every driver released, reply, reset 100 ms later (`docs/protocol.md`).
* CAN: the same endpoint over the node's link (`ks-device --can IF --id
  ID bootloader`); Katapult then answers on CAN under its own protocol
  (see "Flash the EBB36").

## Talk to the board over USB

Connect the board's micro-USB port to the Linux host (a data cable, not a
charge-only one). The board can be powered from USB alone for this.

1. Find the serial device:

   ```sh
   ls -l /dev/serial/by-id/          # usb-Kiseki_Kiseki_device_<device id>-if00 -> ../../ttyACM0
                                     # (-if01 on an image with a CAN bridge)
   # or: cargo run -p kiseki-device -- devices
   # or: dmesg | tail                # "cdc_acm ...: ttyACM0: USB ACM device"
   # or: lsusb | grep 1209:0001      # 1d50:606f on an image with a CAN bridge
   ```

   Use the `/dev/serial/by-id/...` path, or in a printer config just
   `link "usb" id="<device id>"`; the id is derived from the MCU unique id
   (or `device-id`) and does not change when other devices are
   plugged in.

2. From the repository root, identify the device:

   ```sh
   cargo run -p kiseki-device -- --serial /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if0[01] identify
   ```

   Expected (hashes from this tree; your `schema_hash` is whatever the current
   `kiseki-proto` gives, and it must match the host's or identify fails):

   ```
   DeviceInfo {
       schema_hash: ...,
       protocol_version: 12,
       board_hash: 13360251812036305142,
       link: Usb,
       caps: Capabilities {
           tick_rate_hz: 8000000,
           motion_tick_ticks: 800,
           max_segment_order: 3,
           motors: 4,
           queue_depth: 127,
           pins: 0,
           pin_schedule_depth: 8,
           sensors: 0,
           inputs: ...,
           groups: ...,
           max_message: 512,
           max_steps_per_tick: ...,
           unavailable_motors: 0,
       },
   }
   schema hash ..., board hash b969263cc63160f6, link Usb, max message 512 (client uses 512)
   SystemInfo {
       bootloader: Katapult,          # SdCard in a bootloader "sd-card@0x2000" build
       reset_cause: ResetCause { power: true, pin: true, software: false, independent_watchdog: false, ... },
       watchdog: true,                # IWDG on by default (false only with watchdog "off")
   }
   ```

   (`SystemInfo` is printed multi-line; abbreviated here.) After a watchdog
   reset `independent_watchdog: true` and a WARNING line follow.

   `board hash` here is the device build hash: it must equal the `device build
   hash` that `ks-device board check` prints for link `usb` of the board file
   the image was built from.

3. Clock sync (50 samples, 5 ms apart):

   ```sh
   cargo run -p kiseki-device -- --serial /dev/ttyACM0 clock
   ```

   Expected: `rate 8000xxx.x Hz (+N.NN ppm), max residual M ticks`. The rate
   is within about +-100 ppm of 8 MHz (the 8 MHz crystal's tolerance;
   +-800 Hz); the residual is a few hundred ticks or less (8 ticks = 1 us;
   USB full-speed polling adds up to ~1 ms of jitter per round trip, which
   the RTT filter mostly removes). Report the line in bean blt-wqu8.

4. Call an endpoint by name (needs the schema file for the device's hash):

   ```sh
   cargo run -p kiseki-proto --features std --bin ks-schema-dump      # writes schema-out/
   cargo run -p kiseki-device -- --serial /dev/ttyACM0 call kiseki/clock
   cargo run -p kiseki-device -- --serial /dev/ttyACM0 call kiseki/pin/toggle '{"pin":0,"tick":0}'
   ```

   Expected: `{"tick":<number>}`, and for the toggle a wire error
   `UnknownKey` on a default image (no host pins: the endpoint is compiled
   out), `{"Err":"InPast"}` on one built with
   `spare-pins "IO.1"` (tick 0 is in the past). Scheduled-toggle and step tests:
   the hwtest beans.

Without hardware, the same host path (serial port, stream framing) runs
against the simulator on a pty:

```sh
cargo run -p kiseki-sim --features serial -- --pty      # prints e.g. /dev/pts/7
cargo run -p kiseki-device -- --serial /dev/pts/7 identify # in another terminal
```

### Troubleshooting

* **No `/dev/ttyACM*`, nothing in `dmesg`**: charge-only cable, or the
  firmware is not running (LED not blinking: check the bootloader offset and
  that the image was flashed at `0x0800_2000`). With a probe, look for
  `USB configured` in the defmt log; if it never appears, USB enumeration
  failed (pins, 48 MHz clock: a panic "USB clock should be 48Mhz" means
  HSI48 is not selected).
* **Board does not boot after using a debug probe** (LED dark, no USB):
  a `probe-rs attach` killed by a signal leaves the DEMCR vector catch
  armed (reads 0x401), and the next reset halts the core at the
  bootloader's reset vector. Clear it with
  `probe-rs write b32 0xE000EDFC 0` (with the probe attached), or power
  cycle the board (DEMCR resets on power-on only).
* **`dmesg` shows "device descriptor read error"**: USB clock or pins wrong,
  or a marginal cable/hub; try a direct port.
* **LED does not blink after an SD-card flash**: the image was linked
  for another offset (`bootloader`), or the board's chip has a
  different flash size (see above).
* **`Permission denied` on `/dev/ttyACM0`**: add yourself to the `dialout`
  (Debian/Ubuntu) or `uucp` (Arch) group and log in again.
* **Timeouts right after plugging in**: ModemManager may probe new ACM
  devices for a few seconds (it sends AT commands; the framing drops them as
  bad frames). Wait, or stop/mask ModemManager.
* **`schema hash mismatch`**: the firmware was built from a different
  `kiseki-proto` than the host. Rebuild and reflash the firmware from this
  tree.
* **`protocol version mismatch`**: same cause as above.
* **`clock` rate far from 8 MHz** (e.g. 7.98 or 16 MHz): the timer clock is
  not 64 MHz; the boot log line `device tick ... (timer clock ... Hz)` shows
  what TIM2 runs from.
