---
# ksk-898b
title: Add the independent watchdog to the STM32 firmware
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-12-02T12:00:00Z
---

User decision 2026-11-26: keep the panic handler and add the hardware watchdog (IWDG), fed from the motion tick / main loop, so hangs and hard faults reset the chip and pins return to the safe boot state. First check how Katapult and the SD-card bootloader behave with a running IWDG (it cannot be stopped once started; the earlier agent feared it breaks flashing) and handle that (e.g. Katapult feeds it, or reboot-to-bootloader path resets before starting it). Queue a hardware test.


## Progress (2026-11-27)

- [x] IWDG in fw/kiseki-fw-stm32/src/status.rs: 500 ms timeout, fed every 50 ms from the supervisor task only if the SysTick motion interrupt advanced (dead executor, dead motion IRQ or dead time driver -> reset); frozen while a probe halts the core; KISEKI_WATCHDOG=on|off (default on)
- [x] Panic handler kept; LED steady on; the IWDG then resets
- [x] Katapult checked (src, commit 3b973a48): never starts or feeds the IWDG; enters via system reset. RM0444 not reachable here: 'system reset stops a software-started IWDG' recorded as UNVERIFIED (docs/katapult-interface.md); katapult builds print a build warning
- [x] Reset cause (RCC_CSR, cleared with RMVF) via kiseki/system/info; kiseki-cli identify warns on a watchdog reset
- [x] watchdog-test feature (executor hang 10 s after boot)
- [ ] hardware check: hwtest 44 (induced hang), #45 (Katapult flashing with IWDG), #22 (panic -> reset)


## Review fixes (2026-11-27)

- [x] IWDG default OFF for katapult builds until #45 passes (RM0444 via mirror: §28.3.1 cannot be stopped; §5.1.1 IWDG outside V_CORE; system-reset behaviour not stated -> UNKNOWN)
- [x] IWDG started before embassy init (register writes), fed after init
- [x] #45 rewritten (probe on hand, failure signature, recovery: power cycle + button/double-reset window, SWD last)
- [x] Boot-loop guard recorded as a low-priority bean



## Summary of Changes (stale-beans audit 2026-11-30)

IWDG built (500 ms, fed from the supervisor only while the motion interrupt advances, KISEKI_WATCHDOG, default off for katapult builds), reset cause reported, watchdog-test feature, Katapult behaviour recorded. Hardware checks owed: #44 (induced hang), #45 (Katapult flashing with IWDG), #22 (panic -> reset); H723 variant #110.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 044 (ksk-fhfg, todo)
- hwtest 045 (ksk-xufc, completed)
