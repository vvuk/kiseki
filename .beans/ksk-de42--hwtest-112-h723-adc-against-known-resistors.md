---
# ksk-de42
title: "hwtest 112: H723: ADC against known resistors"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 112 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 112" or "#112" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** ADC3 bring-up by register (12-bit resolution,
  247.5-cycle sampling, calibration; register facts confirmed against
  ST's CMSIS/LL sources, behaviour not yet on hardware), channel numbers
  of PF3..PF7, the conversion sequencer (`kiseki_fw_support::adc_seq`).
- **Do:** fit 1 kΩ, 4.7 kΩ, 10 kΩ and 100 kΩ 1 % resistors in turn on TB,
  T0, T1, T2 (and T3: not reported, only check nothing breaks); read the
  thermal report raw sums (`kiseki-cli` thermal monitor or `call`), open
  input and shorted input too. Each channel gets a different resistor at
  the same time once (TB 1 kΩ, T0 4.7 kΩ, T1 10 kΩ, T2 100 kΩ).
- **Expected:** raw = 16 x 4095 x R / (R + 4700) within 1 % (each channel
  its own resistor: confirms the channel order TB, T0, T1, T2 and that no
  channel reads its neighbour); open input near full scale, short near 0;
  no `SensorStale`. A boot log line `ADC3 did not come up` or `ADC3 out
  of service`, or all readings stuck: stop; bean.
