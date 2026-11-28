---
# ksk-49sm
title: Measure CAN nonce entropy on hardware (twin-check bound)
status: todo
type: task
created_at: 2026-11-28T01:13:23Z
updated_at: 2026-11-28T01:13:23Z
---

The CAN twin check misses two clones whose 32-bit boot nonces are equal (identical frames merge on the bus; both take one node id). The miss probability is 2^-k for k effective entropy bits; k is unmeasured. Measure: log the nonce and its raw source samples (ADC temp/VREFINT codes, LSI captures) over many cold and warm boots on two boards; estimate per-source min-entropy; record k in docs/protocol.md and fw/kiseki-fw-stm32/src/entropy.rs. Hardware test queue #79. Related: ksk-11xe.
