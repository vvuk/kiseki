---
# ksk-nbu7
title: 'Rework unhomed Z jogging: not under eddy, budget can be disabled, jogs longer than 5 mm'
status: todo
type: feature
priority: high
created_at: 2026-12-03T04:08:47Z
updated_at: 2026-12-03T04:08:47Z
---

User request 2026-12-02, from the first calibration on hardware (session ksk-5ocr: Ender 3, SKR + Eddy USB). Getting an unhomed Z from where it stood to the bed took about 74 mm of descent: fourteen or more jogs of at most 5 mm and three 'eddy reset-jog nozzle-clear' budget resets (25 mm bound).

What the user asked for:

- [ ] Jogging an unhomed Z is its own command, not part of the eddy calibration session (today: 'eddy jog' in the daemon API and CLI, 'zjog' inside 'eddy-probe-calibrate' in kiseki-cli machine, the jog buttons of #/calibration). It is a general machine operation (any printer without a homed Z needs it), which the eddy calibration then uses.
- [ ] The jog budget ('calibrate { max-descent }', 25 mm in the first-run configs) can be disabled.
- [ ] One jog can move more than 5 mm.

To settle in the design: where the command lives (machine layer, G-code, API method, web page), what guards remain by default (direction check on the first jog, stale-jog rule), and how it relates to ksk-z3v9 (set an axis position without homing) and ksk-j09n (blind X/Y moves on unhomed axes). Touches docs/eddy-probe.md 'User procedure', docs/eddy-calibration-daemon-proposal.md, hardware tests 95, 193, 239, 243.
