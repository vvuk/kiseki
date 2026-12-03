---
# ksk-j5rc
title: "hwtest 116: H723: each socket's ENABLE polarity and idle levels"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 116 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 116" or "#116" mean this bean).

Implementation: ksk-kv0j, ksk-4jsr (named in the queue section "Octopus V1.1 H723 step output (116-121)"; the test itself names no bean)

- [ ] **Closes:** ENABLE polarity per socket (board file: all active low,
  10K pull-ups R1/R3/R6/R5/R9/R10/R14/R13 from the F446 schematic only),
  ENABLE pins on ports A, C, D, E, F, G driven individually.
- **Do:** empty sockets. For MOTOR0..MOTOR7: measure EN at the socket
  (3.3 V = released) after boot, then `kiseki/motor/enable` on, measure,
  off, measure. Also STEP and DIR at each socket.
- **Expected:** EN 3.3 V at boot and after off, 0 V while enabled, only
  the addressed socket changes; STEP at 0 V; DIR at its reset level until
  the first move.
