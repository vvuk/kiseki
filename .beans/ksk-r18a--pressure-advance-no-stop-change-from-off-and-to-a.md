---
# ksk-r18a
title: 'Pressure advance: no-stop change from off and to a longer smooth time'
status: todo
type: task
created_at: 2026-12-04T05:35:15Z
updated_at: 2026-12-04T05:35:15Z
parent: ksk-ppoi
---

Follow-up of ksk-9ubx. A pressure advance change inside a run waits for queued motion when the run has no transform stage (advance off and no shaper: turning it on) or the new smooth time's half exceeds the run's common delay D. A tuning file that starts at K=0 therefore stops once at its first change. Options: keep a stage (with D = the largest allowed half window) whenever an extruder exists, at the cost of a constant delay of every run and a different unshaped stream (the recorded-digest test), or track the stream's D in the queue state so turning on works whenever a stage runs.
