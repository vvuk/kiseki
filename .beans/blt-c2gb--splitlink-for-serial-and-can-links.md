---
# blt-c2gb
title: SplitLink for serial and CAN links
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-12-02T12:00:00Z
---

relay::Hub needs kiseki_link::SplitLink (separate send/receive halves). Only MemLink implements it. Implement for SerialLink (serialport try_clone) and CanLink (SocketCAN socket clone or a shared framer) so the relayed stop path works on real links.


Requirement from review (2026-11-26): the hub writes stops to targets one after another under each link's send lock; on real links a slow or blocked write (serial send can block up to its timeout) must not delay the stop to other links. Stop writes need to be bounded and non-blocking per link (e.g. a dedicated writer per link with a priority slot for stops).


## Plan (2026-11-26)

- [x] kiseki-link: SplitLink for SerialLink (dup'd fd, non-blocking bounded writes) and CanLink (SplitCanIo; SocketCAN shared socket, MemCan halves)
- [x] relay: per-link priority queue + per-link writer thread; stops never behind more than one in-flight message; reader never blocks on writes
- [x] reader-side receive timestamps for clock samples (Client::clock_sample / request_timed)
- [x] e2e tests over pty serial links (clean, lost stop, sensor link dies, sensor silent, motor link stalls) and vcan (opt-in; no vcan here)
- [x] stalled-link vs healthy-link latency test
- [x] kiseki-cli home subcommand (serial or CAN sensor, serial motors), sync-toggle for blt-yumy
- [x] docs, hardware-test-queue entries 32-34
- [ ] hardware check: see hwtest 32 (latency), #33 (unplug)
- [ ] vcan run of tests/triggered_links.rs (needs an interface; see docs/development.md)


## Summary of Changes (code complete; hardware check pending)

- kiseki-link: one link shape for the host: every link implements `SplitLink` (`LinkTx`/`LinkRx`). `SerialLink` = `SerialTx` + `SerialRx` on two descriptors of one port, port in O_NONBLOCK (nix 0.26 fcntl), sends bounded by `write_timeout` (default 1 s, `WriteTimeout { written }`), no tcdrain; `SerialLink::new` now takes a `TTYPort` and is fallible. `CanLink` splits over `SplitCanIo` (new `CanFrameTx`/`CanFrameRx`; SocketCAN shares an `Arc<CanSocket>`, ENOBUFS = queue full; `MemCan` -> `MemCanTx`/`MemCanRx`). `BlockingLink::recv_timeout_at` (provided). no_std `Link`, CAN and COBS codecs unchanged. No wire change.
- relay::Hub: per link a reader thread and a priority writer thread; relay only posts prebuilt stop/alive to a bounded deduplicated per-link queue (8); whoever takes the link's send lock (priority writer or client send) writes queued priority messages first. A stop waits behind at most the one in-flight message on its own link, never behind another link. `RelayRecord` now has `queued` and per-target `written` (`sent()`); `link_stats`; `HubConfig::rt_priority` (blt-nwdg).
- Client: `request_timed`, `clock_sample` (send instant just before the write, receive instant from the hub reader); `Device::sync_clock` uses it.
- trigger: link error at disarm counts as unreachable; fixed read-back for `AlreadyTriggered` after an earlier move (compared against the old stream's stream_ticks -> PositionMismatch).
- Tests: relay unit tests (blocked link vs healthy; at most one bulk message ahead; RT degrades); tests/triggered_links.rs over ptys (clean, latency distribution, lost stop, sensor link dies, sensor silent, stalled motor link vs healthy, already triggered after a move, clock stamps), vcan variants opt-in (no vcan here: not run). Idle 20x: triggered 20/0, triggered_links 20/0. Under a cargo build loop 20x: triggered 20/0, triggered_links 16/4 (all 4 the clock-stamp median assertion; changed to the minimum RTT, then 20/0).
- Measured over ptys: stop latency min 0.09 / median 0.21 / max 0.33 ms, host relay 0.03 / 0.04 / 0.12 ms; stalled-link test: healthy stop 0.07-0.16 ms vs clean 0.09-0.28 ms, stalled writer blocked ~0.6 s.
- kiseki-cli: `home` (serial or CAN sensor, serial motors) and `sync-toggle` (blt-yumy). Docs: triggered-stops "Relay over real links", protocol Link, host-architecture "Link threads", decisions (PROPOSED), development, hardware-test-queue #32-34 (#25 superseded).
- Follow-ups: blt-7qsc, blt-3dhw, blt-vusd; bug found by proptest: blt-neuy.


## Review fixes (2026-11-27)

- SocketCAN socket non-blocking (zero-timeout receive never waits; timed receive waits only in poll); full TX queue retried every 0.1 ms instead of yield-spinning. Tests: canlink fake-I/O unit test, relay hub-drop test with a cut-off CAN message, opt-in vcan tests (not run: no vcan).
- Guard::stop_members queues the stop on every motor link's priority path (Hub::post_stop) before any blocking request; drain abandons the queue after the first failed write. Guard time <= 3 write timeouts + request timeout per involved device. Test pty_error_path_stops_the_healthy_device_promptly (fails with the old guard: A stopped at 1.2 s instead of 0.8 s).
- Priority queue: stops strictly ahead of alives (front, purge own alive, evict oldest alive, dropped only behind 8 stops). Test with the reviewer's 12-route scenario.
- Clock send instant via BlockingLink::send_at, inside the hub send lock right before the write.
- Reader->client inbox bounded at 1024, oldest dropped (HubLink::dropped).
- Dead reader/writer thread or poisoned lock marks the link failed (Hub::link_failed); client sends/receives error.
- blt-neuy corrected (test assumption, not code); follow-ups blt-tb27, blt-nf8k.
- Checks: workspace tests 2x 231/0; triggered.rs 15/0 idle, 15/0 load; triggered_links.rs 15/0 idle, 15/0 load.



## Summary of Changes (stale-beans audit 2026-11-30)

SplitLink for serial and CAN, per-link priority writers, relay tests over ptys are built (see summary above). Hardware checks owed: #32 (relayed stop latency on real links), #33 (sensor unplugged). The opt-in vcan variants of tests/triggered_links.rs still need a vcan interface (docs/development.md); not tracked by a hardware-queue number.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 032 (ksk-w2qu, todo)
- hwtest 033 (ksk-vqjl, todo)
