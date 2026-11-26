---
# blt-45jj
title: 'Triggered stops: sim inputs (position-driven) and link delay injection'
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:05:20Z
updated_at: 2026-11-26T19:18:57Z
parent: blt-fy93
---

Part of blt-fy93 (see docs/triggered-stops.md).


## Summary of Changes
bullet-sim: 3 motors, 2 inputs, InputSource::{Level, Motor} (position-driven, cross-device), ground truth InputTruth on first high read, SimHandle::{set_input, input_truth, outputs_handle, clock, mute}. bullet-link: MemLink delay injection (DelayHandle, per direction, order kept), LinkTx/LinkRx/SplitLink traits implemented for MemLink.
