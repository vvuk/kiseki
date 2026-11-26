---
# blt-0gfc
title: Per-link message size limits
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:11:00Z
parent: blt-dxq9
---

CAN framing caps messages at 255 bytes; USB should not be held to that. Proposed: max message size is a property of the link, reported at Identify, and the host sizes batches per link. Awaiting user decision.

- [x] User confirms
- [x] Expose limit via Link trait / Identify
- [x] Host respects per-link limit

## Summary of Changes

- Removed the global `bullet_proto::MAX_MESSAGE`. Added `MIN_LINK_MESSAGE` = 64, the size every link and device must accept; a test shows every fixed-size message fits in it at its worst case.
- The link's limit is `Link::mtu()` (CAN framing: 255, from `bullet_link::can::MAX_MESSAGE`; the CAN reassembler buffer stays sized by the CAN link type). fw-core gets `Config::max_message` from the board's link and reports it in `Capabilities::max_message`. fw-core has no global buffers; the board's `Outbox` and receive buffers are sized by its link.
- The sim sizes its buffers from `link.mtu()`. The host `Client` sizes its rx buffer from the link MTU and, after `identify`, sends at most `min(link MTU, device max_message)` (`Client::max_message()`); a larger message gives `HostError::TooLarge`. The e2e test checks this on CAN.
- There is no host batching yet. `Client::max_message()` is the hook for it.
