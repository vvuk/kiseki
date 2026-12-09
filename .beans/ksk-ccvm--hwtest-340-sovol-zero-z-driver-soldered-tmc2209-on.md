---
# ksk-ccvm
title: 'hwtest 340: Sovol Zero Z driver (soldered TMC2209 on PA6) configured at bring-up'
status: todo
type: task
priority: normal
created_at: 2026-12-09T01:05:31Z
updated_at: 2026-12-09T18:04:33Z
parent: ksk-uxtd
blocked_by:
    - ksk-2bth
---

Hardware test 340 (Sovol Zero main board). Implementation: ksk-on50. Blocked by hwtest 339.

Closes: the board facts of the Zero's Z driver (configs/boards/sovol-zero-main.board.kdl: comm-pin PA6 address=3, sense-ohm 0.150, from the stock configuration) and bring-up attaching and configuring a soldered TMC2209 on its own line (docs/tmc2209.md 'Socket lines', soldered paragraph).

- [ ] **Equipment:** Sovol Zero main board, motor supply on, the Z motor connected; nothing moves in this test (the toolhead is unreachable while a Kiseki image runs on this MCU, epic ksk-uxtd).
- [ ] **Firmware:** cargo build-fw sovol-zero-main --board.
- [ ] **Do:** (a) kiseki-device: driver attach 2 tmc2209 3, then driver setup 2 --current 0.4 --sense-ohm 0.150 (and once with --board configs/boards/sovol-zero-main.board.kdl instead of --sense-ohm); driver status 2; driver read 2 ihold_irun; driver read 2 chopconf. (b) attach at addresses 0, 1, 2 instead: each must fail NoReply; then attach at 3 again (or reset the device: the attach is kept, and bring-up refuses a different address). (c) enable Z (kiseki-device motor enable 2) and disable it again at once; measure the Z motor's phase current with a clamp meter or the supply current difference if available.
- [ ] **Expected:** (a) setup succeeds, IOIN version 0x21, GSTAT clean, IHOLD_IRUN and CHOPCONF.vsense as the host's current rule gives for 0.4 A at 0.150 Ohm (docs/tmc2209.md 'Current'); (b) only address 3 answers; (c) the measured current near 0.4 A RMS, not the driver's default. If another address answers or the current is off by a factor, the board facts are wrong: record them.
- [ ] **Record:** the answering address, the measured current, any error.

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
