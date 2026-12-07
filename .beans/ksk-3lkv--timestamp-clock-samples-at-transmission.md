---
# ksk-3lkv
title: Timestamp clock samples at transmission
status: todo
type: task
priority: low
created_at: 2026-12-07T05:49:53Z
updated_at: 2026-12-07T05:49:53Z
parent: ksk-2xzs
---

**The user decided on 2026-12-06 not to build this now.** The decision is recorded in ksk-52un (and docs/resonance-measurement-proposal.md section 10, item 11).

Option (c): change the clock-sample exchange so the device stamps a sample when it is transmitted, so a busy transmit path no longer inflates the clock model's uncertainty.

It is a protocol-framework change: it touches every device and changes SCHEMA_HASH.

Beyond the accelerometer, it would help any device with a busy transmit path.

Figures (simulator's CAN model, not measurements): while an accelerometer stream fills its CAN path the streaming device's clock uncertainty is 1.5 to 9.7 ms against the 350 us limit.
