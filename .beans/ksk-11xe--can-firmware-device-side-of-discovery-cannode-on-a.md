---
# ksk-11xe
title: 'CAN firmware: device side of discovery (CanNode) on a real CAN peripheral'
status: todo
type: task
created_at: 2026-11-27T07:57:37Z
updated_at: 2026-11-27T07:57:37Z
---

When CAN firmware exists (blt-1x5e): feed every received frame to kiseki_fw_core::can_node::CanNode, send its reply frames, call Device::host_link_lost on forget, send only via CanNode::frames (silent without a node id), derive the discovery key from the 96-bit UID (kiseki_proto::identity::discovery_key). Accept filters must pass 0x7E0 and the node's host id. Hardware test: docs/hardware-test-queue.md #45.

Update 2026-11-27: `CanNode::new(key, nonce)` needs a per-boot random
32-bit nonce from real entropy (ADC noise, uninitialised timer jitter;
the G0B1 has no RNG): two clone boards with identical UIDs are told apart
only by it (twin check). On `CanRx::read_identity` feed
`can_node::identify_request()` to `Device::handle` and send the reply with
`CanNode::identity_frames`. Accept filters: 0x7E0 and the node's host id.
