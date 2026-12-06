---
# ksk-rjfh
title: 'H723: the Katapult request from the running image does not land: the Manta resets straight back into Kiseki'
status: todo
type: bug
priority: high
created_at: 2026-12-06T05:13:21Z
updated_at: 2026-12-06T05:13:21Z
parent: ksk-ucrl
---

Seen in hwtest 271 (ksk-2iew) retry, 2026-12-05 21:12, Manta M8P V2.0 (STM32H723ZE), image trident-manta-ebb36-main.elf build hash 0xa01fda16e08d4444 (katapult-erase 5b1cd80a on h7-adc12), Katapult v0.0.1-96-gbc1ecea built by the user (CONFIG_FLASH_SIZE=0x80000, 128 KiB offset).

kiseki-fwbuild configs/printers/trident-manta-ebb36.kdl --device main --flash --elf ... --yes on bigfoot found trident-manta, sent kiseki/bootloader/enter ('main: entering Katapult'). The board reset: USB disconnect at 21:12:28, re-enumeration at 21:12:29, and the reset cause went from power+software to software only. But it came straight back as 1209:0001 'Kiseki device' trident-manta, never as 1d50:6177 (dmesg shows no Katapult enumeration in between). The client: 'no Katapult device (USB id 1d50:6177) appeared on USB 1-1.4 ... within 10 s. Nothing was written', exit 1. The board kept running Kiseki with no fault. Raw: ~/proj/kiseki-docs/bench-results/hwtest-271/retry/05-second-flash.txt, 06-dmesg.txt.

Checked statically: KATAPULT_REQUEST_SLOT is at 0x2401fff8 in the ELF (nm), which is Katapult's H7 slot (AXI SRAM 0x24000000 + 0x20000 - 8, docs/katapult-interface.md 'STM32H723'). The D-cache is not enabled (only enable_icache in chip/h7.rs). boot.rs writes two 32-bit SeqCst stores, then SCB::sys_reset. So the address is right, and either the word does not survive the H7 system reset in the AXI SRAM (ECC / AXI write path), or Katapult does not see it (for example it does not read that slot on this build). docs/katapult-interface.md called the survival 'uncertain until tested (test 107)': now tested on the Manta, and it does not land.

Effect: an H723 board running Kiseki cannot be reflashed without hands (double-tap reset into Katapult, then --port ... --yes). The 1200-baud touch path is not tried for a same-schema image. Diagnosis needs a probe (read 0x2401fff8 just before the reset and in Katapult) or Katapult's source facts for the H7 entry path.
