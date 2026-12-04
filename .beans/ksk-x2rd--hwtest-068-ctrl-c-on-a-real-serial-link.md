---
# ksk-x2rd
title: "hwtest 068: Ctrl-C on a real serial link"
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-03T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-pkmu
---

Hardware test 68 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 68" or "#68" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** CLI signal handling on hardware (user decision
  2026-11-27: motors kept enabled).
- **Needs:** #66.
- **Do:** Ctrl-C once during a `print`; second print: Ctrl-C twice;
  then Ctrl-C during `machine "home"` (outside a job).
- **No replacement yet:** this tests the standalone CLI's signal
  handling (`kiseki-cli --config ... print` and `machine`, removed in
  ksk-s4w3) and its "motors kept enabled" rule; the one-shot
  `kiseki-printer ... run`/`exec` that replaces it releases the motors at
  its end and exits 131 on a second signal (`docs/binaries-proposal.md`
  section 2), which hwtest 251 (ksk-gma4) covers. Procedure left as it
  was.
- **Expected:** once: clean cancel as in #67, exit 130. Twice: immediate
  halt (fault path), heaters off, exit 130, motors stay energised until the
  device host-loss timeout (default 5 s) releases them. Outside a job: same
  as twice.

## Reasons for Scrapping

Superseded by hwtest 251 (ksk-gma4). This test exercised the signal
handling of the standalone `kiseki-cli --config ... gcode`/`print` path
(Ctrl-C on a real serial link), which slice 6 of
`docs/binaries-proposal.md` (ksk-s4w3) removed. The one-shot that replaces
it, `kiseki-printer run/exec` with its first-signal-cancels,
second-signal-estops rule, is tested on hardware by 251. Scrapped in the
slice 6 fix round (2026-12-03); easy to reopen if a separate serial-link
case is wanted.
