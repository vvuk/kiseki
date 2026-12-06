---
# ksk-eipv
title: 'H723 firmware: thermistors on ADC1/ADC2 (Manta M8P V2.0 TB/TH0..TH3)'
status: todo
type: task
created_at: 2026-12-06T03:42:16Z
updated_at: 2026-12-06T03:42:16Z
parent: ksk-ppoi
---

The H723 firmware reads thermistors on ADC3 only (kiseki_fw_support::chip::h723_adc3_channel lists PF3..PF10, the Octopus V1.1 H723's thermistor pins; fw/kiseki-fw-stm32/src/chip/h7.rs programs ADC3 with whole-register writes because its 12-bit register map differs from ADC1/ADC2). The BTT Manta M8P V2.0 (configs/boards/btt-manta-m8p-v2.0.board.kdl, ksk-jszm) has its five thermistors on ADC1/ADC2 inputs: TB PB1 (ADC12_INP5), TH0 PB0 (ADC12_INP9), TH1 PC5 (ADC12_INP8), TH2 PC4 (ADC12_INP4), TH3 PA7 (ADC12_INP7) (DS13313 Rev 5 Table 7; channel numbers to be checked against the datasheet and RM0468 Rev 3 before use). So no Manta image builds: `cargo build-fw btt-manta-m8p-v2.0 --board` and the Trident config's `main` device stop in build.rs with "thermistor `TB` on PB1: not an ADC3 input this build supports".

Needed: the H723 build drives ADC1 (16-bit, RM0468 ADC1/ADC2 chapter; embassy-stm32's v4 ADC driver may fit, or the same whole-register approach as ADC3) for boards whose thermistors are ADC1/ADC2 inputs, reporting 12-bit values on the wire (kiseki_fw_support::clock::adc_to_12bit already exists), with the ADC chosen per board from the pins (all thermistors on one ADC, or refuse a mix). Then build the Manta image and record its size and budget in fw/README.md, and add the Manta image to the AGENTS.md firmware block.

- [ ] ADC1 channel table for the H723 (pins and INPx channels from DS13313, cited)
- [ ] ADC1 bring-up and sequencing in chip/h7.rs (calibration, sample time for the 0.1 uF inputs), 12-bit on the wire
- [ ] per-board ADC choice in kiseki-fw-support (tests)
- [ ] Manta image builds; size in fw/README.md; AGENTS.md firmware block line
- [ ] hwtest bean for the readings on the Manta (room temperature on TB/TH0, open and shorted inputs)
