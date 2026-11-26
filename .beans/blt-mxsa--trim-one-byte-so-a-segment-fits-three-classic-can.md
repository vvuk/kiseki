---
# blt-mxsa
title: Trim one byte so a segment fits three classic CAN frames
status: draft
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

Adding the 1-byte message sequence to CAN START frames pushed the average from 3.01 to 3.73 frames per segment (19.65-byte average message incl. 3-byte header). Proposed: shave a byte from the segment message or header to get back to 3. Awaiting user decision.

- [ ] User confirms
- [ ] Find the byte (header seq vs. framing mseq overlap, field packing)
- [ ] Re-measure frames per segment
