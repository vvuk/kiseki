---
# ksk-jwq2
title: 'Input shaping: host trajectory-transform stage'
status: completed
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-30T21:21:52Z
parent: ksk-ppoi
---

Per docs/motion-shaping-proposal.md: ZV/ZVD-class shapers per axis as a sum of shifted pieces before segment generation; refit dense stretches; window must hold the shaper delay behind the commit point.

## Summary of Changes

Built in ksk-flk6 (host transform stage `crates/kiseki-machine/src/shaping.rs`, exact order-2 pieces, simulator only); see that bean and docs/host-architecture.md "Input shaping and pressure advance". The cubic refit of dense stretches stays ksk-g79n.
