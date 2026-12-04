---
# ksk-gma4
title: 'hwtest 251: kiseki-printer one-shot run/exec on the SKR, end state (ksk-ifx4)'
status: todo
type: task
created_at: 2026-12-03T18:55:58Z
updated_at: 2026-12-03T22:00:00Z
parent: ksk-esyi
---

Hardware test 251. Implementation: ksk-ifx4, ksk-ljpg, ksk-jlr9 (docs/binaries-proposal.md sections 15, 16 and 21, docs/user/09-daemon.md "One-shot commands").

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`.

- [ ] **Closes:** a one-shot `kiseki-printer` on real devices brings up once, acts through the daemon core and ends through the daemon's shutdown path (heaters off, motors released); a board a running daemon owns is refused with the kiseki-cli hint; a first Ctrl-C cancels a print cleanly (130).

- **Equipment:** the Ender 3 with the SKR on USB, printer config `configs/printers/ender3-skr-mini-eddy.kdl`; no daemon running.
- **Do:**

```sh
cargo build --release -p kiseki-printer -p kiseki-cli
P="target/release/kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl"
# (a)
$P exec M17 "G28 X Y" "G1 X50 Y50 F3000" M114; echo $?   # then push X/Y by hand: free (released)
# (b)
$P exec M17 "G28 X Y" "G1 X9999" "G1 X20"; echo $?
# (c)
$P run configs/printers/hwtest-xy-square.gcode; echo $?
# (d) run (c) again, Ctrl-C once while it moves
echo $?
# (e) daemon owns the board
$P & sleep 3; $P exec M114; echo $?; kill %1
# (f) USB unplugged
$P exec M114; echo $?
# (g) a file as one batch, with statistics (ksk-ljpg)
(printf 'M17\nG28 X Y\n'; cat configs/printers/hwtest-xy-square.gcode) | $P exec --file - --stats; echo $?
# (h) a persisted latch refuses a one-shot (user decision 2026-12-03)
$P & sleep 3; target/release/kiseki-cli estop; kill %1; wait
$P exec M114; echo $?                                     # refused
$P & sleep 3; target/release/kiseki-cli recover; kill %1; wait
$P exec M114; echo $?
# (i) `;` is a comment in exec, not a separator
$P exec "M105 ; M104 S200" M105; echo $?
```

- **Pass:** (a) 0, M114 shows X50 Y50, carriages free afterwards; (b) 1, the error names `G1 X9999`, X never goes to 20; (c) 0, job done, motors released at the end; (d) 130, job cancelled, heaters and fans off, motors released; (e) 3 with "in use by another Kiseki process" and the kiseki-cli hint, the daemon unaffected; (f) 3 within a few seconds, no retry; (g) 0, the square drawn as one run up to the M400 (no pause between lines other than the corners), the M114 output, `12 lines ok`, the `motion:` line with `6 moves`, `1 runs` and per-device lines for `main` (segments, bytes, least queued motion), motors released at the end; (h) the first exec 3 at once with "emergency-stop latch", the latch file named and `kiseki-cli recover`, the board not opened (no USB traffic, the board's state unchanged) and `estop-latched` still in `~/.local/share/kiseki/ender3-skr-mini-eddy/`; after the recover the exec 0; (i) 0, both M105 show the hotend target 0, nothing heats.
- **Result:** not run.
