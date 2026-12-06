---
# ksk-mxnz
title: 'Device id with a chip suffix: one image for identical boards (toolchangers)'
status: completed
type: feature
priority: normal
created_at: 2026-12-06T03:05:14Z
updated_at: 2026-12-06T06:07:47Z
---

User request and decisions 2026-12-05. Identical boards (e.g. the Trident's two EBB36 toolheads, an 8-tool toolchanger) must not need one firmware image each.

Decided by the user:
- A firmware option appends '-xxxx' to the configured device id, where xxxx is the first 4 hex digits of the board's Katapult CAN UUID as Katapult prints it (wire order), i.e. the low 16 bits of uid_hash (fasthash64 of the chip UID, already computed in firmware; docs/protocol.md 'uid_hash'). Toolhead 0 (Katapult 1c5d71fffcd7) becomes trident-ebb36-1c5d. Known before flashing from the Katapult query.
- The printer config writes the full id and marks the link as chip-suffixed (spelling decided in the design, e.g. link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"); every device with the same prefix and options resolves to the same image and build hash.

- [x] firmware: id = prefix + '-' + 4 hex of uid_hash low 16 bits (USB serial and CAN id alike); prefix length limit so the result fits DEVICE_ID_MAX (20)
- [x] board/config: the suffix flag, validation (full id must be prefix-xxxx, hex), build options take the prefix only
- [x] build-fw/flash: expected come-back id computed from the board's uid_hash / --katapult-uuid; --print shows it
- [x] duplicate suffixes on one bus are caught (twin detection) with a clear message
- [x] trident config: declare only toolhead 0 for now (user, 2026-12-05): Katapult 1c5d71fffcd7 -> id trident-ebb36-1c5d with the chip suffix; toolhead 1 (7572a3173ee8 -> trident-ebb36-7572) is flashed with the same image but not declared
- [x] docs (config.md, board-definition.md, user guide flashing/config), sim coverage
- [x] hwtest bean (hwtest 274, ksk-afs2)


## Change summary (implementation, branch chip-suffix)

- Syntax: `link ... id="<prefix>-xxxx" id-suffix="chip"` (printer config and board mode `--config-node`). Build options `device-id "<prefix>"` + `device-id-suffix "chip"` (`KISEKI_DEVICE_ID_SUFFIX`), neither in the build hash: one options file, image and hash for every device of one prefix.
- Suffix: `kiseki_proto::identity::chip_suffix` = hex of Katapult UUID bytes 0 and 1 (`uid_hash` low byte first): `1c5d71fffcd7` -> `1c5d` (test). `chip_suffixed_id` used by fw-stm32, fw-rp and the simulator. No UID (`uid_hash` 0): `<prefix>-none` (never matches a config, visible in the device list).
- Validation: config (full id must split into a valid prefix of <= 15 chars + 4 lowercase hex), build scripts (`device_id_spec`: suffix needs the id, prefix <= 15).
- Flash: `Target::chip_suffix`; wrong board refused before anything is touched (state read's `uid_hash`, or `--katapult-uuid` at the plan); `--print` adds a `device id` line. `kiseki-device identify` prints the chip suffix after the Katapult UUID.
- Twin detection: duplicate-id messages (bring-up and discovery warnings) explain a chip-suffix collision.
- Sim: `SimConfig::chip_suffix`, `sim_uid_for_chip_suffix`; the simulated printer runs chip-suffixed devices as built; e2e test with two suffixed toolheads.
- Trident config: tool = `trident-ebb36-1c5d` with the suffix flag (toolhead 1 not declared).
- No wire, evaluator or SCHEMA_HASH change.
- Hardware: hwtest 274 (ksk-afs2), not run.

## Summary of Changes

Built on branch `chip-suffix`; reviewed (no blockers or majors), one fix round. Only hwtest 274 (ksk-afs2) remains.

- Feature as in the change summary above.
- Fix round: user decision recorded in `docs/decisions.md`; `-none` now also for a chip id of all 0x00 or all 0xFF bytes (erased/unreadable; an RP2040 whose flash unique id cannot be read), via `identity::uid_hash_is_informative` inside `chip_suffix` (`uid_hash` and the wire unchanged); probe-rs flashing with the state unknown reads the UID through the probe and refuses a chip with another suffix before writing; a board already in Katapult over USB (`--port`) is checked only at the come-back, which fails with "WRONG BOARD FLASHED ... came back as `<prefix>-xxxx`" when a board of the kind appears on its USB path (said in `--print` and the docs); simulated e2e test that a chip with another suffix (or `-none`) is not bound at bring-up; uppercase-suffix hint in the config error; RP2040 start-up log says how the id was formed.
