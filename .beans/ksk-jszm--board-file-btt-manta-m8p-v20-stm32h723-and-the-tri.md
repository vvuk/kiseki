---
# ksk-jszm
title: 'Board file: BTT Manta M8P V2.0 (STM32H723), and the Trident config on it'
status: in-progress
type: task
priority: normal
created_at: 2026-12-06T03:09:37Z
updated_at: 2026-12-06T03:47:43Z
parent: ksk-ppoi
---

User correction 2026-12-05: the Trident's main board is a BTT Manta M8P V2.0 (STM32H723ZET6, CM5 on board, TMC2209 UART drivers in the X, Y and three Z sockets), not an Octopus V1.1 H723. configs/printers/trident-octopus-ebb36.kdl names the Octopus board file; its image would drive the wrong pins (hwtest 268 refused it only because it was too large).

Facts from BTT's published schematic and pin diagram (saved in ~/proj/kiseki-docs) cross-checked against the user's printer config (handed over by the user, read for pins/currents/rotation distances only, never committed).

- [x] reference PDFs fetched and cited
- [x] configs/boards/btt-manta-m8p-v2.0.board.kdl (H723 chip code reused; Katapult window as the H723 Octopus; crystal, USB, heater/fan gates, thermistors, driver UART lines, endstops/DIAG, CAN/FDCAN pins noted even if unused), UNVERIFIED marks where the schematic is not conclusive
- [x] Trident config renamed/retargeted to the Manta (only toolhead 0 declared, ksk-mxnz) with pins from the user's config
- [x] AGENTS.md check lines, docs (target order mentions 'Octopus + EBB36' for the Trident), status
- [x] pre-power hwtest bean(s) for the Manta (board facts, as hwtest 074 for the Octopus)

## Fact (user, 2026-12-05)
Katapult on the Trident's Manta M8P V2.0 was rebuilt and reflashed with CONFIG_FLASH_SIZE=0x80000 (H723ZE, 512 KiB), 128 KiB application offset kept: it writes 0x08020000..0x08080000 (384 KiB). The Trident config sets the Katapult window setting added by ksk-b7tb accordingly once that lands.

Update (user, 2026-12-05): budgets and the window are against the chip's flash after the offset; Katapult's FLASH_SIZE is not modelled, so the config needs no window setting.

## Built (implementer, 2026-12-05; in review)

- `configs/boards/btt-manta-m8p-v2.0.board.kdl`: from BTT's V2.0 schematic, pinout image and user manual (reference directory; cited by page). H723 chip code reused unchanged; Katapult at 0x20000 as the Octopus H723; 25 MHz crystal; every heater and fan gate active-high (all behind 74HCT365 buffers with input pull-downs, except IND-FAN, which drives its MOSFET Q2 directly with a gate pull-down); every socket EN held high at reset by the level shifters' pull-ups; status LED PC3 active-low; FDCAN1 PD0/PD1 recorded. Hash pinned in kiseki-board's tests.
- `configs/printers/trident-manta-ebb36.kdl` (renamed from trident-octopus-ebb36.kdl; every reference updated except history: completed beans, handoff notes, a recorded telemetry sample): pins, currents, rotation distances, positions, sensor types from the owner's config; toolhead 0 only; holds only what is on the printer.
- `configs/sim/trident-manta-extras.kdl`: the simulator-only extras (bay/controller/exhaust fans, chamber/bay sensors, case light) moved out of the printer config into this layer, which `include`s it; the periph, gaps and daemon tests and `trident-chamber-heat.kdl` use it (review finding 7).
- `configs/sim/trident-chamber-heat.kdl`: chamber_heat moved to HE1/TH0 (HE0 is the bed now).
- Tests updated to the new config; mesh.rs and two ztilt.rs scenarios layer the earlier geometry onto it (probe offset, compact pivots), as documented in the tests.
- Docs: AGENTS.md, config.md, user 02/03/05/10, dev 12-status, hardware-test-queue, fw/README.md (Manta section), tmc2209.md, std-heater-macros-proposal.md.
- Beans: ksk-eipv (H723 thermistors on ADC1/ADC2: no Manta image builds until then), hwtest 270 ksk-quf1 (board facts before power-up), hwtest 271 ksk-2iew (first boot; blocked by ksk-eipv and 270). Renumbered from 269/270 at the rebase (main's hwtest 269 is ksk-bmh6); hwtest 272 is taken by the h7-adc12 branch's ksk-53ib.

## Remaining

- [x] rebase onto `h723-window` (ksk-b7tb) when it lands (window derivation and log default; no Katapult setting is needed in the config)
- [ ] the Manta image (ksk-eipv), then hwtest 271 (hwtest 270 scrapped: user decision 2026-12-05, no meter checks)
