---
# ksk-nqme
title: 'Slice 4: monitor stream through the daemon''s port'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T22:36:08Z
parent: ksk-htax
blocked_by:
    - ksk-a8pp
---

docs/daemon-front-door-proposal.md section 4 (PROPOSED; decision 8). Daemon proxies /monitor/ws and /monitor/history to kiseki-monitor --web on loopback (--monitor ADDR, --no-monitor), 502 when absent, at most 8 proxied; monitor answers the /monitor/ aliases; web feed path and banner; systemd unit example. About 450 lines.

## Interrupted work (2026-12-07)

An implementer was interrupted mid-slice. Its uncommitted work is saved, unreviewed and unchecked, as one WIP commit on bookmark `frontdoor` (workspace ../kiseki-ws-frontdoor), rebased onto main after ksk-a8pp landed: crates/kiseki-printer/src/proxy.rs (Upstream, /monitor/ws and /monitor/history forwarding, MAX_PROXIED 8, byte pipe), server.rs routing, kiseki-httpd tweaks, test call-site updates. Not yet: monitor-side /monitor/ aliases, web feed path and banner, systemd example, tests, docs. Resume from that commit (or discard it) when this slice is picked up again.
