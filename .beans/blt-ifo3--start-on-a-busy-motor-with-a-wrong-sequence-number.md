---
# blt-ifo3
title: Start on a busy motor with a wrong sequence number should not fault
status: draft
type: task
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T03:38:54Z
parent: blt-dxq9
---

Currently a start segment sent to a busy motor gives a benign BadStart if seq matches the expected one, but a latching SequenceGap fault otherwise, because the sequence check precedes the busy check. Proposed: always a plain BadStart, no fault. Awaiting user decision.
