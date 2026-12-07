---
# ksk-nqme
title: 'Slice 4: monitor stream through the daemon''s port'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T23:10:13Z
parent: ksk-htax
blocked_by:
    - ksk-a8pp
---

docs/daemon-front-door-proposal.md section 4 (PROPOSED; decision 8). Daemon proxies /monitor/ws and /monitor/history to kiseki-monitor --web on loopback (--monitor ADDR, --no-monitor), 502 when absent, at most 8 proxied; monitor answers the /monitor/ aliases; web feed path and banner; systemd unit example. About 450 lines.

## Interrupted work (2026-12-07)

An implementer was interrupted mid-slice. Its uncommitted work is saved, unreviewed and unchecked, as one WIP commit on bookmark `frontdoor` (workspace ../kiseki-ws-frontdoor), rebased onto main after ksk-a8pp landed: crates/kiseki-printer/src/proxy.rs (Upstream, /monitor/ws and /monitor/history forwarding, MAX_PROXIED 8, byte pipe), server.rs routing, kiseki-httpd tweaks, test call-site updates. Not yet: monitor-side /monitor/ aliases, web feed path and banner, systemd example, tests, docs. Resume from that commit (or discard it) when this slice is picked up again.

## Summary of Changes

Finished from the interrupted WIP commit (kept: proxy.rs, routing, PeekedHead::len; fixed: the proxied connection's extra closer was tagged with the token name, counting one socket twice in the revocation log; the binary did not compile its ServerOptions without the new field).

- kiseki-printer: `--monitor ADDR` (default 127.0.0.1:8765, loopback only, resolved at start) / `--no-monitor`, daemon only. /monitor/ws and /monitor/history forwarded to kiseki-monitor --web behind the token check and Origin rule; request rebuilt (path rewritten, numeric query keys only, no Cookie/Authorization/Origin); byte pipe (two threads, 16 KiB per direction, 1 s connect, 90 s monitor idle); 502 {code: io} without a monitor; 503 beyond 8 proxied; closed by token revocation and shutdown; every /monitor/ path behind the token.
- kiseki-monitor: answers /monitor/ws and /monitor/history as aliases; pings a WebSocket client after 30 s with nothing sent.
- web: Monitor page on the /monitor/ paths; after a lost feed it asks /api/auth again and probes /monitor/history for an empty range, showing a banner (502 message, 401, 404 --no-monitor, 503, no answer); vite dev proxy on the new paths.
- docs: front-door proposal section 13 (as built), user guide 06 (options, The web pages, tokens), docs/monitor.md, web/README.md, 12-status row, AGENTS.md row; docs/user/examples/kiseki-monitor.service.
- tests: kiseki-printer/tests/monitor_proxy.rs (6, real sockets with a stub and the real monitor web server), main.rs monitor_flags, kiseki-monitor/tests/web.rs aliases, web feed.test.ts.

Not done (at first landing): no hwtest bean; the 30 s ping had no automated test (both addressed in the fix round below).

## Fix round (review ~/proj/kiseki-docs/reviews/ksk-nqme-review.md)

1. Flaky `proxied() == 0` after a 502: now waits with `until(...)` (the reply is sent before the place is released). The other bare asserts follow `open_raw` and are safe.
2. Half-close: the pipe's client-to-monitor direction passes the client's EOF on as `shutdown(Write)` on the upstream and ends; both sockets are torn down only on an error, a timeout, or the monitor's end. Test `a_half_closed_history_client_gets_its_answer` (real monitor).
3. The client's read timeout is the upstream idle timeout (90 s; `pipe` takes it) instead of none: a client gone without a FIN frees its place after 90 s. Test `a_silent_client_is_given_up` (stub that keeps sending, idle 400 ms).
4. The ping interval is a parameter (`kiseki_monitor::web::serve_with`; `serve` uses `PING_EVERY`). Tests `a_quiet_client_is_pinged` (monitor) and `a_quiet_feed_survives_the_idle_timeout` (proxy, 150 ms ping, 500 ms idle, 1.5 s of pings, then a live record).
5. `pipe` handles a failed spawn of the second thread before pumping: both sockets closed, return. Not tested (no way to fail a spawn without an injection seam).
6. `HEAD /monitor/ws` refused with 405 (HEAD stays allowed on `/monitor/history`); unit test in `proxy.rs`.
7. No behaviour change: todo bean ksk-joht (Host check against DNS rebinding) under ksk-htax with the reviewer's reasoning.
8. Banner: a sequence number per probe, only the latest one is applied. Test `web/src/lib/monitor/view.test.ts` (set, cleared on open, a probe after open ignored, two out of order).
9. hwtest 312 (ksk-m1b7, under the daemon and host epic): the Pi load test of section 7, the example unit under systemd, a vanished phone's place freed; the unit file, section 13 and 12-status point to it.

Docs: section 13 (order of checks, pipe, tests, not tested), docs/monitor.md, 12-status.
