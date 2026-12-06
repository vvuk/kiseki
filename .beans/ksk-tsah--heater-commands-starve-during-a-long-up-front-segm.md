---
# ksk-tsah
title: Heater commands starve during a long up-front segment send on a very slow up-link (HeaterDeadline instead of a clear refusal)
status: todo
type: bug
created_at: 2026-12-06T19:09:36Z
updated_at: 2026-12-06T19:09:36Z
parent: ksk-q0p2
---

Review of ksk-6kxy (2026-12-06), finding 5. With a heater on, enable (and any move whose up-front send is long) ends in a device HeaterDeadline fault above about 80 ms up-link on the two-board CoreXY simulator printer and about 150 ms on the single-board Ender: the run's up-front sends (try_first_start, then send_next per request, each waiting a round trip) do not call the heater service, which only runs in the supervise loop, so no heater command goes out for longer than the device's 2 s command deadline. Bounded and fail safe (heaters off, the machine faults), but the user sees a heater fault for what is a slow link. Up to 60 ms (two boards) and 100 ms (one board) enable reaches Ready with a heater on (reviewer's matrix).

Options (not chosen): (a) service the heaters between up-front segment requests, checking that the extra heater traffic does not push the send phase past the start; (b) refuse a move whose estimated send phase (requests x ClockModel::recent_rtt) exceeds about 1 s while a heater is on, with a 'link too slow' message, before anything is sent (needs a refusal path out of Inner::run, which today only returns Lost, i.e. a fault).

- [ ] choose (a) or (b), test with the reviewer's matrix (heater at 200 °C, up-links 80 to 200 ms)
- [ ] docs/host-architecture.md lead section, docs/rp2040.md
