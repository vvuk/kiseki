---
# ksk-898b
title: Add the independent watchdog to the STM32 firmware
status: in-progress
type: task
priority: normal
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-11-27T07:45:08Z
---

User decision 2026-11-26: keep the panic handler and add the hardware watchdog (IWDG), fed from the motion tick / main loop, so hangs and hard faults reset the chip and pins return to the safe boot state. First check how Katapult and the SD-card bootloader behave with a running IWDG (it cannot be stopped once started; the earlier agent feared it breaks flashing) and handle that (e.g. Katapult feeds it, or reboot-to-bootloader path resets before starting it). Queue a hardware test.


## Progress (2026-11-27)

- [x] IWDG in fw/kiseki-fw-stm32/src/status.rs: 500 ms timeout, fed every 50 ms from the supervisor task only if the SysTick motion interrupt advanced (dead executor, dead motion IRQ or dead time driver -> reset); frozen while a probe halts the core; KISEKI_WATCHDOG=on|off (default on)
- [x] Panic handler kept; LED steady on; the IWDG then resets
- [x] Katapult checked (src, commit 3b973a48): never starts or feeds the IWDG; enters via system reset. RM0444 not reachable here: 'system reset stops a software-started IWDG' recorded as UNVERIFIED (docs/katapult-interface.md); katapult builds print a build warning
- [x] Reset cause (RCC_CSR, cleared with RMVF) via kiseki/system/info; kiseki-cli identify warns on a watchdog reset
- [x] watchdog-test feature (executor hang 10 s after boot)
- [ ] hardware check: docs/hardware-test-queue.md #44 (induced hang), #45 (Katapult flashing with IWDG), #22 (panic -> reset)
