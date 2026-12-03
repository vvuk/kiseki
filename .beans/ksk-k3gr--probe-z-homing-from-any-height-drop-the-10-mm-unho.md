---
# ksk-k3gr
title: 'Probe Z homing from any height: drop the 10 mm unhomed approach bound'
status: in-progress
type: feature
priority: high
created_at: 2026-12-03T04:43:46Z
updated_at: 2026-12-03T04:48:33Z
---

User decision 2026-12-02 (hardware session ksk-5ocr): 'the 10mm limit is not good, we need to remove that. The toolhead will routinely be higher than that -- at the end of a print it'll be at whatever height the print ended at. We need to be able to reliably home from 200+mm.'

Today (ksk-qp36, docs/eddy-probe.md 'Approach bounds', PROPOSED): with Z unhomed the probe approach stops after home-max-approach (default 10 mm) and faults 'did not see the bed within the unhomed approach bound'. The bench config now sets home-max-approach 250 as a stopgap.

- [ ] Default bound with Z unhomed = the Z axis travel (position-max minus position-min, plus a margin), not 10 mm; decide whether home-max-approach stays as an optional tighter setting or goes
- [ ] The far part of the approach: 1 mm stop-and-go steps over 200 mm is slow and noisy (the user also asked why Z homing moves in steps). Design a continuous approach while the probe reads above its range, with the trigger armed, and the checked steps only once the reading is in range; say what protection remains against a probe that never sees the bed (none by distance; the in-range progress and plausibility checks stay) and record that as the accepted trade-off
- [ ] After a fault or a refusal mid-approach, homing again must just work from where Z stopped (no 'raise Z first' rule)
- [ ] docs/eddy-probe.md 'Approach bounds', decisions rows (the 10 mm bound was PROPOSED; this is DECIDED by the user), hardware tests 194, 216 rewritten
- [ ] Hardware test: home from 200 mm on the Ender 3

Not while the ksk-94fx fix round is open (same file, crates/kiseki-machine/src/eddy_probe.rs).
