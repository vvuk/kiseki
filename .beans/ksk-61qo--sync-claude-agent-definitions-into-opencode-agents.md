---
# ksk-61qo
title: Sync Claude agent definitions into OpenCode agents
status: completed
type: task
priority: low
created_at: 2026-12-01T05:03:06Z
updated_at: 2026-12-01T05:03:08Z
---

Generate `.opencode/agents/*.md` from `.claude/agents/*.md` with `scripts/sync-opencode-agents.sh` (opus -> deepseek-pro-latest, sonnet -> deepseek-flash-latest, `mode: subagent`), and declare the Kiseki roles under `agents` in `opencode.jsonc`.

## Todo
- [x] Write `scripts/sync-opencode-agents.sh` (frontmatter model mapping, `mode: subagent`, prose model names, `--check`)
- [x] Generate `.opencode/agents/` and verify against the source
- [x] Add the seven agents to `opencode.jsonc` and verify they load

## Summary of Changes

- `scripts/sync-opencode-agents.sh` copies `.claude/agents/*.md` to `.opencode/agents/`, mapping frontmatter `model: opus` to `openrouter/~deepseek/deepseek-pro-latest` and `model: sonnet` to `openrouter/~deepseek/deepseek-flash-latest`, adding `mode: subagent` when absent, and renaming model names in prose. `--check` reports drift.
- `.opencode/agents/` holds the seven generated agents; `opencode.jsonc` declares them under `agents` (subagent mode, same models).
