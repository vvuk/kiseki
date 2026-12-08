---
# ksk-pg52
title: USB-to-CAN bridge mode for mainboards (Octopus as the Pi's CAN interface)
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T00:57:30Z
updated_at: 2026-12-08T19:23:22Z
parent: ksk-ppoi
blocked_by:
    - ksk-dg21
    - ksk-dobv
---

User 2026-11-27: the Voron Trident's Pi 5 reaches the EBB36 either through a separate USB-CAN adapter (user believes they have one: works today via SocketCAN) or through the Octopus acting as a USB-to-CAN bridge; 'we may need to do it'. To be confirmed by the user which is wired.

Design decision already recorded (decisions.md, 2026-11-25): bridge boards forward CAN frames; the host frames and talks to each device itself. Not built.

Needs: firmware on the mainboard forwarding CAN frames both ways over its USB link next to its own device traffic (multiplexing on one USB link, flow control, frame timestamps or at least ordering, error/bus-off reporting to the host); host link type that presents the bridged bus as a CAN link (discovery, node ids, clock sync through the extra hop: link-delay asymmetry matters, see blt-yumy); config vocabulary (link "can" via="main"); the CAN stop broadcast (blt-q5qq) becomes relevant because the mainboard is then on the bus. Depends on CAN firmware (blt-1x5e) and H7 firmware support (ksk-rm47) for the Octopus. Hardware tests to add when built.

## Decision (user, 2026-12-08)

Transport: a gs_usb interface on the same composite USB device, next to the
CDC-ACM interface that keeps carrying the mainboard's own Kiseki stream. The
host reaches the bridged bus through SocketCAN (existing `link "can"
interface=`), unchanged.

Rejected:
- forwarding inside the Kiseki protocol: more uncertainty (multiplexing next
  to motion traffic, port ownership, flashing through the daemon); may be done
  separately later.
- gs_usb only, the mainboard as a node on its own bus: the mainboard's traffic
  would pay CAN framing (8 bytes and an echo per USB transfer) and share the
  kernel's queue with the toolhead's, when a much faster link is available.

Next: design pass (verify the kernel gs_usb id table and interface matching,
embassy-usb composite layout, H7 FDCAN TX buffer split between local
broadcasts and forwarded frames).
