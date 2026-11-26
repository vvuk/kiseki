---
# blt-kzks
title: 'Triggered stops: host relay hub and TriggeredMove with e2e tests'
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:05:20Z
updated_at: 2026-11-26T19:18:57Z
parent: blt-fy93
---

Part of blt-fy93 (see docs/triggered-stops.md).


## Summary of Changes
bullet-host: relay::Hub (reader thread per link, prebuilt stop/alive forwarding, relay log, enable switch), trigger::run/TriggeredMove/TriggeredReport with outcome, reference position at trigger tick, final position, overshoot, measured latency; ClockModel::{instant_at, extend_near, tick_at_f64}; Client::send_topic; new Event variants. tests/triggered.rs: 9 e2e tests on two drifting sims with injected delay. bullet-cli home-sim.
