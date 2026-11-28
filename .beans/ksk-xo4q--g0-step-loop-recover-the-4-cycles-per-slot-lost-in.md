---
# ksk-xo4q
title: 'G0 step loop: recover the 4 cycles per slot lost in step::emit'
status: todo
type: task
created_at: 2026-11-28T04:33:12Z
updated_at: 2026-11-28T04:33:12Z
---

Since ksk-kv0j the single-port slot loop (now generic, step::emit) reloads the BSRR address from the literal pool on each edge: about 82 cycles per slot instead of 78 on the G0B1 (docs/motion.md, Step output). Optimisation only; consider after hardware test #73 measures the tick cost.
