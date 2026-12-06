---
# ksk-2qzx
title: Z-limit-while-hopped error text misleading at the lower Z limit and with G92 or G-code offsets
status: todo
type: bug
priority: low
created_at: 2026-12-06T18:26:50Z
updated_at: 2026-12-06T18:26:50Z
parent: ksk-ppoi
---

Found in the delta review of ksk-gbh4 (firmware retraction). `crates/kiseki-gcode/src/lib.rs` `name_the_hop` rewrites any Z `OutOfLimits` while hopped into a message naming the G10 z-hop. The refusal is correct; only the text misleads in two cases:

- Lower limit: `G1 Z-1` while hopped with Z min 0 says "Z -1 plus the 0.4 mm z-hop of G10 is machine Z -0.600 ... (the hop stays until G11)". The hop is not the cause, and G11 would make it worse.
- With a G92 Z offset or a G-code offset active, "Z 5.8 plus the 0.4 mm z-hop is machine Z 6.500" does not add up, because the offsets are left out.

Arcs: the end check of G2/G3 (`arc_begin`) reuses `name_the_hop`, so hopped-arc refusals have the same wording problems (both refusals are correct and queue nothing):

- With `G92 Z10` in effect, a hopped `G2 ... Z300` says "Z 300 plus the 0.4 mm z-hop of G10 is machine Z 291.800" (the offset is left out).
- At the lower limit with a negative live offset, a hopped `G3 ... Z0.05` says "... is machine Z -0.050 ... (the hop stays until G11)"; G11 would make it worse.

Fix direction: name the hop only when the target is above the max and would be within it without the hop; name the offsets, or phrase it as "machine Z ... (the 0.4 mm z-hop of G10 included)". Add tests for both cases.
