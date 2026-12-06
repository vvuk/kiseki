---
# ksk-muwz
title: 'Z tilt: report a large re-homing correction after eddy corrections as a sign the pivot coordinates are off'
status: todo
type: task
created_at: 2026-12-07T00:31:47Z
updated_at: 2026-12-07T00:31:47Z
parent: ksk-ppoi
---

Follow-up of ksk-61mc (bed-probing slice b, review 2 finding 1). After the corrections the re-homing starts from a predicted shift (ztilt::home_shift); on success its measured correction is the prediction's error. Wrong pivot coordinates do not make the tilt diverge (every mis-declared run converged in 2-3 rounds), so nothing flags them. Measured in the simulator: left and rear pivots 20 mm off in X, homing at X150 Y100: re-homing correction 0.035 mm; pivots 40 mm off outside the triangle (home X10 Y290): 0.056 mm. Idea: when |correction| exceeds about 0.05 mm, add a line to the Z tilt report or progress: 're-homing corrected Z by X mm: the pivot coordinates may be off'. Bound: max-total-correction x sum |delta w_i| (docs/bed-probing-proposal.md). Not built here.

- [ ] threshold and wording
- [ ] report/progress line and a test with mis-declared pivots
- [ ] docs
