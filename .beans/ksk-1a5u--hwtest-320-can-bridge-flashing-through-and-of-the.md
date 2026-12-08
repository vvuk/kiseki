---
# ksk-1a5u
title: 'hwtest 320: CAN bridge: flashing through and of the bridge'
status: todo
type: task
created_at: 2026-12-08T19:33:56Z
updated_at: 2026-12-08T19:33:56Z
parent: ksk-r7oy
---

EBB36 flashed by Katapult over CAN through the bridge's can0; the Manta flashed by Katapult over USB with the bridge image (kiseki-flash finds -if01 before and after).

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.
