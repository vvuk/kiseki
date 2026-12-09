---
# ksk-151w
title: 'F1 (F103xE): stack below the Katapult slot, use the lower 20 KiB of RAM'
status: completed
type: task
priority: normal
created_at: 2026-12-09T04:15:19Z
updated_at: 2026-12-09T04:28:40Z
---

Today on the F103xE the Katapult request slot sits at 0x2000_4FF8 (Katapult's F103 build assumes 20 KiB RAM), and katapult_layout (fw/kiseki-fw-support/src/boot.rs) links the image into the larger contiguous side only: RAM 0x2000_5000..0x2001_0000 (44 KiB); the lower 20 KiB is unused. The slot itself is already a linker-placed static in its own BOOTREQ region (fw/kiseki-fw-stm32/build.rs).

Fix (user, 2026-12-08): use both sides. Keep .data/.bss in RAM above the slot and put the stack in the lower block via cortex-m-rt's _stack_start = slot address (0x2000_4FF8), growing down to 0x2000_0000; a stack overflow then faults at the bottom of RAM instead of corrupting statics. Generalise katapult_layout (or add a sibling) to return both regions; host tests for the layouts; link-time ASSERTs (stack region, slot not overlapped, .bss/.data not below the slot). Find and adjust anything that assumes the stack is at the top of RAM (stack painting/high-water, boot checks, the stack-placement ASSERT added in ksk-ve3r). Chips where Katapult's RAM equals the part's (every other chip) keep today's layout unchanged.

## Todo

- [x] two-region layout for the F1 Katapult image (stack below the slot)
- [x] host tests and link ASSERTs; other chips unchanged
- [x] stack-at-top assumptions found and adjusted
- [x] docs (fw/README.md, docs/katapult-interface.md), hwtest step under the Sovol Zero toolhead epic (stack overflow faults, request slot still read by Katapult)

## Summary of Changes

Built (firmware builds and host tests; not run on hardware):

- kiseki-fw-support `boot::katapult_layout` returns a `KatapultLayout` (RAM region, slot, and `stack: Option<(bottom, top)>`): when Katapult's RAM is smaller than the part's and the part above it is the larger (the F103xE: 20 of 64 KiB), `.data`/`.bss` go above the slot (0x2000_5000..0x2001_0000) and the stack below it (0x2000_4FF8 down to 0x2000_0000). Every other layout unchanged (stack None: cortex-m-rt's top of RAM). Host tests for the F103xE, the 20 KiB part, the small-part case, an 8-byte Katapult RAM and the whole-RAM chips.
- build.rs: for a stack region, memory.x sets `_stack_start` (initial SP, the slot address) and `_stack_end` (0x2000_0000; also needed for cortex-m-rt's own `_stack_start >= _stack_end` ASSERT) and adds ASSERTs: stack top == the slot, stack length == the RAM below the slot, `__sdata`/`__sbss`/`__suninit` above the slot. Checked on the built toolhead image (vector table SP 0x2000_4FF8).
- Stack-at-top assumptions searched: none in code besides cortex-m-rt's defaults (no stack painting, no high-water mark, `tick-in-ram` is G0-only, the H7's note is for its own unchanged layout). panic.rs's HardFault note now says an F103xE overflow most likely locks up before the handler (outputs held until the IWDG reset).
- Docs: fw/README (RAM and the Katapult request slot), docs/katapult-interface.md, docs/dev/11. hwtest 334 (ksk-1y6p) steps 5 and 6: SP and slot on hardware, a forced overflow ends in a fault and an IWDG reset.
