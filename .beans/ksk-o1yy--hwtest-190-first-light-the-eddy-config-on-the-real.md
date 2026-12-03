---
# ksk-o1yy
title: "hwtest 190: First light: the eddy config on the real device, drivers off (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 190 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 190" or "#190" mean this bean).

Implementation: ksk-qp36

**Image:** the config's image, `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** the host's probe bring-up against a real device
  (`EddyProbeRt::connect` has only run on the simulator) and the `eddy-probe`
  readout with nothing moving (ksk-qp36 prerequisites).
- **Equipment:** the Ender 3, SKR with the image from the section header
  (`cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main`; the 100 kHz and internal pull-ups come from its `i2c-bus` at run time since ksk-i5di), coil board wired (195, 90), the
  carriage resting on the bed or a block (motors never enabled); a
  ruler or feeler stack; a steel sheet.
- **Do:** `configs/printers/ender3-eddy-hwtest.kdl` (no placeholder left; the
  offset is user-stated, check it with a ruler); `kiseki-cli --config
  configs/printers/ender3-eddy-hwtest.kdl machine "eddy-probe"` (does not enable)
  with the coil in free air (lifted well away from any metal), then held
  by hand about 10, 5, 3, 2 and 1 mm above the sheet, `eddy-probe` at each.
- **Expected:** bring-up prints no probe warning and `eddy-probe` shows ids
  0x5449 0x3055, "not calibrated", and a reading: in free air FAR
  (amplitude-high) or a steady frequency; near the sheet a frequency that
  rises as the coil gets closer, no error flags at 1 to 5 mm. Record the
  free-air frequency (or FAR) and the frequency at each height: they are
  the input for the plausibility span check in 194. No motor energised
  at any time.
