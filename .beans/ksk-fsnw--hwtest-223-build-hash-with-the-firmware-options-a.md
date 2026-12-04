---
# ksk-fsnw
title: "hwtest 223: Build hash with the firmware options: a config's image connects, another refuses (ksk-9973)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 223 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 223" or "#223" mean this bean).

Implementation: ksk-9973

- **Energised:** nothing (no motor supply, no heater); the board is flashed twice.

- [ ] **Closes:** the image's build hash folds in the firmware options
  (`docs/firmware-build-proposal.md` section 6): an image built by
  `cargo build-fw` for the config reports the hash the host expects, and an
  image built with other options (a direct `fw/` build with no options) is refused at
  connect with a text that says so; the plain debug CLI (no `--config`) still
  talks to both. Run on the simulator only so far (the two hashes of the
  build artefacts and of the host agree for the Ender 3 and Trident devices).
- **Equipment:** the SKR on USB, `configs/printers/ender3-skr-mini-eddy.kdl`, a way to flash (README.md).
- **Do:**

  ```sh
  (cd fw && cargo build --release)   # a direct build: no options; flash fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32
  # flash it, then:
  kiseki-device devices                                              # lists the device; build hash
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl exec M114   # one-shot bring-up
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main # the config's image
  # flash it, then:
  kiseki-device devices
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl exec M114
  ```

- **Pass:** with the direct-build image `devices` and the other
  `kiseki-device` commands work, and the one-shot fails (exit 3, `bring-up failed:`) with `device `main` runs
  firmware that was not built for this config: its image was built with no
  firmware options (...) Rebuild and flash the firmware for this device
  (`cargo build-fw <printer config> --device main`)`; with the config's image
  the one-shot connects (exit 0).
- **Also:** flash `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device
  main --features bench-stream` (a bench image of the config): the one-shot
  is refused with both hashes (cargo features are part of the hash); with
  `kiseki-printer --config ... --allow-firmware-mismatch exec M114` it prints
  `WARNING: device `main` runs firmware that was NOT built for this config`
  with both hashes and then connects (a bench image holds drivers off).
  The flag is now a `kiseki-printer` option (daemon and one-shot alike).
- **Output to keep:** both error/status outputs, the two build hashes from `devices`, the WARNING line.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
