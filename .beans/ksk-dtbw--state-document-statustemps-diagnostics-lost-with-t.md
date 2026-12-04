---
# ksk-dtbw
title: 'State document: status/temps diagnostics lost with the standalone path'
status: scrapped
type: feature
priority: normal
created_at: 2026-12-04T00:46:29Z
updated_at: 2026-12-04T01:41:07Z
parent: ksk-jlr9
---

Gap 2 of docs/binaries-proposal.md section 24 (slice 6, ksk-s4w3). Not in the daemon's state document or kiseki-cli status/temps: per-device clock model (ppm, uncertainty, samples) and the background clock-sample count; drivers not yet confirmed released; each heater's control mode and °C per ADC code; a fan forced on by the device; the simulated toolhead position (--sim). Smallest form: optional fields in DeviceState/HeaterState/FanState (kiseki-api, web fixture), rendered by kiseki-cli status/temps. The standalone code is in main's history, crates/kiseki-cli/src/machine_cmd.rs (status, temps).

Waiting on it: hwtest 180 (ksk-o6np, the fan shown forced). Clock figures are also read by kiseki-device clock (hwtests 007, 114, 212), which is unaffected.

## Reasons for Scrapping

Merged into ksk-5mvm ("Printer diagnostics in the state document", user decision 2026-12-03: the five gaps are built as one slice).
