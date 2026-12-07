---
# ksk-a7ay
title: 'Host daemon (kiseki-daemon): long-running process owning the machine, with a local API'
status: todo
type: epic
priority: normal
created_at: 2026-11-30T21:04:22Z
updated_at: 2026-12-07T06:41:21Z
---

Design: docs/daemon-proposal.md (PROPOSAL, 2026-11-30). One process per printer that owns the Machine, serialises commands from several clients, runs one print job, publishes state over a Unix socket and a loopback WebSocket. Threads on kiseki-time, no async runtime. Slices 1-5 in section 9 of the proposal.

Blocked on the user's answers to the eight decisions in section 10 of the proposal (rows in docs/decisions.md, 'Host daemon').

- [ ] User decisions 1-8 recorded as DECIDED in docs/decisions.md
- [ ] Slice 1: smallest daemon on the simulator (child task)
- [ ] Slice 2: real devices and lifecycle (reconnect, reload, signals, estop latency measured, hardware test entries)
- [ ] Slice 3: files, job journal, console lines during a print
- [ ] Slice 4: one front door, token authentication, full control page (ksk-htax; design docs/api-object-model-proposal.md and docs/daemon-front-door-proposal.md; slices ksk-tumg, ksk-sg3o, ksk-sfui, ksk-zj0g, ksk-a8pp, ksk-nqme, ksk-rzgh)
- [ ] Slice 5: seams made real (own proposal first)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 196 (ksk-yy3i, todo)
- hwtest 197 (ksk-pech, completed)
- hwtest 198 (ksk-x37f, todo)
- hwtest 199 (ksk-byr5, todo)
- hwtest 200 (ksk-u50a, todo)
- hwtest 201 (ksk-vuuz, todo)
- hwtest 220 (ksk-e2i4, todo)
- hwtest 221 (ksk-mt7y, todo)
- hwtest 224 (ksk-f41s, todo)
- hwtest 225 (ksk-vzct, todo)
- hwtest 226 (ksk-1v55, todo)
- hwtest 227 (ksk-0ynh, todo)
- hwtest 228 (ksk-pz1o, todo)
