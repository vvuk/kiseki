---
# ksk-8ezm
title: 'Lock directory: per-user fallback to $XDG_RUNTIME_DIR/kiseki'
status: completed
type: feature
priority: normal
created_at: 2026-12-02T18:44:56Z
updated_at: 2026-12-02T18:47:13Z
---

User decision 2026-12-02: fall back per user when /run/lock/kiseki is unusable; KISEKI_LOCK_DIR unusable still refuses; read-only cross locks on existing system lock files; stderr note once per process.

## Summary of Changes

- `kiseki_link::owner::resolve_lock_dir` (injectable bases): `$KISEKI_LOCK_DIR` as is (unusable = refusal), else `/run/lock/kiseki` if usable (created, directory rule, writable), else `$XDG_RUNTIME_DIR/kiseki` (base absolute and owned by the user, `kiseki` created 0700, same rule), else refusal naming both places and the tmpfiles example. One stderr line per process on fallback.
- An existing system directory failing the rule falls back (PROPOSED).
- Read-only cross locks in the fallback on lock files that already exist in the system directory (PROPOSED); uncovered cases documented and one shown by a test.
- Tests: resolution order, 0700 creation, unsafe runtime dir refused, unwritable system dir, cross lock refusal, uncovered case.
- Docs: decisions (new row DECIDED, two PROPOSED rows, five rows confirmed DECIDED), daemon-proposal section 13 "Lock directory", user pages 08 and 09, tmpfiles example, hardware test 227, AGENTS.md.
