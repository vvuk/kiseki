---
# ksk-azb8
title: 'Eddy probe: temperature compensation'
status: scrapped
type: feature
priority: normal
created_at: 2026-11-28T01:53:35Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

Deferred from ksk-g84e. The frequency-to-height map drifts with coil and bed temperature (eddy-ng recommends calibrating with the bed at 50-60 C). Gather data first: hardware test 104 'thermal drift observation'; then a compensation model (coil temperature sensor or per-temperature maps).

## Details from the eddy fix round (2026-11-27)

- Magnitude: eddy-ng's docs (`tap.md`) say the sensor height and the
  kinematic height, hot vs. the calibration temperature, "can differ,
  usually by less than 1mm"; its probe homing is called coarse and it
  corrects with a tap offset (nozzle contact) instead of a model.
- Kiseki today: not detected. The trigger and the stationary reading use
  the same map, so a drifted map passes the -0.5/+0.25 mm agreement window
  (`AGREE_BELOW/ABOVE`) and Z is set off by the drift; the first layer can
  be pressed into the bed or float. Documented in docs/eddy-probe.md
  ("Temperature drift") and the Ender 3 config; users told to calibrate and
  home at one consistent temperature.
- Options: (1) a config `z-offset` as a stopgap, (2) record the bed and
  hotend temperatures in the calibration file and warn on homing when they
  differ by more than N C, (3) per-temperature maps or a coil-temperature
  sensor model, (4) a tap-style nozzle-contact reference (out of scope by
  user decision for now). Data first: hardware test 104.

## Reasons for Scrapping

User decision 2026-12-01: temperature compensation is not wanted; the drift is ignored. Calibration and homing are done at whatever temperature the user chooses, with no compensation (docs/eddy-probe.md 'Temperature drift', docs/decisions.md). Hardware test 104 stays as information only.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 104 (ksk-rsqz, todo)
