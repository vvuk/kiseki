---
# ksk-tpbz
title: 'Audit fix round: repo audit findings batch A (accept loops, host timeout, relay log, EINTR, monitor line cap, httpd request read, resume race, heater re-arm, upload name, terminal escaping, docs)'
status: completed
type: bug
created_at: 2026-12-05T20:21:23Z
updated_at: 2026-12-05T20:21:23Z
---

Fix round for the repo audit findings file A-audit-fixes.md (base main 1b8eb6688f45). Every item user-approved.

- [x] 1 accept loops + serve_limited dedupe
- [x] 4 clear_target records lowered_from (TURN_OFF_HEATERS cold-extrusion guard)
- [x] 6 firmware host-timeout lowering trips at once
- [x] 9 relay log bounded (VecDeque + absolute indices + last_relay)
- [x] 10 socketcan EINTR treated as WouldBlock
- [x] 11 monitor read/take line length cap
- [x] 12 consume_request reads to the blank line
- [x] 13 resume lost entering paused state
- [x] 16 heater re-arm before set target
- [x] 17 upload name from request line, not the peek
- [x] 18 terminal control chars escaped in text renderers
- [x] 20 stale docs/comments (README, panic.rs/main.rs unsafe, persist_latch)

Hardware tests: ksk-7uu9 (hwtest 263, finding 6), ksk-tdia (hwtest 264, finding 10).

## Summary of Changes

- 1: `kiseki-httpd::serve` and the daemon's Unix and TCP acceptors no longer end on the first `accept` error: logged once per error kind, 20 ms pause, `stopping()` still checked every iteration. The unused `serve_limited`/`limit` path was removed from httpd (`Limit` stays, the daemon bounds its own listeners).
- 4: `heater.rs::clear_target` records `lowered_from` like `set_target`, so an all-off (`TURN_OFF_HEATERS`) stops queued extrusion at commit time like `M104 S0`. Test `safety::turn_off_heaters_stops_queued_extrusion_cleanly` (fails without the fix).
- 6: fw-core `set_host_timeout` zeroes the accumulated silence. Forced-preemption test `tests_ctx_schedule::lowering_the_timeout_does_not_trip_an_already_long_silence` (fails without the fix).
- 9: the relay log keeps the last `MAX_LOG` (1024) records with absolute ids; `relay_count` is cumulative; `Hub::last_relay` added (eddy probe error path uses it).
- 10: socketcan `Interrupted` is treated like WouldBlock on send, receive and timed receive.
- 11: kiseki-monitor reads lines with a cap (`next_line`, and the live tap bounds each read to what is left of `MAX_LINE`); an overlong line is skipped without losing the next one. Tests in `source::tests`.
- 12: `consume_request` reads to the blank line, at most 16 KiB, within a total time budget (100 ms on the daemon's 503 path in the accept thread, `REQUEST_TIMEOUT` elsewhere), so a trickling client cannot hold the accept thread.
- 13: `paused_loop` no longer clears a pending resume (no deterministic test: the window has no hook).
- 16: `set_temperature` checks the target, re-arms, then sets the target; a failed re-arm leaves the target unchanged. Test `thermal::failed_rearm_keeps_the_previous_target` (fails without the fix).
- 17: the upload name comes from the request line as `read_head` reads it, not the routing peek. Tests: `read_head_takes_method_and_path_from_the_first_line`, `upload::a_late_request_line_tail_names_the_upload`.
- 18: `kiseki_api::text::escape_controls` escapes control characters (not `\n`) in the log/event/batch-failure lines; `kiseki-cli` escapes every console line, every TUI log entry, one-shot output and error text, and the TUI replaces any control character left in a drawn cell with U+FFFD. The web pages are unchanged (the DOM escapes text).
- 20: README status, fw-stm32 `unsafe` comments pointing at the register, `persist_latch` doc comment.
