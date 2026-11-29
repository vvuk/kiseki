---
# ksk-4tqw
title: 'Static check: no divide, 64-bit multiply or memcpy on the idle fast path of the SKR image'
status: todo
type: task
created_at: 2026-11-29T00:38:11Z
updated_at: 2026-11-29T00:38:11Z
---

From ksk-2v2n. The whole tick is inlined into SysTick by fat LTO, so a disassembly check cannot separate the fast path from housekeeping (which legitimately uses __aeabi_uldivmod in set_duty). Options: mark fw-core fast_path #[inline(never)] in a check build and scan its disassembly for bl to __aeabi_*div*/__aeabi_lmul/__aeabi_memcpy*/memclr in the fw checks; or an instruction-count harness (emulator) on the idle tick. Not done in ksk-2v2n.
