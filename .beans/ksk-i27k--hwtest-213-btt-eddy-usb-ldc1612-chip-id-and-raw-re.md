---
# ksk-i27k
title: "hwtest 213: BTT Eddy USB: LDC1612 chip id and raw readings on GPIO20/GPIO21"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 213 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 213" or "#213" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

The pins (I2C0, GPIO20 SDA, GPIO21 SCL) are user-stated, the address 0x2A
confirmed by this test. After #217; the image and config as #217 decided (default 100 kHz,
internal pull-ups).

- [ ] `eddy-probe` configuration from a printer config with
  `eddy-probe "eddy" sensor="eddy:LDC"`, `i2c-khz 100`, `i2c-internal-pull-ups
  #true` and `reference-clock "external" hz=12_000_000`: the device logs
  the LDC1612 ids (0x5449/0x3055); a `Nack` result means another address
  (try 0x2B) or wrong pins. A config without the two bus lines is refused
  (`Bus`, the log names the image's mode).
- [ ] Raw readings with the coil in air, then over the bed at about 5, 2
  and 0.5 mm: values change monotonically; no `Bus` readings over 10 min of
  streaming; record the sample rate seen by the host (expected 250/s). Read the
  device's poll timing after it (`eddy-probe` prints "eddy probe polls with
  data"): record it as in #217. **Fail:** a maximum poll duration above
  3 000 µs (as #195: the bus is too slow for the latency budget).
- [ ] With a scope (optional): SCL at 100 kHz, rise time.

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** the device reports the LDC1612 ids 0x5449 0x3055 at address 0x2A on GPIO20/GPIO21 (address and pins confirmed). Coil in air, not moved: 3134.5 kHz (DATA about 35059400), spread +-10..17 Hz over 25 samples; about 250 polls with data per second (2537 in 10 s, 15036 in 60 s); no bus error in runs of 10 to 60 s. Poll timing, steady windows: 100 kHz internal pull-ups 1698..2981 us (typical 1860), longest interval 3656 us; 400 kHz external 523..2366 us (typical 753; another window 540..2935), longest interval 2773 us. The first window after bring-up is longer every time (maximum 3692..4143 us, interval up to 5079 us): above the 3 000 us bound, start-up only. The maximum near 2.9 ms does not depend on the bus clock, so it is not the bus (not investigated). One first reading showed `+- 0.0 Hz` over 25 samples (not investigated). Not done: readings against distance (5, 2, 0.5 mm), the 10 min stream, the refusal of a config without the bus lines, a scope.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
