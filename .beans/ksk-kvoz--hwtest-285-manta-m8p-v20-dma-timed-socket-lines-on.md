---
# ksk-kvoz
title: 'hwtest 285: Manta M8P V2.0: DMA-timed socket lines on all sockets, reads during motion'
status: todo
type: task
priority: normal
created_at: 2026-12-06T22:35:08Z
updated_at: 2026-12-06T22:35:18Z
parent: ksk-ucrl
blocked_by:
    - ksk-2iew
---

Hardware test 285 (references like "test 285" or "#285" mean this bean).

Implementation: ksk-exc3

- [ ] **Closes:** the DMA-timed socket lines on every Manta M8P V2.0 socket (Mn_CS: PC13, PE3, PB9, PB5, PG14, PG10, PD5, PC6; ports B to G through DMA2; PC13 a backup-domain pin with 3 mA drive behind the level shifter) and reads during motion on the Trident's modules.
- **Equipment:** Manta M8P V2.0 (the Trident main board) with TMC2209 modules in UART mode, motor power on; logic analyser for (c).
- **Do:** (a) for each socket with a module: `$DEVICE driver read N IOIN` 200 times; (b) move the Trident's A/B (and Z) and read DRV_STATUS and SG_RESULT of every moving module at 100/s during the moves; (c) analyser on M1's CS (PC13) during reads: bit times and levels on both sides of the level shifter.
- **Expected:** (a) no errors on any socket; (b) every read succeeds during motion, SG_RESULT varies with speed and load; motion unaffected (no `Late` fault, tick statistics as without reads); (c) bits 8.68 us +- 0.2 us, clean low levels on PC13 (against the shifter's pull-ups) on both sides.

## Result 2026-12-06 (coordinator, main 81afe167): (a) passed; (b), (c) not run

(a) `driver read N ioin` 200 times on each of M1..M5 (the Trident's modules): 1000/1000 ok, version 0x21; GCONF/CHOPCONF match the config. (b) partly: `STALLGUARD_TUNE` read TSTEP + SG_RESULT of M1 and M2 every 10 ms during 150-182 mm moves (311 and 361 samples at speed) and during 10 stall moves on X, with no read error; DRV_STATUS during motion and the tick statistics with reads not recorded. (c) needs the analyser. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).
