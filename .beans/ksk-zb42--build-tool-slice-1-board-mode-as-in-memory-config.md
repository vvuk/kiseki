---
# ksk-zb42
title: 'Build tool slice 1: board mode as in-memory config with --config-node'
status: completed
type: task
priority: normal
created_at: 2026-12-02T22:16:05Z
updated_at: 2026-12-02T22:47:10Z
parent: ksk-g6xe
---

docs/board-mode-config-proposal.md section 2 and slice 1: in-memory config, --config-node (text/@file, layers, placement), generic flags removed with replacements, one plan path, --print shows config, every caller migrated (2.8).

## Summary of Changes

Board mode of cargo build-fw is an in-memory printer config (device main, first link) with repeatable --config-node (text or @file; device children merged by name, other nodes as include layers, device/format-version/include refused). kiseki-config gained load_firmware_layers and DEVICE_CHILD_NAMES; both modes share printer::plan_view (one derivation, same hash). The 17 generic flags are refused naming their node. Host refusal text for an empty-options image reworded. All callers migrated (AGENTS.md, hardware-test queue, user/dev docs, fw/README, bench agent). Tests: placement/replace/remove, diagnostics, @file, removed flags, hash equivalence with PrinterConfig::expected_build. Image measured byte-identical (EBB36 CAN board mode vs trident tool vs direct build). Handoff docs/handoff/ksk-zb42.md. Review fix round: non-ASCII blanking, CAN interface= from --config-node, stray nodes refused, remaining removed-flag uses migrated. Landed 2026-12-02.
