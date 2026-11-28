---
# blt-1x5e
title: CAN firmware on a spare board
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-28T00:35:07Z
parent: blt-njl3
---

Firmware for one of the spare CAN boards using the CAN framing codec; identify, clock sync and pin toggles over classic CAN at 1 Mbit/s.

- [ ] Pick board, add board definition file
- [ ] Firmware CAN link
- [ ] Cross-device pin toggle sync vs. the SKR board on the logic analyser



Note (user, 2026-11-27): classic CAN at 1 Mbit/s only. The STM32G0 peripheral is named FDCAN but is to be run in classic mode; CAN FD stays a later option (ksk-e9zl).
