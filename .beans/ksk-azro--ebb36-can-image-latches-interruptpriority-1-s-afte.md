---
# ksk-azro
title: 'EBB36 CAN image latches InterruptPriority 1 s after boot: NVIC line 21 (TIM16/FDCAN1_IT0) not at the scheme level'
status: todo
type: bug
priority: critical
created_at: 2026-12-06T03:02:30Z
updated_at: 2026-12-06T03:02:30Z
---

Found by hwtest 268 (ksk-yods), 2026-12-05, main 2669635c: the first boot of a Kiseki EBB36 image on real hardware (Trident toolhead 1, EBB36 V1.2, board-mode image id trident-ebb36-t1, link can 1 Mbit/s, log off, build hash 0xdff0651322b01d1d, flashed via Katapult over CAN). The board boots, joins CAN and answers Identify, but reports
  Fault { source: System, code: InterruptPriority, severity: Shutdown, tick: 8038080, detail: 22 }
  'locked out until reset: interrupt priorities differ from the firmware's scheme'.
tick 8,038,080 at 8 MHz = 1.005 s after start (the re-check once the drivers have been created). By kiseki_fw_support::irq_prio::fault_detail, detail 22 = first wrong line 21 + 1, top bit clear (SysTick correct). On the STM32G0B1, NVIC line 21 is the shared TIM16 / FDCAN1_IT0 vector: the CAN driver's interrupt (Embassy's FDCAN binding, or our own setup) ends up at a level other than the scheme's 2. Every CAN image is affected (the SKR images use USB, which is why this was not seen before). Motion, enables and heating are refused until reset, so the EBB36 is unusable. Reproduce: flash any EBB36 CAN image, `kiseki-device --can can0 --id <id> identify`. A debug-probe log (logging-on image with a free status pin) would show the 'interrupt priorities read back' line with the full read-back. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-268.md.
