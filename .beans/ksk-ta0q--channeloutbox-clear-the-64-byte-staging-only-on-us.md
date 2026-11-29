---
# ksk-ta0q
title: 'ChannelOutbox: clear the 64-byte staging only on use'
status: completed
type: task
priority: normal
created_at: 2026-11-29T00:01:23Z
updated_at: 2026-11-29T00:38:16Z
---

Every motion tick runs an unconditional __aeabi_memclr4 of 64 bytes for the ChannelOutbox staging buffer (fw/kiseki-fw-stm32/src/outbox.rs), seen in the SysTick disassembly at opt-level 2. Make it lazy (clear on grant/begin). Optimisation, from ksk-2823 review item 11.

## Summary of Changes

Done in ksk-2v2n: `ChannelOutbox` holds `Option<Datagram>`, created on the first `grant` only.
