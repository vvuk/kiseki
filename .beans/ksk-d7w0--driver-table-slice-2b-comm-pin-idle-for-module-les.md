---
# ksk-d7w0
title: 'Driver table slice 2b: comm-pin-idle for module-less socket pins'
status: completed
type: task
priority: normal
created_at: 2026-12-09T04:40:45Z
updated_at: 2026-12-09T17:55:12Z
parent: ksk-upb1
blocked_by:
    - ksk-0dnm
---

docs/driver-table-proposal.md section 2.4 (user decision 3, 2026-12-08: pull-up by default, the config may choose another state).

- [x] kiseki-config: firmware { comm-pin-idle "M2=low" "M6=float" } (values pull-up, pull-down, float, untouched, low, high), parse and loader checks (socket with comm-pin, no module in the table, duplicates, pin claimed elsewhere)
- [x] kiseki-board: option comm-pin-idle (KISEKI_COMM_PIN_IDLE), board motor order, pull-up entries dropped; in the build hash
- [x] cargo build-fw / build.rs: board checks; low refused on a socket whose board SPI bus the image opens, float/untouched there warn
- [x] fw-support: idle states rendered into idle_comm_pins!; firmware holds them for the life of the image (untouched: not configured)
- [x] tests (section 8 slice 2b row); AGENTS.md check line; docs config.md firmware node, fw/README

## Summary of Changes

`firmware { comm-pin-idle "M2=low" ... }` (pull-up default, pull-down, float, untouched, low, high): config parse and loader checks in both loads, build option in the hash (pull-up dropped, canonical), `tables::comm_pin_idle` resolver run by build.rs and `cargo build-fw` (SPI-bus rule: low and pull-down refused, float and untouched warn), `idle_comm_pins!` renders each state, test config `full/manta-comm-pin-idle`, check-fw-config lines, docs (config.md, fw/README, board-definition, proposal as built). Hardware: hwtest 356 (ksk-ymtq).
