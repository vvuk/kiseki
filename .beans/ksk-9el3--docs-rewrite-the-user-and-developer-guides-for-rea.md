---
# ksk-9el3
title: 'Docs: rewrite the user and developer guides for readability, user guide first'
status: completed
type: task
priority: normal
created_at: 2026-12-06T21:55:49Z
updated_at: 2026-12-07T01:34:19Z
---

Edit docs/user and docs/dev (the HTML site) to be shorter, clearer and better structured: cut verbosity, off-topic rationale and needless detail. Put the user guide before the developer guide in the generated site. Chapter order changes need the user's approval first.

- [x] Site lists the user guide first
- [x] Chapter order proposal approved
- [x] User guide rewritten
- [x] Developer guide rewritten
- [x] Links and references to renamed chapters updated; site builds

## Summary of Changes

- Site: the user guide comes before the developer guide (docs/tools/build.mjs default set order, README, workflow comment).
- User guide reordered with the user's approval (2026-12-06): getting started, safety, printer configuration, building firmware, flashing, Running Kiseki (was The daemon), Other commands (was Running a printer from the command line), supported G-code, macros, talking to a device, hardware status, compared with Klipper. Files renamed; references updated in docs, AGENTS-adjacent files, fw/README, web/README and the messages in kiseki-flash and kiseki-fwbuild. Completed beans and docs/handoff were left as history.
- User guide rewritten (29k to 22k words): plain sentences, task order, long cells and walls of text split, edge-case detail cut or pointed at the reference documents. Homing, Z tilt, bed mesh and job pause/cancel moved from the one-shot chapter into Running Kiseki.
- Developer guide edited chapter by chapter: intros, overloaded paragraphs, slice and bean history removed, the daemon section restructured; diagrams and technical content kept. Chapter order unchanged.
- Corrections found on the way: dev chapter 4 quoted old step limits (now 12 / 25 / 16 as in chapter 6); the Klipper comparison said macros were not built.
- Not touched: the reference documents and proposals in docs/.


Rebased onto main 2026-12-06 (62786a34): the content main added to the old chapter names (exclude object API, CLI and web panel, the retraction-correction option, STALLGUARD_TUNE on socket lines and its required DISTANCE, job-scoped shapers, new macro state names, the ringing and shaper towers) ported into the renamed, rewritten chapters; the ringing tower section condensed.
