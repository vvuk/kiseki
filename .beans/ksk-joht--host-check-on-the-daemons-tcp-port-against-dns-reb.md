---
# ksk-joht
title: Host check on the daemon's TCP port against DNS rebinding
status: todo
type: task
priority: deferred
created_at: 2026-12-07T23:19:47Z
updated_at: 2026-12-08T01:32:11Z
parent: ksk-htax
---

From the ksk-nqme review (finding 7, note). The daemon has no Host check. Same-origin fetch GETs carry no Origin header, so the Origin rule does not apply to them: on a loopback daemon without --require-token, a web page that rebinds its own name to 127.0.0.1 can read GET paths through port 8780, among them /monitor/history (the monitor's history range).

This adds no new exposure: the monitor's own port 8765 already serves the same data with no checks at all, and a daemon off loopback always requires the token. Writes and the WebSocket stay protected (browsers always send Origin there).

Possible fix (behaviour change, not made): reject a request whose Host is neither an IP literal nor a name the user allowed (for example the --allow-origin hosts, localhost, the machine's hostname). It covers every GET path of the daemon, not only /monitor/. Record the decision in docs/daemon-front-door-proposal.md section 1 (threat model) before building.

- [ ] decide whether to check Host and which names are allowed by default
- [ ] build it with a test, or record why not
