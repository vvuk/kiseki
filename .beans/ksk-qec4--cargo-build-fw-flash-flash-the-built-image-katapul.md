---
# ksk-qec4
title: 'cargo build-fw --flash: flash the built image (Katapult USB/CAN, RP2040 USB drive, probe-rs)'
status: todo
type: task
created_at: 2026-12-02T02:18:37Z
updated_at: 2026-12-02T02:18:37Z
parent: ksk-2fxf
---

Needs its own short design. A flash step finds the board by its config id, then by previous-id (the id before a rename: link previous-id= in the printer config; docs/firmware-build-proposal.md 4.3). Katapult over USB and CAN (docs/katapult-interface.md), the RP2040 ROM USB drive (UF2), probe-rs. The host never connects to a device under a previous id; a flash step is the one place that may use it.
