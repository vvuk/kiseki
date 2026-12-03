---
# ksk-pkgs
title: 'Katapult flash: the 1200-baud touch reports failure (Broken pipe) although the board entered Katapult'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T21:57:33Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware session 2026-12-02, first Katapult flash of the SKR Mini E3 V3.0 on hardware (test 231's path, image on another schema, `--accept-unknown-state`): `error: main: the 1200-baud touch failed (...: Broken pipe). Nothing was reset`, exit 2. The board HAD reset: it was in Katapult (`usb-katapult_stm32g0b1xx_...`, 1d50:6177) on the same port. The firmware resets on DTR falling at 1200 baud, so the DTR-down request in `SystemEnv::touch_1200` (`crates/kiseki-flash/src/env.rs`) fails with EPIPE as the device leaves the bus. Recovery worked: the same command with `--port <katapult node> --yes` flashed it (5.9 s), came back with the config's hash.

- [x] An error of the DTR-down write (the device gone) is not a failure: go on to the wait for Katapult on the port path, which decides
- [x] The message never says 'Nothing was reset' after the port was opened at 1200 baud
- [x] Test with a fake port whose DTR-down fails
- [x] Hardware re-check: tracked in hwtest 231 (ksk-h0d7, todo)

## Summary of Changes

`Env::touch_1200` returns `Ok(Some(error))` when a DTR request fails after the port was opened at 1200 baud (`Err` only when the port could not be claimed or opened). `katflow` reports that error, says the board may be resetting and goes on to the wait for Katapult on the USB path, which decides; 'Nothing was reset' is said only when nothing was sent. Three tests in `tests_katapult.rs`. Not re-run on hardware.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 231 (ksk-h0d7, todo)

Completion (2026-12-02):

Code, tests and docs were done; only hardware checks remained. Completed 2026-12-02 when hardware tests became beans: hardware verification tracked in hwtest 231 (ksk-h0d7).
