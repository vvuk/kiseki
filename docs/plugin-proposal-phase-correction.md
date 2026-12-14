# Phase correction as a native host plugin (evaluation & proposal)

Status: **DRAFT / PROPOSED** (2026-12-13). Evaluation of porting
`klipper-phase-correction` as a standalone GPL-3 Rust shared-library
(`.so`) plugin for Kiseki, including an analysis of MCU step-generation
execution versus host-side trajectory filtering.

Sources in Kiseki: `docs/motion.md`, `docs/decisions.md`,
`docs/extensions-proposal.md`, `docs/step-timing-proposal.md`,
`docs/h7-dma-step-output-proposal.md`, `docs/dev/12-status.md`,
`crates/kiseki-motion-eval/src/lib.rs`,
`crates/kiseki-fw-core/src/motion.rs`,
`fw/kiseki-fw-support/src/{step_interval,step_ring}.rs`,
`crates/kiseki-machine/src/{queue,trajectory,shaping,machine,homing,accel_record,measure}.rs`,
`crates/kiseki-host/src/{motion,tmc2209,tmc5160}.rs`,
`crates/kiseki-proto/src/lib.rs`, `crates/kiseki-printer/src/core.rs`.

> Sections 5.4 and 6 (the `kiseki-plugin-abi` vtables) and the staged
> plan of section 7 are superseded by
> [plugin-interface-proposal.md](plugin-interface-proposal.md) (accepted
> 2026-12-14): the plugin is an extension process plus a `motor-offset`
> stage library. Sections 3, 4 and 5.1 to 5.3 stand.

## 1. Verdict and scope

**Can it be a standalone GPL-3 Rust `.so` plugin in Kiseki?**
**Yes — on the host (`ks-printer` / `kiseki-machine`), not on the MCU.**

- **Firmware and wire protocol:** No changes required. `DriverRegEp`
  (`kiseki/driver/reg`) already forwards arbitrary `0..=0x7F` register
  reads and writes, and `WireSegment` already carries order-3 cubics.
- **Host changes required:** A `#[repr(C)]` dynamic plugin ABI and
  `libloading` host, a post-shaping per-motor trajectory filter seam with
  an adaptive cubic segment splitter in `kiseki-machine`, standstill TMC
  register/metadata access and motor lifecycle events, an accelerometer
  streaming seam for calibration, and dynamic G-code / state registration
  in `kiseki-printer` and `kiseki-gcode`.
- **Licensing boundary:** Kiseki remains MPL-2.0; a thin `kiseki-plugin-abi`
  crate defines `#[repr(C)]` C-ABI vtables; the standalone GPL-3 plugin
  compiles to a `cdylib` (`.so`) loaded at runtime by `ks-printer`.

## 2. What `klipper-phase-correction` needs

In Klipper/Kalico, `klipper-phase-correction` compensates periodic rotor
angle error `e(θ)` over each electrical cycle (4 full steps) by
shifting when `STEP` pulses land (`position(t) = inner(t) + shift(pos, v)`),
without changing coil currents directly:

1. **Runtime trajectory filter (`phase_sk.c`):** Wraps each corrected
   motor's position after kinematics and input shaping:
   - Computes velocity `v` (20 µs backward finite difference across move
     boundaries in Klipper), speed fade-in/fade-out (`smoothstep` over
     `[vmin, vfull]` and `[vfade0, vfade1]`), and signed direction blend
     across `±vband`.
   - Computes electrical angle `θ = θ0 + s · k · (pos - origin)`.
   - Evaluates `Σ_h mag_h,dir(|v|) · sin(h · θ + pha_h,dir(|v|))` over up
     to 8 harmonics (typically H1, H2, H4; H8 optional) using up to
     32-point linearly interpolated speed tables and a 4096-entry `sin` LUT.
   - Muted (`shift = 0`) during homing and probing; `shift == 0` at
     standstill.
2. **Electrical angle reference (`stepper.py`):** Tracks whole-microstep
   phase modulo `4 · microsteps` across enables/homing, plus standstill
   `MSCNT` (`0x6A`) register reads for sub-microstep offset and sanity
   checks (stuck or reversed counter, `IOIN` diagnostics).
3. **Driver fingerprinting & optional LUT write (`stepper.py`, `mslut.py`):**
   Records `mres`, `intpol`, chopper, current, `semin`, `MSLUT*`,
   `step_dist`, and direction sign; disables correction on mismatch.
   `CALIBRATE_LUT` writes `MSLUT0..7`, `MSLUTSEL`, `MSLUTSTART`
   (`0x60..0x69`) on TMC5160/2130/2240.
4. **Calibration, verification, and trim (`calibrate.py`, `verify.py`,
   `trim.py`):** Queues constant-speed single-motor back-and-forth sweeps
   (`20–280 mm/s`), streams timestamped accelerometer samples, fits
   influence-coefficient models, and saves profiles/reports.
5. **User controls & status:** `PHASE_CORRECTION_*` G-codes, persistent
   profile storage, status publishing, and optional web/Moonraker UI.

## 3. Why MCU step-generation execution is rejected

Unlike Klipper (which streams pre-solved `queue_step` intervals from host
to MCU), Kiseki sends per-motor polynomial `WireSegment`s (`order <= 3`)
and generates steps on the MCU (`MotionCore` + `Evaluator`, plus
`step_interval` on G0 or `step_ring` on H7 `precise-dma`).

There are two ways phase correction could run at MCU step generation;
neither works cleanly or efficiently in Kiseki:

### 3.1 Option A: Position shift inside `Evaluator` / `MotionCore`

Equivalent to running `phase_sk.c` inside `MotionCore::motion_pass` on
every sample tick:

1. **CPU budget on Cortex-M0+ and M3:** `STM32G0B1` (64 MHz, no FPU; SKR
   Mini E3 V3.0, EBB36) and `STM32F103` (72 MHz, no FPU; Sovol Zero
   toolhead) have no hardware floating point. On the SKR, 4 moving motors
   already consume 176–187 of 400 device ticks (max 528–730) at 20 kHz
   (`docs/dev/12-status.md`), which forced G0 `burst` down to 10 kHz
   (`800` ticks) and `precise-interrupt` to 5 kHz (`1600` ticks).
   Running `smoothstep` fades, direction blending, 3–6 binary-search speed
   table lookups, and 3–6 `sin` LUT interpolations per motor per tick in
   soft-float or fixed-point would blow the tick budget (`TickOverrun`)
   or severely cut `max_steps_per_tick`.
2. **RAM and Flash budgets:** `phase_sk.c` tables take
   `2 dirs × 8 harmonics × 32 pts × 3 f64 ≈ 12 KiB` per motor (even
   trimmed to `f32`/`i32` and 4 harmonics, ~1.5–3 KiB/motor plus a 4–8 KiB
   `sin` LUT). The `STM32F103CB` has 20 KiB RAM and 128 KiB flash
   (already at 89.5% of 120 KiB with sensors); the EBB36 is budgeted at
   85–95% of 120 KiB flash.
3. **Breaks the bit-exact host-device mirror:** `kiseki-motion-eval`
   requires host `Mirror`/`StreamLog` and MCU `Evaluator` to compute
   bit-identical Q.55 positions every tick (`PositionReport` /
   `PositionMismatch` fault on any discrepancy). Perturbing `Evaluator` on
   the MCU either breaks that invariant or forces the host to mirror the
   exact plugin arithmetic and lock-step table/origin changes to exact
   motion ticks.
4. **Incompatible with a GPL-3 `.so` plugin:** Bare-metal MCUs cannot
   dynamically load a `.so`. Compiling GPL-3 code into `kiseki-fw-stm32`
   would turn the firmware image GPL-3 and require reflashing to install
   or update the plugin.

### 3.2 Option B: Sub-tick timing shift only (`step_interval` / `step_ring`)

`step_interval` (G0) and `step_ring` (H7 `precise-dma`) keep `Evaluator`
bit-exact at tick boundaries and only decide *when inside that tick's
window* (`[at, at + T)`) the tick's steps occur. Shifting step times
inside the tick by `Δt = shift / v` fails at the exact speeds phase
correction targets:

- Phase correction is largest at **20–70 mm/s** outer-wall speeds, with
  typical corrections of **5–25 µm** (`0.4–4` microsteps).
- At 40 mm/s (`80–160` steps/mm = `3.2–6.4 ksteps/s`), one microstep is
  **156–312 µs**, already longer than an entire motion tick (`50 µs` on
  H7, `100 µs` on G0 burst, `200 µs` on G0 timed).
- A `5–25 µm` timing shift (`125–625 µs`) moves steps **across multiple
  motion ticks**. Neither `step_interval` nor `step_ring` can hold or
  advance steps across ticks without breaking `Evaluator`'s tick-end
  position, `step_ring`'s `AHEAD..horizon` clamps, and
  `Renderer::pending()` stop accounting. Clamping shifts to `[0, T)`
  caps the correction to `< 2–4 µm` at 50 mm/s, removing most of the
  benefit.
- On `burst` images (G0 default), sub-tick step placement does not exist
  at all.

### 3.3 Option C: H7-only MCU evaluation (`400 MHz` Cortex-M7, FPU)

While an STM32H7 could execute `f32` LUT math within a few microseconds
per motor inside its 50 µs tick, Option C still hits points (3) and (4)
of Option A (breaks the bit-exact mirror and requires statically linking
GPL-3 code into firmware) while leaving G0 and F1 boards unsupported.

## 4. Host-side architecture and bandwidth in Kiseki

In Kiseki, input shaping and pressure advance already run as a host-side
trajectory transform between lookahead and segment generation
(`crates/kiseki-machine/src/shaping.rs`, `docs/decisions.md`). Host-side
phase correction follows the exact same model:

```text
lookahead pieces ─▶ shaping (IS + PA) ─▶ [plugin motor filter] ─▶ adaptive cubic MotorGen ─▶ WireSegment
```

### 4.1 Wire bandwidth and `seg_rate_limits`

Unlike Klipper's `queue_step` (which emits one command per pulse or
short constant-accel run, ~10× traffic), Kiseki emits **order-3 cubic
segments**:

- At 50 mm/s, H4 (`0.2 mm` spatial period on a `0.8 mm` electrical cycle)
  oscillates at `250 Hz` (`4 ms` period). One cubic approximates roughly
  half a cycle within `0.1 µstep` merge tolerance → **~250–500 segs/s
  per corrected motor** (fewer when H1/H2 dominate).
- Comparing against `Inner::seg_rate_limits` (`crates/kiseki-machine/src/machine.rs`):
  - **USB:** Link throughput is `~12,000 segs/s` (`USB_USABLE_BYTES_PER_S = 400 KB/s`,
    `20 B/seg`, `link_fraction = 0.6`). The tighter cap is the per-motor
    queue-time guarantee `rate_q = 0.6 * 64 / 0.1 = 384 segs/s` (for
    `QUEUE_DEPTH = 64`, `min_queue_time = 100 ms`). Outer-wall speeds
    (20–100 mm/s) fit; at high travel speeds (>120–150 mm/s) with H4
    active, `link_limit` will throttle speed unless `vfade` fades the
    correction out above wall speeds (which `phase_sk.c` already does) or
    `QUEUE_DEPTH` is increased on USB mainboards.
  - **CAN:** `rate_link ≈ 1,371 segs/s` shared across the bus. On Trident
    (Manta M8P + EBB36) and Sovol Zero (H750 + F103), X/Y motors sit on
    the **USB mainboard**, so CAN toolhead bandwidth is unaffected.

### 4.2 Step-output mode compatibility

- **`precise-dma` (H7) and `precise-interrupt` (G0):** ~1 µs sub-tick
  placement accurately renders the microsecond-scale phase shifts.
- **`burst` (G0 10 kHz, H7 20 kHz):** At 20–60 mm/s (`156–625 µs` step
  interval), shifting steps across 50–100 µs ticks still tracks low
  harmonics (H1/H2); high-speed H4 (`> 100 mm/s`) is blurred by the tick
  quantisation.

## 5. Required changes in Kiseki

### 5.1 Adaptive cubic segment fitting (`kiseki-machine`)

Today, `MotorGen::add_with` (`crates/kiseki-machine/src/trajectory.rs`)
expects each `Piece` (or shaped interval) to be an exact `Quad`, and
only fits cubics when merging *multiple* quadratic pieces. `add_cubic`
(used by `excite.rs`) emits pre-computed cubics without fitting error
checks.

Because `p_corr(k) = p_inner(k) + shift(p_inner(k), v(k))` oscillates
every `0.2–0.8 mm` inside a single long straight `Piece`:

- Add a post-shaping per-motor filter stage in `queue.rs` that samples
  `p_inner(k)` and `v(k)` over the piece's sample range `[ka, kb)`.
- Add an adaptive cubic fitter on `MotorGen` (or a helper feeding
  `MotorGen::add_cubic`) that evaluates `shift` via the plugin and
  subdivides `[ka, kb)` until a cubic through `(k0, k1/3, k2/3, kb)`
  stays within `tolerance`, `MAX_CUBIC_DURATION`, `CUBIC_D1_BOUND`, and
  the device `step_cap`.
- **Homing/probing muting:** `homing.rs`, `probe.rs`, `planner.rs`
  (`Machine::move_to`), and `measure.rs` (`excite.rs`) do not go through
  `queue.rs`'s `MotorGen` print path, so they are naturally unshifted.
  `MotorGen::close_at_rest` targets the unshifted whole-microstep
  position (`shift(v = 0) == 0`).
- **Link-limit adaptation:** `Inner::seg_density` in `queue.rs` already
  tracks generated segments per move dynamically; when a motor filter is
  active on long moves, `link_limit` should avoid assuming `1` segment per
  long move on the first move after enabling (e.g., querying a minimum
  spatial segment rate or updating `seg_density` promptly).

### 5.2 TMC phase reference and register access (`kiseki-host`, `kiseki-machine`, `kiseki-sim`)

- **`kiseki-host`:** Add `MSCNT` (`0x6A`) and `MSLUT0..7` / `MSLUTSEL` /
  `MSLUTSTART` (`0x60..0x69`) register constants to `tmc2209::reg` and
  `tmc5160::reg`.
- **`kiseki-machine`:**
  - Expose safe standstill `read_driver_reg` / `write_driver_reg` (currently
    only internal or `#[doc(hidden)] Machine::with_devices`) — refusing
    calls while any motor moves.
  - Expose per-motor config/driver metadata (`steps_per_mm`, `dir` sign,
    `DriverKind`, microsteps, `intpol`, chopper, current, `sense_ohm`,
    configured registers) for driver fingerprinting.
  - Emit motor lifecycle events (`Enabled`, `Disabled`, `Homed`,
    `Faulted`) with the motor's exact `RawPosition` (`mcu_pos`) so the
    plugin can read `MSCNT` at standstill and update its electrical angle
    origin.
- **`kiseki-sim`:** Update `crates/kiseki-sim/src/tmc.rs` to advance
  `MSCNT` (`0x6A`) on simulated steps (today `0x6A` is in the readable
  range but not driven by step pulses) so the plugin can be tested end to
  end in virtual time.

### 5.3 Calibration and measurement primitives (`kiseki-machine`)

- Expose a non-exclusive accelerometer recording stream API (reusing
  `accel_record.rs` / `measure.rs`'s `AccelStream` + clock-alignment
  `AlignBound`) so a plugin command can start/stop an accelerometer stream
  and poll `(time_s, [x, y, z])` samples **concurrently** with queued
  calibration moves (`queue_move` + `wait_idle`). Note: today
  `Inner::recording` in `accel_record.rs` refuses all motion while
  recording; a calibration stream needs motion allowed while streaming,
  similar to `measure.rs` but using `queue_move` rather than `ExciteSource`.

### 5.4 Plugin host, dynamic G-code, and state (`kiseki-printer`, `kiseki-gcode`)

- **Loader:** Add a `libloading` loader in `kiseki-printer` configured by
  a new KDL node (e.g. `plugin "phase-correction" path="..." { ... }`).
- **Dynamic G-code dispatch:** `kiseki-gcode::Command` is currently a
  closed enum. Add an extension dispatch table before/alongside it
  (matching `docs/extensions-proposal.md`) so plugins register
  `PHASE_CORRECTION_*` commands with named parameters and run them in a
  daemon command session without blocking `estop` or `state.get`.
- **State & storage:** Publish plugin JSON state under an `ext` namespace
  in `crates/kiseki-printer/src/model.rs` and provide a per-plugin data
  directory next to the printer config for `profile.json` and reports.
- **Moonraker shim (`ks-moonraker`, K-718):** Optional pass-through of
  plugin HTTP/RPC routes if the Mainsail panel is desired.

## 6. Proposed Rust `.so` plugin interface (`kiseki-plugin-abi`)

Rust has no stable ABI across compiler versions, and loading a `GPL-3`
`.so` into an `MPL-2.0` daemon requires a pure C-ABI boundary (`no std`
types, no `dyn Trait` across FFI). A small `kiseki-plugin-abi` crate
(MPL-2.0 / MIT-0) defines `#[repr(C)]` vtables shared by `ks-printer` and
any plugin `.so`:

```rust
pub const KISEKI_PLUGIN_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CSlice<T> {
    pub ptr: *const T,
    pub len: usize,
}
pub type CStr = CSlice<u8>; // UTF-8, not NUL-terminated

#[repr(C)]
#[derive(Clone, Copy)]
pub enum MotorEvent {
    Enabled = 1,
    Disabled = 2,
    Homed = 3,
    Faulted = 4,
}

#[repr(C)]
pub struct CMotorInfo {
    pub name: CStr,
    pub steps_per_mm: f64,
    pub dir_inverted: bool,
    pub microsteps: u16,
    pub interpolate: bool,
    pub chopper: u8,         // 0 = none, 1 = stealthchop, 2 = spreadcycle
    pub driver_kind: u8,     // 0 = none, 1 = tmc2209, 2 = tmc5160
    pub run_current_a: f64,
    pub sense_ohm: f64,
    pub mcu_pos_usteps: i64, // whole microsteps at standstill
}

#[repr(C)]
pub struct CAccelSample {
    pub time_s: f64,         // host seconds aligned via device clock model
    pub accel_g: [f64; 3],
}

pub type GcodeHandler = extern "C" fn(
    plugin_ctx: *mut core::ffi::c_void,
    cmd: CStr,
    args_json: CStr,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32; // 0 = ok, <0 = error (message in out_buf)

#[repr(C)]
pub struct HostVtable {
    pub abi_version: u32,
    pub host_ctx: *mut core::ffi::c_void,

    pub log: extern "C" fn(ctx: *mut core::ffi::c_void, level: u8, msg: CStr),
    pub data_dir: extern "C" fn(ctx: *mut core::ffi::c_void) -> CStr,
    pub register_gcode: extern "C" fn(
        ctx: *mut core::ffi::c_void,
        name: CStr,
        help: CStr,
        cb: GcodeHandler,
    ) -> i32,
    pub publish_state: extern "C" fn(ctx: *mut core::ffi::c_void, key: CStr, json: CStr),

    // Motors & TMC registers (host enforces standstill on R/W)
    pub motor_count: extern "C" fn(ctx: *mut core::ffi::c_void) -> u32,
    pub motor_info: extern "C" fn(ctx: *mut core::ffi::c_void, motor: u32, out: *mut CMotorInfo) -> i32,
    pub read_driver_reg: extern "C" fn(ctx: *mut core::ffi::c_void, motor: u32, reg: u8, out: *mut u32) -> i32,
    pub write_driver_reg: extern "C" fn(ctx: *mut core::ffi::c_void, motor: u32, reg: u8, val: u32) -> i32,

    // Calibration motion & accelerometer (command-thread session only)
    pub is_printing: extern "C" fn(ctx: *mut core::ffi::c_void) -> bool,
    pub is_aborted: extern "C" fn(ctx: *mut core::ffi::c_void) -> bool,
    pub toolhead_pose: extern "C" fn(ctx: *mut core::ffi::c_void, out_xyze: *mut [f64; 4]) -> i32,
    pub homed_mask: extern "C" fn(ctx: *mut core::ffi::c_void) -> u8,
    pub queue_move: extern "C" fn(ctx: *mut core::ffi::c_void, x: f64, y: f64, z: f64, e: f64, feed: f64) -> i32,
    pub wait_idle: extern "C" fn(ctx: *mut core::ffi::c_void) -> i32,
    pub accel_start: extern "C" fn(ctx: *mut core::ffi::c_void, name: CStr, rate_hz: u16, range_g: u8) -> i32,
    pub accel_poll: extern "C" fn(ctx: *mut core::ffi::c_void, out: *mut CAccelSample, cap: usize) -> isize,
    pub accel_stop: extern "C" fn(ctx: *mut core::ffi::c_void) -> i32,
}

#[repr(C)]
pub struct PluginVtable {
    pub abi_version: u32,
    pub plugin_ctx: *mut core::ffi::c_void,
    pub destroy: extern "C" fn(ctx: *mut core::ffi::c_void),

    /// Lifecycle hook (standstill). Plugin updates MSCNT / angle origin here.
    pub on_motor_event: extern "C" fn(ctx: *mut core::ffi::c_void, motor: u32, ev: MotorEvent, mcu_pos: i64),

    /// Fast query before segment fitting.
    pub filter_active: extern "C" fn(ctx: *mut core::ffi::c_void, motor: u32) -> bool,

    /// Hot path (motion thread): evaluate shift (microsteps) for `n` samples.
    /// Must be lock-free and never allocate or block (tables swapped atomically).
    pub filter_eval_batch: extern "C" fn(
        ctx: *mut core::ffi::c_void,
        motor: u32,
        n: usize,
        pos_usteps: *const f64,
        vel_usteps_s: *const f64,
        out_shift_usteps: *mut f64,
    ),
}

// Required symbol exported by the `.so`:
// #[no_mangle]
// pub extern "C" fn kiseki_plugin_init(
//     host: *const HostVtable,
//     config_json: CStr,
// ) -> *const PluginVtable
```

Notes on the ABI:
- **Batching (`filter_eval_batch`):** Evaluating a whole `Piece` or
  chunk per FFI call amortizes dynamic-dispatch overhead and lets the
  adaptive cubic fitter stay in MPL-2.0 `kiseki-machine`.
- **Thread safety:** `filter_eval_batch` runs on `queue.rs`'s motion
  thread; the plugin must double-buffer / `Arc`-swap its speed tables and
  gain so `ENABLE` / `DISABLE` / `TRIM` never block segment streaming.
- **Safety:** Every `extern "C"` entrypoint on the plugin side wraps in
  `std::panic::catch_unwind`; a `NULL` return or ABI mismatch fails plugin
  load cleanly rather than running bad motion.

## 7. Staged plan and open decisions

1. **Slice 1 — Host motion & driver seams (`kiseki-machine`, `kiseki-host`, `kiseki-sim`):**
   - `MSCNT`/`MSLUT` register constants; standstill `read_driver_reg` /
     `write_driver_reg` and `MotorEvent` hooks on `Machine`.
   - Post-shaping per-motor filter trait + adaptive cubic splitter in
     `trajectory.rs` / `queue.rs`, verified on `kiseki-sim` against
     `MotorGen` bounds (`step_cap`, `CUBIC_D1_BOUND`, bit-exact mirror,
     and `seg_rate_limits`).
2. **Slice 2 — Accelerometer + dynamic command/plugin host (`kiseki-plugin-abi`, `kiseki-gcode`, `kiseki-printer`):**
   - Concurrent calibration accel stream in `kiseki-machine`.
   - Dynamic G-code registration, `ext` state, KDL `plugin` node, and
     `libloading` loader in `ks-printer`.
3. **Slice 3 — Standalone GPL-3 plugin crate (outside Kiseki repo):**
   - Port `phase_sk`, `stepper`, `tables`, `mslut`, `calibrate`, `verify`,
     and `trim` to Rust (`cdylib`) against `kiseki-plugin-abi`.

**Open decisions for the user:**
1. Should native Rust `.so` plugins be supported directly in Kiseki
   alongside (or ahead of) the Python extension host in
   `docs/extensions-proposal.md`, or only for motion-filter plugins?
2. Should calibration accelerometer streaming share the `Machine` lock
   model via a dedicated `CalibrationSession` handle (allowing
   `queue_move` while streaming, unlike `accel_record`)?
3. On USB mainboards (`QUEUE_DEPTH = 64`), if high-speed H4 is desired
   without `vfade`, should `QUEUE_DEPTH` be raised or is fading out
   correction above ~120 mm/s acceptable?
