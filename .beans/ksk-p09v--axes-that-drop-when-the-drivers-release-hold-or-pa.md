---
# ksk-p09v
title: 'Axes that drop when the drivers release: hold or park before release'
status: todo
type: feature
priority: normal
created_at: 2026-12-01T20:49:27Z
updated_at: 2026-12-03T07:08:04Z
---

A belted/geared Z (the user's Ender 3) falls onto the bed whenever the drivers release: end of every `kiseki-printer` run (daemon stop, every one-shot `run`/`exec`), disable/shutdown/M84, 5 s after host loss (device host-loss timeout), faulted-release-timeout after a fault, reset and power-up. Today the answer is procedural (every Z step against one running daemon session ending with the carriage supported, the Z session rule in ksk-jnvq; the first-run config sets faulted-release-timeout off; docs/eddy-probe.md 'User procedure', review of eddyprep finding 1). A general answer is needed, OPEN for the user: e.g. a per-axis 'drops when released' flag in the config that (a) parks the axis on a known support position before any planned release, (b) refuses a planned release while the axis is above its support, (c) keeps that axis energised on host loss for longer (a device-side choice with its own safety argument: a runaway hotend is not affected, heaters are switched off separately), (d) a brake or counterweight note in the docs. Design first (designer), then build.

- [ ] design options and user decision (OPEN row in docs/decisions.md)
- [ ] build the chosen option
- [ ] hardware test on the Ender 3 (belted Z)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 192 (ksk-hcwm, todo)


## Merged from blt-vpu7
### Per-motor opt-out of host-loss release (hold Z, release X/Y)

Protocol 9 releases every driver of a device on host-loss timeout. Some printers want an unbraked Z (lead screw, heavy bed) to keep holding while X/Y release. Design a per-motor (or per-axis in the printer config) opt-out: device-side mask set with kiseki/host/timeout or a separate request; config vocabulary on the stepper; interaction with 'off'. Deferred by the user decision of 2026-11-27 (blt-pqc3).
