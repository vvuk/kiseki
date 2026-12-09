---
# ksk-y5yv
title: 'Check scripts: AGENTS.md command blocks into scripts/, normal and full firmware checks, locked landing gate'
status: completed
type: task
priority: normal
created_at: 2026-12-09T06:40:18Z
updated_at: 2026-12-09T07:12:47Z
---

Move the AGENTS.md check blocks into scripts/check-*.sh; split the firmware block into a normal run (one image per chip family and feature set) and a full run (every variation, rarely: on demand or daily CI); scripts/landing-gate.sh taking single-word options, one gate at a time on the machine, refusing to start unless the branch contains main, optionally landing while holding the lock.

- [x] scripts/check-host.sh, check-fw-config.sh, check-fw.sh (normal/full), check-miri.sh, check-web.sh
- [x] scripts/landing-gate.sh with the lock
- [x] AGENTS.md, docs/development.md, docs/dev/10, docs/dev/11, agent files point at the scripts
- [x] run the scripts

## Summary of Changes

- `scripts/checks-lib.sh` (step helpers, each step under `timeout 600`; grep checks now also require the command to succeed, refusals to fail), `check-host.sh [gate]`, `check-fw-config.sh`, `check-fw.sh [full]`, `check-web.sh`, `check-miri.sh`: the AGENTS.md command blocks, command for command (checked by script against the current block; the tool-image line moved from the build-fw block into check-fw.sh).
- Firmware normal set: 10 images + 9 clippies (one image per chip family and feature, the printers' images, the tightest images); full adds every variation (56 steps in all). Normal about 3 min cold, full 7.5 min in this run.
- `scripts/landing-gate.sh [fw|fw-full] [web] [miri] [land]`: flock lock, one gate per machine (exit 75 with instructions when busy); refuses to start off the current main, with conflicts, with nothing to land, or touching Miri's paths without `miri`; fails if main or the working copy changed during the run; `land` advances main while still holding the lock. Lock, preflight, pass, fail and land paths tested in a scratch jj repo with stubbed checks.
- AGENTS.md: Checks section is a table of scripts; workflow text; repo map row. docs/development.md (scripts table, the landing gate, normal vs full), docs/dev/02, 10, 11, fw/README, decisions.md (user decision 2026-12-08), .claude/agents and the synced .opencode/agents.
- Run: check-fw-config, check-fw (normal before rebase, full after), check-host: all pass.

## Follow-up (2026-12-08)

- Renamed check-build-fw.sh to check-fw-config.sh (it builds nothing).
- Durations: every step prints its own; each script ends with the steps of 10 s or more and the total (also on failure); the landing gate prints a per-part table and the total. AGENTS.md, development.md and the agent definitions ask agents to report them.
- landing-gate.sh `skip-miri`: lands a branch touching Miri's paths without Miri, only on the user's word; the summary says Miri was skipped; `miri skip-miri` together refused.
- Rebased onto main with the LIS2DW12 lines (ksk-bthe): its --print line in check-fw-config.sh, its image and clippy in the normal set of check-fw.sh.
- Run: check-fw-config (14 s), check-fw normal (1m 34s, warm), check-host (4m 46s, test-quick 4m 31s after the rebase): all pass. Gate paths (refusal, skip-miri, both words, pass, failure in the serial step) tested in a scratch jj repo with stubbed checks.
