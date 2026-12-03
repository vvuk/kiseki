---
# ksk-z3v9
title: Set an axis position without homing (force-home) for unhomed moves
status: todo
type: feature
priority: normal
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware session 2026-11-30: the machine refuses every move on an unhomed axis (NotHomed) and has no way to declare an axis position without homing (G92 only offsets a homed axis). The user wants unhomed moves done by force-homing: set the axis at its current position to 0 (or a given value), then move relative to it (as for first motor moves, direction checks and a Z that cannot be homed). The session used low-level per-motor `kiseki-device move` instead. Hardware test #38 wrongly says the machine refuses moves 'because of limits'.

- [ ] Design (command name, G-code form, which axes, what limits apply after a forced position; PROPOSED until the user confirms)
- [ ] Implement in kiseki-machine, G-code layer and CLI
- [ ] Fix hardware test #38 text


Note 2026-12-01 (eddyprep): the eddy-probe calibration procedure now lists a declared position (this bean) as one of three OPEN candidates for getting an unhomed, dropping Z near the bed (`docs/decisions.md` row "Unhomed Z near the bed", hardware tests 192, 193). Not built.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 038 (ksk-u7ed, todo)
