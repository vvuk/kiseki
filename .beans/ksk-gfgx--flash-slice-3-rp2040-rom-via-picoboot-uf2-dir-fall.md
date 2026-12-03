---
# ksk-gfgx
title: 'flash slice 3: RP2040 ROM via PICOBOOT (+ --uf2-dir fallback, udev rule)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-qec4
---

docs/firmware-flash-proposal.md section 8. Design accepted by the user 2026-12-01.

## Summary of Changes

- Part A (flash2 delta review): Katapult refuses, right after CONNECT
  (COMPLETE, nothing read or written), an image whose block-padded last
  block would end past the flash (`katflow::check_extent`); odd block size
  property test; the simulated Katapult answers out-of-range or
  page-crossing blocks with its error reply instead of panicking; the
  REQUEST_BLOCK-before-SEND reading recorded (`assumed.rs`,
  `docs/katapult-interface.md`); test 232 tells the user to answer "n".
- `kiseki-uf2`: `flash_pages` (shared by UF2 and PICOBOOT) with the
  RP2040-E14 sector fill, `check_e14` in `check`, `uf2_pages`,
  `rp2040_pages`. The Eddy USB image is contiguous: its UF2 is unchanged.
- `kiseki-flash` `picoboot/`: command encoding and status (datasheet
  tables 175-187, vectors), client over the `PicobootUsb` trait,
  `write_image` (erase only the image's sectors, write pages, read every
  page back, interrupts between sectors), simulated ROM with NOR
  semantics and faults, nusb backend (new dependency, PROPOSED) and sysfs
  scan with the access check; udev rule `docs/user/examples/60-kiseki-rp2040.rules`.
- `rpflow.rs`: method `rp2040-rom` (default for RP2040 + USB): common
  checks, reboot request, boot device on the same USB port path, write,
  verify, REBOOT, come-back check (15 s); `--usb-path` for a board already
  in BOOTSEL; `--uf2-dir` fallback (INFO_UF2.TXT, mount port check,
  terminal confirmation when unverified); `--print` plan.
- `cargo build-fw`: `--usb-path`, `--uf2-dir`; board mode `--device-id`
  is the flash id.
- Tests: proto vectors, client/ROM property and fault tests, UF2 vs
  PICOBOOT flash (same bytes over the image pages), fake Eddy USB flow tests (13).
- Docs: proposal section 13, decisions rows, `docs/rp2040.md`, user
  flashing page, AGENTS.md, hardware tests 233-235 and the Eddy entries
  210/217/219 switched to the tool.

## Fix round (review of flash3)

- A board named by `--usb-path` or `--uf2-dir` is a board whose identity cannot
  be checked: slice 1's rule (asked on a terminal even with `--yes`; without a
  terminal only with the naming flag and `--yes`); `--uf2-dir`: an error after
  the last byte is not a failed write, the come-back check decides.
- UF2 vs PICOBOOT: identical over the image's pages only (the rest of the last
  sector is undefined for UF2); E14 check only for the RP2040 family;
  INTERFACE_RESET after a timeout; the scanned device is the one opened;
  `INFO_UF2.TXT` check tolerant; udev rule by `uaccess` (no `plugdev`
  assumed); docs/dev and development.md updated; hardware tests 233 and 235
  extended. Details: `docs/decisions.md` rows marked flash3 review.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 233 (ksk-674k, completed)
- hwtest 234 (ksk-de87, completed)
- hwtest 235 (ksk-fzve, todo)
