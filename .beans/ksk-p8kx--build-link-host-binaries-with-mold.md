---
# ksk-p8kx
title: 'build: link host binaries with mold'
status: completed
type: task
priority: normal
created_at: 2026-12-09T17:47:50Z
updated_at: 2026-12-09T17:56:10Z
---

Use the mold linker for x86_64 Linux host builds via .cargo/config.toml.

## Summary of Changes

`.cargo/config.toml` gains a `[target.x86_64-unknown-linux-gnu]` section
passing `-C link-arg=-fuse-ld=mold`: host builds on x86_64 Linux link
with mold through the system cc (verified with `readelf -p .comment`).
Firmware targets are unaffected. `docs/development.md` notes that mold
must be on `PATH`.
