---
# ksk-e03n
title: 'fw: move the DEVICE static to .bss (faster reset to safe outputs)'
status: todo
type: task
priority: low
created_at: 2026-11-27T20:03:18Z
updated_at: 2026-12-03T07:08:03Z
---

Review N3: 11.7 KiB of .data is kiseki_fw_stm32::motion::DEVICE (Mutex<RefCell<Option<KisekiDevice>>> = None) with a non-zero initialiser; an all-zero initial value would put it in .bss, shortening the cortex-m-rt copy before main (estimated 2.6 ms at 16 MHz reset clock) and saving flash. Measure with hardware test #61 first. A #[pre_init] hook would need unsafe: not wanted.


## Merged from ksk-amco
### Move motion::DEVICE from .data to .bss

motion::DEVICE (Mutex<RefCell<Option<KisekiDevice>>>) has a non-zero initializer, so 3,848 bytes sit in flash as .data init. Use an all-zero-init pattern (StaticCell-like or MaybeUninit + flag) so it lands in .bss.
