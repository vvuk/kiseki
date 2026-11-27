# Decision log

Entry point for "what has been decided and why". One line per decision;
`—` means no reason was recorded. Details in the linked doc. Status: DECIDED unless marked PROPOSED or OPEN.
Status `impl` = implemented in code, `design` = agreed, not implemented.
Dates: 2026-11-25 where recorded in beans; others predate the repo (design
discussion before the spike), no exact date.

## Scope and process

| decision | reason | status | doc |
|---|---|---|---|
| Klipper/Kalico as feature baseline, clean-room (no reading/porting Klipper, Kalico, Marlin, grbl) | — | rule | [overview](overview.md) |
| Licence MPL-2.0 | — | impl | `Cargo.toml` |
| Rust for firmware and core host | memory safety, performance (Klipper's Python/C is decaying and unsafe) | impl | [overview](overview.md) |
| Build structure and capability first; avoid premature optimisation; record optimisation ideas as beans | keep complexity down early | rule | [development](development.md) |
| File storage, job queue, print history, webcams not core | keep core small; maybe bundled extensions | design | [extensions-and-api](extensions-and-api.md) |

## System split

| decision | reason | status | doc |
|---|---|---|---|
| Host on small Linux machine; firmware on MCUs; multiple devices per host | — | impl (lib) | [overview](overview.md) |
| Kinematics and G-code on host | — | impl (first slice: cartesian, CoreXY, G-code subset) | [host-architecture](host-architecture.md) |
| One Rust daemon; command time vs print time split at planner, print time Rust-only | Python must not jeopardise timing | design | [host-architecture](host-architecture.md) |
| Supervisor with typed faults; queued vs immediate methods; buffer horizon | explicit error handling (Klipper weakness) | design | [host-architecture](host-architecture.md) |
| Host does not reattach to running firmware; firmware resets on host reset | — | design | [protocol](protocol.md) |

## Motion

| decision | reason | status | doc |
|---|---|---|---|
| Per-motor segments, order <= 3, fixed point, µsteps over motion ticks | compact, exact, cheap to evaluate | impl | [motion](motion.md) |
| Step generation in firmware; two generators (fixed-rate forward differencing; per-step timing on larger chips); closed loop nice-to-have | fits M0 and bigger chips | forward-diff impl, per-step design | [motion](motion.md) |
| Position continuous, not sent per segment; bit-exact shared evaluator on host | fewer bytes; host knows position exactly | impl | [motion](motion.md) |
| Hence: reliable ordered link, seq gap = fault, periodic position-at-tick check, re-anchor after halt | detect any divergence | impl except re-anchor | [protocol](protocol.md) |
| Canonical position integer; float only inside a step-timing generator | determinism across host/device | impl | [motion](motion.md) |
| Duration-scaled fractional bits per term (f1/f2/f3 formulas), common Q.55 internal | accuracy for long segments without 128-bit adds (2026-11-25) | impl | [motion](motion.md) |
| Cubic limited to 2^18 ticks, order <= 2 to 2^24 | i64 terms cannot be accurate beyond | impl | [motion](motion.md) |

## Clocks, queues, faults

| decision | reason | status | doc |
|---|---|---|---|
| Host owns time, converts per device; clock model required for every device, no fallback (2026-11-25) | streaming liveness needs predicted device time | impl | [protocol](protocol.md) |
| Cross-device sync target 25 us | placeholder | OPEN value | [overview](overview.md) |
| Bounded per-motor queue with credit; host releases only motion planned to rest | bounded memory, always stoppable | impl | [protocol](protocol.md) |
| Underrun = fault that stops the device, even at rest without end flag | moves are synchronised across devices | impl | [protocol](protocol.md) |
| Explicit end flag on last segment (`motion/end`), end-at-rest tolerance 2^-12 (2026-11-25) | distinguish clean stop from underrun | impl | [protocol](protocol.md) |
| Halt only stops; separate clear-fault re-arms (2026-11-25) | halt cannot mask a fault | impl | [protocol](protocol.md) |
| No per-segment Credit message; Credit topic is a wake-up (2026-11-25) | ack already carries credit; bandwidth | impl | [protocol](protocol.md) |
| Start on idle motor resets seq; start on busy motor = plain `BadStart` (2026-11-25) | restart after halt; no spurious faults | impl | [protocol](protocol.md) |
| Streamer probes position when a report is overdue; derived stall timeout (2026-11-25) | lost Credit costs one probe, not an underrun | impl | [protocol](protocol.md) |
| Halts through host; optional idempotent CAN halt broadcast (group + seq) as accelerator (2026-11-25) | speed without a second authority | host relay impl; CAN broadcast design (blt-q5qq) | [triggered-stops](triggered-stops.md) |
| Detailed fault behaviour | — | OPEN beyond the machine's simplest policy below | [host-architecture](host-architecture.md) |

## Simulation time (2026-11-27, blt-7rlb)

| decision | reason | status | doc |
|---|---|---|---|
| One `kiseki_time::Clock` handle (real or virtual) taken from the links; host code never reads the system clock or blocks directly (clippy `disallowed-methods`) | one host implementation for hardware and simulation | impl, PROPOSED | [host-architecture](host-architecture.md) |
| Virtual time = deterministic token scheduler: host threads stay threads but run one at a time, hand-off only at clock-aware blocking points, next runner by FIFO / (time, sequence); sim devices and link deliveries are events | determinism with the real threaded host code, no second host implementation. Rejected: single-threaded host for sims (forks the hub/machine code), free-running threads with a "quiescence" detector (simultaneous events would still race) | impl, PROPOSED | [host-architecture](host-architecture.md) |
| Host processing takes zero virtual time; this is a LIMITATION (host-too-slow, short start lead from real processing and scheduling-dependent relay latency cannot occur virtually; only the real-time tests cover them) | exact, load-independent bounds; a per-hop cost is bean ksk-7q0o (more than a few lines) | PROPOSED | [development](development.md) |
| Sim devices poll at every motion tick of their own clock (no idle skipping yet) | fidelity first; skipping needs a proof of equivalence (bean) | impl | [development](development.md) |
| CLI: `--sim` scripted runs (`gcode`, `machine "..."`) virtual by default, interactive prompt / `--pty` / `--realtime` real | fast simulation of files; real time where a human or a real link is involved | impl, PROPOSED | [development](development.md) |

### Virtual-time failure detection (2026-11-27, ksk-8azq)

| decision | reason | status | doc |
|---|---|---|---|
| Deadlock rule: periodic housekeeping threads are daemons (`Clock::spawn_daemon`: machine service, hub reader/writer) and do not count for liveness; every non-daemon participant blocked without a deadline = deadlocked, at once if nothing is scheduled, else after a stall limit (default 60 s virtual, per world) of only callbacks and daemon wake-ups | a periodic sleeper made every Machine/Hub world look alive forever; the stall limit is needed because a callback (device, delivery) can still wake a thread | impl, PROPOSED | [host-architecture](host-architecture.md) |
| Failure messages name every live participant, daemon flag, wait kind, `#[track_caller]` source location and deadline | the failing wait is found from the message alone | impl, PROPOSED | [host-architecture](host-architecture.md) |
| Optional virtual-time budget per world, default none | a daemon-free ticker still bounded when a test asks; a default budget would fail long CLI prints | impl, PROPOSED | [host-architecture](host-architecture.md) |
| A deadline event is removed when its wait ends early (in the scheduler state, deterministic) | stale deadlines made idle worlds jump time and kept `timed` > 0 | impl | [host-architecture](host-architecture.md) |
| Scheduled callbacks run under `catch_unwind`; a panic poisons the world and every participant panics with its message; a participant panic only ends that thread | a callback panic lost the run token and hung | impl, PROPOSED | [host-architecture](host-architecture.md) |
| Real-time watchdog per virtual world (default 30 s without a scheduling step, per world, none in real mode) | real sleeps, real I/O and `std` mutex deadlocks inside a world cannot be linted | impl, PROPOSED | [host-architecture](host-architecture.md) |
| No ambient `kiseki_time::{now, sleep, elapsed, spawn_scoped}`; explicit `Clock` handles only (`current()` kept as the test convenience) | the ambient functions fell back to real time on a stray thread, mixing real and virtual instants | impl, PROPOSED | [host-architecture](host-architecture.md) |
| `Hub::attach` returns `HostError::ClockMismatch` for a link on another clock (was `debug_assert!`) | release builds must not mix clocks | impl | [host-architecture](host-architecture.md) |
| A world shuts down when its creating thread ends (or `World::shutdown`): pending events dropped, other participants unwind silently; virtual `SimHandle::stop` waits (virtually) until the device ended | breaks the world -> device callback -> link -> world cycle; stop is deterministic | impl, PROPOSED | [host-architecture](host-architecture.md) |
| `--sim` virtual CLI links: 100 us delay, up to 50 us jitter each way by default | ideal links printed a 0.0 us clock uncertainty, not representative of a real link | impl, PROPOSED | [development](development.md) |

## Machine layer (2026-11-27, blt-qxvy)

| decision | reason | status | doc |
|---|---|---|---|
| Layering: `kiseki-kdl` (shared strict KDL) <- `kiseki-board`, `kiseki-config`; `kiseki-machine` (bring-up, supervisor, kinematics, planner, homing; sim printer behind feature `sim`) on `kiseki-host`; `kiseki-gcode` thin over `Machine`; CLI `--config` | config pure, machine = future core API, G-code one front end | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Machine states Disconnected / Connected / Configured / Ready / Faulted / Shutdown; moves and homing only in Ready; disable loses homing | explicit life cycle | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Any device fault, lost link, unanswered request or failure after the first segment was sent faults the whole machine: halt every reachable device (healthy ones first, the culprit's reply not awaited), lose homing, refuse motion until `recover` (clear faults, re-anchor positions, re-sync); a lost link needs a restart; anything decided before sending (bad numbers, unplannable move, step limit, clock still poor, homing approach longer than the queue) is a refusal that changes nothing; a homing approach that does not trigger is not a fault (review 2026-11-27) | simplest safe answer; moves are synchronised across devices | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Bring-up checks board hash (= `Board::hash()` of the config's board file) and link kind and refuses with "rebuild ... and flash"; also motor/input counts, queue depth >= 4, driver kind/address | firmware must match the board file the host reads | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Bring-up releases motors left enabled by an earlier session before driver setup | setup refuses enabled motors; previous state unknown | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Background clock service samples every device every 100 ms (try-lock, idle only); operations service devices from their own wait loops; the policy re-syncs stay as backstop | keeps every model within the triggered-move and move clock policies without explicit re-syncs | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Single-move planner: rest to rest, symmetric trapezoid, per device whole motion ticks (`ceil` accel, `round` cruise), discrete profile mapped exactly to one order-2 segment per phase per motor; targets whole microsteps aimed at `n + 1/2`; speed capped 0.05 below each device's `max_steps_per_tick`; segments beyond the queue streamed under credit; adaptive start lead with retry when the first start is late | exact for linear kinematics; neighbouring microstep never reached by rounding | PROPOSED, impl | [motion](motion.md) |
| Each move is its own stream started after the previous one ended, `lead` 100 ms ahead (pause between moves) | capability first; continuous streaming belongs with lookahead | PROPOSED, impl (bean) | [host-architecture](host-architecture.md) |
| Motor position model: per-motor machine-frame offset; host position `c = raw - 1/2`, motor stands on `round(c)`; every motor aligned mid-step at enable (half-step move, no step) so inverted twins stay mirrored; toolhead = least-squares forward kinematics of those microsteps; homing references pure-axis motors individually, coupled motors (CoreXY) by a shift along the axis | physical position is the emitted microstep; boot `raw = 0` is a rounding tie that split inverted Z motors by one microstep (review) | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Homing: read the endstop first (pressed: back off 2 x retract; still pressed: error), fast approach <= travel + 2 x retract, retract and final retract to absolute limit-checked positions, slow approach <= 2 x retract; Z `xy-position` inside the X/Y limits, needs X, Y homed; user verifies polarity (`endstops`) and direction before the first homing | Klipper-like baseline behaviour, overshoot not kept | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Printer config format 1 vocabulary (stepper names = axis names, CoreXY `x`/`y` = A/B, endstop on the axis-named stepper, limits/homing per `axis`, `link path=` / `interface= node-id=` / `sim=#true`, board search path) | see config.md | PROPOSED, impl | [config](config.md) |
| CAN node id N: host sends 0x100 + 2N, device 0x101 + 2N | keeps today's default pair as N = 0 | PROPOSED (no CAN firmware yet) | [config](config.md) |
| Trigger inputs only from board `input` resources (header and raw pins refused) | the firmware numbers only those | PROPOSED (bean for more) | [config](config.md) |
| G-code subset G0 (= G1), G1 XYZ F (mm/min, modal), G4, G28, G90/G91, M17, M18/M84, M114, M999; no macros, no extrusion | thin layer, every command one machine call | PROPOSED, impl | `crates/kiseki-gcode` |
| Simulator devices take motors (with TMC2209 bus/address), inputs, LEDs and board hash from the board file; simulated printer endstops follow the toolhead through the config's kinematics | bring-up checks and homing are physically meaningful on the sim | impl | `crates/kiseki-sim`, `crates/kiseki-machine/src/sim.rs` |

| Protocol 10: `Capabilities::max_steps_per_tick` (STM32 8, sim 8, both fault `Late` above it) and `kiseki/input/levels`; bring-up refuses an axis max-velocity a device cannot step (`StepRate`) | the step limit is a device fact the planner must respect; the input query is how a user checks endstop polarity | PROPOSED, impl | [protocol](protocol.md) |
| Project renamed Bullet -> Kiseki (protocol 11, 2026-11-26): crates, binaries, env vars `KISEKI_*`, USB strings `Kiseki`/`Kiseki device`, board hash domain `kiseki-board-hash-v1`, path prefix `kiseki/`; beans prefix `ksk-` for new beans (the collision renames `pin/toggle` -> `pin/schedule`, `group/alive` -> `group/keepalive` were undone in protocol 12) | user decision | PROPOSED, impl | [protocol](protocol.md) |
| Message keys (protocol 12, 2026-11-26): explicit hand-assigned 1-byte key per endpoint/topic declared next to it (`kiseki_endpoints!`/`kiseki_topics!`; request and response share the endpoint's key; endpoints 0x01.., device->host topics 0x40.., host->device topics 0x60.., error 0x00), `const` uniqueness check per direction; schema hash covers paths, keys and postcard-rpc type-schema keys; wider header keys rejected; natural names restored (`pin/toggle`, `group/join`, `group/alive`, `group/stopped`, `driver/info`) | zero wire cost (header stays 3 B, all sizes unchanged); hash-derived 1-byte keys collided on ~90% of schema changes and forced five arbitrary renames. Trade-off: keys are a manual registry (a new endpoint needs a deliberate free id; the compiler rejects duplicates) and the devices no longer accept postcard-rpc's wider keys, i.e. no interop with stock postcard-rpc tooling; rejected alternative: 2-byte keys (+1 B on every message) | PROPOSED, impl | [protocol](protocol.md) |
| A fault a device latched before the machine saw it (earlier session, e.g. `HostLost`) is reported and cleared at connect (`Machine::cleared_faults`, CLI warning); `recover()` outside Faulted asks every device and recovers if one held a fault (2026-11-26) | a stale latched fault refused every enable and `recover` could not see it | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Faulted host keeps liveness: a liveness-only service (fire-and-forget clock request every 250 ms) runs for every device with a working link, also inside `recover`'s wait (2026-11-26) | the host-loss release is for a lost host; a faulted but alive host must not drop an unbraked Z while the user investigates | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Homing validates its whole plan (both approaches queueable whole, back-offs, retract target in limits) before any motion; anything failing after motion started is a `Homing` error, not `Refused`; endstop inputs >= 32 (width of `input/levels`) refused at connect (2026-11-26) | `Refused` promises nothing was sent | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Board `simulated #true`: firmware build and real host links refuse it | the sim-only example board must never be flashed or driven | PROPOSED, impl | [board-definition](board-definition.md) |
| CLI SIGINT/SIGTERM: abort (interrupts any operation, homing approach included, promptly), halt all, release all, exit 130 always; handler installed before bring-up (a signal during bring-up shuts down once it ends); `Machine::abort` with no operation running is a no-op (flag cleared when an operation starts); Drop halts and releases (bounded); SIGKILL: on USB the port close drops DTR and the firmware stops motion at once, drivers release at the host-loss timeout; on CAN, pty or the simulator queued segments finish, then the timeout releases | no energised motors or running queues after a normal exit | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Machine API validates numbers (finite, positive feed); `Position`/`Status` per-axis `Option` for unhomed axes; G4 and CLI `sleep` at most 3600 s | no NaN full-speed moves, no panics on user input | PROPOSED, impl | [host-architecture](host-architecture.md) |

## Protocol and links

| decision | reason | status | doc |
|---|---|---|---|
| postcard encoding; Rust types in shared no_std crate are the schema | one source of truth, compact | impl | [protocol](protocol.md) |
| Schema identified by hash; host loads schema file by hash | small chips cannot store the schema | impl | [protocol](protocol.md) |
| Point-to-point postcard-rpc style per link, no routing layer; ergot held in reserve | routing unneeded for point-to-point | impl | [protocol](protocol.md) |
| Link trait = reliable ordered datagrams | transport abstraction | impl | [protocol](protocol.md) |
| CAN as plain transport with own split/reassembly framing (not ISO-TP); native CAN fast path deferred | simple, loss-detecting, fits classic CAN | impl | [protocol](protocol.md) |
| Per-link message size limits, device reports `max_message` at identify (2026-11-25) | links differ (CAN 255 B, USB larger) | impl | [protocol](protocol.md) |
| Capability negotiation at identify | heterogeneous devices | impl | [protocol](protocol.md) |
| Identify reports board hash and link kind (protocol 3, 2026-11-26) | host can tell an image built for another board or link | impl | [protocol](protocol.md) |
| USB link = standard CDC-ACM serial; datagrams framed with COBS, zero delimiters on both sides, CRC-16 (2026-11-26) | plain serial port on every OS, 1200-baud reboot convention; COBS resyncs at the next zero; CRC rejects truncated frames glued to garbage | impl, not verified on hardware | [protocol](protocol.md) |
| Host serial I/O via the `serialport` crate (MPL-2.0, unmodified dependency, no libudev) (2026-11-26) | maintained, cross-platform, pty pairs for tests | impl | [protocol](protocol.md) |
| USB-CAN bridge boards forward CAN frames; host frames and talks to each device (2026-11-25) | — | design | [protocol](protocol.md) |
| EtherCAT is a different abstraction (actuator level, CiA 402) | — | OPEN intent | [protocol](protocol.md) |

## Hardware and firmware

| decision | reason | status | doc |
|---|---|---|---|
| Run on boards people own, incl. classic CAN 1 Mbit/s | community reach | rule | [overview](overview.md) |
| Smallest targets: STM32F042 sensor-only, STM32F072 for motion | boards people own | unproven (blt-6qce) | [development](development.md) |
| "Tier" concept dropped for optional per-board `constrained` flag; what it disables undefined | — | decided; `Tier` removed from the wire (protocol 2) | [board-definition](board-definition.md) |
| Firmware runtime: Embassy | — | impl (scaffold) | `fw/README.md` |
| One firmware crate per chip family; board from board file at build | boards differ only in data | impl | `fw/README.md` |
| First target: Ender 3 + BTT SKR Mini E3 V3.0 (STM32G0B1) over USB; later Sovol SV06 Ace (GD32F425 toolboard + Linux-GPIO mainboard) | hardware on hand | in progress | [development](development.md) |
| Board definition files: standalone KDL `<id>.board.kdl`, drive host resource names and firmware build | see doc | impl (loader) | [board-definition](board-definition.md) |
| Board id only from file stem (`<id>.board.kdl`); `board { }` takes no argument (2026-11-25) | — | impl (loader) | [board-definition](board-definition.md) |
| A board lists every link it can offer (links may share pins); the device instance picks one; firmware build is per device instance (2026-11-25) | — | impl (loader, fw build.rs) | [board-definition](board-definition.md) |
| `jumper "X" on\|off` shorthand in board files (2026-11-25) | — | impl (loader) | [board-definition](board-definition.md) |
| Firmware in a separate Cargo workspace under `fw/` | host `cargo test --workspace` unaffected | impl | `fw/README.md` |
| STM32 device tick: TIM2 free-running 32-bit at 8 MHz (2026-11-26) | 125 ns resolution, wraps every 537 s, host extension window 268 s | impl | `fw/README.md` |
| STM32 motion tick: 20 kHz (400 device ticks) from SysTick; the interrupt runs `Device::poll` on the device held in a critical-section mutex, the USB task runs `Device::handle` under the same lock (2026-11-26) | SysTick's interrupt is enabled through a safe API (crate forbids `unsafe`), same SYSCLK as TIM2 so no drift; M0+ has no CAS, a critical section is the simple sound choice | PROPOSED, not verified on hardware | `fw/README.md` |
| Step output: per motion tick, DIR (+250 ns setup) then back-to-back STEP pulses 250 ns high / 250 ns low, timed on TIM2; at most 8 steps per motor per tick (160 k steps/s at 20 kHz); a larger burst is emitted in full, then a `Late` StopMotion fault on that motor (2026-11-26) | about 2.5x the TMC2209 datasheet minima; bounded tick cost; position stays equal to the evaluator's | PROPOSED, not verified on hardware | `fw/kiseki-fw-support/src/step.rs` |
| Firmware resource indices: motor i = i-th `stepper` in board order; pin j = `led`s in board order, then build-chosen spare header pins (`KISEKI_SPARE_PINS`); heaters, fans and `output`s are never plain toggle pins; spare pins are not covered by the board hash (2026-11-26) | heaters/fans are safety-relevant, `output` may switch mains | PROPOSED | [board-definition](board-definition.md) |
| Status LED is an exposed pin; the firmware blinks it until the first host toggle of it, then the host owns it (2026-11-26) | a harmless pin always present for the toggle test | PROPOSED | `fw/README.md` |
| ~~STEP/DIR driver ENABLE active while the motor has a stream~~ (2026-11-26) | — | superseded by explicit motor enable (protocol 7) | `fw/README.md` |
| Explicit motor enable `kiseki/motor/enable` (protocol 7): drivers start released, device never enables on its own; stream start on a released motor = `MotorDisabled`; release of a busy motor = `Busy`; enable while faulted = `Faulted`; halt and `StopMotion` keep drivers enabled, `Shutdown` releases all; state in `PositionReport::enabled` (2026-11-26) | holding torque between moves; Z axes must not drop on a halt or fault; safe without the host | PROPOSED, impl (sim; hardware-test-queue #26, #31) | [protocol](protocol.md) |
| Enable-to-first-step delay is host-side: the host starts at least `ENABLE_SETTLE` (130 ms) after `EnableAck::since`; the device does not enforce it (2026-11-26) | the datasheet gives no ENN-to-STEP time; 130 ms is the StealthChop AT#1 standstill figure (Rev. 1.08 p. 38); a device-side refusal would need a per-chip figure in firmware | PROPOSED, TO BE MEASURED (hardware-test-queue #26) | [tmc2209](tmc2209.md) |
| Motors are released on host loss after a timeout; the timeout is configurable and can be turned off (never released); default: released (2026-11-27, blt-pqc3) | user decision | DECIDED, impl (sim; hardware-test-queue #40-#42) | [protocol](protocol.md) |
| Host-loss details (protocol 9, 2026-11-27): detected on the device (no message with a known key for the timeout); expiry halts and releases all, latching `HostLost` (`Shutdown`) if anything moved or was enabled; a link disconnect (USB session change) stops motion at once (`HostLost` `StopMotion`) but releases only at the timeout, counted from the last host message; `kiseki/host/timeout` sets/queries `Off` or 1 s..24 h, boot default 5 s; 64-bit silence counter in `poll` (wrap-safe); configured flags untouched | release must not depend on the host; a quick replug must not drop Z; 1 s minimum = 10x the idle clock sampling | PROPOSED, impl | [protocol](protocol.md) |
| Host liveness: the idle clock service (100 ms), the streamer and triggered-move waits (fire-and-forget clock request to every device every 250 ms, `HOST_ALIVE_INTERVAL`) and driver setup (service pass between steppers) keep every device hearing from the host; printer config `host-loss-timeout` per device (seconds or "off") applied and verified at bring-up (2026-11-27) | a healthy host must never trip the timeout, also on devices not involved in an operation | PROPOSED, impl | [host-architecture](host-architecture.md) |
| Hold some motors (Z) while releasing others on host loss | — | OPEN (bean blt-vpu7) | [protocol](protocol.md) |
| Configuration before use (protocol 8): a motor with a driver register bus starts unconfigured at boot (RAM flag); enable, stream start and group join are refused (`NotConfigured` / `DriverUnconfigured`) until `kiseki/driver/configured`, which needs a successful register write since boot or since the flag changed; any write clears it; the host can unconfigure (releases the driver); motors without a driver bus are not gated (2026-11-27) | user decision: the firmware, not the host, enforces that an undefined-current driver is never energised | DECIDED, impl (sim; hardware-test-queue #30, #31) | [protocol](protocol.md) |
| The device refuses driver register writes and "configured" on an enabled or moving motor (`MotorActive`), enable during a write (`DriverBusy`); reads always allowed; reconfiguring an enabled idle motor requires release first (2026-11-27) | no mid-motion reconfiguration whatever the host does; simplest safe rule (run-current changes at standstill: bean blt-esok) | DECIDED, impl | [protocol](protocol.md) |
| Host `tmc2209::setup` validates all settings before any bus traffic, refuses enabled/moving motors, checks GCONF pdn_disable/I_scale_analog/mstep_reg_select after writing, then marks configured; a status read with GSTAT.reset unconfigures and reports (2026-11-27) | — | DECIDED, impl | [tmc2209](tmc2209.md) |
| Driver-only reset (VM dip, MCU up) is not detected by the device; only host GSTAT reads find it (2026-11-27) | no polling yet | OPEN gap (blt-svab) | [tmc2209](tmc2209.md) |
| Driver configuration split: device exposes a generic per-motor driver register bus (`kiseki/driver/info`, `kiseki/driver/reg`; device frames datagram, CRC, echo, reply check, timing); host decides registers and values (current, microsteps, chopper) and verifies (IFCNT, read-back, GSTAT/DRV_STATUS) (protocol 7, 2026-11-26) | chip knowledge stays on the host, other TMC UART chips are cheap; safety does not depend on it because drivers stay released until the host enables them | PROPOSED, impl (sim; hardware-test-queue #27-#30) | [tmc2209](tmc2209.md) |
| One driver transaction at a time; accepted requests are answered when the transaction finishes (`Device::take_driver_job`/`finish_driver_job`), others get `Busy`; board code runs the bus outside the device lock (2026-11-26) | UART takes milliseconds; the motion interrupt must never wait for it | PROPOSED, impl | [protocol](protocol.md) |
| TMC2209 UART on the SKR: USART4 full duplex (TX through resistors, RX on the line, own bytes echoed and checked), 115200 baud 8N1, >= 12 bit times idle before each datagram, SENDDELAY 2 written first (2026-11-26) | board wiring = datasheet figure 4.1; baud well inside 9000..fCLK/16; four drivers share the bus | PROPOSED, not verified on hardware (#27) | [tmc2209](tmc2209.md) |
| TMC2209 current: CS rounded down (never above the request), of vsense 0/1 the closer setting, tie -> vsense 1; GCONF.I_scale_analog = 0 (VREF unconnected on the SKR); chopper start values from the datasheet quick guide (2026-11-26) | datasheet section 9 formula; safety margin on current | PROPOSED, impl | [tmc2209](tmc2209.md) |
| Board vocabulary unchanged for drivers: `uart-bus` `mode "single-wire-resistor"` + per-stepper `driver "tmc2209" { uart-bus address= sense-ohm }`; firmware supports one driver bus per board and refuses other modes at build time (2026-11-26) | enough for the first board; strict loader stays strict | PROPOSED | [board-definition](board-definition.md) |
| Firmware drives every `heater` and `fan` pin to its inactive level right after HAL init and holds it; `output`s (PS-ON) are explicitly hi-Z (input, no pull) because their active level is unverified; none of them is exposed (2026-11-26) | pins in reset state float; guessing PS-ON's level could switch a PSU | PROPOSED, not verified on hardware (hardware-test-queue #20, #21) | `fw/README.md` |
| Panic: own handler (replaces panic-probe) masks interrupts, forces driver enables and STEP inactive and heaters/fans inactive by direct GPIO writes, logs, then `udf` (no reset: after reset pins float until init). No IWDG: a watchdog survives into the bootloader and could break Katapult/SD flashing; non-panic HardFaults and hangs are not covered (2026-11-26) | simplest sound option without `unsafe` | PROPOSED (hardware-test-queue #22) | `fw/kiseki-fw-stm32/src/panic.rs` |
| Firmware input index = board `input` resources in order; MCU pull off (board pulls are external) (2026-11-26) | covered by the board hash | PROPOSED | [board-definition](board-definition.md) |
| STM32G0 USB clock: HSI48 trimmed by CRS from USB SOF (2026-11-26) | PLL cannot give both 64 MHz SYSCLK and 48 MHz from this VCO; works without a crystal | impl, not verified on hardware | `fw/README.md` |
| USB VID/PID: pid.codes test id 0x1209/0x0001 as a PLACEHOLDER; product/manufacturer "Kiseki", serial = MCU unique id (2026-11-26) | test id is for private testing only; a real id is needed before release | PROVISIONAL (bean blt-pq1s) | `fw/README.md` |
| Assume the Katapult bootloader for now; affects only flashing (2026-11-25) | user can switch printers between Klipper and Kiseki firmware quickly | design (blt-0fv4) | [development](development.md) |
| Firmware has a low-level reboot-into-bootloader path: USB = CDC port opened at 1200 baud; CAN = magic frame caught below the protocol; plus a normal endpoint. Flash with Katapult's own flashtool (2026-11-25) | — | design (blt-0fv4) | [development](development.md) |
| Kiseki never speaks Klipper's or Katapult's protocol; bootloader may be replaced by our own later (2026-11-25) | — | rule | [development](development.md) |
| Katapult interface facts may be taken from Katapult's docs and, minimally, its source (GPL); no code copied (2026-11-26) | user-granted narrow exception; the docs do not state the RAM request | rule | [katapult-interface](katapult-interface.md) |
| USB reboot trigger = DTR falls while line coding is 1200 baud; only in a `katapult` build (other kinds ignore it, no reset); outputs off in one critical section, then Katapult request in the last 8 bytes of RAM + system reset (2026-11-26) | close-at-1200 is what `stty` and flashtool do; open-at-1200, other bauds and disconnects stay harmless; a plain reset cannot reach other bootloaders | PROPOSED, impl (untested on hardware) | [katapult-interface](katapult-interface.md), `fw/README.md` |
| The Katapult RAM slot is a plain `static` placed by the generated `memory.x` (symbol-name match + linker ASSERTs), RAM/stack end 8 bytes early; no `unsafe`, no `#[link_section]` (2026-11-26) | crates forbid `unsafe`; the ASSERT fails the link if placement breaks | PROPOSED, impl | `fw/kiseki-fw-stm32/src/boot.rs` |
| Where the host gets chip capability data | — | OPEN (blt-epcd) | [board-definition](board-definition.md) |

## Extensions, API, config

| decision | reason | status | doc |
|---|---|---|---|
| Python extensions in-process, async coroutines on one interpreter thread | — | design | [extensions-and-api](extensions-and-api.md) |
| Built-ins use extension API where possible, else "core feature" | API stays complete | design | [extensions-and-api](extensions-and-api.md) |
| Python per-move hooks upstream of planner, batched | keeps Python out of print time | design | [extensions-and-api](extensions-and-api.md) |
| Native Rust extensions = crates in a custom host build; WASM deferred | — | design | [extensions-and-api](extensions-and-api.md) |
| Python required on host; Python-free build for core testing | — | design | [extensions-and-api](extensions-and-api.md) |
| Core API (Python + Rust) under a separately declared front-end API; every G-code has a core method | — | design | [extensions-and-api](extensions-and-api.md) |
| Front-end API is a clean break from Moonraker (shim possible later) | — | design | [extensions-and-api](extensions-and-api.md) |
| Front-end wire format | — | OPEN | [extensions-and-api](extensions-and-api.md) |
| Config in KDL with includes and conditionals; host never rewrites user files; overlays with recorded base values and provenance | user files stay the user's | design | [config](config.md) |
| One expression language (minijinja) for config conditions and macros | — | PROPOSED | [config](config.md) |
| Python macros and Jinja-style G-code macros; no Klipper macro/printer.cfg compatibility | clean break | design | [config](config.md) |
| Macros are evaluated command by command with live state, not expanded once from a snapshot at macro start | each command gets up-to-date variable state | design | [config](config.md) |
| Triggered stops (homing, probing): reference is the position at the trigger tick; immediate stop, no deceleration; keepalive mandatory for groups spanning devices; host-relayed stop is a primary path | overshoot is only a physical concern; first target printer has sensor and motors on separate links | impl (local + host relay, sim only) | [triggered-stops](triggered-stops.md) |
| Triggered-stop wire (protocol 4, extended in 5 and 6): `group/join`, `trigger/arm`, `group/disarm` requests; relayed stop and keepalive as host -> device topics `group/stop`, `group/alive` (5 B, one CAN frame); `trigger/fired`, `trigger/alive`, `group/stopped` topics; armings identified by `GroupRef { group, seq }` (2026-11-26) | small, fire-and-forget relay; idempotent by (group, seq) | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Keepalive timeout set per motor device at join, alive interval per sensor at arm, both in device ticks; host defaults 10 ms interval, 50 ms timeout (2026-11-26) | about 0.5 mm extra travel at 10 mm/s after a lost device; five missed intervals before a false stop | PROPOSED | [triggered-stops](triggered-stops.md) |
| Keepalive expiry = `KeepaliveLost` `StopMotion` fault (stops the whole device); trigger stop is not a fault (2026-11-26) | lost sensor mid-move is a real failure; a trigger is the expected end | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Members of a stopped group reject new streams (`EnqueueError::GroupStopped`) until disarm (2026-11-26) | a stream start arriving after the trigger must not run | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Lost relayed stop (protocol 5, 2026-11-26): fired sensor stops sending alive and repeats `Triggered`; hub repeats the stop every 5 ms until the target reports `group/stopped` and never forwards alive after the trigger, so the device keepalive is the backstop | a single lost stop let motors run to end of travel without a fault | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Disarm of a moving group stops it; host stops all members before disarm on any error, with a drop guard (2026-11-26) | an aborted move must never keep running | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Member motors refuse stream starts until the group can stop them (first keepalive, or local trigger armed); keepalive deadline runs from the first alive (2026-11-26) | keepalive 0 cannot disable the mandatory keepalive; slow arming cannot false-fault | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Arming conflicts are refused (`GroupBusy`, `MotorBusy`, `MotorInOtherGroup` incl. stopped groups); a fresh join of the same (group, seq) resets a leftover slot; tick parameters < 2^31, alive interval >= 1 ms (2026-11-26) | no silent replacement; wrapping tick arithmetic | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Triggered moves check clock models first: re-sync if older than 1 s or uncertainty above 250 µs, refuse after 3 re-syncs; report carries reference uncertainty (2026-11-26) | the reference is only as good as both clock models | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| A device refuses a second join or arm of a live arming (`AlreadyJoined`, `AlreadyArmed`); the host lists (`group/list`) and disarms leftover armings before each triggered move (protocol 6, 2026-11-26) | a re-join could disable the keepalive of a moving motor; a lost disarm must not wedge a group id | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Clock fit uses the lower-RTT half of samples; `uncertainty()` is a bound for symmetric delay (sum of |weights| x per-sample RTT bound); triggered moves take clock samples after the move so the trigger instant is interpolated (2026-11-26) | extrapolating a short-span fit over the move was the dominant error | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Asymmetric link delay biases clock sync by half the asymmetry, invisible to round trips, and enters the reference directly (2026-11-26) | measured in the simulator (250 µs for 1.5/1.0 ms) | OPEN: measure on hardware (blt-yumy) | [triggered-stops](triggered-stops.md) |
| Host links (2026-11-26, blt-c2gb): every host link implements `SplitLink` (send/receive halves; serial on two descriptors of one port in `O_NONBLOCK` with bounded writes and no `tcdrain`; SocketCAN one shared socket); the no_std `Link` trait is unchanged | one shape for in-memory, serial and CAN; a reader can block while others send; a write to a wedged device cannot block forever | PROPOSED, impl | [protocol](protocol.md) |
| Relay hub writes (2026-11-26, blt-c2gb; review 2026-11-27): one reader and one priority writer thread per link; the relay only queues prebuilt stop/alive messages (queue of 8, one copy each); stops strictly ahead of alives (front, purge own alive, evict oldest alive when full, dropped only behind 8 stops); whoever takes a link's send lock writes queued priority messages first; ahead of a stop: the one write in progress on its link (at most the link's write timeout) and earlier stops, never another link or an alive; error paths queue stops on every link before any blocking request | a slow or stalled link must not delay the stop to another; bulk traffic must not delay a stop by more than one message | PROPOSED, impl (pty-tested) | [triggered-stops](triggered-stops.md) |
| Clock samples take the send instant right before the request's own write (inside the hub's send lock) and the receive instant from the link's reader (`recv_timeout_at`, `Client::clock_sample`) (2026-11-26) | encode time, the hub's channel hop and thread wake-up stay out of the round trip (measured 4 to 8 µs less minimum RTT over a pty) | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| A triggered move whose sensor link errors stops the group from the host at once and fails with the link error; a link error at disarm counts as unreachable (2026-11-26) | faster than waiting for the keepalive; the keepalive stays the backstop for a silent link | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Hub link failure is observable (2026-11-27): a reader link error or a dead reader/writer thread marks the link failed; sends fail and receives return the error; reader-to-client inbox bounded at 1024, oldest dropped and counted; SocketCAN sockets non-blocking | an armed move must stop and fail, not continue without a writer; a cut-off CAN message must not hold a reader | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Optional `SCHED_FIFO` for hub threads (`HubConfig::rt_priority`, default off, best effort, `thread-priority` crate) (2026-11-26, blt-nwdg) | a busy host must not add milliseconds to a relayed stop; must run unprivileged | PROPOSED, impl (benefit unmeasured) | [triggered-stops](triggered-stops.md) |
| `Halt` stays separate from groups (not "stop group 0"); it also disarms all groups (2026-11-26) | Halt works without any arming and also clears pin schedules; a special group id would leak into every group path | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| Triggered moves are queued whole up front (<= queue depth segments); trigger watched from arm, no `from_tick` (2026-11-26) | a homing move is 3 segments; avoids concurrent multi-device credit streaming while waiting | PROPOSED, impl (longer moves: blt-em7r) | [triggered-stops](triggered-stops.md) |
| Digital inputs via default methods on `Pins` (`input_count`, `read_input`); 2 group slots per device (2026-11-26) | existing HALs keep compiling | PROPOSED, impl | [triggered-stops](triggered-stops.md) |
| In macros, motion state defaults to the queued view (state when this command runs); an instantaneous view is available explicitly; sensors are instantaneous only | a macro usually reasons about where the toolhead will be, but must still be able to read what is happening now | design | [config](config.md) |
| Performance targets | — | OPEN | [host-architecture](host-architecture.md) |
