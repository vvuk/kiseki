---
# ksk-0hm2
title: "hwtest 019: No accidental bootloader entry in normal use"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 19 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 19" or "#19" mean this bean).

Implementation: blt-0fv4

- [ ] **Closes:** blt-0fv4.
- **Do:** run `identify` and `stream` ten times in a row; open and close the
  port with `stty -F $DEV 115200` and with `kiseki-cli`; unplug and replug USB;
  run `stty -F $DEV 1200 -hupcl` (port closed without dropping DTR).
- **Expected:** the board never leaves Kiseki (no 1d50:6177 in `lsusb`, the
  same `/dev/serial/by-id` entry throughout).
