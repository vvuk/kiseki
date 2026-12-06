---
# ksk-uxk2
title: 'Resonance slice 2: analysis library (H1 response, orientation and scale, mode fit, shaper scoring)'
status: completed
type: task
priority: normal
created_at: 2026-12-06T20:46:28Z
updated_at: 2026-12-06T21:44:47Z
parent: ksk-2xzs
---

Slice 2 of docs/resonance-measurement-proposal.md (section 3.6). Pure kiseki-machine::resonance: orientation and attachment fit over 5-8 Hz (free gain g0, scale check g1 after the mode fit), Welch H1 and coherence, single-mode fit with half-power cross-check, scoring of zv/mzv/zvd with shaping::residual, suggestion rule (decision 7, DECIDED), garbage-data messages, config text. Unit tests on synthetic plants (single mode, two-mass, low damping, a 25 Hz mode). No dependency on other slices.

## Summary of Changes

Built `kiseki-machine::resonance` (`crates/kiseki-machine/src/resonance/`: `mod.rs` pipeline and result, `fft.rs` own radix-2, `spectrum.rs` timing and Welch, `fit.rs` single-mode model, fit, half-power, `score.rs` V and decision 7, `tests.rs` synthetic plants). `analyse(axis, &Recording, &Options) -> Result<AxisResult, Refusal>`: Welch H1 and coherence, orientation and attachment over [f_min, f_min + 3 Hz], modes fitted jointly with the additive modal model on the complex H1 (fix round 1; first built as a divide-out refit) plus the half-power cross-check of each isolated mode, scale check g1, zv/mzv/zvd scored with `shaping::residual` as the predicted ringing after a corner on the fitted modes and its worst case within ±5 % (decision 10; fix round 1, first built as a band average over the modes' fit windows), suggestion (decision 7), typed refusals, config text (round-trips through the config loader). Deviations from 3.6 with their evidence: proposal section 12. 25 unit tests on synthetic plants (single mode X and Y, two-mass with eigenvalue truth, ζ 0.03, 25 Hz, rotated sensor with gravity, scale errors, lost samples, every refusal, ringing reduction of the suggested shaper in the time domain). Handoff: docs/handoff/ksk-uxk2.md. Deferred: ksk-mmgc (gap handling with a chirp). No hwtest: no hardware-dependent claim.

## Fix round 1 (review ksk-uxk2-review.md)

Findings 1 to 12 fixed (joint modal fit, unresolved flag and config text, decision 10 score, phase-free orientation, lost-band refusal, collapse guard, private `Options`, crate-internal scoring, modal-sum and ringing tests, docs); 42 tests; new bean ksk-hcw1 (printable area, asked for by the user). Detail: docs/handoff/ksk-uxk2.md "Fix round 1".

- [x] Finding 3: the score's definition, on the user's decision 10 (2026-12-06): predicted remaining vibration after a corner from the fitted modes, and its worst case with the modes moved together within ±5 % (tolerance PROPOSED); a shaper passes when both are at most 10 %; the ±30 % band average removed. 42 tests.
