---
# ksk-znog
title: 'Shaping: prove or tighten the CoreXY step-rate margin; corner floor with shaping'
status: todo
type: task
created_at: 2026-11-30T21:16:44Z
updated_at: 2026-11-30T21:16:44Z
parent: ksk-ppoi
---

ksk-flk6 uses a 5 % step-rate margin for motors mixing two different shapers (not a proven bound; the generator faults above the cap) and leaves the link-limit corner floor (CORNER_SEGMENTS) unscaled by the impulse count because the queued-time guarantee held on the simulator prints. Derive the bound; revisit the floor with hardware numbers.
