---
# ksk-r7vy
title: 'Firmware build tool slice 1: mcu table and BuildOptions in kiseki-board, build.rs reads through it'
status: completed
type: task
created_at: 2026-12-02T00:45:36Z
updated_at: 2026-12-02T00:45:36Z
parent: ksk-2fxf
---

docs/firmware-build-proposal.md section 8 slice 1. No behaviour change; ELFs byte-identical to main.
- [x] mcu table into kiseki-board
- [x] BuildOptions struct, KDL file, env mapping
- [x] both build.rs read through it, KISEKI_BUILD_OPTIONS
- [x] fw check block, byte compare

## Summary of Changes

* `kiseki-board::build_target`: chip -> family/crate/target/feature/profile table; `kiseki-fw-support::chip::Family` and both `build.rs` read it.
* `kiseki-board::build_options`: `OptionKey` (26), `BuildOptions` (options file via `KISEKI_BUILD_OPTIONS`, else the `KISEKI_*` variables, both is an error; strict KDL diagnostics; canonical `render`; rerun lines); 12 host tests in `tests_build.rs`.
* `fw/kiseki-fw-stm32/build.rs`, `fw/kiseki-fw-rp/build.rs` read every option through it; no behaviour change. Images byte-identical to main for the default SKR, SKR with eddy probe, EBB36 CAN, Octopus H723 and RP2040; options-file builds equal variable builds.
* Docs: `fw/README.md` (options file), proposal (slice 1 built), decisions (`impl` rows).
* Finding: ksk-1v7v (image bytes depend on a target directory outside the checkout).
