# 6. Step output and drivers

The evaluator produces, for every motor and every motion tick, a signed count
of whole microsteps. This chapter covers how the firmware turns those counts
into STEP and DIR signals, how the stepper drivers are enabled and
configured, and what is in progress.

References: [`docs/motion.md`](../motion.md) "Step output and the step-rate
limit"; [`docs/tmc2209.md`](../tmc2209.md) for every driver fact with its
datasheet page.

## Burst output

On `main` every firmware image emits a tick's steps as a **burst** at the
start of that tick. Pulses are not spread across the tick, so step timing has
up to one motion tick (50 us) of jitter.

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

The cost of a burst is therefore the *largest* count of any motor, not the
sum, whatever the number of motors.

### Pulse rules

| quantity | value | constant |
|---|---|---|
| STEP active time | at least 250 ns | `STEP_HIGH_NS` |
| STEP inactive time | at least 250 ns | `STEP_LOW_NS` |
| DIR change to first STEP edge | at least 250 ns | `DIR_SETUP_NS` |

Each wait is timed on TIM2 from a read taken after the pin write, so every
high and low time is at least the stated value. The TMC2209 needs about
100 ns for each (datasheet Rev. 1.09 p. 63); 250 ns leaves margin for series
resistors, input capacitance and slew. A slot takes roughly 1.1 us on the
G0B1 by instruction count. Pulse widths have not been measured on a logic
analyser (hardware tests 13 and 69).

### The step limit

A motor may take at most `board::MAX_STEPS_PER_TICK` steps in one tick. The
build derives it from the chip, the number of GPIO ports that carry STEP
pins and, on the G0, the number of driven motors (`step::max_steps_per_tick`):

| build | STEP ports | steps per tick | steps per second per motor |
|---|---|---|---|
| STM32G0B1, SKR Mini E3 V3.0 (4 motors) | 1 | 1 (floor) | 20 000 |
| STM32G0B1, EBB36 (1 motor) | 1 | 6 | 120 000 |
| STM32H723 (Octopus V1.1) | 4 | 16 | 320 000 |

A G0 board with STEP pins on more than one port is refused at build time.
The G0 figures come from the burst cost model `step::G0_BURST_COST`
(`docs/motion.md` "Burst cost model"): per-tick and per-motor terms fitted
to two measured bench points, the `emit`, slot, DIR and run terms counted
from the release build's instructions (with a 25 % margin), every driven
motor at the limit; a single tick must fit 7/8 of the period and a
catch-up tick (two samples per motor) 3/2 of it. One motor fits 6; with
two or more motors stepping in the same tick no step fits, so the limit
is the floor 1. PROPOSED until hardware test #73's sweep measures them. The H7 figure is an unmeasured upper-end estimate. The device reports the limit in
`Capabilities::max_steps_per_tick` and the host plans just below it. A sample
above the limit is still emitted in full, so the pins carry the evaluator's
count, and then the motor raises `Late` (`StopMotion`,
`detail` = the step count).

**History.** The G0 limit was 25 (an estimate); four motors at 25 steps
per tick cost more than the tick period and the overrun monitor stopped
motion at once (bench profile `c`; bean ksk-afus), so it now comes from the
cost model. A first model (two fitted terms, slot and DIR estimated, no
`emit` term, catch-up not modelled) gave 5 for the SKR and 20 for the
EBB36; the review showed it left out the fixed cost of `emit` and that a
catch-up tick emitted once per motor and sample. Since then the burst
`step` merges a motor's second sample of a catch-up tick into the same
burst when the direction is the same (`step::merges`).

### Where the code is

| what | where |
|---|---|
| pulse generation, slot words, limits, cost model (host-tested) | [`fw/kiseki-fw-support/src/step.rs`](../../fw/kiseki-fw-support/src/step.rs): `emit`, `pulse_run_one`, `plan`, `max_steps_per_tick`, `SlotCost` |
| board glue | [`fw/kiseki-fw-stm32/src/hal.rs`](../../fw/kiseki-fw-stm32/src/hal.rs): `BoardHal::emit_pending`, `impl StepOutput for BoardHal` |
| the trait | [`crates/kiseki-fw-core/src/lib.rs`](../../crates/kiseki-fw-core/src/lib.rs): `StepOutput` |
| the call site | `crates/kiseki-fw-core/src/motion.rs`: `step_out`, `MotionCore::fast_path` |

## In progress: precisely timed steps

> **In progress, not on `main` as firmware behaviour.** A separate branch is
> replacing burst output with steps placed at their proper instants inside
> each motion tick. The design is
> [`docs/step-timing-proposal.md`](../step-timing-proposal.md); the mechanism
> has changed since that document was written and is not described here.

Since 2026-11-29 the G0 firmware has an experimental timed build
(`KISEKI_STEP_OUTPUT=timed`: per-motor step intervals played by the TIM2
compare interrupt, motion tick 5 kHz since 2026-11-30, handler
hand-shaped for the Cortex-M0+); see `docs/motion.md` "Timed step
output" and `fw/README.md`. Earlier pieces: the hooks in fw-core's
`StepOutput` trait (`step_lead`, `step_timed`, `discard_steps`), a placement
library in `fw/kiseki-fw-support/src/step_time.rs`, a simulator back end
(`crates/kiseki-sim/src/timed.rs`) and a benchmark crate
(`fw/step-time-bench`). No firmware image calls them: `BoardHal` keeps the
trait's default `step_lead` of 0, which selects the burst path. Positions, step counts and the
evaluator are unaffected by the choice of back end.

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

`KISEKI_UNUSED_MOTORS` makes named steppers inert at build time: the motor
keeps its index, its ENABLE is held inactive, the device reports it in
`Capabilities::unavailable_motors` and refuses every request to it.

## TMC2209 configuration

The split follows the rest of the system: the device moves bytes, the host
knows what they mean.

```mermaid
sequenceDiagram
    participant H as Host: tmc2209::setup
    participant L as Device: link core
    participant B as Device: bus task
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
transaction takes milliseconds, so it is not done inside request handling:
the link core records a job, a thread-mode task takes it
(`LinkCtx::take_driver_job`), runs the UART exchange without holding
anything, and hands back the result (`finish_driver_job`), which sends the
reply. One job at a time. The datagram codec with its CRC is
`kiseki_fw_core::tmc_uart`, shared by the firmware and the simulator.

Two kinds of bus exist:

| bus | boards | code |
|---|---|---|
| a shared UART for all drivers, addressed | SKR Mini E3 V3.0 (USART4, shared line through resistors), EBB36 (USART2 half duplex on one pin) | `driver_bus.rs` |
| one single-wire line per driver socket, driven by a software UART at 115200 baud | Octopus V1.1 (the module in each socket is a config fact) | `socket_bus.rs`, `kiseki_fw_support::sw_uart` |

A socket's driver is unknown to the firmware until the host attaches a module
(`kiseki/driver/attach`). The software UART masks interrupts for a bounded
window, so a socket job is accepted only while nothing timed is running
(`socket_quiet`: no stream, no stop group, no scheduled pin toggle).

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
it, start a stream on it or put it in a stop group. Register writes and the
configured flag are refused while the motor is enabled or moving.

The reason: the power-up current of a TMC2209 on these boards is undefined
(the reference pin is unconnected on the SKR Mini), so a driver must not be
energised before the host has set its current. Plain STEP/DIR drivers
without a bus are not gated.

The drivers answer on the UART only when the motor supply is on. On USB
power alone, driver setup fails with no reply.

**Known gap.** If the motor supply dips while the MCU stays up, the driver
resets to its defaults but the device still believes it is configured. Only a
host status read notices (the `reset` flag in GSTAT); nothing polls it yet
(bean blt-svab).

## Invariants

| invariant | why |
|---|---|
| the pins always carry exactly the evaluator's step count | the host's mirror is the position; a dropped step would be a silent error |
| DIR changes only at the start of a burst, with setup time | driver timing rules |
| a sample above the step limit faults after being emitted | bounded tick cost without losing position |
| drivers start released and are enabled only on request | the device never energises a motor on its own |
| a bus-configurable driver cannot be enabled before it is configured | undefined power-up current |
| a slow bus transaction never runs inside request handling or the motion interrupt | it would stall the link or the tick |
