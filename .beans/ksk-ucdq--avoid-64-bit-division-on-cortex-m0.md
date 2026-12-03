---
# ksk-ucdq
title: Avoid 64-bit division on Cortex-M0+
status: scrapped
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-12-03T07:08:04Z
parent: ksk-3nj3
---

compiler_builtins u64_div_rem is 892B plus call-site cost. Find u64 divides in fw-core/motion-eval/fw-stm32 hot paths and replace with u32 or shift/multiply where bit-exactness allows (evaluator changes must stay bit-exact host/device and change SCHEMA_HASH).


## Reasons for Scrapping
Merged into ksk-4tqw (stale-bean review 2026-12-02, user approved).
