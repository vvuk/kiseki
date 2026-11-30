---
# ksk-8e93
title: Fan link hysteresis in fw-core (cool fan backstop with a duty cap)
status: todo
type: task
priority: low
created_at: 2026-11-30T23:13:21Z
updated_at: 2026-11-30T23:13:21Z
parent: ksk-q0p2
---

The device FanLink (kiseki-proto FanConfig link, fw-core thermal.rs) forces u16::MAX while the channel reads past its threshold, with no hysteresis and ignoring the host's max-duty / max-power. The cool fan's backstop (target + 5 C) is therefore not armed when max-duty or max-power is below 1 (host-only change, periph fix round) because armed it overrode the cap and hunted (29 toggles in 60 s with max-duty 0.5). Proper fix: a hysteresis (and optionally a forced duty below full) in the link, a wire change (SCHEMA_HASH). Then arm the backstop for capped fans too. Hardware test #180 covers the host-side behaviour only.
