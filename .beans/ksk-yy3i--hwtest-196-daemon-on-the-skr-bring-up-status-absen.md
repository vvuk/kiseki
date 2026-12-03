---
# ksk-yy3i
title: "hwtest 196: Daemon on the SKR: bring-up, status, absent device (ksk-dbvq)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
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
