---
# ksk-yy3i
title: 'hwtest 196: Daemon on the SKR: bring-up, status, absent device (ksk-dbvq)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T00:23:46Z
parent: ksk-esyi
---

Hardware test 196 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 196" or "#196" mean this bean).

Implementation: ksk-dbvq

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** `kiseki-printer` without `--sim` owns the real device
  (slice 2, `docs/daemon-proposal.md` section 13): bring-up over USB,
  status with device presence, `no-device` and the 2 s retry.
- **Equipment:** the Ender 3 with the SKR on USB, the config's image
  (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`; the
  daemon has no escape hatch, a mismatching image is `no-device` with the
  refusal as `last_error`); printer config `configs/printers/ender3-hwtest.kdl`
  (its USB id). Stop the daemon before reflashing (`docs/user/09-daemon.md`).
- **Do:**

  ```sh
  cargo build --release -p kiseki-printer -p kiseki-cli
  D=target/release/kiseki-printer; C="target/release/kiseki-cli --socket $XDG_RUNTIME_DIR/kiseki.sock"
  # (a) board unplugged (USB out, printer off):
  $D --config configs/printers/ender3-hwtest.kdl &      # stderr: "bring-up failed: ... not found"
  $C status                                     # no-device, last error names the USB id
  # (b) plug the USB cable in, printer on; within about 2 s:
  $C status                                     # idle; machine configured; device main: connected
  ```

- **Pass:** (a) `no-device` with the reason; the daemon log shows one
  bring-up error, not one every 2 s; (b) `idle` within 3 s of the board
  enumerating, `machine configured (motors released)`, both thermistors
  at room temperature in `status`, no driver energised (shafts turn by
  hand), no heater on. If the link threads' real-time priority is refused
  (no RLIMIT_RTPRIO), one warning per thread in the log and nothing else.
- **Output to keep:** daemon stderr, both `status` outputs.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** `kiseki-daemon` without `--sim` connected `main` and `eddy`; `status` idle, both devices connected; real-time priority refused (`OS(1)`), threads ran normally. Not done: the absent-device retry.


**Result 2026-12-03.** Session 2026-12-03 (bench agent; main ff17e3ec; config configs/printers/ender3-eddy-usb-hwtest.kdl, both devices; images from main flashed today by cargo build-fw --flash: main build hash 0x28833682797d6127 (Katapult USB), eddy 0x4a7fb55de4809938 (RP2040 ROM); daemon kiseki-printer release build with --no-listen --data in a scratch dir; raw logs kept in the session's scratch results directory)
- (b) bring-up: idle 0.45 s after the daemon started (status polled every 0.1 s); machine configured (motors released); main and eddy connected; sensors hotend 22.2 °C, bed 22.1 °C (coil 35.6 °C, the known high reading); no heater (the config has none); fans 0 %. Real-time priority refused: one warning per link thread (rx0, tx0, rx1, tx1) in the event log plus one 'note' line for the motion thread on stderr; nothing else.
- (a) SOFTWARE STAND-IN, not the pull: a copy of the config with main's id changed to a non-existent one: no-device, last error 'cannot open USB device absent0000: no Kiseki USB device with id ... (found: eddy, jv4d97r6md1r)'; after about 15 s the event log held exactly one 'bring-up failed' error (no repeat every 2 s); stderr printed no bring-up error at all (only the event log has it).
- Open for the user's hands: (a) with the cable really out and the 'idle within 3 s of the board enumerating' after plugging in; shafts turn by hand (the device reported every motor enabled:false after the daemon's runs).


## Summary of Changes

Accepted as passed by the user on 2026-12-03 on the results of the 2026-12-03 session above: bring-up, status with both devices and the real-time priority warnings observed on hardware; the absent-device part by a software stand-in (a config naming a device id that does not exist). Not done by hand: the cable out and back in with idle within 3 s, and turning the shafts; the user accepted the test without them.
