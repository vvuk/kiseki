---
# ksk-kg51
title: 'configure: long TMC setup timeouts can exceed the 2 s heater deadline'
status: todo
type: task
priority: low
created_at: 2026-11-27T20:03:17Z
updated_at: 2026-11-27T20:03:17Z
---

Review N2: configure runs service only between steppers; one tmc2209 setup that keeps hitting request timeouts can exceed 2 s and the device turns heaters off (fail-safe, but silent). Run the service pass inside the driver setup retries.
