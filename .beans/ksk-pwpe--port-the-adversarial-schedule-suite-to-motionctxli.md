---
# ksk-pwpe
title: Port the adversarial schedule suite to MotionCtx/LinkCtx
status: todo
type: task
priority: high
created_at: 2026-11-30T00:00:23Z
updated_at: 2026-11-30T01:51:42Z
---

Second review of ctx3 (major 2): tests_schedule.rs drives Device (step-2 wrapper, Shared::split(true), no TX ring, no ready gate, no pump). Port a subset (credits, fault ordering, stop during stream) to MotionCtx/LinkCtx with M/H runs injected at L's announce points (inside handle and pump, e.g. between push_seg and credit bookkeeping, between the pump copy and topic advance). Also a ctx test that refuses the board outbox for N ticks while a trigger fires and Credits are due: every Triggered/GroupStopped/Credit arrives later with gap-free seqs, no reply dropped (minor 3).
