# Handoff: ksk-2xzs, resonance measurement for input shaping (design round)

Proposal: `docs/resonance-measurement-proposal.md` (accepted, nothing built;
the user took option (a) on decisions 1-8, 2026-12-06; decision 9 is new in
fix round 1 and OPEN). Bean ksk-2xzs stays in-progress (build to come).
Child beans: ksk-w4zz (slice 1a), ksk-di85 (slice 1b), ksk-uxk2 (slice 2),
ksk-qrcv (slice 3); slices 4 to 7 get beans when started. Commit and
bookmark: see the end of this note.

Summary (after fix round 1): build both routes, ringing tower (R1) first,
accelerometer (R2) second. R1 needs a small host slice first (1a:
macro-readable limits, last-move cruise speed and shapers; job-scoped
shaper restore, decision 9) and then the macros (1b): the wall parallel to
X gives Y's frequency, counting starts past the acceleration zone, band
speeds are checked against what the planner gave and the result formula
takes the band index, never a typed speed. R2: ADXL345 over SPI on the
G0B1 (EBB36 SPI2), new `kiseki/accel/*` wire (SCHEMA_HASH changes, 64 B
batch with `first`, `left`, `tick`), and a **dedicated excitation
generator** beside lookahead and shaping: a chirped triangle wave of
acceleration, one cubic per half period (pieces of at most 20 ms), at most
260 segments/s per motor at 130 Hz against the 384 a 64-deep queue carries
(148 ms queued); travel `a/(24 f^2)`, peak speed `a/(8 f)`, `|a| <= a_cap`
by construction; shapers never touched. H1 response against the analytic
commanded acceleration, orientation and scale fitted over 5-8 Hz,
single-mode fit, shapers scored with `shaping::residual`, result as config
text.

## Decisions (verbatim from section 10; 1-8 DECIDED (a), 9 OPEN)

1. **Routes and order.** (a) Both, ringing tower first, accelerometer
   second; (b) accelerometer only; (c) ringing tower only for now.
   **Recommend (a):** the tower is about 300 lines and helps the Ender 3
   now; the accelerometer is the real tool and the Trident has one.
2. **Accelerometer for the Ender 3.** (a) None for now: the Ender uses the
   ringing tower; (b) an ADXL345 breakout on the SKR's `SPI1` header;
   (c) a USB accelerometer board with its own RP2040 (new board file, RP2040
   SPI). **Recommend (a) until you say what hardware you have:** (b) and
   (c) are each a slice 7 of their own, and only you know what you own.
3. **Excitation acceleration above the config's `max-accel`.** (a) A
   separate `resonance-test max-accel` in the config, default the axis
   limit, which you raise on purpose; (b) never above `max-accel`;
   (c) a per-run parameter only. **Recommend (a):** the Ender's 500 mm/s²
   gives a 3 µm excitation at 100 Hz, useless, and a config value is a
   deliberate, reviewable choice.
4. **Sample rate.** (a) 1600 Hz default, 3200 available; (b) 3200 always;
   (c) 800. **Recommend (a):** 800 Hz bandwidth covers every printer mode
   with margin at 25 % of the CAN bus; 3200 doubles the load for nothing
   below 400 Hz.
5. **Accelerometer code in the firmware image.** (a) Built into a device's
   image whenever the config declares an accelerometer on it; (b) only in
   a separate measurement image flashed for tuning; (c) in every image of
   a board that has one. **Recommend (a):** the EBB36 has room (estimate
   6 to 10 KiB of 15.7 KiB), and reflashing a CAN toolhead to tune is
   friction; (c) would spend the room on printers that never measure.
6. **How the result reaches the config.** (a) Config text to paste, plus
   "apply now" at run time; (b) the daemon writes it into the printer
   config or an include file; (c) run time only. **Recommend (a):** as
   `heater.calibrate` does; the config stays the user's file
   (`docs/config.md` "Ownership").
7. **Which shaper is suggested.** (a) The shortest shaper whose predicted
   remaining vibration is at most 10 %; (b) always the least remaining
   vibration; (c) show all three, suggest none. **Recommend (a):** a
   longer shaper rounds corners more; (b) picks `zvd` nearly every time.
8. **A G-code command for the measurement.** (a) No: daemon method, CLI
   and web only, as eddy calibration; (b) also a G-code command usable in
   macros and the console. **Recommend (a):** a 60 s unattended sweep at
   raised acceleration is not something a print file or macro should start;
   it can be added later.

9. **(OPEN, new in fix round 1) What happens to shapers a job changes.**
   (a) The job records the shapers in force at its start and restores them
   when it ends, on every path (done, cancel, abort, fault); a shaper set
   outside a job (console, "apply now") is untouched; (b) shapers reset to
   the config at job start and end, as `SET_VELOCITY_LIMIT` overrides do;
   (c) no change, the tower macros restore what they changed themselves.
   **Recommend (a):** it undoes the towers' changes on every path without
   discarding an "apply now" value before a test print, which (b) would do
   at job start; (c) cannot restore on a cancel or a fault.

## Slice plan (revised in fix round 1)

| # | slice | crates | size | depends on | bean |
|---|---|---|---|---|---|
| 1a | R1 host support: macro names (limits in force, kinematics limits, last move's cruise, shapers), job-scoped shaper restore, `Machine::restore_shaping` | kiseki-gcode, kiseki-machine, docs/user | ~350 | decision 9 | ksk-w4zz |
| 1b | R1 towers: RINGING_TOWER, SHAPER_TOWER, RINGING_RESULT macros, user doc, sim runs | configs, docs/user, docs/config.md, kiseki-gcode tests | ~350 | 1a | ksk-di85 |
| 2 | analysis library (orientation and scale, H1, coherence, mode fit, shaper scoring, suggestion) | kiseki-machine (pure) | ~800 | none | ksk-uxk2 |
| 3 | wire types, fw-core accel module, host client, sim plant event handler and sensor, config nodes | kiseki-proto, kiseki-fw-core, kiseki-host, kiseki-sim, kiseki-machine::sim, kiseki-config | ~1300 | none | ksk-qrcv |
| 4 | excitation generator (`excite.rs`, `MotorGen::add_cubic`, exclusive queue source), measurement run, resonance.check/.measure/.last, CLI, end-to-end virtual-time tests | kiseki-machine, kiseki-api, kiseki-printer, kiseki-cli | ~1500 | 2, 3 | later |
| 5 | firmware (G0B1 only): async SPI, adxl345_task (mock-tested), build option, EBB36 sizes | fw/*, kiseki-board, kiseki-config | ~800 | 3 | later |
| 6 | web "Resonance" section on #/calibration | web | ~600 | 4 | later |
| 7 | only if decided later: H723 SPI with a sensor on P6; an Ender 3 sensor | fw/*, configs/boards | ~400 each | 5 | later |

hwtests are listed per slice in the proposal's section 7; none created.

## Not established or not verified

- ADXL345 datasheet: the download from the vendor site failed (hung); it is
  not in `~/proj/kiseki-docs/`. All ADXL345 register and timing facts in
  section 3.1 are marked VERIFY and need page citations before slice 5.
- STM32G0B1 SPI2 alternate-function numbers for PB10/PB2/PB11: seen in
  DS13560 Rev 6's pin table text, not checked per pin; slice 5 verifies.
- EBB36 ADXL345 INT1/INT2 wiring: unknown (design polls, needs neither).
- What accelerometer hardware the user owns for the Ender 3; what the Sovol
  Zero carries.
- Flash, CPU and real-time cost figures are estimates (unmeasured);
  the eddy probe's 15 524 bytes on the EBB36 is the only measured precedent.
- No checks run (docs and beans only).
- Fix round 1: the excitation generator's queued-time figure (148 ms at
  130 Hz) is computed from the queue constants, not run in the simulator;
  slice 4's test `excitation_runs_at_its_frequency` checks it. The
  triangle-wave constants (1/8, 1/24, 8/pi^2) and the gain-check figures
  were checked numerically (throwaway Python, not committed).

## Fix round 1 (design review `~/proj/kiseki-docs/reviews/ksk-2xzs-design-review.md`)

| # | status | how |
|---|---|---|
| F1 | fixed | slice 1 split: 1a is new Rust (macro names for the limits in force, the kinematics limits, `printer.last_move.cruise`, the shapers; job-scoped shaper restore, `Machine::restore_shaping` that works Faulted and after an abort), ~350 lines, landed first; the tower aborts when the planner caps a band, `RINGING_RESULT` takes BAND and recomputes the speed; restore rule is new decision 9 (OPEN) |
| F2 | fixed | 2.1: the wall parallel to X shows Y and vice versa; count from a notch at `d_acc`; side `>= V^2/A + 20 mm`; corner speed `square-corner-velocity x sqrt(A / max-accel)` from `junction_speed`; parameters named by the axis measured |
| F3 | fixed | dedicated generator `kiseki-machine::excite`: chirped triangle acceleration, one cubic per half period (<= 20 ms pieces), `max(2f, 50)` segments/s per motor: 260 at 130 Hz vs 384 (0.6 x 64 / 0.1 s, depth 64 on every X/Y board, confirmed in code), 148 ms queued; `f_max <= 150 Hz`; bypasses lookahead and shaping; through `MotorGen` (new `add_cubic`), mirror bit-exact; analysis input the analytic waveform (rounding < 8.3e-4 µstep); table corrected; slice 4 test `excitation_runs_at_its_frequency`; "no new motion code" withdrawn |
| F4 | fixed | `resonance-test max-accel` is the generator's own bound, enforced by its pre-flight (and `MotorGen` wire checks as defence); no machine-wide limit override; kinematics wording fixed in the proposal and in the `docs/decisions.md` row |
| F5 | fixed | R2 no longer touches shapers; R1's restore is `Machine::restore_shaping` (direct set when the queue is idle and empty, any state) at every job end; fault table rewritten (section 4) |
| F6 | fixed | sweep from 5 Hz; direction and free gain `g0` over 5-8 Hz (attachment: `g0 >= 0.5`, residual <= 30 %); scale `g1 = g0 / g_model` in 0.8-1.25 after the mode fit; arithmetic shown (37 Hz: g0 1.032, g1 1.00; 15 Hz: 1.238); test with a 25 Hz mode |
| F7 | fixed | per-run values only narrow the config; `5 <= f_min < f_max <= min(150, rate/4)` in parser and API, refused with a message |
| F8 | fixed | `a(f) = min(max(k f, min(1000, a_cap)), a_cap)`; minimum lobe one microstep; Ender defaults refused before moving with "40.8 Hz / 5070 mm/s^2" (arithmetic shown); Trident defaults pass (7.4 µm vs 6.25); table recomputed for the triangle wave |
| F9 | fixed | generator stop: <= 250 ms committed + half a period + one period = 550 ms at 5 Hz, 262 ms at 130 Hz; the 2 s window is not used |
| F10 | fixed | `R = shaping::residual` stated, with its `e^{-ζ ω_n t_n}` normalisation |
| F11 | fixed | "kinematics `max-accel`" in the proposal (note under decision 3) and in the decisions row (wording only) |
| F12 | fixed | corner cut = `square-corner-velocity` x shaper length |
| F13 | fixed | `cs="main:PD9"` |
| F14 | fixed | Ownership rule cited in full under decision 6; config text is the interim until overlays exist |
| F15 | fixed | labels DECIDED/PROPOSED/OPEN made consistent; beans' "blocked on decisions" dropped, decisions item ticked |
| F16 | fixed | probe image fits by 256 B under exception ksk-k1u0; timed-step image leaves 10 796 B |
| F17 | fixed in part | FFT count ~95; clock offset figures corrected (uncertainty 0.65-1.1 ms, actual error max 176 µs, RTT up to 2.2 ms: the 2.2 ms is round trip, not model error); `SET_VELOCITY_LIMIT` cap cited from code; **rejected**: ack frames for batches, a topic has no reply (protocol.md), the model's ack frame is an enqueue reply |
| F18 | fixed | batch carries `left` (FIFO entries after the read); the fit uses reads with `left == 0` |
| F19 | fixed | two-mass plant (truth from eigenvalues), CoreXY cross-axis term, low-ζ test; `suggestion_reduces_ringing` judged by plant truth; plant integration is a 20 kHz World event handler in `SimPrinter` reading all devices' step counts |
| F20 | fixed | garbage-data row and messages (3.6.6, section 4) |
| F21 | fixed | H723 left out of slice 5 (no sensor fitted); slice 7 when one is fitted to P6 |
| 2.2 | fixed | decision 3 covers the sweep only; the tower stays under `max-accel`; whether it may exceed it stays OPEN (2.4) |

## Commit

jj change `txnmsmww` on bookmark `resonance-design` (the commit id changes when this note is amended; the change id does not).
