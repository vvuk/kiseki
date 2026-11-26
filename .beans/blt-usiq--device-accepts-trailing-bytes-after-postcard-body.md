---
# blt-usiq
title: Device accepts trailing bytes after postcard body
status: completed
type: bug
priority: normal
created_at: 2026-11-26T03:21:23Z
updated_at: 2026-11-26T03:30:07Z
parent: blt-dxq9
---

From review of the protocol v1 commit.

## Summary of Changes
`bullet_proto::decode` uses `take_from_bytes` and rejects any remainder, on both device and host (fw-core test `trailing_bytes_rejected`). The host `Client` now reuses one MTU-sized buffer for tx and rx instead of allocating one per call.
