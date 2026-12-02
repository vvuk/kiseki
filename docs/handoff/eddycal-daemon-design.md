# Handoff: eddy calibration through the daemon (design, ksk-ih46)

Proposal: `docs/eddy-calibration-daemon-proposal.md`. Decision rows: `docs/decisions.md`
"Eddy calibration through the daemon" (all PROPOSED, one OPEN). Beans: ksk-ih46 (design ticked),
slice 1 ksk-ffhm, slice 2 ksk-z7rn. No handoff convention existed; this directory is new.

Key findings: F1 (held config keeps the old calibration: a later reload would release the motors),
F3 (disable does not close a session), F4 (jog budget resets with a new Machine), F5 (X/Y moves not
refused during a session), F6 (stale doc comment and doubled command name).

Slices:
1. kiseki-machine (sweep callback, session read, X/Y refusal, text fixes), kiseki-api, kiseki-daemon,
   kiseki-cli --daemon eddy, virtual-time tests; about 1200 lines.
2. web `#/calibration` page; about 600 lines.

## 13. Decisions needed from the user

1. **G-code for calibration.** (a) none, typed API only; (b) also
   `EDDY_PROBE_CALIBRATE`/`ZJOG` lines. Recommend (a): a console line cannot
   carry the stale-jog guard and a file could jog blind.
2. **Stale-jog rule.** (a) session id + jog count echoed, empty queue at
   intake, 1 s pickup bound, no client retry; (b) empty queue only; (c)
   count only. Recommend (a): each part closes a different path (duplicate,
   queued, slow pickup).
3. **Who may jog.** (a) any client, guarded by the count; (b) only the
   connection that started the session. Recommend (a): a reloaded page is a
   new connection and must be able to continue.
4. **X/Y motion during a session.** (a) refused in the machine layer (CLI
   too); (b) refused by the daemon only; (c) allowed as today. Recommend
   (a): accept calibrates at the current X/Y, so a moved coil gives a wrong
   map on every client.
5. **Idle session timeout.** (a) none; (b) close the session after N
   minutes without a request. Recommend (a): closing changes nothing
   physical and would surprise a user returning to the page.
6. **Release paths during a session.** (a) refuse `machine.disable`/M84,
   `config.reload`, `session.reconnect` while a session is open; (b) allow
   with a warning. Recommend (a): those are the drops the daemon can
   prevent without designing ksk-p09v.
7. **New error code `stale`.** (a) add it; (b) reuse `refused` with a
   message. Recommend (a): the page must branch (re-read and re-enable)
   rather than show an error.
8. **Page placement.** (a) own page `#/calibration`; (b) a panel on `#/control`.
   Recommend (a): the procedure is modal and refuses most of `#/control`.
