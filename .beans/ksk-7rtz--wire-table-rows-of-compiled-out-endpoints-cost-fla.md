---
# ksk-7rtz
title: Wire-table rows of compiled-out endpoints cost flash on every image
status: draft
type: task
created_at: 2026-12-07T02:16:34Z
updated_at: 2026-12-07T02:16:34Z
parent: ksk-2xzs
---

Found by ksk-po2c: an image without an accelerometer still carries the two ENDPOINTS rows of kiseki/accel/cfg and /stream (+88 B of read-only data on the EBB36 CAN image), because host_liveness scans the shared ENDPOINTS table on the device. The same holds for every optional endpoint (eddy probe, LEDs). Removing them needs a protocol-framework change (a device-side liveness lookup that only names the endpoints the image handles). Low value unless an image is within a few hundred bytes of its budget (the EBB36 with the eddy probe has 384 B left).
