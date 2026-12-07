---
# ksk-1qw4
title: 'hwtest 315: control page jog, heater targets, fans, download on the SKR Ender 3'
status: todo
type: task
created_at: 2026-12-07T23:14:59Z
updated_at: 2026-12-07T23:14:59Z
parent: ksk-esyi
---

Closes: the control page methods of ksk-rzgh on real hardware (simulator only so far).

Equipment: the Ender 3 with the SKR Mini E3 V3.0 on its printer host, a browser on the LAN (or loopback through ssh -L).

Setup: kiseki-printer with configs/printers/ender3-skr-mini-eddy.kdl (or the test fixture), a token if the bind is not loopback; open #/control.

Do:
1. Before homing: the jog buttons are disabled; machine.jog x=10 from the console API is refused, nothing moves.
2. Home X, Home Y, Home Z one by one with the per-axis buttons, then jog X/Y/Z by 0.1, 1, 10 mm; compare the toolhead position with a ruler (10 mm) and the page's position.
3. Jog Z down at 1 mm towards Z=0 until refused at the limit; nothing moves on the refused click.
4. Hotend target 50 °C with Set; Off; bed target 40 °C; All heaters off: targets 0 and heater outputs off (multimeter or the status LED).
5. Part fan slider at 50 %, then 0: the fan spins and stops; the hotend-fan follows its heater rule.
6. Hot (210 °C): Extrude 5 mm, Retract 5 mm; cold: Extrude refused.
7. All heaters off only while idle (user decision 2026-12-07): heat the hotend to 50 °C; press Home all and, while it homes, check that All heaters off is disabled with a tooltip naming the running command (heater.off_all from the API is refused too, the hotend keeps heating); once the homing has ended it is enabled and turns every heater off. Start a short print: All heaters off is disabled while printing and paused; during the print set the bed 5 °C higher (taken) and the hotend below 170 °C (refused). Emergency stop: All heaters off stays disabled (faulted) and the heaters are off. An emergency stop pressed right after an All heaters off is immediate.
8. Download a G-code file from the Files panel; compare it byte for byte with the file on the host.

Expected: as described; every refusal shown in the banner; no move while printing. (An all-off behind a queued print cannot be queued: it is refused, as from the start of any print. The fault of a queued all-off that finds the printer not idle when it runs is tested in the simulator only; it cannot be reached by hand.)

Implementation: ksk-rzgh
