---
# ksk-a23a
title: Choose the mesh / z-tilt probe independently of the Z homing endstop (a printer with a switch probe and an eddy probe)
status: todo
type: task
priority: normal
created_at: 2026-12-01T23:14:14Z
updated_at: 2026-12-07T03:22:24Z
---

Format 1 has one Z endstop, so Z homing, bed mesh and z-tilt all use the probe that is the Z endstop: a switch probe (endstop "<dev>:<input>" + probe-offset) or an eddy probe (endstop eddy-probe="<name>"). A printer with both cannot, for example, home Z on the switch probe and mesh with the eddy probe, or the reverse (z-tilt with an eddy-probe Z endstop is also refused today). Design a selection (for example a probing { probe "<name>" } choice) and the rules that go with it; no behaviour built by ksk-hycy. See docs/decisions.md 'Two probe kinds on one printer'.


## Bed probing (2026-12-06)

ksk-k2ic (docs/bed-probing-proposal.md, 'Probe selection') leaves this out: Inner::bed_probe is the one place that picks the measuring probe, so the plumbing is small; the real work is the height reference of a probe that is not the Z endstop.


## Note (user, 2026-12-06, from ksk-yrhe)

Once several probes are supported, the user wants the levelling probe named explicitly in `probing`: `probing { probe "<name>" }`. Which height setting applies then follows from the named probe's kind: `scan-height` for an eddy probe, `lift` for a switch probe (today it follows from the Z endstop's probe). Not built.
