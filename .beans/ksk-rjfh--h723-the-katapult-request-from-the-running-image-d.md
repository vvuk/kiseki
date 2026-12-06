---
# ksk-rjfh
title: 'H723: the Katapult request from the running image does not land: the Manta resets straight back into Kiseki'
status: completed
type: bug
priority: high
created_at: 2026-12-06T05:13:21Z
updated_at: 2026-12-06T05:35:24Z
parent: ksk-ucrl
---

Seen in hwtest 271 (ksk-2iew) retry, 2026-12-05 21:12, Manta M8P V2.0 (STM32H723ZE), image trident-manta-ebb36-main.elf build hash 0xa01fda16e08d4444 (katapult-erase 5b1cd80a on h7-adc12), Katapult v0.0.1-96-gbc1ecea built by the user (CONFIG_FLASH_SIZE=0x80000, 128 KiB offset).

kiseki-fwbuild configs/printers/trident-manta-ebb36.kdl --device main --flash --elf ... --yes on bigfoot found trident-manta, sent kiseki/bootloader/enter ('main: entering Katapult'). The board reset: USB disconnect at 21:12:28, re-enumeration at 21:12:29, and the reset cause went from power+software to software only. But it came straight back as 1209:0001 'Kiseki device' trident-manta, never as 1d50:6177 (dmesg shows no Katapult enumeration in between). The client: 'no Katapult device (USB id 1d50:6177) appeared on USB 1-1.4 ... within 10 s. Nothing was written', exit 1. The board kept running Kiseki with no fault. Raw: ~/proj/kiseki-docs/bench-results/hwtest-271/retry/05-second-flash.txt, 06-dmesg.txt.

Checked statically: KATAPULT_REQUEST_SLOT is at 0x2401fff8 in the ELF (nm), which is Katapult's H7 slot (AXI SRAM 0x24000000 + 0x20000 - 8, docs/katapult-interface.md 'STM32H723'). The D-cache is not enabled (only enable_icache in chip/h7.rs). boot.rs writes two 32-bit SeqCst stores, then SCB::sys_reset. So the address is right, and either the word does not survive the H7 system reset in the AXI SRAM (ECC / AXI write path), or Katapult does not see it (for example it does not read that slot on this build). docs/katapult-interface.md called the survival 'uncertain until tested (test 107)': now tested on the Manta, and it does not land.

Effect: an H723 board running Kiseki cannot be reflashed without hands (double-tap reset into Katapult, then --port ... --yes). The 1200-baud touch path is not tried for a same-schema image. Diagnosis needs a probe (read 0x2401fff8 just before the reset and in Katapult) or Katapult's source facts for the H7 entry path.

## Diagnosis (branch h7-bootreq, 2026-12-05)

Katapult does read the slot on this build: at `bc1ecea` (the user's build) the H7 defaults are `RAM_START 0x24000000`, `RAM_SIZE 0x20000`, the slot is `_stack_end` = `0x2401_FFF8` (`NOLOAD`, never written by Katapult's own startup), the value is compared as one native `uint64` in `bootentry_check`, the reset cause is not read, and nothing before the check touches the AXI SRAM (`armcm_canboot.c`, `bootentry.c`, `armcm_link.lds.S`, `stm32h7.c`, `dfu_reboot.c` is empty). Nothing for the user to change in Katapult. Facts with sources: `docs/katapult-interface.md` "The H7 entry path and the request write".

Cause (inference, consistent with hwtest 271): the general rule is ST AN5342 Rev 9 §2 p. 4 (a write narrower than the ECC word waits for the next write and is lost on reset; remedy: a dummy incomplete write elsewhere in the same SRAM). RM0468 Rev 3 §2.4 p. 140 is the part statement: the AXI SRAM's ECC covers 64-bit words, and "When a half word is written to an internal SRAM (except DTCM and ITCM) and a reset occurs, this half word is not really written to the SRAM after reset. This due to the ECC behavior." The image wrote the slot as two 32-bit `str` with a `dmb` between them (disassembly of the main-branch Manta ELF), two writes narrower than the ECC word, followed by the reset. Katapult itself writes its slot as one `uint64` store. The G0B1's SRAM has no ECC word (parity per byte at most, RM0444 Rev 6 §2.3 pp. 66-67), which is why the SKR works.

Fix: `chip::h7::store_katapult_request`: one `STRD` of both words to the slot (now `#[repr(align(8))]`), `DSB`, a store to another AXI SRAM word (`black_box`ed, else the compiler drops it; ST's required dummy write) and `DSB`, then `SCB::sys_reset`. The G0 keeps its two 32-bit stores (`chip::g0::store_katapult_request`; store sequence unchanged). One new `unsafe` (the asm), in the register.

- [x] Katapult's H7 entry path read (slot, value, byte order, reset cause, startup)
- [x] RM0468 ECC facts and reset behaviour
- [x] H7 request written as one 64-bit store + DSB + guard write; G0 unchanged
- [x] docs/katapult-interface.md, fw/README.md, unsafe register
- [x] hwtest 273 (ksk-9i4w) for the board check
- [x] the run on the Manta (request lands in Katapult 10/10; keep the dummy write regardless) is hwtest 273 (ksk-9i4w)

## Summary of Changes

The H723 request is written as one 64-bit `STRD` + `DSB` plus ST's required dummy write to another AXI SRAM word (AN5342 Rev 9 p. 4; RM0468 Rev 3 p. 140), then `sys_reset`. G0 unchanged. The D-cache must stay off or the slot be cleaned (commented at `enable_icache` and the store). Docs, unsafe register and hwtest 273 (ksk-9i4w) updated; the run on the Manta remains.
