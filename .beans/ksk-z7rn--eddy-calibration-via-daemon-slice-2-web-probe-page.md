---
# ksk-z7rn
title: 'Eddy calibration via daemon, slice 2: web #/calibration page'
status: completed
type: task
priority: normal
created_at: 2026-12-02T20:43:08Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ih46
---

docs/eddy-calibration-daemon-proposal.md section 9: step-by-step page, fixed jog buttons, progress, result; needs slice 1.

## Summary of Changes

- `web/src/routes/Calibration.svelte` (route `#/calibration`, nav "Calibration") with a procedure list (`web/src/lib/calibration/procedures.ts`; tabs appear once a second procedure exists); the eddy probe is the first.
- `web/src/lib/calibration/eddy.svelte.ts`: `EddyCalView` (own `ApiClient`, state subscription), `eddyStep` (none, check, direction, confirm, lower, sweeping, result) from the state document; one request per click with the state's session/jogs (and budget for reset), buttons disabled until the answer and a fresh `state.get`; `stale`/`busy`/lost connection as notes, never re-sent; the hello of a new connection reads the state.
- `web/src/lib/calibration/EddyProbe.svelte`: the step page (check, direction + "Did it go up?", jog buttons in words, blind-jog warning, budget meter, reading, accept, sweep progress and Stop, result with Home Z, Abort, Reset jog budget behind a confirm).
- `eddy.test.ts` (11 tests). App bar: "Theme:" prefix hidden on phones (three sections).
- Docs: proposal section 15, decisions rows (one PROPOSED), web/README, user guide page 09, AGENTS.md, hardware tests 243 and 244.
- Walked in headless Chromium against `kiseki-daemon --sim` (full procedure, reload, second page, closed reason).

## Fix round (review eddycal-web)

Direction confirmation per page and session (sessionStorage), "No" sends
`eddy.abort`, jog button groups, result age, component tests (jsdom dev
dependency); see `docs/eddy-calibration-daemon-proposal.md` section 15.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 243 (ksk-8tv5, todo)
- hwtest 244 (ksk-8p78, todo)
