---
# ksk-o6np
title: "hwtest 180: Temperature sensor and cooling fan (ksk-k4bt)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 180 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 180" or "#180" mean this bean).

Implementation: ksk-k4bt

**Image:** the config's image of the config that is run (for the Trident config: one per device as in #132; for the Ender, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` or an edited copy built the same way).

Host-side law on existing device mechanisms (thermal reports, `fan/set`,
`FanLink`). Needs a board with a spare thermistor input and fan output
(SKR Mini E3 V3.0: none spare with a hotend and bed configured; use the
Octopus T2 + FAN1 of `configs/printers/trident-octopus-ebb36.kdl`, or a config
without a bed heater and its `THB` + `FAN2`), a 100 k NTC that can be
warmed by hand or a hot-air source, a fan or a meter/analyser on the fan
output.

- [ ] The daemon `kiseki-printer --config configs/printers/<x>.kdl` running, `kiseki-cli temps`/`kiseki-cli status`: the
  sensor reads room temperature within 2 °C of a reference thermometer;
  fan off.
- [ ] Warm the thermistor slowly through 35 °C: the fan starts at about
  30 % (analyser: 30 % duty at 100 Hz or the board's `pwm-hz`); at 40 °C
  about 65 %; at 45 °C and above 100 %. Hold it above 45 °C for five
  minutes: no fault, fan at 100 %.
- [ ] Above 50 °C (`target + 5`): `kiseki-cli status` shows the fan `(forced on by the device: ...)` (device
  backstop). Kill the host process (`kill -KILL` the daemon) while above 50 °C: the fan stays at
  full; let the thermistor cool below 50 °C: the fan returns to the last
  duty the host sent (stated behaviour).
- [ ] With `max-duty 0.5` and a smaller `target` (e.g. 40, `min-temp` 30)
  and heat the thermistor past `target + 5`: the fan stays at 50 % (no
  `forced`, no hunting between 50 % and 100 %), the cap is honoured and
  the temperature simply rises; kill the host (`kill -KILL` the daemon): the fan keeps 50 % (no
  device backstop for a capped fan, bean ksk-8e93).
- [ ] With the sensor on another board than the fan (Trident: `cool
  "hotend"` on a main-board fan): at start no warning and no burst at full
  speed within the first 2 s; unplug the toolhead board's CAN: within
  about 1.5 s the fan runs at full with a warning.
- [ ] Let it cool: the fan stays at 30 % down to 33 °C, then stops, and
  does not restart until 35 °C.
- [ ] Unplug the thermistor: within 0.5 s the fan runs at full and a
  warning `temperature-sensor ... reads below min-temp` appears; the
  machine does not fault. Plug it back: `reading again`, fan back to the
  law. Short the input: same with `reads above max-temp`.
- [ ] With `max-temp 60` in the `cool` block: warm past 60 °C: machine
  fault within about 1.5 s naming the fan and `max-temp 60`.

Warnings (sensor, `cool` fan at its fault duty) reach the daemon's clients as `warn` events `thermal: ...` (live in `kiseki-cli console`, later in `kiseki-cli log`; slice 6 gap round). The fan's `forced` state is in `kiseki-cli status` (ksk-5mvm): `fan NAME: 100 % (forced on by the device: heater link or cooling backstop)`; `fans[].forced` in the state document.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
