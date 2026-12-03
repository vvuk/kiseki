---
# ksk-oho7
title: "hwtest 238: `uid_hash` and the Katapult CAN UUID agree on real chips (ksk-z91r)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 238 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 238" or "#238" mean this bean).

Implementation: ksk-z91r

- **Energised:** logic only (EBB36 as 236; the SKR on USB as 229).
- [ ] **Closes:** user decision 2026-12-02 on real chips: the firmware's
  `kiseki/describe` `uid_hash` is fasthash64 (seed `0xA16231A7`) of the 12
  UID bytes in memory order, and its low 6 bytes, low byte first, are the
  UUID Katapult answers the query with (simulator and the user's test
  vectors only so far); on the SKR, the hash of the UID read through the
  probe equals the board's `uid_hash` (the probe-rs identity check, test
  229, uses the same function).
- **Do:** with the EBB36 running this change's image: `kiseki-device --can
  can0 --id trident-ebb36 identify` (note `uid_hash` and the printed
  `Katapult CAN UUID`); reach Katapult
  (double reset) and run step 1 of test 237 (the listed UUID); power-cycle.
  On the SKR: run test 229 (its identity line).
- **Expected:** the listed UUID equals the printed `Katapult CAN UUID`,
  the low 6 bytes of `uid_hash`, low byte
  first (`uid_hash` `0x....FCDDEEFF0011` gives `1100ffeeddfc`; write both
  down). If they differ, the UID byte order or the hash
  differs from the user's description: report both values, and use
  `--katapult-uuid` until it is resolved.
