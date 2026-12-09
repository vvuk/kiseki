---
# ksk-wpu5
title: 'Flaky under load: kiseki-printer monitor_proxy the_head_is_rewritten_and_bytes_pass_both_ways'
status: todo
type: bug
created_at: 2026-12-09T01:10:21Z
updated_at: 2026-12-09T01:10:21Z
---

Failed once in a full cargo test-quick run (2026-12-08, ksk-kery workspace, 2429/2430 passed) after 0.084 s and passed alone right after. The branch did not touch kiseki-printer's monitor proxy. Diagnose the timing dependency (a real-time wait or socket read without a virtual-time bound?); the failure output was not kept.
