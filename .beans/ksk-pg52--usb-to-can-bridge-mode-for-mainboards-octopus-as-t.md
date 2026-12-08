---
# ksk-pg52
title: USB-to-CAN bridge mode for mainboards (Octopus as the Pi's CAN interface)
status: todo
type: feature
priority: normal
created_at: 2026-11-28T00:57:30Z
updated_at: 2026-12-08T19:20:53Z
parent: ksk-ppoi
blocked_by:
    - ksk-dg21
    - ksk-dobv
---

User 2026-11-27: the Voron Trident's Pi 5 reaches the EBB36 either through a separate USB-CAN adapter (user believes they have one: works today via SocketCAN) or through the Octopus acting as a USB-to-CAN bridge; 'we may need to do it'. To be confirmed by the user which is wired.

Design decision already recorded (decisions.md, 2026-11-25): bridge boards forward CAN frames; the host frames and talks to each device itself. Not built.

Needs: firmware on the mainboard forwarding CAN frames both ways over its USB link next to its own device traffic (multiplexing on one USB link, flow control, frame timestamps or at least ordering, error/bus-off reporting to the host); host link type that presents the bridged bus as a CAN link (discovery, node ids, clock sync through the extra hop: link-delay asymmetry matters, see blt-yumy); config vocabulary (link "can" via="main"); the CAN stop broadcast (blt-q5qq) becomes relevant because the mainboard is then on the bus. Depends on CAN firmware (blt-1x5e) and H7 firmware support (ksk-rm47) for the Octopus. Hardware tests to add when built.
