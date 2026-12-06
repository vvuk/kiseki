# Handoff: ksk-uxk2, resonance slice 2 (analysis library)

Bean ksk-uxk2 completed after fix round 1 (finding 3 finished on the
user's decision 10; see "Fix round 1" at the end); parent ksk-2xzs stays
open. Workspace
`../kiseki-ws-resonance-analysis`, bookmark `resonance-analysis` (on top of
`main` 3ab33bc5). Commit ids at the end.

## What is built

`crates/kiseki-machine/src/resonance/`, pure host code (no I/O, clock,
threads, device, wire types; no new dependency):

| file | contents |
|---|---|
| `mod.rs` | `analyse`, `Recording`, `Options`, `Refusal`, `AxisResult`, `Mode`, `Candidate`, `Plot`, `shaper_line`; the pipeline and peak finding |
| `fft.rs` | `Complex`, an iterative radix-2 FFT (own code, about 100 lines with its test) |
| `spectrum.rs` | timing (median interval, gaps, irregular stamps), Welch cross-spectra (2048 Hann, 50 %, mean removed, gap segments skipped) of `u` against the three channels, full 3x3 `S_yy` so one pass serves orientation and H1 |
| `fit.rs` | single-mode model `H(r) = (1 + j2ζr)/(1 - r² + j2ζr)`, least-squares fit on `|H|²` (grid then pattern search; the joint fit's start), half-power damping |
| `modal.rs` | (fix round 1) the composite modal model `e^{-j2πfτ}(a0 + Σ c_i (H_i - 1))` and its joint fit on the complex H1: separable least squares, bounded Levenberg-Marquardt, 100-iteration cap |
| `score.rs` | `score_bins` and `remaining` (V; together the whole definition of the score) with `shaping::impulses`/`shaping::residual`, frequency search 0.6 to 1.5 × main mode in 0.1 Hz, damping clamp 0.02 to 0.5 rounded to 0.01, `suggest` (decision 7) |
| `tests.rs` | section 3.5 chirped triangle waveform, RK4 plants (single mode, two masses, rigid), simulated sensor (rotation, gravity, 4 mg noise, 3.9 mg quantisation, scale), the tests |

## Surface slice 4 will call

```rust
use kiseki_machine::resonance::{analyse, Options, Recording};
let r = analyse(Axis::X, &Recording { times, accel, commanded }, &Options::new(f_min, f_max))?;
r.modes;            // strongest first: frequency, damping, peak_gain, damping_half_power, poorly_resolved, damping_unresolved()
r.candidates;       // zv, mzv, zvd: shaper (ShaperConfig), remaining, length, corner_cut(scv)
r.suggestion;       // the suggested Candidate; r.suggested its index; r.flagged, r.unresolved
r.orientation;      // direction, gain (g0), residual, scale (g1)
r.plot;             // per bin: frequency, gain, coherence, used, shaped[candidate]
r.config_line();    // input-shaper "mzv" frequency=45.5 damping=0.08
r.config_text(Some("2026-12-06")); // axis "x" { ... }   // measured 2026-12-06, remaining 8 %
// unresolved: // measured 2026-12-06; the resonances are poorly resolved, (no number)
```

`times` s, `accel` sensor frame mm/s² with gravity, `commanded` the
analytic commanded acceleration (mm/s²) at the same instants. `Refusal`
implements `Display` with the user message.

## Deviations from section 3.6 (detail and numbers: proposal section 12)

1. **Score = predicted remaining vibration, robust within ±5 %**
   (decision 10, the user, 2026-12-06; the ±5 % PROPOSED). Replaces 3.6's
   band-weighted `V` and the ±30 % window of the first build: the position
   ringing a shaper leaves after a corner on the fitted modes, each mode
   weighted by its share of the unshaped ringing, as a fraction of the
   unshaped ringing; and its worst case with the modes moved together by
   up to ±5 %. A shaper passes when both are at most 10 %. Proposal
   section 12 item 1, with the per-plant table.
2. **Modes fitted jointly with the additive modal model on the complex
   H1** (fix round 1, replacing the divide-out refit, which assumed a
   series chain). Delay and scale are fitted too. Proposal section 12
   item 2.
3. **Unresolved results** (fix round 1): a poorly resolved mode, a poor
   joint fit (misfit over 6 %), collapsed modes or an unexplained merged
   peak make the result `unresolved` and `flagged`; the config text then
   gives no number.
4. Orientation band `[f_min, f_min + 3]` (5 to 8 Hz by default), so a
   narrowed `f_min` still works; since fix round 1 phase-free (principal
   eigenvector of the explained cross-spectral matrix).
5. Added or split refusals: lengths, non-finite (with index), irregular
   timestamps, too few gap-free segments, **lost samples over the
   orientation band** (fix round 1), no commanded energy, **low gain**
   split from "do not follow", scale also when no mode fits and `g0` is
   off, "no usable response" also when the usable bins stop early (more
   than 10 % of the band below `f_max`).
6. No date in the config text comment unless the caller passes one.
7. `g_model` from the whole fitted model at unit scale (fix round 1; first
   built from the strongest mode only).

## Choices for the user

- Decision 10's tolerance, **±5 %, PROPOSED** (direction DECIDED). With
  it `zv` passes on every single-mode test plant and is suggested where
  `mzv` was before (shorter shaper, less corner rounding); multi-mode
  plants get `mzv` or `zv`.
- The score's reference is the position ringing after one corner. Other
  moves read higher on multi-mode plants: steps whose duration cancels the
  main mode's own ringing (antiresonance plant `zv`: up to 0.30 against
  0.053), and acceleration (not position) after a doublet (35+90 Hz `zv`:
  0.49). Proposal section 12 item 1, "What other moves show".
- The config comment: `remaining vibration under 1 %, at most 7 % if the
  resonances are up to 5 % off` (+ `; above the 10 % target` when nothing
  passes); "under 1 %" below 0.5 %.
- Deviation 2: the joint modal fit, with a fitted sensor delay (up to
  ±10 ms) and scale; no product model (the additive one fits the series
  chain within 3 %).
- Unresolved results: the config comment says "the resonances are poorly
  resolved, the remaining vibration is not known: check with a test
  print" instead of a percentage. Thresholds: joint misfit 6 %, merged
  peak 10 % over the model, half-power disagreement 30 % (as before).
- `Options` now has private fields: a caller sets only the band.
- Orientation band follows `f_min` (always 3 Hz wide).
- Precision of the config text: frequency 0.1 Hz, damping 0.01 (scored at
  that precision); damping clamped to 0.02 to 0.5.
- Limits: gap = interval over 1.5 nominal, at most 1 % lost, at least 4
  gap-free 2048-sample segments, at most 4 modes, "usable bins stop early"
  at 10 % of the band.
- Refusal message wording (`Refusal` in `mod.rs`).
- Damping under 0.02 is kept as fitted and flagged (`damping_unresolved()`),
  for the surfaces to print "≤ 0.02".

## FFT

Own radix-2 (no `rustfft`): the workspace has no FFT dependency, one
power-of-two length is all Welch needs, and the code is about 60 lines
plus a test against the direct DFT.

## Config round-trip

Possible without a wrong-way dependency (`kiseki-machine` already depends
on `kiseki-config`): `config_text_round_trips_through_the_loader` puts the
suggested line into the X axis of `configs/printers/ender3-skr-mini-test-fixture.kdl`
(temp copy), loads it with `PrinterConfig::load` and compares the
`ShaperConfig` exactly.

## Tests (as first built: 25; fix round 1 adds 14, listed there; all with seeded 4 mg noise and 3.9 mg quantisation unless noted)

| test | asserts, tolerance and why |
|---|---|
| `fft::matches_the_direct_dft`, `refuses_other_lengths` | error ≤ 1e-9 of the largest coefficient (f64 rounding) |
| `spectrum::timing_*`, `welch_of_a_scaled_copy` | gaps and missing count exact; H1 of a scaled copy exact to 1e-9; gravity channel removed |
| `fit::fit_recovers_exact_model` | exact model points: `f_n`, ζ within 1e-4 relative (search stop 1e-6); half power within 15 % of ζ (the transmissibility numerator widens it) |
| `fit::fit_refuses_flat_or_short_data`, `model_matches_its_magnitude` | None on flat/short/NaN; model 1e-12 |
| `score::remaining_is_shaping_residual` | one weighted bin: V = `shaping::residual` to 1e-12 (normalisation included, review F10) |
| `score::suggestion_rule_at_ten_percent` | 0.10 accepted, 0.1000001 not; least V flagged when none |
| `finds_single_modes_on_x_and_y` | X 48/0.08, Y 37/0.12: `f_n` 2 %, ζ ±0.03, `g1` 0.95 to 1.05 (section 5); one mode only |
| `h1_matches_the_analytic_response` | `|H|` within 6 % of the analytic plant 10 to 120 Hz (seen 2.7 %, Hann smear at the peak), ≥ 90 % bins used |
| `finds_both_modes_of_a_two_mass_plant` | truth from Durand-Kerner roots of `det(M s² + C s + K)` (45.77/0.049, 89.67/0.075); both `f_n` within 3 % (section 5), ζ within 0.01 (errors seen after fix round 1 0.0021, 0.0007), stronger first, not flagged |
| `low_damping` | 48/0.03: `f_n` 1 %, ζ +0.02/-0.01 (section 5) |
| `low_mode_passes_the_gain_checks` | 25/0.1: 2 %, `g0` 1.074 ± 0.03 (3.6's arithmetic), `g1` 0.95 to 1.05 (review F6) |
| `rotated_sensor_with_gravity` | 30° about Z and upside down: direction within 0.01 per component, `f_n` 2 % |
| `scale_errors_are_refused` | ×8 → `Scale` (7 to 9), ×1/8 → `LowGain`, ×1.1 accepted with `g1` 1.1 ± 0.05 |
| `lost_samples` | 0.5 % in 4 bursts: `f_n` within 1 %; 3 % → `Lost` |
| `malformed_inputs_are_refused` | empty, short, mismatched, Z, bad bands, bad segment, NaN/±inf in each slice (index), timestamps back/repeat/bunched, overflowing values, all zero, nonsense options, gaps leaving too few segments |
| `garbage_data_gives_a_message` | zero command, stuck, saturated, random, bed-slinger Y on a toolhead sensor (residual > 90 %), sensor dying after 3 s (`NoUsableResponse` < 20 Hz), rigid axis and a 200 Hz mode (`NoResonance`) |
| `half_power_cross_check_flags_a_bad_peak` | exact peak not flagged; flattened peak flagged |
| `suggestion_reduces_ringing` | suggested shaper (via `shaping::impulses`) on a 3000 mm/s² move: ringing rms ratio ≤ 2V and ≤ 0.2 (section 5); single modes: equal to `residual` at the true mode within 0.02 + 10 % (seen 3 decimals); plants 48/0.08 (0.042 vs V 0.080), 37/0.12 (0.057 vs 0.080), two-mass (0.022 vs 0.092); since fix round 1 also worst real ringing (doublet, 10 to 100 ms steps) ≤ V + 0.02 |
| `suggestion_is_the_shortest_under_ten_percent` | real result follows decision 7; candidates pass `ShaperConfig::check`; 150 to 170 plot points |
| `config_text_round_trips_through_the_loader` | above |

## Checks (each run once, in the workspace)

- `cargo test -p kiseki-machine --lib resonance`: 25 passed.
- `cargo test-quick`: 1904 tests run: 1904 passed, 27 skipped (84 s).
- `cargo test --workspace --doc`: all ok (2 doc-tests, none failed).
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- No Miri, test-gate, firmware or web blocks (nothing they build changed).

## Untested / not done

- Only synthetic data: the method on a real frame is slice 4's hwtests.
- The sensor's rate error and the tick regression (slice 3/4): the
  analysis trusts the timestamps.
- Cross-axis coupling on CoreXY: only the orientation fit sees it here
  (the rotated-sensor test); the sim plant term is slice 3.
- Many small gaps with a chirp: each costs about two segments (bean
  ksk-mmgc).
- No hwtest bean: no hardware-dependent claim.

## What remains

Slices 3 to 6 (wire and sim plant, excitation and run, firmware, web).
Bean ksk-mmgc (gap handling).

## Commits

See `jj log -r 'main..resonance-analysis'`: the library commit and the
docs/handoff commit.

## Fix round 1 (review `kiseki-docs/reviews/ksk-uxk2-review.md`)

Squashed into the two commits of the branch (no new commits): code and
tests into change `snuyymqw` (library), docs and beans into `oknlrvny`.
Base `main` unchanged (3ab33bc5); not rebased (the integrator does that).
No conflicted commit. Everything inside `crates/kiseki-machine/src/resonance/`,
its tests and the named docs (`AGENTS.md` docs-index row, proposal
sections 5, 7 and 12, the status entry, beans ksk-uxk2 and ksk-mmgc).

Per finding:

1. **Fixed (design as ruled).** New `modal.rs`: the additive modal model
   `e^{-j2πfτ} (a0 + Σ c_i (H_i - 1))`, real `c_i`, fitted jointly on the
   complex H1 over the union of the mode windows and the orientation band
   (separable least squares for `a0`, `c_i`; bounded Levenberg-Marquardt
   for `f_i`, `ζ_i`, `τ`; 100-iteration cap; no panic, `None` instead of a
   NaN; never worse than the single-mode start). A sensor delay `τ`
   (±10 ms) is part of the model: using the phase without it would break
   on any real sensor's filter delay (test with 1.9 ms). Starts: the
   single-mode fit unless pulled more than 5 % + ζ² off its peak, else
   the peak; up to seven starts when the first fit is poor. No product
   model: the additive one fits the series two-mass plant within 3 %
   (45.75/0.051 and 89.91/0.076 against 45.77/0.049 and 89.67/0.075).
   Three modes 38/55/85: before 35.14 ζ 0.39 (+58.53, 89.69), unflagged
   `mzv` 25.6 Hz "10 %" really 0.26 to 0.56; after 37.98/0.062,
   54.99/0.051, 85.00/0.050, suggestion `mzv` 43.1 Hz V 0.203, flagged
   above the target, real worst 0.219. Close 40+56: before 38.89/0.222,
   61.83/0.179; after 39.98/0.062, 56.00/0.061. Far 35+90: before
   91.10/0.027 for the second; after 34.98/0.063, 90.00/0.060.
   Antiresonance 40 (1.3) + 60 (-0.3): before 58.94/0.196; after
   40.00/0.053, 60.01/0.052 with a negative participation. Tests
   `modal_close_modes`, `modal_merged_peak_is_added` (40+50, the second
   peak inside the first's ±30 %, recovered by the merged-peak rule),
   `modal_far_modes`, `modal_three_modes`, `modal_antiresonance`,
   `modal_three_close_modes` (38/50/62), `broad_modes` (ζ 0.3 and 0.45),
   all `f_n` within 1 % and ζ within 0.01 (0.02 for the broad ones);
   seen at most 0.05 % and 0.003. `modal::recovers_an_exact_composite`,
   `modal::bad_input_gives_none_or_finite`, `sensor_delay_is_modelled`.
2. **Fixed.** `AxisResult::unresolved`: a poorly resolved mode (half-power
   of the isolated mode's response off by 30 %, or joint misfit over 6 %),
   collapsed modes, or a merged peak the model does not explain (over 1.1
   times the model). `flagged` = above target or unresolved. The config
   comment of an unresolved result says "the resonances are poorly
   resolved, the remaining vibration is not known: check with a test
   print" and carries no number. Test `unresolved_results_say_so` (40+44
   Hz overlapping modes; a sensor clipped at 1.2 g);
   `half_power_cross_check_flags_a_bad_peak` now asserts `unresolved` too.
   The reviewer's cases (40+56, 38/50/62) are now resolved, so they are
   no longer the flag's examples.
3. **Fixed on decision 10** (follow-up, same commits). The window score
   (`score_bins`, `remaining`, `Bin`) is removed. `score::predicted`:
   `V = sqrt(Σ w_i R_i² / Σ w_i)`, `R_i = shaping::residual` at each fitted
   mode, `w_i = (c_i/ω_i²)²/(ζ_i ω_i)` (position ringing energy after an
   acceleration edge). `score::worst`: max of `V` with all modes times a
   common `s` in `1 ± 0.05`, on a grid fine enough that a Lipschitz bound
   between points is ≤ 0.001, the bound added. `best_of` minimises the
   worst case (21-point grid). `Candidate` carries `remaining` (nominal),
   `worst`, `passes`, `length`; `AxisResult::tolerance`. Suggestion: the
   shortest (by length) that passes, else least worst flagged. 48 Hz,
   ζ 0.08: `zv` 48.0 Hz nominal 0.002, worst 0.070, passes and is
   suggested (before `mzv` 45.5, band average 0.080; the reviewer's real
   `zv` 1.2 % now reads 0.1 % at the exact fitted frequency). Per-plant
   table: proposal section 12 item 1. Tests
   `score::predicted_is_shaping_residual`,
   `score::predicted_weighs_the_modes`, `score::worst_bounds_the_maximum`,
   `score::suggestion_rule_at_its_boundaries`,
   `suggestion_is_the_shortest_that_passes`, `nothing_passes_is_flagged`.
4. **Fixed.** Direction = principal eigenvector of
   `C = Σ Re(S_uy^* S_uy^T)/S_uu` over the band (sign in phase with `u`),
   `g0 = sqrt(dᵀCd / ΣS_uu)`, residual `1 - dᵀCd / tr S_yy`, `g_model` the
   same rms gain of the fitted model at unit scale. `f_min` 20 with a
   24 Hz mode: before refused (residual 42 %), after residual 1.5 %, `g1`
   1.03, 24.01 Hz. 9 Hz with the default sweep: residual 0.232 → 0.074.
   Rotation, sign, gravity and scale tests pass with unchanged tolerances
   (direction sign recovered upside down). Test
   `orientation_band_near_a_mode` (24 Hz with `f_min` 20; 9, 12, 15 Hz).
5. **Fixed.** `Refusal::LostBand` when lost samples removed every
   stretch over the orientation band (checked by the commanded spectrum
   with gaps ignored) instead of "the sweep must start at the lowest
   frequency". The 0.5 % and 0.9 % figures are in ksk-mmgc; section 12
   item 8 qualifies "up to 1 % tolerated". Test
   `lost_batches_name_the_losses` (0.5 % → result within 1 %, 0.9 % →
   `LostBand`).
6. **Fixed.** In `attempt`, the weaker of two modes whose half-power bands
   overlap is dropped and the rest refitted (and the result marked
   unresolved); a mode on a bound is dropped as before. Test
   `collapsed_modes_are_merged` (two starts on one exact mode → one mode
   at 48.000 Hz, `collapsed`).
7. **Fixed.** `Options` fields private (only `Options::new(f_min, f_max)`
   outside the module: the smaller surface); limits compared so NaN
   refuses. `malformed_inputs_are_refused` sets NaN `lost_max`,
   `gain_min`, `residual_max` (as the reviewer did) and gets `Lost`,
   `LowGain`, `NotFollowing`.
8. **Fixed.** `pub use score::{..}` removed; `score`, `fit` items and the
   constants `pub(crate)`. `Mode` gained a crate-only `participation`.
9. **Fixed.** `assert_ringing_backed`, on every plant including
   38/50/62 Hz (before: 0.092 against a real 0.133): the real position
   ringing after a corner with the suggested shaper ≤ nominal + 0.02, and
   with the plant's frequencies at -5 % and +5 % ≤ worst + 0.02. Margin
   0.02: the fitted ζ is off by up to 0.01, which leaves about 0.016 of a
   `zv` at its mode; seen at most 0.010 nominal, 0.005 at ±5 %. No plant
   passes by the score while its real corner ringing exceeds 10 % + the
   margin (largest: 0.095, antiresonance at +5 %). The review's other moves
   (released steps, acceleration doublet) do exceed it on multi-mode
   plants; reported in section 12 item 1, not asserted.
10. **Fixed (doc).** Section 12 item 8: wrong timestamps refuse rather
    than shift (1 % off: "no usable response above 33.3 Hz"; batch stamps:
    "too many lost samples (60 %)").
11. **Fixed (doc).** `AGENTS.md` docs-index row: accepted, the analysis
    library built (slice 2, synthetic data, nothing drives it).
12. **Left as untested, as ruled.** Added to section 5 (slice 4's
    end-to-end tests) and section 7's slice 4 hwtest row (used-bin
    coverage and coherence with real noise).

Also: the reviewer's 318-case no-panic fuzz and the 10-minute recording
rerun once on the new code, temporarily, after the first part and again
after finding 3 (0.9 s): no panic, every case a typed refusal.

New choices for the user (also under "Choices for the user"): the
unresolved config wording; thresholds misfit 6 %, merged excess 10 %;
the fitted delay range ±10 ms; private `Options`; decision 10's ±5 %
(PROPOSED), the corner-in-position reference, the new config comment.

New tests (14 in the first part, then for finding 3: the four `score::`
tests above replacing the two window-score ones, and
`suggestion_is_the_shortest_that_passes` (renamed from
`suggestion_is_the_shortest_under_ten_percent`), `nothing_passes_is_flagged`;
42 in all): `modal::recovers_an_exact_composite`,
`modal::bad_input_gives_none_or_finite`, `modal_close_modes`,
`modal_merged_peak_is_added`, `modal_far_modes`, `modal_three_modes`,
`modal_antiresonance`, `modal_three_close_modes`, `broad_modes`,
`unresolved_results_say_so`, `sensor_delay_is_modelled`,
`collapsed_modes_are_merged`, `orientation_band_near_a_mode`,
`lost_batches_name_the_losses`; extended `suggestion_reduces_ringing`,
`malformed_inputs_are_refused`, `half_power_cross_check_flags_a_bad_peak`,
`finds_both_modes_of_a_two_mass_plant` (comment).

Checks (each once, on the final state after finding 3):

- `cargo nextest run -p kiseki-machine --lib -E 'test(/resonance::/)'`:
  42 passed (5.4 s under load; 3.4 s on a quiet machine).
- `cargo test-quick`: 1921 tests run: 1919 passed, 2 failed, 27 skipped
  (338 s, machine load average 54 to 72 from other agents). The two
  failures are wall-clock stop-relay tests in `kiseki-host`
  (`relay::tests::a_blocked_link_does_not_delay_the_stop_to_another`,
  `triggered_links::pty_stalled_motor_link_does_not_delay_the_healthy_one`);
  this branch does not touch `kiseki-host`; run alone once afterwards to
  diagnose, both passed. (First part of the fix round: 1918 of 1918.)
- `cargo test --workspace --doc`: all ok (2 passed, 0 failed).
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- No Miri, test-gate, firmware or web blocks.
