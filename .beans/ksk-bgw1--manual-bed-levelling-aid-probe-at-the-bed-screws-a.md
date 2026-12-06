---
# ksk-bgw1
title: 'Manual bed levelling aid: probe at the bed screws and report turns'
status: todo
type: feature
created_at: 2026-12-06T17:35:05Z
updated_at: 2026-12-06T17:35:05Z
---

Feature-parity gap found 2026-12-06 (no bean existed). For a bed levelled by screws (the Ender 3): probe at each configured screw position and report, relative to a reference screw, how far and in which direction to turn each one given the thread pitch. A variant without a probe moves the nozzle to each screw in turn for the paper test.

Builds on probing at a point (ksk-1aom for the eddy probe; the switch probe path exists).

- [ ] config: screw positions, thread, probe offset handling
- [ ] command, API result, kiseki-cli and web calibration page
- [ ] simulator test with a tilted simulated bed
- [ ] docs
- [ ] hwtest bean (Ender 3)
