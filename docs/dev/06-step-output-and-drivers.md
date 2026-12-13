# 6. Step output and drivers

For every motor and every motion tick, the evaluator produces a signed
count of whole microsteps. This chapter covers how the firmware turns
those counts into STEP and DIR signals, and how the stepper drivers are
enabled and configured.

References: "Step output and the step-rate limit" in
[`docs/motion.md`](../motion.md), and [`docs/tmc2209.md`](../tmc2209.md)
for every driver fact with its datasheet page.

## Burst output

The firmware emits a tick's steps as a **burst** at the start of that
tick. Pulses are not spread across the tick. Step timing therefore has up
to one motion tick of jitter (100 µs at 10 kHz, 50 µs at 20 kHz), and
within a burst the steps follow each other about 1 µs apart.

```mermaid
flowchart LR
    A["evaluator sample<br/>per motor"]:::device --> B["StepOutput::step<br/>buffer the count"]:::device
    B --> C["flush_steps,<br/>once per tick"]:::device
    C --> D["set changed DIR pins,<br/>wait setup time"]:::device
    D --> E["step slots:<br/>all motors in parallel"]:::device
```

1. fw-core hands each sample to `StepOutput::step(motor, steps)`. The board
   code (`hal.rs` `BoardHal`) buffers it.
2. After every motor's sample, fw-core calls `StepOutput::flush_steps` once.
   `BoardHal::emit_pending` runs `kiseki_fw_support::step::emit`.
3. Every DIR pin whose direction changes is written, followed by one setup
   wait.
4. Then **step slots**. In slot `k` every motor with more than `k` steps left
   pulses. All STEP pins on one GPIO port switch in a single register write
   (BSRR): active, wait, inactive, wait.

The cost of a burst therefore depends on the *largest* step count of any
motor, not on the sum over the motors.

### Pulse rules

| quantity | value | constant |
|---|---|---|
| STEP active time | at least 250 ns | `STEP_HIGH_NS` |
| STEP inactive time | at least 250 ns | `STEP_LOW_NS` |
| DIR change to first STEP edge | at least 250 ns | `DIR_SETUP_NS` |

Each wait is timed on TIM2 from a read taken after the pin write, so every
high and low time is at least the stated value. The TMC2209 needs about
100 ns for each (datasheet Rev. 1.09 p. 63). The extra margin allows for
series resistors, input capacitance and slew. Pulse widths have not been
measured with a logic analyser yet.

### The step limit

A motor may take at most `board::MAX_STEPS_PER_TICK` steps in one tick. The
build derives it from the chip, the number of GPIO ports that carry STEP
pins and, on the G0, the number of driven motors
(`step::max_steps_per_tick`):

| build | motion tick | STEP ports | driven motors | steps per tick | steps per second per motor |
|---|---|---|---|---|---|
| STM32G0B1, SKR Mini E3 V3.0 | 10 kHz | 1 | 4 | 12 | 120 000 |
| STM32G0B1, EBB36 | 10 kHz | 1 | 1 | 25 | 250 000 |
| STM32H723 (Octopus V1.1) | 20 kHz | 4 | 8 | 16 | 320 000 |

A G0 board with STEP pins on more than one port is refused at build time.

The G0 figures come from a cost model of the burst tick that was fitted to
bench measurements (`step::G0_BURST_COST`; "Burst cost model" in
`docs/motion.md`). The limit keeps the modelled tick at or below 3/4 of
the period, and a catch-up tick within 3/2 of it. The H723 figure is an
estimate.

The device reports the limit in `Capabilities::max_steps_per_tick`, and
the host plans just below it. A sample above the limit is still emitted in
full, so the pins always carry the evaluator's count. The motor then
raises the fault `Late`.

A tick that runs late has to catch up, which means two samples per motor
in one tick. A second sample in the same direction is merged into the same
burst. A second sample in the other direction goes into a second burst. A
catch-up tick is therefore at most two bursts, however many motors
reverse.

### Where the code is

| what | where |
|---|---|
| pulse generation, slot words, limits, cost model (host-tested) | [`fw/kiseki-fw-support/src/step.rs`](../../fw/kiseki-fw-support/src/step.rs): `emit`, `pulse_run_one`, `plan`, `max_steps_per_tick`, `SlotCost` |
| board glue | [`fw/kiseki-fw-stm32/src/hal.rs`](../../fw/kiseki-fw-stm32/src/hal.rs): `BoardHal::emit_pending`, `impl StepOutput for BoardHal` |
| the trait | [`crates/kiseki-fw-core/src/lib.rs`](../../crates/kiseki-fw-core/src/lib.rs): `StepOutput` |
| the call site | `crates/kiseki-fw-core/src/motion.rs`: `step_out`, `MotionCore::fast_path` |

## Precisely timed steps

Two build options place steps at their proper instants inside each motion
tick instead of in a burst. The design is
[`docs/step-timing-proposal.md`](../step-timing-proposal.md).

On the STM32H7, `firmware { step-output "precise-dma" }` plays per-port
rings of BSRR words through timer-paced DMA, one word per microsecond,
behind a hardware dead-man gate. [Chapter 6a](06a-dma-step-output.md)
explains how it works. The Sovol Zero's config uses it; it has run on the
Zero's main board only.

The G0 firmware has an experimental timed build
(`firmware { step-output "precise-interrupt" }`). It plays per-motor step intervals
from a TIM2 compare interrupt and uses a 5 kHz motion tick. It has been
measured on a bench and has never driven a motor. See
"Precise-interrupt step output" in `docs/motion.md` and `fw/README.md`.

The pieces are the timing hooks in fw-core's `StepOutput` trait, a
placement library (`fw/kiseki-fw-support/src/step_interval.rs`), a
simulator back end (`crates/kiseki-sim/src/timed.rs`) and a benchmark
crate (`fw/step-time-bench`). Positions, step counts and the evaluator do
not depend on which back end is used.

## Enable handling

Every driver starts **released**: the ENABLE pins are driven inactive by the
first instructions of `main` and stay so until the host asks.

* `kiseki/motor/enable` is the only way to energise a driver
  (`StepOutput::set_enabled`).
* A stream start on a released motor is refused (`MotorDisabled`).
* A halt and a `StopMotion` fault keep drivers enabled, so a Z axis keeps
  holding. A `Shutdown` fault, the host-loss timeout, a panic and the reboot
  into the bootloader release them.
* The firmware has no enable-to-first-step delay. The host waits
  `kiseki_host::tmc2209::ENABLE_SETTLE` (130 ms) after an enable before the
  first step.

The firmware option `unused-motors` makes named steppers inert at build
time: the motor keeps its index, its ENABLE is held inactive, the device reports it in
`Capabilities::unavailable_motors` and refuses every request to it.

## TMC2209 configuration

As elsewhere in the system, the device moves bytes and the host knows what
they mean.

```mermaid
sequenceDiagram
    participant H as Host: tmc2209::setup
    participant L as Device: link core
    participant B as Device: driver task
    participant T as TMC2209
    H->>L: kiseki/driver/reg (write GCONF)
    L->>B: driver job
    B->>T: UART datagram
    T-->>B: echo, reply
    B->>L: finish job
    L-->>H: result
    Note over H,L: ... more registers, then verify
    H->>L: kiseki/driver/configured
    L-->>H: Ok: motor may now be enabled
```

**Device side.** `kiseki/driver/reg` reads or writes one register. The bus
transaction takes milliseconds, so it does not run inside request
handling. The link core records a job, the one driver task takes it
(`LinkCtx::take_driver_job`, `fw/kiseki-fw-stm32/src/drivers.rs`), runs
the exchange on the transport the build-time driver table gives the motor
(`board::DRIVER_ROUTE`: the UART bus, the motor's line or the SPI bus),
and hands back the result (`finish_driver_job`), which sends the reply.
One job runs at a time, whatever the mix of transports in the image; a
transport no entry uses is not built. The datagram codec with its CRC is
`kiseki_fw_core::tmc_uart`, shared by the firmware and the simulator.

Three kinds of bus exist:

| bus | boards | code |
|---|---|---|
| a shared UART for all drivers, addressed | SKR Mini E3 V3.0 (USART4, shared line through resistors), EBB36 (USART2 half duplex on one pin) | `driver_bus.rs` |
| one single-wire line per driver socket at 115200 baud, moved by timer-paced DMA (TIM7 + DMA2 writing BSRR, TIM6 + DMA2 sampling IDR at 16x) and decoded afterwards; STM32H7 (H723, H750). STM32F103: one line, on PA12, TIM1 at the bit rate with DMA1 channels 6 (BSRR) and 2 (IDR, one sample per bit), the receiver re-synchronised on TIM1_ETR | Octopus V1.1 H723, Manta M8P V2.0 (the module in each socket is a config fact); Sovol Zero main board (a soldered TMC2209 on its own line PA6, board facts); Sovol Zero toolhead (its extruder's TMC2209 on PA12) | `socket_bus.rs`, `socket_bus_f1.rs`, `kiseki_fw_support::sw_uart` |
| SPI (TMC5160), one chip select per driver: a soldered `cs=` or a socket module's comm pin, push-pull high from boot | Octopus and Manta sockets with a `tmc5160` module, Sovol Zero main board X/Y; only when the config declares the bus | `driver_spi.rs`, `kiseki_fw_support::soft_spi` ([tmc5160.md](../tmc5160.md)) |

A socket's module is a build fact (the image's driver table, from the
printer config's `socket-modules`; `docs/driver-table-proposal.md`): like
a soldered driver, its motor is gated from boot until configured, and
bring-up sets up every driver alike (there is no attach). A module fitted
where the config says `plain` or nothing has no entry: never addressed,
ungated, current from VREF. The comm pin of a
socket without a module is an input with pull-up from boot. Nothing is masked and nothing runs in an
interrupt for the line (two timer starts excepted), so a socket job follows
the board-bus rules: reads at any time (during motion, homing, probing),
writes refused while that motor moves (on an enabled idle motor only to the
retune registers). The transmit phase
holds thread mode (460 us for a read); the reply is captured while the
task awaits. Design and numbers: `docs/tmc2209.md` "Socket lines".

**Host side.** `kiseki_host::tmc2209::setup` validates the settings, reads
the driver's version and status, writes GCONF, CHOPCONF, IHOLD_IRUN and
TPOWERDOWN, checks the write counter (IFCNT) advanced by the number of writes,
reads the registers back, checks the status flags, and only then marks the
motor configured. Current is computed from physical units
(`current_setting`): of the two sense-voltage ranges it picks the setting
closest to the requested RMS current without exceeding it.

### The configuration gate

After every boot a motor whose driver has a register bus is **unconfigured**.
Until `kiseki/driver/configured` marks it configured, which the device
accepts only after a successful register write, the device refuses to enable
it, start a stream on it or put it in a stop group. Register writes are
refused while the motor moves; on an enabled motor at standstill only the
retune registers (current, chopper, StallGuard: GCONF, GSTAT, IHOLD_IRUN,
TPOWERDOWN, TPWMTHRS, TCOOLTHRS, SGTHRS, COOLCONF, CHOPCONF, PWMCONF) may
be written, and the motor stays configured (user decision 2026-12-06). The
configured flag is refused while the motor is enabled or moving.
`kiseki_host::tmc2209::retune` uses this to change the current and the
chopper without a release (sensorless homing): only the registers that
differ, ordered so that no coil current between two writes exceeds the
higher of the old and the new current, with IFCNT read after every write
and the sequence stopped at the first lost one; a failure after a write
marks the motor unconfigured, which releases it (`docs/tmc2209.md`
"Changing the drive of an enabled motor").

The gate exists because the power-up current of a TMC2209 on these boards
is undefined (the reference pin is unconnected on the SKR Mini). A driver
must not be energised before the host has set its current. Plain STEP/DIR drivers
without a bus are not gated.

The drivers answer on the UART only when the motor supply is on. On USB
power alone, driver setup fails with no reply.

**Known gap.** If the motor supply dips while the MCU stays up, the driver
resets to its defaults but the device still believes it is configured. Only a
host status read notices, through the `reset` flag in GSTAT, and nothing
polls it yet.

## Invariants

| invariant | why |
|---|---|
| the pins always carry exactly the evaluator's step count | the host's mirror is the position; a dropped step would be a silent error |
| DIR changes only at the start of a burst, with setup time | driver timing rules |
| a sample above the step limit faults after being emitted | bounded tick cost without losing position |
| drivers start released and are enabled only on request | the device never energises a motor on its own |
| a bus-configurable driver cannot be enabled before it is configured | undefined power-up current |
| a slow bus transaction never runs inside request handling or the motion interrupt | it would stall the link or the tick |
