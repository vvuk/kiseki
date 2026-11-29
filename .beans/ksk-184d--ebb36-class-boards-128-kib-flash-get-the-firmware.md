---
# ksk-184d
title: 'EBB36-class boards (128 KiB flash): get the firmware image well under the limit and keep it there'
status: todo
type: task
priority: high
created_at: 2026-11-29T04:07:11Z
updated_at: 2026-11-29T04:07:11Z
---

User concern 2026-11-28: many toolhead boards use the STM32G0B1CB or similar 128 KiB parts and carry an extruder, thermistors, heater outputs, a probe and often an LDC1612 on I2C. With Katapult's 8 KiB the application has 120 KiB. At opt-level 2 the EBB36 CAN image was 104 KiB (15 % margin) before the contexts split; during the split one EBB36 image overflowed by 64 bytes before being trimmed. The eddy probe on the EBB36 is not in the image yet.

Options to evaluate, with measured sizes and tick cost for each:
- [ ] Per-package optimisation: speed (2) only for the hot path (kiseki-motion-eval, the fast path of kiseki-fw-core, step output), size (s or z) for everything else (link, decode, serialisation, drivers, boot). Check that per-package levels behave as expected under fat LTO.
- [ ] Per-board profile switch (size build for 128 KiB boards) only if the above is not enough; measure its tick cost on the G0.
- [ ] Compile out what a board cannot use (socket driver bus, other link types, probe code when the board file has no probe bus, test features).
- [ ] Find the large items: cargo-bloat style report per crate and function; serde/postcard monomorphisation, formatting, panics, duplicated generic code from the three-core split.
- [ ] A size budget in the build: fail (or warn loudly) when an image exceeds a set fraction of its flash region, so growth is seen when it happens; record sizes per image in fw/README.md.
- [ ] Target: every 128 KiB image at or below about 75 % of its region with the eddy probe included.

Do after ksk-dhie step 2 lands (code size is moving).
