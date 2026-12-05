---
# ksk-hon5
title: "hwtest 174: Hardware fan PWM: frequency, duty, changes, forced-safe level (ksk-l3nj)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 174 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 174" or "#174" mean this bean).

Implementation: ksk-l3nj

Equipment: SKR Mini E3 V3.0 on USB, logic analyser on EXP1 PB9 (D1) and
PB8 (D0) (and GND), no fan, heater or motor switched. Images in
`fw/target/hwpwm/` (build commands in `fw/README.md` "Bench test PWM outputs"; the option
`test-fans` was renamed `test-pwm-outputs` on 2026-12-04, same values):
`skr-testfans-100hz.elf` (`--set test-pwm-outputs=PB9:TIM17_CH1,PB8`: fan 0 =
PB9 on TIM17_CH1 at 100 Hz, fan 1 = PB8 on software PWM),
`skr-testfans-25khz.elf` (`...PB9:TIM17_CH1:25000,PB8`),
`skr-testfans-tim4.elf` (`PB9:TIM4_CH4,PB8:TIM4_CH3`, both hardware on the
general-purpose TIM4; since ksk-8syf TIM4 is the time driver and the build
refuses it: use `PB5:TIM3_CH2` or a TIM17 pin instead), `skr-testfans-slowtick.elf` (100 Hz image plus
`--features slow-tick-test`), and the normal `skr.elf` (FAN2 PB15 on
TIM15_CH2: boot log only, its output is not probed). The board's own fans
(PC6, PC7, PB15) stay held inactive in every test-fan image. Expected
values: `docs/thermal.md` "Fan PWM".

Ran 2026-11-30 on the SKR (test fans on the spare pins PB9 hardware / PB8
software, analyser at 24 MHz, no real fan, heater or motor switched);
results below. OPEN until fixed and re-measured: the boot pulse.

- [ ] Boot log (RTT) of each image: `fan PWM per fan` line (`[Some((17, 1,
  2, 100)), None]`, counts `[64000, 0]`; 25 kHz: `2560`), `fan PWM on
  TIM17: 100000 mHz from a 64000000 Hz timer clock (prescaler 9, 64000
  counts per period)`. Normal `skr.elf`: `[None, None, Some((15, 2, 5,
  100))]`.
- [!] Before any command: PB9 and PB8 low (inactive), no glitch at boot
  (capture from reset). **Failed, OPEN.** `skr-testfans-100hz.elf`: on
  every `probe-rs reset` PB8 and PB9 rise in the same sample and stay high
  534-536 ms, then fall in the same sample (1.19592 -> 1.73161 s,
  1.19158 -> 1.72604 s; slowtick image from a tripped state 1.19033 ->
  1.72475 s); PB5 (not driven) stays low. First boot right after
  `probe-rs download`: one 0.5 ms high pulse on both instead. `skr.elf`
  (PB8/PB9 never driven): low through a reset. Code analysis (fix round,
  `fw/README.md` "Boot-stage marker"): the firmware's first statement
  drives both low (`SAFE_LEVELS` holds them low, `main.rs`
  `safe_outputs_early`); nothing in the image drives them high; the ~535 ms
  matches Katapult's double-reset wait (`docs/katapult-interface.md`),
  during which every pin, heaters and fans included, is in its reset state
  (hi-Z). Re-measure with the boot-marker image and a pull-down (#174b
  below) to decide driven vs hi-Z.
- [x] `CLI=target/release/kiseki-cli; DEV=/dev/ttyACM0`; for each duty D
  in `0 1/255 10% 50% 99% 100%`: `$DEVICE --serial $DEV fan 0 D` and
  `$DEVICE --serial $DEV fan 1 D`; measure on PB9 (hardware) and PB8
  (software): frequency (expected 100.000 Hz hardware; software 100 Hz
  with edges on the 200 us thermal grid), high time per period (hardware
  expected 0, 39.2 us, 1.000 ms, 5.000 ms, 9.900 ms, constant high; 1/255
  is 251 of 64 000 counts), and the spread over 100 periods (hardware:
  none beyond the analyser's sample; software: 200 us steps, exact on
  average). **Result:** hardware 100 Hz measured 99.997 Hz, period jitter
  0.04 us; high time 0 / 39.21 us (1/255) / 1000.04 us (10 %) /
  5000.17 us (50 %) / 9900.29 us (99 %) / constant high (100 %).
  Software (PB8) for comparison: 10 % and 50 % at 100 Hz with a high-time
  spread of about +-3 us; 1/255 as a 200 us pulse every fifth period
  (20 Hz); 99 % as a 19.8 ms pulse at 50 Hz.
- [x] 25 kHz image: frequency 25.000 kHz, the same duties (1/255 -> 10
  counts, 0.16 us; this line said 0.39 us before, a slip). **Result:** 25000.000 Hz; 10 % = 4.00 us, 50 % =
  20.00 us, 99 % = 39.58 us; 1/255 = 0.12-0.17 us (one analyser sample at
  24 MHz: matches the 0.16 us expected).
- [x] Glitch-free change: with the analyser running, `fan 0 10%` then
  `fan 0 90%` then `fan 0 10%` repeatedly; every period is either the old
  or the new duty (no runt or double pulse at the change). **Result:**
  10 -> 90 -> 30 % on PB9: only pulses of exactly the three widths,
  constant period. The software pin showed one cut period (2.4 ms) at a
  duty change (expected for software PWM).
- [x] Session end: `fan 0 50%` and `fan 1 50%`, let the CLI exit; both
  keep running (unchanged behaviour: session end and host loss turn
  heaters off, not fans). After the host-loss timeout (if set): still
  running. **Result:** both keep running at the commanded duty.
- [x] Forced safe after a fault: `skr-testfans-slowtick.elf`; within 5 s
  of boot `$DEVICE --serial $DEV fan 0 50%; $DEVICE --serial $DEV fan 1 50%`,
  then at 5 s the overrun guard trips (`TickOverrun`): PB9 and PB8 go low
  within a few ms and stay low (hardware: compare 0 and update event from
  `force_safe_levels`, re-forced every tick). **Result:** both pins low
  within the same 2.4 ms and stay low.
- [ ] Bootloader entry (Katapult installed): `fan 0 50%`, then
  `$DEVICE --serial $DEV bootloader`: PB9 low before the reset (then the pin
  is in its reset state under Katapult).
- [ ] General-purpose-timer image (`PB5:TIM3_CH2` plus a second pin; TIM4 is refused since ksk-8syf): the same duty table (hardware).
- [ ] Not yet run: boot log lines, bootloader entry, general-purpose-timer image. Since the
  fix round the terminal paths (panic, HardFault, bootloader entry) also
  return each hardware-PWM fan pin to a plain GPIO output
  (`hal::force_safe_terminal`): in the bootloader-entry check, PB9 is low
  before the reset as before.
- [ ] Note for the observer: the fan timers are not frozen under a halted
  debugger, so a hardware-PWM fan keeps its duty while the core is halted
  (a software-PWM fan stops at its last level).

### 174b. Boot pulse: driven or hi-Z, and when (fix round, OPEN)

Equipment as #174, plus a fourth analyser channel on EXP1 pin 7 (NRST) if
possible, and a 10 kOhm resistor. Image
`fw/target/hwpwm/skr-testfans-marker.elf`
(`--set test-pwm-outputs=PB9:TIM17_CH1,PB8 --set boot-marker=PB5`): PB5 rises
at the firmware's first statement, falls once `safe_outputs_early` has
driven every power output and test fan inactive, rises after
`embassy_stm32::init`, falls after the power outputs are held, rises after
the fan timers are set up and stays high.

- [ ] Capture PB8 (D0), PB9 (D1), PB5 (D2), NRST (D3) from 1 s before
  `probe-rs reset` to 3 s after; three resets with at least 1 s between.
  Expected if the high level is pre-firmware: PB8/PB9 fall within a few us
  after PB5's first rise (between its first rise and first fall), and PB5's
  first rise is ~0.5 s after NRST rises (Katapult's wait).
- [ ] The same with 10 kOhm from PB8 to GND (PB9 left as is): if PB8's
  high phase disappears and PB9's remains, the high level was a hi-Z pin
  read by the analyser, not a driven output; if both remain, something
  drives the pins before the firmware runs (Katapult build options: its
  "GPIO pins to set at startup").
- [ ] The same capture with `skr.elf` and the marker image's PB5 as the
  only reference, to repeat the "no high phase" observation.
- [ ] Identify on the test-fan images now reports a build hash different
  from `skr.elf`'s and from each other's (`--set test-pwm-outputs` enters it).
