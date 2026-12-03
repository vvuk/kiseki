---
# ksk-xufc
title: "hwtest 045: Katapult still flashes after the IWDG was running"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 45 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 45" or "#45" mean this bean).

Implementation: ksk-898b

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd; images `btt-skr-mini-e3-v3.0 --board` with the board's id baked, watchdog on 0x4d890e3285aaca69, watchdog off 0x2834fa587458030c):** PASSED for the software entry: the IWDG does not survive the reset into Katapult on the STM32G0B1. After `kiseki-cli bootloader` on the watchdog-on image (polled every 0.29 s for 12 s, two rounds, the same both times): Kiseki device gone at 0.30 s, Katapult (1d50:6177) in `lsusb` at 0.59 s, its serial node at 0.88 s, still enumerated at every sample to 11.9 s; the first flash started after it had waited over 30 s and completed (watchdog-off image), then the watchdog-on image, the request and 10 s watch again, and a second flash completed. `identify` never showed `independent_watchdog: true`. Flashed with Kiseki's own Katapult client (`cargo build-fw ... --flash`, its first hardware run: four flashes, each back under the id with the expected build hash; it prints nothing after "entering Katapult" on success, and `--port` without a terminal needs `--yes`). Not done: the `stty` touch and the reset-button double press; the EBB36 (#88). The default for `katapult` builds is not flipped yet (ksk-6yzp).

- [x] **Closes:** ksk-898b ("Katapult with IWDG"); the UNVERIFIED reset fact
  in `docs/katapult-interface.md`. **When it passes, the default for
  `katapult` builds flips to watchdog on** (build.rs, fw/README,
  decisions.md). Since 2026-11-27 every board file assumes Katapult, so
  until this passes **no default image heats on any board** (override:
  `--config-node 'heat-without-watchdog #true'`). Repeat it on the EBB36 (CAN Katapult,
  #88) once it passes on the SKR.
- **Have an SWD probe on hand** (probe-rs can flash the board: `cd fw &&
  cargo run --release`). If the IWDG survives the reset, this test makes
  Katapult's software entry unusable for that image; see Recovery (power
  cycle + button/double-reset first, the probe last).
- **Setup:** as test 16 (Katapult installed); image built with
  `--config-node 'bootloader "katapult" offset=0x2000' --config-node 'firmware { watchdog #true }'` (the build prints
  the IWDG warning). `identify` shows `watchdog: true`.
- **Do:** `$CLI --serial $DEV bootloader`; then watch `lsusb` for **at
  least 10 s** before starting flashtool (twenty IWDG timeouts); then flash
  a **`--config-node 'firmware { watchdog #false }'`** Katapult image (so a failure here leaves a
  flashable board) and let it run to the end. If that worked, repeat with
  the `stty` touch (test 16) and with a reset-button double press.
- **Pass:** Katapult (1d50:6177) stays enumerated the whole 10 s and the
  flash completes. Then flash a `--config-node 'firmware { watchdog #true }'` image and repeat once
  more (bootloader -> wait 10 s -> flash) to confirm.
- **Failure looks like:** about 0.5 s after Katapult appears it vanishes
  again and the Kiseki device comes back (Katapult had already cleared its
  request slot, so after the IWDG reset the application starts);
  `identify` then shows `reset_cause` with `independent_watchdog: true`.
  Every later `bootloader` / stty touch ends the same way: this image can
  no longer be flashed through Katapult.
- **Recovery** (software cannot stop a started IWDG, RM0444 §28.3.1):
  (a) **power-cycle** the board: a power-on reset certainly stops the IWDG,
  and the application has not run yet, so Katapult starts with the watchdog
  off; enter Katapult right then, before Kiseki starts: hold the bootloader
  button through power-on (if that Katapult build has one), or press reset
  once within Katapult's ~0.5 s double-reset window after power-on (if built
  with double-reset detection; the power-on counts as the first reset); then
  flash a `--config-node 'firmware { watchdog #false }'` image. (b) A plain double press of reset
  **without** the power cycle does not help: the first press already reboots
  into Kiseki, which starts the IWDG, and a pin reset is just another system
  reset. (c) SWD (`cd fw && KISEKI_BOOTLOADER=katapult@0x2000
  KISEKI_WATCHDOG=off cargo run --release`, writes only from `0x0800_2000`)
  is the last resort.
  Record
  the outcome in `docs/katapult-interface.md` and open a bean if it failed.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
