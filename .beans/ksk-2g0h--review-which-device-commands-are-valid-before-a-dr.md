---
# ksk-2g0h
title: Review which device commands are valid before a driver attach
status: scrapped
type: task
priority: normal
created_at: 2026-12-09T04:12:08Z
updated_at: 2026-12-09T18:04:36Z
---

Found with ksk-pukh. A socket line (and, until ksk-pukh, a soldered line TMC2209) reports no driver until the host sends kiseki/driver/attach, so the device does not gate its motor in that window. Review every device command a client can send between connect and attach (and after host loss, when attach state survives in RAM) and decide for each whether it is valid on an unattached driver line:

- motor enable / step output / motion segments on a motor whose socket has no attach yet (driver at power-on default current, or a non-UART stepstick whose current is set by its pot)
- driver register reads/writes and status polling on an unattached line
- re-attach with a different kind or address; attach while the motor is enabled or moving
- homing / triggered stops and sensorless (DIAG) arming on an unattached driver
- what kiseki-device offers and whether it should warn or refuse

Output: a table (command x state: unattached socket, attached unconfigured, configured) in docs/tmc2209.md "Socket lines" or docs/dev/06, firmware/host changes filed as beans (or done here if small), tests for each refusal. Relevant: docs/tmc2209.md, docs/protocol.md "Socket lines", docs/dev/06-step-output-and-drivers.md, fw-core LinkCore::gated.


## Driver table (2026-12-08)
Moot once ksk-upb1 slice 3 lands (no attach, every register-bus driver gated from boot; docs/driver-table-proposal.md): scrap then.

## Reasons for Scrapping

Moot since driver table slice 3 (ksk-bg41): there is no attach and no unattached state. Every driver in the image's build-time table is gated from boot (enable, stream start, group join refused NotConfigured until configured); a socket without a table entry is plain STEP/DIR (no register bus, never addressed), as before.
