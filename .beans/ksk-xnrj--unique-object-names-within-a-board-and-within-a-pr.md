---
# ksk-xnrj
title: Unique object names within a board and within a printer config
status: in-progress
type: feature
priority: normal
created_at: 2026-12-03T01:18:11Z
updated_at: 2026-12-03T01:41:00Z
blocked_by:
    - ksk-i5di
---

User decision 2026-12-02: every named object in a board file must have a name unique within that board, and every named object in a printer config a name unique within the config, so any object can be referenced by name alone (today e.g. btt-eddy-usb has both `i2c-bus "LDC"` and `eddy-probe "LDC"`, and references need the type from context). Board objects stay referenced from the printer as `<device>:<name>`. After ksk-i5di lands.

- [ ] Inventory every named node kind in board files and printer configs (headers, MCU pins, outputs, buses, sensors, probes, heaters, fans, leds, steppers, macros...): all share one namespace per board / per config. Headers are objects and `EXP1.8` names a pin inside EXP1 (user 2026-12-02; later named pins `EXP1.foo`); MCU pin names (PA9, GPIO21) are names in the board's namespace too
- [ ] Loader check in kiseki-board and kiseki-config: duplicate name refused naming both nodes and lines
- [ ] Reference resolution by name alone where the type was implied; keep type checks (wrong kind refused with the kind found)
- [ ] Rename clashes in configs/boards, configs/printers, configs/sim (btt-eddy-usb LDC probe/bus)
- [ ] Docs: board-definition.md, config.md, decisions row
