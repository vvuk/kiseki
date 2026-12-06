---
# ksk-bmh6
title: 'hwtest 269: EBB36 CAN image boots without the InterruptPriority fault (FDCAN lines at the HAL level)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T03:17:12Z
updated_at: 2026-12-06T04:34:31Z
parent: ksk-r7oy
---

Closes: ksk-azro on real hardware: no CAN image locks itself out with InterruptPriority after its drivers start.
Equipment: Trident, CM5 'bigfoot', EBB36 V1.2 (toolhead 1, UUID 7572a3173ee8, running the image from hwtest 268, or in Katapult) on can0. Optional: a debug probe on the EBB36 SWD pads.
Setup: an EBB36 CAN image built from a main that contains ksk-azro (board mode as in hwtest 268, id trident-ebb36-t1, or `configs/printers/trident-octopus-ebb36.kdl --device tool`), flashed through Katapult over CAN as hwtest 268 did (that flash path passed there).
Do: power-cycle the EBB36 and at once start a loop of `kiseki-device --can can0 --id <id> identify` (CAN traffic inside the first 2 s, so the FDCAN interrupt fires before the re-check); keep it running; wait at least 5 s (the re-check runs about 1 to 2 s after start); `kiseki-device --can can0 --id <id> identify` and read the device's faults; then send a command the lock-out refuses (enable one stepper, or a heater target 0). For the read-back line: a logging-on image with `KISEKI_STATUS_PIN=<free pin>` (the default status LED is on PA13, an SWD pin) and the defmt log over the probe.
Expected: no Fault InterruptPriority (before the fix: Shutdown, detail 22, at 1.005 s); the command is accepted. With the probe log: both (abridged; the full line ends 'NVIC lines 0..31 min 2 max 2 (0 not at their level, step events line None; first None)') 'interrupt priorities read back (boot ...)' and '(after start ...)' show SysTick 0, NVIC lines 0..31 min 2 max 2, 0 not at 2, first None.

Implementation: ksk-azro



## 2026-12-05 run attempt (not run)

Image built from main dfff8148 (ELF sha256 3584fe9c...7daa) and copied to bigfoot, but bigfoot has no can0 (USB device on 1-1.1 went to DFU ~19:17 and did not return). No board step ran; stays todo. Raw: bench-results/RESULTS-hwtest-269.md.



## 2026-12-05 run (bench, main b195b3cc, ELF sha256 3584fe9c...7daa, hash 0xdff0651322b01d1d)

Flashed over CAN (--elf, no refusal), observed ~30 s plus final identify/system info call: no fault latched (no InterruptPriority; it latched at 1.005 s in hwtest 268), can0 error counters all 0. NOT done: refused-command step (needs an enable/heater command, not allowed), power-cycle start, probe read-back line. Left todo for those. Raw: bench-results/RESULTS-hwtest-269.md.
