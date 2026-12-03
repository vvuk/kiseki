---
# ksk-amco
title: Move motion::DEVICE from .data to .bss
status: scrapped
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-12-03T07:08:03Z
parent: ksk-3nj3
---

motion::DEVICE (Mutex<RefCell<Option<KisekiDevice>>>) has a non-zero initializer, so 3,848 bytes sit in flash as .data init. Use an all-zero-init pattern (StaticCell-like or MaybeUninit + flag) so it lands in .bss.


## Reasons for Scrapping
Merged into ksk-e03n (stale-bean review 2026-12-02, user approved).
