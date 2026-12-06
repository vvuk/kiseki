---
# ksk-3mqo
title: 'Flaky: oneshot_bin a_first_sigint_cancels_with_130_a_second_halts_with_131 failed once under cargo test-quick load'
status: todo
type: bug
created_at: 2026-12-06T22:39:33Z
updated_at: 2026-12-06T22:39:33Z
---

Seen 2026-12-06 in the bed-probe-a workspace (ksk-owpg): failed once (0.85 s) in a full cargo test-quick run (1932 of 1933 passed), passed alone. The test drives the real kiseki-printer one-shot binary with signals; the change under test (probing) does not touch it. Diagnose the timing assumption under parallel load (compare ksk-74xx, real_device pty).
