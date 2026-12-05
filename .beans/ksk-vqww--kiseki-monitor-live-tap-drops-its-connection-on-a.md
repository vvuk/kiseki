---
# ksk-vqww
title: kiseki-monitor live tap drops its connection on a multibyte character split across a read timeout
status: todo
type: bug
priority: normal
created_at: 2026-12-05T21:38:08Z
updated_at: 2026-12-05T21:38:08Z
---

Found in the second review of `audit-fixes` (ksk-tpbz), finding 5; present on `main` before that branch (same pattern at 1b8eb668), not a regression.

`crates/kiseki-monitor/src/source.rs:244`: the live tap reads with `read_line` under a 500 ms read timeout. If a TCP segment ends inside a multibyte UTF-8 character and the next read times out, std's `read_line` discards the bytes read in that call (not valid UTF-8) and returns `WouldBlock`. The next read then starts with a continuation byte, gets `InvalidData`, and the loop hangs up (`Err(_) => break`). Very unlikely on localhost.

Fix direction: read bytes with `read_until` into a `Vec<u8>` (as `next_line` in the same file now does) and convert to text only at the newline; keep partial bytes across a timeout.

- [ ] reproduce with a test (reader that splits a multibyte character and then times out)
- [ ] fix the live tap read loop
