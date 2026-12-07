---
# ksk-i1pg
title: console topic replays its last 200 entries to a new subscriber
status: completed
type: task
priority: normal
created_at: 2026-12-07T17:50:21Z
updated_at: 2026-12-07T20:00:44Z
parent: ksk-htax
---

docs/api-object-model-proposal.md section 4.5: the console topic replays its last 200 entries to a new subscriber, as event replays 500. Listed under OM1 in section 9 but left out of slice OM1 (ksk-sg3o) to keep that slice to the model: existing tests that subscribe to console after running lines would see replayed entries and need checking. Keep the entries in Published (core.rs) next to the events; replay on Subscribe(Console).

## Summary of Changes

The daemon keeps the last 200 console entries (core::CONSOLE_LOG, in Published next to the events; one console_entry helper for gcode.run lines and gcode.batch summaries) and replays them in order to a new console subscriber, exactly as the last 200, with each entry's line/output/error truncated and marked. Test daemon.rs a_console_subscriber_gets_the_last_200_entries (205 entries, replay of the last 200 in seq order, then a live one). Existing tests unaffected; the web control page already drops console rows by seq. Docs: proposal section 9, Topic::Console doc, 12-status.

## Fix round (delta + coordinator note)

The log cap now counts serialised (`to_line`, JSON-escaped) bytes, not raw bytes, so a replay is bounded whatever the characters (finding 1); each output line and the `error` text are cut to `CONSOLE_TEXT_KEPT` so one long one cannot empty the log (finding 2); live `console` notifications are bounded to `CONSOLE_LIVE_BYTES` (64 KiB serialised), marked `truncated`, while the caller's own response stays whole (finding 4); the web page orders a local refusal by the highest `seq` seen, not `Infinity` (finding 3), and shows `(truncated)`. Worst-case replay: 262 144 bytes of entries + 200 framing bytes = 262 344. Tests: `a_large_console_log_replays_bounded`, `a_replay_of_escaped_lines_is_bounded`, `a_huge_live_console_line_is_bounded_not_the_caller`, and `view.test.ts`.
