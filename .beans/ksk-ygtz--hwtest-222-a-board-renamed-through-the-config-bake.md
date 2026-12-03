---
# ksk-ygtz
title: "hwtest 222: A board renamed through the config: baked id, previous-id error (ksk-i0s8)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 222 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 222" or "#222" mean this bean).

Implementation: ksk-i0s8

- **Energised:** nothing (no motor supply, no heater); the board is flashed.

- [ ] **Closes:** an image built with `cargo build-fw configs/printers/<x>.kdl
  --device <name>` reports the config's `link id=` as its device id (USB
  serial number, `identify`), and the host says, for a board that was not
  re-flashed after the config's `id=` changed, that it is still on its old id
  (`previous-id=`) instead of only "not found". Run on the simulator only so
  far.
- **Equipment:** the SKR on USB, the printer config of the first hardware
  session (`configs/printers/ender3-hwtest.kdl`), a copy of it with a new `id=`
  and `previous-id="jv4d97r6md1r"`, a debug probe or Katapult to flash.
- **Do:**

  ```sh
  cp configs/printers/ender3-hwtest.kdl /tmp/ender3-renamed.kdl
  # edit /tmp/ender3-renamed.kdl: link "usb" id="renamed-skr" previous-id="jv4d97r6md1r"
  # run from the repository top; the copy is outside configs/, so it needs the board directory
  B="--board-dir $PWD/configs/boards"
  cargo build-fw /tmp/ender3-renamed.kdl --device main $B --print # id and its source line
  kiseki-cli --config /tmp/ender3-renamed.kdl $B machine status   # board still has the old image
  cargo build-fw /tmp/ender3-renamed.kdl --device main $B         # build, flash it (README.md)
  ls /dev/serial/by-id/ ; kiseki-device devices                      # the new id
  kiseki-cli --config /tmp/ender3-renamed.kdl $B machine status   # connects
  ```

- **Pass:** before flashing, the error reads `ERROR: a device with the
  previous id `jv4d97r6md1r` is present, and device `main` is `renamed-skr`
  now: this board has old firmware. Rebuild and flash ...` and nothing connects; after flashing, `devices` lists
  `renamed-skr` and the connect succeeds.
- **Output to keep:** the error text, `ls /dev/serial/by-id/` before and after.
