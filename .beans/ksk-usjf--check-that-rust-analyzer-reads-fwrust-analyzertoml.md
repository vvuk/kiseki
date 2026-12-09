---
# ksk-usjf
title: Check that rust-analyzer reads fw/rust-analyzer.toml in an editor
status: todo
type: task
created_at: 2026-12-09T08:16:14Z
updated_at: 2026-12-09T08:16:14Z
---

From ksk-kxs9 slice 3 (docs/fw-test-configs-proposal.md section 9, fw/README.md "Editor (rust-analyzer)"). Not verified: whether the rust-analyzer of an editor session honours the cargo.* and check.* keys of fw/rust-analyzer.toml (target, features, allTargets, extraEnv, buildScripts.overrideCommand, check.command, check.workspace). The commands it implies were run by hand in fw/ (cargo check with the overrideCommand's arguments and the relative KISEKI_BUILD_OPTIONS: passes). Open fw/ in an editor, confirm kiseki-fw-stm32 is analysed with the SKR view (no build-script error, the board's cfgs active); if the file is ignored, record the editor-settings fallback as the documented way and note the rust-analyzer version.
