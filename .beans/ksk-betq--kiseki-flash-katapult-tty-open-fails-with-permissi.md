---
# ksk-betq
title: 'kiseki-flash: Katapult tty open fails with Permission denied right after enumeration (udev race); retry the open'
status: completed
type: bug
priority: normal
created_at: 2026-12-06T06:00:23Z
updated_at: 2026-12-06T06:00:23Z
---

hwtest 273: in 2 of 10 hands-off flashes on bigfoot (Manta, Katapult USB) the client opened /dev/ttyACM0 as soon as Katapult appeared and got Permission denied (node root-only until udev applies group dialout). It aborts and says to power-cycle; the board stays in Katapult. Fix: retry the open for a second or two. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-273.md

## Summary of Changes

`kiseki-flash`: `env::retry_open` retries an open that follows a re-enumeration on `Permission denied` and `busy` (and on `No such file`/`not found` only while the node is still on the same USB path, re-checked before each retry; a node that left its path fails at once) (never on "in use by another Kiseki process") every 100 ms for up to 3 s on the env's clock (virtual in tests). Applied to both `open_katapult` calls (after the wait for Katapult, and `--port`), to `open_picoboot`, and the RP2040 boot node is re-scanned for the same 3 s before a not-accessible node is reported. The Kiseki come-back open already sits in the poll loop of `come_back`; the 1200-baud touch and the first open of the running image follow no enumeration, so they are unchanged. After the bound the message says the board waits in Katapult, points at the udev rule/`dialout` and `docs/user/03-flashing.md`, and (for Katapult) gives the `--port ... --yes` recovery. Tests: Katapult open fails 5 times then succeeds (after enumeration and with `--port`), fails past the bound (both messages), RP2040 node accessible only from the 6th scan. Docs: flashing guide troubleshooting row.

An interrupt ends the retry and the RP2040 rescan at once. The past-the-bound message also names another program (ModemManager) holding the port.

Hardware confirmation comes with the next Manta/SKR Katapult flash; no new hwtest bean.
