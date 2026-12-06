---
# ksk-6b6k
title: 'Exclude object: bind job.exclude_object to one job (name race across two jobs of the same file)'
status: completed
type: task
priority: normal
created_at: 2026-12-06T22:29:32Z
updated_at: 2026-12-06T23:10:47Z
parent: ksk-nqp5
---

To be settled BEFORE the web slice ksk-td3j.

job.exclude_object carries only a name. kiseki-cli exclude makes two calls (job.objects, then job.exclude_object); a web page works from a list that may be stale. If the job ends and a new job of the same file starts between the list read and the exclusion, the exclusion lands in the new job. Inside the daemon there is no wrong-job race for a single request (the handle is cloned per request; a finished job answers 'no job'). The daemon exposes no job identifier today (JobStatus has none; state.session is the daemon session counter, not a job).

Options: (a) add a job id (counter, set at job.start) to JobStatus and to the job.objects result; job.exclude_object takes it as an optional parameter, refused on mismatch; (b) make it required once the web page exists; (c) leave it (name-only), documenting the limit. Optional parameter is a few lines once the id exists; the id itself needs a counter in the daemon live state, journal-compatible (serde default).

- [x] decide (a)/(b)/(c): (a)
- [x] implement, test with two back-to-back jobs of one file
- [x] docs (09, cli page, proposal section 15)

## Summary of Changes

Option (a). `JobStatus.id` (`<instance>-<n>`, counter in daemon live state, set at job start; in state `job`, job topic, `last_job.status`), `job.objects` result `job`, optional `job` parameter of `job.exclude_object` refused on mismatch ("the job has changed ..."). `kiseki-cli exclude` passes it (`client::exclude_call`). Web types and fixture updated. Tests: daemon (`a_request_for_the_previous_job_is_refused_in_the_next`), cli unit test. Docs: proposal section 15, user guide 09, status.
