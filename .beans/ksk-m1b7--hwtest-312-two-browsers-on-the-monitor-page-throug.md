---
# ksk-m1b7
title: 'hwtest 312: two browsers on the Monitor page through the daemon during a print on the Pi'
status: todo
type: task
created_at: 2026-12-07T23:19:47Z
updated_at: 2026-12-07T23:19:47Z
parent: ksk-esyi
---

Implementation: ksk-nqme (the monitor's stream through the daemon's port; docs/daemon-front-door-proposal.md sections 7 and 13). Nothing of this has run on hardware or under systemd.

**Closes:** that proxying the monitor's feed through kiseki-printer costs the print nothing on the printer host, and that the example user unit works.

**Equipment:** the SKR Mini E3 V3.0 Ender 3 and its Raspberry Pi host; two browsers on the LAN (one a phone on wifi).

**Setup:** install docs/user/examples/kiseki-monitor.service as a user unit beside kiseki-printer.service (kiseki-monitor --web 127.0.0.1:8765 --plain); the daemon on a LAN bind with a token (kiseki-printer token add).

**Do:** (a) start a print (the cube) with no Monitor page open; record the tap's hold_max_us and the queue minima. (b) Repeat with two browsers logged in on the Monitor page through the daemon's port (/monitor/ws). (c) While idle for 3 minutes, check the feed stays open (the monitor's 30 s ping keeps the 90 s idle away). (d) Stop the monitor unit: the page shows the 502 banner; start it: the feed comes back. (e) Turn the phone's wifi off with the page open: the proxied place is freed within about 90 s (kiseki-printer's log or a ninth connection not refused).

**Pass:** hold_max_us and queue minima in (b) within the run-to-run spread of (a); (c) to (e) as described.
