---
# ksk-z91r
title: 'flash slice 4: Katapult over CAN (CAN ids user-stated 2026-12-01)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T19:11:10Z
parent: ksk-qec4
---

docs/firmware-flash-proposal.md section 8. Design accepted by the user 2026-12-01.

## CAN interface facts (user-provided 2026-12-01; full text in docs/katapult-interface.md "CAN identifiers and node id assignment")

The former blocker (OPEN O1, Katapult's CAN identifiers) is closed by the user's description; not verified on hardware.

- Admin: host to all nodes on `0x3F0`, replies on `0x3F1` (standard 11-bit ids). Commands: `0x00` query unassigned; `0x11` set node id `[0x11, uuid0..5, nodeid]` (8 bytes); `0x12` clear node ids. Query reply `[0x20, uuid0..5, 0x11]`; keep only replies whose last byte is `0x11` (a Katapult node).
- UUID: 6 bytes, first 6 of fasthash64 (seed `0xA16231A7`) of the chip's unique serial number.
- Per node: host to node `0x100 + 2n`, node to host `0x100 + 2n + 1`; node ids from 128 (`0x200`/`0x201`); the framed protocol runs over these as a byte stream cut into pieces of up to 8 bytes.
- A node that sees foreign traffic on its reply id drops its id; before assignment it listens only on `0x3F0`.
- Sequence: Kiseki's own bootloader request; `[0x12]`; optional `[0x00]` and collect; `[0x11, uuid, 128]`; framed protocol; `CMD_GET_CANBUS_ID` (`0x16`) to confirm the UUID.

To decide in this slice: match the node by "the one node that newly appeared" vs. computing the UUID from the chip UID (needs fasthash64 from a public description, not Katapult's source); that `[0x12]` clears every Katapult node's id on the bus (say so in the plan); keep Kiseki's own CAN ids clear of `0x3F0`/`0x3F1` and `0x100..` (check `docs/protocol.md` "CAN framing"); a bus shared with another firmware's nodes must not be disturbed. Simulated Katapult-on-CAN for tests must follow these rules, including the duplicate-id drop.
