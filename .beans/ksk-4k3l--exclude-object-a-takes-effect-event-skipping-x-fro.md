---
# ksk-4k3l
title: 'Exclude object: a takes-effect event (skipping X from here)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T22:29:32Z
updated_at: 2026-12-07T00:06:28Z
---

Slice 2 has no live signal that an exclusion has started to apply: the note `exclude-object: skipping X from here` reaches the client only in `last_job.output` after the job ends. Clients can derive it (current_object in excluded_objects = being skipped now; documented in user guide 09 and the cli page), but a real event is wanted, also for the web slice (ksk-td3j).

Direction: the job status callback in the daemon already sees the current object; emit the event when current_object enters the excluded set (once per object), without touching slice 1's runner. Alternative: a hook from the runner to the daemon's event log.

- [ ] event in the daemon log and a topic/state hint
- [ ] test in virtual time
- [ ] docs (09, proposal section 15 departure 1)

Follow-up of ksk-nqp5 (exclude object, completed 2026-12-06); detached from it so it stays open.
