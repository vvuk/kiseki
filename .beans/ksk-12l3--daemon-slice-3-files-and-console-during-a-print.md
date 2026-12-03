---
# ksk-12l3
title: 'Daemon slice 3: files and console during a print'
status: completed
type: feature
priority: normal
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-a7ay
---

docs/daemon-proposal.md section 9 slice 3. Upload (PUT /api/files/NAME, temporary name then rename, size cap) and files.delete; job journal (<data>/job.json) and the 'interrupted' last_job after a daemon restart (reported, never resumed: decision 6); Job line injection so console lines run between job lines and while paused (decision 7; kiseki-gcode job runner change); immediate heater and fan changes during a print; web: files and console during a print.

## Items

First half (3a, branch `daemon3a`; docs/daemon-proposal.md section 15):

- [x] Upload: `PUT /api/files/NAME` on the TCP port (Origin rule, 256 MiB cap, temporary name then rename, refused over the running job's file)
- [x] `files.delete` (refused for the running job's file)
- [x] Job journal `<data>/job.json` and the `interrupted` last_job after a restart (reported, never resumed)
- [x] `kiseki-api` types, fixture, TypeScript model; `kiseki-cli --daemon upload|delete`
- [x] Web `#/control`: Files panel (list, upload, print, delete), `interrupted` last job
- [x] Review 3a fix round: journal written by `daemon-journal` (never stalls the job), shutdown closes the machine before waiting on file I/O (bounded), control characters refused in names, upload body deadline, upload/job.start race closed by a reservation, answer order documented, journal version checked, crash temporaries swept
- [x] Hardware test #225 (needs the user): tracked in hwtest 225 (ksk-vzct, todo)

Second half (3b, a later branch):

- [x] Job line injection: console lines between job lines and while paused (decision 7; kiseki-gcode job runner change)
- [x] Immediate heater and fan changes during a print
- [x] Web: console during a print
- [x] Hardware test #226 (needs the user): tracked in hwtest 226 (ksk-1v55, todo)
- [x] Delta review 3a fix round: late-intake halt tested, latch file removed outside the state lock (race decided by estop_seq), shutdown heater-off timing tested, journal flush miss an error event (PROPOSED), dev guide updated

3b built (branch daemon3b, docs/daemon-proposal.md section 16, simulator only): JobHandle::inject/drop_injected in the job runner (lines run at each look at the flags, at the planning point; allow-list M104/M140/M106/M107 at once, M105, M114, M220/M221, SET_LED; everything else refused), daemon intake hands gcode.run to the job while printing/paused, answers to the sender and the console topic, estop/queue.clear/cancel answer waiting lines cancelled, bound 16 (busy). Deferred: ksk-a82d (queued file targets still override a console change; M900 and paused parking refused).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 225 (ksk-vzct, todo)
- hwtest 226 (ksk-1v55, todo)

## Summary of Changes

Code, tests and docs were done; only hardware checks remained. Completed 2026-12-02 when hardware tests became beans: hardware verification tracked in hwtest 225 (ksk-vzct), hwtest 226 (ksk-1v55).
