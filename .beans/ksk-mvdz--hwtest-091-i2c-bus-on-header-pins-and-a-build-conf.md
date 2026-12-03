---
# ksk-mvdz
title: "hwtest 091: I2C bus on header pins and a build/config mismatch"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 91 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 91" or "#91" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the `scl=`/`sda=` form (`EddyProbeBus::Pins`), once the
  firmware drives a bus there.
- **Do:** the user's wiring (EXP1.8/EXP1.6), `i2c-bus "probe"
  scl="main:EXP1.8" sda="main:EXP1.6" { speed-khz 100; internal-pull-ups
  #true }` and `eddy-probe "eddy" bus="probe"` (ksk-i5di), `machine "eddy-probe"`.
- **Image:** `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main`
  (the config's bus, clock and pull-ups).
- **Expected:** chip ids read. A device-side `Bus` refusal ("built for another
  I2C bus than the config's") is now reachable only with an image built for
  OTHER options than the config, and the build-hash check refuses such an image
  first, at bring-up, with the `runs firmware that was not built for this config`
  text (the host never gets to configure the probe). So the `Bus` path
  (defence in depth, `docs/eddy-probe.md`) is exercised by running the config
  with `--allow-firmware-mismatch` against the other image: build once without
  the probe options (`cargo build-fw btt-skr-mini-e3-v3.0 --board`, bus
  PB6/PB7), run `kiseki-cli --config ... --allow-firmware-mismatch machine
  "eddy-probe"`: a WARNING line with both hashes, then configuration is refused
  `Bus` with the host message naming the eddy-probe option, and the device log
  names the pins it was built for (PB6/PB7); Z homing refuses with that message.
  Without the flag the same image ends at bring-up with the build-hash refusal.
- **Also (bus clock and pull-ups):** OBSOLETE since ksk-i5di: the clock and
  pull-ups are no longer in the image, so there is no mismatch to refuse;
  test 246 covers switching them at run time instead.
