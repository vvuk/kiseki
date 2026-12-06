---
# ksk-9i4w
title: 'hwtest 273: Manta M8P V2.0: the Katapult request from the running image lands in Katapult (10/10)'
status: completed
type: task
priority: normal
created_at: 2026-12-06T05:19:53Z
updated_at: 2026-12-06T06:00:20Z
parent: ksk-ucrl
blocked_by:
    - ksk-2iew
---

Hardware test 273 (Trident printer). Implementation: ksk-rjfh (H723: the Katapult request is written as one 64-bit store).

Numbering: 273 is the next free number after hwtest 272 (ksk-53ib), the highest on main and on the bookmarks hwtest-271b and katapult-erase.

Needs the Manta running Kiseki (hwtest 271, ksk-2iew) and Katapult `v0.0.1-96-gbc1ecea` (or any build with the default H7 `RAM_START`/`RAM_SIZE`) at the 128 KiB offset.

- [ ] **Closes:** that the request written by `chip::h7::store_katapult_request` (one `STRD` of `0x5984E3FA6CA1589B` to `0x2401_FFF8`, `DSB`, ST's required dummy store to another AXI SRAM word, `DSB`, `SCB::sys_reset`; a pass is not a reason to drop the dummy write) survives the system reset and is read by Katapult (`docs/katapult-interface.md` "The H7 entry path and the request write"); the H723 cause of ksk-rjfh (RM0468 Rev 3 §2.4 p. 140: a write narrower than the AXI SRAM's 64-bit ECC word is lost across a reset).
- [ ] **Do:**
  1. Build the image of this branch: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main`; flash it once by hand (double-tap reset into Katapult, then `--flash --port <katapult device> --yes`), and check it boots (`kiseki-device devices`: build hash as built). Check `nm` shows `KATAPULT_REQUEST_SLOT` at `2401fff8`.
  2. Ten times: with Kiseki running, `kiseki-device bootloader` (the `kiseki/bootloader/enter` endpoint) on the Manta; watch `dmesg`/`lsusb` for 10 s: it must enumerate as `1d50:6177` (Katapult). Then leave Katapult without writing (power-cycle or Katapult's COMPLETE through a flash of the same image) so that Kiseki runs again before the next try.
  3. Once: the full hands-off path, `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main --flash --yes` with Kiseki running (the step that failed in hwtest 271 retry, `05-second-flash.txt`).
  4. Once: the 1200-baud touch (`stty -F /dev/serial/by-id/usb-Kiseki_* 1200`, close) reaches Katapult too (same reset path).
- [ ] **Expected:** 10/10 tries enumerate as Katapult within 10 s, never as `1209:0001` straight away; step 3 writes, verifies and comes back with the new build hash; step 4 reaches Katapult.
- [ ] **Record:** the count out of 10, the dmesg lines of each try (USB disconnect, Katapult enumeration), step 3's output, the reset cause the image reports after Katapult's hand-off. If a try comes back into Kiseki: with probe-rs, read 8 bytes at `0x2401_FFF8` in Katapult (halt right after reset) and from the running image just before a request (read only) and attach them to ksk-rjfh.

## Result (2026-12-05, main bd56ca36, ELF hash 0xa01fda16e08d4444)

Request landed in Katapult 10/10 via the normal path (1d50:6177 each time, never straight back to 1209:0001); 8/10 flashed fully hands-off, 2/10 (tries 1, 7) hit `/dev/ttyACM0: Permission denied` right after Katapult enumerated (udev race) and were recovered with `--port --yes`. Flash+request wall 9.4-9.7 s. 1200-baud touch lands in Katapult. Step-1 first flash by hand (user double-tap), probe-rs could not attach (SWD protocol error), so no slot reads. Reset cause after hand-off: software only. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-273.md.

## Summary of Changes

Hardware test only; no code changed. Follow-up: Katapult tty open should retry on Permission denied.
