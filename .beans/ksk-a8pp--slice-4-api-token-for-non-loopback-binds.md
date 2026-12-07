---
# ksk-a8pp
title: 'Slice 4: API token for non-loopback binds'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T19:47:12Z
parent: ksk-htax
blocked_by:
    - ksk-zj0g
---

docs/daemon-front-door-proposal.md section 3 (PROPOSED; decision 7). <data>/tokens (0600), kiseki-printer token add|list|remove, required on exposed binds (refuse to start without one), --require-token on loopback, cookie login for browsers, Bearer for others, re-read on change and SIGHUP, removed tokens close their connections; ErrorCode unauthorized; web login view. About 700 lines.
