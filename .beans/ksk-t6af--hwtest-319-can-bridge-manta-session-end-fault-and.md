---
# ksk-t6af
title: 'hwtest 319: CAN bridge: Manta session end, fault and reset with the toolhead live'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:56Z
updated_at: 2026-12-08T20:55:46Z
parent: ksk-r7oy
---

Close the Manta's CDC session and fault the Manta: forwarding continues and the host still reaches the toolhead. Reset the Manta: can0 vanishes, the toolhead's host-loss timer safes it, can0 returns on re-enumeration, and with the documented networkd setup (proposal 'can0 across re-enumeration') ip -details link show can0 shows it UP at the configured bit rate with txqueuelen 128 with nobody touching the host; the same after a hub reset (USB port reset of the Manta). The daemon reports the toolhead's link lost; a machine restart brings it back. Measure the 5 s bridge wait (BRIDGE_WAIT, PROPOSED, ksk-pa3a): over three Manta resets, the time from the -if01 tty appearing to can0 UP through networkd (udevadm monitor or journal timestamps); a machine restart issued at once after the tty appears succeeds within the 5 s (no "did not appear" error), and the figures say whether 5 s has margin. Downed but present: ip link set can0 down mid-session (and a systemd-networkd restart): the daemon reports the toolhead's link lost (record the errno the raw socket gives, ENETDOWN or ENODEV, UNVERIFIED in the proposal); after ip link set can0 up (or networkd bringing it back) a machine restart recovers. With the Manta in a boot-check lockout the bring-up error names the Manta's lockout, not a missing can0.

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.
