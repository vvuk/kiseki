---
# ksk-7sz8
title: "hwtest 242: Release paths end a live session (ksk-ffhm) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 242 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 242" or "#242" mean this bean).

Implementation: ksk-ffhm

- **Energised:** as 239; Z may drop when the motors release.
- [ ] **Closes:** decision 6: `disable` (and `gcode M84`), `reload`,
  `reconnect` during a session run and close it; X/Y moves (`gcode G1 X10`,
  `home x`) are refused.
- **Do:** with a session open, try `gcode G1 X10` and `home x` (refused);
  then each of `disable`, `reload`, `reconnect` with a new session before
  each (support the carriage).
- **Expected:** the refusals move nothing; each release path runs and
  `eddy status` names it as why the session ended.
