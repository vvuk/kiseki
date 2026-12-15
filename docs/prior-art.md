# Prior art: Prunt and printhor

What a study of two MIT-licensed motion-control projects (2026-11-25;
Prunt `github.com/Prunt3D/prunt`, printhor `github.com/cbruiz/printhor`)
still contributes to Kiseki's choices. Approaches only; no code was
copied.

## Licensing (what may be read)

`AGENTS.md` allows Prunt core. Inside and around the two projects:

| repo or path | licence | rule |
|---|---|---|
| Prunt3D/prunt | MIT (`alire.toml`: `MIT AND BSD-3-Clause-Open-MPI`; `src/prunt-lapack-*` from reference LAPACK, BSD) | may be read |
| Prunt3D/prunt `dimension_check/` | **GPLv3** (own `COPYING`) | do not read |
| Prunt3D/prunt_board_*_software, prunt_simulator (separate repo), kalico_for_prunt_board_*, gcc | **GPL** | do not read (the host-board protocol and the board step generator are there) |
| cbruiz/printhor | MIT (submodule `libs/async-gcode` MIT) | may be read, except below |
| printhor `printhor/src/bin/motion/input_shaping.rs`, `s_plot.rs`, `motion_config.rs`, `pressure_advance.rs`, `tasks/task_trinamic.rs` | state they follow Klipper/Marlin formulas or behaviour | **off-limits**; use the open literature (Singer & Seering for shapers) |

## The two projects in one paragraph each

**Prunt** (Ada/SPARK, Linux host plus its own Prunt Board 2/3 over a 6 Mb/s
isolated USB-UART): everything above step pulses runs on the host. The
host samples the planned, shaped path every 50 µs and sends one absolute
motor position per cycle to one board. Crackle-limited (5th-order)
profiles with certified corner blends, proved free of run-time errors in
SPARK; every planned block has a stopped fallback and a separate pause
planner; homing by "loop moves" (the board repeats a move until an input
changes); one JSON config with per-module versioned schemas, patched
all-or-nothing over HTTP; integration scenarios as JSON data files.

**printhor** (Rust, Embassy, single MCU, "research environment"): G-code,
planner, kinematics and steps all on the MCU. Look-ahead junction speeds
with PCHIP (Fritsch-Carlson) junction accelerations, a double-S or quintic
Hermite profile, 10 ms micro-segments, a second-order DDA per axis at a
50 kHz tick.

## Where Kiseki differs, and why it holds

- **Polynomial segments, not sampled positions.** A position per 50 µs for
  several motors does not fit classic CAN at 1 Mbit/s; Kiseki's per-motor
  segments do, at the cost of fitting error and the bit-exact mirror.
  Shaping and pressure advance therefore happen on the host before the
  segments are fitted.
- **Stop safety.** Prunt's stopped fallback per block is the same idea as
  Kiseki's "release only motion planned to rest".
- **Homing.** Prunt's loop moves are the same idea as Kiseki's triggered
  stops (`docs/triggered-stops.md`).
- **Host real time.** Prunt pins its step generator to an isolated core;
  Kiseki's buffer horizon and credit reduce but do not remove host jitter
  risk.
- **Many devices, third-party boards, CAN**: neither project does this; no
  prior art to lean on.
- **Integer fixed point.** Stricter than printhor's f32/f64/decimal
  backends and Prunt's f64, and needed for the mirror.

## Ideas not taken up yet

- Per-module (per-section) versioned config schemas with all-or-nothing
  patches (Prunt `prunt-config.ads`).
- Integration scenarios as data files (Prunt
  `tests/integration_scenarios/*.json`).
- Crackle-limited profiles and certified corner blends (Prunt): Kiseki's
  order-3 segments would carry them only piecewise; error bound to analyse
  then. PCHIP junction accelerations with quintic blends (printhor) as a
  simpler accel-continuous middle ground.
- A units newtype layer for planner maths, the Rust analogue of Prunt's
  dimension checker; planner benchmarks on fixed G-code.

## References (non-GPL)

- L. Biagiotti, C. Melchiorri, *Trajectory Planning for Automatic Machines
  and Robots*, Springer 2008, doi:10.1007/978-3-540-85629-0: double-S
  profile (§3.4), polynomial blends.
- F. N. Fritsch, R. E. Carlson, "Monotone Piecewise Cubic Interpolation",
  SIAM J. Numer. Anal. 17(2), 1980, doi:10.1137/0717021: PCHIP slopes.
- N. C. Singer, W. P. Seering, "Preshaping Command Inputs to Reduce System
  Vibration", J. Dyn. Sys., Meas., Control 112(1), 1990,
  doi:10.1115/1.2894142: ZV/ZVD input shapers.
- Prunt's proofs: `docs/spark_trajectory.md`,
  `spark_trajectory_optimality.md`, `spark_trajectory_monotonicity.md`,
  `spark_blender.md` in github.com/Prunt3D/prunt (MIT).
- R. T. Farouki, *Pythagorean-Hodograph Curves*, Springer 2008 (topic of a
  Prunt notebook; not verified).
