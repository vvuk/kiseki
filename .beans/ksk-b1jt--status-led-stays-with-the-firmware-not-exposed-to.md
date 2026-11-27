---
# ksk-b1jt
title: Status LED stays with the firmware; not exposed to the host
status: todo
type: task
created_at: 2026-11-27T07:23:52Z
updated_at: 2026-11-27T07:23:52Z
---

User decision 2026-11-26: the firmware keeps the status LED and never exposes it to the host as an output pin. Use it for state (alive / host connected / fault patterns - propose patterns). Scheduled pin-toggle tests then use a spare header pin (KISEKI_SPARE_PINS or, once blt-hrs4 lands, a config-named pin); update fw, sim, hardware test queue entries 11/12 and docs.
