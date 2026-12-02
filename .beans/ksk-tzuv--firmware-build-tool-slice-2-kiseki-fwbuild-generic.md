---
# ksk-tzuv
title: 'Firmware build tool slice 2: kiseki-fwbuild generic board mode, cargo build-fw alias'
status: completed
type: task
priority: normal
created_at: 2026-12-02T01:37:48Z
updated_at: 2026-12-02T01:47:35Z
parent: ksk-2fxf
---

docs/firmware-build-proposal.md section 8 slice 2. Tool crate, root .cargo alias, --board mode, UF2, --print, --set, --features; slice 1 review minor findings.

- [x] kiseki-fwbuild crate, root alias, args, plan, run, UF2 via kiseki-uf2 library
- [x] slice 1 review minors (table pin test, KISEKI_ name test, numeric-only integers, doc qualification, counts)
- [x] byte identity table (9 images), docs, decisions

## Summary of Changes

* New `crates/kiseki-fwbuild` and root `.cargo/config.toml` (`build-fw`, `build-firmware`): generic board mode (`<board> --board`, flags, `--set`, `--features`, `--out`, `--clippy`, `--print`), options file in `<target dir>/kiseki-build/`, env rules, UF2 for the RP2040 through `kiseki-uf2`'s new library function.
* `kiseki-board`: `BuildTarget::build_feature`/`crate_default_feature`, `OptionKey::is_numeric` (integers only for numeric options), tests pinning the chip table against `fw/` aliases and features and every `KISEKI_*` name against `OptionKey`.
* Measured: nine images byte-identical to the direct commands. Two pitfalls found and handled (default features off; exact-part `stm32g0b1cb` changes the EBB36 code).
* Docs: proposal, decisions (PROPOSED/impl), `fw/README.md`, `docs/user/02`, `docs/dev/11`, AGENTS.md.
* Deferred: ksk-v5vc.
