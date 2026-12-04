---
# ksk-86ix
title: 'hwtest 256: recover after more than 5 minutes Faulted (SKR, 8 MHz tick)'
status: todo
type: task
created_at: 2026-12-04T03:00:10Z
updated_at: 2026-12-04T03:00:10Z
parent: ksk-esyi
---

Implementation: ksk-c539.

Setup: Ender 3, `configs/printers/ender3-skr-mini-eddy.kdl`, daemon running on the real devices, image with the ksk-c539 host fix (host only; no reflash needed).

Steps: home, start a move or a short print, estop; leave the machine Faulted for more than 5 minutes (over 268 s, half the SKR's 32-bit tick wrap; `faulted-release-timeout` raised or off so the drivers stay enabled and recover's alignment move runs); `kiseki-cli status --verbose`; recover; `kiseki-cli status --verbose` again; home and move X 10 mm. Repeat once with the drivers released by the timeout.

Pass: every recover succeeds on the first try (no 'could not send the move before its start time'); device main clock after recover within a few hundred ppm with about 8 to 16 samples; the move runs.

Record: date, image build hash, wait time, clock ppm/samples before and after recover.

Added in the fix round: also run one wait between 67 s and 268 s (the window whose behaviour changed: the model now restarts after 67 s at 8 MHz, it used to keep its samples); after recover, home Z by the Eddy probe straight away (no wait) and record the uncertainty (`status --verbose`) before the homing and whether it re-synced or refused at the 350 us limit.
