---
# ksk-pg52
title: USB-to-CAN bridge mode for mainboards (Octopus as the Pi's CAN interface)
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T00:57:30Z
updated_at: 2026-12-09T00:54:41Z
parent: ksk-ppoi
---

User 2026-11-27: the Voron Trident's Pi 5 reaches the EBB36 either through a separate USB-CAN adapter (user believes they have one: works today via SocketCAN) or through the Octopus acting as a USB-to-CAN bridge; 'we may need to do it'. To be confirmed by the user which is wired.

Design decision already recorded (decisions.md, 2026-11-25): bridge boards forward CAN frames; the host frames and talks to each device itself. Not built.

(Superseded by the decisions and the design below: no new host link type, no `link "can" via=`; kept for history.) Needs: firmware on the mainboard forwarding CAN frames both ways over its USB link next to its own device traffic (multiplexing on one USB link, flow control, frame timestamps or at least ordering, error/bus-off reporting to the host); host link type that presents the bridged bus as a CAN link (discovery, node ids, clock sync through the extra hop: link-delay asymmetry matters, see blt-yumy); config vocabulary (link "can" via="main"); the CAN stop broadcast (blt-q5qq) becomes relevant because the mainboard is then on the bus. Depends on CAN firmware (blt-1x5e) and H7 firmware support (ksk-rm47) for the Octopus. Hardware tests to add when built.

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

## Design pass (2026-12-08)

Proposal: docs/can-bridge-proposal.md (decided 2026-12-08); interface facts: docs/gs-usb-interface.md. Slices: ksk-hy0x (gs_usb core), ksk-dkgu (H723 bridge firmware, blocked by ksk-hy0x), ksk-pa3a (host and config). Hardware tests: ksk-0x03 (hwtest 322, first), ksk-h7mn, ksk-zwcc, ksk-2opu, ksk-t6af, ksk-1a5u, ksk-vuze (hwtest 316-321).

## Design decisions (user, 2026-12-08)

1. gs_usb at interface 0, CDC tty -if01 on bridge images. 2. Bridge images present VID:PID 1d50:606f (kernel gs_usb table, no udev rule); non-bridge images keep 1209:0001 (own id: blt-pq1s); the host identifies devices by their strings. 3. The OS sets the bit rate: BITTIMING applied at MODE start, bus off until then, no build-time rate. 4. Forwarding continues through the Manta's session end and faults. 5. Own register-level FDCAN driver. 6. bridge "can" interface= on the USB device, sysfs check by manufacturer and serial. 7. Echo on transmission. 8. Hardware timestamps from the first firmware slice. 9. ksk-no9u is not a prerequisite.


## Design review and fix round (2026-12-08)

Review: ~/proj/kiseki-docs/reviews/ksk-pg52-design-review.md (0 blocker, 3 major, 10 minor, 7 note). Fixed in the proposal: frame size to the host follows the MODE start's HW_TIMESTAMP flag (24 B only then, else 20 B; kernels 5.15 to 6.0 never set it); `can0` across re-enumeration (systemd-networkd `.link` TransmitQueueLength=128 + `.network` [CAN] BitRate=, the daemon reports link lost and the existing machine restart brings it back, a failed bridging device named as the cause); the echo rule (every host frame accepted while started echoed exactly once; refused frames echoed at once; bus-off recovery clears INIT only; MODE reset = INIT then CCE, RM0468 Rev 3 p. 2508, which empties pending TX, FIFO indices and TX event FIFO; IN endpoint flushed; TXBCR dropped); BT_CONST limits tseg1 2..64, tseg2 1..16, sjw 1..16 (bit time 4..81 tq, p. 2571); CCU bypassed explicitly; flash against the 384 KiB window; triggered-stops.md marks the bridge's own stop path as not built. Follow-up: ksk-e7ln (host reads CAN error frames).

Blockers: ksk-dg21 and ksk-dobv removed (decision 9: the bridge brings up FDCAN1 itself; the H723 slices do not need the H750). The H750 (Sovol Zero) bridge is its own bean, ksk-px0s, blocked by ksk-dobv and ksk-dkgu.

hwtest numbers 316 to 321 collide with the in-flight `h750` branch's hwtests. Not renumbered now: whichever branch lands second is renumbered by the integrator, and the proposal's "Testing" table, this bean and the hwtest titles follow.

## State at the landing of slice 2 (2026-12-08)

All three slices are built (ksk-hy0x, ksk-dkgu, ksk-pa3a); none has run on hardware (hwtests 316 to 322). The bean stays in-progress: besides the hwtests it has two open children that are not hwtests, ksk-px0s (the H750 bridge) and ksk-e7ln (host reads CAN error frames), and completing it would mark both done implicitly.
