---
# ksk-fmdb
title: "hwtest 154: Logger: flood the log, drop report (ksk-z0tu)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 154 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 154" or "#154" mean this bean).

Implementation: ksk-z0tu

- [ ] **Closes:** ksk-z0tu (drop accounting on hardware).
- **Equipment:** USB to the host; debug probe attached. No printer
  config, VM off.
- **Build:** `CARGO_TARGET_DIR=target-flood cargo build-fw btt-skr-mini-e3-v3.0 --board --features log-flood-test`
  (ELF under `fw/target-flood/thumbv6m-none-eabi/release/`).
- **Do:** `cd fw && CARGO_TARGET_DIR=target-flood cargo run --release --features log-flood-test`;
  `$DEVICE --serial $DEV identify`; watch 30 s of the log.
- **Expected:** `log-flood-test: interrupt line N` about 400 times a
  second with no gaps while nothing else logs; every 10 s a burst of
  `log-flood-test: thread line i of a 200-line burst` after the
  statistics lines; whenever lines were lost (the ring full during the
  burst, or an interrupt line arriving while a thread line was being
  written) a line `N log lines dropped (T since boot)` follows the
  next line written, and the numbers in each burst plus the reported N
  account for every line (gaps in the `i` and interrupt sequence numbers
  sum to N, plus any report line that was itself dropped); T grows by
  each N; the lateness line's `log lines dropped`
  equals the latest T. No garbled or undecodable frame (probe-rs prints
  a decode error for a torn one). `max entry lateness` stays below 400,
  burst included. USB stays up (`identify` answers).
- **Notes:** the interrupt lines that land while a thread line is mid-way
  are dropped by design, so their sequence has gaps during a burst.
