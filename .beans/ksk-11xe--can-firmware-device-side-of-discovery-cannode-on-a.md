---
# ksk-11xe
title: 'CAN firmware: device side of discovery (CanNode) on a real CAN peripheral'
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:57:37Z
updated_at: 2026-12-02T12:00:00Z
---

When CAN firmware exists (blt-1x5e): feed every received frame to kiseki_fw_core::can_node::CanNode, send its reply frames, call Device::host_link_lost on forget, send only via CanNode::frames (silent without a node id), derive the discovery key from the 96-bit UID (kiseki_proto::identity::discovery_key). Accept filters must pass 0x7E0 and the node's host id. Hardware test: hwtest 45.

Update 2026-11-27: `CanNode::new(key, nonce)` needs a per-boot random
32-bit nonce from real entropy (ADC noise, uninitialised timer jitter;
the G0B1 has no RNG): two clone boards with identical UIDs are told apart
only by it (twin check). On `CanRx::read_identity` feed
`can_node::identify_request()` to `Device::handle` and send the reply with
`CanNode::identity_frames`. Accept filters: 0x7E0 and the node's host id.

Update 2026-11-27 (round 3), supersedes the note above: never feed
discovery frames to `Device::handle` (that would count as host traffic and
keep a dead host's devices alive). At boot
`node.set_identity(&buf[..can_node::identity_reply(&device.identity(), &mut buf)])`;
per frame `node.on_frame(&f, device.host_active())`; on `read_identity`
send `node.identity_frames()`. Duties (docs/protocol.md "CAN firmware
duties"): answer within 1 ms; FDCAN transmit queue in priority mode
(TFQM = 1), never FIFO; rate-limit READ_ID; drop the outbox while
unassigned; nonce mixed from several entropy sources (ADC noise, timer
jitter, uninitialised RAM), never the UID alone (the G0B1 has no RNG);
accept filters 0x7E0 and the node's host id; bit rate KISEKI_CAN_BITRATE.

## Progress 2026-11-27 (branch canfw)

Implemented as the round-3 update says, in kiseki_fw_core::can_port::CanPort
(firmware fw/kiseki-fw-stm32/src/can_link.rs and the simulator's CAN device
both use it): identity set at boot from Device::identity(); on_frame with
Device::host_active(); identity frames on READ_ID, rate-limited (ignored while
a reply is pending); silent and outbox dropped while unassigned; discovery
never reaches Device::handle; forgotten node id -> host_link_lost; reply queued
at once, behind at most one node frame (1 ms duty by construction, unmeasured).
Queue mode TFQM = 1 with one frame in flight (same-id buffers would leave in
buffer-index order). Key from the 96-bit UID; nonce from ADC noise (temperature,
VREFINT), TIM16 captures of LSI vs the crystal clock, device tick and UID,
mixed by kiseki_fw_support::entropy; no uninitialised RAM (needs unsafe).
Accept filters 0x7E0 + node host id. Not run on hardware: tests 75-87
(#76 first identify, #79 nonce quality, #78/#50 two boards).



### Fix round 2026-11-27 (review REVIEW-canfw.md)
- 1 Mbit/s sample point 75 % (1+5+2, SJW 2, 9803 ppm); per-rate CiA 301 rule (75/80/87.5 %); README ip-link line sets sample-point.
- Twin claim corrected (equal key + nonce are indistinguishable; bean ksk-49sm measures the entropy).
- RX: embassy buffered FDCAN, ISR (P1, below SysTick) drains into 64 frames; rx_lost + rx_gaps counted.
- ASSIGN of another id while assigned = forgotten then assigned (fw-core + sim tests); stale held datagram dropped by a session generation.
- Dead-link test feeds discovery traffic; TX poll every frame time while error active; cancel waits for TXBRP to clear.
- Katapult assumed on every board (user 2026-11-27): board files katapult (G0B1 0x2000, F4 0x8000, H723 0x20000), hashes re-pinned; kiseki-cli bootloader over CAN; hardware tests 88/89; heating gated on #45 everywhere.
- Still owed: hardware tests 75-89.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 050 (ksk-9xbc, todo)
- hwtest 075 (ksk-zqxa, todo)
- hwtest 077 (ksk-v15q, todo)
- hwtest 078 (ksk-a7md, todo)
- hwtest 079 (ksk-f3gb, todo)
- hwtest 080 (ksk-fdev, todo)
- hwtest 081 (ksk-xp3e, todo)
- hwtest 082 (ksk-oef8, todo)
- hwtest 083 (ksk-wpnl, todo)
- hwtest 084 (ksk-jy7w, todo)
- hwtest 086 (ksk-yov4, todo)
- hwtest 087 (ksk-tuhp, todo)
- hwtest 088 (ksk-3gvg, todo)
- hwtest 089 (ksk-ficf, todo)
