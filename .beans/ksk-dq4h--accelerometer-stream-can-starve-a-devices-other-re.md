---
# ksk-dq4h
title: Accelerometer stream can starve a device's other reports on a slow CAN link (ksk-qrcv delta review D1 to D4)
status: completed
type: bug
priority: normal
created_at: 2026-12-07T04:34:49Z
updated_at: 2026-12-07T05:47:57Z
parent: ksk-2xzs
---

Delta review of ksk-qrcv (kiseki-docs/reviews/ksk-qrcv-delta-review.md): D1 (should-fix) when the CAN link drains slower than the stream's share the stream takes every freed outbox slot, so the device's thermal reports, Credits and non-latching faults wait for the whole stream; D2 the firmware's CAN path holds one more datagram than the simulator models; D3 the bus-share interval rounds towards sending more; D4 the host assembler splices a new stream onto an old one past half the index space.

- [x] D1 reproduced on the simulated CAN link (thermal reports, credits, non-latching faults)
- [x] D1 fixed: the stream holds at most one batch in a bounded outbox
- [x] D1 tests: thermal report gap, heater held through a 120 s stream, supervision during a stream, no underrun, fault bound, loss counted
- [x] D2 simulator models the CAN path's held datagram; bound computed from fw/
- [x] D3 bus-share interval rounds up
- [x] D4 stream id on the wire, exact new-stream detection
- [x] docs: section 13, protocol.md, config.md, status, slice 5 notes
- [x] handoff docs/handoff/ksk-qrcv-delta.md

## Summary of Changes

- D1: `Outbox::grant_stream` (fw-core; not in any vtable), granted by a bounded outbox only while nothing is queued (`STREAM_QUEUED_MAX` 0); the firmware's `ChannelOutbox` and the simulator's outbox implement it; `flush_accel_batches` publishes through it; a refused batch waits and is not counted in `tx_dropped`. On the simulated CAN link with the path slower than the stream: thermal report gap 252 ms (was 8.7 s / 61 s over 120 s), `HeaterDeadline` record 8.6 / 14.3 ms (was 25 / 44 ms), Credits not starved (was a 2.85 s gap and a probe), at most 30 stream frames ahead of a fault (was 60 in the model, 70 on the firmware path), a hotend held through a 120 s stream and its supervision reacting as without a stream. Found: while a stream fills its CAN path that device's clock model is too poor and every queued move on the machine is refused (before and after the fix): documented; accepted by the user on 2026-12-06 (ksk-52un).
- Review fix round: the supervision test compares each fault with the same rig without a stream (same rule, at most 50 ms later) and fails with the stream check removed. Credits, worst case: 11 with an 838 ms longest gap at 500 kbit/s (67 and 52 ms without a stream); no probe, no underrun.
- D2: the simulator's CAN drain holds two datagrams outside the queue as the firmware's `tx_loop` does (`CAN_PATH_HELD`); bound computed from `fw/`: 3 batches, 30 frames.
- D3: `accel_batch_min_us` and `batch_min_ticks` round up.
- D4: host-chosen stream id in `AccelStream` and every `AccelBatch` (tick as four raw bytes, batch still 64 B worst); the assembler never splices another stream (`OtherStream` refusal new); `SCHEMA_HASH` changed.
- Config warns for a CAN stream above 25 % of its bus (1600 Hz at 1 Mbit/s is the rate known to fit).
- Tests: `kiseki-host/tests/accel_can_share.rs`, `kiseki-machine/tests/accel_share.rs` (two on the slow list), fw-core, host, proto and config unit tests; `SimOptions::tx_can`.
- Docs: proposal 13 (13.1, 13.2, 13.3, 13.4), `docs/protocol.md`, `docs/dev/03-wire-protocol.md`, `docs/config.md`, `docs/development.md` slow tests, `docs/dev/12-status.md`, handoff `docs/handoff/ksk-qrcv-delta.md`.
- EBB36 images without the sensor: +8 B text each (the new `SCHEMA_HASH` value; D1 to D3 cost nothing).
