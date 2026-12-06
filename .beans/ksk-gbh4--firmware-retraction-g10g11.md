---
# ksk-gbh4
title: Firmware retraction (G10/G11)
status: completed
type: task
priority: low
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-12-06T17:51:07Z
parent: ksk-ppoi
---

Retract/unretract (and optional z-hop) from config values, as extrude-only moves through the queue.


Hardware test: hwtest 276 (ksk-cd27). Deferred: ksk-3mjx (M207/M208 run-time values).

## Summary of Changes

- kiseki-config: `retraction { length; speed; unretract-speed; unretract-extra-length; z-hop }` in `extruder` -> `ExtruderConfig::retraction: Option<RetractionConfig>`. length (0, 50] mm and speed required; unretract-speed defaults to speed; extra 0..10 mm, z-hop 0..10 mm (default 0); both speeds at most max-extrude-only-velocity. Unit tests for good and bad values.
- kiseki-gcode: bare `G10`/`G11` (`Command::Retract`/`Unretract`; any word is a parse error). Retract = extrude-only move of -length, then a Z-only hop at the Z axis max-velocity; unretract = lower, then +length+extra. Idempotent; the G-code E and logical Z are unchanged (`Interpreter::retracted`, `hop`, `logical()`); absolute Z moves keep the hop; G92 E keeps the state; homing Z / Z tilt / mesh calibrate / FORCE_MOVE Z forget the hop; M84, M999 and the job end forget both. Unconfigured: refused naming the setting. Hops are not layers.
- Ender test-fixture config ships a real `retraction` block (5 mm at 35 mm/s, no hop).
- Docs: config.md "Firmware retraction" and the unknown-command list, user guide pages 5 and 7, dev 09 and 12-status.
- Review fix round: the retraction state is forgotten whenever queued motion is dropped (new `Machine::motion_drops`, checked by `Interpreter::execute` before and after every command), so a dropped G10 never makes the next G11 lower Z or push filament; a Z limit refusal while hopped names the hop; the unconfigured error also says that `--unknown`/`ignore=` do not skip G10/G11; docs mark the ranges/defaults/hop speed PROPOSED and record the `warn`/`ignore=` behaviour change and the console/job separation.
- Tests: 15 simulator tests in crates/kiseki-gcode/tests/retraction.rs, a daemon test (`kiseki-printer` control `abort_of_a_dwell_forgets_a_dropped_g10`), a parse unit test, a config test.
- Rebase over G2/G3 arcs (ksk-arnf): arcs are hop-aware. An arc starts from the logical position (`Interpreter::logical`, without the hop); `Interpreter::linear` (G1 and every chord) adds the hop once; `arc_begin`'s up-front limit check includes it (a hopped arc over the Z limit is refused before any chord, the hop named); `arc_begin` and `arc_step` make the motion-drop check themselves, since the job runner steps arcs without `execute`. Tests: 4 simulator tests in retraction.rs (console G2/G3 without Z, absolute and relative Z sampled mid-arc; a job with arcs matching its explicit-retraction twin; the limit refusal; an abort mid-arc) and 2 crate-internal tests driving `arc_begin`/`arc_step` as the runner does.
