---
# ksk-w77m
title: Model-based controller roadmap
status: todo
type: task
created_at: 2026-11-27T08:47:04Z
updated_at: 2026-11-27T08:47:04Z
parent: ksk-11g0
---

Built: FOPDT model, fit from a calibration run, Smith predictor + IMC-PI with feed-forward and fan term, model-divergence monitor. Next: adaptive ambient/gain estimation during prints, multi-fan loss terms, heat-up trajectory planning (time-optimal to setpoint without overshoot), bed with multiple zones, supply-voltage compensation (duty vs power), automatic calibration storage in overlays, per-heater tuning of response.
