---
# ksk-ifx4
title: 'Binaries slice 1: kiseki-printer one-shot run/exec/check'
status: draft
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T18:40:31Z
parent: ksk-jlr9
blocked_by:
    - ksk-i0jg
---

docs/binaries-proposal.md sections 2, 3, 8, 9, slice 1 (ACCEPTED 2026-12-03). Subcommands check, run FILE (alias print FILE, user decision 2026-12-03), exec LINE...; private defaults (no listener, temporary data dir, bring-up once, virtual time as fast as possible); exit codes; signals; shutdown path at the end; device lock refusal with hint. Blocked by slice 0.
