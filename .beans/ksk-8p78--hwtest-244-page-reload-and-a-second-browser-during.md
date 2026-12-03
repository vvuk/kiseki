---
# ksk-8p78
title: "hwtest 244: Page reload and a second browser during a web calibration (ksk-z7rn) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 244 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 244" or "#244" mean this bean).

Implementation: ksk-z7rn

- **Energised:** as 239.
- [ ] **Closes:** the page takes its step from the daemon's state; nothing
  is sent again after a reconnect.
- **Do:** during an open session of 243 (after a few jogs): reload the
  page; open `#/calibration` on a phone or a second computer; answer the direction question on it and jog once
  from each; then, on one page, stop the daemon's network (or restart the
  browser's connection by suspending the laptop briefly) and bring it
  back; finally `kiseki-cli --daemon disable` with the carriage supported.
- **Expected:** the reloaded page (same tab) shows "Lower to the paper"
  with the same budget and reading and does not ask the direction
  question again; the second computer shows "Did Z go up on the Up jog?"
  with no Down button until it is answered there; a click on the page that has not yet seen the other's jog
  answers "The page was out of date, so nothing moved" and moves nothing;
  after the connection comes back nothing moves until a button is
  pressed; after `disable` both pages return to step 1 with the reason
  (`machine.disable: ...`).
