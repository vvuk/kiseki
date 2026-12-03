---
# ksk-xnrj
title: Unique object names within a board and within a printer config
status: completed
type: feature
priority: normal
created_at: 2026-12-03T01:18:11Z
updated_at: 2026-12-02T12:00:00Z
blocked_by:
    - ksk-i5di
---

User decision 2026-12-02: every named object in a board file must have a name unique within that board, and every named object in a printer config a name unique within the config, so any object can be referenced by name alone (today e.g. btt-eddy-usb has both `i2c-bus "LDC"` and `eddy-probe "LDC"`, and references need the type from context). Board objects stay referenced from the printer as `<device>:<name>`. After ksk-i5di lands.

- [x] Inventory every named node kind in board files and printer configs (headers, MCU pins, outputs, buses, sensors, probes, heaters, fans, leds, steppers, macros...): all share one namespace per board / per config. Headers are objects and `EXP1.8` names a pin inside EXP1 (user 2026-12-02; later named pins `EXP1.foo`); MCU pin names (PA9, GPIO21) are names in the board's namespace too
- [x] Loader check in kiseki-board and kiseki-config: duplicate name refused naming both nodes and lines
- [x] Reference resolution by name alone where the type was implied; keep type checks (wrong kind refused with the kind found)
- [x] Rename clashes in configs/boards, configs/printers, configs/sim (btt-eddy-usb LDC probe/bus)
- [x] Docs: board-definition.md, config.md, decisions row

## Summary of Changes

- `kiseki-kdl`: `check_namespace` (one namespace over the resolved named
  nodes, a reserved-name hook, clash reported at the later node naming
  both nodes and file:line) and `a_kind` (article for messages).
- `kiseki-board`: the namespace over every named node after `based-on`
  layering, MCU pin names reserved (replaces the resources-only check);
  `Board::kind_of`, `found`, `wrong_kind`: references resolve by name and
  say what kind they found (`lookup`, eddy-probe bus, uart-bus, device
  buses).
- `kiseki-config`: the namespace after include/replace/remove (full and
  firmware views); `Errs` carries the config's name->type table and the
  role, z-tilt, stall, eddy bus and fan-heater references say what they
  found; board references (motor, thermal resources, neopixel, i2c-bus,
  eddy-probe `from=`) append the board's kind.
- Renames: SKR `spi-bus "SPI1-BUS"`, Eddy USB `i2c-bus "LDC-I2C"`, EBB36
  inputs `ENDSTOP-PB6/5/7`; example configs' steppers `stepper-x/y/z`;
  Eddy USB bench probe `probe`. Board hashes (SKR, EBB36) and pinned build
  hashes updated; tests and docs follow.
- Docs: board-definition.md and config.md inventories, decisions rows,
  hardware tests 245 (note) and 247, user guide examples.
- ksk-8l3k (stale AGENTS.md fw lines) scrapped: main already fixed them.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 191 (ksk-fbkj, completed)
- hwtest 247 (ksk-gicx, todo)
