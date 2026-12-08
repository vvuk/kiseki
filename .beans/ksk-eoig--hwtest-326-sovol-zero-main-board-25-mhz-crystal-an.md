---
# ksk-eoig
title: 'hwtest 326: Sovol Zero main board: 25 MHz crystal and the 400 MHz clock tree (VOS1, LDO)'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:44:25Z
updated_at: 2026-12-08T19:44:25Z
parent: ksk-uxtd
blocked_by:
    - ksk-zxbe
---

Hardware test 326 (Sovol Zero main board). Implementation: ksk-dobv. Blocked by hwtest 325.

Closes: the board's crystal is 25 MHz (from the stock build options, not seen by us), the crystal checks before and after the PLL pass (HSE against the 64 MHz HSI by LPTIM1), PLL1 locks at 25 / 4 x 128 = 800 MHz VCO, SYSCLK 400 MHz at VOS1 with the LDO (embassy writes SCUEN/LDOEN on RM0433 parts), TIM2 at 200 MHz (the 8 MHz device tick), the motion tick at 20 kHz.

- [ ] **Do:** read the crystal's marking if visible. With the image of 324: system info and the boot checks (crystal before, TIM2 clock, crystal after: all passed; a failure shows as BootCheck with its cause). Run the host's clock model for a few minutes and read the device clock's drift against the host (ppm), as on the SKR. Measure VCAP to GND (about 1.2 V at VOS1 expected; DS12556 Rev 8 Table 110, pp. 199-200). The system info does not show DBGMCU_IDC.REV_ID (bean ksk-1y34); read the silicon revision code from the package marking instead (DS12556 Rev 8 §8.1 "Device marking" refers to ST's marking technical note; the STM32H750 errata sheet maps the code to the revision; V or Y are supported (DBGMCU_IDC.REV_ID 0x2003 or 0x1003; RM0433 Rev 9 §60.5.8, p. 3195), any other revision leaves ADC1 out of service; hwtest 328 depends on it). Record it.
- [ ] **Expected:** no boot-check failure, drift within the crystal's tolerance (tens of ppm), VCAP in range.
