---
# blt-kfxp
title: Remove duplicate heapless / atomic-polyfill dependencies
status: todo
type: task
priority: low
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

postcard-rpc 0.12.1 drags in a second heapless version and atomic-polyfill. Only its macros, keys and header format are used. Check with cargo tree -d and either adjust features or drop the dependency for our own key/header code.

- [ ] cargo tree -d clean for device-side crates
- [ ] thumbv6m build still passes
