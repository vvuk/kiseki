---
# ksk-2uhg
title: "hwtest 061: Heater gate levels through reset and before init"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
blocked_by:
    - ksk-q212
---

Hardware test 61 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 61" or "#61" mean this bean).

Implementation: ksk-ps5w

- [ ] **Closes:** ksk-ps5w (reset window).
- **Needs:** #52. Multimeter or scope on the HE0 and HB MOSFET gates (or
  the output terminals), 24 V on.
- **Do:** first with the heaters DISCONNECTED: hold the reset button,
  measure both gates/terminals; release; power-cycle and measure during
  the first second. Flash an image with a deliberately dead HSE path if
  available (else skip): it hangs in `embassy_stm32::init`; measure. Then
  connect the heater cartridge and repeat the reset-held measurement only
  (hand on the power switch).
- **Expected:** gates low (heater off) while reset is held (the board's
  gate pull-downs hold them: the pins are hi-Z then), during boot and in
  the init hang (the firmware drives them inactive before init). Any gate
  high during reset: the board has no pull-down; do not leave a heater
  connected to it unattended (record it in the board file).
- **Also measure:** the time from reset release to the gates being driven
  (scope: NRST and a `SAFE_LEVELS` pin with a pull-up for the test, or a
  spare GPIO toggled by `safe_outputs_early`). Estimate: ~2.6 ms at the
  16 MHz reset clock (cortex-m-rt copies `.data` and zeroes `.bss` before
  `main`); record the measured value in `docs/thermal.md`.
