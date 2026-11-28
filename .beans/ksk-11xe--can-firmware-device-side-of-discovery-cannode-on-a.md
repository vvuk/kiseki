---
# ksk-11xe
title: 'CAN firmware: device side of discovery (CanNode) on a real CAN peripheral'
status: in-progress
type: task
priority: normal
created_at: 2026-11-27T07:57:37Z
updated_at: 2026-11-28T00:35:07Z
---

When CAN firmware exists (blt-1x5e): feed every received frame to kiseki_fw_core::can_node::CanNode, send its reply frames, call Device::host_link_lost on forget, send only via CanNode::frames (silent without a node id), derive the discovery key from the 96-bit UID (kiseki_proto::identity::discovery_key). Accept filters must pass 0x7E0 and the node's host id. Hardware test: docs/hardware-test-queue.md #45.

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
