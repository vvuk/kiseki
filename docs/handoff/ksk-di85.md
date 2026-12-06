# Handoff: ksk-di85, resonance slice 1b (ringing tower, shaper tower, ruler formula)

Branch `resonance-1b` (workspace `../kiseki-ws-resonance-1b`), on `main`
b966b74b6449. Bean ksk-di85 completed (only its hwtests remain); ksk-2xzs
stays open with slice 1b ticked. Simulator only: nothing has been printed.

## What is built and where

No Rust code changed. Everything is config macros plus tests and docs.

- **Macros**: one block, `// ---- BEGIN resonance towers (ksk-di85) ----`
  to `// ---- END resonance towers ----`, of identical text at the end of
  `configs/printers/ender3-skr-mini-eddy.kdl` and
  `configs/printers/trident-manta-ebb36.kdl`:
  - `RINGING_TOWER`: the tower (2.1, 2.2, 2.4).
  - `RINGING_RESULT`: band number + `N` ripples over `D` mm gives the frequency and the config line.
  - `SHAPER_TOWER`: one shaper setting per band (2.2 step 4).
  - Hidden helpers (`visible=#false`): `RESONANCE_TOWER_BASE` (prime line, brim, first layer), `RESONANCE_TOWER_LAYER` (one layer with the optional notch and the speed check after each wall), `RESONANCE_TOWER_END` (retract, lift, park, heaters and fan off).
- **Which Ender 3 config**: `ender3-skr-mini-eddy.kdl`, the real printer
  (it already carries `PA_TOWER`). `ender3-skr-mini-test-fixture.kdl` is a
  simulator fixture with 200 mm/s and 2000 mm/s² limits, not the
  printer; it gets no macros.
- **Tests**: `crates/kiseki-gcode/tests/resonance_towers.rs`.
- **Docs**:
  - `docs/user/12-macros.md` "Ringing tower": how to print, the table, the numbers for both printers, measuring, the formula, a worked example, the shaper tower.
  - `docs/config.md` "Input shaping".
  - `docs/user/05-printer-configuration.md` (the shaper paragraph).
  - Proposal section 2.6 "As built: slice 1b"; title and status line.
  - `docs/dev/12-status.md`: a table row and the short version.

## Geometry and numbers

The tower is a single-wall square. Each layer starts at the front-left corner and goes counter-clockwise (front wall +X, right +Y, back −X, left −Y), with Z raised at that corner.
- **Layout:** layer 1 is the brim and first layer. Each band then has `bl = round(BAND_HEIGHT / LAYER)` layers (at least 4).
- **Band speeds:** `V_i = round(V_MIN + (V_MAX − V_MIN)(i − 1)/(BANDS − 1), 2)`.
- **Notch:** a 1 mm gap in each wall, at `V_i²/(2A)` from the wall's starting corner, on the first 2 layers of each band.
- **Counting window:** from the first crest past the notch to `SIZE − V_i²/(2A)`.
- **Side:** refused below `V_MAX²/A + 20`. `A` is read back from `printer.toolhead.accel` after `SET_VELOCITY_LIMIT ACCEL=<ACCEL>`, which is capped at the config's max-accel.
- **Fit:** brim, prime line (5 mm in front) and 5 mm of margin, and the end park, must lie on the bed, taken as 0 to the axis maximum on X and Y (fix round 1; the travel alone let the Trident go over its tool docks). Height plus 10 mm must fit the Z travel.

| | Ender 3, defaults | Trident, `V_MIN=60 V_MAX=120` |
|---|---|---|
| acceleration | 500 (config cap; warning) | 3000 |
| band speeds | 30, 35, 40, 45, 50 | 60, 75, 90, 105, 120 |
| notch | 0.9 to 2.5 mm | 0.6 to 2.4 mm |
| least side | 25 mm (40 used) | 24.8 mm (40 used) |
| footprint | X 95.3–139.8, Y 90.3–139.8 (travel 0–235) | X 127.8–172.3, Y 90.3–139.8 (travel X 0–300, Y −65–300) |
| height | 25.2 mm, 126 layers | 25.2 mm |
| ripple spacing at 40 Hz | 0.75–1.25 mm | 1.5–3 mm |
| flow, top band | 4.5 mm³/s | 10.8 mm³/s |

The defaults (30 to 50 mm/s) also run on the Trident, but the notch is then under 0.5 mm, so the doc recommends 60 to 120 mm/s there.

## Why the tower and RINGING_RESULT cannot disagree on a band's speed

1. **Same formula, same ranges, no defaults on the result.** Both macros compute `V_i` with the same formula text, `LET v={round(V_MIN + (V_MAX - V_MIN) * (i - 1) / (BANDS - 1), 2)}`. The result side uses `BAND` in place of `i`. `V_MIN`, `V_MAX`, `BANDS` have identical ranges in both macros; the tower has defaults, the result requires them (fix round 1). Test `the_band_speed_formula_is_written_once_in_meaning` checks the text, the ranges and that the result has no default.
2. **The speed comes from the band number.** `RINGING_RESULT` takes the band number and the layout, never a speed. The numbers are exact decimals, so the same expression gives the same value. The tower echoes the `RINGING_RESULT` line with its own `V_MIN`, `V_MAX` and `BANDS` filled in, after its table and as its last line. The result echoes the speed it assumed.
3. **Every wall really ran at `V_i`.** After each wall, `|printer.last_move.cruise − V_i| ≤ 0.5 %`; otherwise the macro ABORTs. A finished tower therefore had every wall planned at `V_i`. The walls are long enough to reach that speed: `SIZE ≥ V²/A + 20`.
4. **Tested end to end.** `ringing_tower_on_the_ender` and `_on_the_trident` compare three things on the planned moves: the tower's echoed table, each band's walls (cruise limit and committed peak equal `V_i` to 1e-6), and the speed `RINGING_RESULT` assumes for each band.
5. **No dependence on job state or the config's limits.** The result uses no state left by the job and no config limit, so a daemon restart or a later config change does not alter it. The only way to break agreement is to type the result different `V_MIN`, `V_MAX` or `BANDS` values than the tower used; none can be left out any more. The tower's final line and the result's echo both name the speed.

## M220 choice

The tower sets `M220 S100` at its start. The speed check is two-sided (±0.5 %).
- `printer.last_move.cruise` includes the factor, so a console `M220` during the tower changes the next wall's cruise and aborts the job. The message names band and speed and says "a speed factor is in force, M220 S100". One wall at the other speed gets printed before the abort.
- I did not compare against `V_i × factor`: the macro language has no name for the factor, and adding one would change scope.
- `printer.last_move.cruise` is unchanged.
- A job's `M220` does not reach the console: each job has its own interpreter.

## Deviations from sections 2.1 to 2.4 and from the brief

- **Two identical blocks instead of one included file.** An `include "macros/resonance-towers.kdl"` loads fine, but about 110 existing tests in 8 files fail with it (kiseki-config config/firmware, kiseki-machine mesh/periph/sensorless/ztilt, kiseki-gcode mesh, kiseki-printer gaps, kiseki-fwbuild elf). They copy the Trident or Ender config's text into a temporary directory and load it with no include dirs. Test `both_printers_carry_the_same_tower_block` keeps the two blocks equal. Draft bean ksk-nq5g covers the switch to an include.
- **Notch at `V²/(2A)`, with `v_j` taken as 0.** The front wall's corner is a full stop because Z is lifted there; at the other corners the difference is about 1 % of the distance. The notch is printed only on the first 2 layers of each band, so the rest of each band is unbroken wall.
- **The check runs after every wall and in both directions**, not only after the first wall of a band and only below.
- **`V_i` is rounded to 0.01 mm/s**, in both macros.
- **`RINGING_RESULT` prints the child line to paste inside `axis "y" { }`**, not a whole `axis` node, which would be a second node of the same name. It also prints a `SET_INPUT_SHAPER` line to try the value without editing the config.
- **`SHAPER_TOWER` prints one `TYPE` per tower.** Proposal 2.2 had "first mzv, optionally zv and zvd"; here you run the tower again with another `TYPE`.
- **The tower heats itself but does not home.** It refuses to start unless X, Y and Z are homed.

## Choices for the user

1. **Macro names:** `RINGING_TOWER`, `RINGING_RESULT`, `SHAPER_TOWER`; hidden helpers `RESONANCE_TOWER_BASE`, `RESONANCE_TOWER_LAYER`, `RESONANCE_TOWER_END`. All are in group `calibration`.
2. **Where they live:** identical blocks in both printer configs, not a shared include (see Deviations).
3. **`RINGING_TOWER` parameters and defaults:** `V_MIN` 30, `V_MAX` 50, `BANDS` 5 (2 to 10), `BAND_HEIGHT` 5, `SIZE` 40 (min 20), `ACCEL` 3000, `LAYER` 0.2, `WIDTH` 0.45, `FIRST_FEED` 20, `HOTEND` 200 (min 180, so `M109` lands safely above the 170 °C extrusion guard), `BED` 60 (0 leaves the bed alone), `FAN` 1, `BRIM` 5, `RETRACT` 1 mm (retraction speed F1800, capped by the extruder), `X`/`Y` at the centre of the travel. On the Trident that is Y 117.5, because its Y travel includes the docks.
4. **Fixed defaults on both printers (30 to 50 mm/s), not taken from the config's limits.** Defaults derived from limits would change if the config changed between print and measurement. The Trident is told, in the doc, to use `V_MIN=60 V_MAX=120`.
5. **`RINGING_RESULT` parameters:** `AXIS` (X/x/Y/y), `BAND`, `N` (1 to 100, whole), `D` (0.1 to 200 mm), `V_MIN`/`V_MAX`/`BANDS` as the tower, `TYPE` `mzv`, `DAMPING` 0.1.
   - The frequency is rounded to 0.1 Hz.
   - It refuses results outside 5 to 500 Hz.
   - It adds a note outside 15 to 150 Hz.
6. **`SHAPER_TOWER` parameters:** `FREQ_X`, `FREQ_Y` (required, 5 to 500), `TYPE` `mzv`, `DAMPING` 0.1, `FROM` 0.7, `TO` 1.3, `BANDS` 7, `SPEED` 50, `BAND_HEIGHT` 3. The rest are as for `RINGING_TOWER`.
7. **Speed check:** a tolerance of 0.5 % in both directions, after every wall, and `ABORT` when it fails. Messages:
   - `band N: the planner gives this wall X mm/s, not V mm/s, so the band would not run at its speed: a limit of the config cuts it, lower the speeds, or a speed factor is in force, M220 S100`
8. **M220:** reset to 100 by the tower; any factor during the tower aborts it (see above).
9. **Low acceleration:** below 2000 mm/s² the tower warns and still prints. It never raises limits itself; the warning tells the user what to raise and to roughly what (max-accel 2000 to 3000, max-velocity about 100) and says that this is their choice.
10. **Job-only:** checked through `printer.job.state`. A console call gets `RINGING_TOWER runs only as a print job: kiseki-cli print --run RINGING_TOWER`. `RINGING_RESULT` runs anywhere.
11. **Refusal messages before heating or moving:** home first; V_MAX above the velocity limit in force; V_MIN not below V_MAX; SIZE too small (the message gives the minimum); does not fit the bed (message names `X=` and `Y=`); taller than Z travel minus 10 mm; fewer than 4 layers per band; BANDS or BRIM not whole. `SHAPER_TOWER` also refuses an unknown TYPE and frequencies outside 5 to 500 Hz.
12. **End sequence:** retract, lift 10 mm above the top (capped at the Z max), park at X max(min, 0) + 5 / Y max − 5, part fan, hotend and bed off.
13. **Notch:** a 1 mm gap on 2 layers per band.

## Tests (`crates/kiseki-gcode/tests/resonance_towers.rs`, virtual time)

The test towers are small: 3 bands of 4 layers at 0.25 mm, a 26 mm side, 1 brim loop, the bed left alone, the hotend at 185 °C.

| test | what it checks |
|---|---|
| `ringing_tower_on_the_ender` | Runs to the end. Every planned move is inside the travel and within the kinematics max-velocity and max-accel; retractions are checked against the extruder's extrude-only limits. All 16 measured walls per band have cruise and peak equal to `V_i`. Shaping is off throughout. `RINGING_RESULT`'s speed equals the table for every band. Shapers are restored and heaters off. Also checks the warning, the notch 2.5 mm line and the final RINGING_RESULT line. |
| `ringing_tower_on_the_trident` | The same at 60 to 120 mm/s, 3000 mm/s², with no warning. |
| `default_tower_starts_on_the_ender`, `default_tower_starts_on_the_trident` | Every default is accepted. Checks the table and the limits up to the first band, then cancels. The full default tower is about 25 minutes of virtual time. |
| `a_band_the_planner_cuts_aborts` | X `max_velocity` 45: band 1 (40 mm/s) prints, band 2 (50 mm/s) aborts on its first X wall with "band 2: the planner gives this wall 45 mm/s, not 50 mm/s". Shapers restored, heaters off. |
| `a_speed_factor_aborts_the_tower` | A console `M220 S50` injected mid-tower aborts it with half the band's speed in the message. Band 1 ran at 30 mm/s. Shapers restored, heaters off. |
| `ringing_tower_refusals` | Unhomed, console calls (both towers), SIZE 24, X/Y not on the bed, V_MAX 60, V_MIN = V_MAX, too few layers, BANDS 2.5, SHAPER_TOWER frequency band and TYPE. None of them moves or heats. |
| `ringing_result_lines_and_refusals` | Exact lines for band 5 / 10 / 12.5 (40 Hz); band 2 X with zv; an uneven layout (36.67 mm/s); the try-it line sets the shaper; the note at 10 Hz. Refusals: band 6, band 4 of 3, band 0, band 1.5, N 2.5, D 0, D −3, 10000 Hz, 0.3 Hz, axis Z, type ei, no BAND. |
| `ringing_result_line_loads_in_both_configs` | The printed line, pasted inside `axis "y"` of each config, loads through `PrinterConfig::load` and gives that shaper. |
| `shaper_tower_on_the_ender`, `shaper_tower_on_the_trident` | The table; each band's shapers are in force on its middle layers; walls at SPEED; limits; shapers of before restored. |
| `cancelled_towers_give_back_the_shapers` | `SHAPER_TOWER` and `RINGING_TOWER` cancelled in band 2: the console's shapers come back, heaters off, Ready. |
| `paused_and_faulted_towers_give_back_the_shapers` | Paused, then cancelled while paused; and a thermistor short mid-tower (Faulted). Shapers restored, heaters off. |
| `both_printers_carry_the_same_tower_block` | The two blocks are the same text; both configs load all six macros. |
| `the_band_speed_formula_is_written_once_in_meaning` | The formula text and the layout ranges are identical in both macros; the result's three have no default. |

The first 15 take 0.3 to 6 s run alone and stay in the everyday set. The fix round's slow-list tests are in "Fix round 1".

## Check results

- `cargo test-quick`: 1978 passed, 28 skipped. This ran with the final macros and tests; later changes are only docs, beans and one clippy fix in the test file.
- `cargo nextest run -p kiseki-gcode --test resonance_towers`: 15 passed.
- Slow tests that load the edited configs (`--profile gate`): `trident_home_z_tilt_mesh_and_a_heated_print`, `cooling_fan_holds_the_sensor_and_never_faults_when_it_cannot`, `noise_near_the_tolerance_never_reads_as_divergence`, `mutated_configs_never_panic`: 4 passed.
- `cargo test --workspace --doc`: all ok.
- `cargo clippy --workspace --all-targets`: clean.
- `cargo fmt --check`: clean.
- The `cargo build-fw` resolve and flash-plan lines of AGENTS.md for both edited configs (main, eddy, tool): ok.
- Not run, as briefed: Miri, `cargo test-gate`, the firmware block, the web block. The thumbv6m build is unaffected (no Rust in the no_std crates changed).

## Untested

- Nothing has been printed. Whether the ripples are readable, especially on the Ender 3 at 500 mm/s², and whether frequencies from different bands agree is for hwtests 287 and 288.
- (Fixed in round 1: whole default towers now run in the slow list.)
- With pressure advance on, the advance caps could cut a wall; the cruise check would then abort. Not exercised (neither config has advance).
- Shaping caps on pure-axis walls do not cut them at the tested frequencies. Not checked at a very low shaper frequency.

## hwtest beans

Created as 283 and 284 (free on the `main` this branch started from);
renumbered to 287 and 288 because `main` has since gained 283 to 286.

- hwtest 287, ksk-uuxq (Ender 3, epic ksk-0juz): ringing tower, M220 abort, measuring, RINGING_RESULT on several bands, comparison with hwtest 177, shaper tower, shapers after a finished and a cancelled job.
- hwtest 288, ksk-1fo2 (Trident, epic ksk-ucrl): the same at 60 to 120 mm/s. Blocked by hwtests 133, 134, 135, 136.

## What remains

- ksk-nq5g (draft): one shared include instead of two blocks.
- Whether the tower may exceed max-accel stays OPEN (proposal 9).
- The `AGENTS.md` docs-index row for the proposal still says "proposal, not built". I left it alone because the in-flight `resonance-analysis` branch edits that row.

## Commits

- `447782ebb02a`: configs and tests.
- The docs, beans and this note: the next commit on bookmark `resonance-1b`.

## Fix round 1

Review: `~/proj/kiseki-docs/reviews/ksk-di85-review.md` (0 blockers, 2 should-fix, 6 minor, 5 notes). Two commits now (the fix is squashed into the two, the renumbering commit into the doc commit).

1. `RINGING_RESULT` wrong frequency without a word -> `V_MIN`, `V_MAX`, `BANDS` required on it (refused naming the missing one). The tower prints `to measure it, with these values: RINGING_RESULT AXIS=<X or Y> BAND=<band> N=<ripples> D=<mm> V_MIN=.. V_MAX=.. BANDS=..` right after its table and again at its end; the doc says to copy it. Tests: `ringing_result_needs_the_towers_layout` (each of the three omitted, then none, both printers), the tower tests now run the echoed line for every band and for a known spacing (top band, 10 ripples over 12.5 mm: speed x 0.8 Hz) on both printers, the formula test asserts no default on the result.
2. Tower off the bed -> both towers' fit check and the end park use the bed taken as 0 to the axis maximum (`max(axis min, 0)` as the lower end): **no config states a printable area a macro can read** (`printer.config.axes` has the travel only, the Ender 3 has no `bed-mesh`, the Trident's `bed-mesh` is the probe's area and no `printer.` name exposes it), so this is the stopgap the reviewer named, not a new parameter. Refusal says "does not fit the bed ... move it with X= and Y=". Tests: `towers_off_the_bed_are_refused` (one step beyond each edge, `Y=-20` and `Y=-65`, both towers, both printers: refused, nothing moves), `towers_stay_on_the_bed` (the four extreme positions, both towers, both printers, every XY move 5 mm or more inside the bed; slow), the full-height tests and the shared short tower test also check it. **Choice for the user:** whether to add a config name for the printable area (the macros would then use it instead of 0).
3. Where to measure -> doc says Y on the back wall (the front follows a Z move), X on either side wall, the final ECHO says it, hwtests 287/288 record front and back separately; no "5 to 10 ripples" any more: "count the whole ripples you can see clearly, even 2 or 3", with the reviewer's amplitude and decay figures and that readability is unknown until the hwtests. Tested: the Ender's last output line contains "Measure Y on the back wall".
4. Full-height test -> `full_tower_on_the_ender`, `full_tower_on_the_trident` (whole default towers; limits, on the bed, top Z 35.2, every wall at its band speed, and the constant-speed window of the reviewer's check, now asserted); the window check also runs in the short tower tests. Wall time alone about 12 s (Ender) and 8 s (Trident), `towers_stay_on_the_bed` about 35 s: all three on the slow list in `.config/nextest.toml` and `docs/development.md`.
5. Minors: 3 above; 4 text and "1.3 to 2 %" fixed (doc, proposal); 5 above; 6 "the notch is at most v_j²/2A (0.03 mm Ender, 0.004 mm Trident) after the true end" replaces "about 1 %" (proposal 2.6, this note); 7 the `HOTEND` parameter and the user doc give the 170 °C assumption and the `M109` ±2 °C reason, and say to use 10 °C above `min-extrude-temp` for another config; 8 doc: from the web, upload a G-code file whose one line is `RINGING_TOWER ...`, and where the table and final line appear.
Notes: N1, N2 need no doc line (N2's `M220` is in 12-macros "Modes"); N3 left to the integrator (287/288 unchanged); N4, N5 not this branch.

Not done: nothing of the eight findings. No Rust outside the test file, no committed limit changed.
