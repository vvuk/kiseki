---
# ksk-z5r9
title: 'Identify cannot tell which firmware code a board runs: build hash covers board/config options only'
status: todo
type: bug
priority: normal
created_at: 2026-12-07T05:04:40Z
updated_at: 2026-12-07T05:04:40Z
---

Seen on the Trident 2026-12-06 (bench agent, deploy qtwvnusq-81afe167, results ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md): main had firmware changes since the boards were last flashed (ksk-exc3 socket lines on the H723, the accelerometer wire of ksk-qrcv), yet both boards reported the same build hash before and after the reflash (Manta a01fda16e08d4444, EBB36 dff0651322b01d1d). Only the schema hash changed, because of the accelerometer wire. Had main changed firmware code with no wire change (ksk-exc3 alone), the old and the new image would look the same to identify, to devices --can, to the daemon's bring-up check and to the flash's come-back check (its 'the come-back check proves the write' then proves nothing about which image runs; the block read-back does prove the write).

The build hash is by design board file + link + firmware options (docs/firmware-build-proposal.md section 6), so this is a gap, not a regression. For bench work the question 'is this board on the image I just deployed?' has no answer from the device.

- [ ] Decide: report a firmware source identity (e.g. the commit id, or a hash of the ELF's text) next to the build hash in DeviceInfo / identify / devices, or record it only in the deploy and compare the ELF's own hash after flashing
- [ ] If on the wire: a wire change (SCHEMA_HASH), shown by identify, devices and the daemon's status; the flash's come-back check compares it with the ELF's
