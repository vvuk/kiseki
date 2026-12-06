---
# ksk-uxyw
title: 'Flash a prebuilt firmware image: cargo build-fw --flash with --elf, no build'
status: completed
type: feature
priority: normal
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T02:41:47Z
---

The flash step today builds and flashes on the same machine. On the Trident the boards hang off the CM5, which cannot build. Add a flash-only mode to kiseki-fwbuild: same plan, refusals, identity check and come-back build-hash check, but the image is a given ELF (built here, deployed to the Pi) instead of a fresh build; it must refuse an ELF whose build identity does not match the config/device it is flashed as. Runs on aarch64 without the fw/ workspace.

- [x] --elf FILE flash-only mode, no cargo
- [x] build identity of the ELF checked against the config/device before anything is touched
- [x] tests (simulated bootloaders, as the existing flash tests)
- [x] docs/user/03-flashing.md and docs/firmware-flash-proposal.md as-built
- [x] hwtest bean for flashing from the CM5 (hwtest 268, ksk-yods)


## Implementation notes (for review)

- Firmware: `static IMAGE_BUILD_HASH: u64 = board::BOARD_HASH` in kiseki-fw-stm32 and kiseki-fw-rp main.rs, read into `CoreConfig::board_hash` through `core::hint::black_box` (no unsafe). (`KISEKI_*` names are reserved for build variables by a kiseki-board test, hence the name.) EBB36 release-small: 107 312 -> 107 328 flash bytes (+16, of 131 072, budget 90 %).
- kiseki-flash: `image::build_hash` (symbol table reader), `check_prebuilt`, `Target::prebuilt` (flow checks first thing).
- kiseki-fwbuild: `--elf FILE` (requires --flash; --out refused), `plan::find_root`, `plan::into_prebuilt`, `flash::check_elf`, `main::flash_only` (no checkout, no cargo).
- Decision 2026-12-05 recorded in docs/decisions.md (Flashing). Hardware: hwtest 268 (ksk-yods).
- AGENTS.md flash-plan dry-run block: no --elf line (needs a built ELF; tests/elf.rs covers --print --elf from a deployed tree).

## Fix round (review of 967fd187)

- Finding 1: `kiseki_flash::flash` reads the ELF once; the checked buffer is what Katapult (USB, CAN) and the RP2040 ROM (pages, UF2) write; probe-rs gets a private copy (`private::PrivateCopy`, mode-0700 dir, 0600 file created exclusively, removed at the end). `katflow::load_image` and `rpflow::load` take `&[u8]`.
- Finding 2: bench options that change the image (test-pwm-outputs, test-neopixel, burst-limit, step-mirror, boot-marker) enter the build hash through one function, `BuildOptions::image_build_hash` (kiseki-board), used by both build scripts and the `cargo build-fw` plan; the three existing terms moved from kiseki-fw-support with their values; boot-marker and step-mirror are new terms. allow-placeholder, opt-level, size-budget-pct change no byte and stay out. Config images keep their hash. Bench images now have their own hash: bring-up refuses them without `--allow-firmware-mismatch`.
- Finding 3 (board path): the note is gone; docs say what makes hashes match (board content, link, options).
- Finding 4 (device id): documented as a limitation (user guide, proposal section 15); the come-back id check catches it.
- Finding 5 (segments): `kiseki_uf2::load_segments` refuses overlapping load ranges; the hash is read at the static's load address from the flat image.
- Finding 6: RP doc comment fixed. Notes 7-9: exact crate-path match, defined STT_OBJECT only, checked offsets.
- Checks (fix round, on main 1598141a): cargo test-quick 1728 passed, 26 skipped; doc-tests ok; clippy and fmt clean; thumbv6m build ok; build-fw resolve and flash-plan dry-run blocks ok; full firmware block ok; kiseki-flash with slow tests (gate profile) 176 passed. Real images from `cargo build-fw --out` (EBB36 tool, Octopus main, SKR main, Eddy) pass `--flash --elf --print`; the Octopus main ELF for `tool` exits 2. EBB36 tool image: text 106 904 + data 272 bytes. Config hashes unchanged (Ender eddy main 0xb005481dff0f458b, Trident tool 0x9bf98839368e8f39, both pinned by tests).

## Delta fix round (review of bac93f9c), rebased on main b15841fb

- Delta 1: `image::build_hash` reads the 8 bytes from the one segment that holds the static's load address; nothing is flattened before the bounded `flat_binary(app_start, flash_end)`, which refuses a far segment before it allocates. Tests: a segment at 0xFFFF0000 (image level and the Katapult prebuilt flow).
- Delta 2: the probe-rs private copy is made just before `probe-rs download` and dropped right after it, before the reset; test asserts no copy exists at the earlier probe-rs calls nor at the reset. Proposal text corrected (only an uncatchable kill during the download leaves it).
- `log` (main, ksk-npum): a non-bench option the config always states, so it is in the shaping text and therefore in `image_build_hash` with no extra term; config hashes are main's (SKR fixture 0x69a2d34f519151de, Trident tool 0xdff0651322b01d1d pinned; every example device against kiseki-config by `tool_build_hash_is_the_hash_the_host_expects`). The earlier hash figures above are from before main's change. Doc sentence: the DEFMT_LOG level is not in the hash.
- EBB36 tool image now: text 88 360 + data 168 bytes.

## Summary of Changes

- `cargo build-fw ... --flash --elf FILE`: flash-only mode that flashes a prebuilt ELF without the `fw/` workspace or cargo (for the Trident CM5, which cannot build). Same plan, refusals, identity check and come-back build-hash check as a building flash; `--elf` requires `--flash`, refuses `--out`.
- Firmware carries its build hash in a static (`IMAGE_BUILD_HASH`, kiseki-fw-stm32 and kiseki-fw-rp); kiseki-flash reads it from the ELF symbol table (`image::build_hash`) and refuses an image whose hash does not match the config/device before anything is touched. The checked buffer is what Katapult (USB, CAN) and the RP2040 ROM write; probe-rs gets a private copy only for the download.
- Bench options that change the image enter the build hash through one function, `BuildOptions::image_build_hash` (kiseki-board), shared by both build scripts and the plan; config images keep their hash.
- `kiseki_uf2::load_segments` refuses overlapping load ranges; far segments refused before allocation.
- Tests with simulated bootloaders (Katapult USB/CAN, RP2040, probe-rs) and `kiseki-fwbuild/tests/elf.rs` (deployed tree, no fw/).
- Docs: user guide flashing chapter, firmware-flash proposal as-built, decision 2026-12-05 (Flashing), fw/README, build-system chapter, status.
- Remaining: hwtest 268 (ksk-yods), flashing a prebuilt image from the CM5.
