---
# blt-q5qq
title: CAN stop broadcast below the message protocol
status: todo
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-26T19:17:10Z
parent: blt-njl3
---

Triggered stops (docs/triggered-stops.md): fixed high-priority CAN identifier carrying {group, seq, source} for stop and alive, received by every device on the bus incl. a USB-CAN bridge mainboard; sent several times; idempotent with the message-level group/stop. Needs a CAN-framing hook below the protocol and a test on real CAN. Not needed for the user's first printer (separate USB and CAN links).
