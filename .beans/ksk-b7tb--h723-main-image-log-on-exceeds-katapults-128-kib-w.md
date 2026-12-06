---
# ksk-b7tb
title: H723 main image (log on) exceeds Katapult's 128 KiB window; build budget and --print do not apply the window
status: todo
type: bug
priority: high
created_at: 2026-12-06T03:02:30Z
updated_at: 2026-12-06T03:02:30Z
---

Found by hwtest 268 (ksk-yods), 2026-12-05, main 2669635c. The Trident config's Octopus image (configs/printers/trident-octopus-ebb36.kdl --device main, log on, build hash 0x787251e7a27b26de) is 0x215A0 = 136,608 bytes. Katapult on the STM32H723ZE writes only 0x08020000..0x08040000 (128 KiB), so `kiseki-fwbuild ... --flash --elf` correctly refuses it (exit 2, nothing touched: 'the image ends at 0x80415a0, past the end of flash 0x08040000'). But:
1. the build accepted it: the H723 flash budget does not apply Katapult's 128 KiB window, so an image that cannot be flashed by the default method builds without error;
2. `--flash --print` says 'it may be flashed' and gives the window as 'must end before 0x08080000', so it disagrees with the flash itself.
Effect: the Octopus cannot be flashed through Katapult with the config's image (first boot of the H723 blocked). Options for the fix: a budget at the Katapult window for H723 (and fail the link), make log off the H723 default, shrink, and in any case make --print apply the same limit as the flash. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-268.md.
