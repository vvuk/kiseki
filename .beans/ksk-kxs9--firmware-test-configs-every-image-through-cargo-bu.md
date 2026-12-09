---
# ksk-kxs9
title: 'Firmware test configs: every image through cargo build-fw, KISEKI_* variables removed'
status: completed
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
- [x] 4. Remove the development path: option variables refused with their replacement, DEFAULT_BOARD, default chip features, aliases and runners removed, build.rs messages and build_command, host messages (kiseki-machine, kiseki-device); doc sweep (proposal section 14), bench.md and hardware-test-queue, open hwtest beans rewritten

Slices 1-4 built on bookmark fw-test-configs (handoff docs/handoff/fw-test-configs.md). Hwtest for --run: ksk-496y (the only one remaining).

## Summary of Changes

* Slice 1: test config mode in `cargo build-fw` (`test-build` header, `--print` `test:` and `same as:`, flag refusals, `--set opt-level`).
* Slice 2: 29 test configs (since the rebase onto ksk-iwoq) and 2 refusal options files in `fw/test-configs/`; fixture boards moved there; `scripts/check-fw.sh [full] [--out DIR] [NAME...]` loops over them.
* Slice 3: `--run` (probe-rs pre-flight, then `probe-rs run`), `--options-file`, relative `KISEKI_BUILD_OPTIONS`, `fw/rust-analyzer.toml` view with a currency test.
* Slice 4: the development path removed. `kiseki-board`: no options file is an error naming `cargo build-fw`; every former option variable set is refused with its config spelling (`OptionKey::config_spelling`, the `FORMER_FLAGS` table moved from kiseki-fwbuild); `OptionsSource::Env` replaced by `Memory`; `build_command` removed, `crate_default_feature` renamed `crate_base_feature`. Both `build.rs`: options read first, no default board, messages in config spelling, hints name `cargo build-fw`. No `default` features; the HAL (`embassy-stm32`, `embassy-rp`) is an optional dependency of the chip feature so a bare `cargo build` fails in our build script. `fw/.cargo/config.toml` without aliases and runners. `cargo build-fw`: always passes the chip feature; `check_env` and `env_to_remove` cover only the build variables (`KISEKI_VCAN` etc. pass). Host messages (kiseki-machine, kiseki-host, kiseki-config, kiseki-device) and code comments reworded. Doc sweep (fw/README, dev guide 11, development.md, user 04, the option docs), agents, hardware-test-queue, 12-status, open beans.
* Review fix round: rebased onto ksk-iwoq (its F1 LIS2DW image a normal test config); `--run` reaches board-mode, test-config and CAN images (`--port`, or `--dead-board`'s probe-only path with its confirmation rules), writes as `--flash` (download, held interrupt) then `probe-rs run --preverify`, Ctrl-C passed on as SIGINT ends it with exit 0; `same as:` rebuilt from the parsed nodes (no comments); the test-config options pinned (`test_config_options_are_pinned`); refusal and doc texts in config spelling. Handoff docs/handoff/fw-test-configs.md "Fix round".
