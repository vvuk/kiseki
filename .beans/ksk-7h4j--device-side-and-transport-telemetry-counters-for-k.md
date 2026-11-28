---
# ksk-7h4j
title: Device-side and transport telemetry counters for kiseki-monitor
status: todo
type: feature
created_at: 2026-11-28T09:11:31Z
updated_at: 2026-11-28T09:11:31Z
---

Follow-up of ksk-5pdk (docs/monitor.md, 'Not covered').

- Device-side counters (wire change, SCHEMA_HASH): motion tick time vs budget, tick overruns, step-slot use per tick, CAN ISR latency, main-loop headroom, device-seen queue underruns. A low-rate topic or a status request the tap reads.
- Transport counters below the hub: SerialLinkStats (CRC, COBS, overflow, tx timeouts) and CanLinkStats (loss, duplicates, malformed, foreign) are owned by the split link halves inside the hub threads; add a shared stats handle from SplitLink and copy it into the snapshot's devices[].link.
- Related: ksk-xuez (CAN link counters on the wire).
- Add the fields to kiseki-telemetry (additive, no FORMAT change) and to the TUI links panel.

## Todo
- [ ] wire design for device counters (docs/protocol.md)
- [ ] firmware counters (fw-core, both chip families)
- [ ] SplitLink stats handle; tap fields
- [ ] TUI and web panels
