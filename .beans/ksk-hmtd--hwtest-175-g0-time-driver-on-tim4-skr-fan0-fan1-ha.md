---
# ksk-hmtd
title: "hwtest 175: G0 time driver on TIM4; SKR FAN0/FAN1 hardware PWM on TIM3 (ksk-8syf, OPEN)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 175 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 175" or "#175" mean this bean).

Implementation: ksk-8syf

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** second item: no analyser on PC6/PC7/PB15; watched by ear: FAN0 (heat-break fan) and FAN2 (part cooling) spin at 50 %, 100 %, 25 % (audible speed difference) and stop at 0 %; the other fan stays still. Both warble audibly at 50 % and 25 % (100 Hz PWM, bean ksk-vr0m). FAN1 not connected. Boot log (first item): `fan PWM on TIM3: 100000 mHz ...` and `fan PWM on TIM15: ...` lines present. Frequency not measured.

Embassy's time driver moved from TIM3 to TIM4 on the G0B1 (chip feature
`time-driver-tim4`; the vector is the shared `TIM3_TIM4`). The SKR board
file now has FAN0 `pwm="TIM3_CH1"` (PC6, AF1), FAN1 `pwm="TIM3_CH2"` (PC7,
AF1), 100 Hz (one frequency, one timer). The SKR board hash changed, so
every image must be rebuilt. The first item ran in part on 2026-11-30; no PWM has been measured on PC6/PC7.

- [ ] Time driver on TIM4 (normal image, no test fans): the board
  enumerates over USB, `kiseki-device --serial $DEV identify` answers, clock
  exchange converges (`clock` shows offset and drift settling), the
  supervisor/status task keeps running (LED blinking, no watchdog or
  `StatusStalled` reset over 5 minutes: Embassy's timers wake). Log shows
  one `fan PWM on TIM3: ...` and one `fan PWM on TIM15: ...` line.
  Expected: as before the move; any hang or missing wake-up means the
  time driver or its interrupt (`TIM3_TIM4`, level 2) is wrong.
  - **Result 2026-11-30 (SKR, normal image, nothing energised):** the
    board enumerates, `identify` answers, `clock` and `clock --seconds 5`
    converge (7999999.6 Hz, -0.05 ppm, max residual 228 device ticks).
    Registers read over the probe: TIM4 running with its interrupts on
    (CR1 0x01, DIER 0x07); TIM3 CR1 0x81, DIER 0, PSC 9, ARR 63999
    (100 Hz), CCR1 = CCR2 = 0, CCER 0x11; PC6/PC7 in alternate function
    AF1 and reading low. Not done: the 5 minute run, the LED and the
    log lines.
- [ ] PWM on the real fan pins (OPEN, needs a fan or an analyser lead on
  PC6 and PC7 (FAN0/FAN1 header or the MOSFET gate), 3.3 V logic):
  `kiseki-device --serial $DEV pwm 0 50%` and `pwm 1 25%`, then 0 % and 100 %.
  Expected: 100 Hz square wave on PC6 at 50 % and on PC7 at 25 % (high =
  on, `active-low=#false`), 0 % and 100 % constant; changing one fan's
  duty does not disturb the other; a fan on FAN0/FAN1 spins accordingly.
  Record the measured frequency (expected 100 Hz within the HSE tolerance).
