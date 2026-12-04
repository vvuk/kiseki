---
# ksk-h5oc
title: "hwtest 054: Heater deadline: kill the host while heating"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 54 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 54" or "#54" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** partly done, `kill -KILL` only, at a 200 °C hold instead of 80 °C, judged by the thermistor (the board LEDs are not visible). A new bring-up 0.36 s after the kill already reported `device main held fault HostLost (System, StopMotion, detail 0) from a previous session; cleared` (the killed process closed the USB port, which ends the session at once), then target 0, duty 0 %, and the hotend fell 196.5, 196.6, 194.8, 191.5, 186.8 °C over 15 s. Not measured: the 2 s command deadline itself (the port close came first), the time from kill to heater off, the USB-pull variant.

- [ ] **Closes:** ksk-ps5w (deadline).
- **Needs:** 52.
- **Do:** start the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl`; from a second terminal
  `kiseki-cli gcode 'M104 S80'` and `kiseki-cli gcode 'M109 S80'`; while it
  holds 80 °C, `kill -KILL` the daemon (the host); watch the HE0 LED and a
  stopwatch. Repeat with the USB cable pulled instead (the daemon running).
- **Expected:** the LED goes dark at most 2.25 s after the kill (the last
  command's deadline is 2 s after the report it answered; USB pull: at
  once, the session ends), well before the 5 s host-loss timeout; the
  next bring-up (the daemon started again; `kiseki-cli log`) reports the
  latched `HostLost` fault and clears it.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
