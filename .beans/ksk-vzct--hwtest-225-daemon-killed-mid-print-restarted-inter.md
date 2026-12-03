---
# ksk-vzct
title: "hwtest 225: Daemon killed mid-print, restarted: `interrupted`, nothing resumed; upload and delete (ksk-12l3) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 225 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 225" or "#225" mean this bean).

Implementation: ksk-12l3

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup).

- **Energised:** X and Y drivers enabled and homed; a short air print
  with no heater switched and no extrusion (`G1 X Y` moves only, from a
  file made for the purpose). No Z, no E.

- [ ] **Closes:** slice 3a against a real device: an upload over the TCP
  port lands in the G-code directory; a job started from it, with the
  daemon then killed (`kill -9`) mid-job and started again, is reported
  as the last job `interrupted` (line and layer) with a warning event; the
  board, which lost its host, comes up as after any start (motors
  released: shafts turn by hand; `HostLost` a warning only), and nothing
  moves until asked; the running job's file cannot be replaced or deleted
  while the job runs. Run on the simulator and with real sockets only so
  far (`crates/kiseki-printer/tests/files.rs`, `tests/upload.rs`).
- **Equipment:** as #197 (`$C` is `kiseki-cli --daemon`); a G-code file of
  XY moves inside the bed lasting a minute (`air.gcode`, `G28 X Y` not in
  it).
- **Do:**

  ```sh
  $C upload air.gcode; $C files
  $C enable; $C home x y
  $C print air.gcode --no-wait
  $C upload air.gcode; $C delete air.gcode     # both refused while it runs
  kill -9 $(pidof kiseki-printer)               # mid-job
  # start the daemon again as before, then:
  $C status; $C log | tail
  $C delete air.gcode; $C files
  ```

- **Pass:** the upload prints `uploaded air.gcode`; during the job both
  the upload and the delete are refused with `state: ... running job`;
  motion stops within the board's host-loss timeout after the kill; after
  the restart `status` shows the last job `interrupted` with a line and
  layer, the log has the `interrupted ... not resumed` warning, the
  machine is `configured` (motors released) and idle; the delete then
  succeeds.
- **Output to keep:** daemon stderr of both runs, `$C status` and
  `$C log` after the restart, `<data>/job.json`.
