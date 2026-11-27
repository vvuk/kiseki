---
# ksk-xmio
title: Add a hot-plugged CAN device to a running session
status: draft
type: feature
priority: low
created_at: 2026-11-27T07:57:37Z
updated_at: 2026-11-27T07:57:37Z
---

Out of scope of ksk-v79r: a device plugged in after host start stays silent (no node id) until the next start. A periodic root QUERY (unassigned devices only answer) could notice it and, if the config names it, assign and connect it.
