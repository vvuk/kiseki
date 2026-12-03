---
# ksk-pkmu
title: "hwtest 066: First print job through `print`"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-xe5h
---

Hardware test 66 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 66" or "#66" mean this bean).

Implementation: ksk-gbpb

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** the job runner (bean ksk-gbpb) on hardware.
- **Needs:** #65, never unattended, hand on the power switch.
- **Do:** `kiseki-cli --config configs/printers/ender3-skr-mini.kdl print
  configs/printers/test-print.gcode` on a terminal; watch the progress line; then
  run it with output piped (`| cat`): plain lines every 10 s.
- **Expected:** the line advances with the motion (executed view, at most
  25 lines behind), layer and Z match the print, the estimate settles after
  the first layer; at the end `job done`, heaters and part fan off, exit
  code 0, motors still enabled (they release at the host-loss timeout).
