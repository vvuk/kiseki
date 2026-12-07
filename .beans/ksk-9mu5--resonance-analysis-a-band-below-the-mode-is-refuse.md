---
# ksk-9mu5
title: 'Resonance analysis: a band below the mode is refused as a range error'
status: todo
type: bug
created_at: 2026-12-07T17:17:07Z
updated_at: 2026-12-07T17:17:07Z
parent: ksk-2xzs
---

Slice 2's analysis (resonance/, section 12 item 6) refuses with 'measured scale is N times ... check the accelerometer's range setting' when no mode is found and g0 is outside 0.8 to 1.25. g0 over the orientation band is the plant's real transmissibility there, so a narrowed band that lies below a mode whose bottom is above about 0.4 of the mode frequency trips it: X 48 Hz zeta 0.08, band 20 to 40 Hz gives g0 1.26 and that refusal, where 'no resonance found between 20 and 40 Hz' is the truth. Bands containing the mode are fine (g1 0.994 to 1.012 for 10 to 35 Hz starts, g0 up to 2.36). Seen in slice 4 (ksk-qtza, handoff docs/handoff/ksk-2xzs-slice4.md part 2). Possible fix: in the no-mode branch, compare g0 with the gain a mode just above f_max could give at the orientation band before calling it a range error, or name both causes in the message. Needs the analysis owner's review; not changed in slice 4.
