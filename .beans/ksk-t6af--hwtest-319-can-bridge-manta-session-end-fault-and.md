---
# ksk-t6af
title: 'hwtest 319: CAN bridge: Manta session end, fault and reset with the toolhead live'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:56Z
updated_at: 2026-12-08T22:43:57Z
parent: ksk-r7oy
---

Close the Manta's CDC session and fault the Manta: forwarding continues and the host still reaches the toolhead. Reset the Manta: can0 vanishes, the toolhead's host-loss timer safes it, can0 returns on re-enumeration, and with the documented networkd setup (proposal 'can0 across re-enumeration') ip -details link show can0 shows it UP at the configured bit rate with txqueuelen 128 with nobody touching the host; the same after a hub reset (USB port reset of the Manta). The daemon reports the toolhead's link lost; a machine restart brings it back. Measure the 5 s bridge wait (BRIDGE_WAIT, PROPOSED, ksk-pa3a): over three Manta resets, the time from the -if01 tty appearing to can0 UP through networkd (udevadm monitor or journal timestamps); a machine restart issued at once after the tty appears succeeds within the 5 s (no "did not appear" error), and the figures say whether 5 s has margin. Downed but present: ip link set can0 down mid-session (and a systemd-networkd restart): the daemon reports the toolhead's link lost (record the errno the raw socket gives, ENETDOWN or ENODEV, UNVERIFIED in the proposal); after ip link set can0 up (or networkd bringing it back) a machine restart recovers. With the Manta in a boot-check lockout the bring-up error names the Manta's lockout, not a missing can0.

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.


As built (ksk-dkgu): only a failed crystal check locks the bridge out (MODE start refused, `ip link set can0 up` fails); a `boot-crystal-test` or `boot-after-test` image (Cargo features) with `KISEKI_CAN_BRIDGE=can` shows it; other boot-check lockouts leave forwarding on (decision 4). A USB bus reset or deconfiguration is handled as a MODE reset by the firmware itself.

Fix round (ksk-dkgu review finding 2): pull and suspend. (a) Pull the Manta's USB cable mid-session with the EBB36 sending (and the host queueing frames to it) and keep the Manta powered from its 24 V: the log shows `CAN bridge: stopped (USB suspend)` within a few ms, and a second CAN adapter (candleLight) on the bus sees the Manta stop ACKing and stop transmitting (no host frames after the pull; the EBB36's frames get no ACK from the Manta). Re-plug: enumeration, a new can0, `stopped (USB reset)` if it was still started, then `started` only after networkd brings can0 up. (b) Suspend the host (systemctl suspend) with can0 up: before the bus suspends the log shows `stopped (MODE reset)` (gs_usb unbound) or else `stopped (USB suspend)`; after resume can0 comes back up by itself through networkd and the toolhead is reachable after a machine restart. Record which of the two lines appears (UNVERIFIED in the proposal: the kernel unbinds gs_usb at system suspend; resume restarts nothing in the firmware).
