---
# ksk-9ubx
title: Change shaper / pressure advance without stopping
status: todo
type: task
created_at: 2026-11-30T21:16:44Z
updated_at: 2026-11-30T21:16:44Z
parent: ksk-ppoi
---

ksk-flk6: SET_INPUT_SHAPER, SET_PRESSURE_ADVANCE and M900 wait for queued motion to end, so a slicer that changes advance per feature stops the toolhead each time. A change inside a run needs a blend of two impulse sets (position-continuous) at a move boundary.
