---
# blt-neuy
title: 'CAN reassembler: lost first frame of an empty message not reported'
status: todo
type: bug
priority: normal
created_at: 2026-11-27T00:58:12Z
updated_at: 2026-11-27T00:58:12Z
---

Found by proptest (tests/can_prop.rs `faults`) during blt-c2gb work, which did not touch can.rs: ms = [[], []], ops = [Drop, Pass] (two empty messages, the first one's only frame dropped): the second message is delivered but no loss is reported, so 'any missing message implies a reported loss' fails. Seed: cc 107c138d0378884e60cd062307d486e931d528e9a0583c0e93d770d667be6349. Not added to can_prop.proptest-regressions (it would fail the suite until fixed); add it with the fix. Probably the sequence check at the start of a message (first frame after reset/idle) accepts a skipped single-frame message. fw-facing no_std codec: wire semantics unchanged unless the fix needs it.
