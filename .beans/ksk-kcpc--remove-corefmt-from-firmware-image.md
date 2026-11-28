---
# ksk-kcpc
title: Remove core::fmt from firmware image
status: todo
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-11-28T08:14:50Z
parent: ksk-3nj3
---

~3-5K of core::fmt/panic code plus ~3.5K of panic/location strings (registry paths). Panic handler uses Display2Format(PanicInfo); ResetCause Debug (400B) linked. Options: log location only or nothing; panic_immediate_abort via -Zbuild-std (nightly); audit stray Debug derives.
