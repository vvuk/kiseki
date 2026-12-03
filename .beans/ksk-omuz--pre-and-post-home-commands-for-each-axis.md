---
# ksk-omuz
title: Pre- and post-home commands for each axis
status: todo
type: feature
priority: normal
created_at: 2026-12-03T05:06:52Z
updated_at: 2026-12-03T05:06:52Z
---

User request 2026-12-02 (hardware session ksk-5ocr): 'we'll want to implement pre- and post- home commands for each axis.'

Commands a printer config attaches to an axis's homing, run before the homing starts and after it ends. Uses named by the session: moving the head so the probe is over the bed before Z homing (today only the fixed xy-position does that; ksk-k3gr makes it optional and refuses when the coil is outside the X/Y limits instead of moving it), lifting Z before X/Y homing, parking afterwards.

To design (no decision yet):
- [ ] where they are written (the axis's homing block) and in what language (G-code lines; macros are DESIGN only in docs/config.md)
- [ ] what may run in them (moves on other axes, a relative Z lift on an unhomed Z: see ksk-nbu7 jog rework, ksk-z3v9, ksk-j09n blind moves) and what is refused
- [ ] what happens when a pre-command fails (homing not started) or a post-command fails (the axis stays homed?), abort and estop inside them
- [ ] order when several axes home in one command (G28 with no axes, home x y)
- [ ] through every entry: kiseki-cli machine, G28, the daemon's machine.home, the calibration session's homing
