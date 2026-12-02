---
# ksk-8kvs
title: 'Configurable machine idle timeout (default: none)'
status: todo
type: feature
priority: normal
created_at: 2026-12-02T21:28:12Z
updated_at: 2026-12-02T21:28:12Z
---

A printer-config setting after which an idle machine releases its motors and switches its heaters off; default no timeout (user decision 2026-12-02). Needs a short design before building: what counts as idle (no command, no job; a paused job? an open calibration session? a heater at target with nothing running?), whether motors and heaters get separate times, where it runs (machine layer, so CLI sessions and the daemon both get it), how it is reported in the daemon state document. An open eddy calibration session is closed by it like any other release (docs/eddy-calibration-daemon-proposal.md, decisions 5 and 6).
