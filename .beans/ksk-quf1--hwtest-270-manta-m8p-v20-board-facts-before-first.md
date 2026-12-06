---
# ksk-quf1
title: 'hwtest 270: Manta M8P V2.0: board facts before first Kiseki power-up'
status: scrapped
type: task
priority: normal
created_at: 2026-12-06T03:42:35Z
updated_at: 2026-12-06T04:34:55Z
parent: ksk-ucrl
---

Hardware test 270 (Trident printer). Implementation: ksk-jszm.

Closes the UNVERIFIED items and the safety-relevant pin facts of configs/boards/btt-manta-m8p-v2.0.board.kdl, before any Kiseki image runs on the Trident's Manta (the model is hwtest 074 for the Octopus). No Kiseki firmware is needed; the board stays on its current firmware or in Katapult/DFU (pins hi-Z). Read the board file's comments first: every fact below cites [SCH] pages there.

- [ ] **Equipment:** magnifier, multimeter, the board with main power (no motor, heater or fan loads connected; driver modules may stay in the sockets), the compute module may stay fitted.
- [ ] **Do (markings):** read the MCU marking (STM32H723ZET6 expected) and the crystal Y2 marking (25 MHz expected); note the board revision on the silkscreen (V2.0; the schematic lists V2.0.1 with only a USB-shell resistor change).
- [ ] **Do (gates at reset):** with the MCU held in reset (RESET button K3 held) or sitting in Katapult (all Kiseki pins hi-Z), measure each heater output (BED-OUT, HE0..HE3) and each fan output (FAN0..FAN4, IND Or FAN with its jumper on FAN) across the connector with a load-free meter: all off. Measure the 74HCT365 inputs (U20/U21 side of R88..R110, or the MCU pins PF5, PA0, PA1, PA3, PA5, PF7, PF9, PF6, PF8, PA4, PB11) to GND: about 0 V (10K pull-downs). FAN5/FAN6 PWM pins (header pin 1 of P18/P20): about 0 V.
- [ ] **Do (EN at reset):** with the MCU in reset, measure every socket's EN line on the module side (socket pin EN of M1..M8) and on the MCU side (PC14, PE4, PE0, PB6, PG15, PG11, PD6, PD2) to GND: module side about 5 V, MCU side about 3.3 V (470R and 806R pull-ups through the ES3400 shifters). Any socket reading low means its module could enable at reset: stop.
- [ ] **Do (PC13/PC14 drive):** later, with a Kiseki image (blocked by ksk-eipv), drive M1's EN (PC14) low and measure it at the MCU pin and at the module's EN: DS13313 Rev 5 Table 53 (p. 130) specifies PC13..PC15 only to 3 mA and the shifter's pull-ups load the line with about 13 mA. Expected below about 1.0 V on the module side (TMC2209 VIL at 5 V VIO). Repeat for M1's UART line PC13 during a register read (scope: clean low level).
- [ ] **Do (pulls):** measure PD14 (PS-ON) and PB10 (5V-DET) to 3.3 V and to GND: no external pull expected. PD13 (Probe pin 1) to 3.3 V: 10K. PD8 (IND-DET) to GND: about 6.9K (4.7K + 2.2K through the optocoupler emitter path).
- [ ] **Do (status LED):** in Katapult or reset, note the LED D22 state; with an image (later), PC3 low = on.
- [ ] **Do (DIAG jumpers):** with M1-DIAG and M2-DIAG fitted and a TMC2209 module in M1 and M2, check continuity from the module's DIAG pin to the MCU pin (M1: PF4, M2: PF3; through the jumper, no resistor expected on the module side of the 1K), and with the jumper removed: open. The schematic shows only jumper pin 2 on Mn-STOP-Det; pin 1's net Mn-DIAG appears once and the socket symbol has no DIAG pin, so the board file marks the module-to-jumper link UNVERIFIED (finding of the ksk-jszm review; [MAN p. 11]). The Trident's sensorless X/Y depends on it.
- [ ] **Do (IND-DET jumper JP1):** with JP1 open and fitted, measure from P10 pin 3 (signal) to VCool: 4.7K expected with JP1 fitted ([SCH p. 5] labels JP1 "NPN"; [MAN p. 17-18] says NPN needs no jumper). Record which; not needed by the Trident.
- [ ] **Do (labels):** read the silkscreen of the two Motor3 connectors (M3A/M3B in the schematic) and the Probe header pin order against the board file (1 PD13, 2 GND, 3 PD12, 4 5V, 5 GND).
- [ ] **Expected:** chip and crystal as in the board file; every heater and fan output off with its gate pin undriven; every EN high at reset on both sides; PS-ON and 5V-DET float; LED active-low. Record the PC14 low level. DIAG continuity on M1/M2 through the jumpers; JP1 as measured. Any difference from the board file: fix the board file (and its hash) before the first Kiseki flash.

## Reasons for Scrapping
User decision 2026-12-05: no meter checks before the first Kiseki flash of the Manta. The board facts come from BTT's schematic and the owner's working printer config; the first boot (hwtest 271) proceeds without this test.
