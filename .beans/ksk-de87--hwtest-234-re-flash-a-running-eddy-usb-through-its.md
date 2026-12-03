---
# ksk-de87
title: "hwtest 234: Re-flash a running Eddy USB through its reboot request (ksk-gfgx) (needs the user)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 234 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 234" or "#234" mean this bean).

Implementation: ksk-gfgx

- **Energised:** nothing (as 233).
- [ ] **Closes:** on hardware, the re-flash path: the firmware's
  `RomUsb` reboot request, the boot device appearing on the SAME port path,
  the come-back check with the new build hash; an interrupt between
  sectors and the recovery by `--usb-path`.
- **Do** (after 233; the rule installed):

  ```sh
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --config-node 'firmware { watchdog #false; }' --flash --print
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --config-node 'firmware { watchdog #false; }' --flash   # 1
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash    # 2: press Ctrl-C during "writing"
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path <port>   # 3
  ```

- **Expected:** 1: `rebooting into the ROM bootloader`, `RP2040 boot device
  appeared on USB <port>` within 2 s, then as 233 step 6 with the new
  build hash, exit 0. 2: the run stops between sectors: `interrupted after
  k of n sectors: a PARTIAL image ... run the flash again with --usb-path
  <port>`, exit 3, the board stays in BOOTSEL (the `RPI-RP2` drive is
  there). 3: as 233 step 6, exit 0. If Ctrl-C came before the first erase:
  `nothing was written`, the old image runs after a replug.
- **Facts this confirms:** the reboot request reaches the ROM USB
  bootloader on the same USB port path (`docs/rp2040.md`); the time it
  takes (the wait is 10 s); a PARTIAL image leaves the ROM reachable
  without BOOT while powered.

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** 1 (`--eddy-probe-pullups external`, through the running default image): `rebooting into the ROM bootloader`, `RP2040 boot device appeared on USB 7-1.2 (serial E0C9125B0D9B)`, write and read-back of 408 pages, `came back as eddy`, exit 0; 5.7 s for the whole command including a 3.4 s build. Then the default image the same way (5.9 s), which is what the board runs now. PASSED for the reboot request, the same port path and the come-back. NOT shown: the new build hash, because this image reports the same hash e87deff6430b32ec as the default one (bean ksk-ekpa: the hash folds `external` and `400` as defaults, the RP2040 image's defaults are `internal` and `100`). Steps 2 and 3 (Ctrl-C during the write, recovery by `--usb-path`) not done.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** a running Eddy USB (build hash `a653911409500263`) re-flashed through its reboot request: boot device on the same USB path (7-1.3), 408 pages in 26 sectors written and read back equal, came back as `eddy` with `fcc9680d7f4dea56`. PASSED.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
