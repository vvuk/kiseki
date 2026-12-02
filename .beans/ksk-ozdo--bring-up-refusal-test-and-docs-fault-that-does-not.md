---
# ksk-ozdo
title: 'Bring-up refusal test and docs: fault that does not lock out; held fault reported later'
status: completed
type: task
priority: normal
created_at: 2026-12-02T03:53:29Z
updated_at: 2026-12-02T04:06:21Z
---

Delta review of fwbuild4 (scratch REVIEW-fwbuild4-delta.md, findings 1 and 2). (1) kiseki-machine test a_refused_later_device_leaves_earlier_ones_untouched injects a tick overrun, which locks the device out, so its cleared.is_empty() assertion decides nothing, and its comment says HostLost; add a case with a fault that does not lock out. (2) With all devices identified before any is cleared, a serious fault held by device 0 is latched in the daemon only after every device passes identification; it stays on the board meanwhile. Say so in docs/daemon-proposal.md section 13.

## Summary of Changes

- `kiseki-machine/tests/bringup.rs`: new
  `a_refused_later_device_leaves_an_ordinary_fault_uncleared` (device 0
  boots with a `QueueUnderrun` latched, no lock-out; control case reports
  it through `on_fault`, refused case clears nothing, so
  `cleared.is_empty()` decides); the old test's comment now says it injects
  a lock-out and that the error tells the orders apart.
- `docs/daemon-proposal.md` section 13: a fault held by one board is
  cleared, reported and latched only after all boards pass identification.
