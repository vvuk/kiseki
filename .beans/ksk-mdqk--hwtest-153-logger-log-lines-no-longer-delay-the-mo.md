---
# ksk-mdqk
title: "hwtest 153: Logger: log lines no longer delay the motion interrupt (ksk-z0tu)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 153 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 153" or "#153" mean this bean).

Implementation: ksk-z0tu

- [ ] **Closes:** ksk-z0tu (hardware check).
- **Equipment:** USB to the host; debug probe attached; for (c) as #150
  (VM on, four drivers configured).
- **Build:** the default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
- **Do:** (a) probe attached: `cd fw && cargo run --release`, then
  `$DEVICE --serial $DEV identify`, idle 60 s with the log attached. (b)
  probe detached: flash, unplug the probe's SWD cable (or stop
  `probe-rs`), leave the board idle 60 s, then reattach
  (`probe-rs attach --chip STM32G0B1RE fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32`)
  and read the next 10 s lines (the max is held since the last line, so
  the first line after reattaching covers part of the detached time; read
  two). (c) probe attached: #150's stream of four motors at their step
  limit for 30 s with the host polling.
- **Expected:** every `max entry lateness L device ticks (site S)` line
  has L below one motion tick (400 device ticks, 50 us, at 20 kHz; 800, 100 us, on a G0 burst image) in (a), (b) and (c); site `log`
  is no longer the worst (before ksk-z0tu: 2897 at `log`). `log lines
  dropped` stays 0 in (a) and (c) unless the host read slowly; in (b) the
  lines written while nobody read are dropped and reported once by an
  `N log lines dropped (T since boot)` line after reattaching. Record L,
  S and the holds in ksk-z0tu.
- **Notes:** the logger masks interrupts for about 50 instructions per
  call (ownership and counters only); L above 400 here means another
  site, which S names.
- **Observed** (2026-11-28, first logger commit, SKR Mini, idle, probe
  attached; (a) only): max entry lateness 45-53 device ticks (was 2897
  at `log`), tick typical 62 max 199, `log lines dropped` 0, probe-rs
  decodes normally. (b) and (c) still owed.
