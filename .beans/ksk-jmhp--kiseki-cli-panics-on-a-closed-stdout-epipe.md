---
# ksk-jmhp
title: kiseki-cli panics on a closed stdout (EPIPE)
status: todo
type: bug
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-01T06:09:54Z
---

Hardware session 2026-11-30: `kiseki-device --serial DEV motor enable 2 | head -1` panicked with 'failed printing to stdout: Broken pipe (os error 32)' after the enable had succeeded. Harmless here, but a panic mid-command could skip cleanup in other commands. Exit quietly on EPIPE (e.g. reset SIGPIPE to default, or writeln! with error handling).

- [ ] Exit quietly on a closed stdout
- [ ] Test
