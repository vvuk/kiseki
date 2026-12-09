---
# ksk-kxs9
title: 'Firmware test configs: every image through cargo build-fw, KISEKI_* variables removed'
status: in-progress
type: feature
priority: normal
created_at: 2026-12-09T07:54:51Z
updated_at: 2026-12-09T08:22:30Z
---

Design: docs/fw-test-configs-proposal.md (user decisions 2026-12-08 recorded in docs/decisions.md; the proposal's 'Decisions needed from the user' list is still open).

Replace the firmware build's individual KISEKI_* variables and per-chip cargo aliases with per-image test config files (fw/test-configs/<name>.kdl normal, fw/test-configs/full/<name>.kdl full: a test-build header node, then config nodes), built one per call by cargo build-fw and looped over by scripts/check-fw.sh [full] [--out DIR] [NAME...]. Adds cargo build-fw --run (probe-rs run after the flash step's probe-rs pre-flight), --options-file and a checked-in fw/rust-analyzer.toml view; fixture boards move to fw/test-configs/boards/.

## Slices
- [x] 1. Test config mode in kiseki-fwbuild: header parse and errors (proposal 3.3), blanked header as one board-mode layer, Args = the equivalent command, --print 'test:' and 'same as:' lines, flag refusals, --set opt-level through cargo --config, USAGE; unit tests
- [x] 2. The 28 test configs + 2 refusal options fixtures (proposal section 7 table), fixture boards moved (section 8 reference list), scripts/check-fw.sh rewritten, check-tick-code.sh ELF argument required, one-time migration check (options equal the old variable sets), build-hash equality test over every file, fixture self-containment test, AGENTS.md/development.md check text; check-fw.sh normal and full once each with durations vs the old script
- [x] 3. --run (kiseki-flash Method::ProbeRsRun sharing the probe-rs pre-flight), --options-file, relative KISEKI_BUILD_OPTIONS resolved against fw/, fw/rust-analyzer.toml + golden options file + currency test; verify the two OPEN rust-analyzer points; user guide 04/05; hwtest bean for --run on the SKR
- [ ] 4. Remove the development path: option variables refused with their replacement, DEFAULT_BOARD, default chip features, aliases and runners removed, build.rs messages and build_command, host messages (kiseki-machine, kiseki-device); doc sweep (proposal section 14), bench.md and hardware-test-queue, open hwtest beans rewritten

Slices 1-3 built on bookmark fw-test-configs (handoff docs/handoff/fw-test-configs.md); slice 4 open. Hwtest for --run: ksk-496y.
