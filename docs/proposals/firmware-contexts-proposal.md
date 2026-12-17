# Firmware execution contexts (design; steps 1 and 2 built, step 3 in progress)

Status: ACCEPTED by the user 2026-11-28, including all six
recommendations of section 11 (see `docs/decisions.md`); steps 1-3 go
ahead, step 4 is decided after step 3's numbers. Step 1 (interrupt
priorities) and step 2 (the fw-core split, section 12) are built (step 2
done: cores driven one at a time in tests and the simulator, one test per
section 4 row fw-core can show; hardware #158, #159 open); section
12 lists where the build deviates from the text above, which is kept as
written. Every claim about hardware is marked **measured**
(with the number and where), **source** (crate, version, file) or
**assumed**. Device ticks are TIM2 ticks at 8 MHz (125 ns); one motion
tick is 400 device ticks (50 us) at 20 kHz. Since 2026-11-30 a G0 burst
image runs at 10 kHz (800 device ticks, 100 us; user decision, hardware
test #73) and a G0 timed image at 5 kHz: every bound below stated in P
(one motion tick) or in chore slots doubles in time on the G0 burst
build (thermal slot 400 us, host watch 800 us, trigger within 100 us);
the H723 stays at 20 kHz. The numbers below are those of the 20 kHz
design.

## 1. Problem and goals

Today the firmware has two contexts: the Embassy thread-mode executor
(USB or CAN link, supervisor, ADC, driver bus, probe) and the SysTick
exception at 20 kHz. All device state is one `kiseki_fw_core::Device` in
a critical-section mutex (`fw/kiseki-fw-stm32/src/motion.rs` `DEVICE`).
SysTick runs `Device::tick` (fast path every tick, then one housekeeping
chore of `CHORE_ROTATION`); thread mode runs `Device::handle` per datagram
under the same lock. On the Cortex-M0+ the lock is `cpsid i`
(cortex-m 0.7.10 `src/critical_section.rs`, `acquire` reads PRIMASK and
disables interrupts), so every hold delays the motion tick by its full
length.

Measured on the SKR Mini E3 V3.0 (G0B1, 64 MHz, ksk-2v2n, statistics log):

| item | device ticks | of the 400-tick period |
|---|---|---|
| idle tick, typical | 62 | 16 % |
| fast path | 33 | 8 % |
| thread-mode lock holds, typical sites | 4-14 | 1-4 % |
| `usb-handle` lock hold, worst seen | 97 | 24 % |
| worst SysTick entry lateness (attributed to `log`, blocking defmt-rtt) | ~18 400 (2.3 ms) | 46 periods |

Problems this causes:

* Motion step timing jitter equals the longest critical section anywhere
  (ours, embassy-sync channels, embassy HAL state locks, defmt-rtt).
* Housekeeping (thermal, credits, sensors, probe batches) runs inside the
  motion interrupt, so its worst case adds to the motion tick's worst case,
  and a slow chore can trip the motion overrun guard.
* One lock means nothing can run on a second core: on a dual-core chip
  (RP2040) the other core would only wait for the same lock.

Goals:

1. Motion (pins, segments, steps, triggers) owned by one context that
   never waits for another context and never takes a lock shared with one.
2. Housekeeping in its own preemptible context with declared budgets.
3. One design that maps onto interrupt priorities on one core and onto two
   cores on a dual-core chip, with fw-core unchanged between them.
4. fw-core stays HAL-independent and runs, unchanged, on the simulator in
   deterministic virtual time.
5. No safety bound in `docs/thermal.md` or `docs/triggered-stops.md` gets
   worse without a user decision (section 4 lists every change).

Non-goals: a general RTOS; dynamic task creation; automatic scheduling
("make it fit" is checked, not solved, see section 7); changing the wire
protocol beyond what the split strictly needs (none is needed, see
section 3); supporting the RP2040 in this work (section 9 is an outline);
replacing defmt-rtt (ksk-z0tu does that).

## 2. Contexts

Three contexts. "Owns" means: the only context that writes that state.

| context | name | runs | owns exclusively |
|---|---|---|---|
| M | motion | every motion tick, 20 kHz | per-motor evaluators and the consumer side of the segment queues; active/current/completed state; scheduled pin slots; stop-group runtime (armed triggers, keepalive deadlines, stopped state); STEP, DIR and driver-enable outputs; trigger input reads; the motion overrun guard; M's fault latch and M's outbox |
| H | housekeeping | 5 kHz (every 4th motion tick) | `ThermalCore` (heater and fan PWM, deadlines, checks, reports); heater and fan outputs; sensor sampling and batches; probe batch flush; host-loss watch; credit reporting; supervisor-beat check; H's fault latch and H's outbox |
| L | link and everything else | Embassy thread-mode executor | link I/O, request decode and routing, every reply for L-owned requests; configuration (`Config`, capabilities, identity, bootloader); stream bookkeeping (expected sequence, tail position, closed); group configuration mirror; driver and probe jobs and their buses; ADC conversions; I2C probe sampling; supervisor (LED, IWDG feed, log); L's fault latch; the merged transmit path |

### Single-core chip (G0B1 M0+, H723 M7, F4 M4)

ARMv6-M implements exactly two priority bits, four levels, and has no
BASEPRI (architecture fact; RTIC and Embassy docs say the same; not
re-checked in silicon). Assignment:

| level | what |
|---|---|
| 0 (highest) | M: the motion tick interrupt |
| 1 | H: a software-pended interrupt, pended by M every 4th tick |
| 2 | every HAL interrupt: USB, FDCAN, embassy time driver (TIM4 on the G0B1, TIM3 on the H723), UART, I2C, DMA |
| thread | L: Embassy thread executor |
| 3 | spare (a future async interrupt executor for L work that needs to preempt the thread executor) |

Interrupt sources:

* **M: keep SysTick.** It is a system exception whose priority is set
  through `SCB::set_priority` (cortex-m 0.7.10 `src/peripheral/scb.rs`
  line 1089, `unsafe`), it is derived from SYSCLK like TIM2, and it exists
  on every Cortex-M. A general-purpose timer would allow phase alignment
  with TIM2 compare events but adds a chip-specific timer per family for no
  measured benefit. Revisit only if SysTick jitter is measured as a problem.
* **H: an otherwise unused peripheral interrupt line, pended by software.**
  `NVIC::pend` is safe (cortex-m 0.7.10 `src/peripheral/nvic.rs` line 204);
  unmasking it (`NVIC::unmask`, line 124) and setting its priority (line
  228) are `unsafe`. The line is chosen per chip in `src/chip/<family>.rs`
  (G0B1 and H723 candidates: an unused EXTI or timer line; assumed free,
  to be checked against the board's use).

Before step 1 every HAL interrupt was at its reset priority 0, the same
as SysTick (embassy-stm32 0.6.0 sets no priority for USB or the time
driver, DMA at `Config`'s default P0, and `can_link.rs` set FDCAN IT0 to
P1). Step 1 (done) sets every NVIC line to 2 and SysTick to 0 at boot and
logs the read-back levels (`fw/README.md` "Interrupt priorities").

Residual jitter on one core: any critical section anywhere still masks M.
After the split, no Kiseki code takes one that M needs, but embassy-stm32
state locks (the FDCAN drain is a measured-by-reading example,
`can_link.rs` comment), embassy-sync channels used by L, and defmt-rtt
(until ksk-z0tu) still mask everything. On the M7 and M4 those could be
moved to BASEPRI-based masking that leaves level 0 enabled, but
`critical-section` implementations in use (cortex-m `critical-section-single-core`)
use PRIMASK, so this is not automatic (source: cortex-m 0.7.10
`src/critical_section.rs`).

### Dual-core chip (RP2040, two M0+)

| core | runs |
|---|---|
| core 1 | M only: its own timer interrupt (or a tight loop on a timer alarm) at level 0, nothing else enabled |
| core 0 | H (pended interrupt, level 1), HAL interrupts (level 2), L (thread executor) |

M on core 1 must take no `critical-section` at all: on the RP2040 the
multicore implementation disables interrupts on the calling core and then
spins on a hardware spinlock (critical-section 1.2.0 `README.md` lines 18
and 43, naming `rp2040-hal`'s `critical-section-impl`), so one held on core
0 would stall core 1. The same rule ("M takes no lock") already holds on
one core for jitter reasons, so the design is identical; only the
placement differs. H could also move to core 1 below M, but keeping H with
L leaves core 1 with a single job and makes its timing analysable.

## 3. State partition

The table assigns every field of today's `Device` (`crates/kiseki-fw-core/src/lib.rs`
line 520) and `Motor` (line 413) to an owner. "Mirror" means a read-only
copy maintained from the owner's published values.

| field(s) | owner | notes |
|---|---|---|
| `hal` | split | `MotionHal` (step, DIR, enable, toggle pins, inputs, `now`) to M; `HouseHal` (heaters, fans, `adc_read` from published values, `now`) to H; `LinkHal` (identity, driver info, probe config, unique id) to L |
| `cfg` | L | immutable after `Device::new`; M and H get the copies they need at construction |
| `motors[].eval, current_seq, current_end, active, next_sample, last_sample, stream_ticks, completed, last_completed_seq` | M | |
| `motors[].queue` | shared ring | L produces, M consumes (SPSC, below) |
| `motors[].closed, tail_position, expected_seq` | L | stream bookkeeping for `enqueue` validation |
| `motors[].reported_free, credit_due` | H | computed from M's published `completed` and the ring indices |
| `motors[].enabled, enabled_since` | M | L keeps a mirror for replies and the driver-job gate |
| `motors[].configured, wrote` | L | driver state |
| `pins` | M | L counts outstanding toggles against M's published fired count |
| `sensors` | H | |
| `groups` | split | configuration and arm validation in L (mirror); runtime (trigger checks, keepalive, stopped, reports) in M |
| `fault`, `pending_faults` | per context | each context has its own latch and its own outbound fault queue (below) |
| `topic_seq` | per outbox | each outbox numbers its own messages (see "Outboxes") |
| `counters.tx_dropped` | per context | summed by L when reported |
| `counters.bad_messages` | L | |
| `driver_job`, `eddy_probe_job` | L | |
| `host` (`HostWatch`) | H | L publishes "host heard at tick" |
| `bootloader_pending`, `host_seen`, `inputs_configured` | L | input configuration reaches M as a command |
| `thermal` | H | |
| `liveness_raised` | H (supervisor-lost) and L (motion-stalled) | each sets its own |
| `probes[].cfg` | L | |
| `probes[].latest, seq` | shared sample cell | L (probe task) writes, M reads (trigger), H reads (batches) |
| `probes[].fill, buf, last_batch` | H | |
| `eddy_probe_batch_min` | H | |
| `locked_out` | M | the guard runs in M; published as an atomic flag |
| `rotation` | H | the rotation becomes H's own (thermal, credits, host watch, sensors, probe flush, board), one chore per H run or all due ones (section 7) |
| `hint_*` | M | set by M itself when it applies a command; no other writer |

### Cross-context mechanisms

Every mechanism has exactly one writer per memory word, so nothing needs
compare-and-swap (section 5).

| information | from -> to | mechanism | capacity | when full |
|---|---|---|---|---|
| segments | L -> M | per-motor SPSC ring of `Queued` stamped with the motor's stop epoch | Q = 64 per motor (today's depth, 48 B per slot) | cannot happen: L checks `free` before pushing and the host's credit window never exceeds Q; if it did, `QueueFull` reply as today |
| motor stop epoch | M -> L | per-motor `AtomicU8`, M increments on every stop of that motor | - | - |
| completions | M -> H, L | per-motor `AtomicU8` `completed` (wrapping) and the ring's consumer index | - | - |
| motor status (active, enabled) | M -> L | per-motor `AtomicU8` bit word | - | - |
| motion commands (enable, halt-motor, pin toggle, group arm/disarm/alive, input config, clear fault) | L -> M | one SPSC queue of a `MotionCmd` enum | 16 | L awaits room (backpressure on the link receive task); M drains up to 4 per tick (bounded work) |
| pins fired | M -> L | `AtomicU16` count | - | L refuses a toggle when 8 are outstanding (`ToggleResult` as today) |
| thermal, fan, sensor, probe-stream requests | L -> H | SPSC queue of `HouseCmd` (decoded request plus header) | 8 | L awaits room |
| replies to H-owned requests | H -> L | H's outbox | see below | |
| host heard | L -> H | `AtomicU32` tick of the last host message | - | - |
| ADC values | L -> H | per-channel `AtomicU32` (12-bit value, 20-bit sequence) | 4 channels | the value is replaced; H's stale check sees the sequence not moving |
| probe sample | L -> M, H | per-probe sequence-locked cell of `AtomicU32` words, read without retrying (below) | 1 latest | replaced |
| stop requests | H -> M, L -> M | one `AtomicU32` per writer: action bits (StopMotion, Shutdown, Halt) + 8-bit generation | - | - |
| motion fault | M -> H, L | M's latch word (`AtomicU32`: fault present, severity, generation) | - | - |
| fault records for the host | each -> L | each context's outbox (faults are ordinary messages) | | dropped and counted, as today |
| guard tripped | M -> all | `AtomicBool` (exists: `TICK_TRIPPED`) | - | - |
| liveness | M -> L, H -> M, L -> H | per-context beat counters (`MOTION_TICKS` exists, `SUPERVISOR_BEAT` exists, new `HOUSE_BEATS`) | - | - |
| statistics (cost, lateness, split, lock sites) | each -> L | owner-written atomics, read and reset-by-generation by the supervisor | - | - |
| driver jobs | L only | unchanged; the enable gate reads M's status word | | |
| clock | any | TIM2 read directly (read-only hardware counter) | | |

Details that matter for correctness:

* **Segment queue and stop.** A Kiseki SPSC ring (a variant of
  `ring.rs`, in fw-support, question 2) instead of `heapless::spsc`, for one operation heapless does
  not have: the consumer discarding everything in O(1) (`head = tail`),
  which `Motor::stop` needs (ksk-2v2n measured the cost of an O(n) clear:
  2117 device ticks). Race: L may push a segment just after M discarded.
  Each entry carries the stop epoch L last observed; M increments the
  epoch before discarding and drops any later-dequeued entry whose stamp
  is older. L sees the new epoch on its next `enqueue`, resets
  `expected_seq` and requires a start segment, as today after a stop.
* **Credits.** H reads `completed` and the ring's free count and decides
  `credit_due` itself; latency unchanged (credits slot every 4 ticks).
* **Probe sample cell.** A sequence lock where the reader never spins: M
  reads seq, the words, seq again; on a mismatch or odd seq it keeps its
  last good copy and tries again next tick. Spinning would deadlock on one
  core (M preempts the writer and the writer cannot finish). A collision
  costs at most one tick of trigger latency and is counted.
* **Heater off from M.** M must turn heaters off at once on a motion fault
  (today `raise` calls `heaters_off` synchronously). M sets its latch,
  then writes every heater pin inactive through `MotionHal::heaters_safe`
  (register writes, the same as `force_safe_levels`). H writes heater pins
  "write, then check": after every write that turns a heater on, H reads
  M's latch and the trip flag and, if set, writes it off again. On one
  core M cannot run between those two instructions without H seeing the
  latch afterwards; on two cores the window is the few cycles between H's
  write and its check (Release on M's latch store, Acquire on H's load).
  H also disarms every heater when it next runs. Bound in section 4.
* **Outboxes.** Each context gets its own SPSC queue of encoded datagrams
  to the link transmit task: M 8 slots, H 8 slots, L the existing channel.
  The transmit task drains M first (Triggered, GroupStopped, faults are
  the most urgent), then H, then L. Full: the message is dropped and the
  owner's `tx_dropped` counts it (today's behaviour). Because messages
  from different contexts interleave, each outbox numbers its own topic
  messages; the protocol's `topic_seq` is per topic, and each topic is
  published by exactly one context after the split (Credit and
  ThermalReport by H; Triggered, GroupStopped, TriggerAlive by M; Fault by
  all three). Fault is the exception: OPEN question 3.
* **Fault latch and clear.** Each context latches its own first fault.
  "Faulted" (refusing enqueue, enable, heat) = any latch set; L computes it
  from the three words. `ClearFault` is a command to M and H with a clear
  generation; each clears its own latch on seeing it (unless M is
  `locked_out`); L answers with the earliest-ticked of the cleared faults.
  The reply waits for both acknowledgements (one tick for M, one H run).

## 4. Safety argument

"Today" is the ksk-2v2n code on `main`. P = 50 us (one motion tick).
H runs every 4th tick; the H budget (section 7) keeps one H run below
one P.

| safety action | today | proposed | mechanism | change |
|---|---|---|---|---|
| thermal fault (H) stops motors | same tick: the chore runs inside SysTick after the fast path; no further sample is emitted | next M tick: H sets its stop word, M reads it first thing | stop word | none while an H run finishes within the tick it started; if H overruns its budget, +1 P (50 us). H also stops heaters itself, at once, as today |
| motion fault (M) turns heaters off | at once (synchronous `heaters_off`) | at once by M's register writes; H disarms on its next run (<= 200 us + its run) | latch + `heaters_safe` + write-then-check | none for the output; disarm +<= 250 us (not a bound in thermal.md: commands are refused once the latch is visible, which is immediate) |
| host loss (H watch) | +<= 400 us after the timeout | +<= 400 us + 1 P (H halts its outputs at once, M halts motors, pins and groups next tick) | stop word with Halt bit | **+50 us on motion halt**: thermal.md (heaters) unchanged; `host_loss.rs` upper bound +501 us still holds (450). Called out for the user (question 5) |
| link lost event (`host_link_lost`) | at once, under the lock | L sends Halt via its stop word and a heaters-off command to H: motors next tick (+<= 50 us), heaters next H run (+<= 200 us) | stop word, `HouseCmd` | **heaters +<= 250 us** vs "at once" in thermal.md row 2. Called out (question 5); alternative: L also forces heater pins off directly, as M does |
| trigger stops its motors (local) | within one motion tick (~50 us) | unchanged: groups and their motors are both in M | - | none |
| probe trigger | sample stored under the lock, checked next tick | sample cell; on a write collision +1 P | sequence-locked cell | +<= 50 us only on a collision (rare, counted); otherwise none. eddy-probe.md latency budget gets a note |
| keepalive expiry | per tick | per tick, in M | - | none |
| guard trip (M overrun) | <= 8 ticks or one 64-tick window; `force_safe_levels` then `tick_overrun` | unchanged: the guard wraps M; L and H read `TICK_TRIPPED`, H stops its chores, L refuses everything that was refused | flag | none |
| H overrun (new) | n/a (chores in SysTick, counted by M's guard) | H's own guard: same rule against H's budget; trip = Shutdown, safe levels | per-context guard | new protection |
| H dead (stuck at level 1) with a heater on | n/a | M checks `HOUSE_BEATS` every 50 ms board slot; frozen for 20 ms: M forces heaters off, latches `SupervisorLost`-like fault | beat counter | new; <= 70 ms (assumed thresholds, to be decided) |
| executor (L) stuck | <= 350 ms (motion interrupt sees supervisor beat frozen) | same check, run in H (the board chore); also backstopped by M through H's beat | beat counter | none |
| M dead | supervisor sees `MOTION_TICKS` frozen: 100-150 ms | unchanged (supervisor in L) | | none |
| panic in any context | panic handler forces safe levels at once | unchanged on one core. On two cores the handler also sets a `PANICKED` flag M checks every tick; GPIO output is shared, so the forcing core's writes already hold the pins (assumed for RP2040 SIO, unverified) | flag | none on one core |

No bound in `docs/triggered-stops.md` gets worse. In `docs/thermal.md`
the only change is "link lost: heaters at once" becoming "within 250 us"
unless L forces the pins (recommended: L forces them, question 5).

## 5. Atomics and soundness on the targets

* **Cortex-M0+ (G0B1, RP2040): no compare-and-swap.** Rust's
  `thumbv6m-none-eabi` has native 8/16/32-bit atomic load and store only.
  Every mechanism in section 3 uses only `load` and `store` on words with
  a single writer; a counter is "load, add, store" by its owner, which is
  sound because nobody else stores it. No `fetch_add`, no `swap`, no CAS.
* **heapless** 0.9.4 `src/spsc.rs` lines 1-5 and 204-356: the SPSC queue
  needs only load and store, with Acquire/Release on the indices. It would
  work natively on the M0+ without `portable-atomic`. We still write our
  own ring for the O(1) consumer discard, with the same ordering pattern.
* **portable-atomic** 1.15.0 (already a dependency for `static_cell`, with
  `critical-section`): its `unsafe-assume-single-core` mode implements RMW
  by masking PRIMASK and is **unsound on multicore** (`README.md` line 161;
  `src/imp/interrupt/README.md` line 7). Its `critical-section` mode is
  sound on the RP2040 but takes the spinlock. Rule: no RMW atomics in M or
  in anything M reads; portable-atomic stays only where it is today
  (L-side `static_cell`).
* **critical-section** on one core = PRIMASK save, `cpsid i`, restore
  (cortex-m 0.7.10 `src/critical_section.rs` line 10): a few cycles of
  instructions, but the cost that matters is that it masks M for the whole
  hold. On the RP2040 (critical-section 1.2.0 `README.md` line 18): mask
  on this core plus a hardware spinlock, so a section on core 0 blocks any
  section on core 1. M takes none.
* **Ordering on two cores.** Release on the writer's publishing store,
  Acquire on the reader's load; on ARMv6-M Rust emits `dmb` for these
  (assumed from the Rust/LLVM lowering; to check in the disassembly at
  step 3). On one core `compiler_fence` would suffice but the same code is
  used.
* **Sequence-locked cell in safe Rust.** The payload is stored as
  `AtomicU32` words (a probe reading is 3 words), so a torn read is a
  detected mismatch, never undefined behaviour. No `unsafe`.
* **Where `unsafe` is necessary** (user decision 2026-11-28 allows it where
  necessary): setting SysTick's and the H line's priority
  (`SCB::set_priority`, `NVIC::set_priority`) and unmasking the H line
  (`NVIC::unmask`), once at boot, in `src/chip/<family>.rs`; giving the
  SPSC ring a `'static` split (`static mut` or `UnsafeCell` with a
  `Sync` wrapper; alternatively a one-time split guarded by a boot-only
  flag), confined to one module with a safety comment; on the RP2040,
  starting core 1 (HAL-provided, assumed). fw-core itself stays without
  `unsafe`: the ring's shared storage needs interior mutability, which in
  safe Rust means per-slot atomics (too slow for 48-byte segments) or
  `UnsafeCell`. Proposal: the ring lives in fw-support with one reviewed
  `unsafe` block, covered by a loom test on the host; fw-core receives
  `Producer`/`Consumer` handles and stays free of `unsafe` (question 2).
* **Cortex-M7 (H723) and M4 (F4).** CAS exists (`ldrex/strex`), so RMW
  atomics are available, but the design does not need them; BASEPRI
  exists and would let L's critical sections leave M unmasked (section 2);
  the M7's caches and write buffer make Release/Acquire mandatory (they
  are used everywhere anyway).

## 6. Framework choice

| criterion | (a) Embassy + plain interrupt handlers for M and H (optionally an `InterruptExecutor` later) | (b) RTIC 2 | (c) hand-written fixed-priority structure without Embassy |
|---|---|---|---|
| fit with embassy-stm32 and async tasks | keeps everything that exists | RTIC 2 can run async tasks and use embassy HALs (assumed from its docs, not vendored, unverified), but `main`, task spawning and the time driver change | rewrite of the link, USB and driver tasks |
| static checking of shared state | none from the framework; ownership is enforced by construction (each context gets its handle of each queue at boot, `Producer`/`Consumer` are not `Clone`) | strong: shared resources declared and checked at compile time (unverified) | none |
| M0+ locking | M takes no locks, so the M0+ limitation does not matter | RTIC locks on ARMv6-M mask by NVIC source masking (assumed, unverified); M would still need lock-free queues to avoid any masking | same as (a) |
| dual core | Embassy runs an executor per core (embassy-rp multicore, assumed, not vendored) | one app per core; cross-core sharing outside RTIC (assumed) | hand-written |
| `unsafe` needed | priorities, unmask, ring split (section 5); `InterruptExecutor::on_interrupt` is `unsafe` (embassy-executor 0.10.0 `src/platform/cortex_m.rs` line 171) and `start` unmasks for you (line 199) | generated by the framework | same as (a) |
| portability (F4, H7, RP2040, later RISC-V) | Embassy HALs exist for these (assumed) | RTIC supports Cortex-M and some RISC-V (assumed) | per chip |
| fw-core HAL-independence and the simulator | fw-core untouched by the choice: it exposes `MotionCore::tick`, `HouseCore::run`, `LinkCore::handle` over queues | same | same |

Recommendation: **(a)**, with M and H as plain interrupt handlers that call
fw-core, not executors. M and H do no async work: they are bounded
functions run on a schedule, and an executor adds wakers and a run queue
to every entry. Embassy stays for L. An `InterruptExecutor` at level 3
(or 1) is kept in reserve for async L work that must preempt the thread
executor (for example, the probe's I2C reads), not needed for this bean.

What would change it: RTIC becomes attractive if a measured bug class
appears that compile-time resource checking would have caught (shared
state touched from the wrong context), and if a spike shows embassy-stm32
USB, CAN and the time driver running under RTIC 2 without changes; it
still would not remove the need for lock-free queues into M.

## 7. Declared budgets ("make it fit")

No framework schedules work to fit automatically: fixed-priority
preemption guarantees that higher levels run first, not that lower levels
finish. What is possible is to declare, check and enforce.

Task table, as data in fw-support (`budget.rs`), read by the build script,
the boot check, the guards and the statistics log:

| task | context | rate | budget (device ticks) | measured today (G0B1) |
|---|---|---|---|---|
| motion tick | M (level 0) | 20 kHz | 200 (50 %) idle and moving, 4 motors | fast path 33 typical; tick total 62 idle includes housekeeping |
| housekeeping run | H (level 1) | 5 kHz | 600 per run (1.5 P), i.e. 37 % of H's 1600-tick period | chore costs from `take_split_stats` (logged, per chore) |
| link handle (per datagram) | L | as received | 400 (no deadline; budget is for starvation analysis) | 97 worst (`usb-handle` hold) |
| ADC, probe, driver bus, supervisor | L | 1 kHz / per probe rate / per job / 10 Hz | listed per task | partly logged (`sites.rs`) |

Checks:

* **Build time**: a `const` assertion that the sum of utilisations of M
  and H (budget / period) stays below a ceiling (proposed 80 %), so L gets
  at least 20 % of the core; rates divide the tick rate.
* **Boot**: a short self-measurement (M and H bodies run against an empty
  device for 64 ticks) logged and compared with the budgets; over budget
  is a warning, not a refusal (assumed useful; question 4).
* **Run time**: today's `TickGuard` wraps M (7/8 of P for 8 ticks, or a
  64-tick window at 7/8); an identical guard wraps H against its budget.
  Trip = Shutdown, safe levels, as today.
* **Back to the host**: per-task mean and maximum cost and the worst
  entry lateness, per context, in the existing 10 s log and as a new
  read-only request `kiseki/system/timing` (wire addition, changes
  `SCHEMA_HASH`; optional, question 4).

## 8. Simulator and tests

fw-core is reshaped into three cores joined by the queues of section 3:

```text
Device<H,M,Q,P> (constructor; owns the queue storage)
  -> split() -> (MotionCore<MotionHal>, HouseCore<HouseHal>, LinkCore<LinkHal>)
MotionCore::tick(&mut self, out: &mut impl Outbox) -> Tick
HouseCore::run(&mut self, now: Tick, out: &mut impl Outbox)
LinkCore::handle(&mut self, msg: &[u8], out: &mut impl Outbox)
```

`Device::poll`, `tick`, `handle` stay as thin wrappers that call the three
in a fixed order, so every existing fw-core unit test keeps compiling and
passing unchanged except where section 4 moves an effect by one tick.

The simulator (`crates/kiseki-sim/src/lib.rs`, `CoreN::service`, line
1021) runs the three cores as virtual-time events: M at every motion
tick, H at every 4th after M, L on message arrival. That is exactly the
firmware's order when nothing is late. Adversarial interleavings are
tested deterministically by a schedule hook in virtual time: L's
`handle` split at every command push (a test may run M or H between
L's push to the segment ring and its push to the command queue), H
delayed by up to its budget so M runs in between, and the probe cell
written mid-read. A model-checking test of the ring and the cell with
`loom` on the host (dev-dependency only) covers the two-core orderings.

Must keep passing unchanged: `cargo test --workspace` (in particular the
bit-exact mirror tests, `kiseki-host/tests/*`, the triggered-stop and
thermal suites), with the expected timing changes listed in section 4
only. Bit-exactness is untouched: the evaluator and the segment content
do not change; only who holds the queue changes.

## 9. Dual-core specifics for RP2040 (outline, unverified)

Superseded where they differ by
[rp2040-motion-proposal.md](rp2040-motion-proposal.md) (section 12 there
lists the differences: the device tick, code placement, the critical
section in the tick, the panic force).

Not a supported chip. What it would need, none of it checked against
source (embassy-rp and rp2040-hal are not vendored here):

* HAL: embassy-rp for USB, I2C, UART, ADC; a new `src/chip/rp2040.rs` and
  probably a separate firmware crate, since `kiseki-fw-stm32` is
  STM32-specific.
* Clocks: 125 MHz system clock assumed; the device clock from the 1 MHz
  microsecond timer is too coarse for 125 ns ticks, so a PWM slice or the
  system tick counter would be needed (unverified).
* Step output: SIO GPIO set/clear from core 1; PIO state machines could
  generate step pulses without CPU time (a later option).
* Flash and XIP: code runs from external QSPI flash through a cache; a
  cache miss stalls the core for many cycles, and flash writes (none in
  normal operation) stall both cores. M's code and data must run from
  RAM (`#[link_section = ".data"]`-style placement for the M path and the
  fw-core functions it calls), and the inlining fat LTO does makes the
  placement a whole-call-tree question (bean ksk-4tqw already tracks the
  static fast-path check).
* Core 1 start, its stack and vector table, and the `critical-section`
  implementation for multicore come from the HAL.
* The board-file format needs an RP2040 variant (pins, no AF numbers).

## 10. Migration plan

Each step lands on `main` on its own, keeps all checks green and is
measured on the SKR Mini before the next starts.

| step | content | size | gate (hardware measurement) |
|---|---|---|---|
| 1 (done, impl; hardware #155 owed) | Priorities: set every HAL interrupt to level 2 and SysTick to 0 explicitly (`unsafe` in `chip/`); no state change | S | worst SysTick lateness with defmt non-blocking: expect only lock holds and HAL critical sections to remain (#151 re-run) |
| 2 | fw-core: split `Device` into `MotionCore`, `HouseCore`, `LinkCore` over the queues, all three still called from today's places under today's lock (wrappers); simulator drives the three cores; loom tests for the ring and cell | L | none (behaviour equal); host tests green; tick cost unchanged within 10 % (#148 re-run) |
| 3 | Firmware: M in SysTick without the device lock (only its core and queues); L calls `LinkCore::handle` without masking M; H still called from SysTick | M | M lateness max < 5 us (40 ticks) under USB load; `usb-handle` no longer delays M |
| 4 | H to its own pended interrupt at level 1 with its guard and the H-dead check in M | M | H cost and lateness per chore logged; thermal tests #51-#60 re-run on the bench |
| 5 | Budget table, build-time and boot checks, `kiseki/system/timing` if agreed | S | numbers match the 10 s log |
| 6 (later) | RP2040 port (section 9) | XL | separate bean |

Parallel: step 1 and step 2 touch different crates and can run in
parallel; steps 3 and 4 depend on 2. ksk-z0tu (logger) is independent and
removes the largest measured lateness source on its own.

Risks and containment:

* A missed cross-context access compiles silently in a refactor: step 2
  makes the cores separate types that cannot reach each other's state,
  so the compiler enforces the partition inside fw-core.
* Ring or cell ordering bugs: loom tests, plus the simulator's
  adversarial schedules; one `unsafe` block under review.
* A safety action losing its "at once": section 4 table becomes a test
  list; each row gets a fw-core or sim test that asserts the bound.
* Stack: three contexts nest (M on top of H on top of L); worst case =
  sum of the three frames; the fw/README "Stack" method is re-run at
  steps 3 and 4.

Deliberately left out: BASEPRI masking on M4/M7, PIO step generation,
moving probe I2C into an interrupt executor, changing the motion tick
rate.

## 11. Open questions for the user

1. **Is the split worth it now?** Recommendation: yes for steps 1-3 (M
   without the lock is the change that removes step jitter from every
   other piece of code and is the precondition for two cores); step 4
   after step 3's numbers, since with today's rotation housekeeping costs
   are small (measured 62/400 idle).
2. **One `unsafe` block in fw-core** for the SPSC ring's shared storage
   (alternative: keep the ring in fw-support and pass handles into
   fw-core). Recommendation: put the ring in fw-support (already holds
   host-testable firmware pieces) so fw-core stays free of `unsafe`.
3. **Fault topic sequence across contexts**: three publishers of the
   Fault topic. Recommendation: route M's and H's fault records through L
   (a small SPSC each), so Fault has one publisher and its sequence stays
   gap-free; M's Triggered and GroupStopped stay on M's own outbox.
4. **Timing on the wire** (`kiseki/system/timing`, schema change) and the
   boot budget check as warning only. Recommendation: log first (step 5),
   wire request when the monitor wants it.
5. **The two changed bounds** (host-loss motion halt +50 us; link-lost
   heaters +250 us unless L forces pins). Recommendation: accept the
   +50 us; have L force heater pins off directly on link loss so that
   bound stays "at once".
6. **H rate and policy**: one chore per H run at 5 kHz (today's rotation
   moved as is) or all due chores per run at a lower rate. Recommendation:
   keep the rotation unchanged in step 4 (no timing changes in tests);
   revisit with measurements.

## 12. As built: step 2 (ksk-dhie)

Code: `crates/kiseki-fw-core/src/{motion,house,link,shared}.rs`, ring in
`fw/kiseki-fw-support/src/spsc.rs`. `Device` keeps its public API and is
the step-2 wrapper: each entry point runs its core, then `settle` lets M,
then H absorb (commands, stop words, acknowledgements) and L collect the
fault records and H's messages, so behaviour equals the single lock.
Board code moving to separate contexts calls `MotionCore::fast_path`,
`HouseCore::housekeeping`, `LinkCore::handle` with their ports instead
(step 3: needs `pub` entry points on the cores, today `pub(crate)` behind
`Device`, and ports that hold their ring ends, split once from a
`'static` `Shared`; in step 2 a port holds the whole `Shared` exclusively
and builds its ends on demand, `Shared::motion`/`house`/`link`).

Since step 3 landed, `Device` is no longer in any firmware image or the
simulator: it is the fw-core test harness only (audit finding 14, the
bean `ksk-debz` fix round fenced `Device`, `schedule.rs`,
`Shared::motion`/`house`/`link` and the settle helpers behind `cfg(test)`
and removed the now-unused `schedule` feature and the `Shared::announced`
flag).

Mechanisms as built (section 3 table, differences only):

| item | as built |
|---|---|
| single-writer words | grouped by writer (`MotionWords`, `HouseWords`, `LinkWords`); every setter takes the writer's token (`MW`, `HW`, `LW`), carried only by that core's port |
| stop requests | one `StopWord` per core: four byte counters (stop motion, halt, release, heaters off), stored whole by the owner; readers act on every byte that moved. Also used for "heater off" M -> H and L -> H (no `HouseCmd` for it, never full) |
| stop epoch | `AtomicU32` per motor, +2 per stop, odd while M writes the stop position (4 words, an i128); L resets `expected_seq`, `closed` and `tail_position` from it on its next enqueue. Segments carry the epoch L saw; M drops older ones and continuations for an idle motor |
| stream start | the start tick travels in the segment (`Queued::start`, the slot stays 48 B); M activates on a moved push counter |
| motion commands | 16-slot ring; M answers forwarded requests itself (enable, position, halt, toggle, group join/arm/disarm/list); L passes its own facts (gated, write pending) in the command and publishes the rest (gate mask, socket job taken, inputs configured) |
| housekeeping commands | 8-slot ring; H answers thermal, sensor and host-timeout requests |
| H's messages | thermal reports, credits, sensor batches go to L as data (8-slot ring); L serialises (coordinator note 2026-11-28, 442-tick thermal slot). H's request replies are still serialised by H (to move in step 4) |
| credits | M decides "a quarter came free" against the free slots L last reported (`LinkWords::reported_free`, written by L's enqueue acknowledgement and by every Credit L sends) and kicks a per-motor counter; H builds a Credit when kicked, L rebuilds it from the ring fill and completed count when it sends it. (A deferred snapshot overwrote a newer acknowledgement in an earlier build of this branch: an underrun under interleaving found by `tests_schedule`. The bug came from this branch's deferred sending; `main` builds and sends a Credit in one tick under the lock and never had it.) H hands no second Credit for a motor while one is unsent (`LinkWords::credit_done` against H's hand count), and drops a Credit owed only for kicks the sent one covered (L records the kick count it read before building it, `covered_kick`): deferred sending never sends more Credits than `main` (test `starved_link_work_sends_no_more_credits_than_firmware_order`). Kick and lost counters are 32 bits (read only when the total moved) |
| topic sequence numbers | one device-wide counter (`shared::TopicSeq`) for every topic, whether M or L serialises it, as on `main` (the first build counted per core: duplicate numbers across topics on the wire). The one word with two writers; sound in step 2 (both inside the device lock). Step 3 (decided): L's merged transmit path stamps the 1-byte sequence into each topic datagram as it enters the link; M and H queue with a placeholder; one writer, wire unchanged (`docs/decisions.md`) |
| faults | M and H push records into 4-slot rings, L publishes (one publisher, user decision); L latches the first `StopMotion`+ record, a lock-out record replaces it (M publishes a lock-out count before the record) |
| probe cell | `SeqCell<6>` (configured, stale ticks, reading kind and value, tick, sample count), L -> M only; batches stay in L (`EddyProbeFlush` is L's) |
| link lost | L forces every heater pin off directly (`heaters_safe`) and requests halt and heater disarm; wired now through the one HAL; step 3 needs heater pin writes in L's HAL |
| H write-then-check | `Guarded` wraps H's HAL for the thermal run: an on-write is undone when an unabsorbed heater-off request or the lock-out is visible |
| `GetClock` timestamp | read in `Device::handle` before decoding (first statement), passed into `LinkCore::handle` |
| news bumps | every ring push goes through one port method that pushes and bumps the reader's news word (`push_seg`, `send_m`, `send_h`, `hand`, `push_fault`); the bump functions are private to `shared` |
| settle | the step-2 wrapper settled on every entry point; since it became test-only (audit finding 14) it always settles, with no `unsettled` flag, so an entry point that does not settle itself (`halt`, job calls, the schedule calls) is taken in on the next entry by construction |
| keepalive renewal | L stamps the arrival tick into `MotionCmd::GroupAlive`; M renews from it (from its own intake tick the deadline ran one tick late when M took the renewal in a tick later) |
| adversarial schedules | the test-only `schedule.rs` (`Device::run_m`, `run_h`, `run_l_handle`, `run_l_work`, `run_l_eddy_probe`); `tests_schedule.rs` (random interleavings with L starved up to 250 ticks against the firmware order: same steps, last Credits, gap-free topic numbers, no rejection, fault or drop; TX full; stop between push and intake; stop racing a refill; ring edges; bounded drain; safety rows); simulator `SimSchedule::Interleaved`, `kiseki-host` `e2e::interleaved_cores_stream_bit_exactly`. OPEN for step 3: L validates stream starts against M's published group state, so a stream start sent right after the first GroupAlive (a topic, no reply) before M took it in is refused (`GroupNotArmed`; Join and Arm are answered by M, so the host's next request already sees them) (bean ksk-gati; test `ctx_keepalive_expires_in_m_without_h` steps M in between) |
| model checking | not `loom` (it needs `cfg(loom)` atomics swapped through the no_std crates); instead an exhaustive operation-sequence test against a model queue (capacities 1-3, every sequence of 9 operations) and two-thread tests, both under Miri (ring, seqlock cell) |

### Tick cost rework (hardware gate failed on the first build)

Measured on the SKR Mini (coordinator, 2026-11-28, interim image): idle
tick typical 253-267 device ticks against 62 on `main`, fast path 126
against 33, every housekeeping slot about +145. Cause (instruction traces
of an idle `Device::tick` in QEMU, `mps2-an385`, thumbv6m code): not
critical sections (every atomic is a native load or store), but the
intake: `MotionCore::absorb` inlined its whole command handler into the
fast path, whose loop preheader computed and spilled about 100 addresses
on every call (120 instructions with nothing queued); `HouseCore::absorb`
the same (about 100); ports with up to 10 references built and stored on
every entry; and a full settle (M, H and L intake) after every chore.
Changes:

| item | as built |
|---|---|
| news words | each writer bumps one wrapping counter after every publication a reader's intake takes in: L `news_m` (stop requests, segment pushes, motion commands) and `news_h` (stop requests, host heard, acknowledgements, lost Credits, house commands); M `news` (stop requests, credit kicks, fault records); H `news` (stop requests, fault records, messages for L). Loaded `Relaxed`; a reader that sees a change issues `fence(Acquire)` before reading what it announces |
| intake | inline nothing-new check, everything else out of line (`absorb_news`, `#[inline(never)]`). M: its `busy` byte (any hint or a command backlog), L's `news_m` and H's stop word against the seen values; idle: no port is built and M's fast path is skipped. H: L's `news_h` and M's `news` |
| bounded drains | a drain that stops at its bound (`CMDS_PER_TICK`) sets `backlog`, so the next intake looks again although the news word did not move |
| wrapper | the fast path lets H and L take in only when M's `news` moved during it; a chore is followed by a settle only when H's `news` moved; no H intake before a chore (every entry point settles before it returns: asserted in tests), settle re-runs H's intake after L acknowledged sent Credits |
| ports | hold `&mut Shared` and a token; ring ends and words are built on demand by accessor methods |
| Credits chore | `credit_any` skips the per-motor scan when nothing is due |
| link work | `Device::set_link_deferred(true)` (firmware): H's messages (thermal reports, Credits, sensor batches) are not serialised in the motion interrupt; the interrupt signals the `motion::link_work` thread-mode task (`Site::LinkWork`), which calls `Device::link_work_step` (one message per device-lock hold; the whole batch held it 306-353 device ticks on hardware) until nothing is pending. Worst-case Credit delay: 200 us plus the thread-mode latency; see `docs/decisions.md`. The thermal slot no longer depends on a host being connected (the report is built in H, serialised in thread mode). Tests and the simulator keep the immediate mode |
| discarding entry points | `host_link_lost`, `raise_fault`, `clear_fault`, `tick_overrun`, `lock_out`, `supervisor_lost`, `motion_stalled` settle through `settle_quiet`: L sends nothing there (H's queued messages wait for the next entry with an outbox; fault records stay queued in L), and tests assert that no core asked the discarding outbox for room |
| profile phases | `TickPhase::MotionIntake` (first) and `TickPhase::HouseIntake` (after groups) added; `tick-profile` names `m-intake`, `h-intake` |

Instruction counts, idle `Device::tick` (nothing configured; QEMU trace,
4 motors, mock HAL, bench outside the repo): main 107-151 per tick, the
first build 505-1635, now 136-197; estimated cycles (Cortex-M0+ timings)
mean 140 on main, 166 now including two more profile marks. The
nothing-new fast path loads M's `busy`, L's `news_m`, M's seen value, H's
stop word and M's seen copy (no store, no barrier), then the clock, then
L's pending-fault queue; a chore with nothing to do loads H's `news`
before and after. Not measured on hardware (#158).

### Step 2 status (2026-11-28)

Done: the split, the adversarial schedules (simulator `Interleaved`,
`tests_schedule`), the safety-table rows that live in fw-core, the
tick-cost rework (hardware gate passed 2026-11-28 on the SKR Mini: idle
typical 52 against 62 on `main`, fast path 24-25 against 33; queue #158),
and the review's fixes:

| finding | as built |
|---|---|
| `sync_epoch` gave up after 64 tries and enqueued with the old epoch (acked, then dropped) | it returns `false` and the enqueue is refused with `QueueFull` (retryable, nothing pushed). After the push L fences (SeqCst) and re-reads the epoch; if a stop landed in between, the enqueue is refused the same way. M fences between publishing the stop epoch and its discard, so either L sees the new epoch or the discard sees the push: an acknowledged segment is never dropped as stale. Deviation: the wire has no `Busy` error (adding one changes `SCHEMA_HASH`); step 3 adds `EnqueueError::Busy` and the host retries it (today the host treats `QueueFull` as an error, which cannot happen under the step-2 lock) |
| old-epoch entries pushed after a stop while the motor is idle | M already drops them on intake (`MotionCore::scan_starts`, on the moved push counter). Remaining window in step 3: between L's push and M's next tick L counts the entry, so a stream start in that window gets `BadStart` (one motion tick). Test `stale_entry_pushed_across_a_stop_is_dropped_on_intake_while_idle` |
| repeated Credits while L's send lags | see the credits row above |
| ring ends split per access through `&mut Shared` | sound for step 2 only. Step 3 splits once at start-up on the `'static` `Shared` and moves each end into its context; `Shared::split_ends` (test only) is that shape for the segment rings, exercised by the two-thread test `ctx_two_threads_never_acknowledge_a_dropped_segment` under Miri |
| 8-bit stop and kick counters alias after 256 bumps | kick and lost counters widened to 32 bits (read only after a total moved: no idle-path cost); the stop word keeps its four byte counters (its whole word is the readers' one-load nothing-new check) with the bound documented on `StopWord`: 256 requests between two reads cannot happen (readers take it in every motion tick or H slot) |

Step 3 must do (besides moving M and H into their interrupts):

1. Ports that hold their ring ends and `&` words, split once
   (`Shared::split_ends` extended to every ring); `pub` core entry points.
2. `EnqueueError::Busy` for an unsettled epoch and a push that raced a
   stop (schema change), handled as retryable by the host.
3. `TopicSeq` with one writer (decided: L's transmit path stamps it).
4. Bean ksk-gati: a stream start right after the first `GroupAlive` is
   refused until M took the alive in (L validates against M's published
   group state).
5. A two-thread test of `LinkCore` against `MotionCore` through their
   ports (today only the shared-level enqueue/stop protocol runs on two
   threads; `tests_schedule` interleaves whole entry points).
6. Board-side rows not in fw-core: H overrun guard, H dead and L stuck
   beats, panic rows; on hardware, `link_work` with TX full (#158, #159).

## 13. Step 3 status (2026-11-29, branch `ctx3`)

Built in fw-core, the simulator and (round 2) the firmware: SysTick runs
M and H without any lock thread mode can hold. Not yet measured on
hardware (hwtest 167).

| item | as built |
|---|---|
| ports | `Shared::split(numbered)` splits every ring once (`Ports`); ports hold their ends and `&` words. `Device` splits per entry (`numbered`: M numbers its own topics, one context at a time); the split contexts split once on a `'static` `Shared` |
| contexts | `ctx::split` -> `MotionCtx` (motion interrupt: M's fast path, H's intake and one chore; `intake_only` for the tripped guard) and `LinkCtx` (thread mode: `handle`, jobs, `pump`). No lock between them; nothing M uses can be held by thread mode |
| M's and H's output | an 8-datagram SPSC transmit ring (`shared::TX_RING`), topics refused while no more than `REPLY_RESERVE` slots are free; L's `pump` moves it to the link in order |
| topic sequence | one writer: L stamps the 1-byte seq into each topic datagram as it leaves the ring (M's carry a placeholder); wire unchanged |
| reply order | board code handles the next request only while `LinkCtx::ready()` (no forwarded command untaken, the ring empty); a forwarded request waits at most one motion tick (M) or H slot. Closes ksk-gati: the alive is taken in before the stream start is validated (test `ctx_stream_start_right_after_the_first_alive_is_accepted`) |
| `EnqueueError::Busy` | not added (decisions.md): unreachable on one core in a healthy run; two cores need it |
| faults | L publishes fault records after the first host message only, and before H's messages in each pump |
| link loss | L forces heater pins off itself (`LinkCtx::host_link_lost`, unchanged from step 2; the firmware's link half of the HAL must provide the register writes) |
| lock-out from thread mode | `LinkCtx::lock_out` forwards `MotionCmd::LockOut`; M latches it on its next tick |
| tests | `tests_ctx.rs`: forwarded reply order, gap-free topic numbers across M and L, ksk-gati, boot lock-out, and a two-thread `LinkCtx`/`MotionCtx` stream (bit-exact against `Device`, under Miri with the `ctx_` filter); `ctx_group_stop_is_not_held_behind_a_queued_topic` (a queued topic does not hold a request back; `ready` waits only for M's replies). The simulator (`kiseki-sim`) runs the two contexts, so every host end-to-end test runs these types, but L's `handle` + `pump` run whole between ticks, also under `SimSchedule::Interleaved`: nothing in the simulator preempts L mid-operation as SysTick does (a limit, kept: the preemption hook is test-only and runs M on a second thread, while the simulator's two contexts share one HAL value). That is covered in fw-core instead: `tests_ctx_schedule.rs` (ksk-pwpe) runs `MotionCtx`/`LinkCtx` with the interrupt (M, H, or a whole tick, seeded) run **inside** L's operations at its preemption points (`preempt.rs`: before each write of L's shared words, after each segment or command push, between the pump's copy, its topic-number advance and the ring pop; compiled only in tests), M and H on their own thread in strict hand-off, so each schedule is deterministic: streams bit-exact with Credits conserved and gap-free topic numbers, a fault raised mid-operation reaching the host before the stop Credit, halt mid-stream, session end mid-operation, stream start right after the first GroupAlive, the board outbox refusing everything for 200 ticks while a trigger fires and Credits are due, the transmit ring at its topic limit (6 of 8) with the reply still fitting, M and H publishing their words before the pop, and the refused-tick lock-out. The `Device`-based `tests_schedule.rs` keeps only core-level cases (ring edges, stop epochs, lock-out re-send, bounded drain, starved link work). Triggered now leaves through one task hop more (ring, `link_work`, TX): one executor poll; the trigger tick itself is M's (#167 measures the wire latency) |

### Firmware (round 2)

| item | as built |
|---|---|
| ownership | `motion.rs`: `Shared` in a `StaticCell` (.bss), split once at boot; `MotionCtx` + the board's motion half + guard + supervisor watch in `MOTION`, an `IrqCell` (`fw-support::irq_cell`, the one new `unsafe`), used by SysTick alone (thread mode only with interrupts masked, at bootloader entry, or when the interrupt never started); `LinkCtx` + the link half in `LINK`, an embassy `ThreadModeRawMutex` mutex (masks nothing) |
| HAL halves | `hal.rs`: `BoardHal` (motion: STEP/DIR/enable, toggled pins, input reads by IDR, heaters/fans, ADC, tick statistics) and `BoardLink` (identity, driver/socket line info, input configuration through the slots' `Flex`, status LED, heater pins forced off by BSRR on link loss or an L fault). Both implement every fw-core trait; the link half's motion-only methods do nothing. MODER/PUPDR are written only from thread mode, so input configuration never races the interrupt |
| receive rule | USB and CAN receive loops handle a request only once `motion::link_ready` (pump the ring into TX, `LinkCtx::ready`) and a TX slot is free; a busy wait with `yield_now`, at most a motion tick while TX has room. Motion interrupt not started (boot check): thread mode runs `intake_only` itself |
| session end | `motion::end_session`: cancel jobs and `host_link_lost`, then wait (busy, at most 2 ms) until M and H ran twice and took every forwarded command in, dropping what they answer, then clear TX: nothing of the old session reaches the new one |
| transmit | `link_work` (woken by SysTick when the ring, fault records or H's messages have something, and on the probe flush slot) pumps into TX; TX is filled in thread mode only |
| statistics | the tick's maxima and means stay plain values in `BoardHal`; thread mode asks for a snapshot (`hal::STATS`, `fw-support::mailbox`: request word thread mode's, acknowledgement and words the interrupt's) and waits at most four motion periods; the interrupt copies, resets its maxima and acknowledges after its guard check. `tick-bench` pages and the 10 s log fold snapshots into their windows as before. Per-site "lock holds" now measure the thread-mode link lock, which no longer holds M off |
| tick code | the fast path is inlined into `SysTick` (in SRAM with `tick-in-ram`); the chore is `motion::run_chore` (out of line, flash), replacing `Device::fast_path_busy` in `RAMTEXT_FUNCTIONS` and `check-tick-code.sh` |
| `Device` | no longer in any firmware image or in the simulator; now `#[cfg(test)]` (audit finding 14), kept in fw-core as the test harness of its functional suites (`tests.rs`, `tests_thermal.rs`, `tests_groups.rs`, `tests_driver.rs`, `tests_eddy_probe.rs`, `tests_host.rs`, about 180 tests: moving them is a port of their own) and the two-thread test's bit-exact reference. The order-sensitive safety tests (host-loss expiry: halt, release at the driver pins, heaters off, one fault; expiry with a stream running and a stop group joined: stream stopped, group cleared; link loss; heater deadline expiry; thermal fault: heater off, motion stopped, fault through L) run in `tests_ctx_host_loss.rs` on the split contexts |
| tick code (follow-ups) | H now publishes its words (`heaters_active`) before it pops a command, as M does (ctx3c minor 1). SysTick's growth in step 3 was not all on rare paths: `publish_summary` runs once per forwarded command M applies (bounded by `CMDS_PER_TICK`); the refusal latch moved the tripped path out of line (SysTick 3,389 -> 3,338 instructions) |
| second user | `IrqCell::with` gives `None` to an access during another; each such refusal is counted (`motion::cell_refusals`, an error in the supervisor's 10 s log); a refused motion tick forces the safe levels and is noted in `TICK_HOLD` (`fw-support::irq_cell::TickHold`, written by SysTick only); the next tick that gets the state latches `FaultCode::InternalError` (`detail` = `INTERNAL_TICK_REFUSED` + the refusal count) through `MotionCtx::lock_out` before its body runs, so the stream does not go on with that tick's steps lost: motion, enables, heating and configuration refused until reset, link up, LED fast blink (any latched fault; ksk-q35o, PROPOSED). Hardware test image: `refused-tick-test` (#168); `all_off_masked` falls back to `force_safe_levels`. `Sync` needs the fw-support feature `single-core` (a dual-core chip needs a cross-core claim instead) |
| lateness (bench) | the entry lateness is split at the end of the previous body: `late_max` (with its site) counts from max(expected, previous end), the part before it is the tick's own overrun (`late_own`, no site). Once the core is free only masking or another exception delays SysTick, so `late_max` is also the longest masked stretch seen. Normal image: the whole lateness, as before. Snapshot not answered: `stale` |

Thread-mode interrupt-masked sections left (SKR image, instructions
from `cpsid` to the restoring `msr primask`/`cpsie` in address order, a
rough bound, not a path count): the TX channel's `try_send` with its
65-byte copy (`ChannelOutbox::commit`, 44), `outbox::end_session` (30-32; `Channel::clear` now once per session
end plus only when TX is full during the wait),
`poll_room` (21), `grant_topic` (5-7), the `LINK_WORK` signal wait and
the executor's run queue (3-13), embassy's time queue insert
(`_embassy_time_schedule_wake`, 217), defmt acquire/release (75/42),
embassy USB driver state (20-58), `Flex` reconfiguration (17-30), boot
only (init, `StaticCell`) and the bootloader-entry section before the
reset. H723 with socket lines: since ksk-exc3 the line is moved by
timer-paced DMA, and the only masked section is the two timer starts of a
transaction (a few cycles; before, one byte time, 87 us, per transmitted
byte and up to 1.41 ms per reply). 1 device tick = 8 CPU
cycles on the G0, so the TX copy is about 10 device ticks; whether
anything still delays SysTick by more than a few tens of device ticks is
for the bench run to show (entry lateness, lost ticks).
