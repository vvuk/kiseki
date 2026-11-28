---
# ksk-g84e
title: 'Eddy-current Z probe: LDC1612 over I2C on the SKR Mini (frequency-threshold homing, calibration run)'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T01:37:13Z
updated_at: 2026-11-28T01:38:06Z
parent: ksk-ppoi
---

User request 2026-11-27. The Ender 3 has X/Y switches but Z is an eddy-current sensor: a bare LDC1612 coil board wired to the SKR Mini's I2C pins. Scope now: basic support only: (1) firmware I2C driver for the LDC1612 and a sampling task, (2) a frequency-threshold trigger usable as a homing trigger source (stop groups), (3) a calibration run that moves Z and records the frequency-to-height map, (4) Z homing with it from the printer config. No tap support for now.

Reference (user decision 2026-11-27): the user's own eddy-ng at ~/proj/k/ng/eddy-ng may be read in full as a reference (user-granted exception to the clean-room rule; the user chose 'whole directory' knowing three files there also carry Klipper/BIQU copyright). Coordinator's handling: code is written fresh for Kiseki, nothing ported line by line from the three mixed-copyright files (sensor_ldc1612_ng.c, ldc1612_ng.py, probe_eddy_ng.py); chip facts cited from TI's LDC1612 datasheet. Nothing else under ~/proj/k may be read (it is a Klipper tree).
