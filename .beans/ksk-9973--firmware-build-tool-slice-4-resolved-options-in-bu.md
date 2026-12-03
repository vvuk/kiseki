---
# ksk-9973
title: 'Firmware build tool slice 4: resolved options in build_hash, host refuses a mismatched image'
status: completed
type: task
created_at: 2026-12-02T02:59:11Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2fxf
---

Slice 4 of docs/firmware-build-proposal.md: firmware-shaping options folded into the image build_hash, one derivation function (kiseki-config firmware_options) for tool and host, refusal text, sim reports the config hash.

## Summary of Changes

- `BuildOptions::build_hash(base)` / `shaping_text()` / `OptionKey::in_build_hash` in `kiseki-board`; both firmware build scripts fold the resolved options into `BOARD_HASH` (bench terms on top as before).
- `derive` moved from `kiseki-fwbuild` to `kiseki-config::firmware_options` with `expected_build`, `PrinterConfig::firmware_view()/expected_build(i)`: one derivation for tool and host.
- `kiseki-machine`: bring-up expects `cfg.expected_build(i).hash`; `BoardMismatch` text names what differs and ends with the `cargo build-fw` command; the simulator reports the config's hash.
- Tests in board, fwbuild, machine (bringup), daemon (devices); docs, decisions (PROPOSED row), hardware test 223.
- No `SCHEMA_HASH` change, no `PROTOCOL_VERSION` bump, no API change.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 223 (ksk-fsnw, todo)
