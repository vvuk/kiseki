---
# ksk-dlhg
title: 'hwtest 236: First flash of the EBB36 through Katapult over CAN, drivers off (ksk-z91r) (needs the user)'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-wfyf
---

Hardware test 236 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 236" or "#236" mean this bean).

Implementation: ksk-z91r

- **Energised:** the EBB36's logic (CAN cable with 24 V, as in normal use);
  no driver enabled, no heater on (the board freshly powered, no daemon or
  `kiseki-cli` session since). The user is present; the board resets (the
  extruder driver releases: nothing falls).
- [ ] **Closes:** flash slice 4 on hardware (simulator and in-memory CAN
  only so far, `crates/kiseki-flash/src/tests_can.rs`): Kiseki discovery
  finds `trident-ebb36`, `uid_hash` read, the bootloader request over the
  node link resets the board into Katapult, the query `[0x00]` on `0x3F0`
  is answered on `0x3F1` by the UUID computed from `uid_hash` (low 6
  bytes, wire order), set node id 128, GET_CANBUS_ID gives that UUID,
  CONNECT (MCU string, application start `0x0800_2000`, block size), the
  blocks over `0x200`/`0x201` with the 200 us gap, read-back, COMPLETE,
  and the come-back by discovery with the build hash just built. Also
  shows Katapult's FDCAN on the G0B1 (test 88) and questions 7 to 10 of
  `docs/katapult-interface.md` "Assumptions not yet confirmed".
- **Equipment:** the Trident's EBB36 CAN V1.2 with Katapult built for CAN
  at 1 Mbit/s (application at `0x0800_2000`), the USB-CAN adapter as `can0`
  up at 1 Mbit/s (`ip link set can0 up type can bitrate 1000000`), an image
  of this change already on the EBB36 (an older image is "another schema"
  and is refused: flash it once by test 237's way), `candump can0` in a
  second terminal (reading only), `configs/printers/trident-octopus-ebb36.kdl`.
- **Do:**

  ```sh
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash --print   # the plan; touches nothing
  candump -t A can0 > /tmp/can-flash.log &                                                  # record the bus
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash          # answer y
  kill %1
  ```

- **Expected:** `--print` names `katapult over CAN`, `interface can0`, the
  bus-wide commands (query and set-id, never clear) and exits without any
  frame on the bus (candump idle). The flash prints `tool: \`trident-ebb36\`
  on can0, build hash 0x...`, `about to reset tool (... Katapult UUID
  <12 hex>)`, `entering Katapult`, `Katapult appeared on can0: UUID
  <same>`, `GET_CANBUS_ID confirms the UUID`, the CONNECT line, the
  read-back check line, `written and read back N blocks`, then `flashed
  tool: ... came back as trident-ebb36 on can0`, exit 0. Record: the
  UUID, the CONNECT line, the run's duration, the resend/NACK counts, the
  candump log (frames on `0x3F0`/`0x3F1`/`0x200`/`0x201`; that no `0x3F0`
  frame starts with `0x12`). If no Katapult answers under the computed
  UUID: the message lists the UUIDs seen; record them (test 238 explains
  it) and power-cycle.


## Observation 2026-12-05 (hwtest 268, ksk-yods)
Not run as written (no Kiseki image was running on the EBB36 before). Parts of the CAN Katapult path were seen on toolhead 1 (EBB36 V1.2, UUID 7572a3173ee8) through the --katapult-uuid path: query on 0x3F0 answered, set node id 128, GET_CANBUS_ID confirmed the UUID, CONNECT 'MCU stm32g0b1xx, application at 0x08002000, block 64 bytes, version     v0.0.1-96-gbc1ecea', 1384 blocks written and read back (0 resends, 0 NACKs), COMPLETE, come-back by passive discovery under the new id with the ELF's hash, 11.2 s in total. The uid_hash-derived Katapult UUID of the running image (7572a3173ee8) matches the UUID Katapult reported. No candump (none on the host). The Trident has a second EBB36 toolhead (toolhead 0, UUID 1c5d71fffcd7) that is not yet on Kiseki.
