---
# ksk-eskv
title: Cut AGENTS.md and docs/decisions.md down to what constrains future work
status: completed
type: task
created_at: 2026-12-04T04:02:49Z
updated_at: 2026-12-04T04:02:49Z
---

AGENTS.md had grown into a status log (54 KB) and docs/decisions.md into a log of every call made (460 KB, about 1100 rows).

## Summary of Changes

- AGENTS.md (18 KB): what the project is, a short status with a pointer to docs/dev/12-status.md, one-line repo map and docs index, working rules, workflow, the check blocks. States that it is not a status log.
- docs/decisions.md (20 KB): only decisions that constrain future work (user decisions on direction, safety, architecture; standing rules), the unsafe register as one table, and the open questions. Implementation rows, syntax and defaults, superseded rows and the PROPOSED rows are removed; the old log is in history at d90c92ab.
- Rule change: agents no longer add PROPOSED/impl rows to decisions.md or status to AGENTS.md; their user-visible choices go in the handoff note (implementer, fixer, designer role files in .claude/agents and .opencode/agents).
- Not done: other docs and code comments that say 'PROPOSED (docs/decisions.md)' still point at rows that no longer exist.
