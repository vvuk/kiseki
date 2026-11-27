---
# blt-nwdg
title: 'Relay: real-time scheduling for hub reader threads'
status: completed
type: task
priority: low
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-27T00:37:11Z
---

relay::Hub readers are plain std threads. Give them SCHED_FIFO / pinned cores on the host so a busy host does not add milliseconds to the relayed stop. Optimisation; measure first on hardware.


## Summary of Changes

- `relay::HubConfig::rt_priority: Option<u8>` (default `None`): every hub reader and priority writer thread asks for `SCHED_FIFO` at that priority via the `thread-priority` crate (MIT). Best effort: without `CAP_SYS_NICE` / an rtprio limit the request fails (`OS(1)` here) and the thread runs normally; `Hub::rt_status()` lists the result per thread. Unit test `realtime_request_degrades_gracefully`.
- `bullet-cli home --rt-priority P` passes it through and prints refused requests.
- Not done: core pinning (blt-vusd). Benefit not measured: hardware-test-queue #32 runs under load with and without it.
