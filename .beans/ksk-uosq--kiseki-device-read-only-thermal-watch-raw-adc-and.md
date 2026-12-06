---
# ksk-uosq
title: 'kiseki-device: read-only thermal watch (raw ADC and temperatures without a bring-up)'
status: todo
type: feature
created_at: 2026-12-06T04:42:53Z
updated_at: 2026-12-06T04:42:53Z
---

Found by hwtest 271 (2026-12-05): kiseki-device has no read-only way to show a device's thermistor readings: `call` reaches endpoints, not topics, so kiseki/thermal/report is only visible through a kiseki-printer bring-up, which configures drivers and needs every device of the config. Board checks (hwtest 272 on the Manta, room-temperature and resistor readings; any new board) need a command that subscribes to the thermal report topic and prints raw codes per channel (and, with --config, the converted temperatures), touching no output.

- [ ] kiseki-device subcommand (e.g. `thermal --watch [--count N]`) printing raw 12-bit codes per ADC channel, read-only
- [ ] optional --config/--device to convert with the configured sensor curves
- [ ] docs/user/04-talking-to-a-device.md; hwtest 272 (ksk-53ib) names the command
- [ ] test against the simulated device
