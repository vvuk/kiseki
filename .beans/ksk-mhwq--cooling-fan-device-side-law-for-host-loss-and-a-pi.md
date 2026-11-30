---
# ksk-mhwq
title: 'Cooling fan: device-side law for host loss, and a PI option'
status: todo
type: task
priority: low
created_at: 2026-11-30T22:16:26Z
updated_at: 2026-11-30T22:16:26Z
---

The cool fan law runs on the host (proportional band). On host loss the fan keeps its last duty; the device backstop (FanLink at target + 5 C, full duty) covers a sensor on the fan's device only. Ideas parked: (a) a device-side copy of the band in raw units so the fan keeps regulating without the host and across devices is not needed; (b) a PI or model-based law that holds the target exactly instead of settling inside the band (the heater model machinery could serve; the proportional band was chosen as needing no tuning); (c) an option to fault the machine on a cool fan's sensor fault (today: warning + fault duty only).
