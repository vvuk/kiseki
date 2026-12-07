---
# ksk-nqme
title: 'Slice 4: monitor stream through the daemon''s port'
status: todo
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T04:19:12Z
parent: ksk-htax
blocked_by:
    - ksk-a8pp
---

docs/daemon-front-door-proposal.md section 4 (PROPOSED; decision 8). Daemon proxies /monitor/ws and /monitor/history to kiseki-monitor --web on loopback (--monitor ADDR, --no-monitor), 502 when absent, at most 8 proxied; monitor answers the /monitor/ aliases; web feed path and banner; systemd unit example. About 450 lines.
