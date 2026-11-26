---
# blt-mxsa
title: Trim one byte so a segment fits three classic CAN frames
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:10:43Z
parent: blt-dxq9
---

Adding the 1-byte message sequence to CAN START frames pushed the average from 3.01 to 3.73 frames per segment (19.65-byte average message incl. 3-byte header). Proposed: shave a byte from the segment message or header to get back to 3. Awaiting user decision.

- [x] User confirms
- [x] Find the byte (header seq vs. framing mseq overlap, field packing)
- [x] Re-measure frames per segment

## Summary of Changes

Two bytes trimmed from a mid-stream segment. The CAN framing is unchanged, so loss detection is too (can_prop untouched and passing).

1. The per-motor segment seq is now a wrapping u8 instead of a u16 varint (2-3 bytes for seq >= 128). A gap goes unseen only if 256 consecutive segments of one motor are lost. The host stops after queue_depth (<= 127) segments that never complete, so that cannot happen.
2. The `start: Option<Tick>` byte is gone. The stream position (start / middle / end) is now chosen by the endpoint key, which is sent anyway. This also carries the new end flag for free.

The CAN mseq and the postcard-rpc header seq were kept. They overlap in purpose but sit in different layers: the framing must detect loss on its own for every message type, and the header seq matches replies to requests.

Same method as before (300-segment e2e plan plus the final dwell, header included):
- avg EnqueueSegment message 17.65 bytes (was 19.65), 3.00 CAN frames/segment (was 3.73)
- the reply `Ok(EnqueueAck)` is now 6 bytes = 1 frame (was 2 frames, because of the u32 completed varint), so 4.00 frames/segment including the reply
- plus 0.126 Credit frames/segment (was 1)
The e2e test now asserts <= 3 frames/segment and 1 frame/ack.

## Correction (review)

The 17.65 B / 3.00 frames figures are averages for the synthetic e2e planner (±0.8 µstep/tick, 20..60 ticks), not guarantees. The worst-case mid-stream segment is 40 B (6 frames). A printer-like profile (10 kHz motion tick, up to ±38.4 µstep/tick, 10..200 ticks) averages 20.2 B and 3.88 frames, with a maximum of 21 B and 4 frames; see the `wire_size_realistic` test. A proposed encoding (duration-scaled fractional bits for all terms) would bring that profile to 17.2 B and 3.00 frames. It is recorded in blt-dhku and not implemented.
