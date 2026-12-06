---
# ksk-mxnz
title: 'Device id with a chip suffix: one image for identical boards (toolchangers)'
status: todo
type: feature
created_at: 2026-12-06T03:05:14Z
updated_at: 2026-12-06T03:05:14Z
---

User request and decisions 2026-12-05. Identical boards (e.g. the Trident's two EBB36 toolheads, an 8-tool toolchanger) must not need one firmware image each.

Decided by the user:
- A firmware option appends '-xxxx' to the configured device id, where xxxx is the first 4 hex digits of the board's Katapult CAN UUID as Katapult prints it (wire order), i.e. the low 16 bits of uid_hash (fasthash64 of the chip UID, already computed in firmware; docs/protocol.md 'uid_hash'). Toolhead 0 (Katapult 1c5d71fffcd7) becomes trident-ebb36-1c5d. Known before flashing from the Katapult query.
- The printer config writes the full id and marks the link as chip-suffixed (spelling decided in the design, e.g. link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"); every device with the same prefix and options resolves to the same image and build hash.

- [ ] firmware: id = prefix + '-' + 4 hex of uid_hash low 16 bits (USB serial and CAN id alike); prefix length limit so the result fits DEVICE_ID_MAX (20)
- [ ] board/config: the suffix flag, validation (full id must be prefix-xxxx, hex), build options take the prefix only
- [ ] build-fw/flash: expected come-back id computed from the board's uid_hash / --katapult-uuid; --print shows it
- [ ] duplicate suffixes on one bus are caught (twin detection) with a clear message
- [ ] trident config: declare only toolhead 0 for now (user, 2026-12-05): Katapult 1c5d71fffcd7 -> id trident-ebb36-1c5d with the chip suffix; toolhead 1 (7572a3173ee8 -> trident-ebb36-7572) is flashed with the same image but not declared
- [ ] docs (config.md, board-definition.md, user guide flashing/config), sim coverage
- [ ] hwtest bean
