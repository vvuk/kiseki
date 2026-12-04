---
# ksk-cd74
title: 'Console-macro cancel test: make it deterministic with a test hook'
status: todo
type: task
priority: low
created_at: 2026-12-04T07:14:54Z
updated_at: 2026-12-04T07:14:54Z
parent: ksk-u9b3
---

The test that proves a console macro during a print checks for cancel before every step uses a plain std watcher thread and a real-time margin (the macro's roughly one-second budget spin against a watcher that reacts in microseconds), with `#[allow(clippy::disallowed_methods)]`, because a watcher on the virtual clock cannot cancel in time. It could fail on a badly starved machine.

A small test hook in the job runner (a callback after N macro steps) would make it deterministic in virtual time.
