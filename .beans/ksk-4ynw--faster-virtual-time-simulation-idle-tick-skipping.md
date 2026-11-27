---
# ksk-4ynw
title: 'Faster virtual-time simulation: idle-tick skipping and fewer thread hand-offs'
status: todo
type: task
created_at: 2026-11-27T07:46:19Z
updated_at: 2026-11-27T07:46:19Z
---

Virtual time today polls every sim device at every motion tick (20 kHz) and hands the run token between OS threads at every host wait (streamer 200 us pumps, hub readers every 2 ms). Measured (release CLI): idle ~400x (1 device) / ~125x (2 devices), continuous motion ~170x (ender3) / ~96x (corexy). Ideas: a fw-core 'next interesting tick' query (pins, active motors, groups armed, sensors, host-watch expiry, pending reports) to skip idle polls only where provably equivalent (check with the determinism trace: skip on vs off must be identical); cheaper event representation (no Box per poll); host waits that need fewer wake-ups. Optimisation, not needed for correctness.
