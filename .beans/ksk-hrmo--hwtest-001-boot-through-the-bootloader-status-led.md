---
# ksk-hrmo
title: "hwtest 001: Boot through the bootloader, status LED shows 2 flashes"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 1 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 1" or "#1" mean this bean).

Implementation: blt-s6xx

- [ ] **Closes:** blt-s6xx ("Flashes and boots via debug probe").
- **Equipment:** debug probe (or SD card for the no-probe path).
- **Do:** `cd fw && cargo run --release` (probe), or the SD-card steps in
  `fw/README.md`. Power-cycle once afterwards so the stock bootloader runs
  first and jumps to `0x0800_2000`.
- **Observe:** red Status LED D16; defmt log.
- **Expected:** LED 2 flashes (100 ms), then 1 s dark. Log starts with
  `kiseki-fw-stm32 0.1.0 on btt-skr-mini-e3-v3.0 (STM32G0B1RE), board hash ...`,
  `app at 0x08002000 (bootloader sd-card) ...`,
  `device tick 8000000 Hz on TIM2 (timer clock 64000000 Hz)`,
  `held inactive ["HB", "HE0", "FAN0", "FAN1", "FAN2"], hi-Z ["PS-ON"], inputs ["X-STOP", "Y-STOP", "Z-STOP", "E0-STOP", "PWR-DET", "SD-DET"]`,
  `motors ["X", "Y", "Z", "E"], pins [] ([]), motion tick 20000 Hz (400 device ticks), max 500000 steps/s per motor`
  (`pins ["IO.1"] (["PD5"])` in an image built with `--config-node 'firmware { spare-pins "IO.1" }'`),
  and `reset cause ResetCause { power: true, ... }, watchdog IWDG 500 ms`.
  No panic. After a power cycle (no probe attached) the LED still blinks.
