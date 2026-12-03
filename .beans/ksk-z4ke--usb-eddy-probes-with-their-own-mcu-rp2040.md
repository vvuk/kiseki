---
# ksk-z4ke
title: USB eddy probes with their own MCU (RP2040)
status: completed
type: feature
priority: normal
created_at: 2026-11-28T01:53:36Z
updated_at: 2026-12-03T07:08:03Z
parent: ksk-ppoi
---

Deferred from ksk-g84e. BTT Eddy USB / Duo carry an RP2040 next to the LDC1612: a Kiseki device on that board needs a new chip family (fw/kiseki-fw-rp2040, Embassy rp), a board file, and the probe trigger relayed to the mainboard like a CAN toolhead.


## Summary of Changes
Closed in the stale-bean review 2026-12-02 (user approved): the work is done; remaining items are hardware tests (hwtest beans) or split elsewhere (ksk-e8bj's vcan test -> ksk-wfxv; ksk-dxqj sensor-only -> ksk-2qdz; ksk-qec4 slice 5 -> ksk-64cy; ksk-z4ke done by ksk-aqh1).
