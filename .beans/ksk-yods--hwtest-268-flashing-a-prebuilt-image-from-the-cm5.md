---
# ksk-yods
title: 'hwtest 268: Flashing a prebuilt image from the CM5 (Octopus over Katapult USB, EBB36 over Katapult CAN)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-wfyf
blocked_by:
    - ksk-sb2l
---

Closes: the --elf flash-only mode on real hardware.
Equipment: Trident, CM5 'bigfoot', Octopus H723 (USB), EBB36 (can0), both with Katapult.
Setup: images built on the dev box for configs/printers/trident-octopus-ebb36.kdl (devices main and tool) and deployed; the user agrees to replacing the firmware on each board.
Do: on bigfoot, flash each device with the deployed ELF through the flash-only mode; then flash the main ELF as the tool device (expected refusal).
Expected: each board comes back under its id with the build hash of the ELF; the mismatched flash is refused before anything is touched.

Implementation: ksk-uxyw


## Result 2026-12-05 (main 2669635c, deploy tyquopzu-2669635c on bigfoot): ran in part, FAILED for the Octopus

- **Refusal: passed.** The main ELF given for `--device tool`, with and without `--print`: exit 2 with both hashes named (0x787251e7a27b26de vs 0xdff0651322b01d1d), 'Nothing was sent to the board'; can0 TX counter unchanged. The tool ELF for main: the mirror refusal. `--print` for each correct pair: exit 0, 'it may be flashed'.
- **Octopus (main): failed, refused before anything was touched.** The board was already waiting in Katapult. `--flash --elf ...-main.elf --port /dev/serial/by-path/...:1.4:1.0 --yes` -> exit 2: the image ends at 0x080415A0, past Katapult's H723 window end 0x08040000 (136,608 bytes vs 131,072). The `--print` plan had said 'may be flashed' and 'must end before 0x08080000'. Bug **ksk-b7tb**. The Octopus is left in Katapult with its old application intact.
- **EBB36: the flash path passed on toolhead 1, toolhead 0 was not flashed.** The Trident has two EBB36 toolheads. Toolhead 0 (UUID 1c5d71fffcd7, the config's `tool`) did not answer the Katapult query, and the user chose to skip it. Toolhead 1 (EBB36 V1.2, as the user confirmed; UUID 7572a3173ee8, which the tool listed as the waiting node when the config's id was not found) was flashed with a board-mode image, id trident-ebb36-t1, hash 0xdff0651322b01d1d (`--flash --elf ... --katapult-uuid 7572a3173ee8 --can-interface can0 --yes`): IDENTITY NOT CHECKED notice, GET_CANBUS_ID confirmed, CONNECT MCU stm32g0b1xx app 0x08002000 block 64, 88,536 bytes in 1384 blocks, 0 resends, 0 NACKs, 11.2 s, came back as trident-ebb36-t1 with the ELF's hash, exit 0.
- **But the EBB36 image locks itself out:** InterruptPriority, Shutdown, detail 22 (NVIC line 21 = TIM16/FDCAN1_IT0) at 1.005 s after boot. Bug **ksk-azro**.
- After: `kiseki-device devices --can can0` shows trident-ebb36-t1 only. `kiseki-printer --config ... check` exits 0. `kiseki-device call` fails without schema-out on the host: **ksk-er11**.
- Still owed: the Octopus flash and come-back (after ksk-b7tb); the `tool` image on toolhead 0 under the config's id, and two distinct devices on can0. Note: the printer config declares only one toolhead.
- Raw data and full tables: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-268.md.

## Correction (user, 2026-12-05)
The Trident's main board is a BTT Manta M8P V2.0 (STM32H723ZET6, CM5 on board), not an Octopus V1.1 H723: every "Octopus" above means that board. The config still names the Octopus board file until the Manta board file lands; the Octopus image must not be flashed onto it.

## Re-run note (ksk-b7tb)
The writable window is now the chip's flash after Katapult's offset (`0x08020000..0x08080000`, 384 KiB; user decision 2026-12-05), which assumes a Katapult built with `FLASH_SIZE 0x80000` (done on the Manta, ksk-jszm). The Trident main image logs again (136 952 bytes, build hash 0x787251e7a27b26de). The re-run must flash it through Katapult (`--flash --elf`) and see it come back with that hash; a Katapult still at its 256 KiB default would reject the write part-way.
