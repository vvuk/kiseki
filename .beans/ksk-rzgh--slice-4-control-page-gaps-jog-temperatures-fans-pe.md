---
# ksk-rzgh
title: 'Slice 4: control page gaps (jog, temperatures, fans, per-axis home, download, macros)'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T23:15:48Z
parent: ksk-htax
blocked_by:
    - ksk-zj0g
---

docs/daemon-front-door-proposal.md section 5. machine.jog, heater.set_target, heater.off_all, fan.set, GET /api/files/NAME; Control page jog pad, per-axis home, heater targets, fan sliders, macro buttons; enable rules per summary. About 1000 lines.

## Interrupted (2026-12-07)

Dispatched and interrupted before any code was written (only its status had been changed); nothing to resume.

## Summary of Changes

Built on the simulator (docs/daemon-front-door-proposal.md section 14):

- kiseki-api: machine.jog (JogParams, JOG_SPEED 20 mm/s, JOG_E_SPEED 2 mm/s), heater.set_target, heater.off_all (queued), fan.set; all answer OutputResult; FILES_PATH documents GET; fans.<name>.rule (static: with-motors, cool or null); methods per kind; fixture regenerated.
- kiseki-printer core: jog from the queued pose through Machine::queue_move (homed axes, limits, cold extrusion refused with nothing queued; console modal state and G-code offset untouched); heater.set_target / fan.set queued idle (interpreter SET_HEATER_TEMPERATURE / SET_FAN), given to a running or paused job as that console line (checked against the config first, answered to the caller only); heater.off_all only while idle (see Fix round), events.
- kiseki-printer server/files: GET and HEAD /api/files/NAME (listed G-code file, not a symlink, same inode as looked at, Origin rule, attachment with filename*).
- web: Control page jog pad (steps 0.1/1/10/50, E 1/5/10), Home all / X / Y / Z, heater target Set/Off, All heaters off (enabled only while idle, tooltip with the reason), fan sliders for rule-less fans, Macros panel (visible macros, parameter form, gcode.run line), Download links; enable rules per summary in controls.ts.
- Tests: crates/kiseki-printer/tests/control_page.rs (11, virtual time), upload.rs download test, files.rs unit test, web controls.test.ts and view.test.ts additions.
- Docs: front-door proposal section 14 and status line, user guide 06 (web pages, scripting methods and download; a stale 'not built' line removed), dev 09, thermal.md, 12-status row, decisions.md (the all-off decision), web/README, AGENTS.md doc index line.

Hardware: hwtest 315 (ksk-1qw4), not run.

## Fix round

Reviews: ~/proj/kiseki-docs/reviews/ksk-rzgh-review.md and ksk-rzgh-delta-review.md. Rebased onto main (front-door section 13 is the monitor, this slice section 14; hwtest 315, ksk-1qw4).

heater.off_all follows the user decision of 2026-12-07 (docs/decisions.md, "Safety: heaters"): a convenience, not a safety stop. It replaces the first fix round's design (applied at once in every state through a machine-side request, cancelling heater changes queued before it); that design's machine code (request_heaters_off, OffRequests, set_target_fence, MachineError::Superseded, the 2 s busy answer) is gone.

- Queued in order (heater changes queued before it run first). Refused at intake (state, with the reason) unless idle: summary idle (machine as last seen Connected/Configured/Ready; no job printing, paused, starting or cancelling), no estop latched, no eddy calibration session, nothing running on the command thread (an answered command counts as ended: Shared::running_req). Faulted and latched: refused ("a fault turns every heater off"). The intake never takes the machine lock.
- On the command thread: checked again (no job, machine Connected/Configured/Ready, no latch, no eddy session); not idle: Machine::halt with the reason (machine faulted, heaters off), answered fault; already faulted: answered fault.
- An all-off behind a queued job.start is refused at intake (nothing queues behind a job.start), so the decision's queued-behind-print case cannot arise; the execution fault is reached when a queued eddy.start opens a session first (test hook DaemonHandle::hold_commands lines commands up).
- Web: All heaters off enabled only while idle as the page sees it (summary idle, queue_running null, no eddy session; allOffBlocked), tooltip with the reason; the paused and faulted enabling removed.
- Kept from the first fix round: the intake's max-target and jog speed checks asserted, fans.<name>.rule from FanConfig::bound(), jog buttons one at a time, fan slider put back after a refusal, the jog and download notes in the docs.
- Delta review: 1 (calibration keeps heating) resolved by the idle rule (refused during heater.calibrate, tested); 2, 3, 6, 8 obsolete with the old design (8: decision recorded in decisions.md); 4 (hwtest step 7) and 5 (user guide) rewritten for the idle rule; 7 (queued job.start) resolved as above.
- Tests (control_page.rs): refused during a homing (homing goes on, taken once idle) and during a heater calibration; refused behind a queued job.start; queued behind a target and M140 runs after them; queued behind eddy.start faults the machine, heaters off and undriven; estop right behind a refused all-off during a homing as prompt as alone, and right behind a queued one answered at once. Web: controls.test.ts allOffBlocked, view.test.ts refusal text.
- Delta review 2 (ksk-rzgh-delta2-review.md): 1, running_req is cleared only by the command thread's own answer; 2, tested refused during an eddy session; 3, hold_commands behind `test-hooks` (new hook hold_after_command too); 4, notes left as they are (none unsafe). Tests: off_all_right_after_an_answer_is_taken, reusing_the_running_id_does_not_end_the_command, off_all_is_refused_during_an_eddy_session.
