---
# ksk-jlm3
title: PS-ON / safety relay output binding for the thermal power cut-off
status: todo
type: task
created_at: 2026-11-27T08:47:04Z
updated_at: 2026-11-27T08:47:04Z
parent: ksk-11g0
---

The device calls Thermal::power_cutoff on OverTemp; no board output is bound yet (PS-ON active level unverified, kept hi-Z). Design: printer config binds an output with its active level, firmware drives it on cut-off; machine exposes it; hardware test.
