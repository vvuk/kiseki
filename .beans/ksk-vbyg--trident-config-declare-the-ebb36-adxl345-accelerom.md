---
# ksk-vbyg
title: 'Trident config: declare the EBB36 ADXL345 (accelerometer node) once slice 4 or the user wants it'
status: todo
type: task
created_at: 2026-12-07T17:24:50Z
updated_at: 2026-12-07T17:24:50Z
parent: ksk-2xzs
---

Slice 5 (ksk-wwyf) left configs/printers/trident-manta-ebb36.kdl without `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared): declaring it changes the tool image (+10.6 KiB, a reflash) and puts the simulated plant and sensor into every Trident simulator test (check their results and run time). Add it with slice 4 or when the user asks; then update the AGENTS.md comment on the one real image and drop the board-mode resolve line if it becomes redundant.

Also: the simulated plant is switched on by a hardware fact (the config declares a sensor), so once the real config declares it every simulator run of that config pays for the plant. Consider a simulator-side switch (plant only when a test or an option asks, or only while a stream runs) with this change.
