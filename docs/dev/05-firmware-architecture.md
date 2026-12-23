# 5. Firmware architecture

This chapter describes how the device firmware is put together: which
code runs in which execution context, which context owns which state,
what one motion tick does, and the mechanisms that keep a board safe and
reachable when something goes wrong. It ends with every `unsafe` in the
firmware. Read [chapter 1](01-overview.md) and
[chapter 4](04-motion.md) first.

The STM32 firmware is one crate, `fw/kiseki-fw-stm32`, built on the
Embassy HAL and shared by every STM32 family. The RP2040 has its own
crate, `fw/kiseki-fw-rp`. Both are thin. A firmware crate brings up the
chip, owns the pins and peripherals, and runs `kiseki-fw-core`, which
holds all the device logic that does not touch hardware. This chapter
describes the STM32 crate. The RP2040 crate runs the same cores with a
1 MHz device tick and the motion tick on the second processor core
([`docs/rp2040.md`](../rp2040.md), "Two cores").

[`fw/README.md`](../../fw/README.md) has the per-board notes, image
sizes and measurements.

## The three cores

`kiseki-fw-core` divides the device into three *cores*. Each owns its
state outright and talks to the others only through `shared.rs`.

| core | type | owns |
|---|---|---|
| **M**, motion | `MotionCore` in `motion.rs` | the evaluator of each motor, the consumer end of the segment rings, the pin schedule, stop groups and triggers, driver enables, the lock-out flag |
| **H**, housekeeping | `HouseCore` in `house.rs` | thermal control (PWM, deadlines, checks, reports), sensor batches, the host-loss watch, credit reporting, the chore rotation |
| **L**, link | `LinkCore` in `link.rs` | request decoding and routing, replies, identity and configuration, stream bookkeeping and the producer end of the segment rings, driver and probe jobs, publishing fault records |

The same cores run in two arrangements:

* `ctx.rs` splits them into `MotionCtx`, holding M and H, and `LinkCtx`,
  holding L. Each runs in its own execution context, with no lock
  between them. The firmware and the simulator both run this
  arrangement.
* `Device` in `lib.rs` wraps all three under one lock. It exists only in
  test builds, where most of fw-core's functional tests use it. Tests that
  depend on ordering, such as host loss, thermal faults and preemption
  schedules, run on the split contexts
  ([chapter 10](10-simulator-and-tests.md)).

## Execution contexts

```mermaid
flowchart TB
    E["Step event interrupt: TIM2, level 0<br/>precise-ring only"]:::irqctx
    M["Motion interrupt: SysTick<br/>MotionCtx: M fast path, then one H chore"]:::motionctx
    I["Peripheral interrupts, level 2<br/>USB, FDCAN or bxCAN, timers, UART, I2C, DMA"]:::irqctx
    L["Thread mode: LinkCtx<br/>requests, jobs, transmit pump"]:::threadctx
    S["Thread mode: other tasks<br/>supervisor, ADC, driver bus, probe"]:::threadctx
    M -- "step entries or ring events" --> E
    M <-- "SPSC rings and<br/>single-writer words" --> L
    I -. "wakes tasks" .-> L
    I -. "wakes tasks" .-> S
```

| context | what runs | may be delayed by |
|---|---|---|
| **Motion interrupt** (SysTick) | `tick` in the firmware's `motion.rs`: M's fast path, H's intake and one chore, the overrun checks | a section that masks interrupts; the step event interrupt, where there is one |
| **Step event interrupt** (TIM2 compare) | only with `step-output "precise-ring"`: plays the steps the motion tick queued ([chapter 6](06-step-output-and-drivers.md)) | a section that masks interrupts |
| **Peripheral interrupts** | Embassy's handlers for USB, FDCAN or bxCAN, its time driver (TIM4 on the G0B1 and the F103, TIM3 on the H7 and the F4), the driver UART, I2C and DMA | the interrupts above |
| **Thread mode** | the Embassy executor: link receive and transmit tasks, `link_work`, the supervisor, ADC sampling, the driver bus, the probe | everything above |

The motion interrupt owns `MotionSide`: a `&'static mut` to the
`MotionCtx`, the motion half of the board HAL (`BoardHal`) and the
overrun guard. `MotionSide` lives in `MOTION`, an `IrqCell`, which the
interrupt uses without a lock. The `MotionCtx` itself is in a static of
its own, `MOTION_CTX`, so that the boot can build it in place ("Boot
stack" in `fw/README.md`); M's core, which grows with the motor count,
is in another (`M_CORE`), and the context holds a reference to it.

Thread mode owns `LinkSide`: the `LinkCtx` and the link half of the HAL
(`BoardLink`). It sits behind a thread-mode mutex that masks no
interrupts. Tasks are cooperative, so code without an `await` is never
interleaved with another task.

Housekeeping runs inside the motion interrupt, after M, so its worst
chore adds to the tick's worst case.

**What still delays the motion interrupt.** Every critical section masks
interrupts through PRIMASK, and that holds off the motion interrupt and
the step event interrupt too. The motion tick waits for no lock that
thread mode holds. But Embassy's drivers, its time driver and its channels
have short masked sections, and so have some of Kiseki's drivers: the load
cell masks interrupts for about 1 us per bit. With `precise-ring` the
motion tick masks the step event interrupt briefly when it arms it or
drops its events. A change that adds a critical section to thread mode
adds its length to the step timing jitter.

**Memory on the STM32H7.** The motion interrupt's statics (`MOTION`,
`MOTION_CTX`, `SHARED`, `M_CORE`) and the stack live in the DTCM, which the CPU
reaches in one cycle. No DMA stream and no USB core can reach the DTCM.
A buffer that a DMA stream or the USB core touches must therefore be a
static of its own in the AXI SRAM, never part of those statics or on the
stack; `precise_dma::RINGS` and `socket_bus::TX_BUF` are examples. The
D-cache is off. "H7 memory" in `fw/README.md` has the layout.

### What crosses between contexts

Everything shared is in `Shared` (`shared.rs`), split once at boot. The
RP2040 and the simulator call `ctx::split`. The STM32 firmware does the
same in its parts, so that no stack frame holds two large values at once:
`ctx::split_parts`, then each context's `into_ctx`, then
`LinkCtx::publish_gates`.

| mechanism | used for | rule |
|---|---|---|
| SPSC rings (`kiseki_fw_support::spsc::Ring`) | segments per motor (L to M); commands (L to M, L to H); fault records (M to L, H to L); H's messages to L; the transmit ring (M and H to L) | one producer context, one consumer context |
| single-writer atomic words (`MotionWords`, `HouseWords`, `LinkWords`) | published status: completed counts, enabled and active flags, latched flags, credit bookkeeping, "host heard" | each word has exactly one writing context; a setter needs that context's token type (`MW`, `HW`, `LW`) |
| stop words (`StopWord`) | requests to stop motion, halt, release drivers, turn heaters off | a counter per action, which the owner compares with what it last saw |
| sequence-locked cells (`SeqCell`) | snapshots of several words, such as the latest probe sample | one read per tick; on a torn read the reader keeps its last copy |

Only atomic `load` and `store` are used, never compare-and-swap, because
the Cortex-M0+ has none. A counter is "load, add, store" by its only
writer. The same rules hold between the two processor cores of the
RP2040. `portable-atomic`, which emulates the missing operations, is there
for `static_cell` in thread mode only. Its `critical-section` mode takes a
lock, and its `unsafe-assume-single-core` mode is unsound on two cores.

A sequence-locked cell is read once per tick and never in a spin loop: the
motion interrupt preempts the writer, so a reader that waited for it would
wait for ever. On a collision the reader keeps its last good copy and
looks again on its next tick.

**Reply order.** A request that L forwards to M or H is answered by that
core on its next run, into the transmit ring. Board code takes the next
request only once `LinkCtx::ready` holds, meaning every forwarded command
has been taken in and the ring pumped. Replies therefore leave in request
order, which the host's reply matching relies on.

**Transmit path.** M and H never touch the board's transmit queue. They
push into the 8-entry transmit ring (`TX_RING`). The thread-mode task
`link_work`, woken by the motion interrupt, runs `LinkCtx::pump`, which
numbers topics and moves datagrams into `TX`, the queue that the USB or
CAN transmit task drains.

### Safety actions across contexts

A safety action often starts in one context and ends in another. These
are the bounds, in motion ticks. They follow from the chore rotation and
the order of a tick. fw-core's tests check the effects, and the exact
bound only for some rows.

| action | takes effect | how |
|---|---|---|
| a thermal fault (H) stops the motors | on the next tick, before any sample | M reads H's stop word at the start of its fast path; H turns the heaters off itself, at once |
| a motion fault (M) turns the heaters off | at once | M writes the heater pins itself (`heaters_safe`); H disarms the heaters when it next runs |
| the host is lost (H) | at most 8 ticks after the timeout, the motors one tick later | the `HostWatch` chore, then H's stop word |
| the link is lost (L) | heaters at once, motors on the next tick | L writes the heater pins itself and sets its stop word |
| a local trigger stops its motors | in the tick that sees it | groups and motors are both M's |
| a probe sample triggers | on the next tick, one more after a collision | the sequence-locked sample cell |

The table says when the core acts. With `burst` nothing is pending between
ticks, so the motor stops then too. A precise output plays out the steps
already placed after an ordinary stop: up to three motion ticks, and up to
800 us on `precise-pio` when the stream carried a delay. A lock-out drops
them.

H can be about to turn a heater on when M or L asks for it off. Every
such write is therefore "write, then check" (`Guarded` in `house.rs`):
after it, H looks at the stop words and the lock-out flag and turns the
heater off again if either is set.

## One motion tick

`tick` in `fw/kiseki-fw-stm32/src/motion.rs` is the body of the
`SysTick` handler.

```mermaid
flowchart TB
    A["read TIM2: start<br/>count the tick"]:::motionctx --> C{"state"}
    C -- "refused" --> R["force safe levels;<br/>next tick latches InternalError"]:::motionctx
    C -- "tripped" --> T["force safe levels,<br/>intake only"]:::motionctx
    C -- "normal" --> D["precise-dma: gate and ring checks"]:::motionctx
    D --> F["M fast path: intake, pins,<br/>motion and steps, groups, reports"]:::motionctx
    F --> K["precise outputs: steps lost<br/>or not placed latch a lock-out"]:::motionctx
    K --> G["one chore of the rotation"]:::motionctx
    G --> H["step-limit and overrun checks"]:::motionctx
    H --> V{"overrun guard"}
    V -- "trip" --> X["safe levels,<br/>latch TickOverrun"]:::motionctx
    V -- "ok" --> Y["precise-dma: retrigger the gate;<br/>serve a statistics request"]:::motionctx
```

The first statement reads TIM2, the device tick counter, as the start of
the tick's cost. The tick is then counted, which the supervisor watches
as proof that the motion interrupt lives. What follows depends on the
interrupt's state (`TICK_HOLD`):

* **Normal.** The full body below runs.
* **Refused.** Another user held `MOTION` when the tick arrived, which is
  a bug. The tick forces the outputs safe by register writes and skips
  its work. The next tick latches `InternalError`
  (`INTERNAL_TICK_REFUSED`), because steps may have been lost.
* **Tripped.** The overrun guard has tripped. The tick re-forces the
  safe levels and runs only M's and H's intake, so forwarded requests are
  still answered.

**Fast path** (`MotionCtx::fast_path`, every tick, in the phases of
`TickPhase`). M takes in what L and H published: stop words, commands and
stream starts. It runs the pin schedule, evaluates the due samples of
every active motor and hands their steps to the step output, checks
stop-group triggers and keepalives, and hands over group reports and
faults.

**Chore** (`MotionCtx::chore`, one per tick from `CHORE_ROTATION`):

| slot | chore | what it does | every |
|---|---|---|---|
| 0, 4 | `Thermal` | heater deadlines, heater and PWM output switching, reading the ADC task's latest values 64 times a second; every 16th reading, the thermal checks and the report ([chapter 7](07-thermal.md)) | 4 ticks |
| 1, 5 | `Credits` | `Credit` messages | 4 ticks |
| 2 | `HostWatch` | the host-loss watchdog | 8 ticks |
| 3 | `Sensors` | sensor sampling and batches | 8 ticks |
| 6 | `EddyProbeFlush` | eddy probe and accelerometer sample batches | 8 ticks |
| 7 | `Board` | the board's own item: the supervisor-beat check | 8 ticks |

The rotation keeps the cost of a tick to the fast path plus *one* chore.
Each chore does whatever is due at the current device tick, so running
it less often delays its work and loses none of it. Its rate follows the
motion tick: at 20 kHz, the 4-tick chores run every 200 µs and the 8-tick
chores every 400 µs; at 5 kHz, every 800 µs and 1.6 ms.

After the chore come the checks. A sample above the step limit raises
`Late` on its motor ([chapter 6](06-step-output-and-drivers.md)). Then the
overrun monitor and the overrun guard judge the tick's cost (below). With
`precise-dma` the last act of the tick is to retrigger the dead-man gate
([chapter 6a](06a-dma-step-output.md)).

**Time base.** SysTick runs from the same system clock as TIM2, so motion
ticks and device ticks do not drift apart. The fast path decides what is
due from TIM2, so a late SysTick delays work without losing any.

**Tick in RAM.** On the STM32G0 the functions of the tick are copied to
SRAM at boot and run from there, because the G0 runs SRAM code without
wait states, while its flash has two at 64 MHz. The build option
`tick-in-ram` is on by default for the G0 and refused on other chips
([chapter 11](11-build-system.md)); the H7 runs its tick from flash
through the instruction cache. `ramtext::init` copies the code and reads
it back. A copy that does not verify is a boot check failure, and the
motion interrupt is then never started.

## Faults and lock-outs

```mermaid
stateDiagram-v2
    [*] --> Running
    Running --> Latched: fault StopMotion or Shutdown
    Latched --> Running: kiseki/fault/clear
    Running --> LockedOut: lock-out fault
    Latched --> LockedOut: lock-out fault
    LockedOut --> [*]: reset only
```

* **Running.** Normal operation.
* **Latched.** A fault of severity `StopMotion` or higher has stopped
  motion, discarded the queues, cleared the pin schedule, and turned the
  heaters off and disarmed them. A `Shutdown` fault releases the drivers
  as well. Motion requests answer `Faulted`. `kiseki/fault/clear` returns
  to Running; the heaters stay disarmed until the host configures them
  again.
* **Locked out.** The firmware no longer trusts itself or its
  surroundings. The lock-out fault replaces any latched one, and `clear`
  does nothing. Motion, enables, heating and configuration are refused
  until reset. The link stays up, so the device can still be identified,
  report the fault and be sent to its bootloader.

Every lock-out goes through `MotionCore::lock_out`. All are severity
`Shutdown` with source `System`.

| fault | raised when | by |
|---|---|---|
| `TickOverrun` | the overrun guard tripped; `detail` is the last tick's cost in device ticks | `MotionSide::trip` |
| `BootCheck` | a check at boot failed: the crystal, the TIM2 clock, the USB supply, the copy of the tick code; `detail` names the cause (`kiseki_proto::boot_check`) | `main`, latched before SysTick starts |
| `InterruptPriority` | the priorities read back from the registers differ from the scheme, at boot or at the re-check 2 s after start | `status::check_priorities` |
| `InternalError` | a self-check failed: a motion tick was refused its own state (`INTERNAL_TICK_REFUSED`), a `precise-ring` output could not queue steps it was handed (`INTERNAL_STEPS_LOST`), or on the RP2040 the armed watchdog's reset would not reset the pins (`INTERNAL_WATCHDOG_SCOPE`) | `latch_refused`, `steps_lost` in `motion.rs`; the RP2040's `main.rs` |
| `StepGateClosed` | `precise-dma`: the dead-man gate closed with motion in flight; `detail` is the placed steps not played, usually 0 | `DmaOut::begin`, at the next tick |
| `StepStreamStopped` | `precise-dma`: a playback stream is out of step with the pacer (a transfer error, a lag of more than 2 slots); `detail` holds the stream's GPIO port in bits 31..24 (A = 0) and the steps dropped | `DmaOut::begin`, the per-tick position check |
| `StepRingOverflow` | `precise-dma`: steps could not be placed in the rings (beyond the horizon, or more than 0x7FFF in one sample); `detail` is the count | `DmaOut::tick_end` |

### Tick overrun: two levels

1. **Overrun monitor.** If the tick's own work takes longer than its
   period on 3 ticks in a row (`OVERRUN_FAULT_TICKS`) while a motor is
   active, the tick raises `Late` with severity `StopMotion` from
   `System`. It is an ordinary latched fault. A single long tick only
   delays the next, so it is counted and not faulted.
2. **Overrun guard** (`kiseki_fw_support::tick_guard::TickGuard`). The
   guard trips, moving or not, when 8 ticks in a row (`TRIP_TICKS`) each
   cost at least 7/8 of the period, or when the ticks of a 64-tick
   window (`WINDOW_TICKS`) cost at least 7/8 of its wall time.

The guard exists because a motion interrupt that takes the whole
processor starves thread mode, and USB then never answers. On a trip the
outputs are forced safe by direct register writes and `TickOverrun` is
latched. From then on the interrupt only counts ticks, re-forces the safe
levels and takes in forwarded requests, so thread mode gets the processor
back.

With a step event interrupt, both levels judge the tick's own work: the
time the step event interrupt took while preempting the tick is
subtracted. The guard's window rule still counts wall time.

A single tick that never returns is not caught by the guard. The
watchdog resets the chip in that case.

### Other guards

**Independent watchdog** (IWDG, `status.rs`). Its timeout is 500 ms. The
supervisor task feeds it every 50 ms, but only if the motion interrupt
has run since the last feed. An executor hang, a dead motion interrupt, a
panic and a HardFault therefore all end in a reset. It is on in every
image unless the device's config says `firmware { watchdog #false; }`.
It is also off when the tick code failed to verify in RAM, because the
motion interrupt then never runs.

**Motion stall** (`status.rs`). The supervisor sees the motion-tick
counter frozen for 100 ms (`MOTION_STALL_MS`). It forces the safe levels
and latches `MotionStalled`.

**Supervisor stall** (`MotionSide::supervisor_stalled`). The motion
interrupt sees the supervisor's beat frozen for 300 ms
(`SUPERVISOR_STALL_MS`). It raises `SupervisorLost` and turns the heaters
off and disarms them.

Each side checks the other every 50 ms (the supervisor's period, and
`BEAT_CHECK_TICKS` in `kiseki-fw-stm32` `motion.rs`). A stall is
therefore acted on between 100 and 150 ms after the motion interrupt
stops, and between 300 and 350 ms after the supervisor stops. The user
guide gives the later figures.

**No watchdog, no heating.** Without the IWDG, fw-core refuses every
heater configuration with `NoWatchdog`, unless the image was built with
the option `heat-without-watchdog` (fw-core `thermal.rs`, `build.rs`).
"The watchdog and heating" in [chapter 7](07-thermal.md) says how a
config asks for it.

## Interrupt priorities

Priorities are set explicitly at boot, with the same logical levels on
every chip (`kiseki_fw_support::irq_prio`,
`chip::set_interrupt_priorities`). A chip with `n` priority bits stores
level `k` as `k << (8 - n)`: the G0B1 has 2 bits, the H7 and
F103 have 4.

| level | G0B1 | H7, F103 | burst and `precise-dma` | `precise-ring` |
|---|---|---|---|---|
| 0 | 0x00 | 0x00 | SysTick, the motion tick | TIM2, the step event interrupt |
| 1 | 0x40 | 0x10 | free | SysTick, the motion tick |
| 2 | 0x80 | 0x20 | every peripheral interrupt line | every other peripheral line |
| 3 | 0xC0 | 0x30 | free | free |

The DMA interrupt priorities that Embassy sets during `init` are pointed at
level 2 (`chip::hal_interrupt_config`). Embassy's `Priority::P<n>` values
assume 4 priority bits on every chip, which is wrong on the G0, so the
firmware never names them and encodes levels through `irq_prio` instead.

The registers are read back and logged at boot, and checked again 2 s
after start. Any other result latches `InterruptPriority`. After a
dependency upgrade, verify that nothing in Embassy sets a priority after
`init`.

## Boot sequence

`main` in `main.rs`, in order:

1. `hal::safe_outputs_early`: heater, PWM output, driver enable and STEP
   pins driven to their inactive levels by direct register writes,
   before anything that could hang.
2. `ramtext::init` (images with `tick-in-ram`): copy the tick code into
   SRAM and verify it.
3. Start the watchdog, if the image has one and the tick code verified.
4. `chip::before_init`: chip checks that must come before clock setup,
   such as the H723's crystal against its internal oscillator. On
   failure the clocks come up from a fallback tree without the crystal.
5. `embassy_stm32::init`, then `chip::set_interrupt_priorities`. Read and
   clear the reset cause.
6. Hold the power outputs inactive and set generic outputs to high
   impedance through the HAL. Set up the stepper drivers' pins: SPI chip
   selects driven high, single-wire lines and unused communication pins
   pulled up.
7. Start the device tick timer (TIM2). Run the checks that follow init:
   the TIM2 clock, the chip's own checks (the H723's caches, crystal and
   USB supply). Log the results and read back the priorities.
8. Set up the hardware PWM timers. With `precise-dma`, take and set up
   TIM5, TIM8 and the DMA streams (`precise_dma::take`); the first motion
   tick arms playback.
9. Build the two HAL halves (`BoardHal`, `BoardLink`), derive the device
   id and build fw-core's `Config`.
10. `motion::install`: split fw-core's state, latch any boot lock-out, and
    start SysTick unless the tick code failed to verify. With a step event
    interrupt, that interrupt starts first, with every motor idle.
11. Start the tasks and join them: the link (USB or CAN), the supervisor,
    the driver bus, the ADC, the probe and `link_work`.

**Boot checks never stop the boot.** A failure is logged and latches
`BootCheck`, and the link still comes up so the board can be recovered.
There is one exception: an H7 without its USB supply cannot run
USB at all, and shows the fault on the status LED only.

## Panic path

The panic handler in `panic.rs` masks interrupts and forces the driver
enables, STEP, heaters and PWM outputs inactive by direct GPIO writes.
With a step event interrupt or `precise-dma`, it first stops that output
so that no event can raise STEP again. It then turns the status LED on,
logs the panic (taking the logger whatever its state) and executes an
undefined instruction. The `HardFault` and `DefaultHandler` handlers force
the same safe levels and spin. With the watchdog on, the chip resets
about 0.5 s later.

Where the stack sits below the statics (the F103 and H7 images), a stack
overflow leaves the stack pointer outside RAM. The HardFault vector there
is a short assembly entry (`hard_fault_vector`) that first moves the
stack pointer back to the top of the stack, so that the Rust handler can
run.

## Logging

The firmware has its own defmt logger (`logger.rs`). It uses the
standard RTT control block, so `probe-rs` decodes its output as usual. It
differs from `defmt-rtt` in three ways:

* A log line never masks interrupts while it is encoded.
* The logger never waits for a reader. The panic path is the one
  exception: it waits at most 100 ms for room for its last line.
* A line that does not fit, or that another context interrupted, is
  dropped whole and counted. A later line reports the number dropped.

No safety path depends on a log line. Trips and faults reach the host
over the protocol and show on the status LED.

Every 10 s the supervisor logs tick statistics: the cost of the whole
tick, of the fast path and of each chore, and the longest lateness at
entry, with the thread-mode site that was running (`sites.rs`).

## Every `unsafe`

The device crates deny `unsafe_code`. `kiseki-fw-core`, `kiseki-proto`,
`kiseki-motion-eval` and `kiseki-link` forbid it and contain none. Each
use below is allowed on its item only, has a `SAFETY:` comment, and is
listed in the `unsafe` register of `docs/decisions.md`, which is the
authority.

| where | what | why it is needed |
|---|---|---|
| `fw/kiseki-fw-support/src/spsc.rs` | slot write and read of `Ring`; `Sync` | storage shared by a producer and a consumer context needs interior mutability |
| `fw/kiseki-fw-support/src/irq_cell.rs` | `IrqCell`: the value write in `install`, the `&mut` in `with`, `Sync` with the `single-core` feature | the motion interrupt owns its state without a lock |
| `fw/kiseki-fw-stm32/src/logger.rs` | the `_SEGGER_RTT` symbol, `Sync` for the RTT header and the frame cells, the `&mut` in `with_frame`, `impl defmt::Logger` | a global logger cannot be written without them; defmt's logger trait is `unsafe` |
| `fw/kiseki-fw-stm32/src/panic.rs` | `HardFault`, `DefaultHandler` | cortex-m-rt requires `unsafe fn` for these handlers; they only force the safe levels and halt |
| `fw/kiseki-fw-stm32/src/panic.rs` | `hard_fault_vector` (`global_asm!`, F103 and H7 images) | after a stack overflow the stack pointer is outside RAM, and a Rust prologue would lock the core up |
| `fw/kiseki-fw-stm32/src/ramtext.rs` | the linker symbols and the word copy and read-back in `init` | code must be in RAM before it runs |
| `fw/kiseki-fw-stm32/src/chip/g0.rs`, `h7.rs`, `f1.rs`; `fw/kiseki-fw-rp/src/main.rs` | NVIC priority register stores and `SCB::set_priority` | no safe API sets priorities |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `store_katapult_request`: one `STRD` | the AXI SRAM's 64-bit ECC word needs one 64-bit store, and the M7 has no `AtomicU64` |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `store_katapult_request_dtcm` (H743, H750): stores to fixed DTCM addresses | the installed Katapult may read its request there, where no Rust object exists |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `dtcm_clear` (`__pre_init`, `global_asm!`) | DTCM words must be written whole before any read, and only code before Rust starts can zero the statics there |
| `fw/kiseki-fw-stm32/src/can_link/bxcan.rs` | `FovrLatch::on_interrupt` (an Embassy `Handler`) | the FIFO overrun flag must be read before Embassy's handler clears it |
| `fw/kiseki-fw-stm32/src/precise_ring.rs` | `NVIC::unmask(TIM2)`; the player's state in an `UnsafeCell` | there is no safe unmask, and an `IrqCell` claim would cost every player entry |
| `fw/kiseki-fw-stm32/src/can_bridge.rs` | the `ccu_ccfg` register by address; `NVIC::unmask(FDCAN1_IT0)` | `stm32-metapac` has no CCU block, and there is no safe unmask |
| `fw/step-time-bench` | `no_mangle` and `link_section` items | a QEMU benchmark, not shipped |

`precise_dma.rs` has no `unsafe`: it reaches the registers through
`embassy_stm32::pac`, and its rings are atomic statics whose addresses go
to the DMA streams as integers. The ring and cell modules of
`kiseki-fw-support` run under Miri
([chapter 10](10-simulator-and-tests.md)).

## Source files

| file | role |
|---|---|
| `main.rs` | boot order, task wiring |
| `motion.rs` | the motion interrupt, the two contexts, `link_work`, the overrun guard wiring |
| `hal.rs` | fw-core's traits for this board in two halves, `BoardHal` (motion interrupt) and `BoardLink` (thread mode); the step output glue; the safe levels; tick statistics |
| `chip/mod.rs`, `chip/g0.rs`, `chip/h7.rs`, `chip/f1.rs` | the chip boundary: clock trees, GPIO blocks and pin modes for the early safe levels, watchdog, reset cause, USB, ADC, boot checks, priorities; on the F103 also the device tick (TIM2 cascaded into TIM3, as it has no 32-bit timer) |
| `usb_link.rs`, `can_link.rs`, `outbox.rs` | the link tasks and the transmit queue; `can_link_common.rs` has the CAN loops that the RP2040 image shares, `can_link.rs` what the STM32 needs around them, `can_link/fdcan.rs` (G0) and `can_link/bxcan.rs` (F103, F4) the controllers |
| `can_bridge.rs` | the USB-to-CAN bridge of an H7 main board |
| `status.rs` | the supervisor: watchdog feed, status LED patterns, reset cause, delayed reboot, statistics log |
| `adc.rs` | thermistor sampling |
| `drivers.rs` | the one driver task: every driver register job, routed by the build-time driver table (`board::DRIVER_ROUTE`); the drivers' pins at boot |
| `driver_bus.rs`, `socket_bus.rs`, `socket_bus_f1.rs`, `driver_spi.rs` | the driver transactions: TMC2209 on a shared UART, TMC2209 on a line of its own (H7 and F103), TMC5160 on SPI ([chapter 6](06-step-output-and-drivers.md)) |
| `ldc1612.rs`, `i2c_bus.rs` | the LDC1612 eddy probe's hand-off to fw-core and its I2C bus, for the shared task `kiseki_fw_support::ldc1612_task` |
| `accel.rs`, `spi_bus.rs`, `soft_spi_bus.rs` | the accelerometer's hand-off and its SPI bus (hardware, or bit-banged on GPIO pins), for the shared accelerometer task |
| `spi_open.rs` | a declared SPI bus that nothing in the image drives, opened and held idle |
| `precise_ring.rs` | `precise-ring` step output (every STM32 family) |
| `precise_dma.rs` | `precise-dma` step output (H7; [chapter 6a](06a-dma-step-output.md)) |
| `neopixel.rs` | addressable LEDs on the G0: a timer in PWM mode fed by DMA ([chapter 7](07-thermal.md)) |
| `boot.rs` | reboot into Katapult, on the request `cargo fw flash` sends |
| `logger.rs` | the defmt logger |
| `panic.rs` | panic, HardFault and default handlers |
| `ramtext.rs` | the boot copy of the tick code into SRAM |
| `sites.rs` | marks which thread-mode site is running, to attribute a late tick |
| `entropy.rs` | the per-boot nonce for CAN discovery |

## Invariants

| invariant | why |
|---|---|
| the motion interrupt takes no lock and waits for nothing | step timing must not depend on what thread mode is doing |
| every shared word has one writer; no compare-and-swap | correct on the Cortex-M0+ and across two cores |
| outputs are driven safe before anything that can hang | a hang in clock setup must not leave a heater on |
| boot checks and lock-outs never take the link down | the board must always be recoverable over its link |
| a lock-out cannot be cleared | its cause is not something a host can fix at run time |
| no safety action depends on a log line or on the host | the device must be safe on its own |
