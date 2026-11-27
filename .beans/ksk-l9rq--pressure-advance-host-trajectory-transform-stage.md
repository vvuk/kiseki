---
# ksk-l9rq
title: 'Pressure advance: host trajectory-transform stage'
status: todo
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-27T18:19:40Z
parent: ksk-ppoi
---

Per docs/motion-shaping-proposal.md: E term e + K de/dt (smoothed), exact as order-2/3 pieces where sparse, cubic refit with an error budget where dense. Seams: lookahead::Piece, queue.rs commit_move, MotorGen::add (needs d3).
