---
# ksk-z3v9
title: Set an axis position without homing (force-home) for unhomed moves
status: todo
type: feature
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-01T06:09:54Z
---

Hardware session 2026-11-30: the machine refuses every move on an unhomed axis (NotHomed) and has no way to declare an axis position without homing (G92 only offsets a homed axis). The user wants unhomed moves done by force-homing: set the axis at its current position to 0 (or a given value), then move relative to it (as for first motor moves, direction checks and a Z that cannot be homed). The session used low-level per-motor `kiseki-cli move` instead. Hardware test #38 wrongly says the machine refuses moves 'because of limits'.

- [ ] Design (command name, G-code form, which axes, what limits apply after a forced position; PROPOSED until the user confirms)
- [ ] Implement in kiseki-machine, G-code layer and CLI
- [ ] Fix hardware test #38 text
