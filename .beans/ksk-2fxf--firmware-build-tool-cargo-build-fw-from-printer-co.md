---
# ksk-2fxf
title: 'Firmware build tool: cargo build-fw from printer config or board'
status: completed
type: epic
priority: normal
created_at: 2026-12-02T00:45:36Z
updated_at: 2026-12-02T03:17:16Z
---

Design: docs/firmware-build-proposal.md. Build options from KDL (printer config device or generic board), tool in the root workspace drives cargo in fw/. User decisions 2026-12-01.

## Summary of Changes

All five slices built: board-file chip table and options file behind `build.rs` (ksk-r7vy), `cargo build-fw` generic mode (ksk-tzuv), printer-config mode with `previous-id` (ksk-i0s8), firmware options in the image build hash with the host refusal (ksk-9973), docs, hardware-test queue and agents switched to the tool (ksk-gxbe). Parked: `--flash` (ksk-qec4).
