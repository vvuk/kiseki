---
# ksk-eipv
title: 'H723 firmware: thermistors on ADC1/ADC2 (Manta M8P V2.0 TB/TH0..TH3)'
status: completed
type: task
priority: normal
created_at: 2026-12-06T03:42:16Z
updated_at: 2026-12-06T04:05:59Z
parent: ksk-ppoi
---

The H723 firmware reads thermistors on ADC3 only (kiseki_fw_support::chip::h723_adc3_channel lists PF3..PF10, the Octopus V1.1 H723's thermistor pins; fw/kiseki-fw-stm32/src/chip/h7.rs programs ADC3 with whole-register writes because its 12-bit register map differs from ADC1/ADC2). The BTT Manta M8P V2.0 (configs/boards/btt-manta-m8p-v2.0.board.kdl, ksk-jszm) has its five thermistors on ADC1/ADC2 inputs: TB PB1 (ADC12_INP5), TH0 PB0 (ADC12_INP9), TH1 PC5 (ADC12_INP8), TH2 PC4 (ADC12_INP4), TH3 PA7 (ADC12_INP7) (DS13313 Rev 5 Table 7; channel numbers to be checked against the datasheet and RM0468 Rev 3 before use). So no Manta image builds: `cargo build-fw btt-manta-m8p-v2.0 --board` and the Trident config's `main` device stop in build.rs with "thermistor `TB` on PB1: not an ADC3 input this build supports".

Needed: the H723 build drives ADC1 (16-bit, RM0468 ADC1/ADC2 chapter; embassy-stm32's v4 ADC driver may fit, or the same whole-register approach as ADC3) for boards whose thermistors are ADC1/ADC2 inputs, reporting 12-bit values on the wire (kiseki_fw_support::clock::adc_to_12bit already exists), with the ADC chosen per board from the pins (all thermistors on one ADC, or refuse a mix). Then build the Manta image and record its size and budget in fw/README.md, and add the Manta image to the AGENTS.md firmware block.

- [x] ADC1 channel table for the H723 (pins and INPx channels from DS13313, cited)
- [x] ADC1 bring-up and sequencing in chip/h7.rs (calibration, sample time for the 0.1 uF inputs), 12-bit on the wire
- [x] per-board ADC choice in kiseki-fw-support (tests)
- [x] Manta image builds; size in fw/README.md; AGENTS.md firmware block line
- [x] hwtest bean for the readings on the Manta (room temperature on TB/TH0, open and shorted inputs): hwtest 272, ksk-53ib

## Summary of Changes

- kiseki_fw_support::chip: h723_adc12_channel (DS13313 Rev 5 Table 7 p. 61; the tentative mapping was correct), H7Adc, h7_thermistor_adc (all ADC3, or all ADC1, else a build error); adc_parts uses it. build.rs sets cfg(h7_adc).
- fw/kiseki-fw-stm32/src/chip/h7/adc1.rs: ADC1 bring-up by register (block reset, DEEPPWD exit, regulator, offset + linearity calibration, BOOST 10, 16 bit, 64.5-cycle sampling, PCSEL, read-back check of every configuration register), conversions through adc_seq; adc_seq::wire_value refuses a DR wider than the resolution. ADC3 code unchanged (cfg-gated).
- Manta images build: board 138 604 B, trident main 138 028 B (35 % of 393 216) after the fix round. Octopus 137 520 B unchanged.
- Docs: fw/README.md, docs/thermal.md, user guide, status, hardware-test-queue, the Trident config header; AGENTS.md firmware block gains the Manta build-h7 and clippy-h7 lines.
- Fix round: ADEN set by read-modify-write keeping LINCALRDYW1..6, which must all read 1 after ADRDY (else no readings); LDORDY polled 1 ms after a 10 us wait, warning only (RM0468 leaves its availability open); a DR wider than 16 bits is Failure::Width and counts towards the out-of-service latch; boot log prints ADC1_CR and LDORDY; host tests for both.
- hwtest 272 (ksk-53ib: room temperature, 10 k / 1 k / 470 R precision resistors, neighbour pull, open/short, ADC1_CR at boot). Handoff: docs/handoff/ksk-eipv.md.
- Only hardware tests remain.
