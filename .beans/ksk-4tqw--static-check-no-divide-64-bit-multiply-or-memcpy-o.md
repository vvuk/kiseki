---
# ksk-4tqw
title: 'Static check: no divide, 64-bit multiply or memcpy on the idle fast path of the SKR image'
status: todo
type: task
priority: normal
created_at: 2026-11-29T00:38:11Z
updated_at: 2026-12-03T07:08:04Z
---

From ksk-2v2n. The whole tick is inlined into SysTick by fat LTO, so a disassembly check cannot separate the fast path from housekeeping (which legitimately uses __aeabi_uldivmod in set_duty). Options: mark fw-core fast_path #[inline(never)] in a check build and scan its disassembly for bl to __aeabi_*div*/__aeabi_lmul/__aeabi_memcpy*/memclr in the fw checks; or an instruction-count harness (emulator) on the idle tick. Not done in ksk-2v2n.


## Merged from ksk-ucdq
### Avoid 64-bit division on Cortex-M0+

compiler_builtins u64_div_rem is 892B plus call-site cost. Find u64 divides in fw-core/motion-eval/fw-stm32 hot paths and replace with u32 or shift/multiply where bit-exactness allows (evaluator changes must stay bit-exact host/device and change SCHEMA_HASH).
