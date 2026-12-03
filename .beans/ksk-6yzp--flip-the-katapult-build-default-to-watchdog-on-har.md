---
# ksk-6yzp
title: Flip the katapult build default to watchdog on (hardware test 45 passed on the SKR)
status: todo
type: task
created_at: 2026-12-03T05:45:25Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware test 45 passed 2026-12-02 on the SKR Mini E3 V3.0 (STM32G0B1): the IWDG does not survive the reset into Katapult, Katapult flashed twice after a watchdog-on image had run (hwtest 45, docs/katapult-interface.md).

- [ ] default watchdog on for katapult builds (build option derivation, the build warning, fw/README.md, docs/user/02-building-firmware.md, docs/decisions.md)
- [ ] remove the explicit `firmware { watchdog #true }` device node from configs/printers/ender3-heat-hwtest.kdl once it is the default
- [ ] decide whether the flip covers only the G0B1 or every chip (EBB36 is also a G0B1; H723 not measured); repeat test 45 on the EBB36 (#88)
- [ ] kiseki-flash Katapult client prints nothing after 'entering Katapult' on success; --port without a terminal needs --yes (seen in the same session)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 045 (ksk-xufc, completed)
- hwtest 088 (ksk-3gvg, todo)
