---
# ksk-ozdo
title: 'Bring-up refusal test and docs: fault that does not lock out; held fault reported later'
status: todo
type: task
created_at: 2026-12-02T03:53:29Z
updated_at: 2026-12-02T03:53:29Z
---

Delta review of fwbuild4 (scratch REVIEW-fwbuild4-delta.md, findings 1 and 2). (1) kiseki-machine test a_refused_later_device_leaves_earlier_ones_untouched injects a tick overrun, which locks the device out, so its cleared.is_empty() assertion decides nothing, and its comment says HostLost; add a case with a fault that does not lock out. (2) With all devices identified before any is cleared, a serious fault held by device 0 is latched in the daemon only after every device passes identification; it stays on the board meanwhile. Say so in docs/daemon-proposal.md section 13.
