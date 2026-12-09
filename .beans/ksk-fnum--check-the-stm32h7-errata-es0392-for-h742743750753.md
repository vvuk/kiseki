---
# ksk-fnum
title: Check the STM32H7 errata (ES0392 for H742/743/750/753, the H723's sheet) for FDCAN and USB OTG errata the bridge depends on
status: todo
type: task
created_at: 2026-12-09T05:49:56Z
updated_at: 2026-12-09T05:49:56Z
---

The H750 CAN bridge review (ksk-px0s) found that ST's errata sheets are not in ~/proj/kiseki-docs/, so neither the H750 (ES0392, revs Y and V) nor the H723 (its errata sheet) bridge was checked against errata. Fetch both into ~/proj/kiseki-docs/, read the FDCAN, CCU, message RAM and OTG_FS/OTG_HS entries, add any the driver depends on to docs/can-bridge-proposal.md's as-built tables (and a workaround if needed).
