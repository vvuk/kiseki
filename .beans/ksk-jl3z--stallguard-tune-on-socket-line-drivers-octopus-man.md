---
# ksk-jl3z
title: STALLGUARD_TUNE on socket-line drivers (Octopus, Manta modules)
status: todo
type: feature
created_at: 2026-12-06T20:53:03Z
updated_at: 2026-12-06T20:53:03Z
blocked_by:
    - ksk-exc3
---

Follow-up of ksk-udp4. The tuning helper refuses a DIAG stepper whose TMC2209 is a module on a socket line: socket transactions need a quiet device (docs/tmc2209.md "Socket lines"), so SG_RESULT cannot be read during the move, and a read after the stop only returns the last full step's value at the end of the deceleration (Rev. 1.09 11.3, 11.5, p. 59). Once ksk-exc3 shortens the masked window enough for reads during motion, allow the helper there (the Trident's X/Y). Also lift the helper's rule that every motor of the axis is on the DIAG's device (blocking reads in the trigger wait loop would delay a host stop relay).
