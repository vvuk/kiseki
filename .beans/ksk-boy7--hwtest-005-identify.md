---
# ksk-boy7
title: "hwtest 005: Identify"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 5 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 5" or "#5" mean this bean).

Implementation: blt-afx2

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** identify answers: protocol 12, schema and board hash accepted (board hash bb5bd11e8919b447), link Usb, tick 8 MHz, motion tick 400, order 3, motors 4. This entry is OUT OF DATE: the device now reports `queue_depth: 64` (not 32), `inputs: 23` (not 6, every header pin is an input), `groups: 2`, `max_steps_per_tick: 25`.

- [ ] **Closes:** blt-afx2 ("kiseki-cli identify ... work on hardware").
- **Do:** `$CLI --serial $DEV identify`; compare with
  `cargo run -p kiseki-cli -- board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl`.
- **Expected:** schema hash accepted (no mismatch error), `protocol_version`
  equal to the host's, `board_hash` equal to `board check`'s, `link: Usb`, and
  caps `tick_rate_hz: 8000000`, `motion_tick_ticks: 400`,
  `max_segment_order: 3`, `motors: 4`, `queue_depth: 32`, `pins: 0` (1 with
  `--config-node 'firmware { spare-pins "IO.1" }'`), `pin_schedule_depth: 8`, `sensors: 0`, `inputs: 6`, `groups:` fw-core's
  `MAX_GROUPS`,
  `max_message: 512`.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
