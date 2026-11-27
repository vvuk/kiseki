---
# ksk-cuc7
title: Move relay::tests::a_blocked_link_does_not_delay_the_stop_to_another to virtual time
status: todo
type: bug
created_at: 2026-11-27T22:32:15Z
updated_at: 2026-11-27T22:32:15Z
---

Wall-clock <5 ms latency assert with real threads in kiseki-host relay.rs flakes under load. Move to virtual time or widen the bound.
