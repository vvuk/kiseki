---
# ksk-z91r
title: 'flash slice 4: Katapult over CAN (CAN ids user-stated 2026-12-01)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T12:00:00Z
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

## Summary of Changes

Built on the simulator and an in-memory CAN bus only; NOT run on hardware
(hardware tests 236 to 238).

- Decision 1 (user, 2026-12-02): `kiseki_proto::identity::fasthash64`,
  `uid_hash` (fasthash64, seed 0xA16231A7; 0 = no chip id) and
  `katapult_can_uuid` (low 6 bytes, low byte first), pinned by the user's
  three vectors; fw-core's `kiseki/describe` uses it (STM32 and RP2040 via
  the shared HAL `unique_id`), the probe-rs identity check too.
  `SEMANTIC_REVISION` 1 folded into `SCHEMA_HASH` (and the schema file),
  so an old-meaning firmware is "another schema". `kiseki-cli identify`
  prints the Katapult CAN UUID.
- Katapult over CAN (`kiseki-flash`): `katapult/can.rs` (admin ids,
  query, set-id, `CanPort`, `NodePort` byte stream with a 200 us frame
  gap, compile-time checks that Kiseki's ids stay clear of Katapult's),
  `client::get_canbus_id`, assumptions 7 to 10 in `assumed.rs`,
  `katapult/cansim.rs` (simulated Katapult CAN node with the admin rules,
  duplicate-id drop, stream faults, attach to a virtual-time bus),
  `canflow.rs` (plan, `--print`, flow: locks, Kiseki bring-up, state reads
  with uid_hash, refusals, query check, confirmation, bootloader request,
  wait for the computed UUID, set-id 128, GET_CANBUS_ID, slice 2's session,
  come-back by passive discovery; `--katapult-uuid` path with the shared
  unchecked-identity rule; never the bus-wide clear), `Env::can_port`
  (SocketCAN in SystemEnv), `DynCan`, generic `LinkSession`,
  `flow::check_known` shared by every method.
- `cargo build-fw`: `--katapult-uuid`, `--can-interface`; the target
  carries the config's CAN interface and bit rate; EBB36 flash-plan line in
  the AGENTS.md check block.
- Review fix H: an unknown state with an unchecked probe identity and no
  terminal is refused once naming `--accept-unknown-state` and `--probe
  VID:PID:SERIAL --yes`.
- Tests: proto vectors and schema-hash change; CAN admin/stream unit tests;
  12 flow tests in `tests_can.rs` (real simulated Kiseki CAN device turning
  into the simulated Katapult node and back); fwbuild plan/flag tests;
  regression test for H.
- Docs: firmware-flash-proposal section 14, katapult-interface (fasthash64,
  corrected byte order, assumptions 7 to 10), decisions, protocol
  (`uid_hash`, `SEMANTIC_REVISION`, Katapult ids in the CAN map), user
  flashing page, dev guide, fw/README, hardware tests 236 to 238 (229
  note), AGENTS.md.
- EBB36 tool image: 107124 -> 107228 bytes (text+data, +104), 87.3 % of
  the 120 KiB application area (budget 90 %).
- Deferred: ksk-wfxv (vcan test of the SocketCAN path; another-schema CAN
  case in the simulator).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 236 (ksk-dlhg, todo)
- hwtest 237 (ksk-lkhx, todo)
- hwtest 238 (ksk-oho7, todo)
