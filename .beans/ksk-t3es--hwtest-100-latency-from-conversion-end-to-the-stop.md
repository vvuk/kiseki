---
# ksk-t3es
title: "hwtest 100: Latency from conversion end to the stop"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 100 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 100" or "#100" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the firmware share of the latency budget (about 1.95 ms,
  `docs/eddy-probe.md`), the 0.5 ms task-latency estimate.
- **Do:** spare pin toggled in a debug build when `eddy_probe_sample` pushes, and
  analyser on SDA (end of the LSB byte) and on the Z STEP pin during an
  armed approach.
- **Expected:** last STEP pulse at most 2 ms after the LSB read of the
  first sample past the threshold, and that read at most 1.5 ms after
  UNREADCONV was set (STATUS poll times).
