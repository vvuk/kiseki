---
# ksk-yr89
title: 'Probe I2C: bus clear waits for SCL rise; poll period vs measured transfer time at slow rise'
status: completed
type: bug
priority: normal
created_at: 2026-12-01T21:37:31Z
updated_at: 2026-12-01T22:26:03Z
---

From the eddy-probe delta review (/tmp/claude-1000/-home-vladimir-proj-bullet/a8c6d3ca-8489-4d47-b279-af3c811b83bb/scratchpad/review-eddyprep-delta.md, findings 3 and 4). Firmware, so NOT fixed in the eddyfix docs round: do after the rp2040 branch lands (it reworks the probe driver).

- [x] (a) The 9-clock bus clear (fw/kiseki-fw-stm32/src/i2c_bus.rs:124-127, fw/kiseki-fw-support/src/i2c.rs:152-185) uses a fixed half bit of 330 cycles (5.2 us) and does not wait for SCL to rise: on the STM32 internal pull-ups (25-55 kOhm, 30-100 pF) SCL may not reach VIH within the high half, so the recovery clocks may not register at the slave and the scl_high checks can report SclStuck/SdaStuck on a free bus. Fix: after each release poll scl_high up to a bound (e.g. 50 us) before counting the half bit, or use a 20 us half bit when the build uses internal pull-ups. Needed before hardware test 102.
- [x] (b) At the slow-rise bit rate (about 60 kHz effective, 16-17 us bit) a poll (STATUS + DATA, about 2.4 ms) exceeds the 2 ms poll period chosen for 100 kHz (kiseki_proto::probe_timing assumes a 10 us bit). Decide: poll period (3 ms at 100 kHz) or derived from the measured transfer time; update stop latency (11.5-12 ms, 36 um at 3 mm/s), ProbeConfig::stop_latency_s, config test and docs/eddy-probe.md 'Latency budget and overshoot'. The 4 ms timeout and 26 ms stale bound still hold. Before hardware test 99.

2026-12-01 (user decision): the analyser is not moved to PA9/PA10 for the first run, so the real SCL period is not measured. Add: the firmware measures the duration of a STATUS+DATA poll (min/typical/max) and reports it in the probe status/log, so the bit rate and stop latency can be read without an analyser.

## Summary of Changes

(a) i2c::recover waits up to RISE_WAIT_US=50 us for each SCL release (and the final SDA) before counting the half bit; OpenDrainPair now delay_us + &mut reads; slow-rise host test. (b) Poll rule next_poll: max(scheduled+period, end+poll_gap_us) with gap = period/4; worst STATUS spacing max(P, T+G): 2.9 ms at 60 kHz effective, stop latency about 12 ms. (c) kiseki/eddy-probe/stats (0x32, EddyProbeStats: polls, min/typical/max duration, longest interval), fw-core PollStats, host eddy_probe_stats, shown by machine probe. Docs and hardware tests 93/102/195/213/217 updated. Not changed: host stop_latency_s (still 10 us bit).

ldc fix round: the bus clear's waits are now deadlines on the clock (`OpenDrainPair::now_us`, `i2c::wait_us`): half bit at least 5 µs, rise wait at least 50 µs before a line counts as held (were counts of loop passes: as short as 4 µs and 25 µs). `PollStats` renamed `EddyProbePollStats` (field `eddy_poll`); the endpoint only in images with the eddy probe (`Probes::EDDY_PROBE`).
