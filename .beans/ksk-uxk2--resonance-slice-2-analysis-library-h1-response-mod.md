---
# ksk-uxk2
title: 'Resonance slice 2: analysis library (H1 response, orientation and scale, mode fit, shaper scoring)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-06T20:46:28Z
updated_at: 2026-12-06T21:26:16Z
parent: ksk-2xzs
---

Slice 2 of docs/resonance-measurement-proposal.md (section 3.6). Pure kiseki-machine::resonance: orientation and attachment fit over 5-8 Hz (free gain g0, scale check g1 after the mode fit), Welch H1 and coherence, single-mode fit with half-power cross-check, scoring of zv/mzv/zvd with shaping::residual, suggestion rule (decision 7, DECIDED), garbage-data messages, config text. Unit tests on synthetic plants (single mode, two-mass, low damping, a 25 Hz mode). No dependency on other slices.
