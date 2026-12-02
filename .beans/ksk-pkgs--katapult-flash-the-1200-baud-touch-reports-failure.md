---
# ksk-pkgs
title: 'Katapult flash: the 1200-baud touch reports failure (Broken pipe) although the board entered Katapult'
status: todo
type: bug
created_at: 2026-12-02T21:57:33Z
updated_at: 2026-12-02T21:57:33Z
---

Hardware session 2026-12-02, first Katapult flash of the SKR Mini E3 V3.0 on hardware (test 231's path, image on another schema, `--accept-unknown-state`): `error: main: the 1200-baud touch failed (...: Broken pipe). Nothing was reset`, exit 2. The board HAD reset: it was in Katapult (`usb-katapult_stm32g0b1xx_...`, 1d50:6177) on the same port. The firmware resets on DTR falling at 1200 baud, so the DTR-down request in `SystemEnv::touch_1200` (`crates/kiseki-flash/src/env.rs`) fails with EPIPE as the device leaves the bus. Recovery worked: the same command with `--port <katapult node> --yes` flashed it (5.9 s), came back with the config's hash.

- [ ] An error of the DTR-down write (the device gone) is not a failure: go on to the wait for Katapult on the port path, which decides
- [ ] The message never says 'Nothing was reset' after the port was opened at 1200 baud
- [ ] Test with a fake port whose DTR-down fails; hardware re-check
