---
# ksk-b7tb
title: H723 main image (log on) exceeds Katapult's 128 KiB window; build budget and --print do not apply the window
status: completed
type: bug
priority: high
created_at: 2026-12-06T03:02:30Z
updated_at: 2026-12-06T03:44:30Z
---

Found by hwtest 268 (ksk-yods), 2026-12-05, main 2669635c. The Trident config's Octopus image (configs/printers/trident-octopus-ebb36.kdl --device main, log on, build hash 0x787251e7a27b26de) is 0x215A0 = 136,608 bytes. Katapult on the STM32H723ZE writes only 0x08020000..0x08040000 (128 KiB), so `kiseki-fwbuild ... --flash --elf` correctly refuses it (exit 2, nothing touched: 'the image ends at 0x80415a0, past the end of flash 0x08040000'). But:
1. the build accepted it: the H723 flash budget does not apply Katapult's 128 KiB window, so an image that cannot be flashed by the default method builds without error;
2. `--flash --print` says 'it may be flashed' and gives the window as 'must end before 0x08080000', so it disagrees with the flash itself.
Effect: the Octopus cannot be flashed through Katapult with the config's image (first boot of the H723 blocked). Options for the fix: a budget at the Katapult window for H723 (and fail the link), make log off the H723 default, shrink, and in any case make --print apply the same limit as the flash. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-268.md.

## Note on the board (user correction, 2026-12-05)
The 136,608-byte image was measured for the Trident's H723 board, which is a BTT Manta M8P V2.0 (the config still names the Octopus board file; a separate branch adds the Manta board file). The fix is generic: the window is per H723 board with Katapult.

## Summary of Changes
- `Mcu::window_end_kib` / `window_kib` (kiseki-board `model.rs`) are the one source of the writable flash window. After the review, by user decision (2026-12-05): the window is the chip's actual flash after the bootloader offset on every board; Katapult's `FLASH_SIZE` default is not modelled (Kiseki assumes a Katapult built for the whole flash; the Trident's Manta Katapult was rebuilt with `FLASH_SIZE 0x80000`, ksk-jszm). H723 behind Katapult: `0x08020000..0x08080000`, 384 KiB.
- Used by: fw build.rs (memory.x FLASH region and the size budget), `cargo build-fw` plan (`flash_end`, `--print`), the flash step (`katflow::katapult_end` removed; `Target.flash_end` is the window), and the logging default (`log_default(window_kib)`). Pinned by `the_writable_window_is_the_same_in_plan_print_and_flash_target` (every shipped board with a bootloader) and `the_window_is_the_chips_flash_after_the_offset`.
- Removed in the fix round (user decision): the `flash-size=` property of `bootloader` (board file and config; now refused as an unknown property, tests `the_bootloader_takes_no_flash_size`, `a_bootloader_flash_size_is_refused`), the `bootloader-flash-size` option (`KISEKI_BOOTLOADER_FLASH_SIZE`), and the 92 % H723 budget exception (ksk-f08i scrapped; 85 % on every board stands).
- Build hash (review finding 1): the firmware build scripts hash the options with the resolved `log` (`BuildOptions::with_resolved_log`), so a direct `fw/` build without `KISEKI_LOG` reports whether it logs, and `ExpectedBuild::no_options` follows. Test `the_resolved_log_enters_the_build_hash`. The other derived default (`neopixel`, off at 128 KiB flash or less) depends only on hashed inputs (board hash, `flash-kib`), so it has no such gap. Measured: `KISEKI_NEOPIXEL=off KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7` is byte- and hash-identical to `btt-octopus-v1.1-h723 --board` (0x787251e7a27b26de).
- Trident main image: logging on again by default, build hash 0x787251e7a27b26de (as before the branch), 136 952 bytes (34.8 % of 384 KiB); `--board` 137 520 bytes (35.0 %).
- With a default H723 Katapult (256 KiB) an image over 128 KiB is rejected by Katapult part-way; documented in docs/katapult-interface.md and docs/user/03-flashing.md (rebuild Katapult for the whole flash).
- Remaining: the hardware re-run in hwtest 268 (ksk-yods): flash the Trident main image through Katapult and see it come back.
