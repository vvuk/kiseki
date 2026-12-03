---
# ksk-n78j
title: "hwtest 166: Transmit back-pressure and session end on hardware (ksk-t9n3 review round 4)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 166 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 166" or "#166" mean this bean).

Implementation: ksk-t9n3

- [ ] **Closes:** the session-bounded wait for a transmit slot
  (`docs/protocol.md` "Transmit queue and reply matching") and the
  simulator's drain-rate assumption (`SimTx::FIRMWARE`, one datagram per
  motion tick, a model, not a measurement).
- **Equipment:** SKR Mini E3 V3.0 (USB, debug probe for the log); EBB36
  V1.2 over CAN (no CAN drain model exists).
- **Do:** (1) USB: start `bench stream --profile b`, then close the port
  without reading (kill the cli with SIGKILL while it streams) and
  reopen: `identify` answers with no stale reply, the log shows the new
  session at once and motion stopped (not after the host-loss timeout).
  Unplug mid-stream: same. (2) CAN: a four-motor stream on the EBB36 at
  its queue depth; `tx dropped` and replies lost in the report; then a
  host restart (node id forgotten and reassigned) mid-stream.
- **Expected:** no reply lost on either link; a closed or unplugged USB
  session stops motion within a tick of the session's end; no reply of
  the old session reaches the new one; CAN discovery and ASSIGN work
  while the queue is full. Results: (pending hardware run).
