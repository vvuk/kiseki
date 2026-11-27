---
# ksk-9j2i
title: 'Review fixes: abort homing, stale faults, faulted liveness, homing validation, explicit message keys (protocol 12)'
status: completed
type: task
priority: normal
created_at: 2026-11-27T06:47:06Z
updated_at: 2026-11-27T06:52:08Z
---

Should-fix items from the independent review of the machine layer and protocol 11: (1) abort interrupts homing, signal handler before bring-up, idle abort no-op, exit 130; (2) latched device fault from an earlier session reported/cleared at connect, recover() robust; (3) liveness while Faulted, recover wait services others; (4) homing plan validated before motion; (5)+(7) explicit hand-assigned 1-byte message keys with const uniqueness check, natural endpoint names restored, protocol 12; (6) host-loss limit cached in ticks; (8) endstop input index < 32 checked at connect, SIGKILL docs.

## Summary of Changes

- Protocol 12 (schema 0x847039bf35d41854): hand-assigned 1-byte message keys (`WireKey`) declared next to each endpoint/topic via `kiseki_endpoints!`/`kiseki_topics!`; const per-direction uniqueness check (`KEYS_UNIQUE`); own `Header` (same bytes as a Key1 VarHeader, wider keys rejected); schema hash over path + key + postcard-rpc schema key; schema file carries `id`. Zero wire cost. Natural names restored: `pin/toggle`, `group/join`, `group/alive`, `group/stopped`, `driver/info`.
- fw-core: host-loss limit cached in ticks (no 64-bit mul/div in SysTick).
- trigger::run: `TriggeredMove::abort` flag, `HostError::Aborted`; guard stops and disarms.
- Machine: homing aborts at any stage; abort cleared at operation start; latched faults reported and cleared at connect (`cleared_faults`); `recover()` checks devices when not Faulted; liveness-only service while Faulted and in recover's wait; homing plan validated before motion, later failures are `Homing` errors; endstop input < 32 checked at connect.
- CLI: signal handler before bring-up, exit 130 always, cleared-fault warnings.
- Tests: proto key/header tests, fw-core limit cache, host abort test, machine tests/review2.rs (7 tests).
- Docs: protocol, decisions (PROPOSED rows), host-architecture, triggered-stops, hardware tests 40/43, fw README.
