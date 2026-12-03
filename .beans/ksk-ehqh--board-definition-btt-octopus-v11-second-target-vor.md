---
# ksk-ehqh
title: 'Board definition: BTT Octopus v1.1 (second target: Voron Trident, Pi 5 host, EBB36 toolhead)'
status: completed
type: task
priority: normal
created_at: 2026-11-27T23:49:45Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

User request 2026-11-27. Voron Trident with a BTT Octopus v1.1, socketed TMC2209 drivers, EBB36 toolhead on CAN, Raspberry Pi 5 host. Write boards/btt-octopus-v1.1.board.kdl from BigTreeTech's own pinout/schematic. Expected format gaps: socketed drivers (driver kind is not a board fact), one UART pin per driver socket (not a shared addressed bus), STEP pins on several ports, STM32F4 MCU (no firmware crate yet).

## Progress (2026-11-27, builder)

- [x] Board files: `boards/btt-octopus-v1.1.board.kdl` (abstract base: everything chip-independent, no `mcu`) + MCU variants `-f446`, `-f429`, `-f407`, `-h723` (mcu node + CAN link only). Sources: BTT schematic (one, F446 drawn, V1.0 = V1.1), PIN.jpg (rev 2026-02-01), user guide 01.03, readme, bootloader image names/hex address ranges.
- [x] Format: `driver "socket" { comm-pin "<pin>" }` in board files (claimed pin, `<stepper>.comm` reference, not in hash when absent); printer-config stepper `driver "tmc2209" sense-ohm=` (kiseki-config `DriverModule`); current on a socket refused until ksk-4jsr. Docs: board-definition.md, config.md, decisions.md (PROPOSED).
- [x] Tests: variants load / base abstract / comm-pin rules (kiseki-board); socket config with two TMC2209 modules (kiseki-config).
- [x] Hardware test queue #74 (chip/crystal marking, PB7 pulls, output polarity).
- [ ] Review; land.
- Deferred beans: ksk-4jsr (socket UART driver config), ksk-rm47 (F4/H7 firmware), ksk-kv0j (multi-port step output), ksk-ximf (Trident config).

## Fix round (review items)
- [x] Per-socket EN pull-ups re-read (sheet 1: all fitted; R188 NC extra on MOTOR3), test #74 extended, BL TOUCH numbering fixed, CAN/gate-drive notes added; CAN1/FDCAN1 on PD0/PD1 from ST open pin data (AF number UNVERIFIED).
- [x] Pinned SKR/EBB36 board hashes test; socket refuses ignored driver settings; per-socket current warning; sense-ohm range; `uart-pin` renamed `comm-pin`; beans ksk-4jsr/ksk-rm47 list owed hardware tests.
- [x] Per-chip variants DECIDED by the user; abstract-base error lists the variant ids.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 074 (ksk-07k6, todo)
