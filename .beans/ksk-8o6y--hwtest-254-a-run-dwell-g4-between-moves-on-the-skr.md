---
# ksk-8o6y
title: 'hwtest 254: a run dwell (G4 between moves) on the SKR, and skip-dwell during it (ksk-autx)'
status: todo
type: task
created_at: 2026-12-03T19:58:21Z
updated_at: 2026-12-03T19:58:21Z
parent: ksk-0juz
blocked_by:
    - ksk-yy3i
---

Hardware test 254. Implementation: ksk-autx (the run-dwell split: a `G4` inside a run of moves is committed in pieces of `DWELL_PIECE`, 250 ms, `crates/kiseki-machine/src/queue.rs` `commit`; `machine.skip_dwell` on a run dwell). Found by the binaries review (finding 5): the split changes the segment stream of every print with a dwell; hwtest 253 covers only an idle console dwell.

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`.

- [ ] **Closes:** a long dwell between extruding moves on the SKR runs as hold pieces with no underrun or fault, the end position is exact, and `skip-dwell` during it ends the dwell within about 0.5 s.

- **Equipment:** the Ender 3 with the SKR on USB, `configs/printers/ender3-skr-mini-eddy.kdl`; hand near the power switch. Nothing heated: the file extrudes only if the cold-extrusion guard is off for the test, otherwise use X/Y moves only (a dwell between X/Y moves inside one run exercises the same split).
- **Do:**

```sh
cargo build --release -p kiseki-printer -p kiseki-cli
printf 'G28 X Y
G90
G1 X20 Y20 F3000
G1 X40 Y20 F3000
G4 P30000
G1 X40 Y40 F3000
G1 X20 Y40 F3000
G4 P30000
G1 X20 Y20 F3000
M114
' > /tmp/dwell.gcode
target/release/kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl run /tmp/dwell.gcode
# second run, with the daemon, skipping the second dwell:
target/release/kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &   # listens on 127.0.0.1:8780 for the upload
C=target/release/kiseki-cli
$C upload /tmp/dwell.gcode && $C print dwell.gcode --no-wait   # returns at once (without --no-wait, print follows the job to its end)
#   the second dwell has started when the head has stopped at X20 Y40 (back-left
#   corner of the square, about 35 s after the start; `$C status` shows the job
#   running with no move in progress); then, within the next 25 s:
$C skip-dwell; $C status
#   follow the job to its end: repeat `$C status` until the job is `done`
kill %1
```

- **Pass:** the first run takes about 60 s plus the moves, exit 0, no fault, no underrun or queue-empty event, M114 shows X20 Y20, the motors hold through each dwell (no audible release). The second: `skip-dwell` answers `skipped`, the next move starts within about 0.5 s, the job ends `done` at X20 Y20.
- **Result:** not run.
