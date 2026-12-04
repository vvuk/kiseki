---
# ksk-pltp
title: 'hwtest 253: kiseki-cli commands and console against kiseki-printer on the SKR (ksk-mtl4)'
status: todo
type: task
priority: normal
created_at: 2026-12-03T19:47:31Z
updated_at: 2026-12-03T19:47:33Z
parent: ksk-esyi
blocked_by:
    - ksk-yy3i
---

Hardware test 253. Implementation: ksk-mtl4 (docs/binaries-proposal.md section 19, docs/user/09-daemon.md "The command-line client" and "The console").

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`.

- [ ] **Closes:** `kiseki-cli` commands and the interactive `console` against `kiseki-printer` on the SKR: lines run in order with their output, a typed `estop` and Ctrl-C reach the printer while a line runs, a scripted console stops at the first failing line, leaving the console changes nothing on the printer.

- **Equipment:** the Ender 3 with the SKR on USB, printer config `configs/printers/ender3-skr-mini-eddy.kdl`; hand near the power switch (X/Y move). Nothing heated, Z and E not moved.
- **Do:**

```sh
cargo build --release -p kiseki-printer -p kiseki-cli
target/release/kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl --no-listen &
C=target/release/kiseki-cli
# (a)
$C status; $C temps; $C endstops; echo $?
# (b) on a terminal
$C console
#   enable
#   home x y
#   G1 X50 Y50 F3000
#   M114
#   G4 S600          then Ctrl-C after a few seconds
#   G4 S600          then type: skip-dwell
#   G1 X150 F600     then, while it moves, type: estop
#   status
#   recover
#   quit             then push X/Y by hand
# (c) scripted
printf 'enable
home x y
G1 X20 Y20 F3000
M114
G1 X9999
M114
' | $C console; echo $?
# (d)
kill %1; $C status; echo $?
```

- **Pass:** (a) all 0; the heaters and the bed at room temperature, X/Y endstops `open` (press one by hand: `triggered`). (b) the prompt `kiseki> `; homing and the move as typed; M114 shows X50 Y50; Ctrl-C prints `abort requested for gcode.run` and the dwell ends within a second (`error: cancelled ...`); `skip-dwell` prints `dwell ended` and the prompt returns; `estop` stops the X move at once (`halted: ...`, the `[warn]`/`[error]` events); `status` shows `faulted`; `recover` brings it back; after `quit` the motors still hold (the console released nothing). (c) exit 1, the error names `G1 X9999`, the second M114 never prints, X stays at 20. (d) exit 3 within a second, "is kiseki-printer running?".
- **Result:** not run.
