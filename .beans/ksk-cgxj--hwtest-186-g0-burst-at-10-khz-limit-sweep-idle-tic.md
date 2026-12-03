---
# ksk-cgxj
title: "hwtest 186: G0 burst at 10 kHz: limit, sweep, idle tick (ksk-afus; user decision 2026-11-30)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 186 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 186" or "#186" mean this bean).

Implementation: ksk-afus
Open issue: ksk-dphk (the recorded result failed part of this test).

- [ ] **Closes:** the PROPOSED G0 burst limits at 10 kHz (decisions row
  "G0 burst limit at 10 kHz"; SKR 14, EBB36 25) and the 10 kHz housekeeping
  numbers (row "Housekeeping in a 10 kHz G0 burst image"). The G0 burst
  motion tick is 10 kHz (800 device ticks, guard budget 700) since
  2026-11-30; nothing has run on hardware at that rate.
- **Equipment:** SKR Mini E3 V3.0 on USB, J-Link for resets, drivers held
  off by the bench images (no motor, heater or fan driven). Bench images
  only, then the normal image at the end.
- **Do** (in `fw/` of the commit under test; `$DEVICE` =
  `target/release/kiseki-device` of the same commit, built with
  `cargo build --release -p kiseki-device`, run from the repo root):

  ```sh
  # (1) plain bench image: advertises the build's own limit (14 on the SKR)
  CARGO_TARGET_DIR=target-burst cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  # (2) sweep bench image advertising 25 (own build hash)
  CARGO_TARGET_DIR=target-burstsweep cargo build-fw btt-skr-mini-e3-v3.0 --board --set burst-limit=25 --features bench-stream
  # (3) idle tick statistics: normal image with tick-profile
  CARGO_TARGET_DIR=target-prof cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile

  # flash (1):
  $DEVICE --serial $DEV identify          # motion_tick_ticks 800, max_steps_per_tick 14, bench true
  $DEVICE --serial $DEV bench stream --profile all --seconds 20 | tee profile-all.txt
  # flash (2), reset, then the whole sweep; on a guard trip the CLI prints
  # the series not run and the exact command to continue with after a reset:
  $DEVICE --serial $DEV identify          # max_steps_per_tick 25
  $DEVICE --serial $DEV bench stream --profile s --seconds 10 | tee sweep.txt
  #   (after a trip: probe-rs reset --chip STM32G0B1RE, then the printed
  #    `bench stream --profile s ... --series ...` command, appending to sweep.txt)
  # one series alone, e.g. the four-motor ones:
  $DEVICE --serial $DEV bench stream --profile s --seconds 10 --series steady4 --series rev4
  # during the last passing steady4 run, in a second shell for 30 s:
  #   for i in $(seq 300); do $DEVICE --serial $DEV identify >/dev/null || echo FAIL; done
  # flash (3), reset, attach for 75 s (first 10 s window and six later ones):
  probe-rs attach --chip STM32G0B1RE target-prof/thumbv6m-none-eabi/release/kiseki-fw-stm32 | tee idle.log
  #   write 0 to DEMCR and reset after the attach (fw/README.md)
  # end: flash the normal image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`), identify.
  ```

- **Pass:** image (1): profiles a, b, c (four motors reversing at 14
  steps per tick) and d with no fault, final positions bit-exact, `motion
  ticks lost` 0, guard not tripped, typical tick <= 700; for profile c at
  14 steps (4 motors) also record the longest tick, the count of ticks
  over the period (`over`) and the longest entry lateness: no `Late`
  (the longest tick may exceed 700 where it carries the thermal chore,
  see the predictions; it must not repeat 8 in a row or push a 64-tick
  window mean over 700); the idle tick's first-window spike recorded
  at about 800 (ksk-t4b7); the 300 identify requests all answered. Sweep (2): the verdicts per run as in #73 (now
  against 700 of 800).
- **Predictions** (device ticks, the fitted model WITHOUT its margin;
  predictions, not acceptance figures): steady sweep typical (all motors
  the same count, no DIR change) `190 + 42 k + 8 N`: one motor 232 + 8 N
  (25: 432), two 274 + 8 N (25: 474), three 316 + 8 N (25: 516), four 358
  + 8 N (25: 558): **every series passes up to 25**; reversing four at 25
  about 568 (+ `dir`). Profile c at 14 on image (1): about 480. Idle: the
  same device-tick costs as at 20 kHz, so steady-state maximum about 255
  of 800 (thermal chore) and a one-time spike of about 400 of 800 in the
  first 10 s after reset (ksk-t4b7). With the margin the model gives four
  motors at 14 = 593 (the advertised limit's bound, 600): a typical
  (running-mean) tick. The tick that carries the thermal chore adds about
  190 device ticks over the typical idle tick (idle max 255 against
  typical 63, #73), so profile c at 14 is expected to show a longest tick
  of about 750-785, above the 700 budget and close to the 800 period, and
  #73's isolated tick-max spikes (200-270 above the mean) can push it
  over. That is not a fault: the guard needs 8 overruns in a row or a
  64-tick window mean over 700, and `Late` needs 3 overrunning ticks in a
  row; the thermal chore runs once in eight ticks.
- **Then:** refit `G0_BURST_COST` from the 10 kHz table (#73's procedure;
  `dir` from the reversing row now that it should pass) and set the
  advertised limits (decisions row) from the measured highest clean passes.
- **Output to keep:** `profile-all.txt`, `sweep.txt` (every continuation),
  `idle.log`, the `identify` outputs, image paths and the `burst-limit`.

- **Result 2026-12-01 (bench run on `main` 3ae2e1b1; full report with tables:
  `~/.cache/kiseki-bench-checkpoint/RESULTS-bench186-2026-12-01.md`; the
  sweep, idle and profile parts ran, the 300 identify requests did not;
  nothing checked off):**
  - Image (1), profiles a, b, d: no fault, bit-exact, typical 140-148, 205-315, 134-141,
    no overrunning tick. Profile c (4 motors x 14, reversing): typical 460-483 (prediction
    about 480) but **18 motion ticks lost, 2101 ticks over the period, longest tick 1738,
    entry lateness from own overrun 970**; guard not tripped, no `Late`, bit-exact. Fails the
    "no lost ticks / longest tick" criterion; the longest ticks are segment-start ticks (fast
    path 1637; usb-handle and segment-request lock holds about 5465). FAILED.
  - Sweep (image 2, advertises 25): steady 1, 2, 3 and 4 motors all clean to 25 (typical
    at 25: 433, 473, 511, 552; longest 624, 658, 713, 739; 0 over). Reversing 4: highest
    clean pass 7; 8 passed on retry only (first run longest 1513, 1 tick lost); 15 failed
    twice (1 and 3 ticks lost, longest 1720, 1724). Fits (device ticks): steady slope 7.7-8.0
    per step, intercepts 234.6, 280.9, 313.0, 357.5 for 1-4 motors (the fitted model's margin
    is 14, 52, 92, 129 ticks above the measurements at k=1..4); reversing 4 intercept 374.3.
  - Idle (tick-profile image): steady max 255-256 of 800; boot-window spike 394 (m-intake
    252) AND the second window 402; both then gone. Not confined to the first window.
  - Not done: the 300 concurrent `identify` requests (the CLI opens the port exclusively,
    "Device or resource busy"; 0 of 300 reached the device). Normal image restored,
    identifies (800, 14, bench false).
  - Diagnosis and fix (ksk-dphk, 2026-12-01, simulator and host only): the long ticks are
    ticks with two samples per motor across the reversal; the single burst buffer emitted
    the whole buffer at each reversing motor (five bursts of 14 for four motors), and the
    due rule read `now` after the intake, so the start phase decided whether samples doubled
    up. Now at most two bursts per tick and samples due on the tick's scheduled time; SKR
    limit 12. Re-run as #188 and #189.
