# Prior art: Prunt and printhor

Study of two MIT-licensed motion-control projects against Kiseki's plans,
done 2026-11-25. Approaches only; no code was copied. Source marks:
**[code]** read in source, **[docs]** from their docs/README/site,
**[inf]** our inference.

Snapshots: Prunt `github.com/Prunt3D/prunt` at commit of 2026-11-16;
printhor `github.com/cbruiz/printhor` at commit of 2026-11-25.

## Licensing (what we may look at)

| repo | licence | notes |
|---|---|---|
| Prunt3D/prunt | MIT (`COPYING`); `alire.toml` says `MIT AND BSD-3-Clause-Open-MPI` | `src/prunt-lapack-*` derived from reference LAPACK (BSD). **`dimension_check/` is GPLv3** (own `COPYING`) — a build tool; do not read. |
| Prunt3D/prunt_board_2_software, prunt_board_3_software | **GPLv3** | contain the board firmware, the host-board protocol and a `kalico/` fork. Not studied. |
| Prunt3D/prunt_simulator (separate repo) | **GPLv3** | the `prunt_simulator/` dir inside the core repo carries MIT headers. |
| Prunt3D/kalico_for_prunt_board_*, Prunt3D/gcc | GPL | not studied. |
| Prunt3D/usb_serial_firmware_for_prunt_board_3 | MIT | not studied (USB-UART bridge). |
| Prunt3D/prunt_notebooks | no licence file | not studied; titles: "Feedrate Profiles", "Pythagorean-Hodograph Splines". |
| cbruiz/printhor | MIT (`LICENSE`) | submodule `libs/async-gcode` (cbruiz/async-gcode) MIT. |
| printhor GPL-derived content | — | `printhor/src/bin/motion/input_shaping.rs` states its shaper formulas come from Klipper's `shaper_defs.py`; `s_plot.rs` and `motion_config.rs` use "Klipper's score"; `pressure_advance.rs` and `tasks/task_trinamic.rs` describe themselves as following Klipper/Marlin behaviour. **Treat these files as off-limits.** Shapers are in the open literature (Singer & Seering), use that instead. |

Consequence: Prunt's host-board wire protocol and firmware step generator are
GPL and unknown to us. Only the MIT core's side of that interface is described
below.

## Prunt

**What it is.** Host-side motion controller in Ada/SPARK, by Liam Powell,
since 2024-05, actively developed (daily commits in Nov 2026, ~144 k lines in
`src/`). Runs on Linux (aarch64/x64 single binary) and drives its own
Prunt Board 2/3 (6x TMC2240, isolated 6 Mb/s USB-UART link) [docs:
prunt3d.com/docs/hardware/prunt_board_3]. Boards dual-boot Prunt or
Klipper/Kalico. Needs a patched GCC (README warns of silent miscompiles with
upstream). No CAN, no third-party boards.

### Architecture [code]
- Everything above step pulses runs on the host: G-code (`prunt-gcode_*`),
  planner, kinematics, input shaping, pressure advance, heaters' control
  logic (`prunt-default_modules-heaters.adb`), web server.
- Ada tasks pinned to CPUs: `Motion_Planner_CPU`, `Step_Generator_CPU`
  (`prunt-controller.ads`); site docs recommend CPU isolation for the step
  generator.
- The core is a generic package; a board package supplies `Enqueue_Command`,
  `Reset_Position`, `Wait_Until_Idle`, `Setup_For_Loop_Move`,
  `Reset_Hardware` (`prunt-controller.ads:77-111`). The host-side
  "step generator" (`prunt-step_generator*.adb`) samples the planned path
  every `Interpolation_Time` (50 µs in the simulator,
  `prunt_simulator/src/prunt_simulator_controller.adb:40`), applies shapers
  and the kinematic transform, and enqueues one **absolute motor-position
  command per cycle** with an index, a `Safe_Stop_After` flag and a velocity
  ratio. Per-motor `Maximum_Delta_Per_Command` bounds each command.
- Board turns commands into steps; site says "individual hardware timers for
  every stepper" [docs]. How (interpolation, timing) is in GPL code: unknown.

### Motion planning [code + docs/spark_*.md]
- 5th-order profile: independently limited velocity, accel, jerk, snap and
  crackle; a ramp is 15 constant-crackle stages
  (`prunt-motion_planner-planner.ads`, `docs/spark_trajectory.md`).
- Pipeline per *execution block* (batch of corners, flushed or full):
  preprocessor → extrusion-density normaliser → corner-transition
  construction → early kinematic limiter (each move ≥ one interpolation
  period, axial limits) → kinematic limiter (corner speed limits over
  "timing runs") → feedrate profile generator.
- Corner blending replaces sharp corners with a curve within a user deviation:
  selectable "Stereographic" (matches position through 4th derivative), Circular
  (C1), Biarc (C1), Sharp_SCV (exact corner, C0, waives accel and higher).
  Uncertifiable geometry → hard stop.
- **Every block has a stopped fallback plan**; a separate `Pause_Planner`
  instance plans pause motion. Blocks can be linked by a certified local
  blend before execution.
- Formal verification: trajectory solvers and the blender kernel are SPARK,
  proved free of run-time errors with machine-checked lemmas on limits,
  monotonicity, ending at rest and optimality within the 15-stage family;
  paper proofs in `docs/spark_trajectory_*.md`.
- Numbers: `Long_Float` (f64) with a dimension (units) checker; proofs model
  rounding error with SPARKlib bounds.
- Kinematics: Cartesian (incl. multi-motor axes), CoreXY/generic linear,
  delta (`prunt-kinematic_transforms.ads`); transform applied per sample.
- Input shaping: impulse shapers (ZV, EI, ...) convolved over the sampled
  axial positions (`prunt-input_shapers-basic_shapers.ads`); applied in
  axis space before the motor transform (`prunt-step_generator-block_executor.adb:142-279`).
- Pressure advance: implemented as another per-axis "shaper" on sampled E
  with a centred-moving-average smoother (`prunt-input_shapers-pressure_advance_shapers.ads`).
- Citations: none in code or docs for the planner; only LAPACK.

### Homing, drivers, thermal [code]
- Homing uses "loop moves": the hardware repeats a command until an input
  switch state, with a retained tail and position handshake
  (`prunt-modules.ads:36-83`); homing is specified by max overshoot distance,
  not speed [docs]. TMC2240 StallGuard homing supported.
- TMC2240 configuration computed from motor inductance/resistance and
  supply voltage; voltage checked at startup.
- Heaters: PID or bang-bang; runaway detection via gain window, minimum rise,
  cumulative error, "safe when off" temperature (`heaters.ads:184-214`);
  extrusion blocked below a minimum temperature. Board hardware has
  current-limited heater outputs.

### Config, API, UI [code + docs]
- One JSON file, versioned per module (`prunt-config.ads:20-47`); schemas per
  module with types Boolean/Discrete/Integer/Float/Float_Ratio/Sequence/
  Variant, UI categories, conditional visibility. Two copies: stored vs live;
  modules patch live config, saved later.
- Web UI is the config editor. HTTP API: `GET/POST /config/values` (partial
  patches with per-module versions, all-or-nothing), `/config/schema`,
  `/status/*`, `/run-file`, `/run-command`, `/pause/*`, uploads; one
  WebSocket streams status every 50 ms and logs [docs: /docs/development/web_api].
- Extension = Ada "module" compiled in, declaring config schema, G-codes and
  status groups (`prunt-modules.ads:89-97`). No scripting or macros seen.
- Boards: the board software provides the pin map; users never edit pins.

### Testing [code]
- Unit tests, JSON integration scenarios run against a mocked machine
  (`tests/integration_scenarios/*.json`: cancel mid-move, pause/resume with
  full queue, homing, PA catch-up, heater events), planner benchmarks
  (`tests/src/*_planner_time.adb`), gnatcov coverage, GNATprove proofs
  (`prove.sh`).

## printhor

**What it is.** Single-MCU Rust firmware (Embassy async) by Carlos Barrales,
"research environment, not strictly meant for production" [README]. Boards:
SKR Mini E3 V3 (STM32G0B1), MKS Robin Nano 3.1, Nucleo F410/L476 + CNC hat
("almost functional"), RP2040 (draft), ESP32-S3 (skeleton), native
simulator. Most features "Testing". Activity: bursts (Mar 2025, then a large
squashed PR on 2026-11-25); 233 stars.

### Architecture [code]
- Everything on the MCU: G-code parser (`processing/gcode_parser.rs`,
  async-gcode), planner, kinematics, step generation, heaters, SD printing.
- Embassy tasks with an event bus (`printhor-hwa-common/src/event_bus.rs`);
  shared peripherals wrapped in `StaticAsyncController` layers
  (`doc/system_architecture.md`).
- Board crates under `hwi-boards/` implement a `HwiContract` with consts
  (pins, frequencies, steps/mm) overridable by env vars at build
  (`board_stm32g0/mod.rs:116-124`).
- Math backend chosen at build: f32 (default), f64 or 128-bit decimal fixed
  point (`printhor-hwa-common/Cargo.toml:56-61`).

### Motion [code + doc/MOTION_PROFILE.md]
- Look-ahead chaining (`motion/motion_chaining.rs`): junction speed from the
  angle and a max velocity jump (2 v sin(θ/2) ≤ Δv), then backward/forward
  passes; junction **accelerations** estimated with the PCHIP slope
  (Fritsch–Carlson) so acceleration is continuous through junctions.
- Hybrid profile (`motion/motion_profile_hybrid.rs`): 7-phase double-S
  (Biagiotti & Melchiorri §3.4) when ends have zero accel; quintic Hermite
  velocity blend when accel is carried through a junction. Default "smooth"
  jerk shape uses smoothstep acceleration ramps (C1 acceleration). Peak speed
  solved by Newton instead of the book's iterative reduction; rounding
  residual absorbed by cruise.
- Kinematics: Cartesian, CoreXY, anthropomorphic arm; delta TODO.
- Arcs and G5 Béziers segmented into lines.

### Step generation [code]
- Profile sampled into **micro-segments** at
  `MOTION_PLANNER_MICRO_SEGMENT_FREQUENCY` (100 Hz on SKR Mini E3, i.e.
  10 ms windows). Per window each axis gets an exact step count and a
  **second-order DDA**: Q0.32 `phase += rate; rate += rate_inc`, carry emits a
  step (`hwa/controllers/motion_control/motion_step_plan.rs:5-60`).
- A timer ISR at `STEP_PLANNER_CLOCK_FREQUENCY` (50 kHz on SKR) ticks all
  channels (`motion_step_plan_executor.rs:317`, board `do_tick`). Max step
  rate ≈ one step per tick per axis (50 kHz) [inf].
- Axes synchronised by sharing the one tick and the window.
- Experimental "motion broadcast" of near-real-time positions to breakout
  boards over I2C (`tasks/task_motion_broadcast.rs`, "being established").

### Comms, config, safety, tests
- Host link is plain G-code over serial/USB with `N`/`M110` line numbers;
  multiplexed serial, USB, SD, TFT display [README, code].
- Settings: compile-time board crate + `M500` EEPROM persistence.
- Heaters: PID + autotune, faults MaxTemp/MinTemp/SensorError/HeatingFailed/
  ThermalRunaway (`heater_controller.rs:160-190`); steppers disabled after
  inactivity; `M112`/`M410` quick stop.
- Native simulator binary with mocked peripherals; `integration-test`
  feature (`tasks/task_integration.rs`, 5 k lines); `s_plot` plotting tool;
  CI with coverage.

## Comparison

| topic | Prunt | printhor | Kiseki plan |
|---|---|---|---|
| split | Linux host plans + samples; MCU steps | single MCU | Linux host plans; MCUs evaluate segments and step |
| language | Ada/SPARK, patched GCC | Rust, Embassy | Rust, Embassy |
| devices per host | 1 board | n/a | many, mixed links |
| link | 6 Mb/s isolated USB-UART, GPL protocol | G-code serial | postcard datagrams; USB, CAN 1 Mbit, later EtherCAT |
| what crosses the link | absolute motor position per 50 µs cycle (inferred from core API) | G-code | per-motor cubic polynomial segments, credit flow |
| profile order | crackle-limited (5th order) | jerk-limited (double-S + quintic blend) | OPEN (host planner not designed); wire carries order ≤ 3 |
| corners | certified blends within deviation | junction speed + PCHIP accel | OPEN |
| numerics | f64 + dimension checker + proofs | f32 / f64 / decimal selectable | integer fixed point on wire/device, bit-exact host mirror |
| step gen | board hardware timers (details GPL) | 50 kHz ISR, 2nd-order DDA over 10 ms windows | fixed-rate forward differencing (20 kHz sim); per-step timing later |
| stop safety | every block has stopped fallback; pause planner | quick stop | release only motion planned to rest; underrun = fault |
| input shaping / PA | host, on sampled axis positions | MCU, feature flags | OPEN |
| homing | hardware loop-move until switch; StallGuard | MCU | OPEN |
| config | one JSON, per-module versioned schema, web editor | compile time + EEPROM | KDL + overlays + API, schemas |
| configs/boards/pins | fixed by board software | Rust consts per board crate | KDL board definition files |
| extensions | compiled Ada modules | none | Python in-process + Rust crates |
| API/UI | HTTP + WebSocket, built-in web UI | serial G-code, TFT | core API + front-end API, separate UIs |
| testing | unit, JSON scenarios, coverage, formal proofs | native sim, integration feature, coverage | proptests, e2e simulator, bit-exact mirror checks |

## Ideas worth considering

### Relevant now
1. **Stopped fallback per planned batch** (Prunt `planner.ads` header, "Execution_Block
   with a stopped fallback plan"; separate `Pause_Planner`). Confirms Kiseki's
   "release only motion planned to rest". Worth writing into
   host-architecture.md as the concrete mechanism: plan in batches, each with a
   to-rest tail; pause is a separately planned decel. Cost: doc now, design
   with the planner.
2. **Device-side condition-stopped moves for homing/probing** (Prunt "loop
   moves", `prunt-modules.ads:36-83`: hardware repeats motion until a switch
   state, host then learns the stop position). Kiseki's protocol has no
   trigger-stop yet; it affects wire types (a stream that a pin/sensor edge
   ends, reporting position at trigger). Decide before the protocol firms up.
   Cost: medium. Bean created.
3. **Shaping and PA on the host before segment fitting.** Prunt applies
   shapers and PA to sampled axis positions on the host, then transforms to
   motors. Kiseki sends polynomials, so shaping must happen in the host
   before fitting per-motor segments (shaped path is no longer the planned
   polynomial). Choose the representation (analytic sum of shifted
   polynomials vs sample-and-refit) when designing the planner. Bean created.
4. **Per-module versioned config schemas with partial, all-or-nothing patches**
   (Prunt `prunt-config.ads`, web API). Matches Kiseki's transactional config
   plans; per-section schema version is a cheap addition to adopt in the KDL
   schema design.
5. **Scenario integration tests as data files** (Prunt
   `tests/integration_scenarios/*.json`: cancel, pause with full queue,
   heater events). Cheap pattern for the host daemon when it exists.

### Later
- Crackle-limited profiles and certified corner blends (Prunt). Large cost;
  revisit when host planner quality matters. Note: Kiseki's order-3 wire
  segments can carry 5th-order motion only by piecewise approximation;
  error bound needs analysis then.
- PCHIP junction accelerations + quintic blends (printhor) as a simpler
  middle ground for accel-continuous chaining.
- Formal proofs / dimension (units) checking of planner maths (Prunt). In
  Rust, a units newtype layer is the cheap analogue.
- Planner benchmarks on fixed G-code (Prunt `benchy_planner_time.adb`).
- Second-order DDA (rate + rate increment) as a cheap per-step-timing
  variant for small chips (printhor `motion_step_plan.rs`). Our forward
  differencing already covers this.

## Where Kiseki differs, and whether that is challenged

- **Polynomial segments vs sampled positions.** Prunt ships a position per
  50 µs cycle over a dedicated 6 Mb/s UART to one board. That would not fit
  classic CAN at 1 Mbit/s for several motors; Kiseki's compressed segments
  are the right call for our transport goals. Prunt's choice buys simplicity
  (arbitrary shaping/kinematics on the host, trivial device) — Kiseki pays
  instead in fitting error and the bit-exact mirror. Not a challenge, but
  shaping/PA make the fitting step mandatory and non-trivial (idea 3).
- **Same motion tick.** Prunt's 50 µs = Kiseki sim's 20 kHz motion tick;
  mild evidence that rate is sensible.
- **Host real-time.** Prunt pins its step generator to an isolated core and
  needs the host to feed the board continuously. Kiseki's print-time threads
  face the same; the buffer horizon and credit scheme reduce but do not
  remove host jitter risk. Supports deciding a target horizon early.
- **Multi-board, third-party boards, CAN.** Neither project does this;
  no prior art to lean on. Risk stays with Kiseki.
- **Python extensions / macros.** Neither has scripting; Prunt manages with
  compiled modules plus a schema-driven UI. Not a challenge, but shows a
  complete printer without macros is viable.
- **Integer fixed point.** printhor offers f32/f64/decimal backends; Prunt
  uses f64 with proofs. Kiseki's integer canonical position is stricter than
  both and needed for the mirror; no challenge.
- **Single MCU (printhor).** Its 100 Hz micro-segments with linear rate
  ramps show the limits of planning on small MCUs; supports Kiseki's host
  planning.

## Useful references (non-GPL)

- L. Biagiotti, C. Melchiorri, *Trajectory Planning for Automatic Machines
  and Robots*, Springer 2008, doi:10.1007/978-3-540-85629-0 — double-S
  profile (§3.4), polynomial blends. Cited by printhor.
- F. N. Fritsch, R. E. Carlson, "Monotone Piecewise Cubic Interpolation",
  SIAM J. Numer. Anal. 17(2), 1980, doi:10.1137/0717021 — PCHIP slopes,
  used by printhor for junction accelerations.
- printhor cornering sketch (GeoGebra): https://www.geogebra.org/m/ft8svrwd
- Prunt's own proofs: `docs/spark_trajectory.md`,
  `spark_trajectory_optimality.md`, `spark_trajectory_monotonicity.md`,
  `spark_blender.md` in github.com/Prunt3D/prunt (MIT) — 15-stage
  crackle-limited ramp, optimality within the family, stereographic blends.
- N. C. Singer, W. P. Seering, "Preshaping Command Inputs to Reduce System
  Vibration", J. Dyn. Sys., Meas., Control 112(1), 1990,
  doi:10.1115/1.2894142 — ZV/ZVD input shapers (standard literature; not
  cited by either project, added by us as the clean source).
- R. T. Farouki, *Pythagorean-Hodograph Curves*, Springer 2008 — topic of a
  Prunt notebook (inference: corner/curve work); not verified.
- LAPACK reference implementation (BSD), used by Prunt for eigenvalues.

## Could not determine

- Prunt host-board protocol: encoding, time sync, flow control, error and
  underrun handling, actual interpolation period on hardware, achievable
  step rate — all in GPL repos we did not read.
- How Prunt boards turn per-cycle positions into steps (interpolation
  between commands or not).
- printhor's real-hardware step rates or print results; no measurements
  published.
- Whether printhor's motion broadcast to breakout boards works.
- Licence of Prunt3D/prunt_notebooks.
