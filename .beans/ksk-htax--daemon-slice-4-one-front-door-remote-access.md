---
# ksk-htax
title: 'Daemon slice 4: one front door, remote access'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-12-07T22:36:08Z
parent: ksk-a7ay
---

docs/daemon-proposal.md section 9 slice 4. Token authentication for non-loopback binds (decision 8); the monitor's stream reachable through the daemon's port (proxy or attach: OPEN, to be designed); full control page (jog, temperatures, homing, files).


Design (2026-12-06; decisions 1-8 DECIDED by the user 2026-12-06, the three name choices of the object model's section 7.7 DECIDED (a) the same day): docs/api-object-model-proposal.md (object model, main subject; revisits daemon decision 3) and docs/daemon-front-door-proposal.md (intranet threat model, token, monitor proxy, control page gaps). Slices in order: ksk-tumg OM0 (macro renames), ksk-sg3o OM1, ksk-sfui OM1b (macros through the model, beside OM2), ksk-zj0g OM2, ksk-a8pp token, ksk-nqme front door, ksk-rzgh control page gaps (may run beside ksk-nqme).


Round 3 (2026-12-06): naming rule A DECIDED (same names wherever possible, exceptions only with a reason, none proposed); multi-toolhead shape (toolheads.t<n>, toolhead view, active flags) in the object model proposal 3.2; choices of proposal 7.7 (job state words, macro reach, toolhead ids) DECIDED (a) by the user 2026-12-06. Proposals: docs/api-object-model-proposal.md, docs/daemon-front-door-proposal.md. Slice beans: ksk-tumg OM0, ksk-sg3o OM1, ksk-sfui OM1b, ksk-zj0g OM2, ksk-a8pp token, ksk-nqme front door, ksk-rzgh control page gaps.
