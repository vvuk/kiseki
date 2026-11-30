---
# ksk-l9rq
title: 'Pressure advance: host trajectory-transform stage'
status: completed
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-30T21:21:52Z
parent: ksk-ppoi
---

Per docs/motion-shaping-proposal.md: E term e + K de/dt (smoothed), exact as order-2/3 pieces where sparse, cubic refit with an error budget where dense. Seams: lookahead::Piece, queue.rs commit_move, MotorGen::add (needs d3).

## Summary of Changes

Built in ksk-flk6 (host transform stage `crates/kiseki-machine/src/shaping.rs`, exact order-2 pieces, simulator only); see that bean and docs/host-architecture.md "Input shaping and pressure advance". The cubic refit of dense stretches stays ksk-g79n.
