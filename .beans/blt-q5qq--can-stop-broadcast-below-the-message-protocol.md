---
# blt-q5qq
title: CAN stop broadcast below the message protocol
status: todo
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-12-08T19:59:57Z
parent: blt-njl3
---

Triggered stops (docs/triggered-stops.md): fixed high-priority CAN identifier carrying {group, seq, source} for stop and alive, received by every device on the bus incl. a USB-CAN bridge mainboard; sent several times; idempotent with the message-level group/stop. Needs a CAN-framing hook below the protocol and a test on real CAN. Not needed for the user's first printer (separate USB and CAN links).



Bridge (ksk-pg52, design 2026-12-08): the gs_usb bridge reserves two dedicated TX buffers and two standard filters into RX FIFO 1 for this bean and builds none of it; its controller is off the bus while the host has the interface down (decision 3). Until this lands, docs/triggered-stops.md marks the bridge's own stop path as not built: a toolhead stop reaches the bridging mainboard's motors through the host, crossing the mainboard's thread mode twice.
