# 5. Firmware architecture

The STM32 firmware is one crate, `fw/kiseki-fw-stm32`, built on the Embassy
HAL and shared by every STM32 family. The RP2040 has its own crate,
`fw/kiseki-fw-rp`. Both are thin: a firmware crate brings up the chip,
owns the pins and peripherals, and runs `kiseki-fw-core`, which holds all
device logic that does not touch hardware.

This chapter describes how that logic is split across execution contexts,
which context owns which state, and the mechanisms that keep a board safe
and reachable when something goes wrong. It describes the STM32 crate.

The RP2040 crate runs the same cores without motors, as a probe-only
device for the BTT Eddy USB: a 1 MHz device tick, USB, the LDC1612 sensor
on I2C and the coil thermistor. See [`docs/rp2040.md`](../rp2040.md).

References: [`fw/README.md`](../../fw/README.md) for behaviour notes and
measurements, and
[`docs/proposals/firmware-contexts-proposal.md`](../proposals/firmware-contexts-proposal.md)
for the design of the context split.

## The three cores

`kiseki-fw-core` divides the device into three cores. Each owns its state
outright and talks to the others only through `shared.rs`.

| core | file | owns |
|---|---|---|
| **M**, motion | `motion.rs` `MotionCore` | per-motor evaluators, the consumer end of the segment rings, the pin schedule, stop groups and triggers, driver enables, the lock-out flag |
| **H**, housekeeping | `house.rs` `HouseCore` | thermal control (PWM, deadlines, checks, reports), sensor batches, the host-loss watch, credit reporting, the chore rotation |
| **L**, link | `link.rs` `LinkCore` | request decoding and routing, replies, identity and configuration, stream bookkeeping and the producer end of the segment rings, driver and probe jobs, publishing of fault records |

The same cores run in two arrangements:

* `ctx.rs` splits them into `MotionCtx` (M and H) and `LinkCtx` (L). Each
  runs in its own execution context, with no lock between them. **The
  firmware and the simulator run this arrangement.**
* `Device` in `lib.rs` wraps all three under one lock. It exists only in
  test builds, and most of fw-core's functional tests use it. The tests
  that depend on ordering, such as host loss, thermal faults and
  preemption schedules, run on the split contexts
  ([chapter 10](10-simulator-and-tests.md)).

## Execution contexts

```mermaid
flowchart TB
    M["Motion interrupt: SysTick, priority 0<br/>MotionCtx: M fast path, then one H chore"]:::motionctx
    I["Peripheral interrupts, priority 2<br/>USB, FDCAN or bxCAN, timers, UART, I2C, DMA"]:::irqctx
    L["Thread mode: LinkCtx<br/>requests, jobs, transmit pump"]:::threadctx
    S["Thread mode: other tasks<br/>supervisor, ADC, driver bus, probe"]:::threadctx
    M <-- "SPSC rings and<br/>single-writer words" --> L
    I -. "wakes tasks" .-> L
    I -. "wakes tasks" .-> S
```

The transmit ring, the fault rings and the published status words go from
the motion interrupt to thread mode. The segment rings, the command rings
and the stop words go the other way.

| context | what runs | may be delayed by |
|---|---|---|
| **Motion interrupt** (SysTick, logical priority 0) | `motion.rs` `tick`: M's fast path, H's intake and one chore, overrun checks | only a section that masks interrupts |
| **Peripheral interrupts** (priority 2) | Embassy's handlers for USB, FDCAN or bxCAN (F103), its time driver (TIM4 on the G0B1 and the F103, TIM3 on the H723), the driver UART, I2C and DMA | the motion interrupt |
| **Thread mode** | the Embassy executor: link receive and transmit tasks, `link_work`, supervisor, ADC sampling, driver bus, probe | everything above |

Priority 1 is left free for a future housekeeping interrupt. Today H runs
inside the motion interrupt, after M.

The motion interrupt owns `MotionSide`: a `&'static mut` to the
`MotionCtx` (stored in its own static, `MOTION_CTX`, so that the boot
builds it in place; K-615, `fw/README.md` "Boot stack"), the motion half
of the board HAL (`BoardHal`) and the overrun guard. It takes no lock.

Thread mode owns `LinkSide`: the `LinkCtx` and the link half of the HAL
(`BoardLink`). It sits behind a thread-mode mutex that masks no
interrupts. Tasks are cooperative, so code without an `await` is never
interleaved with another task.

### What crosses between contexts

Everything shared is in `Shared` (`shared.rs`), split once at boot: by
`ctx::split` on the RP2040 and in the simulator, and on the STM32 in its
steps (`ctx::split_parts`, each context's `into_ctx`, then
`LinkCtx::publish_gates`), which are what `ctx::split` does.

| mechanism | used for | rule |
|---|---|---|
| SPSC rings (`kiseki_fw_support::spsc::Ring`) | segments per motor (L to M), commands (L to M, L to H), fault records (M to L, H to L), H's messages to L, the transmit ring (M and H to L) | one producer context, one consumer context |
| single-writer atomic words (`MotionWords`, `HouseWords`, `LinkWords`) | published status: completed counts, enabled and active flags, latched flags, credit bookkeeping, "host heard" | every word has exactly one writing context; a setter needs that context's token type (`MW`, `HW`, `LW`) |
| stop words (`StopWord`) | requests to stop motion, halt, release drivers, turn heaters off | a counter per action that the owner compares with what it last saw |
| sequence-locked cells (`SeqCell`) | multi-word snapshots such as the latest probe sample | reader retries on a torn read |

Only atomic `load` and `store` are used, never compare-and-swap, because the
Cortex-M0+ has none. A counter is "load, add, store" by its only writer. The
same rules hold between two cores of a dual-core chip.

**Reply order.** A request that L forwards to M or H is answered by that core
on its next run, into the transmit ring. Board code handles the next request
only once `LinkCtx::ready` holds (every forwarded command taken in, the ring
pumped), so replies leave in request order, which the host's reply matching
relies on.

**Transmit path.** M and H never touch the board's transmit queue. They push
into the 8-entry transmit ring (`TX_RING`); the thread-mode task `link_work`,
woken by the motion interrupt, runs `LinkCtx::pump`, which numbers topics and
moves datagrams into `TX`, the queue the USB or CAN transmit task drains.

## One motion tick

`motion.rs` `tick` is the body of the `SysTick` handler.

```mermaid
flowchart TB
    A["read TIM2: start"] --> B["count the tick<br/>(liveness for supervisor)"]
    B --> C{"tripped or<br/>refused?"}
    C -- "tripped" --> T["force safe levels,<br/>intake only"]
    C -- "normal" --> D["M fast path:<br/>intake, pins, motion, groups, reports"]
    D --> E["one chore of the rotation"]
    E --> F["step-limit and overrun checks"]
    F --> G["overrun guard verdict"]
    G -- "trip" --> X["safe levels, latch TickOverrun"]
    G -- "ok" --> H["serve statistics request"]
```

**Fast path** (`MotionCtx::fast_path`, every tick; the phases are
`TickPhase`): take in what L and H published (stop words, commands, stream
starts); run the pin schedule; evaluate one sample per active motor and emit
steps; check stop-group triggers and keepalives; hand over group reports and
faults.

**Chore** (`MotionCtx::chore`, one per tick from `CHORE_ROTATION`):

| slot | chore | every |
|---|---|---|
| 0, 4 | `Thermal`: heater deadlines, heater and PWM output switching, ADC sampling; on every 16th sample the checks and the report | 4 ticks (200 us) |
| 1, 5 | `Credits`: `Credit` messages | 4 ticks |
| 2 | `HostWatch`: host-loss watchdog | 8 ticks (400 us) |
| 3 | `Sensors`: sensor sampling and batches | 8 ticks |
| 6 | `EddyProbeFlush`: probe sample batches | 8 ticks |
| 7 | `Board`: board code's own item, the supervisor-beat check | 8 ticks |

The rotation keeps the cost of a tick to the fast path plus *one* chore.
Each chore does whatever is due at the current device tick, so running it
less often delays its work slightly and loses nothing.

**Time base.** SysTick runs from the same system clock as TIM2, the device
tick counter, so the two do not drift. The fast path decides what is due from
TIM2, so a late SysTick delays work without losing any.

**Tick in RAM.** On the STM32G0 the functions of the fast path are copied
to SRAM at boot and run from there, because the G0 executes from SRAM
without flash wait states. This is a build option, on by default for the
G0 and off for the H723 ([chapter 11](11-build-system.md)).
`ramtext::init` copies and verifies the code. A mismatch is a boot check
failure, and the motion interrupt is then never started.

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
* **Latched.** A fault of severity `StopMotion` or higher: motion stopped,
  queues discarded, pin schedule cleared, heaters off and disarmed; with
  `Shutdown` the drivers are released too. Motion requests answer `Faulted`.
  `kiseki/fault/clear` returns to Running (heaters stay disarmed until the
  host configures them again).
* **Locked out.** The firmware no longer trusts itself or its environment.
  The fault replaces any latched one and `clear` does nothing. Motion,
  enables, heating and configuration are refused until reset. The link stays
  up, so the device can still be identified, report the fault and be sent to
  its bootloader.

The lock-out faults (`MotionCore::lock_out`):

| fault | raised when | by |
|---|---|---|
| `TickOverrun` | the overrun guard tripped | `MotionSide::trip` |
| `BootCheck` | a check at boot failed (crystal, TIM2 clock, USB supply, RAM code copy); `detail` names the cause (`kiseki_proto::boot_check`) | `main`, latched before SysTick starts |
| `InterruptPriority` | the interrupt priorities read back from the registers differ from the scheme, at boot or at the re-check 2 s after start | `status::check_priorities` |
| `InternalError` | a firmware self-check failed: a motion tick was refused access to its own state (`INTERNAL_TICK_REFUSED`), or a timed step back end lost steps (`INTERNAL_STEPS_LOST`) | `motion.rs` `latch_refused` |
| `StepGateClosed` | precise-dma (H7 DMA playback): the dead-man gate closed with motion in flight; `detail` the placed steps not played, dropped (usually 0) | `precise_dma.rs` at the next tick |
| `StepStreamStopped` | precise-dma: a playback stream out of step with the pacer (a transfer error, a desynchronised arm); `detail` the stream's GPIO port (bits 31..24, A = 0) and the steps dropped | `precise_dma.rs`, the per-tick position check |
| `StepRingOverflow` | precise-dma: steps that could not be placed in the rings (beyond the horizon, or one sample above 0x7FFF steps); `detail` the steps | `motion.rs` `step_lock_out` (from `precise_dma.rs` `tick_end`) |

### Tick overrun: two levels

1. **Overrun monitor.** If the interrupt body takes longer than its period
   on 3 ticks in a row while a motor is active, the fault `Late` is
   raised. It is an ordinary latched fault.
2. **Overrun guard** (`kiseki_fw_support::tick_guard::TickGuard`). The
   guard trips, moving or not, when 8 ticks in a row each cost at least
   7/8 of the period, or when the ticks of a 64-tick window cost at least
   7/8 of its wall time.

The guard exists because a motion interrupt that consumes the whole
processor starves thread mode, and USB then never answers. On a trip the
outputs are forced safe by direct register writes and `TickOverrun` is
latched. From then on the interrupt only counts ticks, re-forces the safe
levels and takes in forwarded requests, so thread mode gets the processor
back.

A single tick that never returns is not caught by the guard. The watchdog
resets the chip in that case.

### Other guards

| guard | mechanism | where |
|---|---|---|
| independent watchdog (IWDG) | 500 ms timeout. The supervisor task feeds it every 50 ms, but **only if the motion interrupt ran since the last feed**. An executor hang, a dead motion interrupt, a panic and a HardFault therefore all end in a reset. On in every image unless the device's config says `firmware { watchdog #false; }`. | `status.rs` |
| motion stall | the supervisor sees the motion-tick counter frozen for 100 ms (`MOTION_STALL_MS`): forces the safe levels, latches `MotionStalled` | `status.rs` |
| supervisor stall | the motion interrupt sees the supervisor's beat frozen for 300 ms (`SUPERVISOR_STALL_MS`): `SupervisorLost`, heaters off and disarmed | `MotionSide::supervisor_stalled` |
| no watchdog, no heating | without the IWDG fw-core refuses every heater configuration (`NoWatchdog`) unless the image was built with `heat-without-watchdog "1"` | fw-core `thermal.rs`, `build.rs` |

## Interrupt priorities

Set explicitly at boot, the same logical levels on every chip
(`kiseki_fw_support::irq_prio`, `chip::set_interrupt_priorities`):

| level | G0B1 register value | H723 and F103 | what |
|---|---|---|---|
| 0 | 0x00 | 0x00 | SysTick, the motion tick |
| 1 | 0x40 | 0x10 | free (future housekeeping interrupt) |
| 2 | 0x80 | 0x20 | every peripheral interrupt line |
| 3 | 0xC0 | 0x30 | free |

Embassy's own DMA priority setting is pointed at level 2
(`chip::hal_interrupt_config`). The registers are read back and logged at
boot and again 2 s after start; any other result latches
`InterruptPriority`. After a dependency upgrade, verify again that nothing
in Embassy sets a priority after `init`.

## Boot sequence

`main.rs` `main`, in order:

1. `hal::safe_outputs_early`: heater, PWM output and driver-enable pins driven to
   their inactive levels by direct register writes, before anything that
   could hang.
2. `ramtext::init`: copy and verify the tick code in SRAM (builds with
   tick-in-RAM).
3. Start the watchdog, if this image has one and the RAM code verified.
4. `chip::before_init`: chip checks that must precede clock setup (crystal
   start on the G0, crystal against the internal oscillator on the H723). On
   failure the clocks come up from a crystal-free fallback tree.
5. `embassy_stm32::init`, then `chip::set_interrupt_priorities`.
6. Read and clear the reset cause; hold power outputs inactive and set
   generic outputs to high impedance through the HAL.
7. Start the device tick timer (TIM2); run the checks after init (TIM2
   clock, chip checks); log the result; read back the priorities.
8. Build the two HAL halves (`BoardHal`, `BoardLink`), derive the device id,
   build the fw-core `Config`.
9. `motion::install`: split fw-core's state, latch any boot lock-out, start
   SysTick (unless the RAM code failed to verify).
10. Start the tasks and join them: the link (USB or CAN), the supervisor, the
    driver bus, the ADC, the probe, `link_work`.

**Boot checks never stop the boot.** A failure is logged and latches
`BootCheck`; the link still comes up so the board can be recovered. The one
exception is an H723 without its USB supply, which cannot run USB at all and
shows the fault on the LED only.

## Source files

| file | role |
|---|---|
| `main.rs` | boot order, task wiring |
| `motion.rs` | the motion interrupt, the two contexts, `link_work`, the overrun guard wiring |
| `hal.rs` | fw-core's traits for this board in two halves: `BoardHal` (motion interrupt) and `BoardLink` (thread mode); step output; tick statistics |
| `chip/mod.rs`, `chip/g0.rs`, `chip/h7.rs`, `chip/f1.rs` | the chip boundary: clock trees, GPIO blocks and pin modes for the early safe levels, watchdog, reset cause, USB driver, ADC, boot checks, priorities; on the F103 also the device tick (TIM2 cascaded into TIM3: no 32-bit timer) |
| `usb_link.rs`, `can_link.rs`, `outbox.rs` | the link tasks and the transmit queue; `can_link.rs` is the controller-independent part, `can_link/fdcan.rs` (G0) and `can_link/bxcan.rs` (F103) the controllers |
| `status.rs` | supervisor: watchdog feed, status LED patterns, reset cause, delayed reboot, statistics log |
| `adc.rs` | thermistor sampling task |
| `drivers.rs` | the one driver task: every driver register job, dispatched by the build-time driver table's route (`board::DRIVER_ROUTE`); the drivers' pins at boot (chip selects high, lines and module-less comm pins pulled up) |
| `driver_bus.rs`, `socket_bus.rs`, `driver_spi.rs` | the transactions: TMC2209 UART on a shared bus, or on one line per driver socket or soldered driver moved by timer-paced DMA (H723, H750); TMC5160 SPI (hardware or bit-banged) |
| `ldc1612.rs`, `i2c_bus.rs` | LDC1612 driver seams (fw-core hand-off; the I2C bus as a `BusPort`) for the shared task `kiseki_fw_support::ldc1612_task` (configure, poll, recovery; generic over `embedded_hal_async::i2c::I2c`) |
| `boot.rs` | reboot into Katapult (the request `cargo fw flash` sends) |
| `logger.rs` | the defmt logger |
| `panic.rs` | panic, HardFault and default handlers |
| `ramtext.rs` | boot copy of the tick code into SRAM |
| `sites.rs` | marks which thread-mode site is running, for lateness attribution |
| `entropy.rs` | per-boot nonce for CAN discovery |
| `neopixel.rs` | addressable-LED driver on the G0: a timer in PWM mode with DMA (chapter 7) |
| `step_events.rs` | the G0's timed step output: the TIM2 compare interrupt that plays step entries (EXPERIMENTAL, chapter 6) |

## Logging

The firmware has its own defmt logger (`logger.rs`). It uses the standard
RTT control block, so `probe-rs` decodes its output as usual. It differs
from `defmt-rtt` in three ways:

* A log line never masks interrupts while it is encoded.
* The logger never waits for a reader.
* A line that does not fit, or that another context interrupted, is
  dropped whole and counted. A later line reports the number of dropped
  lines.

No safety path depends on a log line. Trips and faults reach the host over
the protocol and show on the LED.

Every 10 s the supervisor logs tick statistics: whole-tick cost, the fast
path and each chore, and the longest entry lateness with the thread-mode site
that was running.

## Panic path

`panic.rs`: mask interrupts, force enables, STEP, heaters and PWM outputs inactive
by direct GPIO writes, turn the status LED on, log the panic (taking the
logger whatever its state), then execute an undefined instruction. The
`HardFault` and `DefaultHandler` handlers force the same safe levels and
spin. With the watchdog on, the chip resets about 0.5 s later.

## Every `unsafe`

Device crates are `deny(unsafe_code)`. Each use below is allowed on its item
only, has a `SAFETY:` comment, and is recorded in `docs/decisions.md`.

| where | what | why it is needed |
|---|---|---|
| `fw/kiseki-fw-support/src/spsc.rs` | slot write and read of `Ring`, `Sync` impl | shared storage between a producer and a consumer context needs interior mutability |
| `fw/kiseki-fw-support/src/irq_cell.rs` | `IrqCell`: the value write in `install`/`install_with`, the `&mut` in `with`, `Sync` (only on a bare-metal target with the `single-core` feature) | state owned by one interrupt without a lock |
| `fw/kiseki-fw-stm32/src/logger.rs` | the `_SEGGER_RTT` symbol, `Sync` for the RTT header and the frame-state cells, one `&mut` into a frame cell, the `defmt::Logger` impl | defmt's logger trait is `unsafe`; the control block is found by symbol |
| `fw/kiseki-fw-stm32/src/panic.rs` | `HardFault`, `DefaultHandler` | cortex-m-rt requires `unsafe fn` for these handlers |
| `fw/kiseki-fw-stm32/src/ramtext.rs` | linker symbols and the word copy and read-back in `init` | copying code between linker-defined addresses |
| `fw/kiseki-fw-stm32/src/chip/g0.rs`, `h7.rs`, `f1.rs` | NVIC priority register stores and `SCB::set_priority` in `set_interrupt_priorities` | the cortex-m API marks priority changes `unsafe` |

`kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval` and `kiseki-link`
contain no `unsafe`. The ring and cell modules are run under Miri
(chapter 10).

## Invariants

| invariant | why |
|---|---|
| the motion interrupt takes no lock and waits for nothing | step timing must not depend on what thread mode is doing |
| every shared word has one writer; no compare-and-swap | correct on the M0+ and across two cores |
| outputs are driven safe before anything that can hang | a hang in clock setup must not leave a heater on |
| boot checks and lock-outs never take the link down | the board must always be recoverable over its link |
| a lock-out cannot be cleared | the cause is not something a host can fix at run time |
| no safety action depends on a log line or on the host | the device must be safe alone |
