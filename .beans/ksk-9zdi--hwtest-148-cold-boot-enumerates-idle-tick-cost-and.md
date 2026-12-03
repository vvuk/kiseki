---
# ksk-9zdi
title: "hwtest 148: Cold boot enumerates; idle tick cost and typical value (ksk-2823)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 148 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 148" or "#148" mean this bean).

Implementation: ksk-2823, ksk-sta8

- [ ] **Closes:** ksk-2823 (idle cost), ksk-sta8 (re-run of #17).
- **Equipment:** USB to the host; debug probe for the defmt log (optional
  for (a)); logic analyser for (d) (#13 setup). Nothing configured: no
  printer config, motor power (VM) off except for (d).
- **Build:** the default release build, opt-level 2 (user decision
  2026-11-28); figures from an `"s"` or level-3 build are not comparable.
- **Do:** (a) power the board off, flash the default image
  (`cargo build-fw btt-skr-mini-e3-v3.0 --board`, Katapult as in #17, or
  `probe-rs run --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32`),
  power on cold; `$DEVICE --serial $DEV identify`. (b) leave it idle 30 s
  with the log attached. (c) with the probe attached, halt and resume the
  core 10 times (`probe-rs attach ...`, Ctrl-C / reattach, or a debugger
  breakpoint in `SysTick`), then `$DEVICE --serial $DEV identify` again.
  (d) re-run #13 (pulse widths, DIR setup) on this build.
- **Expected:** (a) the board enumerates within a few seconds and
  `identify` answers with no `fault reported: ... TickOverrun` line; status
  LED not in the triple-flash pattern. (b) boot log
  `flash: FLASH_ACR ... (latency 2, prefetch true, I-cache true, I-cache
  reset false)`; every 10 s `motion tick cost max N typical T device ticks
  (period 400), max entry lateness ..., longest Device::handle ...` with N
  well below 350 (the guard's per-tick budget) and T the idle cost:
  record both in ksk-2823. (c) no trip (TIM2 is frozen in a debug halt;
  pending SysTick is not a criterion) and N not inflated by the halts.
  (d) #13's pulse-width and setup figures hold (they are timed on TIM2, not
  by instruction count).
- **Profile (optional):** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`
  logs every 10 s each phase's max and typical cost (`tick-profile entry:`,
  `pins`, `motion`, `groups`, `reports`, `chore`, `stats`; since ksk-2v2n,
  the per-housekeeping-item costs are in the always-on `tick split` line,
  #151); record them in ksk-2823.
- **Stack (optional):** record the `SysTick` frame from the disassembly
  (`fw/README.md` "Stack"); once ksk-jtlj adds a high-water readout,
  record it here.
