---
# ksk-i0s8
title: 'Firmware build tool slice 3: printer-config mode, firmware node, previous-id'
status: completed
type: task
created_at: 2026-12-02T02:18:37Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2fxf
---

cargo build-fw <printer.kdl> --device <name>: options derived from the config (kiseki-config load_firmware view, device firmware node, link previous-id warning). Proposal section 8 slice 3.

## Summary of Changes

Printer-config mode of `cargo build-fw` (`<printer.kdl> --device <name>`), built and tested on the host; nothing run on hardware.

- kiseki-config: `device { firmware { ... } }` (the proposal's seven keys), `link previous-id=`, `PrinterConfig::load_firmware` (firmware-relevant part only, so PLACEHOLDER configs build).
- kiseki-fwbuild: `printer.rs` (pure `derive`, board checks through `kiseki-fw-support::tables`, `plan_printer`); `--print` shows each option's config line; generic flags refused; eddy probe bus and LED driver only when the config uses them on the device; the link's `id=` baked as the device id.
- kiseki-machine: previous-id warning (USB by id, CAN discovery, connect check; `MachineError::PreviousId`).
- Images byte-identical to the direct builds for six images (table in `docs/firmware-build-proposal.md` "Slice 3 as built").
- Docs, decisions, AGENTS.md check block (a `--print` per printer device), hardware-test queue #222.

Deferred: `--flash` (ksk-qec4), `build_hash` folding (slice 4), queue/agent switch (slice 5).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 222 (ksk-ygtz, todo)
