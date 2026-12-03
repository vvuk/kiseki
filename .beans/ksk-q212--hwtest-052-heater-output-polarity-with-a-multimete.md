---
# ksk-q212
title: "hwtest 052: Heater output polarity with a multimeter, BEFORE connecting a heater"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 52 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 52" or "#52" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** PASSED by the thermistors, heaters connected (user decision 2026-12-02: no meter or LED measurement; the board's LEDs are not visible under the printer). Bring-up with no target, 30 s: hotend 23.5..23.6 °C, bed 23.4..23.5 °C, duty 0 %. `heat hotend 40` for 5 s (duty 100 %): hotend 23.6 -> 29.8 °C; after `heat hotend 0`: 35.7 °C at 3 s, 37.5 °C at 6 s, 37.9 °C at 10 s (rise ending); bed 23.4..23.7 °C throughout. HB with a target was not exercised here (bed heat-up: test 55).

- [x] **Closes:** ksk-ps5w (output polarity).
- **Needs:** heater cartridge and bed DISCONNECTED (screw terminals
  empty), 24 V on, multimeter on the HE0 and HB terminals.
- **Do:** power up, `$M "temps"` (no target), measure both terminals for
  10 s; then `$M "heat bed 40; sleep 5; temps; heat bed 0; sleep 2"`
  measuring HB, and the same with `heat hotend 60` measuring HE0.
- **Expected:** 0 V on both at boot and with no target (the outputs are
  held inactive from the first instruction after init; the indicator LEDs
  stay dark). With a target the meter shows the supply voltage (a DC
  meter averages the 100 ms time-proportioning to about the supply on
  bang-bang full power) and the LED lights; after `heat ... 0` it reads 0
  within 0.3 s. Any voltage at boot: STOP, do not connect a heater
  (wrong active level in the board file).

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
