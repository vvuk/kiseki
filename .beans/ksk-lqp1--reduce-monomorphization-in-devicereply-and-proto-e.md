---
# ksk-lqp1
title: Reduce monomorphization in Device::reply and proto encode/decode
status: todo
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-11-28T08:14:50Z
parent: ksk-3nj3
---

~15 Device::reply::<T> copies at 0.3-0.6K each plus per-type decode/encode. Serialize to a buffer first and pass one &[u8] path to the outbox; keep the outbox type out of generics. Estimated 3-5K.
