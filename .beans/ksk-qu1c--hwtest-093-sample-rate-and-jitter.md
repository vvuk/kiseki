---
# ksk-qu1c
title: "hwtest 093: Sample rate and jitter"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 93 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 93" or "#93" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the poll loop (1 ms) and the sample ticks.
- **Do:** stream with decimate 1 for 10 s at 250 samples/s (RCOUNT 2999,
  12 MHz) with the machine idle, then while USB is busy (status polls,
  a moving axis).
- **Expected:** 250 ± 1 samples/s, none dropped (batch bound 15 ms = 266/s), no error readings;
  intervals between sample ticks 4.0 ms ± 1 ms (poll quantisation; ± 2 ms
  at 100 kHz), never above 6 ms (8 ms at 100 kHz); STATUS polls 1 ms
  apart on the analyser (2 ms at 100 kHz with a 10 µs bit, each poll with
  data about 1.4 ms long; with the slow-rise SCL period measured in 195,
  about 16 µs, a poll is about 2.4 ms and the poll rule spaces STATUS
  reads by the poll plus 0.5 ms, about 2.9 ms, ksk-yr89; sample intervals
  then up to about 8 ms). Without the analyser: the standalone `machine "eddy-probe"` printed
  the device's poll timing (`kiseki/eddy-probe/stats`): longest interval
  between polls at most max(2 ms, poll + 0.5 ms) + 0.5 ms task latency.
  No replacement yet: `kiseki-cli eddy status` does not print the poll
  timing, so without the analyser this figure cannot be read through the
  current binaries.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
