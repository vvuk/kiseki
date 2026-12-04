---
# ksk-o1yy
title: 'hwtest 190: First light: the eddy config on the real device, drivers off (needs the user)'
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T01:46:56Z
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
  offset is user-stated, check it with a ruler); start the daemon
  `kiseki-printer --config configs/printers/ender3-eddy-hwtest.kdl` (never
  enables) and from a second terminal `kiseki-cli eddy status`
  with the coil in free air (lifted well away from any metal), then held
  by hand about 10, 5, 3, 2 and 1 mm above the sheet, `kiseki-cli eddy
  status` at each; `kiseki-cli log` for the bring-up's messages; stop the
  daemon with Ctrl-C.
- **Expected:** bring-up prints no probe warning (daemon output and
  `kiseki-cli log`) and `eddy status` shows ids
  0x5449 0x3055, "not calibrated", and a reading: in free air FAR
  (amplitude-high) or a steady frequency; near the sheet a frequency that
  rises as the coil gets closer, no error flags at 1 to 5 mm. Record the
  free-air frequency (or FAR) and the frequency at each height: they are
  the input for the plausibility span check in 194. No motor energised
  at any time.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

## Reasons for Scrapping

The EXP1 bare-coil probe wiring and its config `ender3-eddy-hwtest.kdl` are gone (user decision 2026-12-03, ksk-67cr): the printer probes with the BTT Eddy USB (`configs/printers/ender3-skr-mini-eddy.kdl`). This test only makes sense for the coil on EXP1.8/EXP1.6.
