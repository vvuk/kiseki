---
# ksk-ah7s
title: Debug kiseki-cli polling counts as host traffic and keeps a dead host's drivers on
status: todo
type: task
created_at: 2026-12-02T04:01:37Z
updated_at: 2026-12-02T04:01:37Z
---

Found while fixing ksk-qung. Identify and describe no longer restart a device's host-loss timer, but every other request does: a plain kiseki-cli (no config) command that talks clock/position/status, run repeatedly against a board whose host died with drivers enabled, keeps them enabled. By design the CLI is a host session; decide whether read-only debug requests (clock, position, status reads) should also be pre-session, or whether the CLI should release/halt on exit. Not urgent: needs a user polling deliberately.
