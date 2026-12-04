---
# ksk-67cr
title: Consolidate the Ender 3 printer configs
status: completed
type: task
priority: normal
created_at: 2026-12-04T01:46:22Z
updated_at: 2026-12-04T01:50:15Z
---

User decisions 2026-12-03: one real Ender 3 config ender3-skr-mini-eddy.kdl (SKR + Eddy USB + heaters), delete the four hwtest configs, rename ender3-skr-mini.kdl to ender3-skr-mini-test-fixture.kdl, repoint tests, docs and open beans.

## Summary of Changes

- New `configs/printers/ender3-skr-mini-eddy.kdl` (self-contained): the machine and Eddy USB of `ender3-eddy-usb-hwtest.kdl` plus the heaters and fan binding of `ender3-heat-hwtest.kdl`; extruder `invert-direction #true` (measured 2026-12-02; the eddy-usb file still had `#false` VERIFY). Runs `~/tmp/kiseki_square.gcode` to completion under `--sim`. Calibration file name `ender3-skr-mini-eddy.eddy-probe.kdl` (generated, git-ignored; copied in the main checkout, the old one left in place until landing).
- Deleted `ender3-hwtest.kdl`, `ender3-heat-hwtest.kdl`, `ender3-eddy-hwtest.kdl`, `ender3-eddy-usb-hwtest.kdl`; `ender3-skr-mini.kdl` renamed `ender3-skr-mini-test-fixture.kdl` (header says simulator fixture).
- Tests repointed (kiseki-config firmware/config/search/board_probe with a probe-less base in `tests/data/ender3-no-probe.kdl`, kiseki-fwbuild printer/tool/pinned_hash, kiseki-gcode `ender3_skr_mini_eddy.rs`); the EXP1-only config test replaced by one for the new config.
- AGENTS.md check block and prose, user/dev docs, fw/README, hardware-test-queue, decisions (3 DECIDED rows).
- Beans: scrapped ksk-09w7 (195), ksk-mvdz (091), ksk-o1yy (190), ksk-tt7q (090), ksk-nutc (EXP1 first-run epic); open beans repointed to the new config (Result and checked lines kept as history).
