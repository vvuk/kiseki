---
# ksk-betq
title: 'kiseki-flash: Katapult tty open fails with Permission denied right after enumeration (udev race); retry the open'
status: todo
type: bug
priority: normal
created_at: 2026-12-06T06:00:23Z
updated_at: 2026-12-06T06:00:23Z
---

hwtest 273: in 2 of 10 hands-off flashes on bigfoot (Manta, Katapult USB) the client opened /dev/ttyACM0 as soon as Katapult appeared and got Permission denied (node root-only until udev applies group dialout). It aborts and says to power-cycle; the board stays in Katapult. Fix: retry the open for a second or two. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-273.md
