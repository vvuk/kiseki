---
# ksk-6yzp
title: Flip the katapult build default to watchdog on (hardware test 45 passed on the SKR)
status: completed
type: task
priority: normal
created_at: 2026-12-03T05:45:25Z
updated_at: 2026-12-03T23:50:49Z
---

Hardware test 45 passed 2026-12-02 on the SKR Mini E3 V3.0 (STM32G0B1): the IWDG does not survive the reset into Katapult, Katapult flashed twice after a watchdog-on image had run (hwtest 45, docs/katapult-interface.md).

- [x] default watchdog on for katapult builds (build option derivation, the build warning, fw/README.md, docs/user/02-building-firmware.md, docs/decisions.md)
- [x] remove the explicit `firmware { watchdog #true }` device node from configs/printers/ender3-heat-hwtest.kdl once it is the default
- [x] decide whether the flip covers only the G0B1 or every chip (EBB36 is also a G0B1; H723 not measured); repeat test 45 on the EBB36 (#88)
- [x] (moved to ksk-sta3) kiseki-flash Katapult client prints nothing after 'entering Katapult' on success; --port without a terminal needs --yes (seen in the same session)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 045 (ksk-xufc, completed)
- hwtest 088 (ksk-3gvg, todo): the EBB36 (G0B1 over CAN Katapult)
- hwtest 110 (ksk-wbzh, todo): the Octopus H723

## Summary of Changes

User decision 2026-12-03: the watchdog is on in every image, every chip and bootloader (settles the third item).
- `fw/kiseki-fw-stm32/build.rs`: IWDG default on for every bootloader kind (was off for `katapult`); the old "default until hardware test #45" and "IWDG on in a katapult build" warnings removed; `KISEKI_WATCHDOG=off` prints a warning that the image is unguarded and does not heat. RP2040 was already on by default (unchanged).
- `kiseki-board` `canonical_value`: `watchdog on` folds to unset in the build hash (so `firmware { watchdog #true }` = default); `off` kept.
- Host messages (`kiseki-host` NoWatchdog) name the opt-out instead of test #45.
- `configs/printers/ender3-heat-hwtest.kdl`: the device block that only set `watchdog #true` removed.
- Tests: board canonical/hash tests updated; new fwbuild test `watchdog_is_on_by_default_for_every_bootloader_and_chip` (SKR, EBB36, H723 x none/sd-card/katapult/board default; opt-out); thermal test message updated.
- Docs: decisions (new DECIDED row, two rows superseded), fw/README, thermal, katapult-interface, config, firmware-build-proposal, hardware-test-queue, user 02/04/08/10, dev 05/07/12, AGENTS.md.
- Fourth item moved to ksk-sta3. Remaining: hwtests 088 (EBB36) and 110 (H723).
