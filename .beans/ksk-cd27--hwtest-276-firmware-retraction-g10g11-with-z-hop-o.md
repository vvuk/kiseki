---
# ksk-cd27
title: 'hwtest 276: Firmware retraction G10/G11 with z-hop on the Ender 3'
status: todo
type: task
created_at: 2026-12-06T17:50:41Z
updated_at: 2026-12-06T17:50:41Z
parent: ksk-0juz
blocked_by:
    - ksk-3mr2
---

Implementation: ksk-gbh4 (docs/config.md "Firmware retraction").

**Closes:** that G10/G11 retract, hop, lower and unretract on the real printer as on the simulator, and that a print with firmware retraction comes out like one with slicer retraction.

**Equipment:** Ender 3 (SKR Mini E3 V3.0, Eddy USB), filament loaded, kiseki-printer daemon.

**Setup:** add to `extruder` of the config in use (ender3-skr-mini-eddy.kdl has `max-extrude-only-velocity 10`, so the speeds must be at most 10 there): `retraction { length 2; speed 10; unretract-extra-length 0.1; z-hop 0.4; }`. Home, heat the hotend to printing temperature.

**Do:**
1. From the console: `G1 X100 Y100 Z5 F3000`, `M83`, `G1 E5 F300` (prime), note M114. `G10`, M400, M114; `G10` again; `G11`, M400, M114; `G11` again. Watch the extruder gear and the Z screw.
2. `G10`, `G1 Z10`, M114, `G11`: Z ends at 10.
3. Cold: set the hotend to 0, wait below 170 °C, `G10`: refused.
4. Slice a small part (two copies, so there are travels) twice from the same profile: slicer retraction 2 mm, and firmware retraction (OrcaSlicer "Use firmware retraction"). Print both.

**Expected:** (1) the gear turns back 2 mm and Z rises 0.4 mm on the first G10 only; on G11 Z lowers first, then the gear turns forward 2.1 mm; M114 reads the same Z and E before and after each; the repeated G10/G11 do nothing. (2) M114 Z:10 while hopped, nozzle physically at 10.4; after G11 at 10. (3) G10 refused naming cold extrusion, nothing moves. (4) both prints complete; stringing and surface look alike (the firmware one has z-hops on travels); the job ends with no error.

**Results:** not run.
