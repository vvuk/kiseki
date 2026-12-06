# Handoff: ksk-rjfh, H723 Katapult request does not land

Branch `h7-bootreq`, one commit on top of `main` (df544222). The findings
are also in the bean (`.beans/ksk-rjfh--*.md`, status in-progress, one
open todo: hwtest 273).

## Cause

- Katapult at `bc1ecea` (the user's build) reads the slot Kiseki writes:
  H7 defaults `RAM_START 0x24000000`, `RAM_SIZE 0x20000`, slot
  `_stack_end` = `0x2401_FFF8` (`NOLOAD`, not touched by its startup),
  value `0x5984E3FA6CA1589B` compared as one native `uint64`, reset cause
  not read, nothing before the check touches the AXI SRAM. Nothing for
  the user to change in Katapult.
- General rule: ST AN5342 Rev 9 §2 "ECC overview" p. 4 (saved as
  `~/proj/kiseki-docs/an5342_application-note_rev9.pdf`): a write smaller
  than the ECC word waits for the next write and is lost on reset; remedy
  a dummy incomplete write elsewhere in the same SRAM. Part-specific:
  RM0468 Rev 3 §2.4 p. 140: AXI SRAM ECC is per 64-bit word; a half word
  written before a reset "is not really written to the SRAM after reset". The image wrote two 32-bit `str` with a `dmb`
  between (main's Manta ELF disassembly). The G0B1 has no ECC word
  (RM0444 Rev 6 §2.3), hence the SKR works.

## Fix

- `boot.rs`: the slot is `RequestSlot` (`repr(C, align(8))`, 8 bytes,
  const-asserted), stored through `chip::store_katapult_request`.
- `chip/h7.rs`: one `STRD` (inline asm, the one new `unsafe`, in the
  register) + `DSB`, then a store to another AXI SRAM word
  (`black_box`ed: without it the compiler dropped the store) + `DSB`;
  `sys_reset` follows. Disassembly checked: `strd r1, r2, [0x2401fff8]`
  with r1 = `0x6ca1589b` (low), r2 = `0x5984e3fa`.
- `chip/g0.rs`: the same two SeqCst 32-bit stores as before (store sequence
  unchanged).
- Docs: `docs/katapult-interface.md` "The H7 entry path and the request
  write" (Katapult facts at `bc1ecea`, RM0468 facts with pages);
  `fw/README.md` H723 memory paragraph; `docs/decisions.md` unsafe
  register row.
- hwtest 273 (ksk-9i4w) under ksk-ucrl, blocked by hwtest 271.

## Choices for the user

- None open. The write to another AXI SRAM word after the `STRD` is ST's
  documented dummy write (AN5342 Rev 9 p. 4) and is required; do not drop
  it if hwtest 273 passes.

## Checks (on the pre-rebase tree; host crates untouched by this change)

- Firmware block: all green (fmt, every image incl. both H7 boards,
  tick-code guard, every clippy line, RP image + UF2, fw-support tests
  237 passed).
- `cargo test-quick`: 1744 passed, 26 skipped. Doc-tests: no failures.
  `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: ok.
- After the rebase onto df544222 (main's changes since are host-only:
  kiseki-flash, kiseki-device, docs; nothing under `fw/`): thumbv6m
  device-crate build ok, every `build-fw` resolve and flash-plan line ok,
  EBB36 tool image and Manta main image built through `cargo build-fw`.
  `cargo test-quick` was not re-run on the rebased tree (this change
  touches no host crate).

## Untested

- Everything on hardware: whether the request now lands on the Manta is
  hwtest 273. That `STRD` reaches the AXI SRAM as one 64-bit write with
  the D-cache off is from the M7's 64-bit AXI port and RM0468's 64-bit
  target, not measured.

## Fix round

- 1 (guard write): AN5342 Rev 9 downloaded to `~/proj/kiseki-docs/an5342_application-note_rev9.pdf`; text verified, it is on PDF page 4 (§2 "ECC overview", after Table 4), not p. 3. Cited in `docs/katapult-interface.md`, `fw/README.md`, `chip/h7.rs`, the bean, `docs/decisions.md` register row. The dummy write is now documented as required; the "drop it" choice is removed.
- 2 (finding 2): general rule attributed to AN5342, RM0468 p. 140 kept as the part statement.
- 3 (D-cache): comments at `enable_icache` and on `store_katapult_request`, plus a note in `docs/katapult-interface.md`. No code guard: a runtime check would need a panic or a branch in the reset path; the cache state is also a compile-time fact of `after_init` (only `enable_icache` exists).
- 4: no action (optionally add the M7 TRM).
- 5: wording corrected to "store sequence unchanged".
- Hwtest 273 should add: a pass is not a reason to drop the dummy write.
- Bean ksk-rjfh completed (only hwtest 273 remains).
