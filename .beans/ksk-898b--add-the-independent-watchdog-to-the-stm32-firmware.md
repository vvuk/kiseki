---
# ksk-898b
title: Add the independent watchdog to the STM32 firmware
status: todo
type: task
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-11-27T07:13:33Z
---

User decision 2026-11-26: keep the panic handler and add the hardware watchdog (IWDG), fed from the motion tick / main loop, so hangs and hard faults reset the chip and pins return to the safe boot state. First check how Katapult and the SD-card bootloader behave with a running IWDG (it cannot be stopped once started; the earlier agent feared it breaks flashing) and handle that (e.g. Katapult feeds it, or reboot-to-bootloader path resets before starting it). Queue a hardware test.
