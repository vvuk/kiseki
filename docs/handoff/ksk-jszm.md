# Handoff: ksk-jszm, Manta M8P V2.0 board file and the Trident config on it

Branch `manta-board` (workspace `../kiseki-ws-manta-board`), on `main` at
`bc78e566`. Bean ksk-jszm is in progress, waiting for review.

## What is built

* `configs/boards/btt-manta-m8p-v2.0.board.kdl`: a single file (the chip
  is soldered, so there are no variants). Sources: BTT's V2.0 schematic
  (10 pages), the pinout image and the user manual from
  github.com/bigtreetech/Manta-M8P. Local copies are in the reference
  directory as `btt_manta_m8p_v2.0_{schematic,pinout_v2.0,manual_v2.0}`.
  Every fact cites `[SCH p. N]`, `[PIN]` or `[MAN p. N]`.
  * Chip H723ZE with the H7 chip code unchanged; 25 MHz crystal (Y2);
    Katapult at 0x20000.
  * USB on PA11/PA12, through the on-board FE1.1S hub and the RS2227
    switch to the CM's USB2. CAN on FDCAN1 PD0/PD1 is recorded but not
    built.
  * Sockets M1..M8, each with its own comm line (Mn-CS); DIAG jumpers on
    M1..M6 only.
  * Heaters BED-OUT and HE0..HE3; fans FAN0..FAN6 and IND-FAN (FAN5 and
    FAN6 are the PWM lines of 4-wire fans).
  * Thermistors TB and TH0..TH3, with PT1000 jumpers on TH0..TH3.
  * Endstop inputs M1-STOP..M6-STOP, IND-DET, 5V-DET; outputs PS-ON and
    Motor (PE9); status LED PC3, active low; RGB.
  * Headers Probe, FWS, I2C, SPI, TFT and EXP; buses I2C3 and SPI3. The
    two buses keep the input table at 30 of the wire's 32 slots.
  * PD9 is wired to the CM's GPIO4 and is deliberately left out of every
    node, so the firmware never drives it.
* `configs/printers/trident-manta-ebb36.kdl`, renamed from
  `trident-octopus-ebb36.kdl`.
  * From the owner's config (handed over under exception 3; read for
    facts only):
    * B on M1, A on M2, Z on M3/M4/M5.
    * A/B at 128 microsteps and 0.85 A, threshold 100, sensorless homing
      at 40 mm/s with a 60 mm retract; Y range -65..300.
    * Z: 4 mm lead, 64 microsteps, 0.6 A, range -2.5..250; Z homes at
      150,100 on the toolhead probe (EBB36 PB6, trigger high, at the
      nozzle).
    * Extruder: 4.232 mm per rotation (Sherpa Mini 50:8), 0.7 A,
      inverted.
    * Bed on HE0 through an SSR, TB, 100K 3950, max 120 °C (the pad's
      fuse opens at 125 °C), max-power 0.9.
    * Hotend 100K 3950; part fan on tool FAN2, hotend fan on tool FAN1.
    * Z tilt pivots and points, the mesh region, probing lift 5 and
      3 samples.
  * Toolhead 0 only. The toolhead id stays `trident-ebb36`; the main id
    is now `trident-manta` (a placeholder).
  * (Fix round: moved to `configs/sim/trident-manta-extras.kdl`.) The simulator-only extras (controller, exhaust and bay fans, the
    chamber and bay sensors, the case light) stay on the same output
    indices and are marked as not on the printer.
* `configs/sim/trident-chamber-heat.kdl`: `chamber_heat` moves to
  HE1/TH0, because HE0 is now the bed.
* Tests updated to the new config:
  * `kiseki-config` `config.rs`: the text edits.
  * `kiseki-machine`: ztilt, mesh, periph, sensorless.
  * `kiseki-gcode`: print, gcode_offset.
  * `kiseki-fwbuild`: elf, tool.
  * `kiseki-board`: a new `manta_m8p_loads` test and the Manta's pinned
    hash `0xc614_d34d_8377_6881` (fix round: `0x23fa_0945_54b1_19eb`).
* Docs: AGENTS.md (target order, the resolve line, the flash-plan line);
  `docs/config.md`; user guide chapters 02, 03, 05 and 10;
  `docs/dev/12-status.md`; `docs/hardware-test-queue.md` (Trident
  paragraph); `fw/README.md` (new Manta section); `docs/tmc2209.md`;
  `docs/std-heater-macros-proposal.md`.
* Beans:
  * ksk-eipv: H723 thermistors on ADC1/ADC2.
  * hwtest 270 (ksk-quf1, 269 before the rebase): board facts before the first power-up.
  * hwtest 271 (ksk-2iew, 270 before the rebase): first boot, blocked by ksk-eipv and 270.
  * The open Trident hwtest beans now point at the renamed config file.

## Blocker: no Manta image

The H723 build reads thermistors only on ADC3 (`h723_adc3_channel`:
PF3..PF10, the Octopus pins). The Manta's thermistors are ADC1/ADC2
inputs (PB1, PB0, PC5, PC4, PA7). Both `cargo build-fw btt-manta-m8p-v2.0
--board` and the config's `main` device stop in build.rs with "thermistor
`TB` on PB1: not an ADC3 input this build supports". I did not change
`fw/`, as the brief says to report first. The work is bean ksk-eipv.
Nothing else in `fw/` turned out to be Octopus-specific:
* the PLL handles 25 MHz;
* the safe-level code covers ports A..H;
* five STEP ports are within the step-output limit.

## Deviations

* Some tests layer the earlier geometry onto the real config. The owner's
  probe sits at the nozzle and the pivots lie far outside the probe
  points, so:
  * `mesh.rs` applies `offset_probe`: probe 25 mm behind the nozzle,
    mesh 30..270, Z homed at 150,150, Z from 0, fade from 1, lift 10,
    2 samples. This keeps the probe-offset coverage.
  * Two `ztilt.rs` scenarios (oscillation, and swapped pivots with a big
    tilt) use `compact`, the earlier pivots and points: their margins
    cannot be met with the real pivots.
* `gcode_offset.rs` now compares the probed heights within 0.0005 mm
  instead of exactly; the corrections are still compared exactly. At
  3200 steps/mm the two runs differ by one microstep.
* `print.rs`:
  * The Trident print bound is now 247 s. The run takes 239.6 s because
    the bed heats at 0.9; at full power it is 221.4 s, against 220.2 s
    before, so motion is not slower.
  * The test's expected extruder position now applies the motor
    inversion (the owner's extruder is inverted).
* Left unrenamed, because they are history: a recorded telemetry sample
  and its monitor and web tests (`h.printer == "trident-octopus-ebb36"`),
  completed beans, handoff notes, the env-build table in
  `docs/firmware-build-proposal.md`, and two of my bean files (ksk-b7tb
  belongs to the other branch; ksk-yods is a measurement record).

## Choices for the user

* Board names: steppers `M1`..`M8`, endstops `M1-STOP`.., `TH0`..`TH3`,
  `BED` on connector `BED-OUT`, `IND-FAN`, `IND-DET`, `5V-DET`, `Motor`
  (PE9). Header `EXP` is the single 18-pin display connector. Buses
  `I2C3` and `SPI3`.
* Main device id `trident-manta` (a placeholder until Kiseki's image runs).
* Bed: max-temp 120, max-target 110, max-power 0.9, bang-bang ±1 °C (the
  owner's PID gains are not carried over).
* Hotend: max-temp 300, max-target 285, bang-bang.
* Z homing: `position 0`, so the trigger height is to be measured (the
  owner's earlier setup noted about 0.27 mm); speed 5, second-speed 2,
  retract 3 (the owner used no retract).
* Z motors max-current 0.8 and the extruder's 1.0 are unknown ratings,
  marked VERIFY.
* Probing: sample-tolerance 0.02, Z tilt tolerance 0.025 (the owner's
  retry tolerance), fade from Z0.
* Not carried over: pressure advance, the second toolhead and the tool
  changer, the experimental bed probes (Bigfoot, a BTT Eddy USB),
  `max-extrude-cross-section`.

## Checks (all run on the final tree)

* `cargo test-quick`: 1737 passed, 26 skipped.
* Slow tests of the area: 5 passed:
  * `ztilt` noise_near_the_tolerance;
  * `periph` cooling_fan_holds;
  * `gcode` mesh trident_home_z_tilt_mesh_and_a_heated_print;
  * `config` mutated_configs_never_panic;
  * `gcode` job range_wait_deadline.
* `cargo test --workspace --doc`: ok. Clippy: clean. `cargo fmt --check`:
  ok. thumbv6m build: ok.
* AGENTS.md build-fw blocks: resolve (with the Manta line) ok; flash plan
  (with the Manta `main` line) ok. EBB36 `tool` image built: text 88 368
  B, data 168, bss 13 224.
* Manta image: fails as described above.
* One earlier test-quick run failed `kiseki-host::triggered_links
  pty_to_pty_clean_trigger` (real-time pty) once. It passed in the next
  two full runs; it is unrelated to this change.

## Not verified

Nothing has run on hardware. Every board fact comes from BTT's documents;
hwtest 269 checks them before power-up.

## Fix round (review of b4d167e3)

Rebased onto `main` b195b3cc (with h723-window fce082c2 and can-irq-prio
3d04cfa4). No conflicts. The Trident config never had a `flash-size`,
and none is left anywhere under `configs/` or the docs. Main's window and
log changes leave the pinned build hashes as they were: SKR fixture
0x69a2_d34f_5191_51de, Trident tool 0xdff0_6513_22b0_1d1d, EBB36 board
0x95d5_6063_b7af_b060. `build-fw --print` for the tool shows the log
default "for a 120 KiB writable window".

1. **major (Z tilt noise):** both tests now inject
   `NEAR_TOL_NOISE` = ±0.008 mm, so one point's samples spread up to 0.016 mm.
   That is 80 % of the config's sample-tolerance 0.02, the same ratio as
   ±0.004 against 0.01 before, and 64 % of the tolerance 0.025. The real
   geometry is kept and `converged >= 6` is still asserted (measured: 12 of
   12; the count is now printed). `assert_near_tol_config()` fails if the
   config's tolerances change, so the noise gets rescaled with them.
2. **PT1000 pull-up:** the Manta's four jumpers are now 2195 Ω (4.7K ‖
   4.12K, [SCH p. 4]), and the Manta hash is re-pinned:
   0x23fa_0945_54b1_19eb. EBB36: its schematic is not in
   `~/proj/kiseki-docs`, so the value stays 2188, marked UNVERIFIED with
   the arithmetic and the cost of a change (board hash, every flashed
   EBB36 image needs a reflash). The `kiseki-thermal` sensor test value is
   unchanged.
3. **R77:** the comment now says 10K pull-up to 5VIN at the buffer output,
   U18 pin 1 tied to GND, R75 holds PE9 low and the powered buffer drives
   the output low.
4. **IND/FAN:** connector P10 (1 VCool, silkscreen VF6; 2 GND; 3 signal)
   and 3-pin selector P11 (1-2 FAN, 2-3 IND). IND-FAN is noted as not
   behind the buffers.
5. **DIAG link:** marked UNVERIFIED in the board file (the single-ended
   Mn-DIAG net, no DIAG pin on the socket symbol, [MAN p. 11]). hwtest 270
   gets a "DIAG jumpers" step: continuity from the M1/M2 module DIAG pin to
   PF4/PF3 with the jumper fitted, open with it removed.
6. **hwtest numbers:** ksk-quf1 is now hwtest 270 and ksk-2iew hwtest 271
   (titles, file names, bodies, blocked-by text, `docs/dev/12-status.md`,
   `docs/hardware-test-queue.md`, `fw/README.md`, ksk-jszm, this note).
   ksk-jszm records that 272 is taken by h7-adc12's ksk-53ib.
7. **Simulator extras:** moved to `configs/sim/trident-manta-extras.kdl`,
   which `include`s the printer file. The real config now holds only what
   is on the printer. `trident-chamber-heat.kdl` includes the extras
   layer. `periph.rs` (3 places) and `gaps.rs` now edit a flattened
   printer + extras text (`trident_sim_text()`); `daemon.rs`
   `thermal_warnings_...` loads the layer. The new file is listed in
   `docs/config.md` and user guide 05; the std-heater-macros fixture line
   is updated.
   Side effect: `kiseki-machine` `mesh`
   `switch_probe_mesh_matches_the_surface_and_moves_follow_it` asserted the
   reported logical Z within 1e-6. That value comes from whole Z
   microsteps (3.125 µm at 3200 steps/mm) with the mesh removed, so it was
   exact only by luck of the simulator's noise stream, which changes when
   sensors are removed: 0.19984 reported. The bound is now half a Z
   microstep. With the extras put back the old bound passed, so this is
   test brittleness, not a motion change.
8. **IND-DET jumper (note):** marked UNVERIFIED, citing both sources.
   hwtest 270 gets a JP1 measurement step.
9. **position-min -2.5 (note):** a VERIFY comment on the pair in the
   config. The value is unchanged: it is a choice for the user.
10. **Bean wording:** ksk-jszm "Built" now says IND-FAN drives Q2 directly.
11. **HALT_AT_MS:** the comment now says "a probing descent (not
    necessarily the first)". The test's own probing-phase assertions guard
    it.
12. **EBB36 size:** rebuilt on this tree: text 88 480 + data 168 = 88 648
    B, 72.1 % of the 120 KiB window. `fw/README.md` is updated.

Choices for the user: EBB36 PT1000 left at 2188 (UNVERIFIED) to avoid a
board-hash change; position-min -2.5 kept; noise rescaled rather than
tolerances overridden in the fixture.

Checks (final tree): `cargo test-quick` 1744 passed, 26 skipped. Doc-tests
ok (21 results, 0 failed). Clippy clean. fmt ok. thumbv6m build ok. The
AGENTS.md build-fw blocks (resolve, config devices, flash plan) ok, and
the EBB36 `tool` image built. Trident-area slow tests, 5 of 5 passed:
ztilt noise_near, periph cooling_fan_holds, gcode mesh trident_home...,
config mutated_configs, gcode job range_wait_deadline. Firmware and web
blocks were not run: no `fw/` or `web/` change.
