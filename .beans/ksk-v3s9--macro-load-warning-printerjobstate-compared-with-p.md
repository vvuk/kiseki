---
# ksk-v3s9
title: 'Macro load warning: printer.job.state compared with "printing"'
status: scrapped
type: task
priority: normal
created_at: 2026-12-07T07:06:08Z
updated_at: 2026-12-08T02:13:44Z
parent: ksk-htax
---

After OM0 (ksk-tumg) printer.job.state reads `running`, not `printing`. A user macro that still compares it with the literal "printing" loads and is silently always unequal. Option: a load error or warning for a comparison of printer.job.state with a string literal that is not one of the model's job words (idle, running, pausing, paused, cancelling, done, cancelled, failed, none). Parked from OM0; small.

## Reasons for Scrapping

Dropped by the user 2026-12-07: not worth the added complexity in the macro language.
