---
# ksk-jlr9
title: 'Host binaries: kiseki-printer (daemon + one-shot), kiseki-cli client only, kiseki-device'
status: todo
type: epic
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T18:40:32Z
---

Design ACCEPTED 2026-12-03: docs/binaries-proposal.md (all decisions DECIDED in docs/decisions.md 'Host binaries'). Slices 0-6 are children; slice 6 (standalone removal) is gated on the daemon hwtests (epic ksk-esyi).

## Second fix round (user decisions 2026-12-03)

- `exec LINE...`: one line per argument, `;` is a G-code comment (review finding 2).
- A real-device one-shot without `--data` refuses on the daemon's persisted estop latch, read only, exit 3 (review finding 4); hwtest 251 step (h).
- Every PROPOSED "Host binaries" row DECIDED; docs/binaries-proposal.md section 21.

## Third fix round (delta review)

- hwtest 254 uses `print --no-wait` and says how to see the second dwell has started; 251 to 253 checked.
- A panic on any thread (one-shot `keys`/signal thread, helpers, during the shutdown) halts and exits 70 through one `fatal-watch` thread; `fail_exit` once per process, never alongside the main thread's shutdown.
- The re-raised abort flag is cleared at the end of its console command.
- Test hooks behind the `test-hooks` feature (only the crate's own tests and `kiseki-cli`'s `client_bin` build of the printer enable it).
- The persisted-latch check's limit (default data directory only) documented; docs/binaries-proposal.md section 22.
