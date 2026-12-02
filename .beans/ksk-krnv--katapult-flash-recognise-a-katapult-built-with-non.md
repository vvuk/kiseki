---
# ksk-krnv
title: 'Katapult flash: recognise a Katapult built with non-default USB ids'
status: todo
type: task
created_at: 2026-12-02T07:58:00Z
updated_at: 2026-12-02T07:58:00Z
parent: ksk-qec4
---

Flash slice 2 (ksk-ymwh) recognises Katapult only by its default USB id 1d50:6177 (docs/katapult-interface.md 'USB enumeration': configurable at build time). A user Katapult built with other ids is never matched after the reset (the run fails 'no Katapult device appeared', nothing written) and is refused as an explicit --port target. Possible: a flag or board-file fact naming the ids. Only if a user needs it.
