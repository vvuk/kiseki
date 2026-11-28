---
# ksk-kv0j
title: Step output across several GPIO ports
status: in-progress
type: task
priority: normal
created_at: 2026-11-27T23:59:13Z
updated_at: 2026-11-28T04:20:35Z
parent: ksk-ppoi
---

fw build.rs refuses boards whose STEP pins span several GPIO ports. The Octopus V1.1's STEP pins are on ports C, E, F, G (PF13, PG0, PF11, PG4, PF9, PC13, PE2, PE6). Measure the multi-port slot loop and add a lower step-rate limit for it (docs/motion.md, Step output), or a per-port tick design.
