---
# ksk-445a
title: Host surfaces device step-timing slip counters (lost ticks, worst lag) in telemetry and the end-of-print summary
status: todo
type: task
priority: normal
created_at: 2026-12-01T17:50:08Z
updated_at: 2026-12-01T17:50:08Z
---

User decision 2026-12-01: an isolated step-timing slip never stops motion and adds no new fault or wire message; the device counts lost motion ticks and the worst lag; the host reads the counters with its normal status polling and shows them in telemetry/monitor and as one warning line at the end of a print. Sustained overrun is already covered by Late (3 overrunning ticks in a row) and the tick guard. To do: check whether the host already polls these counters; add them to the telemetry snapshot and the job end summary; record the DECIDED row in docs/decisions.md (replacing the OPEN item on lag past one period) when the ksk-dphk branch lands. Related: ksk-dphk, ksk-afus.
