---
# ksk-8ezm
title: 'Lock directory by user: root /run/lock/kiseki, others $XDG_RUNTIME_DIR/kiseki'
status: completed
type: feature
priority: normal
created_at: 2026-12-02T18:44:56Z
updated_at: 2026-12-02T18:47:13Z
---

User decisions 2026-12-02: first a per-user fallback; then, after review, replaced by a lock directory chosen by user id (printers are not shared between users).

## Summary of Changes

- `kiseki_link::owner::resolve_lock_dir` (uid and base paths injectable): `$KISEKI_LOCK_DIR` as is (unusable = refusal); else root `/run/lock/kiseki` (created 0755, directory rule); else `$XDG_RUNTIME_DIR/kiseki` (base absolute and owned by the user, `kiseki` created 0700, directory rule; checked again at each claim; unusable or unset = refusal naming `KISEKI_LOCK_DIR`). A non-root process never touches `/run/lock/kiseki`. No fallback, no cross locks, no stderr note.
- Fix round (review findings 1 to 4): squatting, two owners for one user and self-lock-out removed by construction; per-user directory re-checked at the claim. Root-created directory now 0755 (was 1777). tmpfiles example removed (root creates its own directory).
- Tests: env override for both users, root branch, non-root branch never touching an existing writable system directory, refusals (unset, relative, not a directory, unsafe, symbolic link), re-check at the claim.
- Docs: decisions (one DECIDED row replacing three), daemon-proposal section 13, user pages 08 and 09, systemd example comment, hardware test 227, AGENTS.md.
