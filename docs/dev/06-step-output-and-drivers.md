# 6. Step output and drivers

For every motor and every motion tick, the evaluator produces a signed
count of whole microsteps. This chapter explains how the firmware turns
those counts into STEP and DIR signals, how many steps a motor may take
in one tick, and how the stepper drivers are enabled and configured.
Read [chapter 4](04-motion.md) and [chapter 5](05-firmware-architecture.md)
first.

The references are "Step output and the step-rate limit" and the
sections after it in [`docs/motion.md`](../motion.md) for the rules of
each output, [`docs/tmc2209.md`](../tmc2209.md) and
[`docs/tmc5160.md`](../tmc5160.md) for every driver fact with its
datasheet page, and [`fw/README.md`](../../fw/README.md) for per-board
notes and image sizes.

## Four step outputs

The firmware has four ways to put steps on the pins. An image is built
with one of them, chosen by the device's
`firmware { step-output "..." }` node; the default is `burst`.

| output | chips | motion tick | how the steps reach the pins | state |
|---|---|---|---|---|
| `burst` | STM32G0, STM32F103, STM32H7, RP2040 | 10 kHz (G0, F103, RP2040), 20 kHz (H7) | the motion interrupt writes all of a tick's steps at the start of the tick | tested (RP2040: built) |
| `precise-ring` | STM32G0, STM32H7, STM32F4, GD32F425 and STM32F103 | 5 kHz (G0, F103), 10 kHz (H7, F4) | the motion tick merges every motor's steps into one ring of timed events, which a timer compare interrupt plays | built, experimental |
| `precise-dma` | STM32H7 | 20 kHz | the motion tick writes pin changes into rings in RAM; a timer-paced DMA copies one word per microsecond to each GPIO port | tested on the H750, built on the H723 |
| `precise-pio` | RP2040 (at most four steppers) | 10 kHz | the motion tick encodes each sample into run words for one PIO state machine per motor, which plays STEP and DIR | built; tested on the bare board, not with motors |

The three *precise* outputs place each step at its proper instant inside
the tick. `burst` places all of a tick's steps at the tick's start, so a
step can be up to one motion tick early or late against its ideal time.
`precise-ring` is an experimental option: its cost model is partly
estimated, the firmware says so in its boot log, and it has not yet been
tested on a printer. The state column uses the
words of [chapter 12](12-status.md).

The build refuses an output on a chip that does not have it, and a
precise output on an image with no driven motor. The STM32G0 cannot have
`precise-dma` because its DMA cannot reach the GPIO ports (RM0444 Rev 6
pp. 58-59).

The Sovol Zero's main board runs `precise-dma`
(`configs/printers/sovol-zero.kdl`). The other printer configs use
`burst`, except one variant of the Trident's config that uses
`precise-ring` with motor groups
(`configs/printers/trident-manta-ebb36-precise-ring.kdl`).

### What the outputs share

Whatever the output, the pins carry exactly the evaluator's count. The
host's mirror is the position, so a dropped step would be a silent
error. Positions, step counts and the evaluator do not depend on which
output an image has.

The outputs plug into fw-core through the `StepOutput` trait
(`crates/kiseki-fw-core/src/lib.rs`):

* `burst` takes each sample through `step` and emits the tick's steps in
  `flush_steps`.
* A precise output returns a non-zero `step_lead`: the time by which
  fw-core evaluates each sample *before* its instant, so the output can
  place the sample's steps inside the sample's own window. fw-core then
  hands each sample to `step_timed`, with the evaluator, whose chord
  gives the step times. All three precise outputs use a lead of two
  motion ticks.
* An ordinary stop (a halt, a triggered stop, the end of a host session,
  a `StopMotion` fault) lets the steps already handed over play out, so
  the reported position never leads the motor. A lock-out or a
  `Shutdown` fault calls `discard_steps`, which drops what has not
  reached the pins.

## Burst output

The burst output emits a tick's steps at the start of that tick. Pulses
are not spread across the tick, so step timing has up to one motion tick
of jitter: 100 µs at 10 kHz, 50 µs at 20 kHz. Within a burst on the G0,
the steps of one motor follow each other about 1 µs apart.

```mermaid
flowchart LR
    A["evaluator sample<br/>per motor"]:::device --> B["StepOutput::step<br/>buffer the count"]:::device
    B --> C["flush_steps,<br/>once per tick"]:::device
    C --> D["set changed DIR pins,<br/>wait setup time"]:::device
    D --> E["step slots:<br/>all motors in parallel"]:::device
```

1. fw-core hands each sample to `StepOutput::step(motor, steps)`. The
   board code (`BoardHal` in `hal.rs`) buffers it.
2. After every motor's sample, fw-core calls `StepOutput::flush_steps`
   once. `BoardHal::emit_pending` runs `kiseki_fw_support::step::emit`.
3. Every DIR pin whose direction changes is written, followed by one
   setup wait.
4. Then come the *step slots*. In slot `k`, every motor with more than
   `k` steps left pulses. All STEP pins on one GPIO port switch in a
   single write to the port's BSRR register: active, wait, inactive,
   wait.

A burst therefore costs as much as the *largest* step count of any
motor, not the sum over the motors.

`emit` stores `PortWords` (the STM32's BSRR words, one per port) through
`StepIo::write_port`. `emit_sio` is the same algorithm for a chip with one
30-pin GPIO bank (the RP2040's SIO): `SioWords` (a set and a clear mask)
stored through `BankIo::write_bank`, which has no default, so an
`emit_sio` call cannot be paired with a board that has no bank store. It
waits through `StepIo::wait`, whose default is the counter loop; a board
with a cycle-counted loop overrides it. Only the STM32 images use `emit`;
the RP2040 image (SKR Pico) uses `emit_sio` with its cycle-counted wait
(`fw/kiseki-fw-rp/src/stepper.rs`).

On a board whose STEP pins are on several ports, each slot writes one
word per port with a pulse in it. On the H7, stores to the GPIO ports are
posted, so `chip::settle_gpio` reads the last port's output register back
and executes a DSB before the wait starts. The STM32 chips build burst
output on up to `step::PORTS` STEP ports (a board whose limit comes out
0 is refused); one port takes a separate, faster loop. The RP2040 writes
its one SIO bank.

### Pulse rules

| quantity | value | constant |
|---|---|---|
| STEP active time | at least 250 ns | `STEP_HIGH_NS` |
| STEP inactive time | at least 250 ns | `STEP_LOW_NS` |
| DIR change to first STEP edge | at least 250 ns | `DIR_SETUP_NS` |

Each wait is timed on TIM2 from a counter read taken after the pin write
has reached the pins, so every high and low time is at least the stated
value. The RP2040 has no counter fine enough (its device tick is 1 MHz):
it waits 11 passes of a `subs`/`bne` loop from SRAM, at least 32 cycles
or 256 ns at 125 MHz by the Cortex-M0+ cycle counts, and
`fw/check-rp-ram.sh` checks the loop's instructions in the image
(`docs/rp2040.md` "Step pulse timing"). The TMC2209 needs about 100 ns for each (datasheet Rev. 1.09
p. 63). The margin covers series resistors, input capacitance and slew.

### Catch-up

A tick that runs late has to catch up, which means two samples per motor
in one tick; fw-core runs at most two (`CATCH_UP`). A second sample in
the same direction is merged into the same burst. A second sample in the
other direction goes into a second burst. A catch-up tick is therefore at
most two bursts, however many motors reverse. Per motor, the order is
kept and each DIR change precedes its steps.

## The step limit

A motor may take at most `board::MAX_STEPS_PER_TICK` steps in one motion
tick. The build computes it from a cost model of the chosen output, the
chip, the number of driven motors and the GPIO ports their pins are on.
The device reports it as `Capabilities::max_steps_per_tick`, and the host
plans every motor just below it ([chapter 4](04-motion.md)). A sample
above the limit is still emitted in full, so the pins carry the
evaluator's count. The motor then raises the fault `Late`.

| output | board | motion tick | steps per tick | steps per second per motor |
|---|---|---|---|---|
| `burst` | SKR Mini E3 V3.0 (four motors, one STEP port) | 10 kHz | 12 | 120 000 |
| `burst` | EBB36 (one motor) | 10 kHz | 25 | 250 000 |
| `burst` | Sovol SV08 main board (STM32F103VE, six motors, four STEP ports) | 10 kHz | 2 (estimate) | 20 000 |
| `burst` | Sovol Zero main board (three STEP ports) | 20 kHz | 17 | 340 000 |
| `burst` | Octopus V1.1 H723 (four STEP ports) | 20 kHz | 16 | 320 000 |
| `burst` | SKR Pico V1.0 (RP2040, four motors) | 10 kHz | 25 | 250 000 |
| `precise-ring` | SKR Mini E3 V3.0 | 5 kHz | 5 | 25 000 |
| `precise-ring` | EBB36 | 5 kHz | 26 | 130 000 |
| `precise-ring` | Sovol Zero main board | 10 kHz | 14 | 140 000 |
| `precise-ring` | Octopus H723, eight motors | 10 kHz | 1 | 10 000 |
| `precise-ring` | Octopus F446, eight motors (estimate) | 10 kHz | 1 | 10 000 |
| `precise-ring` | Sovol SV06 ACE main board (GD32F425, four motors; estimate) | 10 kHz | 4 | 40 000 |
| `precise-ring` | Sovol SV08 main board (STM32F103VE, six motors, four STEP ports; estimate) | 5 kHz | 2 | 10 000 |
| `precise-dma` | Sovol Zero main board | 20 kHz | 21 | 420 000 |
| `precise-dma` | a board with every motor's DIR on its STEP's port | 20 kHz | 24 | 480 000 |

The models and their limits:

* **`burst` on the G0** (`step::G0_BURST_COST`) is fitted to bench
  measurements on the SKR ("Burst cost model (G0)" in `docs/motion.md`).
  The limit keeps the modelled tick within 3/4 of the period and a
  catch-up tick within 3/2 of it. The F103 uses the same terms
  (`step::F1_BURST_COST`) at the same 10 kHz, unmeasured on the F103. On
  several STEP ports each slot costs an estimated `slot_port` device
  ticks more per port beyond the first (`BurstCost::at_ports`; "Several
  GPIO ports" in `docs/motion.md`): 10 on the G0, 2 on the F103, whose
  loop stores every port by constant index and times its waits on TIM2's
  low 16 bits; the F103's one-port slot is 12 by count. The SV08 main
  board's six motors on four ports get 2 steps per tick (an estimate).
* **`burst` on the H7** (`step::H7_SLOT_COST`) is an estimate of the slot
  loop's cost per STEP port, kept within 35 µs of the 50 µs tick: 20
  steps per tick with one port, 19 with two, 17 with three, 16 with four.
  Until the loop is measured these limits may only go down.
* **`burst` on the RP2040** (`step::RP2040_BURST_COST`) is fitted
  to a bench sweep on the SKR Pico, except `plan`, `run` and `dir`, which
  stay estimates ("Burst cost model" in `docs/rp2040.md`). Its limit is
  25 for one to four motors, the cap of every build
  (`step::MAX_STEPS_PER_TICK`; `step::rp2040_max_steps_per_tick`, the simulator's limit too).
* **`precise-ring`** (`step_event_ring::g0_ring`, `h7_ring`, `f4_ring`
  and `f1_ring`: one `RingFamily` per chip family) adds the merge in the
  motion tick and the player's events. Its costs are mostly estimates; on
  the H7 the cost of an event and of the fill was measured on the H750;
  the F4's are all estimates, the G0's scaled by the core clock; the
  F103's are the G0's with the cost of its split counter added. The SV08
  main board's Z group joined gets 7 on the F103 (burst: 8).
* **`precise-dma`** (`step_ring::h7_dma`) is the lowest of three rules,
  explained in [chapter 6a](06a-dma-step-output.md#limits).

The step limit is per motor. The firmware has no budget for all motors
together in one tick.

## Precisely timed steps

The precise outputs share one front end. fw-core evaluates each sample
two motion ticks early and hands it over with `step_timed`.
`step_interval::Filler::entry` turns the sample into an *entry*: the
device tick of the first step, the interval between steps (both with a
16-bit fraction), the end of the sample's window and the signed count. An
entry costs the same whatever the count. What the output does with the
entries differs; `precise-pio` encodes them into PIO run words
([rp2040.md](../rp2040.md)).

### `precise-ring`

The motion tick stages each sample's entry and, at the end of the tick,
merges every motor's entries in time order into one ring of 256 events
(128 on the F103; `step_event_ring::Merger`). An event is a ready-made BSRR word per STEP
port with the device tick at which to write it. A STEP event pulses every
motor due within the group window (0.5 µs) whose least period and DIR
setup have passed; a DIR change is an event of its own. The step event
interrupt (TIM2 compare, level 0) does almost nothing but play events: it
waits for the event's tick, writes the set words, holds them high, writes
the reset words, and plays the next event in the same run when it is
within 2 µs.

When a tick has more steps than its event budget, the group window
widens to the tick's period divided by the budget, so that steps of
different motors share events and some arrive early. On the G0, a
200 µs tick over a budget of 28 events, that is up to about 7 µs. Steps
of one motor are never merged. Steps the merger cannot place (a
full ring, a third sample of a motor in one tick) latch `InternalError`.

An event carries one word per STEP port (up to five). What differs by
chip family is in `chip/<family>.rs`: the family model
(`RING_FAMILY`: costs, motion tick, run cap, counter width, ring size),
the counter and compare it plays on, the barrier after the stop's NVIC
mask, and the interrupt priorities. On the H7 the ring, the player and
its statistics live in the DTCM; on the F4 and the GD32F425 the code
runs from flash as burst does. The F103 has no 32-bit timer: its player
reads the whole device clock (TIM2 cascaded into TIM3) once per entry and
only TIM2's 16 bits inside a run, and its compare is 16 bits wide, armed
at most three motion ticks ahead (`docs/motion.md` "Counter width"). The code is
`fw/kiseki-fw-stm32/src/precise_ring.rs` and
`fw/kiseki-fw-support/src/step_event_ring.rs`.
"Precise-ring step output" in `docs/motion.md` has the rules.

**Motor groups.** An image of any step output may be built with *motor
groups*: motors that always take identical steps, such as the three Z
motors of a gantry. While the host has a group joined, the output plans
one schedule for it, not one per motor. With `precise-ring`, and with
`burst` on the G0 and the F103, the step limit then rises. Each grouping
(which groups are joined) has its own
limit, computed at build time; the `Late` check follows the grouping in
force. The motion interrupt applies a join or split only with every
motor idle. The rules of each output are in `docs/motion.md` ("Motor
groups on burst", "Motor groups on precise-ring"), in
[chapter 6a](06a-dma-step-output.md#motor-groups) and in
[rp2040.md](../rp2040.md) ("Precise step output").

### `precise-dma`

On the STM32H7, `precise-dma` writes each step into per-port rings of
BSRR words, which timer-paced DMA plays at one word per microsecond
behind a hardware dead-man gate. Nothing runs in an interrupt at step
time. [Chapter 6a](06a-dma-step-output.md) explains it.

### Stops in `precise-ring`

The safe-level paths (panic, hard fault, an overrun guard trip, a refused
tick, the motion stall supervisor, bootloader entry) first stop the step
event interrupt until reset, then force the STEP pins low, so no event
can raise STEP again. `MotionStalled` can be cleared, but the step event
interrupt stays stopped. The first tick afterwards that has steps to play
drops them and latches `InternalError`, so a motion stall on such an
image needs a reset before the next move.

### Where the code is

| what | where |
|---|---|
| the trait and its call sites | `crates/kiseki-fw-core/src/lib.rs` `StepOutput`; `crates/kiseki-fw-core/src/motion.rs` `step_out`, `MotionCore::fast_path` |
| board glue for every output | [`fw/kiseki-fw-stm32/src/hal.rs`](../../fw/kiseki-fw-stm32/src/hal.rs): `BoardHal::emit_pending`, `impl StepOutput for BoardHal`; the RP2040's `burst`: [`fw/kiseki-fw-rp/src/stepper.rs`](../../fw/kiseki-fw-rp/src/stepper.rs) |
| `burst`: pulse generation, slot words, limits, cost models | [`fw/kiseki-fw-support/src/step.rs`](../../fw/kiseki-fw-support/src/step.rs): `emit`, `emit_sio`, `pulse_run_one`, `plan`, `max_steps_per_tick`, `SlotCost`, `RP2040_BURST_COST`, `cycle_loop_iterations` |
| entries | `fw/kiseki-fw-support/src/step_interval.rs` |
| `precise-ring`, motor groups | `fw/kiseki-fw-support/src/step_event_ring.rs`, `motor_group.rs`; `fw/kiseki-fw-stm32/src/precise_ring.rs` |
| `precise-dma` | `fw/kiseki-fw-support/src/step_ring.rs`, `fw/kiseki-fw-stm32/src/precise_dma.rs` |
| the simulator's outputs | `crates/kiseki-sim/src/timed.rs` (`SimStepOutput`), `crates/kiseki-sim/src/precise_dma.rs` |
| a benchmark of the placement code under QEMU | `fw/step-time-bench` |

## Enable handling

Every driver starts **released**: the first instructions of `main` drive
the ENABLE pins inactive, and they stay so until the host asks.

* `kiseki/motor/enable` is the only way to energise a driver
  (`StepOutput::set_enabled`).
* A stream start on a released motor is refused (`MotorDisabled`).
* A halt and a `StopMotion` fault keep the drivers enabled, so a Z axis
  keeps holding. A `Shutdown` fault, the host-loss timeout, a panic and
  the reboot into the bootloader release them.
* The firmware has no delay between enable and the first step. The host
  waits `kiseki_host::tmc2209::ENABLE_SETTLE` (130 ms) after an enable
  before the first step.

The firmware option `unused-motors` makes named steppers inert at build
time. The motor keeps its index, its ENABLE is held inactive, the device
reports it in `Capabilities::unavailable_motors`, and every request to it
is refused.

## Driver configuration

As elsewhere in Kiseki, the device moves bytes and the host knows what
they mean. The host sets up each TMC2209 or TMC5160 by reading and
writing its registers through the device.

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

### Device side

`kiseki/driver/reg` reads or writes one register. A bus transaction takes
milliseconds, so it does not run inside request handling. The link core
records a job. The one driver task (`fw/kiseki-fw-stm32/src/drivers.rs`)
takes it with `LinkCtx::take_driver_job`, runs the exchange on the
transport that the build-time driver table gives the motor
(`board::DRIVER_ROUTE`), and hands back the result with
`finish_driver_job`, which sends the reply. One job runs at a time,
whatever mix of transports the image has. A transport that no entry uses
is not built. The TMC2209 datagram codec, with its CRC, is
`kiseki_fw_core::tmc_uart`; the TMC5160 one is `kiseki_fw_core::tmc_spi`.
Both are shared by the firmware and the simulator.

There are three kinds of driver bus:

| bus | boards | code |
|---|---|---|
| one UART shared by all drivers, which are addressed | SKR Mini E3 V3.0 (USART4, a shared line through resistors); EBB36 (USART2, half duplex on one pin) | `driver_bus.rs` (the datagram exchange is `kiseki_fw_core::tmc_uart_bus::transact`, generic over `embedded-io-async`) |
| one single-wire line per driver at 115200 baud | Octopus V1.1 H723 and Manta M8P V2.0 (a line per socket); Sovol Zero main board (the soldered TMC2209 on PA6); Sovol Zero toolhead (the extruder's TMC2209 on PA12) | `socket_bus.rs` (H7), `socket_bus_f1.rs` (F103), `kiseki_fw_support::sw_uart` |
| SPI (TMC5160), one chip select per driver | Octopus and Manta sockets with a `tmc5160` module; Sovol Zero main board, X and Y; only when the config declares the bus | `driver_spi.rs`, `kiseki_fw_support::soft_spi` |

A single-wire line is driven by timer-paced DMA and decoded afterwards.
On the H7, TIM7 with DMA2 writes the line through BSRR, and TIM6 with
DMA2 samples it through IDR at 16 times the bit rate. On the F103, TIM1
at the bit rate drives DMA1 channel 6 (BSRR) and channel 2 (IDR, one
sample per bit), and the receiver is resynchronised on TIM1_ETR. Nothing
is masked and nothing runs in an interrupt for the line, apart from two
timer starts. Thread mode busy-waits through the transmit phase, with
interrupts enabled: at most about 460 µs for a read and 810 µs for a
write. The reply is captured while the task awaits. "Socket lines" in
`docs/tmc2209.md` has the design and its numbers.

**Which motors have a driver.** The driver of a socket is a build fact:
the image's driver table, made from the printer config's `driver` lines
(or `socket-modules` in a board build). Like a soldered driver, such a
motor is gated from boot until configured, and bring-up sets up every
driver alike. A module fitted where the config says `plain`, or nothing,
has no entry: it is never addressed, its motor is not gated, and its
current comes from the board's reference voltage. The communication pin
of a socket without a module is an input with pull-up from boot. An SPI
chip select is driven high from boot.

### The configuration gate

After every boot, a motor whose driver has a register bus is
**unconfigured**. The device refuses to enable it, start a stream on it
or put it in a stop group until `kiseki/driver/configured` marks it
configured. The device accepts that only after a successful register
write since boot, and never while the motor is enabled or moving.
Clearing the flag on an enabled motor releases it.

Register writes are refused while the motor moves. On an enabled motor at
standstill, only the *retune registers* may be written, and the motor
stays configured:

* TMC2209: GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS, TCOOLTHRS,
  SGTHRS, COOLCONF, CHOPCONF, PWMCONF.
* TMC5160: GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS, TCOOLTHRS,
  THIGH, CHOPCONF, COOLCONF, PWMCONF.

Reads are allowed at any time, during motion, homing and probing alike.

The gate exists because the power-up current of a TMC2209 on these
boards is undefined; on the SKR Mini the reference pin is not connected.
A driver must not be energised before the host has set its current.
Plain STEP/DIR drivers without a bus are not gated.

The drivers answer only when the motor supply is on. On USB power alone,
driver setup fails with no reply.

If the motor supply dips while the microcontroller stays up, the driver
resets to its defaults but the device still takes it as configured. Only
a host status read notices, through the `reset` flag in GSTAT, and
nothing polls it yet.

### Host side

`kiseki_host::tmc2209::setup` validates the settings, reads the driver's
version and status, writes GCONF, CHOPCONF, IHOLD_IRUN and TPOWERDOWN,
checks that the write counter (IFCNT) advanced by the number of writes,
reads the registers back, checks the status flags, and only then marks
the motor configured. Current is computed from physical units
(`current_setting`): of the two sense-voltage ranges, it picks the
setting closest to the requested RMS current without exceeding it.
`kiseki_host::tmc5160` does the same for the TMC5160 ("Host side" in
`docs/tmc5160.md`).

`kiseki_host::tmc2209::retune` changes the current and the chopper of an
enabled TMC2209 without releasing it, as sensorless homing needs. It
writes only the registers that differ, in an order in which no coil
current between two writes exceeds the higher of the old and the new
current. It reads IFCNT after every write and stops at the first write
that was lost. A failure after a write marks the motor unconfigured,
which releases it ("Changing the drive of an enabled motor" in
`docs/tmc2209.md`).

## Invariants

| invariant | why |
|---|---|
| the pins always carry exactly the evaluator's step count | the host's mirror is the position; a dropped step would be a silent error |
| a DIR change comes before its steps, with setup time, on every output | driver timing rules |
| a sample above the step limit faults after being emitted | bounded tick cost without losing position |
| ordinary stops play out what was handed over; only a lock-out or `Shutdown` drops it | the reported position never leads the motor |
| drivers start released and are enabled only on request | the device never energises a motor on its own |
| a driver with a register bus cannot be enabled before it is configured | undefined power-up current |
| a slow bus transaction never runs inside request handling or the motion interrupt | it would stall the link or the tick |
