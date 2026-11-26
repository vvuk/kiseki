---
# blt-afx2
title: USB link and Identify from the real board
status: todo
type: task
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-ekw6
blocked_by:
    - blt-s6xx
---

Implement the Link trait over USB (reliable ordered datagrams; decide CDC-ACM with framing vs. raw bulk endpoints) on both firmware and host. bullet-cli identify works against the board and the schema hash matches.

- [ ] Firmware USB link
- [ ] Host USB link
- [ ] bullet-cli identify + call-by-name work on hardware
