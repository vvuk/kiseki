---
# ksk-gp2h
title: "hwtest 046: Reboot-to-bootloader endpoint"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 46 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 46" or "#46" mean this bean).

Implementation: ksk-79bs

- [ ] **Closes:** ksk-79bs.
- **Do:** (a) Katapult image: `$DEVICE --serial $DEV bootloader`; (b) during a
  `stream` from a second terminal; (c) SD-card image: same command.
- **Expected:** (a) prints `device accepted: resetting into Katapult in 100
  ms` and the flashtool hint; within ~0.2 s the Kiseki device disappears and
  Katapult appears; ENABLE lines inactive before the reset. (b) refused
  `MotorsMoving` while the stream runs, the stream continues. (c) refused
  `NotSupported`, device keeps running.
