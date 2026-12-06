---
# ksk-9bvx
title: "hwtest 136: Trident at 32 microsteps: queued time on short arc moves"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ucrl
---

Hardware test 136 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 136" or "#136" mean this bean).

Implementation: ksk-7dhw

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the corner floor of the segment-rate limit (ksk-7dhw) on
  a real Manta M8P V2.0 (H723) over USB: the simulator showed 64 queued segments
  covering only 76 ms without it.
- **Equipment:** the Trident with `configs/printers/trident-manta-ebb36.kdl`
  (A/B at 32 microsteps; the config as committed has 128, set 32
  for this test), heaters disconnected, no filament
  (`allow-cold-extrusion` or no E moves); a G-code file of small circles
  made of 0.2 mm segments (or the slicer's arcs) at 50 to 150 mm/s.
- **Do:** `kiseki-printer --config configs/printers/trident-manta-ebb36.kdl
  exec --file FILE --stats` (a one-shot; `exec` does not enable the
  motors, so the file starts with `M17` and its homing); read the
  per-device `least queued motion ... ms, ... s below the ... ms
  guarantee` lines `--stats` prints (formerly `min_buffered` and
  `below_guarantee`). (`kiseki-printer ... run FILE` runs it as a job but
  prints no queue figures.)
- **Expected:** no `QueueUnderrun`; Manta least queued time at or above
  100 ms, `below_guarantee` 0; the motion is smooth (no stutter at
  segment joins).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
