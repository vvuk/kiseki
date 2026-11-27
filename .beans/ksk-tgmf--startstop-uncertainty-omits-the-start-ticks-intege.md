---
# ksk-tgmf
title: Start/stop uncertainty omits the start tick's integer rounding
status: todo
type: task
created_at: 2026-11-27T07:46:19Z
updated_at: 2026-11-27T07:46:19Z
---

Machine MoveReport.start_uncertainty (and the trigger reference uncertainty) state the clock-model error only. With exact virtual-time clock models this is 0, while the start instant is rounded to a whole device tick (up to 1/rate, 0.1 us at 10 MHz): motion.rs::motors_on_two_devices_start_and_end_together now adds one tick per device in the test. Decide whether the stated bound should include it.
