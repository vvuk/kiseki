---
# ksk-fnt6
title: Device-side report of every serious fault since boot
status: todo
type: feature
created_at: 2026-12-01T20:51:41Z
updated_at: 2026-12-01T20:51:41Z
---

The device latches only its first StopMotion-or-worse fault; later faults are fault records published as they are raised. A record published while no host is connected (or before the host's identify drain) never reaches the next host, so a serious fault behind a HostLost latch can be missed at bring-up (daemon2 delta review finding 3). The daemon latches on every non-HostLost fault it does see at bring-up (latched + records reaching it), and writes the latch file as each is cleared.

Wanted: a device-side 'worst fault since boot' (or 'faults since last ClearFault') report, readable without clearing, so the host sees every serious fault at bring-up and can persist it before clearing (also closes the clear->persist window). Wire change: changes SCHEMA_HASH; not PROTOCOL_VERSION.

- [ ] design the record (worst severity + code + count, or a small ring)
- [ ] fw-core: keep it across HostLost, clear on ClearFault
- [ ] host: read at bring-up before clear_fault; daemon latches on it
