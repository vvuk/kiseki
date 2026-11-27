---
# blt-neuy
title: 'CAN property test assumed loss before a fresh receiver''s first frame is detectable'
status: completed
type: task
priority: normal
created_at: 2026-11-27T00:58:12Z
updated_at: 2026-11-27T03:00:00Z
---

Found by proptest (tests/can_prop.rs `faults`), seed
`cc 107c138d0378884e60cd062307d486e931d528e9a0583c0e93d770d667be6349`:
ms = [[], []], ops = [Drop, Pass].

Corrected description (review 2026-11-27): not specific to empty
messages. A fresh `Reassembler` that is shown only the second of two
single-frame messages delivers it with `lost = false`: a fresh receiver has
no counter or `mseq` reference until its first frame, so loss before that
frame is undetectable by design. The code is right; the property test's
assumption ("any drop before the last kept frame must be reported") was
wrong.

## Summary of Changes

- `tests/can_prop.rs` `faults`: a loss must be reported only if a frame
  was dropped between the first and the last frame the receiver saw
  (leading and trailing drops are undetectable by design). The seed is in
  `can_prop.proptest-regressions` and passes.
- New tests: `fresh_receiver_mid_stream` (property: a receiver starting at
  any message boundary delivers everything from there, no loss report) and
  `receiver_survives_sender_restart` (sender restarts its counters, the
  receiver keeps its state: the next messages are delivered).
- `docs/protocol.md`, CAN framing: the undetectable cases now include loss
  before a fresh receiver's first frame; device-reset case described.
- Device reset mid-session (host keeps its sequence, device starts fresh):
  the device's fresh receiver takes the host's next message as reference
  and delivers it; the host's receiver sees the device's counters restart,
  may count one loss event (stats only) and delivers the next message. A
  restart frame that happens to equal the last frame seen (same counter
  and `mseq`) would be dropped as a duplicate; the request then times out
  and the caller retries. Session start (`Client::identify`) drains stale
  input and re-checks identity; noticing a reset mid-session is the host
  supervisor's job (OPEN in host-architecture), not the framing's.
- No code change in `can.rs`.
