---
# ksk-ficf
title: "hwtest 089: Reflash an EBB36 over CAN without touching it"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 89 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 89" or "#89" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

**Image:** the config's image: `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` for `ender3-eddy-hwtest.kdl`, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl` (reflash when you switch).

- [ ] **Closes:** the normal flashing path in `fw/README.md` ("Flash the
  EBB36").
- **Do:** with the toolhead mounted and only the CAN cable connected:
  build a new image (e.g. a changed `id=` in the `--config-node` link), `kiseki-device
  bootloader` as in #88, `flashtool.py -i can0 -u <UUID> -f
  fw/kiseki-ebb36.bin`; then `kiseki-device devices --can can0` and a
  bring-up. Also cut power during a flash once, then power up.
- **Expected:** the new image runs (new id listed, board hash unchanged),
  no button pressed, no USB cable; after the interrupted flash the board
  stays in Katapult (no valid application) and the flash can be repeated
  over CAN.
