---
# ksk-xkyc
title: 'hwtest 252: Daemon API gaps on the SKR: endstops, SET_FAN, heater.calibrate with abort and estop (ksk-uwtq) (needs the user)'
status: todo
type: task
created_at: 2026-12-03T19:16:07Z
updated_at: 2026-12-03T19:16:07Z
parent: ksk-esyi
blocked_by:
    - ksk-yy3i
    - ksk-x37f
---

Hardware test 252. Implementation: ksk-uwtq (docs/binaries-proposal.md section 17, docs/user/09-daemon.md).

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`.

- [ ] **Closes:** through `kiseki-printer` on the SKR: `machine.endstops` reads X/Y open and pressed like the standalone `endstops`; `SET_FAN FAN=fan0 SPEED=0.5` spins the fan (by ear); `sensors[]`/`leds[]` in `state.get` match the config; `heater.calibrate` on the hotend (target 150) heats, sends `progress` events in order (starting temperature, heating, coasting, holding) and answers with a `control "model"` text; a second run ended by `machine.abort` in the hold phase answers `refused ... aborted` within 1 s and the hotend's duty reads 0 and falls in temperature; a third run ended by `estop` faults and the heater is off.
- **Equipment:** the Ender 3 with the SKR on USB, `configs/printers/ender3-skr-mini-eddy.kdl`, hotend cold (room temperature, steady), someone watching the printer for the whole test.
- **Do:** start `kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl`, then send the requests with a socket client (`socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/kiseki.sock`, one JSON line each: `{"id":1,"method":"subscribe","params":{"topics":["event"]}}`, `{"id":2,"method":"machine.endstops"}` with each switch open then pressed, `{"id":3,"method":"gcode.run","params":{"line":"SET_FAN FAN=fan0 SPEED=0.5"}}` and `SPEED=0`, `{"id":4,"method":"state.get"}`, `{"id":5,"method":"heater.calibrate","params":{"heater":"hotend","target":150}}`; wait for the hotend to cool to room temperature; `id 6` the same, then `{"id":7,"method":"machine.abort"}` after the `holding` event; cool again; `id 8` the same, then `{"id":9,"method":"estop"}` after `holding`, then `machine.recover`).
- **Pass:** every point of Closes; after each ended run the hotend temperature falls in `state.get` and the duty is 0 within 1 s.
- **Record:** the result of `heater.calibrate` (model, rms, seconds), the times from abort/estop to the answer, the endstop lines.

Not run.
