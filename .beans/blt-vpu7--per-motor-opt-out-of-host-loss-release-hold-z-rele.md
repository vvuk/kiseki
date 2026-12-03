---
# blt-vpu7
title: Per-motor opt-out of host-loss release (hold Z, release X/Y)
status: scrapped
type: feature
priority: normal
created_at: 2026-11-27T03:51:16Z
updated_at: 2026-12-03T07:08:04Z
parent: blt-ekw6
---

Protocol 9 releases every driver of a device on host-loss timeout. Some printers want an unbraked Z (lead screw, heavy bed) to keep holding while X/Y release. Design a per-motor (or per-axis in the printer config) opt-out: device-side mask set with kiseki/host/timeout or a separate request; config vocabulary on the stepper; interaction with 'off'. Deferred by the user decision of 2026-11-27 (blt-pqc3).


## Reasons for Scrapping
Merged into ksk-p09v (stale-bean review 2026-12-02, user approved).
