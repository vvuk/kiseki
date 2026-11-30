---
# ksk-flk6
title: Pressure advance and input shaping on the host (simulator)
status: in-progress
type: feature
created_at: 2026-11-30T21:04:48Z
updated_at: 2026-11-30T21:04:48Z
---

Build both per docs/motion-shaping-proposal.md as a host trajectory-transform stage between lookahead and segment generation; no wire or evaluator change. Covers ksk-jwq2 and ksk-l9rq.

- [ ] Config: axis input-shaper, extruder pressure-advance
- [ ] shaping.rs: shapers (ZV, MZV, ZVD), taps, transform stage, exact piecewise-quadratic emission
- [ ] Queue integration: run start/end, stops, planner limits
- [ ] Run-time setters and G-code commands
- [ ] Tests: conservation, residual vibration, advance steady state, junction/retraction, limits, disabled bit-identical, sim print
- [ ] Docs, decisions, hardware-test-queue, example config, follow-up beans
- [ ] Full checks
