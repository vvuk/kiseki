---
# ksk-1typ
title: 'hwtest 348: H750 CAN bridge: flashing through and of the bridge (Sovol Zero)'
status: todo
type: task
created_at: 2026-12-09T05:19:16Z
updated_at: 2026-12-09T05:19:16Z
parent: ksk-r7oy
blocked_by:
    - ksk-be59
    - ksk-z2yb
---

Flashing through and of the H750 bridge (ksk-px0s); the H723's hwtest 320 is the model. Blocked by hwtest 346 (the bridge up) and hwtest 335 (Katapult over CAN on the toolhead).

1. The Zero's toolhead flashed by Katapult over CAN through the bridge's can0 (`cargo build-fw <a Zero printer config> --device <toolhead> --flash`; no Zero printer config exists yet (the toolhead board file has its pins now, ksk-fxtx), so one must be written first (or use board mode with `--config-node`), method 'katapult over CAN'): the image is written, the toolhead boots it and reports the new build hash; the bridge keeps forwarding afterwards.
2. The main board flashed by Katapult over USB while it runs the bridge image (`--device main --flash`, method 'katapult'): kiseki-flash finds the `-if01` tty before (bridge image) and after; the request slot at the end of the H750's DTCM (`chip::store_katapult_request`) is honoured with the gs_usb interface present; the flashed image is the bridge image again and can0 comes back.

Implementation: ksk-px0s (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "As built: the H750 bridge (ksk-px0s)".
