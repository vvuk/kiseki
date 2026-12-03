---
# ksk-1v55
title: "hwtest 226: Console lines during a print: fan at once, refusals (ksk-12l3) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 226 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 226" or "#226" mean this bean).

Implementation: ksk-12l3

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup).

- **Energised:** X and Y drivers enabled and homed; the air print of #224
  (XY moves only, no heater switched, no extrusion); FAN0 (`part`) switched
  from the console. No Z, no E, no heater.

- [ ] **Closes:** slice 3b against a real device: during a running job a
  console `M106` changes the part fan at once (well before the ~2 s of
  queued motion has run), `M114` answers, a move and `G28` are refused
  with nothing moving off the job's path; while paused the toolhead stays
  put through console lines and the job resumes on its path; a cancel
  with lines sent just before answers them. Run on the simulator only so
  far (`crates/kiseki-gcode/tests/job_console.rs`,
  `crates/kiseki-printer/tests/daemon.rs` `console_lines_during_a_print`).
- **Equipment:** as #224 (`$C` is `kiseki-cli --daemon`, `air.gcode`).
- **Do:**

  ```sh
  $C enable; $C home x y
  $C print air.gcode --no-wait
  $C gcode "M106 S255"; $C status      # fan audibly on at once
  $C gcode "M114"; $C gcode "G1 X10"; $C gcode "G28"   # position; both refused
  $C gcode "M107"
  $C pause; $C gcode "M114"; $C gcode "G1 X10"          # refused; toolhead still
  $C resume
  $C cancel
  ```

- **Pass:** the fan starts and stops within about a second of each line
  (by ear) while the toolhead keeps moving; `G1` and `G28` print
  `refused: ... not allowed from the console while a job prints or is
  paused`; paused, the toolhead does not move and resumes on its path;
  the job ends `cancelled`, fans off.
- **Output to keep:** daemon stderr, `$C log` after the cancel.
