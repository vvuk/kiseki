---
# ksk-jszm
title: 'Board file: BTT Manta M8P V2.0 (STM32H723), and the Trident config on it'
status: todo
type: task
created_at: 2026-12-06T03:09:37Z
updated_at: 2026-12-06T03:09:37Z
parent: ksk-ppoi
---

User correction 2026-12-05: the Trident's main board is a BTT Manta M8P V2.0 (STM32H723ZET6, CM5 on board, TMC2209 UART drivers in the X, Y and three Z sockets), not an Octopus V1.1 H723. configs/printers/trident-octopus-ebb36.kdl names the Octopus board file; its image would drive the wrong pins (hwtest 268 refused it only because it was too large).

Facts from BTT's published schematic and pin diagram (saved in ~/proj/kiseki-docs) cross-checked against the user's printer config (handed over by the user, read for pins/currents/rotation distances only, never committed).

- [ ] reference PDFs fetched and cited
- [ ] configs/boards/btt-manta-m8p-v2.0.board.kdl (H723 chip code reused; Katapult window as the H723 Octopus; crystal, USB, heater/fan gates, thermistors, driver UART lines, endstops/DIAG, CAN/FDCAN pins noted even if unused), UNVERIFIED marks where the schematic is not conclusive
- [ ] Trident config renamed/retargeted to the Manta (only toolhead 0 declared, ksk-mxnz) with pins from the user's config
- [ ] AGENTS.md check lines, docs (target order mentions 'Octopus + EBB36' for the Trident), status
- [ ] pre-power hwtest bean(s) for the Manta (board facts, as hwtest 074 for the Octopus)
