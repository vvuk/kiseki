# Handoff: CAN bridge on the STM32H750 (ksk-px0s)

**Built**: the H750 (Sovol Zero main board) runs slice 2's bridge
unchanged. The only behaviour change is the chip rule
`kiseki_board::build_target::can_bridge_refusal` (`Some(ChipFamily::H7) =>
None`), read by the build scripts, `cargo build-fw`, `kiseki-printer check`
and real bring-up. Code comments and docs cite RM0433 Rev 9 and DS12556
Rev 8 for every fact the driver relies on; the table is in
`docs/can-bridge-proposal.md`, "As built: the H750 bridge (ksk-px0s)".

**Deviations from the brief**: none in scope. The branch was rebased onto
main once during the work (ksk-pirk changed the F1 branch of the same
function; resolved keeping its packet-SRAM refusal).

**Choices for the user**:
- The G0 refusal now reads "built for the STM32H723 and STM32H750 only".
- The H750 hwtests (346 to 348) are under the CAN hwtest epic ksk-r7oy
  (as the brief asked), not the Sovol Zero main board epic ksk-uxtd;
  346 is blocked by 325, 326 and 327 (USB, clocks, flash past 128 KiB),
  347 and 348 by 346 and the toolhead's CAN hwtest 335.
- `Limits::fdcan`, the message RAM layout from word 0 and the CCU bypass
  are the H723's: FDCAN2 is never enabled, so the shared RAM is FDCAN1's.

**Verified vs UNVERIFIED**: verified from the manuals: FDCAN1/FDCAN2,
addresses (FDCAN1 0x4000_A000, CCU 0x4000_A800, message RAM 0x4000_AC00,
10 KB / 2560 words), FDCANSEL reset = HSE, NBTP widths and the 4..81 tq
range, CCFG offset and reset value (0x0000_0004: BCC = 0, written by the
driver), the CCE reset list, the TXFQS lag note, TSS = 10 = TIM3 (and the
H750 images use embassy's TIM3 time driver at 1 MHz), FDCAN1_IT0, PB8/PB9
AF9, OTG_FS 9 endpoints and 4 KB FIFO (embassy: 1024 words, 9), the OTG
IN registers the abort uses. UNVERIFIED (board facts, no schematic): the
transceiver, its enable and the termination; the 25 MHz crystal (stock
build options; hwtest 326).

**Tests**: kiseki-board `the_can_bridge_is_built_for_the_stm32h723_and_h750_only`;
fw-support `chip::can_bridge_tests::the_bridge_is_built_for_the_h723_and_h750_only`;
kiseki-config `bridge::a_bridge_on_the_h750_is_built`,
`the_bridge_firmware_is_for_the_stm32h723_and_h750_only`; kiseki-fwbuild
`a_bridge_is_derived_on_the_h723_and_h750_and_refused_elsewhere`;
kiseki-printer `check_reports_what_a_real_start_refuses`.

**Checks** (on the rebased result): `cargo test-quick` 2441 passed, 41
skipped; doc-tests ok; `cargo clippy --workspace --all-targets` clean;
`cargo fmt --check` clean; thumbv6m/v7m device crate build ok; the
build-fw resolve block passes; the full firmware block (51 commands,
including the new H750 bridge build and clippy) passes. Miri not run (not
an agent's check).

**Size**: 146 908 / 364 / 32 568 (text / data / bss), 16.1 % of the
896 KiB window; plain 134 492 / 364 / 28 792; with DRV-SPI 148 148 / 364
/ 32 592.

**Untested**: everything on hardware (hwtests 346 to 348).

**Remains**: nothing in this bean beyond the hwtests.

## Fix round

Review: findings 1 to 8 (review file not committed). Base `main` bfb33a09 (no move; rebase was a no-op).

1. **Renumbered** the hwtests to 346 (ksk-be59), 347 (ksk-87ae), 348 (ksk-1typ); 343 and 344 stay ksk-pirk's. Files, titles, cross-references, proposal, fw/README.md, user guide 03 and 11, ksk-px0s bean and this note updated (12-status.md had no reference to the numbers).
2. `kiseki_board::build_target::can_bridge_refusal` accepts an H7 only through `h7_bridge_part` (STM32H723 and STM32H750 prefixes); another H7 gets its own refusal; test `the_can_bridge_is_built_for_the_stm32h723_and_h750_only` covers H743, H753, H7A3, H725.
3. hwtest 346 blocked also by ksk-r02h (324) and ksk-47c4 (323); hwtest 347 step 6 states the toolhead's host-loss timer must switch its heater off when can0 vanishes; 347 and 348 say a Zero printer config must be written first (or board mode with `--config-node`); user guide 11 has "cannot run the Zero yet" again with the current reasons.
7. h7.rs:872 citation p. 507 -> p. 508 (the :92 one already read 508).
8. Errata not checked: recorded as OPEN in the proposal and as bean ksk-fnum (ES0392 and the H723's sheet).

Choices for the user: none new. Checks: see the report.

**Renumbered later (main, 2026-12-09):** the bridge's ksk-be59 was a second hwtest 346 (ksk-nxdj, the Trident Manta image, keeps 346) and is now hwtest 353; read "346" above as 353.
