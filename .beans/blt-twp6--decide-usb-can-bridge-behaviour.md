---
# blt-twp6
title: Decide USB-CAN bridge behaviour
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:55:36Z
parent: blt-njl3
---

Proposed, not confirmed: bridge boards forward at the CAN frame level (host does framing), instead of terminating our protocol on the bridge. Also covers the optional idempotent CAN halt broadcast (group number + sequence). Awaiting user decision.

## Summary of Changes

Decided 2026-11-25: bridge boards forward at the CAN frame level; the host does the framing and talks to every device directly. The optional idempotent CAN halt broadcast (group number + sequence) stays as an accelerator alongside the host-sent halt. Implementation is tracked under the CAN firmware work.
