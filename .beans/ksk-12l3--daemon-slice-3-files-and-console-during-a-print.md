---
# ksk-12l3
title: 'Daemon slice 3: files and console during a print'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-12-02T04:04:30Z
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
- [ ] Hardware test #225 (needs the user)

Second half (3b, a later branch):

- [ ] Job line injection: console lines between job lines and while paused (decision 7; kiseki-gcode job runner change)
- [ ] Immediate heater and fan changes during a print
- [ ] Web: console during a print
