---
# ksk-5w5a
title: fw-core test ctx_two_threads_stream_without_refusal_bit_exactly failed once in test-quick on a loaded machine
status: todo
type: bug
created_at: 2026-12-07T18:04:07Z
updated_at: 2026-12-07T18:04:07Z
parent: ksk-ppoi
---

Seen in the ksk-wwyf fix round (2026-12-07): one cargo test-quick failed this test after 38.3 s (2152 of 2153 passed); run alone right after, it passed in 9 ms. Load average about 15 on 16 cores at the time. The branch touches nothing in kiseki-fw-core. The assertion message was not kept. Likely (not verified): a spin cap (20 000 000 yields, crates/kiseki-fw-core/src/tests_ctx.rs) reached by one thread while the other waited for a CPU; M's cap counts its gated, idle iterations too.

Seen again 2026-12-08 (ksk-ve3r fix round, cargo test-quick, 41.2 s, 2411 of 2412 passed; alone right after: passed in 0.08 s). That branch does not touch kiseki-fw-core.
