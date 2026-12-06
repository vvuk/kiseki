---
# ksk-53ib
title: 'hwtest 272: Manta M8P V2.0: thermistor readings on ADC1 (room temperature, precision resistors, open and shorted inputs, ADC1_CR at boot)'
status: todo
type: task
created_at: 2026-12-06T03:59:22Z
updated_at: 2026-12-06T05:30:00Z
parent: ksk-ucrl
blocked_by:
    - ksk-2iew
    - ksk-quf1
---

Hardware test 272 (Trident printer). Implementation: ksk-eipv (H723 thermistors on ADC1).

Numbering: 272 is the next free number after main's hwtest 269 (ksk-bmh6) and the manta-board branch's hwtest 270 (ksk-quf1) and 271 (ksk-2iew).

Needs the Manta running Kiseki (hwtest 271, first boot) and its board facts (hwtest 270, ksk-quf1).

- [ ] **Closes:** ADC1 bring-up by register on the H723 (`fw/kiseki-fw-stm32/src/chip/h7/adc1.rs`: ADC1/2 block reset, DEEPPWD exit, regulator and LDORDY, offset + linearity calibration, BOOST = 10 at a 16 MHz kernel clock (8 MHz analog), 64.5-cycle sampling, 16-bit results reported as 12 bit, enable by read-modify-write that keeps LINCALRDYW1..6, configuration and LINCALRDYW bits read back), the channel table PB1 INP5 (TB), PB0 INP9 (TH0), PC5 INP8 (TH1), PC4 INP4 (TH2), PA7 INP7 (TH3, held off by the wire's four-channel limit) from DS13313 Rev 5 Table 7, and the conversion sequencer (`kiseki_fw_support::adc_seq`) on ADC1.
- [ ] **Do:**
  1. With the image of `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` running and the bed thermistor on TB, read the thermal reports (raw sums and temperatures: `kiseki-cli` thermal monitor, or `call`) with everything at room temperature.
  2. Boot-time ADC1_CR: from the boot log line `ADC1: CR 0x........ after ADRDY, LDORDY ...` (defmt, probe-rs attached) and, independently, with probe-rs reading ADC1_CR (0x4002_2008: ADC1 base 0x4002_2000, CR offset 0x08; RM0468 Rev 3 Table 7 "Register boundary addresses", p. 136, and 28.6.3) once after boot with the firmware running. Read only; write nothing.
  3. Precision resistors (0.1 %) on TH0 in turn, PT1000 jumper J16 off, no heater on TH0: 10 kΩ, 1 kΩ, 470 Ω.
  4. Neighbour pull: 470 Ω on TH0 and TH1 (the next channel converted after TH0, PC5 INP8) open; record both. Then 470 Ω on TH1 with TH0 open; record both.
  5. Open input: TH1/TH2 with nothing fitted. Shorted input: a wire across TH0's connector for a few seconds with no heater configured on it (or the heater off).
- [ ] **Expected:**
  - Boot log without `ADC1 did not come up`, `ADC1 out of service` or `wider than 16 bit`.
  - ADC1_CR bits 27:22 (LINCALRDYW1..6) all 1, ADEN (bit 0) 1, ADVREGEN (bit 28) 1, BOOST (bits 9:8) = 10, ADCALLIN (bit 16) 1, DEEPPWD (bit 29) 0, so CR = 0x1FC1_0201. Record LDORDY (logged; a `LDORDY not set` warning means the part does not report it: record and say so).
  - TB and a fitted TH0 read room temperature (within 2 °C of a reference thermometer).
  - Raw sums (16 x 4095 x R / (R + 4700), within 1 % of full scale 65 520, i.e. ±655): 10 kΩ 44 571; 1 kΩ 11 495; 470 Ω 5 956.
  - Neighbour pull: the open neighbour reads full scale (raw near 65 520, within 1 %) with the 470 Ω on the other input; the 470 Ω input reads the same as in step 3 within 1 %.
  - A warm finger on the TB thermistor raises only TB.
  - Open input: raw near 16 x 4095 (full scale), shown as colder than `min-temp`: a `SensorRange` fault when a heater uses it, an "open" warning for a standalone sensor. Shorted input: raw near 0, hotter than `max-temp + 40 °C`: `SensorRange`.
  - No `SensorStale` on any channel during 10 minutes of reports.
- [ ] **Record:** the raw sums of each case, ADC1_CR as logged and as read by probe-rs (bits 27:22 called out), LDORDY, the boot log lines about the ADC, and if a reading is wrong, which channel it matches instead (a wrong INPx would show as one input reading another's value). Note: pin leakage (up to ±250 nA through up to 9.44 kΩ, DS13313 Rev 5 I/O static characteristics) can account for up to about 3 LSB12 (48 in the raw sum) of the error.

**Result 2026-12-05 (bench agent): NOT RUN.** The Manta has no running image: the flash of hwtest 271 failed (bug ksk-n7vv). Finding about the command for step 1: `kiseki-device` has no read-only command that prints `kiseki/thermal/report` (`call` covers endpoints only, not topics). The only documented path, `kiseki-printer` + `kiseki-cli thermal monitor`, brings the machine up. That needs toolhead 0 and configures drivers. Before step 1 can run as a read-only check, it needs either a `kiseki-device` thermal watch or a printer config with only the Manta and its temperature sensors. Steps 2 (probe-rs ADC1_CR) and 3 to 5 (resistors, shorts) need a probe or hands on the board. `~/proj/kiseki-docs/bench-results/RESULTS-hwtest-271.md`.

**Note 2026-12-05 (hwtest 132, bench agent):** cold readings through the daemon (`kiseki-cli temps`, main a01fda16e08d4444, printer idle, no reference thermometer): Manta TB (bed, ntc-100k-3950, 4.7 kΩ) 21.4 °C; EBB36 TH0 (hotend, declared ntc-100k-3950, PT1000 jumper off) 19.7 °C; 0.15 °C per ADC code at this temperature. Both plausible room temperature. No other Manta sensor is in the config, so TH0..TH3 were not read. Raw sums not available through `kiseki-cli temps`. `RESULTS-hwtest-132.md`.
