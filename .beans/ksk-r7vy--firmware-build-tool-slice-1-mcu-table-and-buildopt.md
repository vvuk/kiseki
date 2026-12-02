---
# ksk-r7vy
title: 'Firmware build tool slice 1: mcu table and BuildOptions in kiseki-board, build.rs reads through it'
status: todo
type: task
created_at: 2026-12-02T00:45:36Z
updated_at: 2026-12-02T00:45:36Z
parent: ksk-2fxf
---

docs/firmware-build-proposal.md section 8 slice 1. No behaviour change; ELFs byte-identical to main.
- [ ] mcu table into kiseki-board
- [ ] BuildOptions struct, KDL file, env mapping
- [ ] both build.rs read through it, KISEKI_BUILD_OPTIONS
- [ ] fw check block, byte compare
