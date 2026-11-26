---
# blt-4vz7
title: Agent-facing documentation in docs/ and AGENTS.md
status: completed
type: task
priority: normal
created_at: 2026-11-26T07:28:48Z
updated_at: 2026-11-26T07:35:02Z
---

Write docs/ (overview, decisions, protocol, motion, host-architecture, config, extensions-and-api, development), restructure AGENTS.md, make README user-level.

## Summary of Changes
- New docs: overview, decisions (decision log), protocol, motion, host-architecture, config, extensions-and-api, development.
- AGENTS.md: kept original instructions verbatim; added what-it-is, repo map, docs index, working rules, checks.
- README.md: user-level (status, build/test, try simulator/CLI, licence); protocol behaviour, crate table and measured sizes moved to docs/protocol.md, docs/motion.md and AGENTS.md. Wire-size numbers re-verified by running the e2e test.
- Follow-up bean for stale Tier on the wire and stale doc references.
